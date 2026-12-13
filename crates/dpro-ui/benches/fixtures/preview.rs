//! The Preview drawer (TD-0009 A6.4) over a synthetic plan, for its benches, tests and G1's probe
//! (A6.7, A6.9).
//!
//! A page with "Review changes", and beside it, while it's open, [`views::preview`] over a
//! [`PreviewVm`]. The engine is faked inline: a plan request is answered with the fixture's plan
//! (`dpro-app`'s `fixtures/plans.rs`), a check finds nothing changed, and an apply is recorded and
//! answered with `Started`. The off-thread pass runs inline. The text is English, formatted as the
//! binary formats the catalog's.
//!
//! The opener sends `PreviewMsg::ReviewAgain`: with the drawer closed, the fixture opens it on its
//! request, so building the page allocates nothing.
//!
//! [`Run`] hosts it as the platform does: a `Ui`, a `FakeText`, the clock, and, when asked, an
//! assistive technology listening.

#![allow(
    dead_code,
    reason = "each file that includes the fixture uses a part of it"
)]
#![allow(
    clippy::expect_used,
    reason = "fixture setup: a failure fails the bench"
)]

#[path = "../../../dpro-app/benches/fixtures/plans.rs"]
pub(crate) mod plans;

use std::sync::Arc;

use dpro_app::{
    app::Msg,
    engine::{EngineCommand, EngineEvent, SharedPlan, TargetKey},
    preview::{
        ActionLabels, Filtered, GroupTitle, Open, PlanRows, PreviewEffect, PreviewModel,
        PreviewMsg, PreviewOrigin, PreviewState, PreviewVm, Sorted,
        rows::{COL_ACTION, COL_SUBJECT},
    },
    table::{FilterIndex, SortKeys},
};
use dpro_core::{
    id::JobId,
    plan::{ACTION_KEYS, Confirmation, Plan},
    request::OpRequest,
    review::{Approval, PlanId},
    target::Target,
    units::Bytes,
};
use dpro_ui::{
    Align, Axis, Cx, Element, FakeText, Input, Key, KeyCode, KeyEvent, Mods, Motion, Size, Style,
    Ui,
    accesskit::{Action, ActionRequest, Node, TreeId, TreeUpdate},
    composite::{BadgeTone, drawer_is_sheet},
    tokens,
    views::preview::{self, GroupText, PreviewText, WarningText},
};

/// The window: the drawer is a pane beside the page.
pub(crate) const START: Size = Size {
    w: 1000.0,
    h: 700.0,
};
/// One frame at 60 Hz, rounded down to whole milliseconds.
pub(crate) const FRAME_MS: u64 = 16;
/// The target the plan is for.
pub(crate) const TARGET: TargetKey = TargetKey(1);

/// The row the page and the drawer share.
pub(crate) const ROW: Key = Key::name("row");
/// The page, the Main landmark.
pub(crate) const PAGE: Key = Key::name("page");
/// "Review changes".
pub(crate) const OPEN: Key = Key::name("open");
pub(crate) const REVIEW: &str = "Review changes";

/// The fixture's plan: `n` changes over 7 named groups (`plans::grouped`).
pub(crate) fn plan(n: u32) -> SharedPlan {
    SharedPlan(Arc::new(plans::grouped(n)))
}

/// The request the page reviews.
fn open_msg() -> Open {
    Open {
        origin: PreviewOrigin::Page,
        target: TARGET,
        spec: Target::Online {
            windows_dir: r"C:\Windows".into(),
        },
        op: OpRequest::Features {
            names: vec!["TelnetClient".into()],
            enable: true,
        },
        hidden: 0,
    }
}

/// The view-model: the drawer, its text, and what the fake engine saw.
#[derive(Debug)]
pub(crate) struct Model {
    pub(crate) plan: SharedPlan,
    pub(crate) vm: Option<PreviewVm>,
    pub(crate) text: PreviewText,
    /// The drawer's revision the text was made for.
    text_rev: Option<dpro_app::Rev>,
    /// The approvals applied, in order.
    pub(crate) approvals: Vec<Approval>,
    /// Commands the fake engine got.
    pub(crate) commands: u32,
    /// Announcements, by Fluent ID.
    pub(crate) announced: Vec<&'static str>,
    pub(crate) copies: u32,
    pub(crate) focus_typed: u32,
    /// The off-thread pass's model, made in setup: a Build is answered with a copy, so the
    /// benches count the UI thread only.
    prebuilt: Option<PreviewModel>,
    fx: Vec<PreviewEffect>,
}

