//! The engine facade (TD-0009 A6.5, TD-0001 §5.5): plan, check, apply and discard, run on a
//! target's actor. The plan the user approves is the stored plan, named by its [`PlanId`]; the
//! UI never sends a plan back, so the plan applied is the plan reviewed.
//!
//! An apply goes through A6.5's steps in order, so a refusal never leaves a journal behind:
//! 1. the plan is still stored ([`Refusal::UnknownPlan`]);
//! 2. the approval meets [`Plan::required_confirmation`], and a typed count is the plan's
//!    ([`Refusal::Approval`]);
//! 3. the cancel token hasn't tripped ([`Refusal::Cancelled`]);
//! 4. the target hasn't drifted from the plan's [`Basis`] ([`Refusal::Stale`]);
//! 5. the state folder is admin-only, the job's journal is created and its `Begin` record synced
//!    ([`Refusal::Journal`]);
//! 6. `started(job)` is called and the plan leaves the store;
//! 7. `job::run` applies it, stopping at the next change once the token trips.

use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use dpro_core::{
    OsError,
    cancel::CancelToken,
    id::JobId,
    plan::{Confirmation, Plan},
};

use crate::{
    basis::{Basis, Drift},
    job::{self, Backend, JobSummary, MonotonicClock, RunConfig},
    journal::{Begin, JournalError, JournalWriter},
    ops::PlanError,
    paths,
    registry::RegistryView,
    request::OpRequest,
    undo::UndoRefusal,
};

/// Plans a target keeps; the oldest goes first, and applying it then answers
/// [`Refusal::UnknownPlan`].
pub const PLANS_KEPT: usize = 4;

/// A stored plan's name: per process, never reused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PlanId(u64);

impl PlanId {
    fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// What the user (or, with A8, an agent) gave to apply a plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Approval {
    pub confirmation: Confirmation,
    /// The count typed, for [`Confirmation::TypedCount`].
    pub typed: Option<u64>,
    pub by: Approver,
}

/// Who approved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Approver {
    User,
}

/// Why an apply didn't start. Nothing was journaled or changed.
#[derive(Debug, Clone)]
pub enum Refusal {
    /// The target moved since the plan was made.
    Stale(Drift),
    /// The cancel token tripped before the journal was created.
    Cancelled,
    /// The approval was below what the plan needs, or its typed count wasn't the plan's.
    Approval { needed: Confirmation },
    /// The journal couldn't be created on `volume`.
    Journal {
        volume: PathBuf,
        error: Arc<JournalError>,
    },
    /// The target can't be read any more.
    TargetGone,
    /// The plan isn't stored: discarded, pushed out by newer plans, or already applied.
    UnknownPlan,
}

/// Why no plan was made.
#[derive(Debug)]
pub enum PlanFailure {
    Plan(PlanError),
    Undo(UndoRefusal),
    /// The job to undo has a journal that can't be read.
    Journal(JournalError),
    /// Driver changes go to offline images only in v1 (TD-0002 §5.6).
    OfflineOnly,
    Os(OsError),
    TargetGone,
    Cancelled,
}

/// A job the facade started: its id, and how `job::run` ended. A journal error after `Begin`
/// stopped the job before its next change; the journal says what was applied.
#[derive(Debug)]
pub struct Started {
    pub job: JobId,
    pub result: Result<JobSummary, JournalError>,
}

/// What a target gives the facade: planning, its registry and folders, and a backend to apply
/// with. The real one wraps a DISM session; tests use a fake.
pub trait FacadeTarget {
    type Registry: RegistryView;
    type Backend<'a>: Backend
    where
        Self: 'a;

    /// Plans `op`, checking `cancel` between steps.
    ///
    /// # Errors
    /// Why there's no plan.
    fn plan(&mut self, op: &OpRequest, cancel: &CancelToken) -> Result<Plan, PlanFailure>;

    /// The target's registry as it is now, or `None` if it can't be opened.
    fn registry(&self) -> Option<Self::Registry>;

    fn windows_dir(&self) -> &Path;

    fn volume_root(&self) -> &Path;

    /// Makes `<volume>\ProgramData\DismPro` admin-only before a journal goes in it (TD-0001 §8).
    ///
    /// # Errors
    /// The folder can't be made or secured.
    fn secure_state_dir(&self) -> io::Result<()>;

    /// A backend applying job `job`'s changes (its quarantine goes under the job's folder).
    fn backend(&mut self, job: JobId) -> Self::Backend<'_>;
}

#[derive(Debug)]
struct Stored {
    id: PlanId,
    plan: Arc<Plan>,
    basis: Basis,
    op: OpRequest,
}

/// The facade on one target's actor: the target and its last [`PLANS_KEPT`] plans.
#[derive(Debug)]
pub struct Facade<T> {
    target: T,
    plans: Vec<Stored>,
}

impl<T: FacadeTarget> Facade<T> {
    #[must_use]
    pub fn new(target: T) -> Self {
        Self {
            target,
            plans: Vec::with_capacity(PLANS_KEPT),
        }
    }

    pub fn target(&self) -> &T {
        &self.target
    }

    pub fn target_mut(&mut self) -> &mut T {
        &mut self.target
    }

