//! Modpack Edition: the Server page's live checks.
//!
//! Asks a server for its live status over the Steam query protocol, and
//! checks the active profile against what the server expects: the modpack
//! version, and extra client mods the server allows or blocks. The server
//! details come from the modpack itself (see `pack_server`).

use std::{
    collections::HashSet,
    time::{Duration, Instant},
};

use eyre::{Context, OptionExt, bail, eyre};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, command};
use tokio::net::UdpSocket;

use super::Profile;
use crate::{
    state::ManagerExt,
    thunderstore::{FromBackend, Thunderstore, VersionIdent},
    util::cmd::Result,
};

const QUERY_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerStatus {
    name: String,
    players: u8,
    max_players: u8,
    version: String,
    keywords: Option<String>,
    /// The Valheim version, from the `g=` keyword Valheim servers send.
    game_version: Option<String>,
    ping_ms: u64,
    /// Who's online, if the server answers the player query. Valheim leaves
    /// the names blank, so mostly this is how long each player has been on.
    player_list: Option<Vec<OnlinePlayer>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OnlinePlayer {
    name: String,
    online_secs: u64,
}

/// Asks a Valheim server for its status. `address` is the address players
/// join with (`host:port`, game port, default 2456); Valheim answers Steam
/// queries on the port after it.
#[command]
pub async fn query_server_status(address: String) -> Result<ServerStatus> {
    let (host, port) = split_address(&address)?;
    let target = tokio::net::lookup_host((host, port + 1))
        .await
        .with_context(|| format!("couldn't find {host}"))?
        .next()
        .ok_or_eyre("the address didn't resolve")?;

    // Windows reports a closed port as a reset connection: treat it, like a
    // timeout, as the server not answering
    let mut status = tokio::time::timeout(QUERY_TIMEOUT * 2, a2s_info(target))
        .await
        .map_err(|_| eyre!("the server didn't answer"))?
        .map_err(|_| eyre!("the server didn't answer"))?;

    // the player list is a bonus: the status stands without it
    status.player_list = tokio::time::timeout(QUERY_TIMEOUT, a2s_players(target))
        .await
        .ok()
        .and_then(|result| result.ok());

    Ok(status)
}

fn split_address(address: &str) -> eyre::Result<(&str, u16)> {
    let address = address.trim();
    match address.rsplit_once(':') {
        Some((host, port)) => Ok((host, port.parse().context("invalid port")?)),
        None if !address.is_empty() => Ok((address, 2456)),
        None => Err(eyre!("no server address")),
    }
}

/// The Steam A2S_INFO query, answering a challenge if the server sends one.
async fn a2s_info(target: std::net::SocketAddr) -> eyre::Result<ServerStatus> {
    let bind = if target.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" };
    let socket = UdpSocket::bind(bind).await?;
    socket.connect(target).await?;

    let mut request = b"\xFF\xFF\xFF\xFFTSource Engine Query\0".to_vec();
    let mut buf = [0u8; 1400];

    let start = Instant::now();
    socket.send(&request).await?;
    let mut len = socket.recv(&mut buf).await?;

    if len >= 9 && buf[4] == 0x41 {
        // challenge: repeat the request with it appended
        request.extend_from_slice(&buf[5..9]);
        socket.send(&request).await?;
        len = socket.recv(&mut buf).await?;
    }
    let ping_ms = start.elapsed().as_millis() as u64;

    parse_a2s_info(&buf[..len], ping_ms)
}

/// The Steam A2S_PLAYER query (always challenged).
async fn a2s_players(target: std::net::SocketAddr) -> eyre::Result<Vec<OnlinePlayer>> {
    let bind = if target.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" };
    let socket = UdpSocket::bind(bind).await?;
    socket.connect(target).await?;

    let mut buf = [0u8; 1400];
    socket.send(b"\xFF\xFF\xFF\xFFU\xFF\xFF\xFF\xFF").await?;
    let mut len = socket.recv(&mut buf).await?;

    if len >= 9 && buf[4] == 0x41 {
        let mut request = b"\xFF\xFF\xFF\xFFU".to_vec();
        request.extend_from_slice(&buf[5..9]);
        socket.send(&request).await?;
        len = socket.recv(&mut buf).await?;
    }

    parse_a2s_players(&buf[..len])
}

fn parse_a2s_players(data: &[u8]) -> eyre::Result<Vec<OnlinePlayer>> {
    if data.get(..5) != Some(b"\xFF\xFF\xFF\xFFD") {
        bail!("unexpected reply");
    }
    let count = *data.get(5).ok_or_eyre("short reply")?;

    let mut rest = &data[6..];
    let mut players = Vec::with_capacity(count as usize);
    for _ in 0..count {
        // index, name, score (i32), duration (f32 seconds)
        let name_end = rest[1..]
            .iter()
            .position(|&b| b == 0)
            .ok_or_eyre("short reply")?
            + 1;
        let name = String::from_utf8_lossy(&rest[1..name_end]).into_owned();
        let fields = rest.get(name_end + 1..name_end + 9).ok_or_eyre("short reply")?;
        let secs = f32::from_le_bytes(fields[4..8].try_into().unwrap());
        rest = &rest[name_end + 9..];

        players.push(OnlinePlayer {
            name,
            online_secs: secs.max(0.0) as u64,
        });
    }

    Ok(players)
}

fn parse_a2s_info(data: &[u8], ping_ms: u64) -> eyre::Result<ServerStatus> {
    struct Reader<'a>(&'a [u8]);

    impl Reader<'_> {
        fn byte(&mut self) -> eyre::Result<u8> {
            let (&first, rest) = self.0.split_first().ok_or_eyre("short reply")?;
            self.0 = rest;
            Ok(first)
        }

        fn skip(&mut self, n: usize) -> eyre::Result<()> {
            self.0 = self.0.get(n..).ok_or_eyre("short reply")?;
            Ok(())
        }

        fn string(&mut self) -> eyre::Result<String> {
            let end = self.0.iter().position(|&b| b == 0).ok_or_eyre("short reply")?;
            let text = String::from_utf8_lossy(&self.0[..end]).into_owned();
            self.0 = &self.0[end + 1..];
            Ok(text)
        }
    }

    let mut reader = Reader(data);
    if reader.0.get(..4) != Some(b"\xFF\xFF\xFF\xFF") {
        bail!("unexpected reply");
    }
    reader.skip(4)?;
    if reader.byte()? != 0x49 {
        bail!("unexpected reply");
    }

    reader.byte()?; // protocol
    let name = reader.string()?;
    reader.string()?; // map
    reader.string()?; // folder
    reader.string()?; // game
    reader.skip(2)?; // app id
    let players = reader.byte()?;
    let max_players = reader.byte()?;
    reader.skip(5)?; // bots, server type, environment, visibility, VAC
    let version = reader.string()?;

    let mut keywords = None;
    if let Ok(flags) = reader.byte() {
        let read_extra = |reader: &mut Reader| -> eyre::Result<Option<String>> {
            if flags & 0x80 != 0 {
                reader.skip(2)?; // port
            }
            if flags & 0x10 != 0 {
                reader.skip(8)?; // steam id
            }
            if flags & 0x40 != 0 {
                reader.skip(2)?; // SourceTV port
                reader.string()?; // SourceTV name
            }
            if flags & 0x20 != 0 {
                return Ok(Some(reader.string()?));
            }
            Ok(None)
        };
        keywords = read_extra(&mut reader).ok().flatten();
    }

    let game_version = keywords.as_deref().and_then(|keywords| {
        keywords
            .split(',')
            .find_map(|part| part.strip_prefix("g="))
            .map(str::to_owned)
    });

    Ok(ServerStatus {
        game_version,
        name,
        players,
        max_players,
        version,
        keywords,
        ping_ms,
        player_list: None,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompatArgs {
    /// `Owner-Name` of the server's modpack.
    modpack: String,
    /// The version the server runs.
    modpack_version: Option<String>,
    /// `Owner-Name` of extra client mods the server accepts.
    #[serde(default)]
    allowed: Vec<String>,
    /// `Owner-Name` of client mods the server refuses.
    #[serde(default)]
    blocked: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Compat {
    /// The modpack version in the active profile, if it has the pack.
    installed_version: Option<String>,
    /// Whether the server's version of the pack is on Thunderstore/Hexium
    /// (so the profile can be changed to it).
    target_found: bool,
    /// Enabled mods the modpack doesn't include.
    extra_mods: Vec<ExtraMod>,
    /// The installed pack's mods that aren't at the version it pins, or are
    /// missing (optional mods the user removed don't count).
    off_pin: Vec<OffPin>,
    /// Mods the pack pins at one version that a higher-priority modpack in
    /// the profile pins at another, so that pack's version is used.
    overridden: Vec<Overridden>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Overridden {
    name: String,
    pinned: String,
    used: String,
    /// The pack whose version is used.
    by: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OffPin {
    name: String,
    /// None if the mod is missing.
    installed: Option<String>,
    pinned: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtraMod {
    name: String,
    full_name: String,
    /// "allowed", "blocked" or "unlisted"
    status: &'static str,
}

/// Checks the active profile against a server: its modpack version, and the
/// enabled mods the pack doesn't include.
#[command]
pub fn check_server_compat(args: CompatArgs, app: AppHandle) -> Result<Compat> {
    let (data_dir, cache_dir) = {
        let prefs = app.lock_prefs();
        (prefs.data_dir.to_path_buf(), prefs.cache_dir())
    };
    let manager = app.lock_manager();
    let thunderstore = app.lock_thunderstore();
    let profile = manager.active_profile();

    let mut compat = profile.server_compat(&args, &thunderstore, &data_dir);

    // Modpack Edition: the pack's admin mods (and what they need) are
    // expected in an admin's profile, so they aren't extras
    if let Some((ts_mod, _)) = profile
        .thunderstore_mods()
        .find(|(ts_mod, _)| ts_mod.ident.full_name().eq_ignore_ascii_case(args.modpack.trim()))
        && let Ok(pack) = ts_mod.id.borrow(&thunderstore)
    {
        let mut admin: HashSet<String> = HashSet::new();
        for admin_mod in profile.admin_mods(pack, &thunderstore, &cache_dir) {
            admin.insert(super::admin::entry_name(&admin_mod.entry));
            if let Some(installed) = admin_mod.installed {
                admin.extend(
                    installed
                        .dependencies(&thunderstore)
                        .map(|dep| dep.ident().full_name().to_lowercase()),
                );
            }
        }
        compat
            .extra_mods
            .retain(|extra| !admin.contains(&extra.full_name.to_lowercase()));
    }

    Ok(compat)
}

fn lower_set(names: &[String]) -> HashSet<String> {
    names.iter().map(|name| name.trim().to_lowercase()).collect()
}

impl Profile {
    fn server_compat(
        &self,
        args: &CompatArgs,
        thunderstore: &Thunderstore,
        data_dir: &std::path::Path,
    ) -> Compat {
        let pack_name = args.modpack.trim().to_lowercase();

        let installed_pack = self.thunderstore_mods().find(|(ts_mod, _)| {
            ts_mod.ident.full_name().to_lowercase() == pack_name
        });
        let installed_version = installed_pack.map(|(ts_mod, _)| ts_mod.ident.version().to_owned());

        // the server's version of the pack, else the installed one, decides
        // what counts as part of the pack
        let target = args.modpack_version.as_deref().and_then(|version| {
            let (owner, name) = args.modpack.trim().split_once('-')?;
            thunderstore
                .find_ident(&VersionIdent::new(owner, name, version), FromBackend::Any)
                .ok()
        });
        let pack = target.or_else(|| {
            installed_pack.and_then(|(ts_mod, _)| ts_mod.id.borrow(thunderstore).ok())
        });

        let mut in_pack: HashSet<String> = HashSet::from([pack_name.clone()]);
        if let Some(pack) = pack {
            in_pack.extend(
                Self::modpack_pins(pack, thunderstore)
                    .iter()
                    .map(|pin| pin.ident().full_name().to_lowercase()),
            );
        }

        let blocked = lower_set(&args.blocked);
        let mut allowed = lower_set(&args.allowed);

        // dependencies of allowed mods are allowed too
        let allowed_deps: Vec<String> = self
            .mods
            .iter()
            .filter(|profile_mod| allowed.contains(&profile_mod.full_name().to_lowercase()))
            .flat_map(|profile_mod| profile_mod.dependencies(thunderstore))
            .map(|dep| dep.ident().full_name().to_lowercase())
            .collect();
        allowed.extend(allowed_deps);

        let extra_mods = self
            .mods
            .iter()
            .filter(|profile_mod| profile_mod.enabled)
            .filter_map(|profile_mod| {
                let full_name = profile_mod.full_name().into_owned();
                let key = full_name.to_lowercase();
                if in_pack.contains(&key) {
                    return None;
                }

                let status = if blocked.contains(&key) {
                    "blocked"
                } else if allowed.contains(&key) {
                    "allowed"
                } else {
                    "unlisted"
                };

                Some(ExtraMod {
                    name: profile_mod.ident().name().replace('_', " "),
                    full_name,
                    status,
                })
            })
            .collect();

        // the installed pack's pins: what Resync would bring the profile to.
        // A mod a higher-priority pack also includes follows that pack.
        let claims = Self::pack_claims(&self.top_packs(thunderstore), thunderstore);
        let mut overridden = Vec::new();

        let off_pin = installed_pack
            .and_then(|(ts_mod, _)| ts_mod.id.borrow(thunderstore).ok())
            .map(|pack| {
                let optional = Self::modpack_optional(pack, thunderstore, data_dir);
                Self::modpack_pins(pack, thunderstore)
                    .into_iter()
                    .map(|pin| match claims.get(&pin.package.uuid) {
                        Some(claim)
                            if claim.pack.package.uuid != pack.package.uuid
                                && claim.pin.ident() != pin.ident() =>
                        {
                            overridden.push(Overridden {
                                name: pin.ident().name().replace('_', " "),
                                pinned: pin.ident().version().to_owned(),
                                used: claim.pin.ident().version().to_owned(),
                                by: claim.pack.package.name().replace('_', " "),
                            });
                            claim.pin
                        }
                        _ => pin,
                    })
                    .collect::<Vec<_>>()
                    .into_iter()
                    .filter_map(|pin| {
                        let pinned = pin.ident().version().to_owned();
                        let name = pin.ident().name().replace('_', " ");

                        match self.get_mod_ok(pin.package.uuid) {
                            None if optional.contains(&pin.package.uuid) => None,
                            None => Some(OffPin {
                                name,
                                installed: None,
                                pinned,
                            }),
                            Some(installed) => {
                                let (ts_mod, _) = installed.as_thunderstore()?;
                                (ts_mod.ident != *pin.ident()).then(|| OffPin {
                                    name,
                                    installed: Some(ts_mod.ident.version().to_owned()),
                                    pinned,
                                })
                            }
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();

        Compat {
            installed_version,
            target_found: target.is_some(),
            extra_mods,
            off_pin,
            overridden,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_addresses() {
        assert_eq!(split_address("1.2.3.4:2456").unwrap(), ("1.2.3.4", 2456));
        assert_eq!(split_address("play.example.com").unwrap(), ("play.example.com", 2456));
        assert!(split_address("").is_err());
    }

    #[test]
    fn parses_a2s_info() {
        let mut reply = b"\xFF\xFF\xFF\xFFI\x11".to_vec();
        reply.extend_from_slice(b"Example Server\0");
        reply.extend_from_slice(b"Example Server\0");
        reply.extend_from_slice(b"valheim\0");
        reply.extend_from_slice(b"Valheim\0");
        reply.extend_from_slice(&[0xD0, 0x1C]); // app id
        reply.extend_from_slice(&[7, 64, 0, b'd', b'w', 0, 0]);
        reply.extend_from_slice(b"0.221.4\0");
        reply.push(0x20);
        reply.extend_from_slice(b"0.221.4,true\0");

        let status = parse_a2s_info(&reply, 42).unwrap();
        assert_eq!(status.name, "Example Server");
        assert_eq!(status.players, 7);
        assert_eq!(status.max_players, 64);
        assert_eq!(status.version, "0.221.4");
        assert_eq!(status.keywords.as_deref(), Some("0.221.4,true"));
        assert_eq!(status.game_version, None);
    }

    #[test]
    fn parses_real_valheim_reply() {
        // captured from a live Valheim server, 2026-12-08 (name changed)
        let hex = "ffffffff49114578616d706c6520506f56004578616d706c6520506f560076616c6865696d00000000032300646c0100312e302e302e3000b13c73140c0e8f92ce4001673d312e302e33322c6e3d34322c6d3d31395c2c31335c3d31355c2c34305c3d315f303a325f363a335f303a345f303a355f305c2c3137002aa00d0000000000";
        let reply: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect();

        let status = parse_a2s_info(&reply, 10).unwrap();
        assert_eq!(status.name, "Example PoV");
        assert_eq!(status.players, 3);
        assert_eq!(status.max_players, 35);
        assert_eq!(status.game_version.as_deref(), Some("1.0.32"));
    }

    #[test]
    fn parses_real_valheim_players() {
        // captured from a live Valheim server, 2026-12-08: names are blank
        let hex = "ffffffff44020000000000008d8e4a460000000000007b8fa145";
        let reply: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect();

        let players = parse_a2s_players(&reply).unwrap();
        assert_eq!(players.len(), 2);
        assert_eq!(players[0].name, "");
        assert_eq!(players[0].online_secs, 12963);
        assert_eq!(players[1].online_secs, 5169);
    }
}
