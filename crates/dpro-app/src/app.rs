//! The shell's view-model (TD-0009 §5.1, A5.5): routes and their history, the targets, the
//! preferences, and the messages and effects between them. Pure: `update` returns effects, and
//! the binary carries them out (the bridge's commands, the state file's save, the probe).
//!
//! Slice 5a has the plumbing: routes, targets and preferences. 5b adds the frame's commands and
//! the switcher; 5c the preferences' messages, the commands (`command`) and the palette. Activity
//! and the drawer join in 5d and 3.3.

use dpro_core::{id::JobId, request::OpRequest};

use crate::{
    Rev,
    command::{self, CommandId, EntryRef},
    engine::{EngineCommand, EngineEvent, HistoryRow, JobState, TargetKey},
    palette::PaletteVm,
    picker::ListRequest,
    prefs::{Glass, ThemePref, UiState},
    preview::{Open, PreviewEffect, PreviewMsg, PreviewOrigin, PreviewVm},
    sheet::{PickerMsg, PickerSheet, SheetStep},
    targets::{PillState, TargetsVm},
};

/// The most routes Back remembers (§5.1).
pub const HISTORY: usize = 50;

/// A page that exists (A5.10 item 5: no "coming soon" pages).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Route {
    /// The active target's facts.
    #[default]
    Overview,
    Activity,
    /// Settings › Appearance.
    Settings,
}

/// Back and Forward over the routes visited, each bounded at [`HISTORY`].
#[derive(Clone, Debug, Default)]
pub struct Nav {
    back: Vec<Route>,
    forward: Vec<Route>,
}

impl Nav {
    #[must_use]
    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }

    #[must_use]
    pub fn can_go_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    fn visit(&mut self, from: Route) {
        push_bounded(&mut self.back, from);
        self.forward.clear();
    }
}

fn push_bounded(stack: &mut Vec<Route>, route: Route) {
    if stack.len() == HISTORY {
        stack.remove(0);
    }
    stack.push(route);
}

/// What the app hears.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Msg {
    Navigate(Route),
    Back,
    Forward,
    Target(TargetMsg),
    Engine(EngineEvent),
    /// A caption button, by click, key or UI Automation's Invoke (A5.5).
    Frame(FrameCmd),
    /// The window was maximized (`true`) or restored: Maximize shows Restore.
    Maximized(bool),
    /// Settings › Appearance, and `[≡]`.
    Prefs(PrefsMsg),
    /// A command, by its accelerator or a menu (the palette runs its own through `Palette`).
    Command(CommandId),
    Palette(PaletteMsg),
    /// The in-app folder picker.
    Picker(PickerMsg),
    /// `[≡]` below the rail's breakpoint: the collapsed rail shows in full, or collapses again.
    RailOpen,
    /// Activity's history table: this row is current.
    HistoryCurrent(u32),
    /// An event the app has no use for (a table's sort or column events where those are off).
    Ignored,
    /// The toast's View: Activity opens, and the toast goes.
    ToastView,
    /// The toast's Dismiss, Esc in it, or its hide.
    ToastDismiss,
    /// The Preview drawer (TD-0009 A6): opening it, and what it hears.
    Preview(PreviewMsg),
    /// The window was activated again: the drawer checks its plan early (A6.5).
    Activated,
    /// Activity's Undo…: the drawer opens on the undo of the current history row's job.
    UndoCurrent,
}

/// The palette's messages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaletteMsg {
    /// The field's text: bytes `start..end` replaced by `insert`.
    Edit {
        start: u32,
        end: u32,
        insert: String,
    },
    /// Up (`true`) or Down: the highlight moves, wrapping.
    Step(bool),
    /// Enter: the highlighted entry runs.
    Run,
    /// A click on a row, by its place among the results.
    Pick(u32),
    /// Esc, a click outside, or the popup closed.
    Close,
}

/// What the user changed in the preferences; each is saved in the state file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrefsMsg {
    Theme(ThemePref),
    Glass(Glass),
    /// `[≡]`: the rail docks collapsed (icons only) or full.
    ToggleRail,
}

