//! Modpack Edition: copying a mod from the active profile to another one.
//!
//! A downloaded mod is installed in the other profile at the same version,
//! with the dependencies it's missing there, at the versions the active
//! profile has. A local mod (imported from a
//! file) can't be downloaded again, so its files are copied. The mod's config
//! isn't copied, and the other profile's stays as it is.

use std::{
    collections::{HashSet, VecDeque},
    fs,
    path::{Path, PathBuf},
};

use eyre::{Context, Result, ensure};
use serde::Serialize;
use tauri::{AppHandle, command};
use tracing::info;
use uuid::Uuid;
use walkdir::WalkDir;

use super::{
    LocalMod, Profile, ProfileMod, ProfileModKind, ThunderstoreMod,
    install::{InstallOptions, InstallResultExt, ModInstall},
    server,
};
use crate::{
    state::ManagerExt,
    thunderstore::{Backend, BorrowedMod, FromBackend, Thunderstore, VersionIdent},
    util,
};

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase", tag = "type")]
pub enum CopyResult {
    Done,
    /// The user cancelled the download.
    Cancelled,
    /// The other profile already has the mod; nothing was changed.
    #[serde(rename_all = "camelCase")]
    Exists {
        /// The version it has. `None` for a local mod without one.
        version: Option<String>,
        /// Whether it's the same download, so there's nothing to replace.
        same: bool,
    },
}

/// Copies a mod of the active profile to the profile `target_id`.
///
/// If that profile already has the mod, it's only replaced if `replace` is set.
#[command]
pub async fn copy_mod_to_profile(
    uuid: Uuid,
    target_id: i64,
    replace: bool,
    app: AppHandle,
) -> util::cmd::Result<CopyResult> {
    server::ensure_profile_unlocked(&app, target_id)?;

    let (source_id, profile_mod) = {
        let manager = app.lock_manager();
        let source = manager.active_profile();
        let (_, target) = manager.profile_by_id(target_id)?;

        if source.id == target.id {
            return Err(eyre::eyre!("the mod is already in this profile").into());
        }
        if target.missing {
            return Err(eyre::eyre!("the folder of profile {} is missing", target.name).into());
        }

        let profile_mod = source.get_mod(uuid)?.clone();

        if let Some(existing) = target.copy_of(&profile_mod) {
            let same = is_same_download(existing, &profile_mod);
            if same || !replace {
                let version = existing.ident().version().to_owned();
                return Ok(CopyResult::Exists {
                    version: (!version.is_empty()).then_some(version),
                    same,
                });
            }
        }

        info!(name = %profile_mod.full_name(), from = %source.name, to = %target.name, "copying mod");
        (source.id, profile_mod)
    };

    let ProfileMod { enabled, kind, .. } = profile_mod;
    let result = match kind {
        ProfileModKind::Thunderstore(ts_mod) => {
            copy_thunderstore(ts_mod, source_id, enabled, target_id, &app).await?
        }
        ProfileModKind::Local(local_mod) => {
            copy_local(*local_mod, source_id, enabled, target_id, &app).await?
        }
    };

    Ok(result)
}

/// Whether both are the same version of the same mod, so that replacing one
/// with the other changes nothing. Never true for local mods: a rebuilt one
/// often keeps its version.
fn is_same_download(a: &ProfileMod, b: &ProfileMod) -> bool {
    match (a.as_thunderstore(), b.as_thunderstore()) {
        (Some((a, _)), Some((b, _))) => a.ident == b.ident,
        _ => false,
    }
}

impl Profile {
    /// This profile's own copy of another profile's mod, at any version. For
    /// a downloaded mod, that includes one from the other site.
    fn copy_of(&self, other: &ProfileMod) -> Option<&ProfileMod> {
        match &other.kind {
            ProfileModKind::Thunderstore(ts_mod) => self
                .get_mod_ok(ts_mod.id.package_uuid)
                .or_else(|| self.mod_by_name(ts_mod.ident.full_name())),
            // a local mod gets a new uuid on every import, and its name
            // decides the folder it's installed in
            ProfileModKind::Local(local_mod) => self.mods.iter().find(|profile_mod| {
                profile_mod
                    .as_local()
                    .is_some_and(|(other, _)| other.name.eq_ignore_ascii_case(&local_mod.name))
            }),
        }
    }
}

