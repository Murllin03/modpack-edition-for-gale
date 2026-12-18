use std::{
    collections::{HashMap, HashSet},
    fmt::Display,
    io::{Cursor, Seek, Write},
    path::{Path, PathBuf},
};

use bytes::Bytes;
use eyre::{Context, OptionExt, Result, bail, ensure, eyre};
use futures_util::{StreamExt, TryStreamExt};
use image::{ImageFormat, imageops::FilterType};
use itertools::Itertools;
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Url};
use tracing::{debug, info, trace};
use uuid::Uuid;
use zip::{ZipWriter, write::SimpleFileOptions};

use crate::{
    game::Game,
    profile::Profile,
    thunderstore::{
        Backend, CompletedPart, ModId, PackageManifest, PackageSubmissionMetadata, Thunderstore,
        UploadPartUrl, UploadSubmissionResult, UserMediaFinishUploadParams,
        UserMediaInitiateUploadParams, UserMediaInitiateUploadResponse,
    },
};

/// Returns whether it's hexium-exclusive now
pub fn refresh_args(profile: &mut Profile, thunderstore: &Thunderstore, game: Game) -> bool {
    if profile.modpack.is_none() {
        profile.modpack = Some(ModpackArgs {
            name: profile.name.replace([' ', '-'], ""),
            readme: format!("# {}\n\n", profile.name),
            changelog: "# Changelog\n\n## 1.0.0\n\n- Initial release".to_owned(),
            version_number: "1.0.0".to_owned(),
            ..Default::default()
        });
    }

    let hexium_exclusive = profile.has_hexium_exclusive_mods(thunderstore);
    if hexium_exclusive {
        profile.modpack.as_mut().unwrap().backend = Backend::Hexium;
    }

    let config_files: HashSet<PathBuf> = super::list_files(&profile.path)
        .filter(|path| {
            game.mod_loader
                .mod_config_dirs()
                .iter()
                .any(|dir| path.starts_with(dir))
        })
        .collect();

    let included_files = &mut profile.modpack.as_mut().unwrap().include_files;

    included_files
        .retain(|file, _| config_files.contains(file) && profile.path.join(file).exists());

    for path in config_files {
        included_files.entry(path).or_insert(true);
    }

    hexium_exclusive
}

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct ModpackArgs {
    pub name: String,
    pub description: String,
    pub author: String,
    pub categories: Vec<String>,
    pub nsfw: bool,
    pub readme: String,
    #[serde(default)]
    pub changelog: String,
    pub version_number: String,
    pub icon_path: PathBuf,
    pub website_url: String,
    pub include_disabled: bool,
    #[serde(default, rename = "includeFileMap")]
    pub include_files: HashMap<PathBuf, bool>,
    #[serde(default)]
    pub backend: Backend,
    /// Modpack Edition: `Owner-Name` of packed mods that players may leave
    /// out, written to the manifest as `optional_dependencies` (see
    /// [`crate::profile::optional`]).
    #[serde(default)]
    pub optional_mods: Vec<String>,
    /// Modpack Edition: the game server the pack is for, written to the
    /// manifest as `server` (see [`crate::profile::pack_server`]).
    #[serde(default)]
    pub server: ServerArgs,
    /// Modpack Edition: other files written at the top of the zip, next to
    /// the manifest (taken over from an installed pack, see
    /// [`super::from_pack`]).
    #[serde(default)]
    pub root_files: Vec<PathBuf>,
}

/// Modpack Edition: the export page's server fields. Empty fields are left
/// out of the manifest.
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct ServerArgs {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub address: String,
    #[serde(default)]
    pub discord: String,
    #[serde(default)]
    pub allowed_client_mods: Vec<String>,
    #[serde(default)]
    pub blocked_client_mods: Vec<String>,
}

/// Modpack Edition: the manifest's `server` object, or `None` if every
/// field is empty.
fn server_entry(server: &ServerArgs) -> Option<serde_json::Value> {
    let mut entry = serde_json::Map::new();

    for (key, value) in [
        ("name", &server.name),
        ("address", &server.address),
        ("discord", &server.discord),
    ] {
        let value = value.trim();
        if !value.is_empty() {
            entry.insert(key.to_owned(), value.into());
        }
    }

    for (key, list) in [
        ("allowed_client_mods", &server.allowed_client_mods),
        ("blocked_client_mods", &server.blocked_client_mods),
    ] {
        let list: Vec<&str> = list
            .iter()
            .map(|name| name.trim())
            .filter(|name| !name.is_empty())
            .collect();
        if !list.is_empty() {
            entry.insert(key.to_owned(), list.into());
        }
    }

    (!entry.is_empty()).then_some(serde_json::Value::Object(entry))
}