    /// Plans `op` and keeps the plan with its [`Basis`], captured in the same request.
    ///
    /// # Errors
    /// [`PlanFailure::Cancelled`] if `cancel` trips before or while planning (the plan is
    /// dropped); [`PlanFailure::TargetGone`] if the registry can't be read for the basis;
    /// otherwise the target's failure.
    pub fn plan(
        &mut self,
        op: OpRequest,
        cancel: &CancelToken,
    ) -> Result<(PlanId, Arc<Plan>), PlanFailure> {
        if cancel.is_cancelled() {
            return Err(PlanFailure::Cancelled);
        }
        let plan = self.target.plan(&op, cancel)?;
        if cancel.is_cancelled() {
            return Err(PlanFailure::Cancelled);
        }
        let reg = self.target.registry().ok_or(PlanFailure::TargetGone)?;
        let basis = Basis::capture(
            &reg,
            self.target.windows_dir(),
            self.target.volume_root(),
            &plan,
        );
        let plan = Arc::new(plan);
        if self.plans.len() == PLANS_KEPT {
            self.plans.remove(0);
        }
        let id = PlanId::next();
        self.plans.push(Stored {
            id,
            plan: Arc::clone(&plan),
            basis,
            op,
        });
        Ok((id, plan))
    }

    /// Whether plan `id` could still apply: the early check, run when the app is activated
    /// again or a job on the target ends.
    ///
    /// # Errors
    /// [`Refusal::UnknownPlan`], or [`Refusal::Stale`] with how the target drifted.
    pub fn check(&self, id: PlanId) -> Result<(), Refusal> {
        let stored = self.stored(id).ok_or(Refusal::UnknownPlan)?;
        self.drift(&stored.basis).map_err(Refusal::Stale)
    }

    /// Forgets plan `id`; nothing if it isn't stored.
    pub fn discard(&mut self, id: PlanId) {
        self.plans.retain(|p| p.id != id);
    }

    /// Plan `id`, if it's stored.
    #[must_use]
    pub fn plan_of(&self, id: PlanId) -> Option<Arc<Plan>> {
        self.stored(id).map(|p| Arc::clone(&p.plan))
    }

    /// Whether plan `id` is stored.
    #[must_use]
    pub fn holds(&self, id: PlanId) -> bool {
        self.stored(id).is_some()
    }

    /// Applies plan `id` through the module docs' steps. `started` is called once the job's
    /// `Begin` record is durable, before the first change.
    ///
    /// # Errors
    /// Why it didn't start; nothing was journaled or changed.
    pub fn apply(
        &mut self,
        id: PlanId,
        approval: Approval,
        cancel: &CancelToken,
        started: impl FnOnce(JobId),
    ) -> Result<Started, Refusal> {
        // 1–4: everything that can refuse without touching the disk.
        let at = self
            .plans
            .iter()
            .position(|p| p.id == id)
            .ok_or(Refusal::UnknownPlan)?;
        let stored = &self.plans[at];
        let plan = &stored.plan;
        let needed = plan.required_confirmation();
        let count = plan.summary().changes;
        let typed_ok =
            approval.confirmation != Confirmation::TypedCount || approval.typed == Some(count);
        if approval.confirmation < needed || !typed_ok {
            return Err(Refusal::Approval { needed });
        }
        if cancel.is_cancelled() {
            return Err(Refusal::Cancelled);
        }
        self.drift(&stored.basis).map_err(Refusal::Stale)?;
        // A built plan's atoms all resolve (PlanBuilder::push checks them).
        let doc = plan.to_doc().map_err(|_| Refusal::UnknownPlan)?;
        let undoes = match stored.op {
            OpRequest::Undo { job } => Some(job),
            _ => None,
        };

        // 5: the journal, durable before anything changes.
        let job = paths::new_job_id();
        let begin = Begin {
            job,
            target: plan.target,
            os_build: plan.os_build,
            created: paths::now(),
            op: plan.op.id.clone(),
            undoes,
        };
        let writer = self.create_journal(&begin)?;

        // 6, 7.
        self.plans.remove(at);
        started(job);
        let mut backend = self.target.backend(job);
        let result = job::run(
            &doc.changes,
            &mut backend,
            writer,
            cancel,
            &MonotonicClock::new(),
            RunConfig::default(),
        )
        .map(|(summary, _)| summary);
        Ok(Started { job, result })
    }

    fn stored(&self, id: PlanId) -> Option<&Stored> {
        self.plans.iter().find(|p| p.id == id)
    }

    fn drift(&self, basis: &Basis) -> Result<(), Drift> {
        let t = &self.target;
        basis.check(t.registry().as_ref(), t.windows_dir(), t.volume_root())
    }

    fn create_journal(&self, begin: &Begin) -> Result<JournalWriter<File>, Refusal> {
        let root = self.target.volume_root();
        let refuse = |error: JournalError| Refusal::Journal {
            volume: root.to_path_buf(),
            error: Arc::new(error),
        };
        self.target
            .secure_state_dir()
            .map_err(|e| refuse(e.into()))?;
        fs::create_dir_all(paths::journal_dir(root)).map_err(|e| refuse(e.into()))?;
        let file = File::options()
            .write(true)
            .create_new(true)
            .open(paths::journal_file(root, begin.job))
            .map_err(|e| refuse(e.into()))?;
        JournalWriter::create(file, begin).map_err(refuse)
    }
}
