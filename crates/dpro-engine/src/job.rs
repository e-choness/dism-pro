//! Job runner: applies a plan with write-ahead journaling (TD-0001 §5.2).
//!
//! Per batch of up to `batch` changes (or `max_batch_age` of inverse capture):
//! 1. capture each change's inverse and buffer its intent,
//! 2. flush the journal (one sync): every intent in the batch is now durable,
//! 3. apply the batch's changes in order, buffering a done record for each,
//!    checking the cancel token after each change.
//!
//! Plan staleness (OS build, fingerprint) is checked by the caller before `run`.

use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use dpro_core::{
    OsError,
    cancel::CancelToken,
    plan::{Change, ChangeKind, Reversibility},
};

use crate::journal::{
    Done, Intent, JobStatus, JournalError, JournalSink, JournalWriter, Learned, Outcome,
};

/// Applies changes to a real or fake target.
pub trait Backend {
    /// Reads whatever is needed to undo `change` (old registry value, quarantine
    /// destination, service config…). `Ok(None)`: nothing to undo (e.g. deleting a value
    /// that doesn't exist).
    ///
    /// # Errors
    /// The state can't be read; the change is then not applied.
    fn capture_inverse(
        &mut self,
        change: &Change<String>,
    ) -> Result<Option<ChangeKind<String>>, OsError>;

    /// Applies one change. Called only after its intent is durable.
    ///
    /// # Errors
    /// The change failed; it is recorded and the job continues with the next one.
    fn apply(&mut self, change: &Change<String>) -> Result<Applied, OsError>;

    /// The inverse of the change [`Backend::apply`] just applied, when only applying it could
    /// tell (DISM names an added driver package during the call). Called once after each
    /// successful apply; the runner journals the answer as a [`Learned`] record.
    fn learned_inverse(&mut self) -> Option<ChangeKind<String>> {
        None
    }
}

/// How a successfully applied change finished.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Applied {
    Done,
    /// The OS reported that the change completes at the next restart.
    RebootRequired,
}

/// Monotonic clock, injectable for tests.
pub trait Clock {
    fn now(&self) -> Duration;
}

/// `Instant`-based clock.
#[derive(Debug, Clone, Copy)]
pub struct MonotonicClock(Instant);

impl MonotonicClock {
    #[must_use]
    pub fn new() -> Self {
        Self(Instant::now())
    }
}

impl Default for MonotonicClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for MonotonicClock {
    fn now(&self) -> Duration {
        self.0.elapsed()
    }
}

/// Hears a job's progress: after each change's outcome, how many of the plan's changes have one
/// (TD-0009 A5.7). Called on the job's thread once per change, so it must be cheap (≤ 1 µs, doc
/// 04 §5): store the value, don't send it.
pub trait ProgressSink {
    fn progress(&mut self, done: u32, total: u32);
}

/// No one listens: the CLI's runs.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoProgress;

impl ProgressSink for NoProgress {
    #[inline]
    fn progress(&mut self, _done: u32, _total: u32) {}
}

/// The latest progress only, for another thread to read when it likes (the GUI's bridge, every
/// 50 ms while a job runs): one relaxed store per change.
#[derive(Debug, Clone, Default)]
pub struct LatestProgress(Arc<AtomicU64>);

impl LatestProgress {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// `(done, total)` as last stored; `(0, 0)` before the first change.
    #[must_use]
    pub fn get(&self) -> (u32, u32) {
        let v = self.0.load(Ordering::Relaxed);
        let done = u32::try_from(v >> 32).unwrap_or(u32::MAX);
        let total = u32::try_from(v & u64::from(u32::MAX)).unwrap_or(u32::MAX);
        (done, total)
    }
}

impl ProgressSink for LatestProgress {
    #[inline]
    fn progress(&mut self, done: u32, total: u32) {
        self.0
            .store(u64::from(done) << 32 | u64::from(total), Ordering::Relaxed);
    }
}

/// Batching policy (TD-0001 §5.2: 256 intents or 50 ms).
#[derive(Debug, Clone, Copy)]
pub struct RunConfig {
    pub batch: usize,
    pub max_batch_age: Duration,
}