impl Profile {
    /// Modpack Edition: modpacks in the profile are left out. Their mods are
    /// installed too, so the new pack lists them itself and replaces the
    /// packs instead of including them.
    pub(super) fn mods_to_pack<'a>(
        &'a self,
        args: &'a ModpackArgs,
        thunderstore: &'a Thunderstore,
    ) -> impl Iterator<Item = &'a ModId> + 'a {
        self.thunderstore_mods()
            .filter(move |(_, enabled)| args.include_disabled || *enabled)
            .map(|(ts_mod, _)| &ts_mod.id)
            .filter(move |id| {
                // keep mods that can't be looked up, so the export reports them
                !id.borrow(thunderstore)
                    .is_ok_and(|borrowed| borrowed.package.is_modpack())
            })
    }

    pub fn export_pack(
        &self,
        args: &ModpackArgs,
        writer: impl Write + Seek,
        thunderstore: &Thunderstore,
    ) -> Result<()> {
        ensure!(!args.name.is_empty(), "name cannot be empty");
        ensure!(!args.description.is_empty(), "description cannot be empty");

        let deps = self
            .mods_to_pack(args, thunderstore)
            .map(|mod_ref| {
                let borrowed = mod_ref.borrow(thunderstore)?;
                Ok(borrowed.version.ident.clone())
            })
            .collect::<Result<Vec<_>>>()
            .context("failed to resolve modpack dependencies")?;

        // a mod installed twice (from Thunderstore and Hexium) is listed once
        let mut seen = HashSet::new();
        let deps: Vec<_> = deps
            .into_iter()
            .filter(|ident| seen.insert(ident.full_name().to_lowercase()))
            .collect();

        let version_number =
            semver::Version::parse(&args.version_number).context("invalid version number")?;

        let optional = optional_in(&args.optional_mods, &deps);

        let manifest = PackageManifest {
            name: args.name.clone(),
            description: args.description.clone(),
            website_url: args.website_url.clone(),
            dependencies: deps,
            installers: None,
            author: None,
            version_number,
        };

        // Modpack Edition: the optional list and server go next to `dependencies`
        let mut manifest = serde_json::to_value(&manifest)?;
        let object = manifest
            .as_object_mut()
            .ok_or_eyre("manifest isn't an object")?;
        if !optional.is_empty() {
            object.insert("optional_dependencies".to_owned(), optional.into());
        }
        if let Some(server) = server_entry(&args.server) {
            object.insert("server".to_owned(), server);
        }

        let mut zip = ZipWriter::new(writer);

        if !args.readme.is_empty() {
            trace!("writing readme");
            zip.start_file("README.md", SimpleFileOptions::default())?;
            zip.write_all(args.readme.as_bytes())?;
        }

        if !args.changelog.is_empty() {
            trace!("writing changelog");
            zip.start_file("CHANGELOG.md", SimpleFileOptions::default())?;
            zip.write_all(args.changelog.as_bytes())?;
        }

        trace!("writing manifest");
        zip.start_file("manifest.json", SimpleFileOptions::default())?;
        serde_json::to_writer_pretty(&mut zip, &manifest)?;

        write_icon(&args.icon_path, &mut zip).context("failed to write icon")?;

        for path in &args.root_files {
            let name = path
                .file_name()
                .ok_or_else(|| eyre!("not a file: {}", path.display()))?
                .to_string_lossy();
            let bytes = std::fs::read(path)
                .with_context(|| format!("failed to read {}", path.display()))?;
            trace!(%name, "writing extra file");
            zip.start_file(name, SimpleFileOptions::default())?;
            zip.write_all(&bytes)?;
        }

        super::write_config(
            args.include_files
                .iter()
                .filter(|(_, enabled)| **enabled)
                .map(|(file, _)| file),
            &self.path,
            &mut zip,
            SimpleFileOptions::default(),
        )?;

        Ok(())
    }
}

/// The entries of `optional` that name a packed mod, as `Owner-Name` in the
/// packed mod's own spelling. Mods no longer in the pack are left out.
fn optional_in(optional: &[String], deps: &[crate::thunderstore::VersionIdent]) -> Vec<String> {
    deps.iter()
        .map(|dep| dep.full_name())
        .filter(|full_name| {
            optional
                .iter()
                .any(|name| name.eq_ignore_ascii_case(full_name))
        })
        .map(str::to_owned)
        .collect()
}

