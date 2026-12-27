use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

use chrono::{DateTime, Utc};
use export::modpack::ModpackArgs;
use eyre::{Context, ContextCompat, OptionExt, Result, anyhow, ensure, eyre};
use itertools::Itertools;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};
use tracing::{info, warn};
use uuid::Uuid;

use crate::{
    config::ConfigCache,
    db::{self, Db},
    game::{self, Game, mod_loader::ModLoader},
    prefs::Prefs,
    state::ManagerExt,
    thunderstore::{self, Backend, BorrowedMod, ModId, Thunderstore, VersionIdent},
    util::fs::PathExt,
};

pub mod commands;
pub mod copy;
pub mod export;
pub mod import;
pub mod install;
pub mod launch;
pub mod server;
pub mod sync;
pub mod update;

mod actions;
pub mod admin;
pub mod optional;
pub mod server_status;
pub mod pack_server;
mod query;

pub fn setup(data: db::SaveData, prefs: &Prefs, db: &Db, app: &AppHandle) -> Result<ModManager> {
    actions::setup(app)?;

    ModManager::create(data, prefs, db)
}

/// The main state of the app.
/// Modpack Edition: a mod's version where several modpacks include it, and
/// the pack that decides it (see [`Profile::pack_claims`]).
#[derive(Clone, Copy)]
pub(crate) struct PackClaim<'a> {
    pub pin: BorrowedMod<'a>,
    pub pack: BorrowedMod<'a>,
}

pub(crate) type PackClaims<'a> = HashMap<Uuid, PackClaim<'a>>;

/// Modpack Edition: what [`Profile::add_modpack_pins`] tells the install queue.
pub(crate) struct PinsResult {
    /// Optional modpack mods the user removed: not queued as missing dependencies.
    pub left_out: HashSet<Uuid>,
    /// Mods a modpack decides the version of: never upgraded as dependencies.
    pub held: HashSet<Uuid>,
}

#[derive(Debug)]
pub struct ModManager {
    /// Holds all the currently managed games.
    ///
    /// Note that this only contains entries for `Game`s
    /// which the user has selected at least once.
    pub games: HashMap<Game, ManagedGame>,
    pub active_game: Game,
    pub hidden_mods: HashSet<Uuid>,
}

/// Stores profiles and other state for one game.
#[derive(Debug)]
pub struct ManagedGame {
    pub id: i64,
    pub game: Game,
    pub path: PathBuf,
    pub profiles: Vec<Profile>,
    pub favorite: bool,
    pub active_profile_id: i64,
}

#[derive(Debug)]
pub struct Profile {
    pub id: i64,
    pub name: String,
    pub path: PathBuf,
    pub mods: Vec<ProfileMod>,
    pub game: Game,
    pub ignored_version_updates: HashSet<Uuid>,
    pub ignored_package_updates: HashSet<Uuid>,
    pub config_cache: ConfigCache,
    pub linked_config: HashMap<Uuid, PathBuf>,
    pub modpack: Option<ModpackArgs>,
    pub sync: Option<sync::SyncProfileData>,
    pub custom_args: String,
    pub server_settings: Option<server::config::ProfileServerSettings>,
    pub missing: bool,
    pub excluded_export_files: HashSet<PathBuf>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ProfileMod {
    pub enabled: bool,

    #[serde(default = "Utc::now")]
    pub install_time: DateTime<Utc>,

    #[serde(flatten)]
    pub kind: ProfileModKind,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase", untagged)]
pub enum ProfileModKind {
    Thunderstore(ThunderstoreMod),
    // Box to decrease size of enum, since this variant is rare and much larger
    Local(Box<LocalMod>),
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ThunderstoreMod {
    #[serde(rename = "fullName")]
    pub ident: VersionIdent,

    #[serde(flatten)]
    pub id: ModId,
}

impl ProfileMod {
    fn new(kind: ProfileModKind) -> Self {
        Self {
            kind,
            install_time: Utc::now(),
            enabled: true,
        }
    }

    fn new_at(install_time: DateTime<Utc>, kind: ProfileModKind) -> Self {
        Self {
            install_time,
            ..Self::new(kind)
        }
    }

    fn new_local(local_mod: LocalMod) -> Self {
        Self::new(ProfileModKind::Local(Box::new(local_mod)))
    }

    /// See [`ProfileModKind::uuid`]
    pub fn uuid(&self) -> Uuid {
        self.kind.uuid()
    }

    pub fn backend(&self) -> Backend {
        self.kind.backend()
    }

    pub fn ident(&self) -> Cow<'_, VersionIdent> {
        self.kind.ident()
    }

    pub fn full_name(&self) -> Cow<'_, str> {
        self.kind.full_name()
    }

    fn as_thunderstore(&self) -> Option<(&ThunderstoreMod, bool)> {
        self.kind
            .as_thunderstore()
            .map(|remote| (remote, self.enabled))
    }

    fn as_local(&self) -> Option<(&LocalMod, bool)> {
        self.kind.as_local().map(|local| (local, self.enabled))
    }

    pub fn direct_dependencies<'a>(
        &'a self,
        thunderstore: &'a Thunderstore,
    ) -> Option<&'a [VersionIdent]> {
        self.kind.direct_dependencies(thunderstore)
    }

    /// Finds all dependencies of this mod.
    ///
    /// See [`Thunderstore::dependencies`] for more information.
    pub fn dependencies<'a>(
        &'a self,
        thunderstore: &'a Thunderstore,
    ) -> impl Iterator<Item = BorrowedMod<'a>> {
        self.kind.dependencies(thunderstore)
    }
}