/// The dependencies `target` is missing, parents first. Each is at the version
/// `source` has, since that's the one the copied mod is used with, unless it's
/// older than required.
fn missing_deps<'a>(
    dependencies: impl IntoIterator<Item = (&'a VersionIdent, Backend)>,
    source: &Profile,
    target: &Profile,
    thunderstore: &'a Thunderstore,
) -> Vec<BorrowedMod<'a>> {
    let mut queue: VecDeque<_> = dependencies.into_iter().collect();
    let mut visited: HashSet<&str> = queue.iter().map(|(ident, _)| ident.full_name()).collect();
    let mut missing = Vec::new();

    while let Some((ident, backend)) = queue.pop_front() {
        let required = thunderstore
            .find_ident(ident, FromBackend::Prefer(backend))
            .ok();
        let used = source
            .mod_by_name(ident.full_name())
            .and_then(ProfileMod::as_thunderstore)
            .and_then(|(ts_mod, _)| ts_mod.id.borrow(thunderstore).ok());

        let dep = match (used, required) {
            (Some(used), Some(required))
                if used.version.parsed_version() < required.version.parsed_version() =>
            {
                required
            }
            (Some(used), _) => used,
            (None, Some(required)) => required,
            (None, None) => continue,
        };

        for (ident, backend) in dep.dependencies() {
            if visited.insert(ident.full_name()) {
                queue.push_back((ident, backend));
            }
        }

        if target.mod_by_name(ident.full_name()).is_none() {
            missing.push(dep);
        }
    }

    missing
}

async fn copy_thunderstore(
    ts_mod: ThunderstoreMod,
    source_id: i64,
    enabled: bool,
    target_id: i64,
    app: &AppHandle,
) -> Result<CopyResult> {
    let data_dir = app.lock_prefs().data_dir.to_path_buf();
    let wanted = ts_mod.ident.clone();
    let root = ts_mod.id.package_uuid;

    let (installs, pins, existing) = {
        let manager = app.lock_manager();
        let thunderstore = app.lock_thunderstore();
        let (_, source) = manager.profile_by_id(source_id)?;
        let (_, target) = manager.profile_by_id(target_id)?;

        let borrowed = ts_mod.id.borrow(&thunderstore)?;
        let mut install = ModInstall::new(borrowed).with_state(enabled);

        // keep the place of the copy it replaces
        let existing = target
            .mod_by_name(wanted.full_name())
            .map(|existing| (existing.uuid(), existing.install_time));
        if let Some((uuid, install_time)) = existing {
            install = install
                .with_index(target.index_of(uuid)?)
                .with_time(install_time);
        }

        // copying a modpack brings its mods at the versions it pins
        let mut installs = vec![install];
        if !borrowed.package.is_modpack() {
            installs.extend(
                missing_deps(borrowed.dependencies(), source, target, &thunderstore)
                    .into_iter()
                    .map(ModInstall::from),
            );
        }
        let pins = target.add_modpack_pins(&mut installs, &thunderstore, &data_dir)?;

        (installs, pins, existing.map(|(uuid, _)| uuid))
    };

    let mut options = InstallOptions::default()
        .upgrade_outdated_deps()
        .skip_missing(pins.left_out)
        .hold(pins.held)
        .before_install(Box::new(move |install, profile| {
            // the copy being replaced (which may be from the other site), or
            // the old version of a dependency
            if install.uuid() == root
                && let Some(existing) = existing
                && profile.has_mod(existing)
            {
                profile
                    .force_remove_mod(existing)
                    .context("failed to remove existing version")?;
            }
            if profile.has_mod(install.uuid()) {
                profile
                    .force_remove_mod(install.uuid())
                    .context("failed to remove existing version")?;
            }

            Ok(())
        }));
    if existing.is_some() {
        // a rollback would remove the mod without bringing the old copy back
        options = options.cancel_individually();
    }

    app.install_queue()
        .install_with_deps(installs, target_id, options, true, app)?
        .await
        .ignore_cancel()?;

    let manager = app.lock_manager();
    let (_, target) = manager.profile_by_id(target_id)?;
    let copied = target
        .get_mod_ok(root)
        .is_some_and(|profile_mod| *profile_mod.ident() == wanted);

    Ok(if copied {
        CopyResult::Done
    } else {
        CopyResult::Cancelled
    })
}