/// What a caption button asks of the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameCmd {
    Minimize,
    /// Maximize, or Restore while maximized.
    ToggleMaximize,
    /// Close: the binary's close guard decides (5d).
    Close,
}

/// The target switcher's messages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TargetMsg {
    /// The pill was clicked: the switcher opens, or closes if it's open.
    Toggle,
    /// The switcher closed without a pick (Esc, a click outside).
    Close,
    /// A target picked in the switcher or the palette.
    Pick(TargetKey),
    /// "Refresh list", or a volume came or went (`WM_DEVICECHANGE`).
    Refresh,
    /// "Choose a folder…": the system's folder dialog, or the in-app picker without it.
    ChooseFolder,
    /// "Choose a folder…" answered.
    Folder(String),
}

/// What the app asks the binary to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    Engine(EngineCommand),
    /// The preferences changed: write the state file.
    SavePrefs,
    /// The active target is on screen from the next paint (`probe::target_shown`, U24).
    TargetShown,
    /// A caption button's command for the window.
    Frame(FrameCmd),
    /// Ask for a folder to look in for Windows (`TargetMsg::Folder` brings it).
    PickFolder,
    /// List a folder for the in-app picker (`PickerMsg::Listed` brings its entries).
    List(ListRequest),
    /// What the Preview drawer asks of the binary: its off-thread pass, an announcement, the typed
    /// field focused, a copy. Its engine commands come as [`Effect::Engine`].
    Preview(PreviewEffect),
}

/// Activity's history: a target's journal, as the bridge last read it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct History {
    /// Whose rows these are: the active target's once its journal is read.
    pub target: Option<TargetKey>,
    /// Newest first.
    pub rows: Vec<HistoryRow>,
    /// The journal folder couldn't be read.
    pub unreadable: bool,
    /// The table's current row.
    pub current: Option<u32>,
    /// Bumped when the rows change, so the binary formats them again.
    pub rev: Rev,
}

impl History {
    /// The interrupted jobs among the rows, which Resolve will handle: the Activity button's
    /// warn dot.
    #[must_use]
    pub fn interrupted(&self) -> usize {
        self.rows
            .iter()
            .filter(|r| r.state == JobState::Interrupted)
            .count()
    }
}

/// A job the drawer started that hasn't ended: its target is busy (A6.5).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Running {
    pub target: TargetKey,
    pub job: JobId,
    /// Its op's title (`op-*`), for the busy message.
    pub title_key: Box<str>,
}

/// The shell's state.
#[derive(Debug)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "independent facts about the shell (the engine stopped, the probe reported, the window maximized, the switcher open), not states of one machine"
)]
pub struct App {
    pub route: Route,
    pub nav: Nav,
    pub targets: TargetsVm,
    pub prefs: UiState,
    /// The bridge stopped (it caught a panic): commands are refused (`shell-engine-stopped`).
    pub stopped: bool,
    /// The target probe's moment was reported.
    shown: bool,
    /// The window is maximized: the Maximize button shows Restore.
    pub maximized: bool,
    /// The target switcher is open under the pill.
    pub switcher: bool,
    /// Below the rail's breakpoint, the rail shows in full (`[≡]`) until a page is picked.
    pub rail_open: bool,
    pub palette: PaletteVm,
    /// Choose a folder…'s in-app picker, where there's no system dialog.
    pub sheet: PickerSheet,
    pub history: History,
    /// The interrupted job the toast tells of, until it's dismissed (`shell-interrupted-toast`).
    pub toast: Option<JobId>,
    /// The Preview drawer, while it's open (TD-0009 A6). Boxed: it's rarely open, and the app
    /// stays small to move.
    pub preview: Option<Box<PreviewVm>>,
    /// The jobs the drawer started that haven't ended, by target: those targets are busy.
    pub running: Vec<Running>,
    /// The toast told of an interrupted job this session: it says so once.
    toasted: bool,
    pub rev: Rev,
}