impl ProfileModKind {
    /// A unique ID for this mod in its profile - **not** unique across profiles.
    pub fn uuid(&self) -> Uuid {
        match self {
            ProfileModKind::Local(local_mod) => local_mod.uuid,
            ProfileModKind::Thunderstore(ts_mod) => ts_mod.id.package_uuid,
        }
    }

    pub fn backend(&self) -> Backend {
        match self {
            ProfileModKind::Thunderstore(ts_mod) => ts_mod.id.backend,
            _ => Backend::Thunderstore,
        }
    }

    pub fn ident(&self) -> Cow<'_, VersionIdent> {
        match self {
            ProfileModKind::Thunderstore(ts_mod) => Cow::Borrowed(&ts_mod.ident),
            ProfileModKind::Local(local_mod) => Cow::Owned(local_mod.ident()),
        }
    }

    pub fn full_name(&self) -> Cow<'_, str> {
        match self.ident() {
            Cow::Borrowed(borrow) => Cow::Borrowed(borrow.full_name()),
            Cow::Owned(owned) => Cow::Owned(owned.name().to_owned()),
        }
    }

    pub fn as_thunderstore(&self) -> Option<&ThunderstoreMod> {
        match self {
            ProfileModKind::Thunderstore(ts_mod) => Some(ts_mod),
            _ => None,
        }
    }

    pub fn as_local(&self) -> Option<&LocalMod> {
        match self {
            ProfileModKind::Local(local) => Some(local),
            _ => None,
        }
    }

    pub fn direct_dependencies<'a>(
        &'a self,
        thunderstore: &'a Thunderstore,
    ) -> Option<&'a [VersionIdent]> {
        match self {
            ProfileModKind::Local(local_mod) => local_mod.dependencies.as_deref(),
            ProfileModKind::Thunderstore(ts_mod) => ts_mod
                .id
                .borrow(thunderstore)
                .ok()
                .map(|borrowed| &*borrowed.version.dependencies),
        }
    }

    /// Finds all dependencies of this mod.
    ///
    /// See [`Thunderstore::dependencies`] for more information.
    pub fn dependencies<'a>(
        &'a self,
        thunderstore: &'a Thunderstore,
    ) -> impl Iterator<Item = BorrowedMod<'a>> {
        self.direct_dependencies(thunderstore)
            .into_iter()
            .flat_map(|dependency_idents| {
                thunderstore.dependencies(
                    dependency_idents
                        .iter()
                        .map(|ident| (ident, self.backend())),
                )
            })
    }
}

impl Profile {
    fn is_valid_name(name: &str) -> bool {
        const FORBIDDEN: &[char] = &['\\', '/', ':', '*', '?', '"', '<', '>', '|'];

        !name.is_empty()
            && !name.chars().all(char::is_whitespace)
            && name.chars().all(|c| !FORBIDDEN.contains(&c))
    }

    fn index_of(&self, uuid: Uuid) -> Result<usize> {
        self.mods
            .iter()
            .position(|p| p.uuid() == uuid)
            .ok_or_eyre("mod not found in profile")
    }

    fn get_mod_ok(&self, uuid: Uuid) -> Option<&ProfileMod> {
        self.mods.iter().find(|p| p.uuid() == uuid)
    }

    fn get_mod(&self, uuid: Uuid) -> Result<&ProfileMod> {
        self.get_mod_ok(uuid).ok_or_eyre("mod not found in profile")
    }

    fn get_mod_ok_mut(&mut self, uuid: Uuid) -> Option<&mut ProfileMod> {
        self.mods.iter_mut().find(|p| p.uuid() == uuid)
    }

    fn get_mod_mut(&mut self, uuid: Uuid) -> Result<&mut ProfileMod> {
        self.get_mod_ok_mut(uuid)
            .ok_or_eyre("mod not found in profile")
    }

    pub fn has_mod(&self, uuid: Uuid) -> bool {
        self.get_mod(uuid).is_ok()
    }

    /// Modpack Edition: the installed copy of a mod by its `Owner-Name`,
    /// other than the one with `except`'s uuid. The same mod has a different
    /// uuid on Thunderstore and Hexium, and both copies install into the same
    /// folder, so a profile should only ever have one of them.
    pub(crate) fn same_named_mod(&self, full_name: &str, except: Uuid) -> Option<&ProfileMod> {
        self.mods.iter().find(|profile_mod| {
            profile_mod.uuid() != except
                && profile_mod
                    .as_thunderstore()
                    .is_some_and(|(ts_mod, _)| ts_mod.ident.full_name().eq_ignore_ascii_case(full_name))
        })
    }

    fn thunderstore_mods(&self) -> impl Iterator<Item = (&ThunderstoreMod, bool)> {
        self.mods.iter().filter_map(ProfileMod::as_thunderstore)
    }

    /// Checks if any mods are hexium-exclusive mods
    fn has_hexium_exclusive_mods(&self, thunderstore: &Thunderstore) -> bool {
        self.thunderstore_mods().any(|(package, _)| {
            let ident = &package.ident;
            package.id.backend == Backend::Hexium
                && thunderstore
                    .backend(Backend::Thunderstore)
                    .find_ident(ident)
                    .is_err()
        })
    }

    fn local_mods(&self) -> impl Iterator<Item = (&LocalMod, bool)> {
        self.mods.iter().filter_map(ProfileMod::as_local)
    }

