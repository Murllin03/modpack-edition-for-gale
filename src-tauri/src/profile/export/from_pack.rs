//! Modpack Edition: filling the export page from a modpack that's installed
//! in the profile.
//!
//! A server admin who maintains a pack keeps a profile with the pack's last
//! release installed, updates mods in it, and exports the next version. The
//! installed pack's folder already holds everything the export page asks
//! for: its manifest (name, description, website, optional mods, server), its
//! README, CHANGELOG and icon, plus any other files the pack ships at its
//! top level (which a re-export has to keep).

use std::{
    fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use tracing::warn;

use super::modpack::ServerArgs;
use crate::{
    profile::Profile,
    thunderstore::{Thunderstore, VersionIdent},
};

/// What the export page can take from an installed modpack.
#[derive(Serialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct InstalledPack {
    /// `Owner-Name`
    pub full_name: String,
    pub name: String,
    pub author: String,
    pub version: String,
    /// `version` with the patch number bumped, for the next release.
    pub next_version: String,
    pub description: String,
    pub website_url: String,
    pub readme: String,
    pub changelog: String,
    pub icon_path: Option<PathBuf>,
    pub optional_mods: Vec<String>,
    /// `Owner-Name` of the mods its manifest lists as admin only.
    pub admin_mods: Vec<String>,
    pub server: ServerArgs,
    /// The pack's other top-level files (not the manifest, README, CHANGELOG
    /// or icon), which an export has to include again.
    pub root_files: Vec<PathBuf>,
    /// Of `root_files`, the ones the pack's page lists as FAQ entries (from a
    /// `faq` folder in its zip, which installing flattens into the pack's
    /// folder). Filled in by [`faq_names_from_page`].
    #[serde(default)]
    pub faq_files: Vec<PathBuf>,
}

/// The folder in a pack's zip that Hexium shows as the page's FAQ tab.
pub const FAQ_DIR: &str = "faq";