impl Model {
    pub(crate) fn new(plan: SharedPlan) -> Self {
        Self {
            plan,
            vm: None,
            // The labels, as the binary resolves them once per locale.
            text: PreviewText {
                labels: labels(),
                ..PreviewText::default()
            },
            text_rev: None,
            approvals: Vec::new(),
            commands: 0,
            announced: Vec::new(),
            copies: 0,
            focus_typed: 0,
            prebuilt: None,
            fx: Vec::with_capacity(8),
        }
    }

    /// As [`new`](Self::new), with the plan's model made now.
    pub(crate) fn prebuilt(plan: SharedPlan) -> Self {
        let mut m = Self::new(plan);
        m.prebuilt = Some(PreviewModel::build(&m.plan.0, plans::MADE_AT));
        m
    }

    /// The drawer, open and planned (the plan delivered and counted).
    pub(crate) fn opened(plan: SharedPlan) -> Self {
        let mut m = Self::new(plan);
        m.update(Msg::Preview(PreviewMsg::ReviewAgain));
        m
    }

    pub(crate) fn update(&mut self, msg: Msg) {
        let Msg::Preview(msg) = msg else {
            return;
        };
        match (&mut self.vm, msg) {
            (None, PreviewMsg::ReviewAgain) => {
                self.vm = Some(PreviewVm::open(open_msg(), &mut self.fx));
            }
            (None, _) => {}
            (Some(vm), msg) => vm.update(msg, &mut self.fx),
        }
        self.effects();
        self.refresh_text();
    }

    /// The fake engine and binary: answers each effect at once, until none is left.
    fn effects(&mut self) {
        while let Some(effect) = (!self.fx.is_empty()).then(|| self.fx.remove(0)) {
            let reply = match effect {
                PreviewEffect::Engine(command) => {
                    self.commands += 1;
                    if let (Some(event), Some(vm)) = (self.engine(&command), &mut self.vm) {
                        vm.engine(event, &mut self.fx);
                    }
                    None
                }
                PreviewEffect::Build { req, plan, made_at } => Some(PreviewMsg::Built {
                    req,
                    model: Box::new(
                        self.prebuilt
                            .clone()
                            .unwrap_or_else(|| PreviewModel::build(&plan.0, made_at)),
                    ),
                }),
                PreviewEffect::Announce(id) => {
                    self.announced.push(id);
                    None
                }
                PreviewEffect::FocusTyped => {
                    self.focus_typed += 1;
                    None
                }
                PreviewEffect::Close => {
                    self.vm = None;
                    None
                }
                PreviewEffect::CopyText(_) => {
                    self.copies += 1;
                    None
                }
                PreviewEffect::SortChanges {
                    generation,
                    by,
                    plan,
                } => {
                    let labels = labels();
                    let rows = PlanRows::new(&plan.0, &labels);
                    let order = SortKeys::build(&rows, by.0).order(by.1);
                    Some(PreviewMsg::ChangesSorted(Box::new(Sorted {
                        generation,
                        by,
                        rows: order,
                    })))
                }
                PreviewEffect::FilterChanges {
                    generation,
                    query,
                    plan,
                } => {
                    let labels = labels();
                    let rows = PlanRows::new(&plan.0, &labels);
                    let index = FilterIndex::build(&rows, &[COL_ACTION, COL_SUBJECT]);
                    let mut matched = Vec::new();
                    index.filter(&query, None, &mut matched);
                    Some(PreviewMsg::ChangesFiltered(Box::new(Filtered {
                        generation,
                        query,
                        rows: matched,
                    })))
                }
            };
            if let (Some(msg), Some(vm)) = (reply, &mut self.vm) {
                vm.update(msg, &mut self.fx);
            }
        }
    }

    fn engine(&mut self, command: &EngineCommand) -> Option<EngineEvent> {
        let event = match command {
            EngineCommand::Plan { req, .. } => EngineEvent::Planned {
                req: *req,
                id: PlanId::next(),
                plan: self.plan.clone(),
                made_at: plans::MADE_AT,
            },
            EngineCommand::Check { plan, .. } => EngineEvent::Checked {
                plan: *plan,
                drift: None,
            },
            EngineCommand::Apply { plan, approval, .. } => {
                self.approvals.push(*approval);
                EngineEvent::Started {
                    plan: *plan,
                    job: JobId::from_parts(plans::MADE_AT, 1),
                }
            }
            _ => return None,
        };
        Some(event)
    }

