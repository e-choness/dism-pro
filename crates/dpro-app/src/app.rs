//! The shell's view-model (TD-0009 §5.1, A5.5): routes and their history, the targets, the
//! preferences, and the messages and effects between them. Pure: `update` returns effects, and
//! the binary carries them out (the bridge's commands, the state file's save, the probe).
//!
//! Slice 5a has the plumbing: routes, targets and preferences. The palette, Activity, popups and
//! the drawer join in 5b to 5d.

use crate::{
    Rev,
    engine::{EngineCommand, EngineEvent, TargetKey},
    prefs::UiState,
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
}

/// The target switcher's messages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TargetMsg {
    /// A target picked in the switcher or the palette.
    Pick(TargetKey),
    /// "Refresh list", or a volume came or went (`WM_DEVICECHANGE`).
    Refresh,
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
}

/// The shell's state.
#[derive(Debug)]
pub struct App {
    pub route: Route,
    pub nav: Nav,
    pub targets: TargetsVm,
    pub prefs: UiState,
    /// The bridge stopped (it caught a panic): commands are refused (`shell-engine-stopped`).
    pub stopped: bool,
    /// The target probe's moment was reported.
    shown: bool,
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
            rev: Rev::default(),
        }
    }

    /// The commands the app sends at startup: discovery.
    pub fn start(&self, fx: &mut Vec<Effect>) {
        fx.push(Effect::Engine(EngineCommand::Discover));
    }

    /// Handles `msg`, pushing what it needs done into `fx`.
    pub fn update(&mut self, msg: Msg, fx: &mut Vec<Effect>) {
        match msg {
            Msg::Navigate(route) => {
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
        }
    }

    fn command(&self, command: EngineCommand, fx: &mut Vec<Effect>) {
        if !self.stopped {
            fx.push(Effect::Engine(command));
        }
    }

    fn target(&mut self, msg: TargetMsg, fx: &mut Vec<Effect>) {
        match msg {
            TargetMsg::Pick(key) => {
                if let Some(key) = self.targets.pick(key) {
                    self.command(EngineCommand::Activate(key), fx);
                    self.rev.bump();
                }
            }
            TargetMsg::Refresh => self.command(EngineCommand::Discover, fx),
            TargetMsg::Folder(path) => self.command(EngineCommand::AddFolder(path), fx),
        }
    }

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
            // Jobs arrive in slice 5d.
            EngineEvent::Progress { .. } => {}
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
}
