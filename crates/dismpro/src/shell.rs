//! The window's model (TD-0009 A5.5): [`App`] behind `dpro-ui`'s [`Model`], with the bridge, the
//! catalog and the strings the view shows.
//!
//! Engine events reach the app on the UI thread: the bridge's outbox wakes the window, the host
//! asks the model's clock ([`Model::wake`]), and the model drains everything at once into
//! [`App::update`]. The app's effects are carried out here: commands to the bridge, the state
//! file's save, the target probe's mark.

use std::fmt::Display;

use dpro_app::{
    Rev,
    app::{App, Effect, Msg},
    engine::{EngineEvent, TargetRow},
    targets::PillState,
};
use dpro_cli_fmt::messages::Messages;
use dpro_core::target::Target;
use dpro_ui::{
    Cx,
    platform::{Model, Waker},
    views::shell::{ShellText, view},
};
use dpro_win::gui::probe;

use crate::{
    engine::{Bridge, NotSent},
    state,
};

/// The en-US catalog: `ui.ftl` and `shell.ftl`, until A7's pipeline loads Fluent (roadmap 3.4).
pub(crate) fn catalog() -> Messages {
    Messages::parse(concat!(
        include_str!("../../../i18n/en-US/ui.ftl"),
        "\n",
        include_str!("../../../i18n/en-US/shell.ftl"),
    ))
}

/// The shell's model.
pub(crate) struct Shell {
    app: App,
    bridge: Bridge,
    strings: Messages,
    text: ShellText,
    /// The app's revision the text was made for.
    text_rev: Option<Rev>,
    fx: Vec<Effect>,
    events: Vec<EngineEvent>,
    /// The last command didn't fit the queue (`shell-engine-busy`).
    busy: bool,
    /// The active target's folder, kept for `shell-target-gone` once its row is gone.
    last_path: String,
}

impl Shell {
    /// The model at startup: discovery is asked for at once.
    pub(crate) fn new(app: App, bridge: Bridge, strings: Messages) -> Self {
        let mut shell = Self {
            app,
            bridge,
            strings,
            text: ShellText::default(),
            text_rev: None,
            fx: Vec::with_capacity(4),
            events: Vec::with_capacity(16),
            busy: false,
            last_path: String::new(),
        };
        shell.app.start(&mut shell.fx);
        shell.effects();
        shell.refresh_text();
        shell
    }

    fn effects(&mut self) {
        for effect in self.fx.drain(..) {
            match effect {
                Effect::Engine(command) => match self.bridge.send(command) {
                    Ok(()) => self.busy = false,
                    Err(NotSent::Busy) => self.busy = true,
                    Err(NotSent::Stopped) => self.app.stopped = true,
                },
                // A folder that isn't admin-only is left alone: the preferences aren't kept.
                Effect::SavePrefs => {
                    state::save(&self.app.prefs).ok();
                }
                Effect::TargetShown => probe::target_shown(),
            }
        }
    }

    /// Formats what the view shows, when the app changed.
    fn refresh_text(&mut self) {
        if self.text_rev == Some(self.app.rev) {
            return;
        }
        self.text_rev = Some(self.app.rev);
        let m = &self.strings;
        let targets = &self.app.targets;
        let active = targets.active_row();
        if let Some(row) = active {
            self.last_path = folder(&row.target);
        }
        let t = &mut self.text;
        t.title = m.text("shell-title");
        t.page_title = m.text("shell-nav-overview");
        t.pill_detail.clear();
        t.facts.clear();
        match (targets.state, active) {
            (PillState::Active, Some(row)) => {
                t.pill = m.text(kind_id(row, targets.winpe));
                if let Some(facts) = &row.facts {
                    let version = version(facts.build);
                    let edition = if facts.edition.is_empty() {
                        m.text("shell-fact-unknown")
                    } else {
                        facts.edition.to_string()
                    };
                    let args: [(&str, &dyn Display); 3] = [
                        ("edition", &edition),
                        ("version", &version),
                        ("path", &self.last_path),
                    ];
                    t.pill_detail = m.get("shell-target-detail", &args);
                    t.facts.push((m.text("shell-fact-edition"), edition));
                    t.facts.push((m.text("shell-fact-version"), version));
                }
                t.facts
                    .push((m.text("shell-fact-folder"), self.last_path.clone()));
            }
            (PillState::Gone, _) => {
                t.pill = m.get("shell-target-gone", &[("path", &self.last_path)]);
            }
            (PillState::None, _) => t.pill = m.text("shell-target-none"),
            (PillState::Detecting | PillState::Active, _) => {
                t.pill = m.text("ui-target-detecting");
            }
        }
        t.info = if let Some(spec) = &targets.not_windows {
            m.get("shell-target-arg-invalid", &[("spec", spec)])
        } else if self.app.stopped {
            m.text("shell-engine-stopped")
        } else if self.busy {
            m.text("shell-engine-busy")
        } else {
            String::new()
        };
    }
}

/// The kind's message: in `WinPE` the running system is `shell-target-winpe`.
fn kind_id(row: &TargetRow, winpe: bool) -> &'static str {
    match row.target {
        Target::Online { .. } if winpe => "shell-target-winpe",
        Target::Online { .. } => "shell-target-online",
        Target::OfflineInstall { .. } => "shell-target-offline",
        Target::MountedImage { .. } => "shell-target-image",
    }
}

/// The target's Windows folder, as the pill and Overview show it.
fn folder(target: &Target) -> String {
    let path = match target {
        Target::Online { windows_dir } => windows_dir.clone(),
        Target::OfflineInstall { root, windows_dir } => root.join(windows_dir),
        Target::MountedImage { mount_dir, .. } => mount_dir.join("Windows"),
    };
    dpro_app::display::display_text(&path.to_string_lossy()).into_owned()
}

/// `10.0.26100.2033`.
fn version(build: dpro_core::plan::OsBuild) -> String {
    format!(
        "{}.{}.{}.{}",
        build.major, build.minor, build.build, build.revision
    )
}

impl Model for Shell {
    type Msg = Msg;

    fn view(&self, cx: &mut Cx<'_, Msg>) {
        view(&self.app, &self.text, cx);
    }

    fn update(&mut self, msg: Msg) {
        self.app.update(msg, &mut self.fx);
        self.effects();
        self.refresh_text();
    }

    /// The bridge's events wake the window from now on; one wake goes out at once for what
    /// arrived before the window existed.
    fn attach(&mut self, waker: Waker) {
        self.bridge.outbox.attach(move || waker.wake());
    }

    /// Drains the bridge's events into the app. Never asks for the clock again: a wake comes
    /// when there's something to drain (U6).
    fn wake(&mut self, _now_ms: u64) -> Option<u64> {
        self.bridge.outbox.drain(&mut self.events);
        for event in self.events.drain(..) {
            self.app.update(Msg::Engine(event), &mut self.fx);
        }
        self.effects();
        self.refresh_text();
        None
    }

    /// No job runs before slice 5d, so the window closes at once: the preferences are saved and
    /// the bridge stopped first.
    fn close_requested(&mut self) -> bool {
        state::save(&self.app.prefs).ok();
        self.bridge.shutdown();
        true
    }
}
