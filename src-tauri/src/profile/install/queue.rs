use std::{
    collections::VecDeque,
    fs,
    future::Future,
    io::Cursor,
    iter,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
};

use eyre::{Context, Result, bail, eyre};
use itertools::Itertools;
use tauri::AppHandle;
use tokio::sync::{Notify, futures::Notified, oneshot};
use tracing::{debug, info, warn};
use uuid::Uuid;
use zip::ZipArchive;

use crate::{logger, state::ManagerExt, util::error::IoResultExt};

use super::{
    CancelBehavior, HideReason, InstallError, InstallEvent, InstallOptions, InstallResult,
    InstallTask, ModInstall, check_cancel, emit,
};

pub struct InstallQueue {
    state: Mutex<State>,
    /// Notified when a batch is pushed to the queue.
    notify_push: Notify,
    /// Notified when all batches have been completed.
    notify_empty: Notify,
    cancel: AtomicBool,
}

#[derive(Default)]
struct State {
    pending: VecDeque<InstallBatch>,
    /// The profile id and package uuids of the currently installing batch.
    processing: Option<(i64, Vec<Uuid>)>,
}

impl InstallQueue {
    pub fn new(app: AppHandle) -> Arc<Self> {
        let cancel = AtomicBool::new(false);

        let this = Arc::new(Self {
            state: Mutex::new(State::default()),
            notify_push: Notify::new(),
            notify_empty: Notify::new(),
            cancel,
        });

        tauri::async_runtime::spawn(handle_queue(Arc::clone(&this), app));

        this
    }

    pub fn wait_for_empty(&'_ self) -> Notified<'_> {
        self.notify_empty.notified()
    }

    pub fn cancel_all(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }

    pub fn lock(&'_ self) -> InstallQueueLock<'_> {
        InstallQueueLock {
            state: self.state.lock().unwrap(),
            queue: self,
        }
    }

    /// Queue mods to be installed. Returns a future that resolves when the batch is completed,
    /// errors out, or is cancelled.
    ///
    /// This checks for mods already in the queue and skips them.
    pub fn install(
        &self,
        mods: impl IntoIterator<Item = ModInstall>,
        profile_id: i64,
        options: InstallOptions,
        app: &AppHandle,
    ) -> impl Future<Output = InstallResult<()>> {
        self.lock().push_batch(mods, profile_id, options, app)
    }

    /// Queue mods to be installed, along with their dependencies. Returns a future that resolves
    /// when the batch is completed, errors out, or is cancelled.
    ///
    /// This checks for mods already in the queue *and* already installed ones and skips them.
    ///
    /// If `allow_multiple` is `false`, it also checks if "root" mod(s) are already installed
    /// and errors out of that's the case.
    pub fn install_with_deps(
        &self,
        mods: Vec<ModInstall>,
        profile_id: i64,
        options: InstallOptions,
        allow_multiple: bool,
        app: &AppHandle,
    ) -> Result<impl Future<Output = InstallResult<()>>> {
        self.lock()
            .push_with_deps(mods, profile_id, options, allow_multiple, app)
    }
}

/// A RAII guard for the inner state of the [`InstallQueue`].
pub struct InstallQueueLock<'a> {
    state: MutexGuard<'a, State>,
    queue: &'a InstallQueue,
}

impl InstallQueueLock<'_> {
    /// Whether any mods are currently being installed.
    pub fn is_processing(&self) -> bool {
        self.state.processing.is_some()
    }

    /// Whether any mods are queued for this installation on this profile.
    pub fn has_any_for_profile(&self, profile_id: i64) -> bool {
        self.state
            .processing
            .as_ref()
            .is_some_and(|(other_profile_id, _)| *other_profile_id == profile_id)
            || self
                .state
                .pending
                .iter()
                .any(|batch| batch.profile_id == profile_id)
    }

    pub fn has_mod(&self, uuid: Uuid, profile_id: i64) -> bool {
        self.state
            .processing
            .as_ref()
            .is_some_and(|(other_profile_id, other_uuids)| {
                *other_profile_id == profile_id && other_uuids.contains(&uuid)
            })
            || self.state.pending.iter().any(|batch| {
                batch.profile_id == profile_id
                    && batch.mods.iter().any(|install| install.uuid() == uuid)
            })
    }

