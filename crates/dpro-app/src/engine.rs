//! The one engine protocol (TD-0009 A5.5): the commands the app sends the bridge thread, the
//! events it gets back, and the [`Outbox`] that carries them to the UI thread.
//!
//! Commands go over a bounded channel the binary owns (`sync_channel(64)`, `try_send`, so the UI
//! never blocks). Events go into the bridge's [`Outbox`]: a queue for events that must arrive,
//! capped at [`OUTBOX_CAP`] (a full one blocks the bridge, never the UI), and one latest-only slot
//! per running job for its progress, so progress can never fill anything. After a push the
//! outbox calls its wake; the UI thread drains everything at once ([`Outbox::drain`]).
//!
//! Slice 5a carries discovery; jobs, history and A6's plan half join in 5d and 3.3.

use std::{
    collections::VecDeque,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
};

use dpro_core::{
    id::{JobId, TargetId},
    plan::{OsBuild, Plan},
    request::OpRequest,
    review::{Approval, Drift, PlanId, RequestId},
    target::Target,
    units::UnixMillis,
};

/// A target as the bridge numbers it: stable for the process, never reused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TargetKey(pub u16);

/// What a target's registry says, cleaned for display (`display_text`, ≤ 128 characters).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Facts {
    pub id: TargetId,
    pub build: OsBuild,
    /// `EditionID`, empty when the registry has none.
    pub edition: Box<str>,
}

/// One discovered target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TargetRow {
    pub key: TargetKey,
    pub target: Target,
    /// `None` until its registry is read (offline hives are read after the first frame).
    pub facts: Option<Facts>,
    /// `false` when its registry couldn't be read: listed, but disabled.
    pub readable: bool,
}

/// What the UI asks the bridge.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineCommand {
    /// List the targets again (startup, a volume came or went, Refresh list).
    Discover,
    /// An offline install the user picked ("Choose a folder…").
    AddFolder(String),
    /// The target the user switched to: the bridge reads its facts and journal, and keeps its
    /// actor.
    Activate(TargetKey),
    /// The window closed: join the actors and end the thread.
    Shutdown,
    /// Plan `op` on `target` (A6.5). `Planned` or `PlanFailed` answers with the same `req`.
    Plan {
        req: RequestId,
        target: TargetKey,
        op: OpRequest,
    },
    /// The drawer closed while planning: trip the request's token; its answer is dropped.
    CancelPlan(RequestId),
    /// Is the plan still current? `Checked` answers.
    Check { target: TargetKey, plan: PlanId },
    /// Apply the reviewed plan. `Started` or `Refused` answers.
    Apply {
        target: TargetKey,
        plan: PlanId,
        approval: Approval,
    },
    /// Cancel during the apply hand-off: refused as `Cancelled` before the journal, or the job
    /// stops at its next change after it.
    CancelApply(PlanId),
    /// The drawer closed: the engine forgets the plan.
    Discard { target: TargetKey, plan: PlanId },
}

/// The most jobs Activity's history lists, newest first (A5.5).
pub const HISTORY_PAGE: usize = 200;

/// How a journaled job ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobState {
    Completed,
    Cancelled,
    /// Stopped by an error.
    Aborted,
    /// No commit record: the process or the machine stopped mid-job. Resolve probes it.
    Interrupted,
}

/// One job in a target's journal, for Activity's history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryRow {
    pub job: JobId,
    /// The plan's op (`features.enable`): its title is `op-features-enable`.
    pub op: Box<str>,
    pub created: UnixMillis,
    /// How many changes it applied.
    pub applied: u32,
    pub state: JobState,
    /// The undo job that undid it, if one did.
    pub undone_by: Option<JobId>,
}

/// What the bridge tells the UI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineEvent {
    /// Every target found, online first. `requested` is `--target`'s or the picked folder's,
    /// once it resolved.
    Targets {
        rows: Vec<TargetRow>,
        requested: Option<TargetKey>,
    },
    /// A target's facts, read after discovery listed it.
    Facts(TargetKey, Facts),
    /// The target's volume left.
    TargetGone(TargetKey),
    /// `--target` or a picked folder isn't a Windows installation DISM Pro can open.
    NotWindows(Box<str>),
    /// A target's journal, newest first, at most [`HISTORY_PAGE`]; `None` when its journal folder
    /// can't be read (it's admin-only).
    History {
        target: TargetKey,
        rows: Option<Vec<HistoryRow>>,
    },
    /// A job's progress, latest only (the outbox's slots, never queued).
    Progress { job: JobId, done: u32, total: u32 },
    /// The plan for `req`, kept by the engine as `id`. `made_at` fixes the days the drawer shows.
    Planned {
        req: RequestId,
        id: PlanId,
        plan: SharedPlan,
        made_at: UnixMillis,
    },
    /// No plan for `req`.
    PlanFailed { req: RequestId, error: PlanError },
    /// The early check's answer: `None` while the target is as it was.
    Checked { plan: PlanId, drift: Option<Drift> },
    /// The plan's job started: its `Begin` is durable. A5's job events follow.
    Started { plan: PlanId, job: JobId },
    /// The apply didn't start; nothing was changed.
    Refused { plan: PlanId, why: ApplyRefusal },
    /// A job the drawer started on `target` ended, as its journal says: the target isn't busy
    /// any more, and its history has the job.
    JobEnded {
        target: TargetKey,
        job: JobId,
        state: JobState,
    },
    /// The bridge caught a panic: commands are refused from now on.
    Stopped,
}