impl App {
    /// The app at startup: Overview, discovery pending, with the preferences the state file held.
    #[must_use]
    pub fn new(prefs: UiState, winpe: bool) -> Self {
        Self {
            route: Route::Overview,
            nav: Nav::default(),
            targets: TargetsVm::new(winpe),
            prefs,
            stopped: false,
            shown: false,
            maximized: false,
            switcher: false,
            rail_open: false,
            palette: PaletteVm::default(),
            sheet: PickerSheet::default(),
            history: History::default(),
            toast: None,
            preview: None,
            running: Vec::new(),
            toasted: false,
            rev: Rev::default(),
        }
    }

    /// The commands the app sends at startup: discovery.
    pub fn start(&self, fx: &mut Vec<Effect>) {
        fx.push(Effect::Engine(EngineCommand::Discover));
    }

    /// Handles `msg`, pushing what it needs done into `fx`. The engine's events, which a wake
    /// drains by the dozen (U27, `shell::engine_drain`), go straight to [`engine`](Self::engine);
    /// the user's messages through the rest, out of line.
    #[inline]
    pub fn update(&mut self, msg: Msg, fx: &mut Vec<Effect>) {
        match msg {
            Msg::Engine(event) => self.engine(event, fx),
            msg => self.user(msg, fx),
        }
    }

    #[inline(never)]
    fn user(&mut self, msg: Msg, fx: &mut Vec<Effect>) {
        match msg {
            Msg::Navigate(route) => {
                if self.rail_open {
                    self.rail_open = false;
                    self.rev.bump();
                }
                if route != self.route {
                    self.nav.visit(self.route);
                    self.route = route;
                    self.rev.bump();
                }
            }
            Msg::Back => {
                if let Some(route) = self.nav.back.pop() {
                    push_bounded(&mut self.nav.forward, self.route);
                    self.route = route;
                    self.rev.bump();
                }
            }
            Msg::Forward => {
                if let Some(route) = self.nav.forward.pop() {
                    push_bounded(&mut self.nav.back, self.route);
                    self.route = route;
                    self.rev.bump();
                }
            }
            Msg::Target(msg) => self.target(msg, fx),
            Msg::Engine(event) => self.engine(event, fx),
            Msg::Frame(cmd) => fx.push(Effect::Frame(cmd)),
            Msg::Maximized(on) => {
                if on != self.maximized {
                    self.maximized = on;
                    self.rev.bump();
                }
            }
            Msg::Prefs(msg) => self.prefs(msg, fx),
            Msg::Command(id) => self.run(id, fx),
            Msg::Palette(msg) => self.palette(msg, fx),
            Msg::Ignored => {}
            Msg::Preview(msg) => self.preview(msg, fx),
            Msg::Activated => self.preview(PreviewMsg::AppActivated, fx),
            Msg::UndoCurrent => self.undo_current(fx),
            Msg::ToastView => {
                self.toast = None;
                self.update(Msg::Navigate(Route::Activity), fx);
            }
            Msg::ToastDismiss => self.toast = None,
            Msg::HistoryCurrent(row) => {
                if (row as usize) < self.history.rows.len() {
                    self.history.current = Some(row);
                    self.rev.bump();
                }
            }
            Msg::RailOpen => {
                self.rail_open = !self.rail_open;
                self.rev.bump();
            }
            Msg::Picker(msg) => self.picker(msg, fx),
        }
    }

    /// The in-app picker's message. Out of line, as [`history`](Self::history) is: the engine's
    /// drain stays as small as it was (U27, `shell::engine_drain`).
    #[inline(never)]
    fn picker(&mut self, msg: PickerMsg, fx: &mut Vec<Effect>) {
        match self.sheet.update(msg) {
            SheetStep::Nothing => {}
            SheetStep::List(request) => fx.push(Effect::List(request)),
            SheetStep::Chose(path) => {
                let path = path.to_string_lossy().into_owned();
                self.target(TargetMsg::Folder(path), fx);
            }
        }
        self.rev.bump();
    }

