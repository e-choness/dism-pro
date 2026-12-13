//! The Preview drawer's view-model (TD-0009 A6): one plan from request to hand-off. The drawer
//! asks the engine for a plan, shows its Summary and changes, takes the confirmation the plan
//! needs, and hands the approved plan back by its id; on `Started` A5's job entry takes over.
//!
//! Plain data with no toolkit types: messages in, effects out ([`PreviewVm::update`]).

pub mod cli;
pub mod confirm;
pub mod model;
pub mod rows;
pub mod work;

use dpro_core::{
    id::JobId,
    plan::Confirmation,
    request::OpRequest,
    review::{Approval, Approver, Drift, PlanId, RequestId},
    target::Target,
    units::UnixMillis,
};

pub use self::{
    cli::{CliText, cli_command},
    confirm::ConfirmUi,
    model::{GroupRow, GroupTitle, INLINE_MAX, PreviewModel, Totals},
    rows::{ActionLabels, PlanRows},
};
use crate::{
    Rev,
    engine::{ApplyRefusal, EngineCommand, EngineEvent, PlanError, SharedPlan, TargetKey},
    table::{ColumnId, Generation, Order, Query, TableModel},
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
    /// All changes: this row is current.
    ChangesCurrent(u32),
    /// All changes: sort by this column; again, the other way.
    ChangesSort(ColumnId),
    /// All changes' filter: bytes `start..end` replaced by `insert`.
    ChangesFilter {
        start: u32,
        end: u32,
        insert: String,
    },
    /// The sort the host ran for [`PreviewEffect::SortChanges`].
    ChangesSorted(Box<Sorted>),
    /// The filter the host ran for [`PreviewEffect::FilterChanges`].
    ChangesFiltered(Box<Filtered>),
}

/// A sort's result: every row of the plan once, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sorted {
    pub generation: Generation,
    pub by: (ColumnId, Order),
    pub rows: Vec<u32>,
}

/// A filter's result: the rows that match, ascending.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Filtered {
    pub generation: Generation,
    pub query: Query,
    pub rows: Vec<u32>,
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
    /// Sort All changes' rows (`PlanRows` over the plan, with the binary's labels): inline when
    /// the table [runs inline](TableModel::runs_inline), else off the UI thread;
    /// [`PreviewMsg::ChangesSorted`] brings them.
    SortChanges {
        generation: Generation,
        by: (ColumnId, Order),
        plan: SharedPlan,
    },
    /// Filter All changes' rows by `query`, as for a sort; [`PreviewMsg::ChangesFiltered`]
    /// brings them.
    FilterChanges {
        generation: Generation,
        query: Query,
        plan: SharedPlan,
    },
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
    /// All changes' table, made when the tab first opens (U31: nothing per change before).
    changes: Option<Box<TableModel>>,
    /// All changes' filter text.
    filter: String,
    pub rev: Rev,
}

impl PreviewVm {
    /// Opens the drawer on `open` and asks for its plan.
    #[must_use]
    pub fn open(open: Open, fx: &mut Vec<PreviewEffect>) -> Self {
        let mut vm = Self {
            state: PreviewState::Planning,
            origin: open.origin,
            target: open.target,
            cli: cli_command(&open.spec, &open.op),
            changes: None,
            filter: String::new(),
            spec: open.spec,
            request: open.op,
            req: RequestId::next(),
            plan: None,
            model: None,
            tab: PreviewTab::Summary,
            confirm: ConfirmUi::new(Confirmation::Click),
            busy: false,
            hidden: open.hidden,
            queued: None,
            rev: Rev::default(),
        };
        vm.ask(fx);
        vm
    }

