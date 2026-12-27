//! Keeps the logs of the last few game sessions.
//!
//! Mod loaders (and Unity's own `Player.log`) overwrite their log on every start, so just
//! before launching, the logs of the previous session are copied to
//! `<profile>/log-history/<time the session ended>/`.

use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use chrono::{DateTime, Local, NaiveDateTime};
use eyre::{Context, Result};
use tracing::{info, warn};

use crate::profile::ManagedGame;

/// Excluded from exports and server deployments, which spell the name out: logs
/// have personal details, like the user name in paths.
const DIR_NAME: &str = "log-history";
const NAME_FORMAT: &str = "%Y-%m-%d_%H-%M-%S";
/// How many sessions to keep for each profile.
const KEEP: usize = 10;
/// Both logs are last written when the game closes; further apart than this
/// means they are from different sessions.
const SAME_SESSION: Duration = Duration::from_secs(5 * 60);

impl ManagedGame {
    /// Saves the previous session's logs. Never stops the launch: failures are only logged.
    pub(super) fn save_log_history(&self, game_dir: &Path) {
        let Some(relative) = self.game.mod_loader.log_path() else {
            return;
        };

        // the active profile goes first, so it wins if two are equally close to Player.log
        let active = self.active_profile();
        let logs: Vec<(&Path, PathBuf)> = std::iter::once(active)
            .chain(self.profiles.iter().filter(|p| p.id != active.id))
            .map(|p| (p.path.as_path(), p.path.join(relative)))
            .collect();

        save_logs(&logs, unity_log_path(game_dir).as_deref());
    }
}

/// `logs` holds each profile's directory and mod loader log, the active profile first.
fn save_logs(logs: &[(&Path, PathBuf)], unity_log: Option<&Path>) {
    // Unity's log is shared by all profiles, so it belongs to the one that ran last,
    // which isn't always the one being launched now.
    let unity_owner = unity_log.and_then(|unity_log| {
        let time = modified(unity_log)?;
        logs.iter()
            .enumerate()
            .filter_map(|(i, (_, log))| Some((i, time_between(modified(log)?, time))))
            .filter(|(_, apart)| *apart <= SAME_SESSION)
            .min_by_key(|(_, apart)| *apart)
            .map(|(i, _)| i)
    });

    for (i, (profile_dir, log)) in logs.iter().enumerate() {
        let is_owner = unity_owner == Some(i);
        if i != 0 && !is_owner {
            continue;
        }

        let extra = unity_log.filter(|_| is_owner);
        if let Err(err) = save_session(profile_dir, log, extra) {
            warn!("failed to save previous log {}: {:#}", log.display(), err);
        }
    }
}

fn save_session(profile_dir: &Path, log: &Path, unity_log: Option<&Path>) -> Result<()> {
    let Some(time) = modified(log) else {
        return Ok(()); // the profile hasn't been run yet
    };

    if !log.is_file() || in_use(log) {
        return Ok(());
    }

    let history = profile_dir.join(DIR_NAME);
    let name = DateTime::<Local>::from(time)
        .format(NAME_FORMAT)
        .to_string();
    let target = history.join(&name);

    if target.exists() {
        return Ok(()); // already saved, the game hasn't run since
    }

    // copy under another name first, so an interrupted copy isn't taken for a full one
    let partial = history.join(format!("{name}.partial"));
    fs::create_dir_all(&partial).context("failed to create log history directory")?;

    for file in std::iter::once(log).chain(unity_log) {
        if let Some(file_name) = file.file_name() {
            fs::copy(file, partial.join(file_name))
                .with_context(|| format!("failed to copy {}", file.display()))?;
        }
    }

    fs::rename(&partial, &target).context("failed to finish saving logs")?;
    info!(path = %target.display(), "saved logs of previous session");

    prune(&history)
}

/// Deletes the oldest sessions. Only touches directories named by us.
fn prune(history: &Path) -> Result<()> {
    let mut sessions: Vec<_> = history
        .read_dir()?
        .filter_map(std::result::Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|ty| ty.is_dir()))
        .filter_map(|entry| {
            let name = entry.file_name();
            let time = NaiveDateTime::parse_from_str(name.to_str()?, NAME_FORMAT).ok()?;
            Some((time, entry.path()))
        })
        .collect();

    sessions.sort_by(|a, b| b.cmp(a));

    for (_, path) in sessions.into_iter().skip(KEEP) {
        fs::remove_dir_all(&path)
            .with_context(|| format!("failed to delete old logs at {}", path.display()))?;
    }

    Ok(())
}

fn modified(path: &Path) -> Option<SystemTime> {
    path.metadata().ok()?.modified().ok()
}

fn time_between(a: SystemTime, b: SystemTime) -> Duration {
    a.duration_since(b).unwrap_or_else(|err| err.duration())
}

/// Whether a running game still has the log open.
#[cfg(target_os = "windows")]
fn in_use(path: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;

    fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(path)
        .is_err()
}

