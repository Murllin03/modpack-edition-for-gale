use std::{
    collections::HashSet,
    fs,
    io::{BufWriter, Cursor},
    path::PathBuf,
};

use eyre::{Context, eyre};
use itertools::Itertools;
use serde::Serialize;
use tauri::{AppHandle, command};
use tauri_plugin_clipboard_manager::ClipboardExt;
use tracing::{debug, info, warn};

use super::{
    changelog,
    from_pack::InstalledPack,
    modpack::{self, ModpackArgs},
};
use crate::{
    profile::{
        ProfileModKind,
        export::{ExportFile, ExportedCode},
    },
    state::ManagerExt,
    thunderstore::{self, UploadSubmissionResult},
    util::{cmd::Result, error::IoResultExt},
};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase", tag = "type")]
pub enum ExportCodeReport {
    Success(ExportedCode),
    TooLarge { size: usize },
}

#[command]
pub async fn export_code(app: AppHandle) -> Result<ExportCodeReport> {
    info!("exporting profile code");
    match super::export_code(&app).await {
        Ok(code) => Ok(ExportCodeReport::Success(code)),
        Err(super::ExportCodeError::TooLarge { size }) => Ok(ExportCodeReport::TooLarge { size }),
        Err(err) => Err(err.into()),
    }
}

#[command]
pub async fn export_file(dir: PathBuf, app: AppHandle) -> Result<()> {
    let (export_path, profile_id) = {
        let manager = app.lock_manager();

        let profile = manager.active_profile();

        let mut path = dir;
        path.push(&profile.name);
        path.set_extension("r2z");

        (path, profile.id)
    };

    let file = fs::File::create(&export_path).map_err(|err| eyre!(err))?;

    let writer = BufWriter::new(file);
    super::export_zip(&app, profile_id, writer).await?;

    open::that_detached(export_path.parent().unwrap()).ok();

    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModpackInfo {
    args: ModpackArgs,
    hexium_exclusive: bool,
    /// Modpack Edition: the profile's mods, for marking some optional.
    mods: Vec<PackModInfo>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackModInfo {
    /// `Owner-Name`
    full_name: String,
    name: String,
    enabled: bool,
}

#[command]
pub fn get_pack_args(app: AppHandle) -> Result<Option<ModpackInfo>> {
    let mut manager = app.lock_manager();

    let game = manager.active_game;
    let profile = manager.active_profile_mut();

    let thunderstore = app.lock_thunderstore();
    let hexium_exclusive = modpack::refresh_args(profile, &thunderstore, game);

    // modpacks aren't packed (see `Profile::mods_to_pack`), so they can't be optional
    let mods = profile
        .thunderstore_mods()
        .filter(|(ts_mod, _)| {
            !ts_mod
                .id
                .borrow(&thunderstore)
                .is_ok_and(|borrowed| borrowed.package.is_modpack())
        })
        .map(|(ts_mod, enabled)| PackModInfo {
            full_name: ts_mod.ident.full_name().to_owned(),
            name: ts_mod.ident.name().replace('_', " "),
            enabled,
        })
        .collect::<Vec<_>>();

    // the same mod can be installed twice, from Thunderstore and Hexium; the
    // page lists each name once (enabled if either copy is)
    let mut mods_by_name: Vec<PackModInfo> = Vec::with_capacity(mods.len());
    for info in mods {
        match mods_by_name
            .iter_mut()
            .find(|other| other.full_name.eq_ignore_ascii_case(&info.full_name))
        {
            Some(other) => other.enabled |= info.enabled,
            None => mods_by_name.push(info),
        }
    }
    let mods = mods_by_name;

    Ok(profile.modpack.clone().map(|args| ModpackInfo {
        args,
        hexium_exclusive,
        mods,
    }))
}

/// Modpack Edition: the modpacks installed in the active profile that the
/// export page can be filled from (see [`super::from_pack`]).
#[command]
pub async fn get_installed_packs(app: AppHandle) -> Result<Vec<InstalledPack>> {
    // only hold the locks to find the packs, not while reading their files
    let (profile_dir, packs, game_slug) = {
        let manager = app.lock_manager();
        let thunderstore = app.lock_thunderstore();
        let profile = manager.active_profile();

        (
            profile.path.clone(),
            profile.top_pack_idents(&thunderstore),
            manager.active_game.slug.to_string(),
        )
    };

    let mut packs = super::from_pack::read_installed_packs(&profile_dir, &packs);

    // Modpack Edition: installing drops the zip's faq folder (its files land
    // loose in the pack's folder), so ask the pack's Hexium page which of
    // them are FAQ entries
    for pack in &mut packs {
        let url = format!(
            "https://{game_slug}.hexium.gg/mods/{}/{}",
            pack.author, pack.name
        );
        let html = match faq_client().get(&url).send().await {
            Ok(response) if response.status().is_success() => {
                response.text().await.unwrap_or_default()
            }
            Ok(_) => continue,
            Err(err) => {
                warn!("couldn't read {url} for its FAQ: {err}");
                continue;
            }
        };

        let names = super::from_pack::faq_names_from_page(&html, &pack.author, &pack.name);
        pack.faq_files = pack
            .root_files
            .iter()
            .filter(|path| {
                path.file_name()
                    .is_some_and(|file| names.iter().any(|name| name.eq_ignore_ascii_case(&file.to_string_lossy())))
            })
            .cloned()
            .collect();
    }

    Ok(packs)
}

fn faq_client() -> &'static reqwest::Client {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(15))
            .build()
            .expect("failed to build the HTTP client")
    })
}