    fn push_batch<I>(
        &mut self,
        mods: I,
        profile_id: i64,
        options: InstallOptions,
        app: &AppHandle,
    ) -> impl Future<Output = InstallResult<()>> + use<I>
    where
        I: IntoIterator<Item = ModInstall>,
    {
        let (tx, rx) = oneshot::channel();

        let mods = mods
            .into_iter()
            .filter(|install| !self.has_mod(install.uuid(), profile_id))
            .collect_vec();

        let mod_count = mods.len();
        let bytes = mods.iter().map(|install| install.file_size as i64).sum();

        let batch = InstallBatch {
            mods,
            options,
            profile_id,
            on_complete: tx,
        };

        if mod_count > 0 {
            info!(len = mod_count, options = ?batch.options, "pushing batch to install queue");
            self.state.pending.push_back(batch);
            self.queue.notify_push.notify_waiters();

            emit(
                InstallEvent::AddCount {
                    mods: mod_count,
                    bytes,
                },
                app,
            );
        } else {
            info!(options = ?batch.options, "no mods to install, completing batch immediately");
            // complete the task immediately since there are no mods to install
            batch.complete(Ok(()), app);
        }

        async move {
            match rx.await {
                Ok(Ok(())) => Ok(()),
                Ok(Err(err)) => Err(err),
                Err(err) => Err(InstallError::Error(eyre!(err))),
            }
        }
    }

    fn push_with_deps(
        &mut self,
        mods: Vec<ModInstall>,
        profile_id: i64,
        options: InstallOptions,
        allow_multiple: bool,
        app: &AppHandle,
    ) -> Result<impl Future<Output = InstallResult<()>> + use<>> {
        let mods = {
            let manager = app.lock_manager();
            let thunderstore = app.lock_thunderstore();
            let (_, profile) = manager.profile_by_id(profile_id)?;

            if !allow_multiple && mods.len() == 1 && profile.has_mod(mods[0].uuid()) {
                bail!("mod is already installed");
            }

            // Modpack Edition: the same mod from the other site
            if !allow_multiple
                && mods.len() == 1
                && let Ok(borrowed) = mods[0].id.borrow(&thunderstore)
                && let Some(other) =
                    profile.same_named_mod(borrowed.package.full_name(), borrowed.package.uuid)
            {
                let from = other
                    .as_thunderstore()
                    .map(|(ts_mod, _)| ts_mod.id.backend)
                    .unwrap_or_default();
                bail!(
                    "{} is already installed (from {from:?}); remove that copy first to install this one",
                    other.full_name()
                );
            }

            let upgrade_deps = options.upgrade_deps;
            let skip_missing = &options.skip_missing;
            let held = &options.held;

            // find the missing (and, if enabled, outdated) dependencies of each mod
            // and flatten them into one vec
            let mods = mods
                .into_iter()
                .map(|install| {
                    let borrowed = install.id.borrow(&thunderstore)?;

                    let missing = profile
                        .missing_deps(borrowed.dependencies(), &thunderstore)
                        .filter(|dep| !skip_missing.contains(&dep.package.uuid))
                        .map(ModInstall::from);

                    let outdated = upgrade_deps
                        .then(|| {
                            profile
                                .outdated_deps(borrowed.dependencies(), &thunderstore)
                                .filter(|(dep, installed)| {
                                    let keep = held.contains(&dep.package.uuid);
                                    if keep {
                                        info!(
                                            installed = %installed.ident(),
                                            wanted = %dep.ident(),
                                            "keeping modpack version of dependency"
                                        );
                                    }
                                    !keep
                                })
                                .map(|(dep, installed)| {
                                    info!(
                                        from = %installed.ident(),
                                        to = %dep.ident(),
                                        "upgrading outdated dependency"
                                    );

                                    let install = ModInstall::new(dep)
                                        .with_state(installed.enabled)
                                        .with_time(installed.install_time);

                                    match profile.index_of(installed.uuid()) {
                                        Ok(index) => install.with_index(index),
                                        Err(_) => install,
                                    }
                                })
                        })
                        .into_iter()
                        .flatten();

                    Ok(iter::once(install).chain(missing).chain(outdated))
                })
                .flatten_ok()
                .collect::<Result<Vec<_>>>()
                .context("failed to resolve dependencies")?;

            dedupe_keep_highest(mods)
                .into_iter()
                .rev() // install dependencies first
                .collect_vec()
        };

        Ok(self.push_batch(mods, profile_id, options, app))
    }

    fn pop_next(&mut self) -> Option<InstallBatch> {
        let next = self.state.pending.pop_front();
        self.state.processing = next.as_ref().map(|batch| {
            (
                batch.profile_id,
                batch.mods.iter().map(super::ModInstall::uuid).collect(),
            )
        });
        next
    }
}