fn write_icon<W>(path: &Path, zip: &mut ZipWriter<W>) -> Result<()>
where
    W: Write + Seek,
{
    let img = image::ImageReader::open(path)?.decode()?;
    let img = img.resize_exact(256, 256, FilterType::Lanczos3);

    let mut bytes = Vec::new();
    img.write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)?;
    zip.start_file("icon.png", SimpleFileOptions::default())?;
    zip.write_all(&bytes)?;

    Ok(())
}

/// Modpack Edition: the app's shared HTTP client gives up when a server
/// sends nothing for 30 seconds. Uploading a large pack, the parts and the
/// final submit (which the site answers only once it has checked the whole
/// zip) can take longer than that, so uploads use their own client with a
/// generous overall limit instead.
fn upload_client() -> &'static reqwest::Client {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();

    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .user_agent(concat!("Kesomannen-Gale/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(std::time::Duration::from_secs(30))
            .timeout(std::time::Duration::from_secs(15 * 60))
            .build()
            .expect("failed to build the upload HTTP client")
    })
}

/// Parts uploaded at once: all of them together share the connection, so
/// each would take as long as the whole file.
const PARALLEL_PARTS: usize = 3;

fn base_request(
    _app: &AppHandle,
    tail: impl Display,
    backend: Backend,
    token: impl Display,
) -> reqwest::RequestBuilder {
    let url = format!("{}/{tail}/", backend.modpack_upload_base_url());

    upload_client().post(url).bearer_auth(token)
}

pub async fn publish(
    app: &AppHandle,
    data: Bytes,
    game: Game,
    args: ModpackArgs,
    token: String,
) -> Result<UploadSubmissionResult> {
    ensure!(args.description.len() <= 250, "description is too long");
    ensure!(!args.readme.is_empty(), "readme cannot be empty");
    ensure!(!args.author.is_empty(), "author cannot be empty");

    if !args.website_url.is_empty() {
        Url::parse(&args.website_url).context("invalid website URL")?;
    }

    info!("publishing modpack");

    let response = initiate_upload(
        app,
        args.name.clone(),
        data.len() as u64,
        args.backend,
        &token,
    )
    .await
    .context("failed to initiate upload")?;

    let uuid = response.user_media.uuid.ok_or_eyre("no uuid in response")?;

    info!(
        size = data.len(),
        parts = response.upload_urls.len(),
        "uploading modpack"
    );

    let parts = futures_util::stream::iter(response.upload_urls)
        .map(|part| upload_chunk(app, part, data.clone()))
        .buffer_unordered(PARALLEL_PARTS)
        .try_collect::<Vec<_>>()
        .await;

    let parts = match parts {
        Ok(parts) => parts,
        Err(err) => {
            abort_upload(app, &uuid, args.backend, &token)
                .await
                .context("failed to abort upload")?;
            return Err(err.wrap_err("failed to upload file"));
        }
    };

    finish_upload(app, parts, &uuid, args.backend, &token)
        .await
        .context("failed to finalize upload")?;

    submit_package(app, uuid, game, args, &token)
        .await
        .context("failed to submit package")
}

async fn initiate_upload(
    app: &AppHandle,
    name: String,
    size: u64,
    backend: Backend,
    token: &str,
) -> Result<UserMediaInitiateUploadResponse> {
    debug!(
        "initiating modpack upload for {}, size: {} bytes",
        name, size
    );

    let response = base_request(app, "usermedia/initiate-upload", backend, token)
        .json(&UserMediaInitiateUploadParams {
            filename: name,
            file_size_bytes: size,
        })
        .send()
        .await?
        .map_auth_err()?
        .json::<UserMediaInitiateUploadResponse>()
        .await?;

    debug!("recieved {} upload urls", response.upload_urls.len());

    Ok(response)
}

async fn upload_chunk(_app: &AppHandle, part: UploadPartUrl, data: Bytes) -> Result<CompletedPart> {
    let start = part.offset as usize;
    let end = start + part.length as usize;
    let chunk = data.slice(start..end);

    let response = upload_client()
        .put(&part.url)
        .body(chunk)
        .send()
        .await?
        .error_for_status()?;

    let tag = response
        .headers()
        .get("ETag")
        .ok_or_eyre("no ETag in response")?
        .to_str()
        .context("ETag is not valid utf-8")?
        .to_owned();

    debug!("uploaded part {} with tag {}", part.part_number, tag);

    Ok(CompletedPart {
        tag,
        part_number: part.part_number,
    })
}

async fn abort_upload(app: &AppHandle, uuid: &Uuid, backend: Backend, token: &str) -> Result<()> {
    info!("aborting upload");

    base_request(
        app,
        format!("usermedia/{uuid}/abort-upload"),
        backend,
        token,
    )
    .json(&uuid)
    .send()
    .await?
    .map_auth_err()?;

    Ok(())
}