/// Modpack Edition: the FAQ file names a Hexium mod page links to, as
/// `/mods/<owner>/<name>/faq/<file>`.
pub fn faq_names_from_page(html: &str, owner: &str, name: &str) -> Vec<String> {
    let prefix = format!("/mods/{owner}/{name}/faq/");
    let mut names: Vec<String> = Vec::new();

    let mut rest = html;
    while let Some(start) = rest.find(&prefix) {
        rest = &rest[start + prefix.len()..];
        let end = rest
            .find(|c: char| c == '"' || c == '\'' || c == '<' || c == '#' || c == '?')
            .unwrap_or(rest.len());
        let file = percent_decode(&rest[..end]);
        if !file.is_empty() && !file.contains('/') && !names.contains(&file) {
            names.push(file);
        }
    }

    names
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(byte) = u8::from_str_radix(&text[i + 1..i + 3], 16)
        {
            out.push(byte);
            i += 3;
        } else {
            out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[derive(Deserialize, Default)]
struct Manifest {
    #[serde(default)]
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    website_url: String,
    #[serde(default)]
    optional_dependencies: Vec<String>,
    #[serde(default)]
    admin_mods: Vec<String>,
    #[serde(default)]
    server: Option<ManifestServer>,
}

#[derive(Deserialize, Default)]
struct ManifestServer {
    #[serde(default)]
    name: String,
    #[serde(default)]
    address: String,
    #[serde(default)]
    discord: String,
    #[serde(default)]
    allowed_client_mods: Vec<String>,
    #[serde(default)]
    blocked_client_mods: Vec<String>,
}

/// Files the export writes itself.
const GENERATED: &[&str] = &["manifest.json", "readme.md", "changelog.md", "icon.png"];

impl Profile {
    /// The modpacks installed for their own sake (not inside another pack),
    /// in profile order, that the export page can be filled from.
    /// The idents of [`Self::top_packs`]: all [`read_installed_packs`] needs,
    /// so the caller can release its locks before reading files.
    pub fn top_pack_idents(&self, thunderstore: &Thunderstore) -> Vec<VersionIdent> {
        self.top_packs(thunderstore)
            .into_iter()
            .map(|pack| pack.ident().clone())
            .collect()
    }
}

/// The modpacks the export page can be filled from: the installed copies of
/// `packs` (see [`Profile::top_pack_idents`]) in the profile at `profile_dir`.
pub fn read_installed_packs(profile_dir: &Path, packs: &[VersionIdent]) -> Vec<InstalledPack> {
    packs
        .iter()
        .filter_map(|ident| match read_pack(profile_dir, ident) {
            Ok(info) => Some(info),
            Err(err) => {
                warn!(pack = %ident, "can't read installed modpack: {err:#}");
                None
            }
        })
        .collect()
}

fn read_pack(profile_dir: &Path, ident: &VersionIdent) -> eyre::Result<InstalledPack> {
    let dir = find_pack_dir(profile_dir, ident.full_name())
        .ok_or_else(|| eyre::eyre!("no folder with its manifest.json in the profile"))?;

    let text = fs::read_to_string(dir.join("manifest.json"))?;
    let manifest: Manifest = serde_json::from_str(text.trim_start_matches('\u{feff}'))?;
    let mut server = manifest.server.unwrap_or_default();

    // packs for sighsorry's ServerManager already name their server in its
    // client config; use that when the manifest doesn't
    if server.address.is_empty() || server.name.is_empty() {
        let config = profile_dir.join("BepInEx/config/sighsorry.ServerManager.cfg");
        if let Ok(text) = fs::read_to_string(&config) {
            let (address, name) = server_manager_settings(&text);
            if server.address.is_empty() {
                server.address = address.unwrap_or_default();
            }
            if server.name.is_empty() {
                server.name = name.unwrap_or_default();
            }
        }
    }

    let mut readme = String::new();
    let mut changelog = String::new();
    let mut icon_path = None;
    let mut root_files = Vec::new();

    let mut entries: Vec<_> = fs::read_dir(&dir)?
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .map(|entry| entry.path())
        .collect();
    entries.sort();

    for path in entries {
        let file_name = path
            .file_name()
            .map(|name| name.to_string_lossy().to_lowercase())
            .unwrap_or_default();

        match file_name.as_str() {
            "readme.md" => readme = read_text(&path),
            "changelog.md" => changelog = read_text(&path),
            "icon.png" => icon_path = Some(path),
            name if GENERATED.contains(&name) => {}
            _ => root_files.push(path),
        }
    }

    // a Discord invite elsewhere in the pack, if the manifest doesn't name one
    if server.discord.is_empty() {
        let other_text: Vec<String> = root_files
            .iter()
            .filter(|path| {
                path.extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("txt"))
            })
            .map(|path| read_text(path))
            .collect();

        server.discord = [&manifest.website_url, &readme, &manifest.description]
            .into_iter()
            .chain(other_text.iter())
            .find_map(|text| discord_invite(text))
            .unwrap_or_default();
    }

    let version = ident.version().to_owned();

    Ok(InstalledPack {
        full_name: ident.full_name().to_owned(),
        name: if manifest.name.is_empty() {
            ident.name().to_owned()
        } else {
            manifest.name
        },
        author: ident.owner().to_owned(),
        next_version: next_version(&version),
        version,
        description: manifest.description,
        website_url: manifest.website_url,
        readme,
        changelog,
        icon_path,
        optional_mods: manifest.optional_dependencies,
        admin_mods: manifest
            .admin_mods
            .iter()
            .map(|entry| {
                let entry = entry.trim();
                match entry.rsplit_once('-') {
                    Some((rest, version)) if semver::Version::parse(version).is_ok() => rest,
                    _ => entry,
                }
                .to_owned()
            })
            .collect(),
        server: ServerArgs {
            name: server.name,
            address: server.address,
            discord: server.discord,
            allowed_client_mods: server.allowed_client_mods,
            blocked_client_mods: server.blocked_client_mods,
        },
        root_files,
        faq_files: Vec::new(),
    })
}

/// The server address and button text from ServerManager's client config
/// (`Server Address = host:port`, `Server Button Text = ...`). A Steam host
/// (`steam:<id>`) isn't an address the Server page can query, so it's left out.
fn server_manager_settings(config: &str) -> (Option<String>, Option<String>) {
    let mut address = None;
    let mut name = None;

    for line in config.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        if value.is_empty() {
            continue;
        }

        match key.trim() {
            "Server Address" if !value.to_lowercase().starts_with("steam:") => {
                address = Some(if value.contains(':') {
                    value.to_owned()
                } else {
                    format!("{value}:2456")
                });
            }
            "Server Button Text" => name = Some(value.to_owned()),
            _ => {}
        }
    }

    (address, name)
}