    pub fn update(&mut self, msg: PreviewMsg, fx: &mut Vec<PreviewEffect>) {
        match msg {
            PreviewMsg::Open(open) if self.state == PreviewState::Applying => {
                self.queued = Some(open);
            }
            PreviewMsg::Open(open) => self.replace(*open, fx),
            PreviewMsg::Built { req, model } => {
                if req == self.req && self.state == PreviewState::Building {
                    self.model = Some(*model);
                    self.state = PreviewState::Ready;
                    self.rev.bump();
                }
            }
            PreviewMsg::Tab(tab) => {
                if self.tab != tab {
                    self.tab = tab;
                    if tab == PreviewTab::Changes
                        && self.changes.is_none()
                        && let Some(plan) = &self.plan
                    {
                        let rows = u32::try_from(plan.plan.0.changes().len()).unwrap_or(u32::MAX);
                        self.changes = Some(Box::new(TableModel::new(rows)));
                    }
                    self.rev.bump();
                }
            }
            PreviewMsg::Apply => self.apply(false, fx),
            PreviewMsg::HoldDone => self.apply(true, fx),
            PreviewMsg::Invoked | PreviewMsg::TypeInstead => {
                let hold = self.confirm.level() == Confirmation::Hold && !self.confirm.typing();
                if hold && self.reviewing() {
                    self.confirm.type_instead();
                    fx.push(PreviewEffect::FocusTyped);
                    self.rev.bump();
                }
            }
            PreviewMsg::Typed { start, end, insert } => {
                self.confirm.edit(start, end, &insert);
                self.rev.bump();
            }
            PreviewMsg::Cancel => self.cancel(fx),
            PreviewMsg::ReviewAgain => {
                if !matches!(self.state, PreviewState::Planning | PreviewState::Applying) {
                    self.drop_request(fx);
                    self.ask(fx);
                }
            }
            PreviewMsg::AppActivated => self.check(fx),
            PreviewMsg::TargetJobEnded(target) => {
                if target == self.target {
                    self.check(fx);
                }
            }
            PreviewMsg::TargetSwitched(target) => {
                if target != self.target && self.state != PreviewState::Applying {
                    self.drop_request(fx);
                    fx.push(PreviewEffect::Close);
                }
            }
            PreviewMsg::Busy { target, busy } => {
                if target == self.target && self.busy != busy {
                    self.busy = busy;
                    self.rev.bump();
                }
            }
            PreviewMsg::CopyCli => {
                if let Some(cli) = &self.cli {
                    fx.push(PreviewEffect::CopyText(cli.text.clone()));
                }
            }
            m @ (PreviewMsg::ChangesCurrent(_)
            | PreviewMsg::ChangesSort(_)
            | PreviewMsg::ChangesFilter { .. }
            | PreviewMsg::ChangesSorted(_)
            | PreviewMsg::ChangesFiltered(_)) => self.all_changes(m, fx),
        }
    }

    /// All changes' messages: its current row, a header's sort, the filter's edits, and the
    /// host's results.
    fn all_changes(&mut self, msg: PreviewMsg, fx: &mut Vec<PreviewEffect>) {
        match msg {
            PreviewMsg::ChangesCurrent(at) => {
                if let Some(t) = &mut self.changes
                    && t.current_view() != Some(at)
                {
                    t.set_current(at);
                    self.rev.bump();
                }
            }
            PreviewMsg::ChangesSort(col) => self.sort(col, fx),
            PreviewMsg::ChangesFilter { start, end, insert } => {
                if edit_text(&mut self.filter, start, end, &insert) {
                    self.refilter(fx);
                }
            }
            PreviewMsg::ChangesSorted(s) => {
                let done = self.changes.as_mut().is_some_and(|t| {
                    let Sorted {
                        generation,
                        by,
                        rows,
                    } = *s;
                    t.finish_sort(generation, by, rows)
                });
                self.bump_if(done);
            }
            PreviewMsg::ChangesFiltered(f) => {
                let done = self.changes.as_mut().is_some_and(|t| {
                    let Filtered {
                        generation,
                        query,
                        rows,
                    } = *f;
                    t.finish_filter(generation, query, rows)
                });
                self.bump_if(done);
            }
            _ => {}
        }
    }

    /// A new revision if `changed`.
    fn bump_if(&mut self, changed: bool) {
        if changed {
            self.rev.bump();
        }
    }

    /// All changes sorted by `col`: ascending, or the other way when it's sorted by `col` already.
    fn sort(&mut self, col: ColumnId, fx: &mut Vec<PreviewEffect>) {
        let (Some(t), Some(plan)) = (&mut self.changes, &self.plan) else {
            return;
        };
        let order = match t.sort() {
            Some((c, Order::Ascending)) if c == col => Order::Descending,
            _ => Order::Ascending,
        };
        let generation = t.begin_sort();
        fx.push(PreviewEffect::SortChanges {
            generation,
            by: (col, order),
            plan: plan.plan.clone(),
        });
    }