    /// A target's journal came. A late answer for a target no longer active is dropped; the
    /// first one this session holding an interrupted job raises the toast.
    #[inline(never)]
    fn history(&mut self, target: TargetKey, rows: Option<Vec<HistoryRow>>) {
        if self.targets.active != Some(target) {
            return;
        }
        self.history.target = Some(target);
        self.history.unreadable = rows.is_none();
        self.history.rows = rows.unwrap_or_default();
        self.history.rev.bump();
        if !self.toasted
            && let Some(r) = self
                .history
                .rows
                .iter()
                .find(|r| r.state == JobState::Interrupted)
        {
            self.toasted = true;
            self.toast = Some(r.job);
        }
        let len = self.history.rows.len();
        self.history.current = self.history.current.filter(|&c| (c as usize) < len);
    }

    /// Runs command `id` if it's available now.
    fn run(&mut self, id: CommandId, fx: &mut Vec<Effect>) {
        if !command::get(id.0).is_some_and(|c| command::holds(c.when, self)) {
            return;
        }
        match id {
            command::PALETTE => {
                if !self.palette.open {
                    self.set_switcher(false);
                    let mut refs = std::mem::take(&mut self.palette.refs);
                    command::entry_refs(self, &mut refs);
                    self.palette.open(|r| *r = refs);
                    self.rev.bump();
                }
            }
            command::BACK => self.update(Msg::Back, fx),
            command::FORWARD => self.update(Msg::Forward, fx),
            command::REFRESH => self.target(TargetMsg::Refresh, fx),
            command::RAIL => self.prefs(PrefsMsg::ToggleRail, fx),
            command::SWITCH_TARGET => self.set_switcher(true),
            command::CHOOSE_FOLDER => self.target(TargetMsg::ChooseFolder, fx),
            _ => {}
        }
    }

    fn palette(&mut self, msg: PaletteMsg, fx: &mut Vec<Effect>) {
        if !self.palette.open {
            return;
        }
        match msg {
            PaletteMsg::Edit { start, end, insert } => {
                if self.palette.edit(start, end, &insert) {
                    self.rev.bump();
                }
            }
            PaletteMsg::Step(up) => {
                self.palette.step(up);
                self.rev.bump();
            }
            PaletteMsg::Run => {
                let chosen = self
                    .palette
                    .highlighted
                    .and_then(|row| self.palette.at(row));
                self.palette.close();
                self.rev.bump();
                match chosen {
                    Some(EntryRef::Command(id)) => {
                        self.prefs.used(id.0);
                        fx.push(Effect::SavePrefs);
                        self.run(id, fx);
                    }
                    Some(EntryRef::Page(route)) => self.update(Msg::Navigate(route), fx),
                    Some(EntryRef::Target(key)) => self.target(TargetMsg::Pick(key), fx),
                    None => {}
                }
            }
            PaletteMsg::Pick(row) => {
                if self.palette.at(row).is_some() {
                    self.palette.highlighted = Some(row);
                    self.palette(PaletteMsg::Run, fx);
                }
            }
            PaletteMsg::Close => {
                self.palette.close();
                self.rev.bump();
            }
        }
    }

    /// Whether the rail shows icons only: the user's `[≡]`, else full.
    #[must_use]
    pub fn rail_collapsed(&self) -> bool {
        self.prefs.rail_collapsed.unwrap_or(false)
    }

    /// Settings › Appearance and `[≡]`: each change is saved.
    fn prefs(&mut self, msg: PrefsMsg, fx: &mut Vec<Effect>) {
        let before = (
            self.prefs.theme,
            self.prefs.glass,
            self.prefs.rail_collapsed,
        );
        match msg {
            PrefsMsg::Theme(theme) => self.prefs.theme = theme,
            PrefsMsg::Glass(glass) => self.prefs.glass = glass,
            PrefsMsg::ToggleRail => self.prefs.rail_collapsed = Some(!self.rail_collapsed()),
        }
        if before
            != (
                self.prefs.theme,
                self.prefs.glass,
                self.prefs.rail_collapsed,
            )
        {
            self.rev.bump();
            fx.push(Effect::SavePrefs);
        }
    }