async fn copy_local(
    local_mod: LocalMod,
    source_id: i64,
    enabled: bool,
    target_id: i64,
    app: &AppHandle,
) -> Result<CopyResult> {
    // next to the profiles rather than in the system's temp folder, since the
    // files are hard linked from there
    let temp_dir = app.lock_prefs().data_dir.join("temp");
    fs::create_dir_all(&temp_dir).context("failed to create temporary directory")?;
    let staged = tempfile::tempdir_in(temp_dir).context("failed to create temporary directory")?;

    let (source_path, missing) = {
        let manager = app.lock_manager();
        let thunderstore = app.lock_thunderstore();
        let (_, target) = manager.profile_by_id(target_id)?;
        let (_, source) = manager.profile_by_id(source_id)?;

        stage_files(source, &local_mod.name, enabled, staged.path())?;

        let profile_mod = source.get_mod(local_mod.uuid)?;
        let dependencies = profile_mod
            .direct_dependencies(&thunderstore)
            .unwrap_or_default()
            .iter()
            .map(|ident| (ident, profile_mod.backend()));
        let mut missing: Vec<ModInstall> =
            missing_deps(dependencies, source, target, &thunderstore)
                .into_iter()
                .map(ModInstall::from)
                .collect();
        missing.reverse(); // dependencies of dependencies first

        (source.path.clone(), missing)
    };

    if !missing.is_empty() {
        let uuids: Vec<Uuid> = missing.iter().map(ModInstall::uuid).collect();
        app.install_queue()
            .install(missing, target_id, InstallOptions::default(), app)
            .await
            .ignore_cancel()
            .context("failed to install dependencies")?;

        let manager = app.lock_manager();
        let (_, target) = manager.profile_by_id(target_id)?;
        if !uuids.iter().all(|uuid| target.has_mod(*uuid)) {
            return Ok(CopyResult::Cancelled);
        }
    }

    let mut manager = app.lock_manager();
    let (_, target) = manager.profile_by_id_mut(target_id)?;
    add_local(local_mod, enabled, &source_path, staged.path(), target)?;
    target.save(app, true)?;

    Ok(CopyResult::Done)
}

/// Copies the files a mod has in `source` to `dest`, at the same relative
/// paths. A disabled mod's files lose the `.old` extension that disables them.
fn stage_files(source: &Profile, package_name: &str, enabled: bool, dest: &Path) -> Result<()> {
    let installer = source.game.mod_loader.installer_for(package_name);

    let mut count = 0;
    for path in installer.installed_paths(package_name, source)? {
        // a single file of a disabled mod
        let path = if path.exists() {
            path
        } else {
            let mut old = path;
            old.add_extension("old");
            old
        };
        if !path.exists() {
            continue; // most mods only use some of the folders
        }

        for entry in WalkDir::new(&path) {
            let entry = entry?;
            if entry.file_type().is_dir() {
                continue;
            }

            let mut relative: PathBuf = entry
                .path()
                .strip_prefix(&source.path)
                .context("mod file is outside of the profile")?
                .to_owned();
            if !enabled && relative.extension().is_some_and(|ext| ext == "old") {
                relative.set_extension("");
            }

            let staged = dest.join(relative);
            fs::create_dir_all(staged.parent().unwrap())
                .context("failed to create temporary directory")?;
            fs::copy(entry.path(), &staged)
                .with_context(|| format!("failed to copy {}", entry.path().display()))?;
            count += 1;
        }
    }

    ensure!(count > 0, "the files of {package_name} were not found");

    Ok(())
}