async fn finish_upload(
    app: &AppHandle,
    parts: Vec<CompletedPart>,
    uuid: &Uuid,
    backend: Backend,
    token: &str,
) -> Result<()> {
    debug!("finishing upload");

    base_request(
        app,
        format!("usermedia/{uuid}/finish-upload"),
        backend,
        token,
    )
    .json(&UserMediaFinishUploadParams { parts })
    .send()
    .await?
    .map_auth_err()?;

    Ok(())
}

async fn submit_package(
    app: &AppHandle,
    uuid: Uuid,
    game: Game,
    args: ModpackArgs,
    token: &str,
) -> Result<UploadSubmissionResult> {
    let metadata = PackageSubmissionMetadata {
        author_name: args.author,
        has_nsfw_content: args.nsfw,
        upload_uuid: uuid,
        categories: Vec::new(),
        communities: vec![game.slug.to_string()],
        community_categories: HashMap::from([(game.slug.to_string(), args.categories)]),
    };

    debug!("submitting package");

    let response = base_request(app, "submission/submit", args.backend, token)
        .json(&metadata)
        .send()
        .await?;

    let status = response.status();

    if response.status().is_success() {
        return Ok(response.json::<UploadSubmissionResult>().await?);
    }

    if status == StatusCode::BAD_REQUEST
        && let Ok(Some(err)) = handle_bad_request(response).await
    {
        bail!("{}", err)
    }

    bail!("unexpected error: {}", status);

    async fn handle_bad_request(response: reqwest::Response) -> Result<Option<String>> {
        #[derive(Deserialize)]
        struct Error {
            file: Vec<String>,
        }

        let err = response.json::<Error>().await?;

        if err.file.is_empty() {
            return Ok(None);
        }

        Ok(Some(
            err.file
                .into_iter()
                .map(|err| match err.split_once(':') {
                    Some((_field, msg)) => msg.trim().to_owned(),
                    None => err,
                })
                .collect_vec()
                .join(", "),
        ))
    }
}

trait ReqwestResponseExt {
    fn map_auth_err_with<F>(self, f: F) -> eyre::Result<reqwest::Response>
    where
        F: FnOnce(StatusCode) -> Option<eyre::Error>;

    fn map_auth_err(self) -> eyre::Result<reqwest::Response>;
}

impl ReqwestResponseExt for reqwest::Response {
    fn map_auth_err_with<F>(self, f: F) -> eyre::Result<reqwest::Response>
    where
        F: FnOnce(StatusCode) -> Option<eyre::Error>,
    {
        self.error_for_status().map_err(|err| {
            if let Some(status) = err.status() {
                match status {
                    StatusCode::UNAUTHORIZED => eyre!("thunderstore API token is invalid"),
                    _ => {
                        if let Some(err) = f(status) {
                            err
                        } else {
                            eyre!(err)
                        }
                    }
                }
            } else {
                eyre!(err)
            }
        })
    }

    fn map_auth_err(self) -> eyre::Result<reqwest::Response> {
        self.map_auth_err_with(|_| None)
    }
}

#[cfg(test)]
mod optional_tests {
    use super::*;
    use crate::thunderstore::VersionIdent;

    #[test]
    fn keeps_only_packed_mods() {
        let deps = [
            VersionIdent::new("Azumatt", "Where_You_At", "1.1.0"),
            VersionIdent::new("MSchmoecker", "VNEI", "0.17.6"),
        ];
        let optional = [
            "mschmoecker-vnei".to_owned(),
            "Someone-RemovedMod".to_owned(),
        ];

        assert_eq!(optional_in(&optional, &deps), ["MSchmoecker-VNEI"]);
        assert!(optional_in(&[], &deps).is_empty());
    }

    #[test]
    fn server_entry_skips_empty_fields() {
        assert!(server_entry(&ServerArgs::default()).is_none());

        let server = ServerArgs {
            address: " 203.0.113.5:2456 ".to_owned(),
            allowed_client_mods: vec!["Azumatt-Where_You_At".to_owned(), "  ".to_owned()],
            ..Default::default()
        };
        let entry = server_entry(&server).unwrap();
        assert_eq!(
            entry,
            serde_json::json!({
                "address": "203.0.113.5:2456",
                "allowed_client_mods": ["Azumatt-Where_You_At"]
            })
        );

        // the app reads it back the same way it reads a downloaded pack
        let info: crate::profile::pack_server::ServerInfo =
            serde_json::from_value(entry).unwrap();
        assert_eq!(info.address.as_deref(), Some("203.0.113.5:2456"));
        assert_eq!(info.allowed_client_mods, ["Azumatt-Where_You_At"]);
    }
}