/// Modpack Edition: copies files into the active profile's folder of extra
/// pack files (see [`super::from_pack::files_dir`]) and returns the copies.
#[command]
pub fn stage_pack_files(
    paths: Vec<PathBuf>,
    faq: Option<bool>,
    app: AppHandle,
) -> Result<Vec<PathBuf>> {
    let data_dir = app.lock_prefs().data_dir.to_path_buf();
    let profile_id = app.lock_manager().active_profile().id;
    let dir = super::from_pack::files_dir(&data_dir, profile_id);

    Ok(super::from_pack::stage_files_into(
        &paths,
        &dir,
        faq.unwrap_or(false),
    )?)
}

/// Modpack Edition: opens an extra pack file in its default app, to edit it.
#[command]
pub fn open_pack_file(path: PathBuf) -> Result<()> {
    open::that_detached(&path).fs_context("opening file", &path)?;
    Ok(())
}

#[command]
pub fn set_pack_args(args: ModpackArgs, app: AppHandle) -> Result<()> {
    let mut manager = app.lock_manager();

    let profile = manager.active_profile_mut();
    profile.modpack = Some(args);
    profile.save(&app, true)?;

    Ok(())
}

#[command]
pub fn export_pack(dir: PathBuf, args: ModpackArgs, app: AppHandle) -> Result<()> {
    let mut manager = app.lock_manager();
    let thunderstore = app.lock_thunderstore();

    let profile = manager.active_profile_mut();

    let mut path = dir;
    path.push(format!("{}-{}", args.name, args.version_number));
    path.add_extension("zip");

    debug!("exporting pack to {:?}", path);

    let file = fs::File::create(&path)
        .map(BufWriter::new)
        .context("failed to create file")?;
    profile.export_pack(&args, file, &thunderstore)?;

    debug!("taking snapshot of profile");

    if let Err(err) = profile.take_snapshot(&args, &thunderstore) {
        warn!("failed to take profile snapshot: {}", err);
    }

    open::that_detached(path).ok();

    Ok(())
}