/// Installs a local mod from its staged files, replacing the copy `target` has.
fn add_local(
    mut local_mod: LocalMod,
    enabled: bool,
    source_path: &Path,
    staged: &Path,
    target: &mut Profile,
) -> Result<()> {
    let uuid = Uuid::new_v4();
    let name = local_mod.name.clone();

    // the icon is read from the profile it's installed in
    local_mod.icon = local_mod.icon.map(|icon| {
        icon.strip_prefix(source_path)
            .map(|relative| target.path.join(relative))
            .unwrap_or(icon.clone())
    });
    local_mod.uuid = uuid;
    let profile_mod = ProfileMod::new_local(local_mod);

    let existing = target.copy_of(&profile_mod).map(ProfileMod::uuid);
    let index = match existing {
        Some(existing) => {
            let index = target.index_of(existing)?;
            target
                .force_remove_mod(existing)
                .context("failed to remove existing version")?;
            index
        }
        None => target.mods.len(),
    };

    let mut installer = target.game.mod_loader.installer_for(&name);
    installer
        .install(staged, &name, target)
        .context("failed to install files")?;

    target.mods.insert(index, profile_mod);
    if !enabled {
        target.force_toggle_mod(uuid)?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};

    use super::*;
    use crate::{config::ConfigCache, game};

    fn profile(id: i64, path: &Path) -> Profile {
        Profile {
            id,
            name: format!("Profile {id}"),
            path: path.to_owned(),
            mods: Vec::new(),
            game: game::from_slug("valheim").unwrap(),
            ignored_version_updates: HashSet::new(),
            ignored_package_updates: HashSet::new(),
            config_cache: ConfigCache::default(),
            linked_config: HashMap::new(),
            modpack: None,
            sync: None,
            custom_args: String::new(),
            server_settings: None,
            missing: false,
            excluded_export_files: HashSet::new(),
        }
    }

    fn local(name: &str) -> LocalMod {
        LocalMod {
            name: name.to_owned(),
            uuid: Uuid::new_v4(),
            ..Default::default()
        }
    }

    fn write(path: PathBuf, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn copy(local_mod: &LocalMod, enabled: bool, source: &Profile, target: &mut Profile) {
        let staged = tempfile::tempdir().unwrap();
        stage_files(source, &local_mod.name, enabled, staged.path()).unwrap();
        add_local(
            local_mod.clone(),
            enabled,
            &source.path,
            staged.path(),
            target,
        )
        .unwrap();
    }

    #[test]
    fn copies_a_local_mod() {
        let tmp = tempfile::tempdir().unwrap();
        let source = profile(1, &tmp.path().join("a"));
        let mut target = profile(2, &tmp.path().join("b"));
        fs::create_dir_all(&target.path).unwrap();

        let plugin = source.path.join("BepInEx/plugins/MyMod");
        write(plugin.join("MyMod.dll"), "new");
        write(plugin.join("assets/data.txt"), "data");
        write(source.path.join("BepInEx/patchers/MyMod/patch.dll"), "patch");
        write(source.path.join("BepInEx/plugins/Other/Other.dll"), "other");

        let mut local_mod = local("MyMod");
        local_mod.icon = Some(plugin.join("icon.png"));
        copy(&local_mod, true, &source, &mut target);

        let copied = target.path.join("BepInEx/plugins/MyMod");
        assert_eq!(fs::read_to_string(copied.join("MyMod.dll")).unwrap(), "new");
        assert!(copied.join("assets/data.txt").exists());
        assert!(target.path.join("BepInEx/patchers/MyMod/patch.dll").exists());
        assert!(!target.path.join("BepInEx/plugins/Other").exists());

        let (entry, enabled) = target.mods[0].as_local().unwrap();
        assert!(enabled);
        assert_ne!(entry.uuid, local_mod.uuid);
        assert_eq!(entry.icon, Some(copied.join("icon.png")));

        // changing one copy leaves the other alone
        fs::write(copied.join("MyMod.dll"), "edited").unwrap();
        assert_eq!(fs::read_to_string(plugin.join("MyMod.dll")).unwrap(), "new");
    }

    #[test]
    fn replaces_an_old_copy_in_place() {
        let tmp = tempfile::tempdir().unwrap();
        let source = profile(1, &tmp.path().join("a"));
        let mut target = profile(2, &tmp.path().join("b"));

        write(source.path.join("BepInEx/plugins/MyMod/MyMod.dll"), "new");
        write(target.path.join("BepInEx/plugins/MyMod/MyMod.dll"), "old");
        write(target.path.join("BepInEx/plugins/MyMod/gone.dll"), "old");
        target.mods.push(ProfileMod::new_local(local("MyMod")));
        target.mods.push(ProfileMod::new_local(local("Last")));

        copy(&local("MyMod"), true, &source, &mut target);

        let dir = target.path.join("BepInEx/plugins/MyMod");
        assert_eq!(fs::read_to_string(dir.join("MyMod.dll")).unwrap(), "new");
        assert!(!dir.join("gone.dll").exists());
        assert_eq!(target.mods.len(), 2);
        assert_eq!(target.mods[0].full_name(), "MyMod");
    }

    #[test]
    fn a_disabled_mod_stays_disabled() {
        let tmp = tempfile::tempdir().unwrap();
        let source = profile(1, &tmp.path().join("a"));
        let mut target = profile(2, &tmp.path().join("b"));
        fs::create_dir_all(&target.path).unwrap();

        write(source.path.join("BepInEx/plugins/MyMod/MyMod.dll.old"), "x");
        copy(&local("MyMod"), false, &source, &mut target);

        let dir = target.path.join("BepInEx/plugins/MyMod");
        assert!(dir.join("MyMod.dll.old").exists());
        assert!(!dir.join("MyMod.dll").exists());
        assert!(!target.mods[0].enabled);
    }

    #[test]
    fn missing_files_are_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        let source = profile(1, &tmp.path().join("a"));
        assert!(stage_files(&source, "Gone", true, &tmp.path().join("staged")).is_err());
    }
}