    /// All changes filtered by the filter's text; an empty one shows every row.
    fn refilter(&mut self, fx: &mut Vec<PreviewEffect>) {
        let (Some(t), Some(plan)) = (&mut self.changes, &self.plan) else {
            return;
        };
        let query = Query::new(&self.filter);
        let generation = t.begin_filter();
        if query.is_empty() {
            t.finish_filter(generation, query, Vec::new());
        } else {
            fx.push(PreviewEffect::FilterChanges {
                generation,
                query,
                plan: plan.plan.clone(),
            });
        }
        self.rev.bump();
    }

    /// A new request for the current op: back to Planning on the Summary tab.
    fn ask(&mut self, fx: &mut Vec<PreviewEffect>) {
        self.req = RequestId::next();
        self.state = PreviewState::Planning;
        self.plan = None;
        self.model = None;
        self.changes = None;
        self.filter.clear();
        self.tab = PreviewTab::Summary;
        self.confirm = ConfirmUi::new(Confirmation::Click);
        self.rev.bump();
        fx.push(PreviewEffect::Engine(EngineCommand::Plan {
            req: self.req,
            target: self.target,
            op: self.request.clone(),
        }));
    }

    /// Lets go of the current request: its planning is cancelled, its plan forgotten.
    fn drop_request(&mut self, fx: &mut Vec<PreviewEffect>) {
        if self.state == PreviewState::Planning {
            fx.push(PreviewEffect::Engine(EngineCommand::CancelPlan(self.req)));
        }
        if let Some(plan) = self.plan.take() {
            fx.push(PreviewEffect::Engine(EngineCommand::Discard {
                target: self.target,
                plan: plan.id,
            }));
        }
    }

    fn replace(&mut self, open: Open, fx: &mut Vec<PreviewEffect>) {
        self.drop_request(fx);
        self.cli = cli_command(&open.spec, &open.op);
        self.origin = open.origin;
        self.target = open.target;
        self.spec = open.spec;
        self.request = open.op;
        self.hidden = open.hidden;
        self.busy = false;
        self.ask(fx);
    }

    /// The plan half of the engine's events, which the app hands over as they come: they stay
    /// out of [`PreviewMsg`], so the app's `Msg` keeps the size of the event it carries.
    pub fn engine(&mut self, event: EngineEvent, fx: &mut Vec<PreviewEffect>) {
        let ours = |plan: PlanId, vm: &Self| vm.plan.as_ref().is_some_and(|p| p.id == plan);
        match event {
            EngineEvent::Planned {
                req,
                id,
                plan,
                made_at,
            } if req == self.req && self.state == PreviewState::Planning => {
                let changes = plan.0.summary().changes;
                self.confirm = ConfirmUi::new(plan.0.required_confirmation());
                if changes <= INLINE_MAX {
                    self.model = Some(PreviewModel::build(&plan.0, made_at));
                    self.state = if changes == 0 {
                        PreviewState::Empty
                    } else {
                        PreviewState::Ready
                    };
                } else {
                    self.state = PreviewState::Building;
                    fx.push(PreviewEffect::Build {
                        req,
                        plan: plan.clone(),
                        made_at,
                    });
                }
                self.plan = Some(Reviewed { id, plan, made_at });
                self.rev.bump();
            }
            EngineEvent::PlanFailed { req, error }
                if req == self.req && self.state == PreviewState::Planning =>
            {
                self.state = PreviewState::Failed(PreviewError::Plan(error));
                self.rev.bump();
            }
            EngineEvent::Checked { plan, drift }
                if ours(plan, self) && self.state == PreviewState::Checking =>
            {
                self.state = drift.map_or(PreviewState::Ready, PreviewState::Stale);
                self.rev.bump();
            }
            EngineEvent::Started { plan, .. }
                if ours(plan, self) && self.state == PreviewState::Applying =>
            {
                // The engine dropped the plan; A5's job entry takes over.
                self.plan = None;
                fx.push(PreviewEffect::Announce("preview-started"));
                match self.queued.take() {
                    Some(open) => self.replace(*open, fx),
                    None => fx.push(PreviewEffect::Close),
                }
            }
            EngineEvent::Refused { plan, why }
                if ours(plan, self) && self.state == PreviewState::Applying =>
            {
                self.state = match why {
                    ApplyRefusal::Cancelled => {
                        fx.push(PreviewEffect::Announce("preview-not-started"));
                        PreviewState::Ready
                    }
                    ApplyRefusal::Stale(drift) => PreviewState::Stale(drift),
                    other => PreviewState::Failed(PreviewError::Apply(other)),
                };
                self.rev.bump();
                if let Some(open) = self.queued.take() {
                    self.replace(*open, fx);
                }
            }
            _ => {}
        }
    }

