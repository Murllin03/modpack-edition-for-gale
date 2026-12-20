//! Modpack Edition: admin-only mods.
//!
//! A modpack can list mods only its admins need (server commands, world
//! editing, building tools...) in its manifest.json, with exact versions:
//!
//! ```json
//! "admin_mods": ["JereKuusela-Server_devcommands-1.94.0", "Azumatt-InfinityHammer-1.4.0"]
//! ```
//!
//! They're not in `dependencies`, so players never download them and other
//! mod managers ignore the list. Right-clicking the pack offers to install
//! them at those versions; once installed, a pack update moves them to the
//! versions the new release lists, and doesn't offer to remove them when
//! they've left `dependencies` for this list.
//!
//! The list is read from the pack's saved manifest: the copy in the mod
//! cache, else the one in the profile's pack folder.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use eyre::OptionExt;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, command};
use tracing::{info, warn};
use uuid::Uuid;

use super::{Profile, ProfileMod, install::ModInstall};
use crate::{
    state::ManagerExt,
    thunderstore::{BorrowedMod, FromBackend, Thunderstore, VersionIdent},
    util::cmd::Result,
};

pub const MANIFEST_KEY: &str = "admin_mods";

#[derive(Deserialize, Default)]
struct Manifest {
    #[serde(default)]
    admin_mods: Vec<String>,
}

/// The `manifest.json` in `dir` or a folder below it.
fn find_manifest(dir: &Path, folder_name: Option<&str>) -> Option<PathBuf> {
    walkdir::WalkDir::new(dir)
        .max_depth(4)
        .into_iter()
        .filter_map(|entry| entry.ok())
        .find(|entry| {
            entry.file_type().is_file()
                && entry.file_name() == "manifest.json"
                && folder_name.is_none_or(|name| {
                    entry
                        .path()
                        .parent()
                        .and_then(Path::file_name)
                        .is_some_and(|parent| parent.to_string_lossy().eq_ignore_ascii_case(name))
                })
        })
        .map(|entry| entry.into_path())
}

fn read_list(path: &Path) -> Option<Vec<String>> {
    let text = std::fs::read_to_string(path).ok()?;
    let manifest: Manifest = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .inspect_err(|err| warn!("can't read {}: {err}", path.display()))
        .ok()?;
    Some(manifest.admin_mods)
}

/// The admin mods `pack` lists, as written (`Owner-Name-1.2.3`, or
/// `Owner-Name` for the newest version). Empty if its manifest isn't saved.
///
/// `profile_dir` is a fallback for the installed version only: the pack's
/// folder in the profile has that version's manifest.
pub fn listed(pack: &VersionIdent, cache_dir: &Path, profile_dir: Option<&Path>) -> Vec<String> {
    let cached = cache_dir.join(pack.full_name()).join(pack.version());
    if let Some(list) = find_manifest(&cached, None).and_then(|path| read_list(&path)) {
        return list;
    }

    profile_dir
        .and_then(|dir| find_manifest(dir, Some(pack.full_name())))
        .and_then(|path| read_list(&path))
        .unwrap_or_default()
}

/// `Owner-Name` of an entry, lowercase.
pub fn entry_name(entry: &str) -> String {
    let entry = entry.trim();
    match entry.rsplit_once('-') {
        Some((rest, version)) if semver::Version::parse(version).is_ok() => rest,
        _ => entry,
    }
    .to_lowercase()
}

/// One admin mod a pack lists.
pub struct AdminMod<'a> {
    pub entry: String,
    /// The version to install: the one listed, or the newest if none is.
    /// `None` if it can't be found.
    pub target: Option<BorrowedMod<'a>>,
    /// The copy the profile has, from either site.
    pub installed: Option<&'a ProfileMod>,
}

impl AdminMod<'_> {
    /// Missing, or installed at another version than the pack lists.
    pub fn needs_install(&self) -> bool {
        let Some(target) = &self.target else {
            return false;
        };

        match self.installed {
            None => true,
            Some(installed) => installed.ident().version() != target.ident().version(),
        }
    }
}

impl Profile {
    /// Modpack Edition: the installed copy of a mod, by `Owner-Name`, from
    /// either site.
    pub(crate) fn mod_by_name(&self, full_name: &str) -> Option<&ProfileMod> {
        self.mods.iter().find(|profile_mod| {
            profile_mod
                .as_thunderstore()
                .is_some_and(|(ts_mod, _)| ts_mod.ident.full_name().eq_ignore_ascii_case(full_name))
        })
    }