#[command]
pub async fn upload_pack(args: ModpackArgs, app: AppHandle) -> Result<UploadSubmissionResult> {
    let (data, game, args, token) = {
        let manager = app.lock_manager();
        let thunderstore = app.lock_thunderstore();

        let profile = manager.active_profile();

        let token = thunderstore::token::get(args.backend)
            .context("failed to get thunderstore API token")?
            .ok_or(eyre!("no thunderstore API token found"))?;

        let mut data = Cursor::new(Vec::new());
        profile.export_pack(&args, &mut data, &thunderstore)?;

        if let Err(err) = profile.take_snapshot(&args, &thunderstore) {
            warn!("failed to take profile snapshot: {}", err);
        }

        (data, manager.active_game, args, token)
    };

    Ok(modpack::publish(&app, data.into_inner().into(), game, args, token).await?)
}

#[command]
pub fn copy_dependency_strings(app: AppHandle) -> Result<()> {
    let str = concat_dependency_strings(&app);

    app.clipboard()
        .write_text(str)
        .context("failed to write to clipboard")?;

    Ok(())
}

#[command]
pub fn export_dependency_strings(app: AppHandle, directory: PathBuf) -> Result<()> {
    let str = concat_dependency_strings(&app);

    let name = {
        let manager = app.lock_manager();
        manager.active_profile().name.clone()
    };

    let path = directory.join(name).with_extension("txt");

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).fs_context("creating parent directory", parent)?;
    }

    fs::write(&path, str).fs_context("writing mod list file", &directory)?;
    open::that_detached(&path).fs_context("opening mod list file", &directory)?;

    Ok(())
}

fn concat_dependency_strings(app: &AppHandle) -> String {
    let manager = app.lock_manager();

    manager
        .active_profile()
        .mods
        .iter()
        .map(|profile_mod| profile_mod.ident())
        .join("\n")
}

#[command]
pub fn copy_debug_info(app: AppHandle) -> Result<()> {
    let manager = app.lock_manager();
    let profile = manager.active_profile();

    let log = profile
        .log_path()
        .and_then(|path| fs::read_to_string(path).map_err(|err| eyre!(err)));

    let mods = profile
        .mods
        .iter()
        .map(|profile_mod| {
            let source = match &profile_mod.kind {
                ProfileModKind::Thunderstore(ts_mod) => &ts_mod.id.backend.to_string(),
                ProfileModKind::Local(_) => "local",
            };

            let ident = profile_mod.ident();

            format!(
                "{} by {} v{} [{}]",
                ident.name(),
                ident.owner(),
                ident.version(),
                source
            )
        })
        .sorted()
        .join("\n");

    let content = format!(
        "OS: {}\nGale version: {}\n\nMods ({}):\n{}\n\nLatest log:\n{}",
        std::env::consts::OS,
        env!("CARGO_PKG_VERSION"),
        profile.mods.len(),
        mods,
        match log {
            Ok(log) => log,
            Err(err) => format!("failed to read log: {err}"),
        }
    );

    app.clipboard()
        .write_text(content)
        .context("failed to write to clipboard")?;

    Ok(())
}

#[command]
pub fn generate_changelog(mut args: ModpackArgs, all: bool, app: AppHandle) -> Result<String> {
    let manager = app.lock_manager();
    let thunderstore = app.lock_thunderstore();

    if all {
        let changelog = changelog::generate_all(
            &args,
            manager.active_profile(),
            manager.active_game().game,
            &thunderstore,
        )?;

        Ok(changelog)
    } else {
        changelog::generate_latest(
            &mut args,
            manager.active_profile(),
            manager.active_game().game,
            &thunderstore,
        )?;

        Ok(args.changelog)
    }
}

#[command]
pub fn list_export_files(app: AppHandle) -> Result<Vec<ExportFile>> {
    let mut manager = app.lock_manager();
    let profile = manager.active_profile_mut();

    super::refresh_excluded_export_files(profile)?;
    profile.save(&app, false)?;

    let files = super::list_export_files(profile).collect::<eyre::Result<Vec<_>>>()?;

    Ok(files)
}

#[command]
pub fn set_excluded_export_files(app: AppHandle, excluded_files: HashSet<PathBuf>) -> Result<()> {
    let mut manager = app.lock_manager();
    let profile = manager.active_profile_mut();

    profile.excluded_export_files = excluded_files;
    profile.save(&app, false)?;

    Ok(())
}
