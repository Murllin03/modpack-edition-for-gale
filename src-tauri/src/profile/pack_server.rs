//! Modpack Edition: server details a modpack carries in its own manifest.
//!
//! A pack can name the server it's made for by adding a `server` object to
//! its manifest.json, next to `dependencies`:
//!
//! ```json
//! "server": {
//!   "name": "Example Server",
//!   "address": "SERVER_IP:PORT",
//!   "discord": "https://discord.gg/...",
//!   "allowed_client_mods": ["Azumatt-Where_You_At"],
//!   "blocked_client_mods": ["JereKuusela-Server_devcommands"]
//! }
//! ```
//!
//! Every field is optional. Like the optional list, it's read from the pack's
//! zip when a version is downloaded and stored per version, in
//! `<data dir>/modpack-server.json`. The Server page shows one card per
//! installed modpack: the pack's README and CHANGELOG supply known issues and
//! news, its newest version is the version to be on, and these details add
//! the live status and the client-mod rules.

use std::{
    collections::HashMap,
    fs,
    io::{Read, Seek},
    path::{Path, PathBuf},
    sync::Mutex,
};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, command};
use tracing::{info, warn};
use uuid::Uuid;
use zip::ZipArchive;

use crate::{
    state::ManagerExt,
    thunderstore::{Backend, VersionIdent},
    util::cmd::Result,
};

const FILE_NAME: &str = "modpack-server.json";
const MANIFEST_KEY: &str = "server";

/// Pack version (`Owner-Name-1.2.3`) → its manifest's `server` object.
type Store = HashMap<String, serde_json::Value>;

static STORE: Mutex<Option<(PathBuf, Store)>> = Mutex::new(None);

fn with_store<R>(data_dir: &Path, f: impl FnOnce(&mut Store) -> R) -> R {
    let path = data_dir.join(FILE_NAME);
    let mut store = STORE.lock().unwrap_or_else(|poison| poison.into_inner());

    if store.as_ref().is_none_or(|(loaded, _)| *loaded != path) {
        let entries = fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        *store = Some((path, entries));
    }

    let (_, entries) = store.as_mut().unwrap();
    f(entries)
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all(serialize = "camelCase", deserialize = "snake_case"))]
pub struct ServerInfo {
    pub name: Option<String>,
    pub address: Option<String>,
    pub discord: Option<String>,
    #[serde(default)]
    pub allowed_client_mods: Vec<String>,
    #[serde(default)]
    pub blocked_client_mods: Vec<String>,
}

/// Reads the `server` object from a downloaded package's manifest.json and
/// stores it for this version. Packages without one are forgotten.
pub fn record<R: Read + Seek>(ident: &VersionIdent, archive: &mut ZipArchive<R>, data_dir: &Path) {
    let server = read_manifest(archive).filter(serde_json::Value::is_object);
    let key = ident.to_string();

    if let Some(server) = &server {
        info!(pack = %ident, %server, "modpack names its server");
    }

    with_store(data_dir, |entries| {
        let changed = match server {
            Some(server) => entries.insert(key, server.clone()).as_ref() != Some(&server),
            None => entries.remove(&key).is_some(),
        };

        if changed {
            let path = data_dir.join(FILE_NAME);
            let result = serde_json::to_string_pretty(entries)
                .map_err(eyre::Error::from)
                .and_then(|text| fs::write(&path, text).map_err(eyre::Error::from));
            if let Err(err) = result {
                warn!("failed to save {}: {:#}", path.display(), err);
            }
        }
    });
}

fn read_manifest<R: Read + Seek>(archive: &mut ZipArchive<R>) -> Option<serde_json::Value> {
    let mut text = String::new();
    archive
        .by_name("manifest.json")
        .ok()?
        .read_to_string(&mut text)
        .ok()?;

    let mut manifest: serde_json::Value =
        serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    Some(manifest.get_mut(MANIFEST_KEY)?.take())
}

fn server_info(key: &str, data_dir: &Path) -> Option<ServerInfo> {
    with_store(data_dir, |entries| {
        let value = entries.get(key)?.clone();
        serde_json::from_value(value)
            .inspect_err(|err| warn!(pack = key, "invalid server details: {err}"))
            .ok()
    })
}

/// The server details a pack version carries: its own, else (for a pack
/// inside it) a nested pack's.
fn pack_server_info(
    pack: crate::thunderstore::BorrowedMod<'_>,
    thunderstore: &crate::thunderstore::Thunderstore,
    data_dir: &Path,
) -> Option<ServerInfo> {
    server_info(&pack.version.ident.to_string(), data_dir).or_else(|| {
        super::Profile::modpack_pins(pack, thunderstore)
            .into_iter()
            .filter(|pin| pin.package.is_modpack())
            .find_map(|pin| server_info(&pin.ident().to_string(), data_dir))
    })
}