    /// Modpack Edition: the admin mods `pack` lists (see [`self`]).
    pub fn admin_mods<'a>(
        &'a self,
        pack: BorrowedMod<'_>,
        thunderstore: &'a Thunderstore,
        cache_dir: &Path,
    ) -> Vec<AdminMod<'a>> {
        let installed_version = self
            .get_mod_ok(pack.package.uuid)
            .and_then(ProfileMod::as_thunderstore)
            .is_some_and(|(ts_mod, _)| ts_mod.id.version_uuid == pack.version.uuid);
        let profile_dir = installed_version.then_some(self.path.as_path());

        let from = FromBackend::Prefer(pack.package.backend);
        let mut seen = HashSet::new();

        listed(pack.ident(), cache_dir, profile_dir)
            .into_iter()
            .filter(|entry| seen.insert(entry_name(entry)))
            .map(|entry| {
                let target = match entry.trim().parse::<VersionIdent>() {
                    Ok(ident) if semver::Version::parse(ident.version()).is_ok() => {
                        thunderstore.find_ident(&ident, from).ok()
                    }
                    _ => thunderstore
                        .find_package(entry.trim(), from)
                        .ok()
                        .map(BorrowedMod::latest),
                };
                if target.is_none() {
                    warn!(%entry, pack = %pack.ident(), "admin mod not found");
                }

                let installed = self.mod_by_name(&entry_name(&entry));
                AdminMod {
                    entry,
                    target,
                    installed,
                }
            })
            .collect()
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FrontendAdminMod {
    /// As the manifest lists it.
    entry: String,
    name: String,
    /// The version that would be installed.
    version: Option<String>,
    installed_version: Option<String>,
    found: bool,
    needs_install: bool,
}

/// The admin mods the given installed modpack lists, and where the profile
/// stands with each.
#[command]
pub fn get_admin_mods(pack_uuid: Uuid, app: AppHandle) -> Result<Vec<FrontendAdminMod>> {
    let cache_dir = app.lock_prefs().cache_dir();
    let manager = app.lock_manager();
    let thunderstore = app.lock_thunderstore();
    let profile = manager.active_profile();

    let (ts_mod, _) = profile
        .get_mod(pack_uuid)?
        .as_thunderstore()
        .ok_or_eyre("not a modpack")?;
    let pack = ts_mod.id.borrow(&thunderstore)?;

    Ok(profile
        .admin_mods(pack, &thunderstore, &cache_dir)
        .into_iter()
        .map(|admin| {
            let name = admin
                .target
                .map(|target| target.package.name().replace('_', " "))
                .unwrap_or_else(|| entry_name(&admin.entry));
            FrontendAdminMod {
                needs_install: admin.needs_install(),
                name,
                version: admin.target.map(|target| target.ident().version().to_owned()),
                installed_version: admin
                    .installed
                    .map(|installed| installed.ident().version().to_owned()),
                found: admin.target.is_some(),
                entry: admin.entry,
            }
        })
        .collect())
}

/// Installs the admin mods the given modpack lists that the profile is
/// missing or has at another version. Returns how many were installed.
#[command]
pub async fn install_admin_mods(pack_uuid: Uuid, app: AppHandle) -> Result<usize> {
    super::server::ensure_active_profile_unlocked(&app)?;

    let cache_dir = app.lock_prefs().cache_dir();
    let (profile_id, installs) = {
        let manager = app.lock_manager();
        let thunderstore = app.lock_thunderstore();
        let profile = manager.active_profile();

        let (ts_mod, _) = profile
            .get_mod(pack_uuid)?
            .as_thunderstore()
            .ok_or_eyre("not a modpack")?;
        let pack = ts_mod.id.borrow(&thunderstore)?;
        if !pack.package.is_modpack() {
            return Err(eyre::eyre!("{} is not a modpack", pack.ident()).into());
        }

        let installs: Vec<ModInstall> = profile
            .admin_mods(pack, &thunderstore, &cache_dir)
            .into_iter()
            .filter(AdminMod::needs_install)
            .filter_map(|admin| admin.target)
            .map(|target| {
                info!(admin_mod = %target.ident(), pack = %pack.ident(), "installing admin mod");
                ModInstall::new(target).as_pinned()
            })
            .collect();

        (profile.id, installs)
    };

    let count = installs.len();
    if count > 0 {
        super::update::install_pinned(installs, profile_id, &app).await?;
    }

    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_entries() {
        assert_eq!(entry_name("JereKuusela-Server_devcommands-1.94.0"), "jerekuusela-server_devcommands");
        assert_eq!(entry_name(" Azumatt-InfinityHammer "), "azumatt-infinityhammer");
    }

    #[test]
    fn reads_the_saved_list() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        let pack = VersionIdent::new("Owner", "Pack", "1.0.1");
        let dir = cache.join("Owner-Pack/1.0.1/BepInEx/plugins/Owner-Pack");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("manifest.json"),
            "\u{feff}{\"name\":\"Pack\",\"admin_mods\":[\"A-B-1.0.0\",\"C-D\"]}",
        )
        .unwrap();

        assert_eq!(listed(&pack, &cache, None), vec!["A-B-1.0.0", "C-D"]);

        // not cached: the profile's pack folder
        let profile = tmp.path().join("profile");
        let folder = profile.join("BepInEx/plugins/Owner-Pack");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("manifest.json"), "{\"admin_mods\":[\"E-F-2.0.0\"]}").unwrap();
        let other = VersionIdent::new("Owner", "Pack", "1.0.2");
        assert_eq!(listed(&other, &cache, Some(&profile)), vec!["E-F-2.0.0"]);
        assert!(listed(&other, &cache, None).is_empty());
    }
}