    fn refresh_text(&mut self) {
        let Some(vm) = &self.vm else {
            self.text_rev = None;
            return;
        };
        if self.text_rev == Some(vm.rev) {
            return;
        }
        self.text_rev = Some(vm.rev);
        text(vm, &mut self.text);
    }
}

fn size(b: Bytes) -> String {
    // Integer tenths, so formatting needs no float.
    let mb = b.0 / 100_000;
    if mb >= 10_000 {
        format!("{}.{} GB", mb / 10_000, (mb / 1_000) % 10)
    } else {
        format!("{}.{} MB", mb / 10, mb % 10)
    }
}

/// All changes' action and undo labels: the action's key, upper-cased, as an English stand-in.
pub(crate) fn labels() -> ActionLabels {
    ActionLabels {
        actions: ACTION_KEYS.map(|k| k.to_uppercase().into_boxed_str()),
        undo: [
            "Undoable",
            "Undoable 7 days",
            "Undoable (best effort)",
            "Permanent",
        ]
        .map(Into::into),
    }
}

/// The drawer's text in English, as the binary resolves the catalog's (A6.4's copy).
#[allow(
    clippy::too_many_lines,
    reason = "one field after another, in the drawer's order"
)]
pub(crate) fn text(vm: &PreviewVm, t: &mut PreviewText) {
    let level = vm.confirm().level();
    // The labels are resolved once per locale, as the binary does: kept across refreshes.
    let kept = std::mem::take(&mut t.labels);
    *t = PreviewText {
        title: "Review changes".into(),
        target: "Target: This PC".into(),
        tabs: ["Summary".into(), String::new()],
        columns: ["Group".into(), "Size".into(), "Undo".into()],
        change_columns: [
            "Action".into(),
            "Object".into(),
            "Size".into(),
            "Undo".into(),
        ],
        labels: if kept.actions[0].is_empty() {
            labels()
        } else {
            kept
        },
        filter: "Filter changes".into(),
        sort_status: ["Sorted ascending".into(), "Sorted descending".into()],
        cli_label: "Same action from the command line".into(),
        cli_copy: "Copy command".into(),
        close: "Close".into(),
        cancel: "Cancel".into(),
        region: "region".into(),
        apply: match level {
            Confirmation::Click => "Apply".into(),
            Confirmation::Hold if !vm.confirm().typing() => "Hold to apply".into(),
            _ => String::new(),
        },
        hold_tip: "Hold until the bar fills to apply, or confirm by typing.".into(),
        type_instead: "Confirm by typing instead".into(),
        ..PreviewText::default()
    };
    t.status = match vm.state() {
        PreviewState::Planning => "Working out what would changeâ¦".into(),
        PreviewState::Building => "Counting changesâ¦".into(),
        PreviewState::Checking => "Checking that nothing changed since you reviewedâ¦".into(),
        PreviewState::Applying => "Checking for changes, then startingâ¦".into(),
        PreviewState::Empty => "Nothing to do: it's already the way you asked.".into(),
        _ => String::new(),
    };
    let (Some(plan), Some(model)) = (vm.plan(), vm.model()) else {
        return;
    };
    let totals = &model.totals;
    let n = totals.changes;
    t.tabs[1] = format!("All changes ({n})");
    if totals.unique_bytes.0 > 0 {
        t.figure = size(totals.unique_bytes);
        t.caption = format!("to free Â· {n} items");
    } else {
        t.figure = format!("{n} changes");
    }
    if totals.undoable > 0 {
        t.badges.push((
            format!("{} undoable", size(totals.undoable_unique)),
            BadgeTone::Undoable,
            String::new(),
        ));
    }
    if totals.permanent > 0 {
        t.badges.push((
            "Some changes are permanent".into(),
            BadgeTone::Permanent,
            String::new(),
        ));
    }
    t.badges.push(if totals.restart > 0 {
        ("Restart required".into(), BadgeTone::Caution, String::new())
    } else {
        (
            "No restart needed".into(),
            BadgeTone::Neutral,
            String::new(),
        )
    });
    t.planned_at = "Planned at 10:42".into();
    t.description = format!(
        "{}. {n} changes, {} permanent. Target: This PC",
        t.figure, totals.permanent
    );
    let strings = plan.plan.0.strings();
    for g in &model.groups {
        let name = match g.title {
            GroupTitle::Named { key, .. } => strings.resolve_lossy(key).ok().map(Into::into),
            GroupTitle::Action(key) => Some(key.to_owned()),
        }
        .unwrap_or_default();
        t.groups.push(GroupText {
            name,
            detail: g.action.map_or_else(
                || format!("{} changes", g.changes),
                |a| format!("{a} Â· {} items", g.changes),
            ),
            size: if g.unique_bytes.0 > 0 {
                size(g.unique_bytes)
            } else {
                String::new()
            },
            undo: {
                let mut undo = match g.permanent {
                    0 => String::from("Undoable"),
                    p if p == g.changes => String::from("Permanent"),
                    p => format!("{p} permanent"),
                };
                if g.restart > 0 {
                    undo.push_str(" Â· Restart");
                }
                undo
            },
            tone: if g.permanent == 0 {
                BadgeTone::Undoable
            } else {
                BadgeTone::Permanent
            },
        });
    }
    if totals.permanent > 0 {
        let mut reasons = String::new();
        for &(reason, _) in model.shown_reasons() {
            if !reasons.is_empty() {
                reasons.push('\n');
            }
            reasons.push_str(&strings.resolve_lossy(reason).unwrap_or_default());
        }
        t.warnings.push(WarningText {
            title: format!("{} of these changes can't be undone", totals.permanent),
            text: reasons,
        });
    }
    if totals.restart > 0 {
        t.warnings.push(WarningText {
            title: format!(
                "Windows needs a restart to finish {} of these changes. DISM Pro won't restart it for you.",
                totals.restart
            ),
            text: String::new(),
        });
    }
    if vm.confirm().typing() {
        t.confirm_label = if totals.permanent > 0 {
            format!(
                "{} of {n} changes are permanent. Type {n} to apply them all.",
                totals.permanent
            )
        } else {
            format!("Type {n} to apply all {n} changes")
        };
        t.apply = format!("Apply {n} changes");
    }
    if vm.changes().is_some_and(|c| c.view().is_empty()) && !vm.filter().is_empty() {
        t.filter_none = format!("No changes match “{}”.", vm.filter());
    }
}