    /// Finds all the dependants of a mod in this profile.
    ///
    /// This includes both direct and indirect dependencies.
    fn dependants<'a>(
        &'a self,
        uuid: Uuid,
        thunderstore: &'a Thunderstore,
    ) -> impl Iterator<Item = &'a ProfileMod> + 'a {
        self.mods
            .iter()
            .filter(move |other| other.uuid() != uuid)
            .filter(move |other| {
                other
                    .dependencies(thunderstore)
                    .any(|dep| dep.package.uuid == uuid)
            })
    }

    /// Recursively finds the dependencies of the given mods and filters
    /// out those already installed.
    fn missing_deps<'a>(
        &'a self,
        dependencies: impl IntoIterator<Item = (&'a VersionIdent, Backend)>,
        thunderstore: &'a Thunderstore,
    ) -> impl Iterator<Item = BorrowedMod<'a>> + 'a {
        thunderstore
            .dependencies(dependencies)
            .filter(|dep| {
                // Modpack Edition: installed from the other site counts too
                !self.has_mod(dep.package.uuid)
                    && self
                        .same_named_mod(dep.package.full_name(), dep.package.uuid)
                        .is_none()
            })
    }

    /// Recursively finds the dependencies of the given mods that are installed
    /// at an older version than the one required, paired with the installed mod.
    ///
    /// Local mods and packages whose updates the user has ignored are skipped.
    /// Never yields a downgrade.
    fn outdated_deps<'a>(
        &'a self,
        dependencies: impl IntoIterator<Item = (&'a VersionIdent, Backend)>,
        thunderstore: &'a Thunderstore,
    ) -> impl Iterator<Item = (BorrowedMod<'a>, &'a ProfileMod)> + 'a {
        thunderstore
            .dependencies(dependencies)
            .filter_map(move |dep| {
                if self.ignored_package_updates.contains(&dep.package.uuid) {
                    return None;
                }

                let installed = self.get_mod_ok(dep.package.uuid)?;
                let (ts_mod, _) = installed.as_thunderstore()?;
                let current: semver::Version = ts_mod.ident.version().parse().ok()?;

                (dep.version.parsed_version() > current).then_some((dep, installed))
            })
    }

    /// The exact versions a modpack pins, following nested modpacks.
    ///
    /// When a package is pinned more than once, the outermost pin wins.
    /// Pins that can't be found are skipped with a warning.
    fn modpack_pins<'a>(pack: BorrowedMod<'a>, thunderstore: &'a Thunderstore) -> Vec<BorrowedMod<'a>> {
        let mut pins = Vec::new();
        let mut visited = HashSet::from([pack.package.uuid]);
        let mut queue: std::collections::VecDeque<_> = pack.dependencies().collect();

        while let Some((ident, backend)) = queue.pop_front() {
            let Ok(dep) = thunderstore.find_ident(ident, thunderstore::FromBackend::Prefer(backend))
            else {
                warn!(%ident, pack = %pack.ident(), "modpack pin not found, skipping");
                continue;
            };

            if !visited.insert(dep.package.uuid) {
                continue;
            }

            if dep.package.is_modpack() {
                queue.extend(dep.dependencies());
            }

            pins.push(dep);
        }

        pins
    }

    /// The mods an installed modpack version pins, read from its manifest in
    /// the download cache. For when the package list doesn't have that version
    /// (it may still be loading, or the version was taken down).
    fn saved_pack_pins(
        installed: &ThunderstoreMod,
        cache_dir: &Path,
        thunderstore: &Thunderstore,
    ) -> Result<Vec<(Uuid, VersionIdent)>> {
        let dir = cache_dir
            .join(installed.ident.full_name())
            .join(installed.ident.version());
        let deps = saved_manifest_deps(&dir)?;

        let from = thunderstore::FromBackend::Prefer(installed.id.backend);
        let mut pins = Vec::new();
        let mut seen = HashSet::new();
        for dep in &deps {
            let Ok(ident) = dep.parse::<VersionIdent>() else {
                warn!(%dep, pack = %installed.ident, "bad dependency in saved modpack manifest, skipping");
                continue;
            };
            let Ok(dep) = thunderstore.find_ident(&ident, from) else {
                warn!(%ident, pack = %installed.ident, "modpack pin not found, skipping");
                continue;
            };
            let nested = if dep.package.is_modpack() {
                Self::modpack_pins(dep, thunderstore)
            } else {
                Vec::new()
            };
            for pin in std::iter::once(dep).chain(nested) {
                if seen.insert(pin.package.uuid) {
                    pins.push((pin.package.uuid, pin.ident().clone()));
                }
            }
        }

        Ok(pins)
    }

    /// The installs that bring this profile to exactly the versions `pack` pins:
    /// pinned mods that are missing, and installed ones at any other version
    /// (newer or older). Installed mods keep their enabled state, position and
    /// install date. Local mods are left alone.
    ///
    /// Missing mods in `skip` (optional ones the user removed) stay out.
    ///
    /// A mod that a higher-priority modpack also includes goes to that pack's
    /// version instead (see [`Self::pack_claims`]).
    fn modpack_pin_installs<'a>(
        &self,
        pack: BorrowedMod<'a>,
        skip: &HashSet<Uuid>,
        claims: &PackClaims<'a>,
        thunderstore: &'a Thunderstore,
    ) -> Vec<install::ModInstall> {
        Self::modpack_pins(pack, thunderstore)
            .into_iter()
            .map(|pin| {
                claims
                    .get(&pin.package.uuid)
                    .map_or(pin, |claim| claim.pin)
            })
            .filter_map(|pin| {
                let install = install::ModInstall::new(pin).as_pinned();

                let Some(installed) = self.get_mod_ok(pin.package.uuid) else {
                    if skip.contains(&pin.package.uuid) {
                        info!(pin = %pin.ident(), pack = %pack.ident(), "leaving out optional modpack mod");
                        return None;
                    }
                    info!(pin = %pin.ident(), pack = %pack.ident(), "installing missing modpack mod");
                    return Some(install);
                };

                let (ts_mod, _) = installed.as_thunderstore()?;
                if ts_mod.ident == *pin.ident() {
                    return None;
                }

                info!(
                    from = %ts_mod.ident,
                    to = %pin.ident(),
                    pack = %pack.ident(),
                    "matching modpack version"
                );

                let install = install
                    .with_state(installed.enabled)
                    .with_time(installed.install_time);

                Some(match self.index_of(pin.package.uuid) {
                    Ok(index) => install.with_index(index),
                    Err(_) => install,
                })
            })
            .collect()
    }

    /// For every modpack in `installs`, sets its mods to exactly the versions
    /// it pins. Other updates of pinned mods in the same batch are dropped, so
    /// "Update all" can't push a modpack's mods ahead of the pack.
    ///
    /// Returns what the batch's dependency resolution must respect: the
    /// optional mods left out (see [`Self::optional_left_out`]) and the mods
    /// modpacks decide, which a dependency must never upgrade.
    fn add_modpack_pins(
        &self,
        installs: &mut Vec<install::ModInstall>,
        thunderstore: &Thunderstore,
        data_dir: &Path,
    ) -> Result<PinsResult> {
        let mut packs = Vec::new();
        for install in installs.iter() {
            let borrowed = install.mod_id().borrow(thunderstore)?;
            if borrowed.package.is_modpack() {
                packs.push(borrowed);
            }
        }

        if packs.is_empty() {
            let claims = Self::pack_claims(&self.top_packs(thunderstore), thunderstore);
            return Ok(PinsResult {
                left_out: HashSet::new(),
                held: claims.into_keys().collect(),
            });
        }

        let mut pinned_uuids = HashSet::new();
        for pack in &packs {
            pinned_uuids.extend(
                Self::modpack_pins(*pack, thunderstore)
                    .iter()
                    .map(|pin| pin.package.uuid),
            );
        }

        // which pack decides shared mods, with the versions this batch changes
        // packs to (a pack new to the profile comes last)
        let mut ordered = self.top_packs(thunderstore);
        for pack in &packs {
            match ordered
                .iter_mut()
                .find(|installed| installed.package.uuid == pack.package.uuid)
            {
                Some(installed) => *installed = *pack,
                None => ordered.push(*pack),
            }
        }
        let claims = Self::pack_claims(&ordered, thunderstore);

        // a pack nested in another pack of this batch is handled by the outer one
        let mut skip = HashSet::new();
        let mut pin_installs = Vec::new();
        let mut seen = HashSet::new();
        for pack in packs
            .into_iter()
            .filter(|pack| !pinned_uuids.contains(&pack.package.uuid))
        {
            let left_out = self.optional_left_out(pack, thunderstore, data_dir);
            pin_installs.extend(
                self.modpack_pin_installs(pack, &left_out, &claims, thunderstore)
                    .into_iter()
                    .filter(|install| seen.insert(install.uuid())),
            );
            skip.extend(left_out);
        }

        installs.retain(|install| !pinned_uuids.contains(&install.uuid()));
        installs.extend(pin_installs);

        Ok(PinsResult {
            left_out: skip,
            held: claims.into_keys().collect(),
        })
    }

    /// Modpack Edition: the mods `pack` marks optional (see [`optional`]),
    /// following nested modpacks.
    fn modpack_optional(
        pack: BorrowedMod<'_>,
        thunderstore: &Thunderstore,
        data_dir: &Path,
    ) -> HashSet<Uuid> {
        let pins = Self::modpack_pins(pack, thunderstore);

        let mut names = optional::listed(pack.ident(), data_dir);
        for pin in &pins {
            if pin.package.is_modpack() {
                names.extend(optional::listed(pin.ident(), data_dir));
            }
        }

        if names.is_empty() {
            return HashSet::new();
        }

        pins.iter()
            .filter(|pin| names.contains(&pin.ident().full_name().to_lowercase()))
            .map(|pin| pin.package.uuid)
            .collect()
    }

    /// Modpack Edition: the optional mods a change to `pack` (a new install,
    /// update, version change or resync) leaves out: those the installed
    /// version of the pack already listed, marked optional by it or by `pack`,
    /// that the profile doesn't have, because the user removed them. A new
    /// install of a pack leaves nothing out, and neither does a pack version
    /// that adds an optional mod.
    fn optional_left_out(
        &self,
        pack: BorrowedMod<'_>,
        thunderstore: &Thunderstore,
        data_dir: &Path,
    ) -> HashSet<Uuid> {
        let Some(old) = self
            .get_mod_ok(pack.package.uuid)
            .and_then(ProfileMod::as_thunderstore)
            .and_then(|(ts_mod, _)| ts_mod.id.borrow(thunderstore).ok())
        else {
            return HashSet::new();
        };

        let old_pins: HashSet<Uuid> = Self::modpack_pins(old, thunderstore)
            .iter()
            .map(|pin| pin.package.uuid)
            .collect();

        let mut marked = Self::modpack_optional(old, thunderstore, data_dir);
        marked.extend(Self::modpack_optional(pack, thunderstore, data_dir));

        // another pack that needs the mod puts it back anyway
        let required = self.required_by_packs(Some(pack.package.uuid), thunderstore, data_dir);

        marked
            .into_iter()
            .filter(|uuid| {
                old_pins.contains(uuid) && !self.has_mod(*uuid) && !required.contains(uuid)
            })
            .collect()
    }

    /// Modpack Edition: the installed modpacks that aren't part of another
    /// installed modpack, in priority order (their order in the profile).
    /// Where several include the same mod, the first one's version is used.
    pub(crate) fn top_packs<'a>(&self, thunderstore: &'a Thunderstore) -> Vec<BorrowedMod<'a>> {
        let packs: Vec<_> = self
            .thunderstore_mods()
            .filter_map(|(ts_mod, _)| ts_mod.id.borrow(thunderstore).ok())
            .filter(|borrowed| borrowed.package.is_modpack())
            .collect();

        let nested: HashSet<Uuid> = packs
            .iter()
            .flat_map(|pack| Self::modpack_pins(*pack, thunderstore))
            .filter(|pin| pin.package.is_modpack())
            .map(|pin| pin.package.uuid)
            .collect();

        packs
            .into_iter()
            .filter(|pack| !nested.contains(&pack.package.uuid))
            .collect()
    }

    /// Modpack Edition: for every mod the given packs include, the version
    /// used and the pack that decides it: the first of `packs` (in priority
    /// order) that includes it.
    pub(crate) fn pack_claims<'a>(
        packs: &[BorrowedMod<'a>],
        thunderstore: &'a Thunderstore,
    ) -> PackClaims<'a> {
        let mut claims = HashMap::new();
        for pack in packs {
            for pin in Self::modpack_pins(*pack, thunderstore) {
                claims.entry(pin.package.uuid).or_insert(PackClaim {
                    pin,
                    pack: *pack,
                });
            }
        }
        claims
    }

    /// Modpack Edition: the mods some installed (top-level) modpack includes
    /// without marking them optional, leaving out the pack `except`.
    fn required_by_packs(
        &self,
        except: Option<Uuid>,
        thunderstore: &Thunderstore,
        data_dir: &Path,
    ) -> HashSet<Uuid> {
        self.top_packs(thunderstore)
            .into_iter()
            .filter(|pack| Some(pack.package.uuid) != except)
            .flat_map(|pack| {
                let optional = Self::modpack_optional(pack, thunderstore, data_dir);
                Self::modpack_pins(pack, thunderstore)
                    .into_iter()
                    .map(|pin| pin.package.uuid)
                    .filter(move |uuid| !optional.contains(uuid))
            })
            .collect()
    }

    /// Modpack Edition: the mods the profile's installed modpacks mark optional.
    /// A mod another installed pack includes without marking it optional is
    /// required, not optional.
    pub fn optional_mods(&self, thunderstore: &Thunderstore, data_dir: &Path) -> HashSet<Uuid> {
        let required = self.required_by_packs(None, thunderstore, data_dir);

        self.thunderstore_mods()
            .filter_map(|(ts_mod, _)| ts_mod.id.borrow(thunderstore).ok())
            .filter(|borrowed| borrowed.package.is_modpack())
            .flat_map(|pack| Self::modpack_optional(pack, thunderstore, data_dir))
            .filter(|uuid| !required.contains(uuid))
            .collect()
    }

    /// Modpack Edition: the optional mods the profile's installed modpacks
    /// offer that aren't installed, at the versions the packs pin, each with
    /// the name of the pack offering it.
    pub fn optional_available<'a>(
        &self,
        thunderstore: &'a Thunderstore,
        data_dir: &Path,
    ) -> Vec<(BorrowedMod<'a>, String)> {
        // a mod another pack requires isn't optional (see `optional_mods`)
        let mut seen = self.required_by_packs(None, thunderstore, data_dir);
        let mut available = Vec::new();

        let packs = self
            .thunderstore_mods()
            .filter_map(|(ts_mod, _)| ts_mod.id.borrow(thunderstore).ok())
            .filter(|borrowed| borrowed.package.is_modpack());

        for pack in packs {
            let optional = Self::modpack_optional(pack, thunderstore, data_dir);
            if optional.is_empty() {
                continue;
            }

            for pin in Self::modpack_pins(pack, thunderstore) {
                let uuid = pin.package.uuid;
                if optional.contains(&uuid) && !self.has_mod(uuid) && seen.insert(uuid) {
                    available.push((pin, pack.package.name().to_string()));
                }
            }
        }

        available
    }

    /// The installed mods that a modpack in `installs` stops including: pinned
    /// by the installed version of the pack but not by the version it's being
    /// changed to.
    ///
    /// Mods are kept (not returned) when anything still needs them after the
    /// change: the new pack version, another installed modpack, or any other
    /// mod in the profile as a dependency.
    fn modpack_dropped<'a>(
        &'a self,
        installs: &[install::ModInstall],
        cache_dir: &Path,
        thunderstore: &'a Thunderstore,
    ) -> Result<Vec<&'a ProfileMod>> {
        let mut new_versions = HashMap::new();
        for install in installs {
            new_versions.insert(install.uuid(), install.mod_id().borrow(thunderstore)?);
        }

        let mut dropped = HashSet::new();
        for new in new_versions.values() {
            if !new.package.is_modpack() {
                continue;
            }

            let Some((installed, _)) = self
                .get_mod_ok(new.package.uuid)
                .and_then(ProfileMod::as_thunderstore)
            else {
                continue; // a new pack, nothing to compare with
            };
            if installed.id.version_uuid == new.version.uuid {
                continue;
            }

            let old_pins: Vec<(Uuid, VersionIdent)> = match installed.id.borrow(thunderstore) {
                Ok(old) => Self::modpack_pins(old, thunderstore)
                    .into_iter()
                    .map(|pin| (pin.package.uuid, pin.ident().clone()))
                    .collect(),
                // The package list doesn't have the installed version (it may
                // still be loading): read the saved copy instead.
                Err(err) => match Self::saved_pack_pins(installed, cache_dir, thunderstore) {
                    Ok(pins) => {
                        info!(
                            pack = %installed.ident,
                            "installed modpack version not in the package list, using its saved copy"
                        );
                        pins
                    }
                    Err(saved_err) => {
                        warn!(
                            pack = %installed.ident,
                            to = %new.ident(),
                            "can't tell which mods the modpack update drops: \
                             not in the package list ({err:#}), no saved copy ({saved_err:#})"
                        );
                        continue;
                    }
                },
            };

            let new_pins: HashSet<Uuid> = Self::modpack_pins(*new, thunderstore)
                .iter()
                .map(|pin| pin.package.uuid)
                .collect();

            for (uuid, ident) in old_pins {
                if !new_pins.contains(&uuid) && self.has_mod(uuid) {
                    info!(dropped = %ident, from = %installed.ident, to = %new.ident(), "modpack drops mod");
                    dropped.insert(uuid);
                }
            }
        }

        if dropped.is_empty() {
            return Ok(Vec::new());
        }

        // Everything the profile still needs after the change: each remaining
        // mod (at the version it's being changed to, if any), what a modpack
        // among them pins, and their dependencies.
        let mut needed = HashSet::new();
        for profile_mod in &self.mods {
            let uuid = profile_mod.uuid();
            if dropped.contains(&uuid) {
                continue;
            }

            match new_versions.get(&uuid) {
                Some(new) => {
                    if new.package.is_modpack() {
                        needed.extend(
                            Self::modpack_pins(*new, thunderstore)
                                .iter()
                                .map(|pin| pin.package.uuid),
                        );
                    }
                    needed.extend(
                        thunderstore
                            .dependencies(new.dependencies())
                            .map(|dep| dep.package.uuid),
                    );
                }
                None => {
                    if let Some((ts_mod, _)) = profile_mod.as_thunderstore()
                        && let Ok(current) = ts_mod.id.borrow(thunderstore)
                        && current.package.is_modpack()
                    {
                        needed.extend(
                            Self::modpack_pins(current, thunderstore)
                                .iter()
                                .map(|pin| pin.package.uuid),
                        );
                    }
                    needed.extend(
                        profile_mod
                            .dependencies(thunderstore)
                            .map(|dep| dep.package.uuid),
                    );
                }
            }
        }

        Ok(self
            .mods
            .iter()
            .filter(|profile_mod| {
                let uuid = profile_mod.uuid();
                dropped.contains(&uuid) && !needed.contains(&uuid)
            })
            .collect())
    }

    fn log_path(&self) -> Result<PathBuf> {
        let mod_loader = &self.game.mod_loader;
        let relative = mod_loader
            .log_path()
            .ok_or_else(|| eyre!("log file is unsupported for {}", mod_loader.as_str()))?;

        self.path
            .join(relative)
            .exists_or_none()
            .ok_or_eyre("no log file found")
    }

    fn to_frontend(&self) -> FrontendProfile {
        FrontendProfile {
            id: self.id,
            name: self.name.clone(),
            mod_count: self.mods.len(),
            sync: self.sync.clone(),
            custom_args: self.custom_args.clone(),
            missing: self.missing,
        }
    }

    pub fn save(&self, app: &AppHandle, notify_frontend: bool) -> Result<()> {
        if notify_frontend {
            self.notify_frontend(app)?;
        }

        app.db().save_profile(self)
    }

    pub fn notify_frontend(&self, app: &AppHandle) -> Result<()> {
        app.emit_buffered("profile_changed", &self.to_frontend());
        Ok(())
    }
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct FrontendManagedGame {
    active_id: i64,
    profiles: Vec<FrontendProfile>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct FrontendProfile {
    id: i64,
    name: String,
    mod_count: usize,
    sync: Option<sync::SyncProfileData>,
    custom_args: String,
    missing: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct LocalMod {
    pub name: String,
    pub icon: Option<PathBuf>,
    pub author: Option<String>,
    pub description: Option<String>,
    pub version: Option<semver::Version>,
    pub dependencies: Option<Vec<VersionIdent>>,
    pub uuid: Uuid,
    #[serde(default)]
    pub file_size: u64,
    pub readme: Option<String>,
    pub changelog: Option<String>,
}

impl LocalMod {
    pub fn ident(&self) -> VersionIdent {
        let version = self.version.as_ref().map(std::string::ToString::to_string);

        VersionIdent::new(
            self.author.as_deref().unwrap_or(""),
            &self.name,
            version.as_deref().unwrap_or(""),
        )
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Dependant {
    #[serde(rename = "fullName")]
    ident: VersionIdent,
    uuid: Uuid,
    backend: Backend,
}

impl From<BorrowedMod<'_>> for Dependant {
    fn from(value: BorrowedMod) -> Self {
        Self {
            ident: value.version.ident.clone(),
            uuid: value.package.uuid,
            backend: value.package.backend,
        }
    }
}

impl From<&ProfileMod> for Dependant {
    fn from(value: &ProfileMod) -> Self {
        Self {
            ident: value.ident().into_owned(),
            uuid: value.uuid(),
            backend: value.backend(),
        }
    }
}

impl ManagedGame {
    pub fn find_profile_index(&self, name: &str) -> Option<usize> {
        self.profiles
            .iter()
            .position(|profile| profile.name == name)
    }

    pub fn index_of(&self, profile_id: i64) -> Result<usize> {
        self.profiles
            .iter()
            .position(|profile| profile.id == profile_id)
            .ok_or_else(|| eyre!("profile with id {} not found", profile_id))
    }

    fn profile_at(&self, index: usize) -> Result<&Profile> {
        self.profiles
            .get(index)
            .ok_or_else(|| anyhow!("profile index {} is out of bounds", index))
    }

    fn profile_ok(&self, id: i64) -> Option<&Profile> {
        self.profiles.iter().find(|profile| profile.id == id)
    }

    fn profile(&self, id: i64) -> Result<&Profile> {
        self.profile_ok(id)
            .with_context(|| format!("profile with id {id} not found"))
    }

    fn profile_ok_mut(&mut self, id: i64) -> Option<&mut Profile> {
        self.profiles.iter_mut().find(|profile| profile.id == id)
    }

    fn profile_mut(&mut self, id: i64) -> Result<&mut Profile> {
        self.profile_ok_mut(id)
            .with_context(|| format!("profile with id {id} not found"))
    }

    fn active_profile(&self) -> &Profile {
        self.profile(self.active_profile_id).unwrap()
    }

    fn active_profile_mut(&mut self) -> &mut Profile {
        self.profiles
            .iter_mut()
            .find(|profile| profile.id == self.active_profile_id)
            .expect("active profile not found")
    }

    pub fn set_active_profile(&mut self, index: usize) -> Result<&mut Profile> {
        ensure!(
            index < self.profiles.len(),
            "profile index {} is out of bounds",
            index
        );

        let profile = &mut self.profiles[index];
        self.active_profile_id = profile.id;

        Ok(profile)
    }

    /// Returns an iterator over all installed thunderstore mods across all of the game's profiles.
    ///
    /// May contain duplicates.
    fn installed_mods<'a>(
        &'a self,
        thunderstore: &'a Thunderstore,
    ) -> impl Iterator<Item = BorrowedMod<'a>> + 'a {
        self.profiles.iter().flat_map(|profile| {
            profile
                .thunderstore_mods()
                .filter_map(|(ts_mod, _)| ts_mod.id.borrow(thunderstore).ok())
        })
    }

    pub fn update_window_title(&self, app: &AppHandle) -> Result<()> {
        let title = format!(
            "{} | {} - Gale: Modpack Edition",
            self.active_profile().name,
            self.game.name
        );
        app.get_webview_window("main")
            .unwrap()
            .set_title(&title)
            .ok();

        Ok(())
    }

    pub fn save(&self, app: &AppHandle) -> Result<()> {
        app.emit_buffered("game_changed", &self.to_frontend());

        app.db().save_game(self)
    }

    fn to_frontend(&self) -> FrontendManagedGame {
        FrontendManagedGame {
            active_id: self.active_profile_id,
            profiles: self.profiles.iter().map(Profile::to_frontend).collect(),
        }
    }
}

impl ModManager {
    pub fn create(data: db::SaveData, prefs: &Prefs, db: &Db) -> Result<Self> {
        const DEFAULT_GAME_SLUG: &str = "among-us";

        let db::SaveData {
            manager,
            games,
            profiles,
        } = data;

        let active_game = manager
            .active_game_slug
            .and_then(|slug| game::from_slug(&slug))
            .unwrap_or_else(|| game::from_slug(DEFAULT_GAME_SLUG).unwrap());

        let mut manager = Self {
            active_game,
            hidden_mods: manager.hidden_mods,
            games: HashMap::new(),
        };

        let path = prefs.data_dir.to_path_buf();

        for saved_game in games {
            manager.add_saved_game(&path, saved_game);
        }

        for saved_profile in profiles {
            let path = PathBuf::from(saved_profile.path);
            let missing = !path.exists();

            if missing {
                warn!(
                    "profile {} at {} does not exist anymore",
                    saved_profile.name,
                    path.display()
                );
            }

            let Some(game) = game::from_slug(&saved_profile.game_slug) else {
                warn!(
                    "profile {} is in unknown game: {}",
                    saved_profile.name, saved_profile.game_slug
                );

                continue;
            };

            // Modpack Edition: copied profiles keep local mod icons pointing
            // at official Gale's folder
            let mut mods = saved_profile.mods;
            crate::official_import::repair_local_icons(&path, &mut mods);

            let profile = Profile {
                path,
                game,
                id: saved_profile.id,
                name: saved_profile.name,
                mods,
                modpack: saved_profile.modpack,
                ignored_version_updates: saved_profile.ignored_updates.unwrap_or_default(),
                ignored_package_updates: saved_profile.ignored_package_updates.unwrap_or_default(),
                config_cache: ConfigCache::default(),
                linked_config: HashMap::new(),
                sync: saved_profile.sync_data,
                custom_args: saved_profile.custom_args,
                server_settings: saved_profile.server_settings,
                missing,
                excluded_export_files: saved_profile.excluded_export_files.unwrap_or_default(),
            };

            manager
                .ensure_game(game, false, prefs, db)?
                .profiles
                .push(profile);
        }

        manager.ensure_game(manager.active_game, true, prefs, db)?;
        db.save_all(&manager)?;

        Ok(manager)
    }

    pub fn active_mod_loader(&self) -> &'static ModLoader<'static> {
        &self.active_game.mod_loader
    }

    pub fn active_game(&self) -> &ManagedGame {
        self.games
            .get(&self.active_game)
            .expect("active game not found")
    }

    pub fn active_game_mut(&mut self) -> &mut ManagedGame {
        self.games
            .get_mut(&self.active_game)
            .expect("active game not found")
    }

    pub fn active_profile(&self) -> &Profile {
        self.active_game().active_profile()
    }

    pub fn active_profile_mut(&mut self) -> &mut Profile {
        self.active_game_mut().active_profile_mut()
    }

    pub fn profile_by_id(&self, id: i64) -> Result<(Game, &Profile)> {
        self.games
            .iter()
            .find_map(|(game, managed_game)| {
                managed_game.profile_ok(id).map(|profile| (*game, profile))
            })
            .ok_or_else(|| eyre!("profile with id {} not found", id))
    }

    pub fn profile_by_id_mut(&mut self, id: i64) -> Result<(Game, &mut Profile)> {
        self.games
            .iter_mut()
            .find_map(|(game, managed_game)| {
                managed_game
                    .profile_ok_mut(id)
                    .map(|profile| (*game, profile))
            })
            .ok_or_else(|| eyre!("profile with id {} not found", id))
    }

    pub fn set_active_game(&mut self, game: Game, app: &AppHandle) -> Result<&ManagedGame> {
        self.ensure_game(game, true, &app.lock_prefs(), app.db())?;

        self.active_game = game;

        let mut thunderstore = app.lock_thunderstore();
        thunderstore.switch_game(game, app.clone());

        Ok(self.active_game())
    }

    fn ensure_game<'a>(
        &'a mut self,
        game: Game,
        verify_profiles: bool,
        prefs: &Prefs,
        db: &Db,
    ) -> Result<&'a mut ManagedGame> {
        if !self.games.contains_key(game) {
            self.manage_game(game, prefs, db)?;
        }

        let managed = self
            .games
            .get_mut(game)
            .expect("newly managed game not found");

        if verify_profiles && managed.profile(managed.active_profile_id).is_err() {
            if managed.profiles.is_empty() {
                warn!("game {} has no profiles", game.slug);
                managed.create_default_profile(db).with_context(|| {
                    format!("failed to create default profile for {}", game.slug)
                })?;
            } else {
                warn!("active profile was out of bounds");
                managed.active_profile_id = managed.profiles[0].id;
            }
        }

        Ok(managed)
    }

    fn manage_game(&mut self, game: Game, prefs: &Prefs, db: &Db) -> Result<()> {
        info!("managing new game: {}", game.slug);

        let path = prefs.data_dir.join(&*game.slug);
        let id = self.games.values().map(|game| game.id).max().unwrap_or(0) + 1;

        let mut managed = ManagedGame {
            id,
            game,
            path,
            profiles: Vec::new(),
            favorite: false,
            active_profile_id: 0,
        };

        if let Err(err) = managed.create_default_profile(db) {
            warn!(
                "failed to create default profile for {}: {:#}",
                game.slug, err
            );
        }

        self.games.insert(game, managed);
        Ok(())
    }

    fn cache_mods(&self, thunderstore: &Thunderstore, prefs: &Prefs) -> Result<()> {
        let packages = self
            .active_game()
            .installed_mods(thunderstore)
            .map(|borrowed| borrowed.package)
            .unique()
            .collect_vec();

        thunderstore::cache::write_packages(packages, self.active_game, prefs)
    }

    fn add_saved_game(&mut self, base_path: &Path, saved_game: db::ManagedGameData) -> bool {
        let Some(game) = game::from_slug(&saved_game.slug) else {
            warn!(
                "unknown game in save: {} (has Gale been downgraded?)",
                saved_game.slug
            );
            return false;
        };

        let managed_game = ManagedGame {
            id: saved_game.id,
            game,
            profiles: Vec::new(),
            favorite: saved_game.favorite,
            active_profile_id: saved_game.active_profile_id,
            path: base_path.join(&*game.slug),
        };

        self.games.insert(game, managed_game);
        true
    }

    pub fn save_all(&self, app: &AppHandle) -> Result<()> {
        app.emit_buffered("game_changed", &self.active_game().to_frontend());

        app.db().save_all(self)
    }

    pub fn save(&self, app: &AppHandle) -> Result<()> {
        app.db().save_manager(self)
    }

    pub fn save_active_game(&self, app: &AppHandle) -> Result<()> {
        self.active_game().save(app)
    }

    pub fn save_active_profile(&self, app: &AppHandle, notify_frontend: bool) -> Result<()> {
        self.active_profile().save(app, notify_frontend)
    }
}