    /// Opens or closes the switcher.
    fn set_switcher(&mut self, open: bool) {
        if self.switcher != open {
            self.switcher = open;
            self.rev.bump();
        }
    }

    /// The Preview drawer's message: an `Open` opens it when it's closed; the rest go to it while
    /// it's open.
    #[inline(never)]
    fn preview(&mut self, msg: PreviewMsg, fx: &mut Vec<Effect>) {
        let mut out = Vec::new();
        match (&mut self.preview, msg) {
            (None, PreviewMsg::Open(open)) => {
                let mut vm = PreviewVm::open(*open, &mut out);
                let target = vm.target();
                if self.running.iter().any(|r| r.target == target) {
                    vm.update(PreviewMsg::Busy { target, busy: true }, &mut out);
                }
                self.preview = Some(Box::new(vm));
            }
            (None, _) => return,
            (Some(vm), msg) => vm.update(msg, &mut out),
        }
        self.preview_effects(out, fx);
    }

    /// The plan half of the engine's events, for the drawer; dropped while it's closed (the engine
    /// forgets a plan nobody reviews).
    #[inline(never)]
    fn plan_event(&mut self, event: EngineEvent, fx: &mut Vec<Effect>) {
        let Some(vm) = &mut self.preview else {
            return;
        };
        if let EngineEvent::Started { job, .. } = event {
            self.running.push(Running {
                target: vm.target(),
                job,
                title_key: vm
                    .plan()
                    .map(|p| p.plan.0.op.title_key.as_str().into())
                    .unwrap_or_default(),
            });
        }
        let mut out = Vec::new();
        vm.engine(event, &mut out);
        self.preview_effects(out, fx);
    }

    /// What the drawer asked for: its engine commands go to the bridge, `Close` closes it, and the
    /// rest are the binary's.
    fn preview_effects(&mut self, out: Vec<PreviewEffect>, fx: &mut Vec<Effect>) {
        for effect in out {
            match effect {
                PreviewEffect::Engine(command) => self.command(command, fx),
                PreviewEffect::Close => self.preview = None,
                effect => fx.push(Effect::Preview(effect)),
            }
        }
        self.rev.bump();
    }

    /// The current history row's job, when Activity offers to undo it: the active target's, and
    /// not undone yet. Whether it has anything to undo is the engine's answer.
    #[must_use]
    pub fn undoable(&self) -> Option<JobId> {
        let row = self.history.rows.get(self.history.current? as usize)?;
        (self.history.target.is_some()
            && self.history.target == self.targets.active
            && row.undone_by.is_none())
        .then_some(row.job)
    }

    /// Activity's Undo…: the drawer opens on the undo of the current row's job.
    fn undo_current(&mut self, fx: &mut Vec<Effect>) {
        let (Some(job), Some(active)) = (self.undoable(), self.targets.active_row()) else {
            return;
        };
        let target = active.key;
        let open = Open {
            origin: PreviewOrigin::Undo { job },
            target,
            spec: active.target.clone(),
            op: OpRequest::Undo { job },
            hidden: 0,
        };
        self.preview(PreviewMsg::Open(Box::new(open)), fx);
    }

    /// A job the drawer started ended: its target is busy no more unless another runs there, the
    /// drawer checks its plan again, and the active target's history is read again.
    fn job_ended(&mut self, target: TargetKey, job: JobId, fx: &mut Vec<Effect>) {
        self.running.retain(|r| r.job != job);
        let busy = self.running.iter().any(|r| r.target == target);
        self.preview(PreviewMsg::Busy { target, busy }, fx);
        self.preview(PreviewMsg::TargetJobEnded(target), fx);
        if self.targets.active == Some(target) {
            self.command(EngineCommand::Activate(target), fx);
        }
    }