/// A plan the engine and the UI share read-only. Equal when it's the same plan.
#[derive(Clone, Debug)]
pub struct SharedPlan(pub Arc<Plan>);

impl PartialEq for SharedPlan {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for SharedPlan {}

/// Why no plan was made, as the drawer shows it (the bridge maps the engine's errors).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlanError {
    /// A name the target doesn't have (`what` is `feature`, `package`, ...).
    Unknown { what: &'static str, name: Box<str> },
    /// The planner refused, in the engine's words: unsigned, inbox, boot-critical, ...
    Refused(Box<str>),
    /// The job to undo can't be undone (the CLI's `journal-*` messages).
    Undo(UndoReason),
    /// Driver changes go to offline images only (TD-0002 §5.6).
    OfflineOnly,
    /// An OS or DISM error code.
    Os(i32),
    /// The target can't be read.
    TargetGone,
    /// A job is running on the target.
    Busy,
}

/// Why a journaled job can't be undone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UndoReason {
    OtherTarget,
    OtherBuild {
        then: u32,
        now: u32,
    },
    AlreadyUndone {
        by: JobId,
    },
    NothingToUndo,
    /// Its journal can't be read.
    Unreadable,
}

/// Why an apply didn't start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApplyRefusal {
    Stale(Drift),
    /// Cancel came before the journal was created.
    Cancelled,
    /// The approval didn't meet the plan's level (a bug in the drawer if it ever shows).
    Approval,
    /// The journal couldn't be created.
    Journal,
    TargetGone,
    /// The engine no longer holds the plan.
    UnknownPlan,
    /// A job is running on the target.
    Busy,
}

/// The most events the outbox queues before the bridge waits for the UI to drain.
pub const OUTBOX_CAP: usize = 1_024;

/// The bridge's side of the event path. `Send + Sync`: the bridge pushes, the UI thread drains.
pub struct Outbox {
    inner: Mutex<Inner>,
    /// Signalled when a drain makes room.
    room: Condvar,
    cap: usize,
}

struct Inner {
    events: VecDeque<EngineEvent>,
    /// Latest progress per running job, in the order jobs first reported.
    progress: Vec<(JobId, u32, u32)>,
    /// Posts one wake to the UI thread; `false` if the post failed. `None` until the window
    /// exists.
    wake: Option<Box<dyn Fn() -> bool + Send>>,
    /// The last wake failed or there was no window: the bridge retries ([`Outbox::retry_wake`]).
    stranded: bool,
}

impl std::fmt::Debug for Outbox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let inner = self.lock();
        f.debug_struct("Outbox")
            .field("events", &inner.events.len())
            .field("progress", &inner.progress.len())
            .field("stranded", &inner.stranded)
            .finish_non_exhaustive()
    }
}

impl Default for Outbox {
    fn default() -> Self {
        Self::with_cap(OUTBOX_CAP)
    }
}