/// The first Discord invite link in `text`, as `https://discord.gg/<code>`.
fn discord_invite(text: &str) -> Option<String> {
    const MARKERS: &[&str] = &["discord.gg/", "discord.com/invite/", "discordapp.com/invite/"];

    // ASCII-only lowering keeps byte offsets the same as in `text`
    let lower = text.to_ascii_lowercase();
    MARKERS
        .iter()
        .filter_map(|marker| lower.find(marker).map(|index| (index, marker.len())))
        .min_by_key(|(index, _)| *index)
        .and_then(|(index, len)| {
            let code: String = text[index + len..]
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
                .collect();
            (!code.is_empty()).then(|| format!("https://discord.gg/{code}"))
        })
}

/// The installed copy of a package: a folder named `Owner-Name` holding its
/// manifest.json (for BepInEx, `BepInEx/plugins/Owner-Name`).
fn find_pack_dir(profile_dir: &Path, full_name: &str) -> Option<PathBuf> {
    walkdir::WalkDir::new(profile_dir)
        .max_depth(4)
        .into_iter()
        .filter_map(|entry| entry.ok())
        .find(|entry| {
            entry.file_type().is_dir()
                && entry.file_name().to_string_lossy().eq_ignore_ascii_case(full_name)
                && entry.path().join("manifest.json").is_file()
        })
        .map(|entry| entry.into_path())
}

/// Text with Windows line endings (and a BOM) normalised, so the changelog
/// generator finds its headings.
fn read_text(path: &Path) -> String {
    fs::read_to_string(path)
        .map(|text| text.trim_start_matches('\u{feff}').replace("\r\n", "\n"))
        .unwrap_or_default()
}

fn next_version(version: &str) -> String {
    match semver::Version::parse(version) {
        Ok(mut version) => {
            version.patch += 1;
            version.pre = semver::Prerelease::EMPTY;
            version.build = semver::BuildMetadata::EMPTY;
            version.to_string()
        }
        Err(_) => version.to_owned(),
    }
}

/// Where a profile's extra pack files are kept for editing: a copy, so
/// edits don't change the installed pack (and a pack update doesn't undo them).
pub fn files_dir(data_dir: &Path, profile_id: i64) -> PathBuf {
    data_dir.join("modpack-files").join(profile_id.to_string())
}

/// Copies files into `dir` (see [`files_dir`]) and returns the copies' paths.
/// Files already there are kept as they are. A file the export writes itself
/// (manifest.json, README.md...) is refused.
pub fn stage_files(paths: &[PathBuf], dir: &Path) -> eyre::Result<Vec<PathBuf>> {
    stage_files_into(paths, dir, false)
}