#[cfg(not(target_os = "windows"))]
fn in_use(_path: &Path) -> bool {
    false
}

/// Finds `Player.log`, which has crash details that mod loader logs lack.
#[cfg(target_os = "windows")]
fn unity_log_path(game_dir: &Path) -> Option<PathBuf> {
    // <Game>_Data/app.info has the company on the first line and the product on the second
    let app_info = game_dir
        .read_dir()
        .ok()?
        .filter_map(std::result::Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().ends_with("_Data"))
        .find_map(|entry| fs::read_to_string(entry.path().join("app.info")).ok())?;

    let (company, product) = parse_app_info(&app_info)?;

    Some(
        dirs_next::home_dir()?
            .join("AppData/LocalLow")
            .join(company)
            .join(product)
            .join("Player.log"),
    )
}

#[cfg(not(target_os = "windows"))]
fn unity_log_path(_game_dir: &Path) -> Option<PathBuf> {
    None
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn parse_app_info(text: &str) -> Option<(&str, &str)> {
    let mut lines = text.lines().map(str::trim);
    let company = lines.next().filter(|line| !line.is_empty())?;
    let product = lines.next().filter(|line| !line.is_empty())?;
    Some((company, product))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str, time: SystemTime) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(time)
            .unwrap();
    }

    fn sessions(profile: &Path) -> Vec<PathBuf> {
        let Ok(dir) = profile.join(DIR_NAME).read_dir() else {
            return Vec::new();
        };
        let mut paths: Vec<_> = dir.map(|entry| entry.unwrap().path()).collect();
        paths.sort();
        paths
    }

    fn at(secs: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000 + secs)
    }

    #[test]
    fn keeps_newest_sessions_and_foreign_files() {
        let temp = tempfile::tempdir().unwrap();
        let profile = temp.path().join("a");
        let log = profile.join("BepInEx/LogOutput.log");
        let unity = temp.path().join("Player.log");
        fs::create_dir_all(profile.join(DIR_NAME).join("my notes")).unwrap();

        for i in 0..13 {
            write(&log, &format!("run {i}"), at(i * 1000));
            write(&unity, &format!("unity {i}"), at(i * 1000 + 3));
            // launching twice without a new session must not add a copy
            save_logs(&[(&profile, log.clone())], Some(&unity));
            save_logs(&[(&profile, log.clone())], Some(&unity));
        }

        let kept = sessions(&profile);
        assert_eq!(kept.len(), KEEP + 1); // and "my notes"
        assert!(profile.join(DIR_NAME).join("my notes").exists());

        for (path, i) in kept.iter().zip(3..13) {
            let read = |name| fs::read_to_string(path.join(name)).unwrap();
            assert_eq!(read("LogOutput.log"), format!("run {i}"));
            assert_eq!(read("Player.log"), format!("unity {i}"));
        }
        assert!(log.exists());
    }

    #[test]
    fn unity_log_goes_to_the_profile_that_ran_last() {
        let temp = tempfile::tempdir().unwrap();
        let [active, last, old] = ["active", "last", "old"].map(|name| temp.path().join(name));
        let log = |profile: &Path| profile.join("BepInEx/LogOutput.log");
        let unity = temp.path().join("Player.log");

        write(&log(&active), "active", at(0));
        write(&log(&last), "last", at(5000));
        write(&log(&old), "old", at(1000));
        write(&unity, "unity", at(5010));

        let logs = [&active, &last, &old].map(|p| (p.as_path(), log(p)));
        save_logs(&logs, Some(&unity));

        let active = sessions(&active);
        assert_eq!(active.len(), 1);
        assert!(!active[0].join("Player.log").exists());

        let last = sessions(&last);
        assert_eq!(last.len(), 1);
        assert!(last[0].join("Player.log").exists());

        assert!(sessions(&old).is_empty());
    }

    #[test]
    fn nothing_to_save_before_the_first_run() {
        let temp = tempfile::tempdir().unwrap();
        let log = temp.path().join("BepInEx/LogOutput.log");
        save_logs(&[(temp.path(), log)], None);
        assert!(sessions(temp.path()).is_empty());
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn skips_the_log_of_a_running_game() {
        let temp = tempfile::tempdir().unwrap();
        let log = temp.path().join("BepInEx/LogOutput.log");
        write(&log, "running", at(0));

        let open = fs::File::options().append(true).open(&log).unwrap();
        save_logs(&[(temp.path(), log.clone())], None);
        assert!(sessions(temp.path()).is_empty());

        drop(open);
        save_logs(&[(temp.path(), log)], None);
        assert_eq!(sessions(temp.path()).len(), 1);
    }

    #[test]
    fn reads_app_info() {
        assert_eq!(
            parse_app_info("IronGate\r\nValheim"),
            Some(("IronGate", "Valheim"))
        );
        assert_eq!(parse_app_info("IronGate"), None);
    }
}