pub struct InstallBatch {
    mods: Vec<ModInstall>,
    options: InstallOptions,
    profile_id: i64,
    on_complete: oneshot::Sender<InstallResult<()>>,
}

impl InstallBatch {
    fn complete(self, result: InstallResult<()>, app: &AppHandle) {
        match self.on_complete.send(result) {
            Ok(()) => (),
            // The receiver was dropped (meaning the original caller doesn't care anymore), however
            // if we succeeded or was cancelled we don't care either ...
            Err(Ok(())) => (),
            Err(Err(InstallError::Cancelled)) => (),
            Err(Err(InstallError::Error(err))) => {
                // ... but on errors we want to log the error and notify the frontend.
                logger::log_webview_err("Failed to install batch", err, app);
            }
        }
    }
}

async fn handle_queue(queue: Arc<InstallQueue>, app: AppHandle) {
    // continously wait for new batches to be pushed and process them
    loop {
        queue.notify_push.notified().await;
        queue.cancel.store(false, Ordering::SeqCst);

        debug!("started processing batches");

        let mut reason = HideReason::Done;

        emit(InstallEvent::Show, &app);

        loop {
            let batch = queue.lock().pop_next();

            match batch {
                Some(batch) => {
                    reason = handle_batch(batch, &queue.cancel, &app).await;
                }
                None => break,
            }
        }

        debug!(?reason, "finished processing batches");

        emit(InstallEvent::Hide { reason }, &app);

        app.lock_manager()
            .cache_mods(&app.lock_thunderstore(), &app.lock_prefs())
            .ok();

        queue.notify_empty.notify_waiters();
    }
}

async fn handle_batch(batch: InstallBatch, cancel: &AtomicBool, app: &AppHandle) -> HideReason {
    let mut result = Ok(());
    let mut reason = HideReason::Done;

    for (i, install) in batch.mods.iter().enumerate() {
        result = handle_install(&batch, i, cancel, app).await;

        match result {
            Ok(()) => (),
            Err(InstallError::Cancelled) => {
                rollback_batch(&batch, app, i).unwrap_or_else(|err| {
                    warn!("failed to rollback cancelled installation: {}", err);
                });

                // cancel all pending bathes
                let mut handle = app.install_queue().lock();
                for batch in handle.state.pending.drain(..) {
                    batch.complete(Err(InstallError::Cancelled), app);
                }

                reason = HideReason::Cancelled;
                break;
            }
            Err(InstallError::Error(err)) => {
                rollback_batch(&batch, app, i)
                    .unwrap_or_else(|err| warn!(?err, "failed to rollback failed installation",));

                result = Err(InstallError::Error(
                    err.wrap_err(format!("failed to install {}", install.ident)),
                ));

                reason = HideReason::Error;
                break;
            }
        }
    }

    info!(len = batch.mods.len(), "completed batch");

    batch.complete(result, app);
    reason
}

fn rollback_batch(batch: &InstallBatch, app: &AppHandle, count: usize) -> Result<()> {
    match batch.options.cancel_behavior {
        CancelBehavior::Individual => Ok(()),
        CancelBehavior::Prevent => {
            warn!("tried to roll back batch with CancelBehavior::Prevent!");

            Ok(())
        }
        CancelBehavior::Batch => {
            info!(
                batch_len = batch.mods.len(),
                rollback_count = count,
                "rolling back batch"
            );

            let mut manager = app.lock_manager();

            let (_, profile) = manager.profile_by_id_mut(batch.profile_id)?;

            for installed in batch.mods.iter().take(count) {
                profile
                    .force_remove_mod(installed.uuid())
                    .unwrap_or_else(|err| {
                        warn!(
                            ident = %installed.ident,
                            ?err, "failed to rollback installed mod");
                    });
            }

            profile.save(app, true)?;
            Ok(())
        }
    }
}

async fn handle_install(
    batch: &InstallBatch,
    index: usize,
    cancel: &AtomicBool,
    app: &AppHandle,
) -> InstallResult<()> {
    match try_cache_install(batch, index, app)? {
        CacheStatus::Hit => Ok(()),
        CacheStatus::Miss => {
            let bytes = super::download::download(&batch.mods[index], cancel, &batch.options, app)
                .await
                .context("error while downloading")?;
            install_from_download(bytes, batch, index, cancel, app)
                .context("error while installing")?;

            Ok(())
        }
    }
}

enum CacheStatus {
    Hit,
    Miss,
}