/// The dependencies in the manifest.json of a mod saved in the download cache
/// (`dir` is its version folder; the manifest may be a few folders down).
fn saved_manifest_deps(dir: &Path) -> Result<Vec<String>> {
    #[derive(Deserialize)]
    struct Manifest {
        #[serde(default)]
        dependencies: Vec<String>,
    }

    let manifest = walkdir::WalkDir::new(dir)
        .max_depth(4)
        .into_iter()
        .filter_map(|entry| entry.ok())
        .find(|entry| entry.file_type().is_file() && entry.file_name() == "manifest.json")
        .ok_or_else(|| eyre!("no manifest.json in {}", dir.display()))?;

    let text = std::fs::read_to_string(manifest.path())?;
    let manifest: Manifest = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .context("failed to read the saved manifest.json")?;
    Ok(manifest.dependencies)
}

#[cfg(test)]
mod saved_manifest_tests {
    use super::saved_manifest_deps;

    #[test]
    fn reads_nested_manifest_with_bom() {
        let dir = tempfile::tempdir().unwrap();
        let plugin = dir.path().join("BepInEx/plugins/Owner-Pack");
        std::fs::create_dir_all(&plugin).unwrap();
        std::fs::write(
            plugin.join("manifest.json"),
            "\u{feff}{\"name\":\"Pack\",\"dependencies\":[\"A-B-1.0.0\",\"C-D-2.0.0\"]}",
        )
        .unwrap();

        let deps = saved_manifest_deps(dir.path()).unwrap();
        assert_eq!(deps, ["A-B-1.0.0", "C-D-2.0.0"]);
    }

    #[test]
    fn missing_manifest_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        assert!(saved_manifest_deps(dir.path()).is_err());
        assert!(saved_manifest_deps(&dir.path().join("nope")).is_err());
    }
}