    /// Ready, or checking: a hold may complete while the early check is out.
    fn reviewing(&self) -> bool {
        matches!(self.state, PreviewState::Ready | PreviewState::Checking)
    }

    fn apply(&mut self, hold: bool, fx: &mut Vec<PreviewEffect>) {
        if !self.apply_enabled() {
            return;
        }
        let Some(plan) = &self.plan else { return };
        let changes = plan.plan.0.summary().changes;
        let (confirmation, typed) = match (self.confirm.typing(), self.confirm.level(), hold) {
            (true, _, false) => (Confirmation::TypedCount, Some(changes)),
            (false, Confirmation::Click, false) => (Confirmation::Click, None),
            (false, Confirmation::Hold, true) => (Confirmation::Hold, None),
            _ => return,
        };
        fx.push(PreviewEffect::Engine(EngineCommand::Apply {
            target: self.target,
            plan: plan.id,
            approval: Approval {
                confirmation,
                typed,
                by: Approver::User,
            },
        }));
        self.state = PreviewState::Applying;
        self.rev.bump();
    }

    fn cancel(&mut self, fx: &mut Vec<PreviewEffect>) {
        match (&self.state, &self.plan) {
            (PreviewState::Applying, Some(plan)) => {
                fx.push(PreviewEffect::Engine(EngineCommand::CancelApply(plan.id)));
            }
            (PreviewState::Applying, None) => {}
            _ => {
                self.drop_request(fx);
                fx.push(PreviewEffect::Close);
            }
        }
    }

    fn check(&mut self, fx: &mut Vec<PreviewEffect>) {
        if self.state != PreviewState::Ready {
            return;
        }
        if let Some(plan) = &self.plan {
            fx.push(PreviewEffect::Engine(EngineCommand::Check {
                target: self.target,
                plan: plan.id,
            }));
            self.state = PreviewState::Checking;
            self.rev.bump();
        }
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

    /// All changes' table, once the tab has opened.
    #[must_use]
    pub fn changes(&self) -> Option<&TableModel> {
        self.changes.as_deref()
    }

    /// All changes' filter text.
    #[must_use]
    pub fn filter(&self) -> &str {
        &self.filter
    }

    /// Whether Apply (or the hold) can send the approval now.
    #[must_use]
    pub fn apply_enabled(&self) -> bool {
        let Some(plan) = &self.plan else {
            return false;
        };
        self.reviewing()
            && !self.busy
            && self.model.is_some()
            && (!self.confirm.typing() || self.confirm.matches(plan.plan.0.summary().changes))
    }
}

/// The longest filter, in bytes: longer edits are refused.
const FILTER_MAX: usize = 256;

/// Replaces bytes `start..end` of `text` with `insert`, if both ends are character boundaries
/// and the result stays within [`FILTER_MAX`]; returns whether it changed.
fn edit_text(text: &mut String, start: u32, end: u32, insert: &str) -> bool {
    let (start, end) = (start as usize, end as usize);
    if start > end
        || end > text.len()
        || !text.is_char_boundary(start)
        || !text.is_char_boundary(end)
        || text.len() - (end - start) + insert.len() > FILTER_MAX
        || (start == end && insert.is_empty())
    {
        return false;
    }
    text.replace_range(start..end, insert);
    true
}