/// Like [`stage_files`], into the `faq` subfolder when `faq` is set; the
/// export writes those under `faq/` in the zip.
pub fn stage_files_into(paths: &[PathBuf], dir: &Path, faq: bool) -> eyre::Result<Vec<PathBuf>> {
    let dir = if faq { dir.join(FAQ_DIR) } else { dir.to_path_buf() };
    let dir = dir.as_path();
    fs::create_dir_all(dir)?;

    let mut staged = Vec::with_capacity(paths.len());
    for path in paths {
        let name = path
            .file_name()
            .ok_or_else(|| eyre::eyre!("not a file: {}", path.display()))?;
        let lower = name.to_string_lossy().to_lowercase();
        eyre::ensure!(
            faq || !GENERATED.contains(&lower.as_str()),
            "{} is written from the page's own fields, so it can't be added as an extra file",
            name.to_string_lossy()
        );

        let target = dir.join(name);
        if path.parent() != Some(dir) {
            fs::copy(path, &target)
                .map_err(|err| eyre::eyre!("failed to copy {}: {err}", path.display()))?;
        }
        staged.push(target);
    }

    Ok(staged)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_faq_names_from_page() {
        let html = r#"<a href="/mods/Orgetorix/Orgetorix_PoV/faq/Server%20Settings.md">x</a>
            <a href="/mods/Orgetorix/Orgetorix_PoV/faq/Server%20Settings.md#top">again</a>
            <a href="/mods/Other/Pack/faq/Not%20Ours.md">other pack</a>
            <a href='/mods/Orgetorix/Orgetorix_PoV/faq/How+to+join.md'>y</a>"#;
        assert_eq!(
            faq_names_from_page(html, "Orgetorix", "Orgetorix_PoV"),
            vec!["Server Settings.md".to_owned(), "How to join.md".to_owned()]
        );
        assert!(faq_names_from_page("<html></html>", "A", "B").is_empty());
    }

    #[test]
    fn stages_faq_files_in_their_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("README.md");
        fs::write(&src, "faq readme").unwrap();
        let dir = tmp.path().join("staged");
        let staged = stage_files_into(&[src], &dir, true).unwrap();
        assert_eq!(staged, vec![dir.join(FAQ_DIR).join("README.md")]);
        assert!(staged[0].exists());
    }

    #[test]
    fn stages_copies_and_refuses_generated_names() {
        let source = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let dir = files_dir(data.path(), 3);

        let file = source.path().join("required.yml");
        fs::write(&file, "a: 1").unwrap();

        let staged = stage_files(&[file.clone()], &dir).unwrap();
        assert_eq!(staged, [dir.join("required.yml")]);
        assert_eq!(fs::read_to_string(&staged[0]).unwrap(), "a: 1");

        // an edited copy is kept when staged again
        fs::write(&staged[0], "a: 2").unwrap();
        stage_files(&staged, &dir).unwrap();
        assert_eq!(fs::read_to_string(&staged[0]).unwrap(), "a: 2");

        let readme = source.path().join("README.md");
        fs::write(&readme, "x").unwrap();
        assert!(stage_files(&[readme], &dir).is_err());
    }

    #[test]
    fn reads_server_manager_config() {
        let config = "[1 - Client]\n## comment = not this\n# Default value: \n\
                      Server Address = 203.0.113.5:2456\nServer Password = x\n\
                      Server Button Text = My Server\n";
        assert_eq!(
            server_manager_settings(config),
            (Some("203.0.113.5:2456".into()), Some("My Server".into()))
        );

        let (address, _) = server_manager_settings("Server Address = example.com\n");
        assert_eq!(address.as_deref(), Some("example.com:2456"));

        let (address, _) = server_manager_settings("Server Address = steam:7656119\n");
        assert_eq!(address, None);

        assert_eq!(server_manager_settings("Server Address = \n"), (None, None));
    }

    #[test]
    fn finds_discord_invites() {
        assert_eq!(
            discord_invite("Hop in: https://discord.gg/AbC-123 now").as_deref(),
            Some("https://discord.gg/AbC-123")
        );
        assert_eq!(
            discord_invite("see discord.com/invite/xyz)").as_deref(),
            Some("https://discord.gg/xyz")
        );
        assert_eq!(discord_invite("https://discord.gg/"), None);
        assert_eq!(discord_invite("no link here"), None);
    }

    #[test]
    fn bumps_patch() {
        assert_eq!(next_version("1.0.13"), "1.0.14");
        assert_eq!(next_version("2.3.9"), "2.3.10");
        assert_eq!(next_version("nonsense"), "nonsense");
    }

    #[test]
    fn finds_pack_folder() {
        let dir = tempfile::tempdir().unwrap();
        let pack = dir.path().join("BepInEx/plugins/Owner-Pack");
        fs::create_dir_all(&pack).unwrap();
        assert!(find_pack_dir(dir.path(), "Owner-Pack").is_none());

        fs::write(pack.join("manifest.json"), "{}").unwrap();
        assert_eq!(find_pack_dir(dir.path(), "owner-pack"), Some(pack));
    }

    #[test]
    fn reads_server_keys() {
        let manifest: Manifest = serde_json::from_str(
            r#"{"name":"P","optional_dependencies":["A-B"],
                "server":{"address":"203.0.113.5:2456","allowed_client_mods":["C-D"]}}"#,
        )
        .unwrap();
        let server = manifest.server.unwrap();
        assert_eq!(manifest.optional_dependencies, ["A-B"]);
        assert_eq!(server.address, "203.0.113.5:2456");
        assert_eq!(server.allowed_client_mods, ["C-D"]);
    }
}