impl super::Profile {
    /// Modpack Edition: the mods the installed packs' servers accept
    /// (`allowed_client_mods`) that the profile doesn't have, for the mod
    /// list to offer: at the version an entry names, else the newest. Each
    /// comes with its pack's name. Entries that can't be found are returned
    /// apart, as written.
    pub fn approved_available<'a>(
        &self,
        thunderstore: &'a crate::thunderstore::Thunderstore,
        data_dir: &Path,
    ) -> (Vec<(crate::thunderstore::BorrowedMod<'a>, String)>, Vec<String>) {
        use crate::thunderstore::{BorrowedMod, FromBackend};

        // the packs' own optional mods are offered as those
        let mut seen: std::collections::HashSet<String> = self
            .optional_available(thunderstore, data_dir)
            .iter()
            .map(|(pin, _)| pin.package.full_name().to_lowercase())
            .collect();
        let mut available = Vec::new();
        let mut missing = Vec::new();

        for pack in self.top_packs(thunderstore) {
            let Some(info) = pack_server_info(pack, thunderstore, data_dir) else {
                continue;
            };
            let from = FromBackend::Prefer(pack.package.backend);

            for entry in &info.allowed_client_mods {
                let name = super::admin::entry_name(entry);
                if self.mod_by_name(&name).is_some() || !seen.insert(name) {
                    continue;
                }

                let found = match entry.trim().parse::<VersionIdent>() {
                    Ok(ident) if semver::Version::parse(ident.version()).is_ok() => {
                        thunderstore.find_ident(&ident, from).ok()
                    }
                    _ => thunderstore
                        .find_package(entry.trim(), from)
                        .ok()
                        .map(BorrowedMod::latest),
                };

                match found {
                    Some(found) if !found.package.is_modpack() => {
                        available.push((found, pack.package.name().replace('_', " ")))
                    }
                    Some(_) => (),
                    None => missing.push(entry.trim().to_owned()),
                }
            }
        }

        (available, missing)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackServer {
    name: String,
    /// `Owner-Name`
    full_name: String,
    package_uuid: Uuid,
    backend: Backend,
    installed_version: String,
    installed_version_uuid: Uuid,
    latest_version: String,
    latest_version_uuid: Uuid,
    /// From the installed version's manifest, else the newest version's.
    server: Option<ServerInfo>,
}

/// The modpacks the active profile has, each with the server it names, if any.
///
/// Only packs installed for their own sake are listed, main pack first: a pack
/// that came inside another pack is part of that one. If the outer pack names
/// no server, a server named by a pack inside it is used.
#[command]
pub fn get_pack_servers(app: AppHandle) -> Result<Vec<PackServer>> {
    let data_dir = app.lock_prefs().data_dir.to_path_buf();
    let manager = app.lock_manager();
    let thunderstore = app.lock_thunderstore();
    let profile = manager.active_profile();

    let packs = profile
        .top_packs(&thunderstore)
        .into_iter()
        .map(|installed| {
            let package = installed.package;
            let latest = package.latest_released();

            let server = server_info(&installed.version.ident.to_string(), &data_dir)
                .or_else(|| server_info(&latest.ident.to_string(), &data_dir))
                .or_else(|| {
                    super::Profile::modpack_pins(installed, &thunderstore)
                        .into_iter()
                        .filter(|pin| pin.package.is_modpack())
                        .find_map(|pin| server_info(&pin.ident().to_string(), &data_dir))
                });

            PackServer {
                name: package.name().replace('_', " "),
                full_name: package.full_name().to_owned(),
                package_uuid: package.uuid,
                backend: package.backend,
                installed_version: installed.version.ident.version().to_owned(),
                installed_version_uuid: installed.version.uuid,
                latest_version: latest.ident.version().to_owned(),
                latest_version_uuid: latest.uuid,
                server,
            }
        })
        .collect();

    Ok(packs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_manifest_fields() {
        let value = serde_json::json!({
            "name": "Example Server",
            "address": "1.2.3.4:2456",
            "allowed_client_mods": ["Azumatt-Where_You_At"]
        });
        let info: ServerInfo = serde_json::from_value(value).unwrap();
        assert_eq!(info.address.as_deref(), Some("1.2.3.4:2456"));
        assert_eq!(info.allowed_client_mods, ["Azumatt-Where_You_At"]);
        assert!(info.blocked_client_mods.is_empty());

        let out = serde_json::to_value(&info).unwrap();
        assert!(out.get("allowedClientMods").is_some());
    }
}