/// The page beside the drawer, or the drawer alone as a sheet.
pub(crate) fn view(m: &Model, cx: &mut Cx<'_, Msg>) {
    let sheet = drawer_is_sheet(cx.viewport().w);
    cx.add_with(
        Element::stack(ROW).style(Style {
            axis: Axis::Row,
            grow: 1.0,
            align: Align::Stretch,
            ..Style::default()
        }),
        |cx| {
            let open = m.vm.is_some();
            if !(open && sheet) {
                cx.add_with(
                    Element::scroll(PAGE, dpro_ui::Axes::Y).style(Style {
                        grow: 1.0,
                        padding: dpro_ui::Insets::all(tokens::SPACE[4]),
                        ..Style::default()
                    }),
                    |cx| {
                        cx.add(Element::button(
                            OPEN,
                            REVIEW,
                            Msg::Preview(PreviewMsg::ReviewAgain),
                        ));
                    },
                );
            }
            if let Some(vm) = &m.vm {
                preview::view(vm, &m.text, sheet, cx);
            }
        },
    );
}

/// A step of a script.
#[derive(Clone, Debug)]
pub(crate) enum Step {
    Input(Input),
    /// A message straight to the view-model.
    Update(Msg),
    /// The clock moves on by this many milliseconds: a frame.
    Tick(u64),
}

/// A key pressed, as a step.
pub(crate) fn key(key: KeyCode, mods: Mods) -> Step {
    Step::Input(Input::Key(KeyEvent {
        key,
        down: true,
        mods,
    }))
}

/// A key let go, as a step.
pub(crate) fn key_up(key: KeyCode) -> Step {
    Step::Input(Input::Key(KeyEvent {
        key,
        down: false,
        mods: Mods::default(),
    }))
}

/// The page and drawer, their Ui and text system, laid out at [`START`] when created.
pub(crate) struct Run {
    pub(crate) ui: Ui<Msg>,
    pub(crate) model: Model,
    text: FakeText,
    msgs: Vec<Msg>,
    now: u64,
    /// Each frame takes the accessibility update, as the platform does while a client listens.
    pub(crate) take_a11y: bool,
    /// Frames run since the run started.
    pub(crate) frames: u64,
}

impl Run {
    /// Frames end at layout and damage, with animations off, so a drawer is in place at once.
    pub(crate) fn with(model: Model) -> Self {
        let mut run = Self {
            ui: Ui::new(START, 1.0, Motion::REDUCED),
            model,
            text: FakeText,
            msgs: Vec::with_capacity(8),
            now: 0,
            take_a11y: false,
            frames: 0,
        };
        run.ui.set_active(true);
        run.frame();
        run
    }

