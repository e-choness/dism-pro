//! The facade's target over a DISM session (TD-0009 A6.5): plans each [`OpRequest`] as
//! `dismpro-cli` does, and applies through [`DismBackend`].

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use dpro_core::{OsError, cancel::CancelToken, id::JobId, plan::Plan};
use dpro_win::dism::{DismApi, Session};

use crate::{
    dism_backend::DismBackend,
    facade::{FacadeTarget, PlanFailure},
    health,
    identity::Facts,
    ops::{self, DriverEntry, PackageEntry, PlanError},
    paths, purge,
    registry::{Hive, OfflineRegistry, OnlineRegistry, RegistryView, Value},
    request::OpRequest,
    servicing::Stamp,
    target_spec::Resolved,
    undo::{self, UndoError},
};

/// `E_INVALIDARG`, for a name DISM can't take (it holds a NUL).
const E_INVALIDARG: i32 = 0x8007_0057_u32.cast_signed();
/// `E_FAIL`, for the few `dpro_win` errors without a code of their own.
const E_FAIL: i32 = 0x8000_4005_u32.cast_signed();

/// The target's registry: the running Windows' or an offline image's hive files.
#[derive(Debug)]
pub enum TargetRegistry {
    Online(OnlineRegistry),
    Offline(OfflineRegistry),
}

impl RegistryView for TargetRegistry {
    fn key_exists(&self, hive: Hive, key: &str) -> bool {
        match self {
            Self::Online(r) => r.key_exists(hive, key),
            Self::Offline(r) => r.key_exists(hive, key),
        }
    }

    fn value(&self, hive: Hive, key: &str, name: &str) -> Option<Value> {
        match self {
            Self::Online(r) => r.value(hive, key, name),
            Self::Offline(r) => r.value(hive, key, name),
        }
    }

    fn control_set(&self) -> String {
        match self {
            Self::Online(r) => r.control_set(),
            Self::Offline(r) => r.control_set(),
        }
    }
}

/// One target's DISM session, for the facade on that target's actor.
#[derive(Debug)]
pub struct DismTarget<'api> {
    resolved: Resolved,
    session: Session<'api>,
    /// The servicing stamp when the session was opened or last reloaded: servicing from
    /// outside leaves an open session's lists stale, so planning reloads it.
    seen: Option<Stamp>,
    /// Extra payload sources for feature enables (`--source`).
    pub sources: Vec<PathBuf>,
    pub limit_access: bool,
}

impl<'api> DismTarget<'api> {
    /// Opens a DISM session on `resolved`.
    ///
    /// # Errors
    /// DISM's error when the image can't be opened.
    pub fn open(api: &'api DismApi, resolved: Resolved) -> dpro_win::error::Result<Self> {
        let session = resolved.open(api)?;
        let mut target = Self {
            resolved,
            session,
            seen: None,
            sources: Vec::new(),
            limit_access: false,
        };
        target.seen = target.registry().map(|r| target.stamp(&r));
        Ok(target)
    }

    #[must_use]
    pub const fn resolved(&self) -> &Resolved {
        &self.resolved
    }

    #[must_use]
    pub const fn session(&self) -> &Session<'api> {
        &self.session
    }

    fn stamp(&self, reg: &TargetRegistry) -> Stamp {
        Stamp::of(reg, &self.resolved.windows_dir, &self.resolved.volume_root)
    }

    /// Reloads the session if servicing moved since it was opened or last reloaded.
    fn refresh(&mut self, reg: &TargetRegistry) -> Result<(), PlanFailure> {
        let now = self.stamp(reg);
        let moved = self.seen.as_ref().is_none_or(|s| s.changed(&now).servicing);
        if moved {
            self.session.reload().map_err(PlanFailure::from)?;
        }
        self.seen = Some(now);
        Ok(())
    }

    fn offline_only(&self) -> Result<(), PlanFailure> {
        if self.resolved.image_root.is_none() {
            return Err(PlanFailure::OfflineOnly);
        }
        Ok(())
    }

    fn staged_drivers(&self) -> Result<Vec<DriverEntry>, PlanFailure> {
        undo::driver_entries(&self.session, false).map_err(PlanFailure::from)
    }

    /// An INF to add, as `DismGetDriverInfo` reads it, by its absolute path (DISM resolves
    /// relative paths against its own working folder).
    fn driver_candidate(&self, inf: &Path) -> Result<DriverEntry, PlanFailure> {
        let inf = std::path::absolute(inf).map_err(|source| {
            PlanFailure::Plan(PlanError::Io {
                path: inf.display().to_string(),
                source,
            })
        })?;
        let (_, package) = self
            .session
            .driver_info(inf.as_os_str())
            .map_err(PlanFailure::from)?;
        let package = package.ok_or_else(|| {
            PlanFailure::Plan(PlanError::Unknown {
                what: "driver package",
                name: inf.display().to_string(),
            })
        })?;
        Ok(DriverEntry {
            inf: inf.to_string_lossy().into_owned(),
            ..undo::driver_entry(&package)
        })
    }
}

impl<'api> FacadeTarget for DismTarget<'api> {
    type Registry = TargetRegistry;
    type Backend<'a>
        = DismBackend<'a, 'api, 'static>
    where
        Self: 'a;