fn try_cache_install(batch: &InstallBatch, index: usize, app: &AppHandle) -> Result<CacheStatus> {
    let install = &batch.mods[index];

    let cache_path = super::cache::path(&install.ident, &app.lock_prefs());

    if !cache_path.exists() {
        return Ok(CacheStatus::Miss);
    }

    emit(
        InstallEvent::set_task(&install.ident, InstallTask::Install),
        app,
    );

    let mut manager = app.lock_manager();

    let (game, profile) = manager.profile_by_id_mut(batch.profile_id)?;
    if let Some(callback) = &batch.options.before_install {
        callback(install, profile)?;
    }

    debug!(
        ident = %install.ident,
        "cache hit, installing from cache"
    );

    let package_name = install.ident.full_name();
    let mut installer = game.mod_loader.installer_for(package_name);
    installer.install(&cache_path, package_name, profile)?;

    install.clone().insert_into(profile)?;

    profile.save(app, true)?;

    emit(
        InstallEvent::AddProgress {
            mods: 1,
            bytes: install.file_size as i64,
        },
        app,
    );

    Ok(CacheStatus::Hit)
}

fn install_from_download(
    data: Vec<u8>,
    batch: &InstallBatch,
    index: usize,
    cancel: &AtomicBool,
    app: &AppHandle,
) -> InstallResult<()> {
    let manager = app.lock_manager();

    let install = &batch.mods[index];

    let cache_path = super::cache::path(&install.ident, &app.lock_prefs());
    let package_name = install.ident.full_name();

    let (game, _) = manager.profile_by_id(batch.profile_id)?;
    drop(manager);

    fs::create_dir_all(&cache_path).fs_context("creating mod cache dir", &cache_path)?;

    let mut installer = game.mod_loader.installer_for(package_name);

    emit(
        InstallEvent::set_task(&install.ident, InstallTask::Extract),
        app,
    );

    let mut archive = ZipArchive::new(Cursor::new(data)).context("failed to open archive")?;

    // Modpack Edition: remember which mods a modpack marks optional
    let data_dir = app.lock_prefs().data_dir.to_path_buf();
    crate::profile::optional::record(&install.ident, &mut archive, &data_dir);
    crate::profile::pack_server::record(&install.ident, &mut archive, &data_dir);

    installer
        .extract(archive, package_name, cache_path.clone())
        .inspect_err(|_| {
            // the cached mod is probably in an invalid state, so remove it
            fs::remove_dir_all(&cache_path).unwrap_or_else(|err| {
                warn!(
                    "failed to clean up after failed extraction of {}: {:#}",
                    install.ident, err
                );
            });
        })
        .context("error while extracting")?;

    check_cancel(cancel, &batch.options)?;

    emit(
        InstallEvent::set_task(&install.ident, InstallTask::Install),
        app,
    );

    let mut manager = app.lock_manager();
    let (_, profile) = manager.profile_by_id_mut(batch.profile_id)?;

    if let Some(callback) = &batch.options.before_install {
        callback(install, profile)?;
    }

    debug!(
        ident = %install.ident,
        "installing mod"
    );

    installer.install(&cache_path, package_name, profile)?;
    install.clone().insert_into(profile)?;

    profile.save(app, true)?;

    emit(InstallEvent::AddProgress { mods: 1, bytes: 0 }, app);

    Ok(())
}

/// Removes duplicate installs of the same package, keeping the position of the
/// first occurrence.
///
/// A version pinned by a modpack always wins. Otherwise the highest requested
/// version wins, so when several mods depend on different versions of the
/// same package the newest one is installed instead of whichever came first.
fn dedupe_keep_highest(mods: Vec<ModInstall>) -> Vec<ModInstall> {
    fn version_of(install: &ModInstall) -> Option<semver::Version> {
        install.ident.version().parse().ok()
    }

    let mut result: Vec<ModInstall> = Vec::with_capacity(mods.len());

    for install in mods {
        match result.iter_mut().find(|existing| existing.uuid() == install.uuid()) {
            Some(existing) => {
                let replace = if existing.pinned {
                    false
                } else if install.pinned {
                    true
                } else {
                    matches!(
                        (version_of(&install), version_of(existing)),
                        (Some(new), Some(old)) if new > old
                    )
                };

                if replace {
                    // keep the existing entry's state/position settings
                    existing.id = install.id;
                    existing.ident = install.ident;
                    existing.file_size = install.file_size;
                    existing.pinned = install.pinned;
                }
            }
            None => result.push(install),
        }
    }

    result
}
