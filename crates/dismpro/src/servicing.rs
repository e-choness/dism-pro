//! The facade's thread (TD-0009 A6.5): plan, check, apply and discard for every target, in order.
//!
//! A6.5 runs these on each target's actor. DISM's API is initialized once per process, and on
//! the thread that shuts it down (`DismApi` is `!Send`), so the GUI has one such thread for all
//! targets (decision #41). [`Servicing::start`] sets a [`Host`] up on it, and the bridge's
//! requests run against it there. A request pushes its own answer into the outbox, so a long
//! apply never holds the bridge thread. The DISM session per target lives in the host, on that
//! thread's stack, beside the API it borrows.

use std::{
    io,
    sync::{
        Arc,
        mpsc::{self, Receiver, Sender},
    },
    thread::{self, JoinHandle},
};

use dpro_app::engine::{ApplyRefusal, JobState, PlanError, UndoReason};
use dpro_core::{
    cancel::CancelToken,
    id::JobId,
    plan::Plan,
    request::OpRequest,
    review::{Approval, PlanId},
    target::Target,
};
use dpro_engine::{
    facade::{PlanFailure, Refusal, Started},
    journal::JobStatus,
    ops,
    undo::UndoRefusal,
};

/// What the facade's thread holds: plan, check, apply and discard on a target. The real one keeps
/// a `Facade` over a DISM session per target; tests use a fake.
pub(crate) trait Host {
    /// Plans `op` on `target`, checking `cancel` between steps.
    ///
    /// # Errors
    /// Why there's no plan.
    fn plan(
        &mut self,
        target: &Target,
        op: OpRequest,
        cancel: &CancelToken,
    ) -> Result<(PlanId, Arc<Plan>), PlanFailure>;

    /// Whether plan `id` could still apply.
    ///
    /// # Errors
    /// How the target drifted, or that the plan isn't stored.
    fn check(&mut self, target: &Target, id: PlanId) -> Result<(), Refusal>;

    /// Applies plan `id`: `started` once the job's `Begin` is durable, then `progress` after
    /// each change.
    ///
    /// # Errors
    /// Why it didn't start; nothing was changed.
    fn apply(
        &mut self,
        target: &Target,
        id: PlanId,
        approval: Approval,
        cancel: &CancelToken,
        started: &mut dyn FnMut(JobId),
        progress: &mut dyn FnMut(u32, u32),
    ) -> Result<Started, Refusal>;

    /// Forgets plan `id`.
    fn discard(&mut self, target: &Target, id: PlanId);
}

/// A request for the facade's thread.
pub(crate) type Request = Box<dyn FnOnce(&mut dyn Host) + Send>;

/// The facade's thread, serving requests in order until the bridge drops it.
pub(crate) struct Servicing {
    tx: Option<Sender<Request>>,
    thread: Option<JoinHandle<()>>,
}

impl Servicing {
    /// Starts the thread: `run` sets its host up and [`serve`]s the requests with it.
    ///
    /// # Errors
    /// The thread couldn't be spawned.
    pub(crate) fn start(run: impl FnOnce(Receiver<Request>) + Send + 'static) -> io::Result<Self> {
        let (tx, rx) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("servicing".into())
            .spawn(move || run(rx))?;
        Ok(Self {
            tx: Some(tx),
            thread: Some(thread),
        })
    }

    /// Queues `request`. Returns `false` once the thread is gone: a panic in a host.
    pub(crate) fn submit(&self, request: Request) -> bool {
        self.tx.as_ref().is_some_and(|tx| tx.send(request).is_ok())
    }
}

impl Drop for Servicing {
    /// Ends the thread once its queue is done. It's joined only if it already ended: a job still
    /// applying ends with the process, and the journal reads it as interrupted (A5.5).
    fn drop(&mut self) {
        drop(self.tx.take());
        if let Some(t) = self.thread.take()
            && t.is_finished()
        {
            let _ = t.join(); // ignore: a panicked host has nothing left to report
        }
    }
}

impl std::fmt::Debug for Servicing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Servicing").finish_non_exhaustive()
    }
}

/// Serves `requests` with `host` until the bridge drops its end.
pub(crate) fn serve(host: &mut dyn Host, requests: &Receiver<Request>) {
    for request in requests {
        request(host);
    }
}

/// A host for when DISM's API couldn't start: every target reads as gone.
#[derive(Debug, Default)]
pub(crate) struct Unavailable;

impl Host for Unavailable {
    fn plan(
        &mut self,
        _: &Target,
        _: OpRequest,
        _: &CancelToken,
    ) -> Result<(PlanId, Arc<Plan>), PlanFailure> {
        Err(PlanFailure::TargetGone)
    }

    fn check(&mut self, _: &Target, _: PlanId) -> Result<(), Refusal> {
        Err(Refusal::TargetGone)
    }

    fn apply(
        &mut self,
        _: &Target,
        _: PlanId,
        _: Approval,
        _: &CancelToken,
        _: &mut dyn FnMut(JobId),
        _: &mut dyn FnMut(u32, u32),
    ) -> Result<Started, Refusal> {
        Err(Refusal::TargetGone)
    }

    fn discard(&mut self, _: &Target, _: PlanId) {}
}