    /// An assistive technology listens: the first frame's whole tree is served, then every
    /// frame's changes are taken.
    pub(crate) fn accessible(model: Model) -> Self {
        let mut run = Self::with(model);
        drop(run.ui.a11y_tree());
        run.take_a11y = true;
        run
    }

    /// One event through the whole pipeline: dispatch, update, view, reconcile, layout, damage.
    pub(crate) fn step(&mut self, step: Step) {
        match step {
            Step::Input(input) => {
                self.ui.dispatch(input, &mut self.msgs);
            }
            Step::Update(msg) => self.msgs.push(msg),
            Step::Tick(ms) => {
                self.now += ms;
                self.ui.tick(self.now, &mut self.msgs);
            }
        }
        for m in self.msgs.drain(..) {
            self.model.update(m);
        }
        self.frame();
    }

    /// Ticks 60 Hz frames until the UI stops asking for them; returns how many it took.
    pub(crate) fn settle(&mut self) -> u64 {
        let mut ticks = 0;
        while self.ui.wants_frame() && ticks < 1_000 {
            self.step(Step::Tick(FRAME_MS));
            ticks += 1;
        }
        ticks
    }

    pub(crate) fn frame(&mut self) {
        let model = &self.model;
        self.ui.build(|cx| view(model, cx));
        self.ui.layout(&mut self.text);
        self.frames += 1;
        self.ui.clear_damage();
        if self.take_a11y {
            drop(self.ui.a11y_update());
        }
    }

    /// The node at `path` from the root.
    pub(crate) fn find(&self, path: &[Key]) -> Option<dpro_ui::NodeId> {
        self.ui.find(path)
    }

    /// The first node keyed `key` under the drawer, depth first.
    pub(crate) fn part(&self, key: Key) -> Option<dpro_ui::NodeId> {
        let drawer = self.find(&[ROW, preview::PREVIEW])?;
        self.part_of(drawer, key)
    }

    fn part_of(&self, root: dpro_ui::NodeId, key: Key) -> Option<dpro_ui::NodeId> {
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            if self.ui.info(id).is_some_and(|i| i.key == key) {
                return Some(id);
            }
            let at = stack.len();
            stack.extend(self.ui.children(id));
            stack[at..].reverse();
        }
        None
    }

    /// `id`'s node in a client's `tree`.
    pub(crate) fn ak<'t>(&self, tree: &'t TreeUpdate, id: dpro_ui::NodeId) -> Option<&'t Node> {
        tree.nodes
            .iter()
            .find(|(ak, _)| self.ui.a11y_node(*ak) == Some(id))
            .map(|(_, node)| node)
    }

    /// UI Automation's Invoke on `id`: the messages it sends go to the model, and a frame runs.
    pub(crate) fn invoke(&mut self, id: dpro_ui::NodeId) -> bool {
        let tree = self.ui.a11y_tree();
        let Some(target) = tree
            .nodes
            .iter()
            .find(|(ak, _)| self.ui.a11y_node(*ak) == Some(id))
            .map(|(ak, _)| *ak)
        else {
            return false;
        };
        let done = self.ui.a11y_action(
            &ActionRequest {
                action: Action::Click,
                target_tree: TreeId::ROOT,
                target_node: target,
                data: None,
            },
            &mut self.msgs,
        );
        for m in self.msgs.drain(..) {
            self.model.update(m);
        }
        self.frame();
        done
    }

    /// The drawer opened, planned and counted, and settled.
    pub(crate) fn opened(plan: SharedPlan) -> Self {
        let mut run = Self::with(Model::new(plan));
        run.step(Step::Update(Msg::Preview(PreviewMsg::ReviewAgain)));
        run.settle();
        run
    }
}

/// The plan's id under review, if any.
pub(crate) fn plan_id(m: &Model) -> Option<PlanId> {
    m.vm.as_ref().and_then(|vm| vm.plan()).map(|p| p.id)
}

/// A plan whose confirmation is `level`: Click (nothing permanent), Hold (a few permanent) or
/// `TypedCount` (many).
pub(crate) fn plan_at(level: Confirmation) -> SharedPlan {
    let plan: Plan = match level {
        Confirmation::Click => plans::reversible(40),
        Confirmation::Hold => plans::grouped(50),
        Confirmation::TypedCount => plans::grouped(100_000),
    };
    SharedPlan(Arc::new(plan))
}