impl Default for RunConfig {
    fn default() -> Self {
        Self {
            batch: 256,
            max_batch_age: Duration::from_millis(50),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JobSummary {
    pub status: JobStatus,
    pub applied: u32,
    pub failed: u32,
    /// Some applied change reported that it finishes at the next restart.
    pub reboot_required: bool,
    pub syncs: u64,
}

/// Runs `changes` against `backend`, journaling to `journal`, and commits the journal.
///
/// # Errors
/// Journal I/O errors. The job stops before the next change; changes already applied
/// stay journaled and undoable (the commit record is missing, so the job reads as
/// interrupted).
pub fn run<B: Backend, W: JournalSink>(
    changes: &[Change<String>],
    backend: &mut B,
    journal: JournalWriter<W>,
    cancel: &CancelToken,
    clock: &impl Clock,
    config: RunConfig,
) -> Result<(JobSummary, W), JournalError> {
    run_with_progress(
        changes,
        backend,
        journal,
        cancel,
        clock,
        config,
        &mut NoProgress,
    )
}

/// [`run`], telling `progress` after each change's outcome how many have one.
///
/// # Errors
/// As [`run`].
pub fn run_with_progress<B: Backend, W: JournalSink>(
    changes: &[Change<String>],
    backend: &mut B,
    mut journal: JournalWriter<W>,
    cancel: &CancelToken,
    clock: &impl Clock,
    config: RunConfig,
    progress: &mut impl ProgressSink,
) -> Result<(JobSummary, W), JournalError> {
    let total = index(changes.len());
    let batch = config.batch.max(1);
    let mut summary = JobSummary {
        status: JobStatus::Completed,
        applied: 0,
        failed: 0,
        reboot_required: false,
        syncs: 0,
    };
    let mut next = 0;
    // Per batch: whether inverse capture failed (then the change is not applied).
    let mut capture_failed: Vec<Option<i32>> = Vec::with_capacity(batch);

    'job: while next < changes.len() {
        if cancel.is_cancelled() {
            summary.status = JobStatus::Cancelled;
            break;
        }
        let start = next;
        let started_at = clock.now();
        capture_failed.clear();
        while next < changes.len()
            && next - start < batch
            && (next == start || clock.now().saturating_sub(started_at) < config.max_batch_age)
        {
            let change = &changes[next];
            let (inverse, failure) = match capture(backend, change) {
                Ok(inverse) => (inverse, None),
                Err(e) => (None, Some(e.code)),
            };
            journal.intent(&Intent {
                index: index(next),
                change: change.clone(),
                inverse,
            })?;
            capture_failed.push(failure);
            next += 1;
        }

        // Write-ahead: nothing below runs until every intent of this batch is durable.
        journal.flush()?;

        for (offset, failure) in capture_failed.iter().enumerate() {
            let i = start + offset;
            let outcome = match failure {
                Some(code) => Outcome::Failed { code: *code },
                None => match backend.apply(&changes[i]) {
                    Ok(applied) => {
                        // Before the done record: a reader that sees the outcome also sees it.
                        if let Some(inverse) = backend.learned_inverse() {
                            journal.learned(&Learned {
                                index: index(i),
                                inverse,
                            })?;
                        }
                        match applied {
                            Applied::Done => Outcome::Applied,
                            Applied::RebootRequired => Outcome::AppliedRebootRequired,
                        }
                    }
                    Err(e) => Outcome::Failed { code: e.code },
                },
            };
            match outcome {
                Outcome::Applied => summary.applied += 1,
                Outcome::AppliedRebootRequired => {
                    summary.applied += 1;
                    summary.reboot_required = true;
                }
                Outcome::Failed { .. } => summary.failed += 1,
            }
            journal.done(Done {
                index: index(i),
                outcome,
            })?;
            progress.progress(index(i + 1), total);
            if cancel.is_cancelled() {
                summary.status = JobStatus::Cancelled;
                break 'job;
            }
        }
    }

    summary.syncs = journal.syncs() + 1; // + the commit sync
    let sink = journal.commit(summary.status)?;
    Ok((summary, sink))
}

fn capture<B: Backend>(
    backend: &mut B,
    change: &Change<String>,
) -> Result<Option<ChangeKind<String>>, OsError> {
    match &change.reversibility {
        // Nothing to capture: irreversible, or the plan already carries the inverse.
        Reversibility::Irreversible { .. } | Reversibility::ReversibleVia { .. } => Ok(None),
        Reversibility::Reversible | Reversibility::ReversibleUntil { .. } => {
            backend.capture_inverse(change)
        }
    }
}

fn index(i: usize) -> u32 {
    // Plans are far below 2^32 changes; saturate rather than wrap if one ever isn't.
    u32::try_from(i).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, collections::BTreeMap};

    use dpro_core::{
        id::{JobId, TargetId},
        plan::{OsBuild, RegData},
        units::UnixMillis,
    };
    use proptest::prelude::*;

    use super::*;
    use crate::journal::{self, Begin};

    /// In-memory registry: (key, value) → DWORD data.
    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub(crate) struct FakeRegistry {
        pub(crate) values: BTreeMap<(String, String), u32>,
        pub(crate) fail_on: Option<String>,
    }

    impl Backend for FakeRegistry {
        fn capture_inverse(
            &mut self,
            change: &Change<String>,
        ) -> Result<Option<ChangeKind<String>>, OsError> {
            let (key, value) = match &change.kind {
                ChangeKind::RegSet { key, value, .. }
                | ChangeKind::RegDelete {
                    key,
                    value: Some(value),
                } => (key, value),
                other => panic!("fake registry can't capture {}", other.name()),
            };
            let old = self.values.get(&(key.clone(), value.clone()));
            Ok(Some(match old {
                Some(data) => ChangeKind::RegSet {
                    key: key.clone(),
                    value: value.clone(),
                    new: RegData::Dword(*data),
                },
                None => ChangeKind::RegDelete {
                    key: key.clone(),
                    value: Some(value.clone()),
                },
            }))
        }

        fn apply(&mut self, change: &Change<String>) -> Result<Applied, OsError> {
            match &change.kind {
                ChangeKind::RegSet {
                    key,
                    value,
                    new: RegData::Dword(data),
                } => {
                    if self.fail_on.as_ref() == Some(value) {
                        return Err(OsError {
                            code: 5,
                            api: "RegSetValueExW",
                        });
                    }
                    self.values.insert((key.clone(), value.clone()), *data);
                }
                ChangeKind::RegDelete {
                    key,
                    value: Some(value),
                } => {
                    self.values.remove(&(key.clone(), value.clone()));
                }
                other => panic!("fake registry can't apply {}", other.name()),
            }
            Ok(Applied::Done)
        }
    }

    /// Advances by `step` on every read.
    pub(crate) struct StepClock {
        pub(crate) t: Cell<Duration>,
        pub(crate) step: Duration,
    }

    impl Clock for StepClock {
        fn now(&self) -> Duration {
            let t = self.t.get();
            self.t.set(t + self.step);
            t
        }
    }

    pub(crate) fn begin() -> Begin {
        Begin {
            job: JobId::from_parts(UnixMillis(1), 1),
            target: TargetId([9; 16]),
            os_build: OsBuild {
                major: 10,
                minor: 0,
                build: 26100,
                revision: 0,
            },
            created: UnixMillis(1),
            op: "test".into(),
            undoes: None,
        }
    }

    fn set(value: &str, data: u32) -> Change<String> {
        Change {
            kind: ChangeKind::RegSet {
                key: "K".into(),
                value: value.into(),
                new: RegData::Dword(data),
            },
            reversibility: Reversibility::Reversible,
            reboot_required: false,
        }
    }

    fn run_all(
        changes: &[Change<String>],
        reg: &mut FakeRegistry,
        config: RunConfig,
    ) -> (JobSummary, Vec<u8>) {
        let journal = JournalWriter::create(Vec::new(), &begin()).unwrap();
        let clock = StepClock {
            t: Cell::new(Duration::ZERO),
            step: Duration::ZERO,
        };
        run(changes, reg, journal, &CancelToken::new(), &clock, config).unwrap()
    }

    #[test]
    fn batches_bound_the_number_of_syncs() {
        let changes: Vec<_> = (0..1000).map(|i| set(&format!("v{i}"), i)).collect();
        let mut reg = FakeRegistry::default();
        let (summary, _) = run_all(&changes, &mut reg, RunConfig::default());
        // begin + ceil(1000 / 256) batches + commit
        assert_eq!(summary.syncs, 1 + 4 + 1);
        assert_eq!(summary.applied, 1000);
    }

    #[test]
    fn slow_capture_flushes_early() {
        let changes: Vec<_> = (0..10).map(|i| set(&format!("v{i}"), i)).collect();
        let journal = JournalWriter::create(Vec::new(), &begin()).unwrap();
        // Each clock read advances 30 ms: a batch holds at most 2 captures under 50 ms.
        let clock = StepClock {
            t: Cell::new(Duration::ZERO),
            step: Duration::from_millis(30),
        };
        let mut reg = FakeRegistry::default();
        let (summary, _) = run(
            &changes,
            &mut reg,
            journal,
            &CancelToken::new(),
            &clock,
            RunConfig::default(),
        )
        .unwrap();
        assert!(summary.syncs > 3, "{summary:?}");
        assert_eq!(summary.applied, 10);
    }

    /// TD-0009 A5.7: the sink hears each change's outcome in order, failures too, ending at the
    /// plan's length; `LatestProgress` keeps the last.
    #[test]
    fn progress_counts_every_outcome_up_to_the_total() {
        struct Heard(Vec<(u32, u32)>, LatestProgress);
        impl ProgressSink for Heard {
            fn progress(&mut self, done: u32, total: u32) {
                self.0.push((done, total));
                self.1.progress(done, total);
            }
        }
        let changes: Vec<_> = (0..300).map(|i| set(&format!("v{i}"), i)).collect();
        let mut reg = FakeRegistry {
            fail_on: Some("v7".into()),
            ..FakeRegistry::default()
        };
        let latest = LatestProgress::new();
        assert_eq!(latest.get(), (0, 0));
        let mut heard = Heard(Vec::new(), latest.clone());
        let journal = JournalWriter::create(Vec::new(), &begin()).unwrap();
        let clock = StepClock {
            t: Cell::new(Duration::ZERO),
            step: Duration::ZERO,
        };
        let config = RunConfig::default();
        let cancel = CancelToken::new();
        run_with_progress(
            &changes, &mut reg, journal, &cancel, &clock, config, &mut heard,
        )
        .unwrap();
        let want: Vec<_> = (1..=300).map(|d| (d, 300)).collect();
        assert_eq!(heard.0, want);
        assert_eq!(latest.get(), (300, 300));
    }

    #[test]
    fn failures_are_recorded_and_the_job_continues() {
        let changes = [set("a", 1), set("bad", 2), set("c", 3)];
        let mut reg = FakeRegistry {
            fail_on: Some("bad".into()),
            ..FakeRegistry::default()
        };
        let (summary, bytes) = run_all(&changes, &mut reg, RunConfig::default());
        assert_eq!((summary.applied, summary.failed), (2, 1));
        let report = journal::analyze(&journal::read(&bytes).unwrap());
        assert_eq!(report.failed, [(1, 5)]);
        assert_eq!(report.status, Some(JobStatus::Completed));
    }

    #[test]
    fn cancel_stops_after_the_current_change() {
        struct CancelAfterFirst<'a>(FakeRegistry, &'a CancelToken);
        impl Backend for CancelAfterFirst<'_> {
            fn capture_inverse(
                &mut self,
                c: &Change<String>,
            ) -> Result<Option<ChangeKind<String>>, OsError> {
                self.0.capture_inverse(c)
            }
            fn apply(&mut self, c: &Change<String>) -> Result<Applied, OsError> {
                self.1.cancel();
                self.0.apply(c)
            }
        }
        let cancel = CancelToken::new();
        let mut backend = CancelAfterFirst(FakeRegistry::default(), &cancel);
        let changes = [set("a", 1), set("b", 2)];
        let journal = JournalWriter::create(Vec::new(), &begin()).unwrap();
        let clock = StepClock {
            t: Cell::new(Duration::ZERO),
            step: Duration::ZERO,
        };
        let (summary, bytes) = run(
            &changes,
            &mut backend,
            journal,
            &cancel,
            &clock,
            RunConfig::default(),
        )
        .unwrap();
        assert_eq!(summary.status, JobStatus::Cancelled);
        assert_eq!(summary.applied, 1);
        let report = journal::analyze(&journal::read(&bytes).unwrap());
        assert_eq!(report.without_outcome, [1]); // committed, so: never applied
    }

    /// A driver store: an added INF is staged under a name the store picks (`oem<N>.inf`), so
    /// only the apply learns the inverse (TD-0002 §5.6).
    #[derive(Debug, Default)]
    struct FakeStore {
        /// Published name → source INF.
        staged: BTreeMap<String, String>,
        next: u32,
        learned: Option<ChangeKind<String>>,
    }

    impl FakeStore {
        fn infs(&self) -> Vec<&str> {
            let mut infs: Vec<&str> = self.staged.values().map(String::as_str).collect();
            infs.sort_unstable();
            infs
        }
    }

    impl Backend for FakeStore {
        fn capture_inverse(
            &mut self,
            change: &Change<String>,
        ) -> Result<Option<ChangeKind<String>>, OsError> {
            Ok(match &change.kind {
                ChangeKind::DriverAdd { .. } => None,
                ChangeKind::DriverRemove { published } => self
                    .staged
                    .get(published)
                    .map(|inf| ChangeKind::DriverAdd { inf: inf.clone() }),
                other => panic!("fake store can't capture {}", other.name()),
            })
        }

        fn apply(&mut self, change: &Change<String>) -> Result<Applied, OsError> {
            match &change.kind {
                ChangeKind::DriverAdd { inf } => {
                    let published = format!("oem{}.inf", self.next);
                    self.next += 1;
                    self.staged.insert(published.clone(), inf.clone());
                    self.learned = Some(ChangeKind::DriverRemove { published });
                }
                ChangeKind::DriverRemove { published } => {
                    self.staged.remove(published).ok_or(OsError {
                        code: 2,
                        api: "DismRemoveDriver",
                    })?;
                }
                other => panic!("fake store can't apply {}", other.name()),
            }
            Ok(Applied::Done)
        }

        fn learned_inverse(&mut self) -> Option<ChangeKind<String>> {
            self.learned.take()
        }
    }

    fn run_on<B: Backend>(changes: &[Change<String>], backend: &mut B) -> (JobSummary, Vec<u8>) {
        let journal = JournalWriter::create(Vec::new(), &begin()).unwrap();
        let clock = StepClock {
            t: Cell::new(Duration::ZERO),
            step: Duration::ZERO,
        };
        let config = RunConfig::default();
        run(
            changes,
            backend,
            journal,
            &CancelToken::new(),
            &clock,
            config,
        )
        .unwrap()
    }

    #[test]
    fn learned_inverses_undo_and_redo_driver_adds() {
        let add = |inf: &str| Change {
            kind: ChangeKind::DriverAdd { inf: inf.into() },
            reversibility: Reversibility::Reversible,
            reboot_required: false,
        };
        let mut store = FakeStore::default();
        let (summary, bytes) = run_on(&[add(r"C:\d\a.inf"), add(r"C:\d\b.inf")], &mut store);
        assert_eq!(summary.applied, 2);
        // The learned records ride with the done records: begin, one batch, commit.
        assert_eq!(summary.syncs, 3);
        assert_eq!(store.infs(), [r"C:\d\a.inf", r"C:\d\b.inf"]);

        let rec = journal::read(&bytes).unwrap();
        let learned = rec
            .records
            .iter()
            .filter(|r| matches!(r, journal::Record::Learned(_)))
            .count();
        assert_eq!(learned, 2);
        let undo = journal::undo_changes(&rec, &[], UnixMillis(0));
        let names: Vec<_> = undo.iter().map(|c| c.kind.clone()).collect();
        assert_eq!(
            names,
            [
                ChangeKind::DriverRemove {
                    published: "oem1.inf".into()
                },
                ChangeKind::DriverRemove {
                    published: "oem0.inf".into()
                },
            ],
            "newest first"
        );
        // A removal's own undo needs the quarantine copy, so it expires with it.
        assert!(matches!(
            undo[0].reversibility,
            Reversibility::ReversibleUntil { until } if until.0 == crate::paths::QUARANTINE_TTL_MS
        ));
        let (_, undo_bytes) = run_on(&undo, &mut store);
        assert!(store.staged.is_empty());

        // Undo the undo: the captured inverses re-add both packages, under new names.
        let redo = journal::undo_changes(&journal::read(&undo_bytes).unwrap(), &[], UnixMillis(0));
        run_on(&redo, &mut store);
        assert_eq!(store.infs(), [r"C:\d\a.inf", r"C:\d\b.inf"]);
        assert!(store.staged.contains_key("oem2.inf"));
    }

    fn arb_changes() -> impl Strategy<Value = Vec<Change<String>>> {
        let one = (0_u8..6, any::<u32>(), any::<bool>()).prop_map(|(v, data, delete)| {
            let value = format!("v{v}");
            Change {
                kind: if delete {
                    ChangeKind::RegDelete {
                        key: "K".into(),
                        value: Some(value),
                    }
                } else {
                    ChangeKind::RegSet {
                        key: "K".into(),
                        value,
                        new: RegData::Dword(data),
                    }
                },
                reversibility: Reversibility::Reversible,
                reboot_required: false,
            }
        });
        proptest::collection::vec(one, 0..60)
    }

    fn arb_registry() -> impl Strategy<Value = FakeRegistry> {
        proptest::collection::btree_map(
            (0_u8..6).prop_map(|v| ("K".to_owned(), format!("v{v}"))),
            any::<u32>(),
            0..6,
        )
        .prop_map(|values| FakeRegistry {
            values,
            fail_on: None,
        })
    }

    proptest! {
        /// TD-0001 §10: apply → undo ⇒ state equal.
        #[test]
        fn apply_then_undo_restores_the_state(
            initial in arb_registry(),
            changes in arb_changes(),
            batch in 1_usize..10,
        ) {
            let mut reg = initial.clone();
            let config = RunConfig { batch, max_batch_age: Duration::from_secs(1) };
            let (_, bytes) = run_all(&changes, &mut reg, config);
            let undo = journal::undo_changes(&journal::read(&bytes).unwrap(), &[], UnixMillis(0));
            run_all(&undo, &mut reg, config);
            prop_assert_eq!(reg, initial);
        }

        /// Crash at any byte: every change the backend applied has a durable intent with
        /// its inverse, so undo of the recovered journal still restores the state.
        #[test]
        fn crash_anywhere_keeps_applied_changes_undoable(
            initial in arb_registry(),
            changes in arb_changes(),
            batch in 1_usize..10,
            cut_permille in 0_u32..=1000,
        ) {
            // The journal is written into a shared buffer so the backend can see its length.
            struct Shared(std::rc::Rc<std::cell::RefCell<Vec<u8>>>);
            impl JournalSink for Shared {
                fn append(&mut self, b: &[u8]) -> std::io::Result<()> { self.0.borrow_mut().extend_from_slice(b); Ok(()) }
                fn sync(&mut self) -> std::io::Result<()> { Ok(()) }
            }
            // Records the journal length at every apply: that prefix was synced before it.
            struct Recording<'a> { reg: FakeRegistry, sink_len: &'a dyn Fn() -> usize, applied_at: Vec<(usize, usize)> }
            impl Backend for Recording<'_> {
                fn capture_inverse(&mut self, c: &Change<String>) -> Result<Option<ChangeKind<String>>, OsError> {
                    self.reg.capture_inverse(c)
                }
                fn apply(&mut self, c: &Change<String>) -> Result<Applied, OsError> {
                    self.applied_at.push((self.applied_at.len(), (self.sink_len)()));
                    self.reg.apply(c)
                }
            }
            let shared = std::rc::Rc::new(std::cell::RefCell::new(Vec::<u8>::new()));
            let len_view = { let s = shared.clone(); move || s.borrow().len() };
            let mut backend = Recording { reg: initial.clone(), sink_len: &len_view, applied_at: Vec::new() };
            let journal = JournalWriter::create(Shared(shared.clone()), &begin()).unwrap();
            let clock = StepClock { t: Cell::new(Duration::ZERO), step: Duration::ZERO };
            let config = RunConfig { batch, max_batch_age: Duration::from_secs(1) };
            run(&changes, &mut backend, journal, &CancelToken::new(), &clock, config).unwrap();

            let full = shared.borrow().clone();
            let cut = full.len() * usize::try_from(cut_permille).unwrap() / 1000;
            // Simulate the crash: the target keeps only changes applied before the cut.
            let mut crashed = initial.clone();
            let mut applied_before_cut = Vec::new();
            for (i, synced_len) in &backend.applied_at {
                if *synced_len <= cut {
                    // Write-ahead: the intent was already in the synced prefix.
                    applied_before_cut.push(u32::try_from(*i).unwrap());
                    crashed.apply(&changes[*i]).unwrap();
                }
            }
            let Ok(rec) = journal::read(&full[..cut]) else {
                // Not even the begin record survived: then nothing can have been applied.
                prop_assert!(applied_before_cut.is_empty());
                return Ok(());
            };
            let report = journal::analyze(&rec);
            // Probing would find exactly the in-doubt changes that really were applied.
            let probed: Vec<u32> = report.without_outcome.iter().copied().filter(|i| applied_before_cut.contains(i)).collect();
            let undo = journal::undo_changes(&rec, &probed, UnixMillis(0));
            run_all(&undo, &mut crashed, config);
            prop_assert_eq!(crashed, initial);
        }
    }
}