/// Why no plan was made, as the drawer shows it; `None` when the drawer cancelled it.
pub(crate) fn plan_error(failure: PlanFailure) -> Option<PlanError> {
    Some(match failure {
        PlanFailure::Plan(ops::PlanError::Unknown { what, name }) => PlanError::Unknown {
            what,
            name: name.into_boxed_str(),
        },
        PlanFailure::Plan(e) => PlanError::Refused(e.to_string().into_boxed_str()),
        PlanFailure::Undo(r) => PlanError::Undo(match r {
            UndoRefusal::OtherTarget => UndoReason::OtherTarget,
            UndoRefusal::OtherBuild { then, now } => UndoReason::OtherBuild { then, now },
            UndoRefusal::AlreadyUndone { by } => UndoReason::AlreadyUndone { by },
            UndoRefusal::NothingToUndo => UndoReason::NothingToUndo,
        }),
        PlanFailure::Journal(_) => PlanError::Undo(UndoReason::Unreadable),
        PlanFailure::OfflineOnly => PlanError::OfflineOnly,
        PlanFailure::Os(e) => PlanError::Os(e.code),
        PlanFailure::TargetGone => PlanError::TargetGone,
        PlanFailure::Cancelled => return None,
    })
}

/// Why an apply didn't start, as the drawer shows it.
pub(crate) fn refusal(r: &Refusal) -> ApplyRefusal {
    match r {
        Refusal::Stale(drift) => ApplyRefusal::Stale(*drift),
        Refusal::Cancelled => ApplyRefusal::Cancelled,
        Refusal::Approval { .. } => ApplyRefusal::Approval,
        Refusal::Journal { .. } => ApplyRefusal::Journal,
        Refusal::TargetGone => ApplyRefusal::TargetGone,
        Refusal::UnknownPlan => ApplyRefusal::UnknownPlan,
    }
}

/// How a started job ended, as its journal says: a journal error stopped it, so it reads as
/// interrupted.
pub(crate) fn ended(started: &Started) -> JobState {
    match &started.result {
        Ok(summary) => match summary.status {
            JobStatus::Completed => JobState::Completed,
            JobStatus::Cancelled => JobState::Cancelled,
            JobStatus::Aborted => JobState::Aborted,
        },
        Err(_) => JobState::Interrupted,
    }
}

/// The real host: a facade over a DISM session per target, opened on first use.
#[cfg(windows)]
pub(crate) mod dism {
    use std::sync::Arc;

    use dpro_core::{
        cancel::CancelToken,
        id::JobId,
        plan::Plan,
        request::OpRequest,
        review::{Approval, PlanId},
        target::Target,
    };
    use dpro_engine::{
        dism_target::DismTarget,
        facade::{Facade, PlanFailure, Refusal, Started},
        job::ProgressSink,
        target_spec::Resolved,
    };
    use dpro_win::dism::{DismApi, LogLevel};

    use super::{Host, Request, Unavailable, serve};
    use crate::engine::spec_of;

    /// The facade's thread's body: DISM's API, initialized and shut down on this thread, and a
    /// facade per target beside it.
    pub(crate) fn run(requests: &std::sync::mpsc::Receiver<Request>) {
        match DismApi::initialize(LogLevel::Errors, None, None) {
            Ok(api) => {
                let mut host = DismHost {
                    api: &api,
                    facades: Vec::new(),
                };
                serve(&mut host, requests);
            }
            Err(_) => serve(&mut Unavailable, requests),
        }
    }

    struct DismHost<'api> {
        api: &'api DismApi,
        facades: Vec<(Target, Facade<DismTarget<'api>>)>,
    }

    impl<'api> DismHost<'api> {
        /// The target's facade, opening its session the first time.
        fn facade(&mut self, target: &Target) -> Option<&mut Facade<DismTarget<'api>>> {
            let at = if let Some(at) = self.facades.iter().position(|(t, _)| t == target) {
                at
            } else {
                let resolved = Resolved::new(&spec_of(target)).ok()?;
                let session = DismTarget::open(self.api, resolved).ok()?;
                self.facades.push((target.clone(), Facade::new(session)));
                self.facades.len() - 1
            };
            self.facades.get_mut(at).map(|(_, f)| f)
        }
    }

    /// A job's progress, to the bridge's sink.
    struct Progress<'a>(&'a mut dyn FnMut(u32, u32));

    impl ProgressSink for Progress<'_> {
        fn progress(&mut self, done: u32, total: u32) {
            (self.0)(done, total);
        }
    }

    impl Host for DismHost<'_> {
        fn plan(
            &mut self,
            target: &Target,
            op: OpRequest,
            cancel: &CancelToken,
        ) -> Result<(PlanId, Arc<Plan>), PlanFailure> {
            self.facade(target)
                .ok_or(PlanFailure::TargetGone)?
                .plan(op, cancel)
        }

        fn check(&mut self, target: &Target, id: PlanId) -> Result<(), Refusal> {
            self.facade(target).ok_or(Refusal::TargetGone)?.check(id)
        }

        fn apply(
            &mut self,
            target: &Target,
            id: PlanId,
            approval: Approval,
            cancel: &CancelToken,
            started: &mut dyn FnMut(JobId),
            progress: &mut dyn FnMut(u32, u32),
        ) -> Result<Started, Refusal> {
            self.facade(target)
                .ok_or(Refusal::TargetGone)?
                .apply_with_progress(id, approval, cancel, started, &mut Progress(progress))
        }

        fn discard(&mut self, target: &Target, id: PlanId) {
            if let Some(f) = self.facade(target) {
                f.discard(id);
            }
        }
    }
}