    fn plan(&mut self, op: &OpRequest, cancel: &CancelToken) -> Result<Plan, PlanFailure> {
        let reg = self.registry().ok_or(PlanFailure::TargetGone)?;
        let facts = Facts::read(&reg);
        let (id, build) = (facts.target_id, facts.os_build);
        let plan_err = |e| PlanFailure::Plan(PlanError::Core(e));
        match op {
            OpRequest::Features { names, enable } => {
                self.refresh(&reg)?;
                let current = undo::feature_entries(&self.session).map_err(PlanFailure::from)?;
                cancelled(cancel)?;
                Ok(ops::plan_features(id, build, &current, names, *enable)?)
            }
            OpRequest::PackagesRemove { identities } => {
                self.refresh(&reg)?;
                let current: Vec<_> = self
                    .session
                    .packages()
                    .map_err(PlanFailure::from)?
                    .into_iter()
                    .map(|p| PackageEntry {
                        identity: p.name.to_string_lossy().into_owned(),
                    })
                    .collect();
                cancelled(cancel)?;
                Ok(ops::plan_package_removal(id, build, &current, identities)?)
            }
            OpRequest::DriversAdd {
                paths,
                recurse,
                force_unsigned,
            } => {
                self.offline_only()?;
                self.refresh(&reg)?;
                let infs = ops::collect_infs(paths, *recurse)?;
                let mut candidates = Vec::with_capacity(infs.len());
                for inf in &infs {
                    cancelled(cancel)?;
                    candidates.push(self.driver_candidate(inf)?);
                }
                let staged = self.staged_drivers()?;
                Ok(ops::plan_driver_add(
                    id,
                    build,
                    &staged,
                    &candidates,
                    *force_unsigned,
                    same_bytes,
                )?)
            }
            OpRequest::DriversRemove {
                published,
                allow_boot_critical,
            } => {
                self.offline_only()?;
                self.refresh(&reg)?;
                let staged = self.staged_drivers()?;
                Ok(ops::plan_driver_removal(
                    id,
                    build,
                    &staged,
                    published,
                    *allow_boot_critical,
                    paths::now(),
                )?)
            }
            OpRequest::HealthRestore {
                sources,
                limit_access,
            } => {
                let args = health::RestoreArgs {
                    sources: sources.clone(),
                    limit_access: *limit_access,
                };
                health::plan_restore(id, build, &args).map_err(plan_err)
            }
            OpRequest::Purge => {
                purge::plan_purge(id, build, &self.resolved.volume_root).map_err(PlanFailure::from)
            }
            OpRequest::Undo { job } => {
                self.refresh(&reg)?;
                let root = &self.resolved.volume_root;
                let file = paths::journal_file(root, *job);
                let session = &self.session;
                undo::undo_plan(root, (id, build), &file, |rec, in_doubt| {
                    undo::probe_in_doubt(session, rec, in_doubt)
                })
                .map(|(plan, _)| plan)
                .map_err(PlanFailure::from)
            }
        }
    }

    fn registry(&self) -> Option<TargetRegistry> {
        if self.resolved.image_root.is_none() {
            OnlineRegistry::open().ok().map(TargetRegistry::Online)
        } else {
            OfflineRegistry::load(&self.resolved.windows_dir)
                .ok()
                .map(TargetRegistry::Offline)
        }
    }

    fn windows_dir(&self) -> &Path {
        &self.resolved.windows_dir
    }

    fn volume_root(&self) -> &Path {
        &self.resolved.volume_root
    }

    fn secure_state_dir(&self) -> io::Result<()> {
        dpro_win::security::ensure_admin_only_dir(&paths::state_dir(&self.resolved.volume_root))
            .map_err(io::Error::other)
    }

    fn backend(&mut self, job: JobId) -> DismBackend<'_, 'api, 'static> {
        let quarantine = paths::quarantine_dir(&self.resolved.volume_root, job);
        let mut backend = DismBackend::new(&mut self.session);
        backend.sources.clone_from(&self.sources);
        backend.limit_access = self.limit_access;
        backend.quarantine = Some(quarantine);
        backend
    }
}

impl From<UndoError<dpro_win::Error>> for PlanFailure {
    fn from(e: UndoError<dpro_win::Error>) -> Self {
        match e {
            UndoError::Refused { why, .. } => Self::Undo(why),
            UndoError::Io { path, source } => Self::Plan(PlanError::Io {
                path: path.display().to_string(),
                source,
            }),
            UndoError::Journal(e) => Self::Journal(e),
            UndoError::Plan(e) => Self::Plan(PlanError::Core(e)),
            UndoError::Probe(e) => e.into(),
        }
    }
}

impl From<purge::PurgeError> for PlanFailure {
    fn from(e: purge::PurgeError) -> Self {
        Self::Plan(match e {
            purge::PurgeError::Core(e) => PlanError::Core(e),
            purge::PurgeError::Io { path, source } => PlanError::Io {
                path: path.display().to_string(),
                source,
            },
        })
    }
}

impl From<PlanError> for PlanFailure {
    fn from(e: PlanError) -> Self {
        Self::Plan(e)
    }
}

fn cancelled(cancel: &CancelToken) -> Result<(), PlanFailure> {
    if cancel.is_cancelled() {
        Err(PlanFailure::Cancelled)
    } else {
        Ok(())
    }
}

/// A `dpro_win` error as the facade reports it: its code, or a generic one for the few errors
/// without a code.
impl From<dpro_win::Error> for PlanFailure {
    fn from(e: dpro_win::Error) -> Self {
        Self::Os(match e {
            dpro_win::Error::Os(e) | dpro_win::Error::Dism { source: e, .. } => e,
            dpro_win::Error::InteriorNul => OsError {
                code: E_INVALIDARG,
                api: "DISM",
            },
            _ => OsError {
                code: E_FAIL,
                api: "DISM",
            },
        })
    }
}

/// Whether two INFs are byte for byte the same: an identical package is already staged
/// (TD-0002 §5.6). An unreadable file counts as different, so the add is planned and DISM
/// decides.
fn same_bytes(a: &str, b: &str) -> bool {
    matches!((fs::read(a), fs::read(b)), (Ok(x), Ok(y)) if x == y)
}
