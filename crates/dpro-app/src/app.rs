//! The shell's view-model (TD-0009 §5.1, A5.5): routes and their history, the targets, the
//! preferences, and the messages and effects between them. Pure: `update` returns effects, and
//! the binary carries them out (the bridge's commands, the state file's save, the probe).
//!
//! Slice 5a has the plumbing: routes, targets and preferences. The palette, Activity, popups and
//! the drawer join in 5b to 5d.

use crate::{
    Rev,
    engine::{EngineCommand, EngineEvent, TargetKey},
    prefs::{Glass, ThemePref, UiState},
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
            Msg::Frame(cmd) => fx.push(Effect::Frame(cmd)),
            Msg::Maximized(on) => {
                if on != self.maximized {
                    self.maximized = on;
                    self.rev.bump();
                }
            }
            Msg::Prefs(msg) => self.prefs(msg, fx),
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
}
