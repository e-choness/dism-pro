//! The Preview drawer's view-model (TD-0009 A6): one plan from request to hand-off. The drawer
//! asks the engine for a plan, shows its Summary and changes, takes the confirmation the plan
//! needs, and hands the approved plan back by its id; on `Started` A5's job entry takes over.
//!
//! Plain data with no toolkit types: messages in, effects out ([`PreviewVm::update`]).

pub mod cli;
pub mod confirm;
pub mod model;
pub mod rows;

use dpro_core::{
    id::JobId,
    request::OpRequest,
    review::{Drift, PlanId, RequestId},
    target::Target,
    units::UnixMillis,
};

pub use self::{
    cli::{CliText, cli_command},
    confirm::ConfirmUi,
    model::{GroupRow, GroupTitle, PreviewModel, Totals},
    rows::{ActionLabels, PlanRows},
};
use crate::{
    Rev,
    engine::{ApplyRefusal, EngineCommand, EngineEvent, PlanError, SharedPlan, TargetKey},
};

/// The drawer's tabs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PreviewTab {
    #[default]
    Summary,
    /// All changes: the table, made the first time it opens.
    Changes,
}

/// Where the drawer is (A6.4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreviewState {
    /// Waiting for the plan.
    Planning,
    /// The plan is in; its Summary is being counted off the UI thread.
    Building,
    Ready,
    /// The plan has no changes: nothing to do.
    Empty,
    /// The early check is out (the app was activated again, or a job on the target ended).
    Checking,
    /// The approval is out: waiting for `Started` or `Refused`.
    Applying,
    /// The target moved since the plan was made: Review again.
    Stale(Drift),
    /// No plan, or the apply was refused for a reason other than drift or cancel.
    Failed(PreviewError),
}

/// Why the drawer shows its error panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreviewError {
    Plan(PlanError),
    Apply(ApplyRefusal),
}

/// What opened the drawer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewOrigin {
    /// A page's Review: focus returns to it when the drawer closes.
    Page,
    /// Activity's "Undo…" on a job.
    Undo { job: JobId },
}

/// A request to review.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Open {
    pub origin: PreviewOrigin,
    pub target: TargetKey,
    /// The target's paths, for the command box.
    pub spec: Target,
    pub op: OpRequest,
    /// Checked rows the page's filter hides: the Summary says they're included.
    pub hidden: u32,
}

/// What the drawer hears.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreviewMsg {
    /// Review another request: replaces this one, or waits while applying.
    Open(Box<Open>),
    /// The plan half of the engine's events.
    Engine(EngineEvent),
    /// The off-thread pass's model.
    Built {
        req: RequestId,
        model: Box<PreviewModel>,
    },
    Tab(PreviewTab),
    /// Click's Apply, or the typed field's Enter or Apply.
    Apply,
    /// A hold that completed.
    HoldDone,
    /// UIA's Invoke on the hold: the typed field instead (a hold can't be performed by UIA).
    Invoked,
    /// "Confirm by typing instead".
    TypeInstead,
    /// The typed field: bytes `start..end` replaced by `insert`.
    Typed {
        start: u32,
        end: u32,
        insert: String,
    },
    /// Esc, Close or Cancel: what it does depends on the state.
    Cancel,
    ReviewAgain,
    /// The app was activated again: check the plan early.
    AppActivated,
    /// A job on this target ended (A5): check the plan early.
    TargetJobEnded(TargetKey),
    /// The user switched to another target.
    TargetSwitched(TargetKey),
    /// A job is running on `target`, or no longer: Apply waits for it.
    Busy {
        target: TargetKey,
        busy: bool,
    },
    CopyCli,
}

/// What the drawer asks of the app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreviewEffect {
    Engine(EngineCommand),
    /// Count `plan`'s Summary off the UI thread; [`PreviewMsg::Built`] brings it.
    Build {
        req: RequestId,
        plan: SharedPlan,
        made_at: UnixMillis,
    },
    /// Say this Fluent message to screen readers.
    Announce(&'static str),
    /// Focus the typed field.
    FocusTyped,
    /// The drawer closes, and focus returns to what opened it.
    Close,
    CopyText(String),
}

/// The plan under review.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reviewed {
    pub id: PlanId,
    pub plan: SharedPlan,
    pub made_at: UnixMillis,
}

/// The drawer's state.
#[derive(Debug)]
pub struct PreviewVm {
    state: PreviewState,
    origin: PreviewOrigin,
    target: TargetKey,
    spec: Target,
    request: OpRequest,
    req: RequestId,
    plan: Option<Reviewed>,
    model: Option<PreviewModel>,
    tab: PreviewTab,
    confirm: ConfirmUi,
    busy: bool,
    hidden: u32,
    /// An `Open` that came while applying.
    queued: Option<Box<Open>>,
    cli: Option<CliText>,
    pub rev: Rev,
}

impl PreviewVm {
    /// Opens the drawer on `open` and asks for its plan.
    #[must_use]
    pub fn open(open: Open, fx: &mut Vec<PreviewEffect>) -> Self {
        // Slice 3.3b's measure commit: the flow lands with the code.
        let _ = fx;
        Self {
            state: PreviewState::Planning,
            origin: open.origin,
            target: open.target,
            spec: open.spec,
            request: open.op,
            req: RequestId::next(),
            plan: None,
            model: None,
            tab: PreviewTab::Summary,
            confirm: ConfirmUi::new(dpro_core::plan::Confirmation::Click),
            busy: false,
            hidden: open.hidden,
            queued: None,
            cli: None,
            rev: Rev::default(),
        }
    }

    pub fn update(&mut self, msg: PreviewMsg, fx: &mut Vec<PreviewEffect>) {
        let _ = (msg, fx, &self.queued, &self.spec);
    }

    #[must_use]
    pub const fn state(&self) -> &PreviewState {
        &self.state
    }

    #[must_use]
    pub const fn origin(&self) -> PreviewOrigin {
        self.origin
    }

    #[must_use]
    pub const fn target(&self) -> TargetKey {
        self.target
    }

    #[must_use]
    pub const fn request(&self) -> &OpRequest {
        &self.request
    }

    /// The request the drawer waits on; answers to others are dropped.
    #[must_use]
    pub const fn req(&self) -> RequestId {
        self.req
    }

    #[must_use]
    pub const fn plan(&self) -> Option<&Reviewed> {
        self.plan.as_ref()
    }

    #[must_use]
    pub const fn model(&self) -> Option<&PreviewModel> {
        self.model.as_ref()
    }

    #[must_use]
    pub const fn tab(&self) -> PreviewTab {
        self.tab
    }

    #[must_use]
    pub const fn confirm(&self) -> &ConfirmUi {
        &self.confirm
    }

    #[must_use]
    pub const fn cli(&self) -> Option<&CliText> {
        self.cli.as_ref()
    }

    #[must_use]
    pub const fn hidden(&self) -> u32 {
        self.hidden
    }

    #[must_use]
    pub const fn busy(&self) -> bool {
        self.busy
    }

    /// Whether Apply (or the hold) can send the approval now.
    #[must_use]
    pub fn apply_enabled(&self) -> bool {
        false
    }
}