    fn command(&self, command: EngineCommand, fx: &mut Vec<Effect>) {
        if !self.stopped {
            fx.push(Effect::Engine(command));
        }
    }

    fn target(&mut self, msg: TargetMsg, fx: &mut Vec<Effect>) {
        match msg {
            TargetMsg::Toggle => self.set_switcher(!self.switcher),
            TargetMsg::Close => self.set_switcher(false),
            TargetMsg::Pick(key) => {
                self.set_switcher(false);
                if let Some(key) = self.targets.pick(key) {
                    self.command(EngineCommand::Activate(key), fx);
                    self.preview(PreviewMsg::TargetSwitched(key), fx);
                    self.rev.bump();
                }
            }
            TargetMsg::Refresh => self.command(EngineCommand::Discover, fx),
            TargetMsg::ChooseFolder => {
                self.set_switcher(false);
                fx.push(Effect::PickFolder);
            }
            TargetMsg::Folder(path) => self.command(EngineCommand::AddFolder(path), fx),
        }
    }

    #[inline]
    fn engine(&mut self, event: EngineEvent, fx: &mut Vec<Effect>) {
        match event {
            EngineEvent::Targets { rows, requested } => {
                if let Some(key) = self.targets.listed(rows, requested) {
                    self.command(EngineCommand::Activate(key), fx);
                }
            }
            EngineEvent::Facts(key, facts) => self.targets.facts(key, facts),
            EngineEvent::TargetGone(key) => self.targets.gone(key),
            EngineEvent::NotWindows(spec) => {
                self.targets.not_windows = Some(spec);
                self.targets.rev.bump();
            }
            EngineEvent::History { target, rows } => self.history(target, rows),
            // Jobs start from A6's drawer; 5d draws what the bridge reports.
            EngineEvent::Progress { .. } => {}
            event @ (EngineEvent::Planned { .. }
            | EngineEvent::PlanFailed { .. }
            | EngineEvent::Checked { .. }
            | EngineEvent::Started { .. }
            | EngineEvent::Refused { .. }) => self.plan_event(event, fx),
            EngineEvent::JobEnded { target, job, .. } => self.job_ended(target, job, fx),
            EngineEvent::Stopped => self.stopped = true,
        }
        self.rev.bump();
        if !self.shown && self.targets.state != PillState::Detecting {
            // The pill leaves its skeleton: what U24 waits for, target or not.
            self.shown = true;
            fx.push(Effect::TargetShown);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use dpro_core::target::Target;

    use super::*;
    use crate::engine::TargetRow;

    fn online() -> TargetRow {
        TargetRow {
            key: TargetKey(0),
            target: Target::Online {
                windows_dir: PathBuf::from("C:\\Windows"),
            },
            facts: None,
            readable: true,
        }
    }

    #[test]
    fn history_is_bounded_and_forward_clears_on_a_new_visit() {
        let mut app = App::new(UiState::default(), false);
        let mut fx = Vec::new();
        for n in 0..(HISTORY * 2) {
            let route = if n % 2 == 0 {
                Route::Activity
            } else {
                Route::Overview
            };
            app.update(Msg::Navigate(route), &mut fx);
        }
        let mut backs = 0;
        while app.nav.can_go_back() {
            app.update(Msg::Back, &mut fx);
            backs += 1;
        }
        assert_eq!(backs, HISTORY);
        app.update(Msg::Forward, &mut fx);
        assert!(app.nav.can_go_forward());
        app.update(Msg::Navigate(Route::Settings), &mut fx);
        assert!(!app.nav.can_go_forward());
        assert_eq!(
            fx,
            Vec::<Effect>::new(),
            "navigation needs nothing from the binary"
        );
    }

    #[test]
    fn discovery_activates_the_default_and_reports_the_moment_once() {
        let mut app = App::new(UiState::default(), false);
        let mut fx = Vec::new();
        app.start(&mut fx);
        assert_eq!(fx, [Effect::Engine(EngineCommand::Discover)]);
        fx.clear();
        let targets = EngineEvent::Targets {
            rows: vec![online()],
            requested: None,
        };
        app.update(Msg::Engine(targets.clone()), &mut fx);
        assert_eq!(
            fx,
            [
                Effect::Engine(EngineCommand::Activate(TargetKey(0))),
                Effect::TargetShown
            ]
        );
        fx.clear();
        app.update(Msg::Engine(targets), &mut fx);
        assert_eq!(fx, Vec::<Effect>::new());
    }

    #[test]
    fn a_stopped_bridge_gets_no_commands() {
        let mut app = App::new(UiState::default(), false);
        let mut fx = Vec::new();
        app.update(Msg::Engine(EngineEvent::Stopped), &mut fx);
        fx.clear();
        app.update(Msg::Target(TargetMsg::Refresh), &mut fx);
        assert_eq!(fx, Vec::<Effect>::new());
        assert!(app.stopped);
    }

    #[test]
    fn the_switcher_opens_from_the_pill_and_closes_on_a_pick_or_a_folder() {
        let mut app = App::new(UiState::default(), false);
        let mut fx = Vec::new();
        app.update(
            Msg::Engine(EngineEvent::Targets {
                rows: vec![online()],
                requested: None,
            }),
            &mut fx,
        );
        fx.clear();
        app.update(Msg::Target(TargetMsg::Toggle), &mut fx);
        assert!(app.switcher);
        app.update(Msg::Target(TargetMsg::Toggle), &mut fx);
        assert!(!app.switcher, "the pill closes it again");
        app.update(Msg::Target(TargetMsg::Toggle), &mut fx);
        app.update(Msg::Target(TargetMsg::Pick(TargetKey(0))), &mut fx);
        assert!(!app.switcher);
        assert_eq!(fx, Vec::<Effect>::new(), "the active target, picked again");
        app.update(Msg::Target(TargetMsg::Toggle), &mut fx);
        app.update(Msg::Target(TargetMsg::ChooseFolder), &mut fx);
        assert!(!app.switcher);
        assert_eq!(fx, [Effect::PickFolder]);
        fx.clear();
        app.update(Msg::Target(TargetMsg::Close), &mut fx);
        assert_eq!(fx, Vec::<Effect>::new());
    }

    #[test]
    fn caption_buttons_ask_the_window_and_maximized_moves_the_revision_once() {
        let mut app = App::new(UiState::default(), false);
        let mut fx = Vec::new();
        for cmd in [
            FrameCmd::Minimize,
            FrameCmd::ToggleMaximize,
            FrameCmd::Close,
        ] {
            app.update(Msg::Frame(cmd), &mut fx);
        }
        assert_eq!(
            fx,
            [
                Effect::Frame(FrameCmd::Minimize),
                Effect::Frame(FrameCmd::ToggleMaximize),
                Effect::Frame(FrameCmd::Close),
            ]
        );
        let rev = app.rev;
        app.update(Msg::Maximized(true), &mut fx);
        assert!(app.maximized);
        assert_ne!(app.rev, rev);
        let rev = app.rev;
        app.update(Msg::Maximized(true), &mut fx);
        assert_eq!(app.rev, rev, "no change, no rebuild of the text");
    }

    #[test]
    fn appearance_changes_are_saved_once_and_a_repeat_is_nothing() {
        let mut app = App::new(UiState::default(), false);
        let mut fx = Vec::new();
        app.update(Msg::Prefs(PrefsMsg::Theme(ThemePref::Dark)), &mut fx);
        app.update(Msg::Prefs(PrefsMsg::Theme(ThemePref::Dark)), &mut fx);
        app.update(Msg::Prefs(PrefsMsg::Glass(Glass::Off)), &mut fx);
        assert_eq!(fx, [Effect::SavePrefs, Effect::SavePrefs]);
        assert_eq!(
            (app.prefs.theme, app.prefs.glass),
            (ThemePref::Dark, Glass::Off)
        );
        assert!(!app.rail_collapsed());
        app.update(Msg::Prefs(PrefsMsg::ToggleRail), &mut fx);
        assert!(app.rail_collapsed());
        assert_eq!(app.prefs.rail_collapsed, Some(true));
        app.update(Msg::Prefs(PrefsMsg::ToggleRail), &mut fx);
        assert_eq!(app.prefs.rail_collapsed, Some(false));
    }

    /// TD-0009 A5.4 (slice 5c): Ctrl+K opens the palette on the available commands, the pages
    /// and the targets; typing ranks, Down moves, Enter runs and closes; a command run from it
    /// becomes recent.
    #[test]
    fn the_palette_ranks_moves_runs_and_remembers() {
        use crate::{command::EntryRef, palette::PaletteEntry};
        let mut app = App::new(UiState::default(), false);
        let mut fx = Vec::new();
        app.update(Msg::Palette(PaletteMsg::Run), &mut fx);
        assert!(fx.is_empty() && !app.palette.open, "closed: nothing");
        app.update(Msg::Command(command::PALETTE), &mut fx);
        assert!(app.palette.open && app.palette.needs_entries());
        let label = |r: &EntryRef| match r {
            EntryRef::Command(id) => match *id {
                command::BACK => "Back",
                command::FORWARD => "Forward",
                command::REFRESH => "Refresh",
                command::RAIL => "Show or hide page names",
                command::SWITCH_TARGET => "Switch target",
                command::CHOOSE_FOLDER => "Choose a folder",
                _ => "Open the command palette",
            }
            .to_owned(),
            EntryRef::Page(route) => format!("Go to {route:?}"),
            EntryRef::Target(key) => format!("Switch to {}", key.0),
        };
        let entries = app
            .palette
            .refs
            .iter()
            .map(|r| PaletteEntry::new(&label(r), "", None))
            .collect();
        app.palette.set_entries(entries);
        assert!(!app.palette.needs_entries());
        assert_eq!(
            app.palette.ranked.len(),
            app.palette.refs.len(),
            "an empty query lists all"
        );
        for c in "go to".chars() {
            let at = u32::try_from(app.palette.query.len()).unwrap_or(0);
            let insert = c.to_string();
            app.update(
                Msg::Palette(PaletteMsg::Edit {
                    start: at,
                    end: at,
                    insert,
                }),
                &mut fx,
            );
        }
        assert_eq!(app.palette.query, "go to");
        assert_eq!(
            app.palette.ranked.len(),
            2,
            "Activity and Settings, not the current page"
        );
        app.update(Msg::Palette(PaletteMsg::Step(false)), &mut fx);
        assert_eq!(app.palette.highlighted, Some(1));
        app.update(Msg::Palette(PaletteMsg::Step(false)), &mut fx);
        assert_eq!(app.palette.highlighted, Some(0), "wraps");
        app.update(Msg::Palette(PaletteMsg::Run), &mut fx);
        assert!(!app.palette.open);
        assert_eq!(app.route, Route::Activity);
        assert!(fx.is_empty(), "a page isn't a command: nothing saved");

        // A command run from the palette is recent, and saved.
        app.update(Msg::Command(command::PALETTE), &mut fx);
        let back = app
            .palette
            .refs
            .iter()
            .position(|r| *r == EntryRef::Command(command::BACK))
            .expect("Back, with somewhere to go");
        let entries = app
            .palette
            .refs
            .iter()
            .map(|r| PaletteEntry::new(&label(r), "", None))
            .collect();
        app.palette.set_entries(entries);
        let row = app
            .palette
            .ranked
            .iter()
            .position(|&(e, _)| e as usize == back)
            .expect("ranked");
        app.update(
            Msg::Palette(PaletteMsg::Pick(u32::try_from(row).unwrap_or(0))),
            &mut fx,
        );
        assert_eq!(app.route, Route::Overview);
        assert_eq!(app.prefs.recent, ["nav.back"]);
        assert_eq!(fx, [Effect::SavePrefs]);
    }
}
