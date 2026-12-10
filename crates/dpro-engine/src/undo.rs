//! Undo of a journaled job (TD-0001 §5.2): the inverse changes become a new plan, previewed and
//! journaled like any other. Moved from `dismpro-cli` so the GUI's Activity page and A6's facade
//! call the same code (TD-0009 A5.5, A6.5).

use std::{fs, io, path::Path, path::PathBuf};

use dpro_core::{
    id::{JobId, TargetId},
    plan::{OpDescriptor, OsBuild, PLAN_SCHEMA, Plan, PlanDoc, PlanSummary},
};

use crate::{
    identity::UNKNOWN_TARGET,
    journal::{self, JournalError, Recovered},
    ops::Probed,
    paths,
};

/// Why a job can't be undone. Each is one of the CLI's `journal-*` messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UndoRefusal {
    /// The journal belongs to another installation.
    OtherTarget,
    /// The target's build changed since the job ran.
    OtherBuild { then: u32, now: u32 },
    /// Another job already undid it.
    AlreadyUndone { by: JobId },
    /// None of its changes has an inverse (TD-0001 §9).
    NothingToUndo,
}

/// Why [`undo_plan`] made no plan. `E` is the probe's error.
#[derive(Debug, thiserror::Error)]
pub enum UndoError<E> {
    #[error("job {job} can't be undone: {why:?}")]
    Refused { job: JobId, why: UndoRefusal },
    #[error("{}: {source}", path.display())]
    Io { path: PathBuf, source: io::Error },
    #[error(transparent)]
    Journal(#[from] JournalError),
    #[error(transparent)]
    Plan(#[from] dpro_core::Error),
    #[error("the probe failed")]
    Probe(E),
}

/// The plan that undoes a journaled job, and the job it undoes. Refused for another
/// installation, another build, a job that was already undone, or one with nothing to undo. For
/// an interrupted job, `probe` checks the changes without an outcome against the image
/// ([`probe_in_doubt`] on Windows).
///
/// # Errors
/// [`UndoError::Refused`] with the reason, or the error that stopped reading or probing.
pub fn undo_plan<E>(
    volume_root: &Path,
    (target_id, os_build): (TargetId, OsBuild),
    journal_file: &Path,
    probe: impl FnOnce(&Recovered, &[u32]) -> Result<Probed, E>,
) -> Result<(Plan, JobId), UndoError<E>> {
    let io_at = |path: &Path| {
        let path = path.to_path_buf();
        move |source| UndoError::Io { path, source }
    };
    let bytes = fs::read(journal_file).map_err(io_at(journal_file))?;
    let mut rec = journal::read(&bytes)?;
    let job = rec.begin.job;
    let refuse = |why| UndoError::Refused { job, why };
    let known = |t: TargetId| t != UNKNOWN_TARGET;
    if known(rec.begin.target) && known(target_id) && rec.begin.target != target_id {
        return Err(refuse(UndoRefusal::OtherTarget));
    }
    if rec.begin.os_build.build != os_build.build {
        return Err(refuse(UndoRefusal::OtherBuild {
            then: rec.begin.os_build.build,
            now: os_build.build,
        }));
    }
    let dir = paths::journal_dir(volume_root);
    let entries = journal::list(&dir).map_err(io_at(&dir))?;
    if let Some(by) = journal::undone_by(&entries, job) {
        return Err(refuse(UndoRefusal::AlreadyUndone { by }));
    }
    let report = journal::analyze(&rec);
    let probed = if report.status.is_none() && !report.without_outcome.is_empty() {
        probe(&rec, &report.without_outcome).map_err(UndoError::Probe)?
    } else {
        Probed::default()
    };
    // Inverses that probing found stand in for learned records lost in the crash.
    rec.records
        .extend(probed.learned.into_iter().map(journal::Record::Learned));
    let changes = journal::undo_changes(&rec, &probed.applied, paths::now());
    if changes.is_empty() {
        // TD-0001 §9 offers no undo for these. An empty plan ("Nothing to do", exit 0) would
        // read as if the job were already reversed, so say why instead.
        return Err(refuse(UndoRefusal::NothingToUndo));
    }
    let doc = PlanDoc {
        schema: PLAN_SCHEMA.to_owned(),
        target: target_id,
        os_build,
        op: OpDescriptor {
            id: "journal.undo".into(),
            title_key: "op-journal-undo".into(),
            category: "journal".into(),
            cancellable: false,
        },
        changes,
        groups: Vec::new(),
        summary: PlanSummary::default(),
    };
    Ok((Plan::from_doc(doc)?, job))
}

#[cfg(windows)]
pub use session::{driver_entries, driver_entry, feature_entries, is_enabled, probe_in_doubt};

#[cfg(windows)]
mod session {
    use std::ffi::OsStr;

    use dpro_core::plan::ChangeKind;
    use dpro_win::dism::{DriverPackageInfo, Session};

    use crate::{
        journal::Recovered,
        ops::{self, DriverEntry, DriverSignature, FeatureEntry, Probed},
    };

    /// Which of an interrupted job's `in_doubt` changes landed. Lists only what those changes
    /// need: features (a listing can take a minute) when a feature change is in doubt, the
    /// driver store when a driver change is. Other kinds stay in doubt, and undo skips them.
    ///
    /// # Errors
    /// DISM's error from a listing.
    pub fn probe_in_doubt(
        session: &Session<'_>,
        rec: &Recovered,
        in_doubt: &[u32],
    ) -> dpro_win::error::Result<Probed> {
        let mut probed = Probed::default();
        if ops::in_doubt_has(rec, in_doubt, |k| {
            matches!(k, ChangeKind::FeatureState { .. })
        }) {
            probed.applied = ops::probe_features(rec, in_doubt, &feature_entries(session)?);
        }
        if ops::in_doubt_has(rec, in_doubt, |k| {
            matches!(
                k,
                ChangeKind::DriverAdd { .. } | ChangeKind::DriverRemove { .. }
            )
        }) {
            let staged = driver_entries(session, false)?;
            let identity = |inf: &str| {
                let (_, package) = session.driver_info(OsStr::new(inf)).ok()?;
                package.map(|p| driver_entry(&p))
            };
            let drivers = ops::probe_drivers(rec, in_doubt, &staged, identity);
            probed.applied.extend(drivers.applied);
            probed.learned.extend(drivers.learned);
        }
        Ok(probed)
    }

    /// The driver packages of an open session, as the planners and the probe take them.
    ///
    /// # Errors
    /// DISM's error from the listing.
    pub fn driver_entries(
        session: &Session<'_>,
        all: bool,
    ) -> dpro_win::error::Result<Vec<DriverEntry>> {
        Ok(session.drivers(all)?.iter().map(driver_entry).collect())
    }

    /// One driver package as the planners take it.
    #[must_use]
    pub fn driver_entry(p: &DriverPackageInfo) -> DriverEntry {
        DriverEntry {
            published: p.published_name.to_string_lossy().into_owned(),
            inf: p.original_file.to_string_lossy().into_owned(),
            inbox: p.inbox,
            boot_critical: p.boot_critical,
            signature: match p.signature {
                dpro_win::dism::DismDriverSignatureSigned => DriverSignature::Signed,
                dpro_win::dism::DismDriverSignatureUnsigned => DriverSignature::Unsigned,
                _ => DriverSignature::Unknown,
            },
            provider: p.provider.to_string_lossy().into_owned(),
            class: p.class_name.to_string_lossy().into_owned(),
            version: p.version,
            date: format!(
                "{:04}-{:02}-{:02}",
                p.date.wYear, p.date.wMonth, p.date.wDay
            ),
        }
    }

    /// The features of an open session, as the planners and the undo probe take them.
    ///
    /// # Errors
    /// DISM's error from the listing.
    pub fn feature_entries(session: &Session<'_>) -> dpro_win::error::Result<Vec<FeatureEntry>> {
        Ok(session
            .features()?
            .into_iter()
            .map(|f| FeatureEntry {
                name: f.name.to_string_lossy().into_owned(),
                enabled: is_enabled(f.state),
            })
            .collect())
    }

    /// Installed or install-pending counts as enabled (`DismStateInstalled`,
    /// `DismStateInstallPending`).
    #[must_use]
    pub fn is_enabled(state: i32) -> bool {
        matches!(state, 4 | 5)
    }
}

#[cfg(test)]
mod tests {
    use std::convert::Infallible;

    use dpro_core::{
        plan::{Change, ChangeKind, Reversibility},
        units::UnixMillis,
    };

    use super::*;
    use crate::journal::{Begin, Done, Intent, JobStatus, JournalWriter, Outcome};

    const BUILD: OsBuild = OsBuild {
        major: 10,
        minor: 0,
        build: 26100,
        revision: 1,
    };

    /// A volume whose state lives under a fresh temp folder.
    fn volume(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("dpro-undo-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(paths::journal_dir(&root)).unwrap();
        root
    }

    /// Journals a completed job that applied `changes`, as an apply would.
    fn journal(root: &Path, changes: Vec<Change<String>>) -> PathBuf {
        let job = JobId::from_parts(UnixMillis(1_700_000_000_000), 7);
        let begin = Begin {
            job,
            target: UNKNOWN_TARGET,
            os_build: BUILD,
            created: UnixMillis(1_700_000_000_000),
            op: "packages.remove".into(),
            undoes: None,
        };
        let mut w = JournalWriter::create(Vec::new(), &begin).unwrap();
        for (index, change) in (0..).zip(changes) {
            w.intent(&Intent {
                index,
                change,
                inverse: None,
            })
            .unwrap();
            w.flush().unwrap();
            w.done(Done {
                index,
                outcome: Outcome::Applied,
            })
            .unwrap();
        }
        let path = paths::journal_file(root, job);
        fs::write(&path, w.commit(JobStatus::Completed).unwrap()).unwrap();
        path
    }

    fn undo(
        root: &Path,
        build: OsBuild,
        path: &Path,
    ) -> Result<(Plan, JobId), UndoError<Infallible>> {
        let no_probe = |_: &Recovered, _: &[u32]| -> Result<Probed, Infallible> {
            unreachable!("a completed job has nothing in doubt")
        };
        undo_plan(root, (UNKNOWN_TARGET, build), path, no_probe)
    }

    fn feature(enable: bool) -> ChangeKind<String> {
        ChangeKind::FeatureState {
            name: "TelnetClient".to_owned(),
            enable,
            source: None,
        }
    }

    fn reversible() -> Change<String> {
        Change {
            kind: feature(true),
            reversibility: Reversibility::ReversibleVia {
                inverse: Box::new(feature(false)),
            },
            reboot_required: false,
        }
    }

    #[test]
    fn a_job_of_permanent_changes_has_no_undo() {
        let root = volume("permanent");
        let path = journal(
            &root,
            vec![Change {
                kind: ChangeKind::PackageRemove {
                    identity: "Some-FoD-Package~31bf3856ad364e35~amd64~~10.0.26100.1".into(),
                },
                reversibility: Reversibility::Irreversible {
                    reason: "irreversible-package-remove".into(),
                },
                reboot_required: false,
            }],
        );
        let Err(UndoError::Refused { why, .. }) = undo(&root, BUILD, &path) else {
            panic!("an undo of permanent changes must be refused, not planned empty");
        };
        assert_eq!(why, UndoRefusal::NothingToUndo);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_reversible_change_is_planned_back() {
        let root = volume("reversible");
        let path = journal(&root, vec![reversible()]);
        let (plan, _) = undo(&root, BUILD, &path).expect("a feature change has an undo");
        assert_eq!(plan.summary().changes, 1);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn another_build_is_refused_with_both_numbers() {
        let root = volume("other-build");
        let path = journal(&root, vec![reversible()]);
        let now = OsBuild {
            build: 26200,
            ..BUILD
        };
        let Err(UndoError::Refused { why, .. }) = undo(&root, now, &path) else {
            panic!("a journal from another build must be refused");
        };
        assert_eq!(
            why,
            UndoRefusal::OtherBuild {
                then: 26100,
                now: 26200
            }
        );
        let _ = fs::remove_dir_all(&root);
    }
}