impl Outbox {
    /// An outbox that queues at most `cap` events (at least 1).
    #[must_use]
    pub fn with_cap(cap: usize) -> Self {
        Self {
            inner: Mutex::new(Inner {
                events: VecDeque::with_capacity(64),
                progress: Vec::new(),
                wake: None,
                stranded: false,
            }),
            room: Condvar::new(),
            cap: cap.max(1),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        // A panic while holding the lock leaves plain data; keep going with it.
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The window exists: wakes go to `wake` from now on, and one is posted at once so events
    /// pushed before the window existed are drained.
    pub fn attach(&self, wake: impl Fn() -> bool + Send + 'static) {
        let mut inner = self.lock();
        inner.wake = Some(Box::new(wake));
        Self::wake(&mut inner);
    }

    /// Queues `event` and wakes the UI. Blocks while the queue is full. Progress goes to its
    /// job's slot instead ([`progress`](Self::progress)).
    pub fn push(&self, event: EngineEvent) {
        if let EngineEvent::Progress { job, done, total } = event {
            self.progress(job, done, total);
            return;
        }
        let mut inner = self.lock();
        while inner.events.len() >= self.cap {
            inner = self
                .room
                .wait(inner)
                .unwrap_or_else(PoisonError::into_inner);
        }
        inner.events.push_back(event);
        Self::wake(&mut inner);
    }

    /// Stores a job's latest progress, replacing what the UI hasn't taken yet, and wakes the UI.
    /// Never blocks on a full queue.
    pub fn progress(&self, job: JobId, done: u32, total: u32) {
        let mut inner = self.lock();
        match inner.progress.iter_mut().find(|(j, ..)| *j == job) {
            Some(slot) => *slot = (job, done, total),
            None => inner.progress.push((job, done, total)),
        }
        Self::wake(&mut inner);
    }

    /// A job ended: its progress slot goes, so no progress follows its end.
    pub fn forget(&self, job: JobId) {
        self.lock().progress.retain(|(j, ..)| *j != job);
    }

    /// Moves every queued event into `out`, then each job's latest progress. One lock, no
    /// allocation once `out` has room.
    pub fn drain(&self, out: &mut Vec<EngineEvent>) {
        let mut inner = self.lock();
        out.extend(inner.events.drain(..));
        out.extend(
            inner
                .progress
                .drain(..)
                .map(|(job, done, total)| EngineEvent::Progress { job, done, total }),
        );
        drop(inner);
        self.room.notify_all();
    }

    /// Whether events wait for a wake that failed: the bridge calls [`retry_wake`] every 50 ms
    /// while this holds, so a last event is never stranded.
    ///
    /// [`retry_wake`]: Self::retry_wake
    #[must_use]
    pub fn stranded(&self) -> bool {
        let inner = self.lock();
        inner.stranded && !(inner.events.is_empty() && inner.progress.is_empty())
    }

    /// Tries the wake again (see [`stranded`](Self::stranded)).
    pub fn retry_wake(&self) {
        let mut inner = self.lock();
        if !(inner.events.is_empty() && inner.progress.is_empty()) {
            Self::wake(&mut inner);
        }
    }

    fn wake(inner: &mut Inner) {
        inner.stranded = !inner.wake.as_ref().is_some_and(|wake| wake());
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };

    use dpro_core::units::UnixMillis;

    use super::*;

    fn job(n: u16) -> JobId {
        JobId::from_parts(UnixMillis(1_700_000_000_000), u128::from(n))
    }

    #[test]
    fn progress_keeps_only_the_latest_and_follows_the_events() {
        let outbox = Outbox::default();
        outbox.push(EngineEvent::Stopped);
        for done in 0..10_000 {
            outbox.push(EngineEvent::Progress {
                job: job(1),
                done,
                total: 10_000,
            });
        }
        let mut out = Vec::new();
        outbox.drain(&mut out);
        assert_eq!(
            out,
            [
                EngineEvent::Stopped,
                EngineEvent::Progress {
                    job: job(1),
                    done: 9_999,
                    total: 10_000
                }
            ]
        );
        outbox.drain(&mut out);
        assert_eq!(out.len(), 2, "a second drain finds nothing");
    }

    #[test]
    fn a_forgotten_job_reports_no_more_progress() {
        let outbox = Outbox::default();
        outbox.progress(job(1), 1, 2);
        outbox.forget(job(1));
        let mut out = Vec::new();
        outbox.drain(&mut out);
        assert_eq!(out, Vec::<EngineEvent>::new());
    }

    #[test]
    fn attach_wakes_once_and_a_failed_wake_strands_until_retried() {
        let outbox = Outbox::default();
        outbox.push(EngineEvent::Stopped);
        assert!(outbox.stranded(), "no window yet");
        let wakes = Arc::new(AtomicUsize::new(0));
        let ok = Arc::new(AtomicBool::new(false));
        let (w, o) = (Arc::clone(&wakes), Arc::clone(&ok));
        outbox.attach(move || {
            w.fetch_add(1, Ordering::SeqCst);
            o.load(Ordering::SeqCst)
        });
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
        assert!(outbox.stranded(), "the post failed");
        ok.store(true, Ordering::SeqCst);
        outbox.retry_wake();
        assert!(!outbox.stranded());
        let mut out = Vec::new();
        outbox.drain(&mut out);
        outbox.retry_wake();
        assert_eq!(wakes.load(Ordering::SeqCst), 2, "nothing waits, so no wake");
    }

    #[test]
    fn a_full_queue_waits_for_a_drain() {
        let outbox = Arc::new(Outbox::with_cap(2));
        outbox.push(EngineEvent::Stopped);
        outbox.push(EngineEvent::Stopped);
        let pusher = {
            let outbox = Arc::clone(&outbox);
            std::thread::spawn(move || outbox.push(EngineEvent::TargetGone(TargetKey(9))))
        };
        let mut out = Vec::new();
        while out.len() < 3 {
            outbox.drain(&mut out);
            std::thread::yield_now();
        }
        pusher.join().unwrap();
        assert_eq!(out.last(), Some(&EngineEvent::TargetGone(TargetKey(9))));
    }
}
