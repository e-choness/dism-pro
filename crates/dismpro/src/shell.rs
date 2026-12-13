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
    app::{App, Effect, FrameCmd, History, Msg, PaletteMsg, Route, TargetMsg},
    command::{self, Accel, AccelKey, EntryRef},
    engine::{EngineEvent, JobState, TargetKey, TargetRow},
    palette::{PaletteEntry, PaletteVm},
    picker::{FsLister, ListError, Lister},
    prefs::{Glass, Placement, ThemePref},
    preview::{PreviewEffect, PreviewOrigin, work::PreviewWorker},
    sheet::{PickerMsg, PickerSheet, SheetError},
    targets::{PillState, TargetsVm},
};
use dpro_cli_fmt::{messages::Messages, units::format_utc};
use dpro_core::target::Target;
use dpro_ui::{
    Activity, Cx, Key, KeyCode, KeyEvent, Notice, NoticeKind, Popup, PopupKind, Scheme,
    materials::GlassPref,
    platform::{Model, Waker},
    views::{
        preview as preview_view,
        shell::{
            self as shell_view, ActivityText, PaletteText, Part, PickerText, ShellText, ToastText,
            view,
        },
    },
};
use dpro_win::gui::{
    NcHit, WindowCmd, WindowPlacement,
    file_dialog::{self, Pick, PickMode, Picked},
    probe,
};

use crate::{
    engine::{Bridge, NotSent},
    preview, state,
};

/// The en-US catalog: `ui.ftl`, `shell.ftl`, `preview.ftl` and `cli.ftl` (ops, job states, badges), until A7's
/// pipeline loads Fluent (roadmap 3.4).
pub(crate) fn catalog() -> Messages {
    Messages::parse(concat!(
        include_str!("../../../i18n/en-US/ui.ftl"),
        "\n",
        include_str!("../../../i18n/en-US/shell.ftl"),
        "\n",
        include_str!("../../../i18n/en-US/preview.ftl"),
        "\n",
        // The ops' titles, jobs' states and badges the CLI shares.
        include_str!("../../../i18n/en-US/cli.ftl"),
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
    /// A caption button's command, for the window once the event is done.
    frame_cmd: Option<FrameCmd>,
    /// Choose a folder… was picked: the system dialog is asked for.
    pick_folder: bool,
    /// `ui-picker-folder-title`, the dialog's title.
    pick_title: String,
    /// The active target's folder, kept for `shell-target-gone` once its row is gone.
    last_path: String,
    /// The in-app picker's lister, once the window's waker came.
    lister: Option<FsLister>,
    /// The history revision Activity's rows were formatted for.
    activity_rev: Option<Rev>,
    /// The Preview drawer's work: its Summary's pass, All changes' sorts and filters.
    worker: PreviewWorker,
    /// The open plan's title, kept for `preview-started` once the drawer closed.
    preview_op: String,
    /// Announcements waiting for the window: the text, and whether it's assertive.
    said: Vec<(String, bool)>,
    /// The control to focus once the view is built (the typed confirmation).
    focus: Option<Key>,
    /// Text for the clipboard (the command box's Copy).
    copy: Option<String>,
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
            frame_cmd: None,
            pick_folder: false,
            pick_title: String::new(),
            last_path: String::new(),
            lister: None,
            activity_rev: None,
            worker: PreviewWorker::new(Box::new(|| {})),
            preview_op: String::new(),
            said: Vec::new(),
            focus: None,
            copy: None,
        };
        let labels = preview::labels(&shell.strings);
        shell.worker.set_labels(labels);
        shell.app.start(&mut shell.fx);
        shell.effects();
        shell.refresh_text();
        shell
    }

    /// Carries out the app's effects, and those the drawer's inline work gives rise to.
    fn effects(&mut self) {
        while !self.fx.is_empty() {
            let mut fx = std::mem::take(&mut self.fx);
            for effect in fx.drain(..) {
                self.effect(effect);
            }
            if self.fx.is_empty() {
                // Its capacity is kept.
                self.fx = fx;
            }
        }
    }

    fn effect(&mut self, effect: Effect) {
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
            Effect::Frame(cmd) => self.frame_cmd = Some(cmd),
            Effect::PickFolder => self.pick_folder = true,
            Effect::List(request) => {
                if let Some(lister) = &mut self.lister {
                    lister.start(request);
                }
            }
            Effect::Preview(effect) => self.preview_effect(effect),
        }
    }

    /// The drawer's work, inline or on a thread, its announcements, focus and copies.
    fn preview_effect(&mut self, effect: PreviewEffect) {
        let effect = match self.worker.run(effect) {
            Ok(Some(msg)) => {
                self.app.update(Msg::Preview(msg), &mut self.fx);
                return;
            }
            Ok(None) => return,
            Err(effect) => effect,
        };
        match effect {
            PreviewEffect::Announce(id) => {
                let said = preview::announcement(&self.strings, id, &self.preview_op);
                self.said.push(said);
            }
            PreviewEffect::FocusTyped => self.focus = Some(preview_view::TYPED),
            PreviewEffect::CopyText(text) => self.copy = Some(text),
            // The app carries out Engine and Close; the worker took the rest.
            _ => {}
        }
    }

    /// The palette just opened: each entry's label, detail and keys, and the entries folded for
    /// ranking. Recent commands carry their place in the recent list.
    fn palette_entries(&mut self) {
        let m = &self.strings;
        let app = &self.app;
        let rows = &mut self.text.palette.rows;
        rows.clear();
        let mut entries = Vec::with_capacity(app.palette.refs.len());
        for r in &app.palette.refs {
            let (label, keywords, detail, accel, recent) = match *r {
                EntryRef::Command(id) => {
                    let Some(c) = command::get(id.0) else {
                        continue;
                    };
                    let recent = app.prefs.recent.iter().position(|r| r == id.0);
                    (
                        m.text(c.label),
                        m.text(c.keywords),
                        String::new(),
                        c.accel.map(|a| accel_text(m, a)).unwrap_or_default(),
                        recent.and_then(|p| u8::try_from(p).ok()),
                    )
                }
                EntryRef::Page(route) => {
                    let page = m.text(nav_id(route));
                    let label = m.get("shell-palette-go", &[("page", &page)]);
                    (label, page, String::new(), String::new(), None)
                }
                EntryRef::Target(key) => {
                    let Some(row) = app.targets.rows.iter().find(|row| row.key == key) else {
                        continue;
                    };
                    let kind = m.text(kind_id(row, app.targets.winpe));
                    let path = folder(&row.target);
                    let label = m.get("shell-palette-switch-target", &[("target", &kind)]);
                    (label, path.clone(), path, String::new(), None)
                }
            };
            entries.push(PaletteEntry::new(&label, &keywords, recent));
            rows.push((label, detail, accel));
        }
        self.app.palette.set_entries(entries);
        self.app.rev.bump();
    }

    /// Formats what the view shows, when the app changed.
    fn refresh_text(&mut self) {
        if self.app.palette.needs_entries() {
            self.palette_entries();
        }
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
        picker_text(m, &self.app.sheet, &mut self.text.picker);
        if self.activity_rev != Some(self.app.history.rev) {
            self.activity_rev = Some(self.app.history.rev);
            history_lines(m, &self.app.history, &mut self.text.activity.rows);
            toast_text(m, &self.app, &mut self.text.toast);
            let interrupted = self.app.history.interrupted();
            self.text.activity_button = if interrupted == 0 {
                String::new()
            } else {
                m.get(
                    "shell-activity-button-interrupted",
                    &[("count", &interrupted)],
                )
            };
        }
        let t = &mut self.text;
        t.title = m.text("shell-title");
        t.nav = [
            m.text("shell-nav-overview"),
            m.text("shell-nav-activity"),
            m.text("shell-nav-settings"),
        ];
        let [overview, activity, settings] = &t.nav;
        t.page_title.clone_from(match self.app.route {
            Route::Overview => overview,
            Route::Activity => activity,
            Route::Settings => settings,
        });
        t.rail = m.text("shell-nav-pages");
        t.rail_toggle = m.text(if self.app.rail_collapsed() {
            "shell-rail-show"
        } else {
            "shell-rail-hide"
        });
        fixed_text(m, t);
        t.refresh = m.text("shell-target-refresh");
        t.choose_folder = m.text("shell-target-choose-folder");
        self.pick_title = m.text("ui-picker-folder-title");
        switcher_lines(m, targets, &mut t.switcher);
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
        palette_text(m, &self.app.palette, &mut t.palette);
        self.preview_text();
    }

    /// The drawer's text, while it's open.
    fn preview_text(&mut self) {
        let Some(vm) = self.app.preview.as_deref() else {
            return;
        };
        let m = &self.strings;
        let targets = &self.app.targets;
        let row = targets.rows.iter().find(|r| r.key == vm.target());
        let target = row.map_or_else(String::new, |row| {
            let kind = m.text(kind_id(row, targets.winpe));
            let path = folder(&row.target);
            let args: [(&str, &dyn Display); 2] = [("kind", &kind), ("path", &path)];
            m.get("shell-target-row", &args)
        });
        let offline = row.is_some_and(|r| !matches!(r.target, Target::Online { .. }));
        let undo_op = match vm.origin() {
            PreviewOrigin::Undo { job } => self
                .app
                .history
                .rows
                .iter()
                .find(|r| r.job == job)
                .map(|r| m.text(&format!("op-{}", r.op.replace('.', "-")))),
            PreviewOrigin::Page => None,
        };
        if let Some(op) = preview::op_title(m, vm) {
            self.preview_op = op;
        }
        // The job running on the drawer's target, by its title.
        let busy_job = self
            .app
            .running
            .iter()
            .find(|r| r.target == vm.target())
            .map(|r| m.text(&r.title_key))
            .unwrap_or_default();
        let cx = preview::Context {
            target: &target,
            offline,
            undo_op: undo_op.as_deref(),
            busy_job: &busy_job,
        };
        preview::text(m, vm, cx, &mut self.text.preview);
    }
}

/// The palette's own strings, and its status while nothing matches the query.
fn palette_text(m: &Messages, p: &PaletteVm, pt: &mut PaletteText) {
    pt.name = m.text("ui-palette-name");
    pt.field = m.text("ui-palette-field");
    pt.placeholder = m.text("ui-palette-placeholder");
    pt.results = m.text("ui-palette-results");
    pt.esc = m.text("shell-key-esc");
    pt.hints = [
        m.text("ui-palette-hint-move"),
        m.text("ui-palette-hint-open"),
        m.text("ui-palette-hint-close"),
    ];
    pt.status = if p.open && !p.query.is_empty() && p.ranked.is_empty() {
        m.get("ui-palette-none", &[("query", &p.query)])
    } else {
        String::new()
    };
}

/// The switcher's line for each target: its kind, edition, version and folder once its facts
/// came (`shell-target-item`), else its kind and folder (`shell-target-row`).
fn switcher_lines(m: &Messages, targets: &TargetsVm, out: &mut Vec<(TargetKey, String)>) {
    out.clear();
    for row in &targets.rows {
        let kind = m.text(kind_id(row, targets.winpe));
        let path = folder(&row.target);
        let line = match &row.facts {
            Some(facts) if !facts.edition.is_empty() => {
                let version = version(facts.build);
                let args: [(&str, &dyn Display); 4] = [
                    ("kind", &kind),
                    ("edition", &facts.edition),
                    ("version", &version),
                    ("path", &path),
                ];
                m.get("shell-target-item", &args)
            }
            // Until its facts come (or without an edition): the kind and the folder.
            _ => {
                let args: [(&str, &dyn Display); 2] = [("kind", &kind), ("path", &path)];
                m.get("shell-target-row", &args)
            }
        };
        out.push((row.key, line));
    }
}

/// A page's name.
const fn nav_id(route: Route) -> &'static str {
    match route {
        Route::Overview => "shell-nav-overview",
        Route::Activity => "shell-nav-activity",
        Route::Settings => "shell-nav-settings",
    }
}

/// An accelerator as the palette shows it: "Ctrl+K", "Alt+Left", "F5".
fn accel_text(m: &Messages, a: Accel) -> String {
    let mut parts = Vec::with_capacity(4);
    for (on, id) in [
        (a.ctrl, "shell-key-ctrl"),
        (a.alt, "shell-key-alt"),
        (a.shift, "shell-key-shift"),
    ] {
        if on {
            parts.push(m.text(id));
        }
    }
    parts.push(match a.key {
        AccelKey::Letter(b) => char::from(b).to_string(),
        AccelKey::Left => m.text("shell-key-left"),
        AccelKey::Right => m.text("shell-key-right"),
        AccelKey::F5 => "F5".to_owned(),
    });
    parts.join("+")
}

/// The accelerator `key` is, if it can be one: a letter, Left, Right or F5, with Ctrl, Alt or
/// Shift. Keys with the Windows key are the system's.
fn accel_of(key: KeyEvent) -> Option<Accel> {
    if key.mods.win {
        return None;
    }
    let k = match key.key {
        KeyCode::Left => AccelKey::Left,
        KeyCode::Right => AccelKey::Right,
        KeyCode::Other(0x74) => AccelKey::F5,
        KeyCode::Other(vk @ 0x41..=0x5A) => AccelKey::Letter(u8::try_from(vk).ok()?),
        _ => return None,
    };
    Some(Accel {
        ctrl: key.mods.ctrl,
        alt: key.mods.alt,
        shift: key.mods.shift,
        key: k,
    })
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

/// The folder dialog's answer: a folder to look in, nothing (cancelled), or the in-app picker
/// where there's no dialog (`WinPE`) or it failed (A3.8).
fn folder_picked(picked: Picked) -> Msg {
    match picked {
        Ok(Some(path)) => Msg::Target(TargetMsg::Folder(path.to_string_lossy().into_owned())),
        Ok(None) => Msg::Target(TargetMsg::Close),
        Err(_) => Msg::Picker(PickerMsg::Open(file_dialog::drives())),
    }
}

/// The strings that don't depend on the app's state: Activity's, Settings', the caption buttons'
/// and the search box's.
fn fixed_text(m: &Messages, t: &mut ShellText) {
    t.activity_empty = m.text("shell-activity-empty");
    activity_text(m, &mut t.activity);
    t.appearance = m.text("shell-settings-appearance");
    t.theme = m.text("shell-settings-theme");
    t.themes = [
        m.text("shell-settings-theme-system"),
        m.text("shell-settings-theme-light"),
        m.text("shell-settings-theme-dark"),
    ];
    t.glass = m.text("shell-settings-glass");
    t.title_bar_region = m.text("shell-landmark-title-bar");
    t.caption = [
        m.text("shell-caption-minimize"),
        m.text("shell-caption-maximize"),
        m.text("shell-caption-restore"),
        m.text("shell-caption-close"),
    ];
    t.search = m.text("shell-search-placeholder");
    t.search_keys = command::get(command::PALETTE.0)
        .and_then(|c| c.accel)
        .map(|a| accel_text(m, a))
        .unwrap_or_default();
}

/// The interrupted job's toast, if it shows: its op's title and `shell-interrupted-toast`.
fn toast_text(m: &Messages, app: &App, t: &mut ToastText) {
    let Some(row) = app
        .toast
        .and_then(|job| app.history.rows.iter().find(|r| r.job == job))
    else {
        return;
    };
    t.region = m.text("ui-toast-region");
    t.title = m.text(&format!("op-{}", row.op.replace('.', "-")));
    t.line = m.get("shell-interrupted-toast", &[("job", &t.title)]);
    t.view = m.text("ui-toast-view");
    t.dismiss = m.text("ui-toast-dismiss");
}

/// Activity's own strings.
fn activity_text(m: &Messages, a: &mut ActivityText) {
    a.intro = m.text("shell-activity-intro");
    a.history = m.text("shell-history-title");
    a.empty = m.text("shell-history-empty");
    a.unreadable = m.text("shell-history-unreadable");
    a.undo = m.text("shell-history-undo");
    a.columns = [
        m.text("shell-history-col-job"),
        m.text("shell-history-col-state"),
    ];
}

/// Each history row's title (its op's `op-*`), its time and changes, and its state's word.
fn history_lines(m: &Messages, history: &History, out: &mut Vec<[String; 3]>) {
    out.clear();
    for row in &history.rows {
        let title = m.text(&format!("op-{}", row.op.replace('.', "-")));
        let when = format_utc(row.created, m);
        let args: [(&str, &dyn Display); 2] = [("when", &when), ("changes", &row.applied)];
        let meta = m.get("shell-history-meta", &args);
        let state = match row.state {
            _ if row.undone_by.is_some() => m.text("shell-history-undone"),
            JobState::Completed => m.text("job-status-completed"),
            JobState::Cancelled => m.text("job-status-cancelled"),
            JobState::Aborted => m.text("job-status-aborted"),
            JobState::Interrupted => m.text("ui-badge-partial"),
        };
        out.push([title, meta, state]);
    }
}

/// The in-app picker's strings, its error's and its drives' lines.
fn picker_text(m: &Messages, sheet: &PickerSheet, t: &mut PickerText) {
    t.title = m.text("ui-picker-folder-title");
    t.close = m.text("ui-drawer-close");
    t.cancel = m.text("ui-drawer-cancel");
    t.path = m.text("ui-picker-path");
    t.up = m.text("ui-picker-up");
    t.drives = m.text("ui-picker-drives");
    t.select = m.text("ui-picker-select-folder");
    t.region = m.text("shell-landmark-sheet");
    t.loading = m.text("ui-loading");
    t.empty = m.text("ui-picker-empty-folders");
    t.details = m.text("ui-error-details");
    t.copy = m.text("ui-error-copy");
    t.columns = [
        m.text("ui-picker-name-column"),
        m.text("ui-picker-modified-column"),
    ];
    t.error = match sheet.error() {
        None => String::new(),
        Some(e) => {
            let id = match e {
                SheetError::Refused => "ui-picker-refused",
                SheetError::Listing(ListError::NotFound) => "ui-picker-not-found",
                SheetError::Listing(ListError::NotFolder) => "ui-picker-not-folder",
                SheetError::Listing(ListError::Denied) => "ui-picker-denied",
                SheetError::Listing(ListError::Failed(_)) => "ui-picker-failed",
            };
            let path = sheet.folder.path();
            m.get(id, &[("path", &path as &dyn Display)])
        }
    };
    t.drive_lines.clear();
    t.drive_lines.extend(
        sheet
            .drives
            .iter()
            .map(|d| dpro_app::display::display_text(&d.to_string_lossy()).into_owned()),
    );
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
        let for_lister = waker.clone();
        let for_work = waker.clone();
        self.worker = PreviewWorker::new(Box::new(move || {
            for_work.wake();
        }));
        self.worker.set_labels(preview::labels(&self.strings));
        self.lister = Some(FsLister::new(Box::new(move || {
            for_lister.wake();
        })));
        self.bridge.outbox.attach(move || waker.wake());
    }

    /// Drains the bridge's events into the app. Never asks for the clock again: a wake comes
    /// when there's something to drain (U6).
    fn wake(&mut self, _now_ms: u64) -> Option<u64> {
        self.bridge.outbox.drain(&mut self.events);
        for event in self.events.drain(..) {
            self.app.update(Msg::Engine(event), &mut self.fx);
        }
        while let Some(batch) = self.lister.as_mut().and_then(Lister::poll) {
            self.app
                .update(Msg::Picker(PickerMsg::Listed(batch)), &mut self.fx);
        }
        while let Some(msg) = self.worker.poll() {
            self.app.update(Msg::Preview(msg), &mut self.fx);
        }
        self.effects();
        self.refresh_text();
        None
    }

    /// The drawer's announcements, as A6.4 says each: polite, or assertive for a refusal.
    fn notices(&mut self, mut f: impl FnMut(Notice<'_>)) {
        for (text, important) in self.said.drain(..) {
            f(Notice {
                text: &text,
                kind: NoticeKind::Other,
                important,
                replace: true,
                activity: Activity::Review,
            });
        }
    }

    fn activated(&mut self) {
        self.update(Msg::Activated);
    }

    fn focus_request(&mut self) -> Option<Key> {
        self.focus.take()
    }

    fn copy_request(&mut self) -> Option<String> {
        self.copy.take()
    }

    /// The command box's Copy: `preview-cli-copied`, or `ui-copy-failed` while another app holds
    /// the clipboard.
    fn copied(&mut self, ok: bool) {
        let id = if ok {
            "preview-cli-copied"
        } else {
            "ui-copy-failed"
        };
        let said = preview::announcement(&self.strings, id, &self.preview_op);
        self.said.push(said);
    }

    /// The palette, the picker's drive list, or the switcher under the pill.
    fn popup(&self) -> Option<Popup<Msg>> {
        if self.app.sheet.open {
            self.app.sheet.drives_open.then_some(Popup {
                kind: PopupKind::Menu,
                on_close: Msg::Picker(PickerMsg::Drives),
            })
        } else if self.app.palette.open {
            Some(Popup {
                kind: PopupKind::Palette,
                on_close: Msg::Palette(PaletteMsg::Close),
            })
        } else {
            self.app.switcher.then_some(Popup {
                kind: PopupKind::Menu,
                on_close: Msg::Target(TargetMsg::Close),
            })
        }
    }

    fn popup_view(&self, cx: &mut Cx<'_, Msg>) {
        if self.app.sheet.open {
            shell_view::drive_list(&self.app, &self.text, cx);
        } else if self.app.palette.open {
            shell_view::palette(&self.app, &self.text, cx);
        } else {
            shell_view::switcher(&self.app, &self.text, cx);
        }
    }

    /// The registry's accelerators (Ctrl+K, Alt+Left and Alt+Right, F5), while available.
    fn accelerator(&self, key: KeyEvent) -> Option<Msg> {
        command::for_accel(&self.app, accel_of(key)?).map(Msg::Command)
    }

    /// The mouse's back and forward buttons: Back and Forward, while there's somewhere to go.
    fn history(&self, back: bool) -> Option<Msg> {
        let id = if back {
            command::BACK
        } else {
            command::FORWARD
        };
        command::get(id.0)
            .filter(|c| command::holds(c.when, &self.app))
            .map(|_| Msg::Command(id))
    }

    fn frame_part(&self, key: Key) -> Option<NcHit> {
        shell_view::part(key).map(|part| match part {
            Part::Caption => NcHit::Caption,
            Part::Minimize => NcHit::Minimize,
            Part::Maximize => NcHit::Maximize,
            Part::Close => NcHit::Close,
        })
    }

    fn window_cmd(&mut self) -> Option<WindowCmd> {
        self.frame_cmd.take().map(|cmd| match cmd {
            FrameCmd::Minimize => WindowCmd::Minimize,
            FrameCmd::ToggleMaximize => WindowCmd::ToggleMaximize,
            FrameCmd::Close => WindowCmd::Close,
        })
    }

    fn maximized(&mut self, on: bool) {
        self.update(Msg::Maximized(on));
    }

    /// A disk, a VHD or media came or went: discovery runs again, keeping the targets' keys.
    fn volumes_changed(&mut self) {
        self.update(Msg::Target(TargetMsg::Refresh));
    }

    /// The window closes: its placement is saved, so it opens there next time.
    fn closing(&mut self, p: WindowPlacement) {
        let placement = Placement {
            normal: p.normal,
            maximized: p.maximized,
            dpi: p.dpi,
        };
        if self.app.prefs.placement != Some(placement) {
            self.app.prefs.placement = Some(placement);
            state::save(&self.app.prefs).ok();
        }
    }

    /// The interrupted job's toast, until it's dismissed.
    fn toast(&self) -> bool {
        self.app.toast.is_some()
    }

    fn toast_view(&self, cx: &mut Cx<'_, Msg>) {
        shell_view::toast(&self.app, &self.text, cx);
    }

    /// Settings › Appearance's theme.
    fn scheme(&self) -> Option<Scheme> {
        match self.app.prefs.theme {
            ThemePref::System => None,
            ThemePref::Light => Some(Scheme::Light),
            ThemePref::Dark => Some(Scheme::Dark),
        }
    }

    /// Settings › Appearance's glass.
    fn glass(&self) -> Option<GlassPref> {
        Some(match self.app.prefs.glass {
            Glass::Auto => GlassPref::Auto,
            Glass::Off => GlassPref::Off,
        })
    }

    /// Choose a folder…'s system dialog. Without one (`WinPE`) its answer opens the in-app picker
    /// ([`folder_picked`]).
    fn picks(&mut self, mut f: impl FnMut(&Pick<'_>, fn(Picked) -> Msg)) {
        if std::mem::take(&mut self.pick_folder) {
            let pick = Pick {
                mode: PickMode::Folder,
                title: &self.pick_title,
                start: None,
            };
            f(&pick, folder_picked);
        }
    }

    /// No job runs before slice 5d, so the window closes at once: the preferences are saved and
    /// the bridge stopped first.
    fn close_requested(&mut self) -> bool {
        state::save(&self.app.prefs).ok();
        self.bridge.shutdown();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// TD-0009 A5.9: every command's label and keywords, every page's name and every key's name the
    /// palette shows are in the catalog the binary builds in (a missing ID shows as the ID).
    #[test]
    fn the_catalog_has_every_string_the_shell_asks_for() {
        let m = catalog();
        let mut ids: Vec<&str> = command::REGISTRY
            .iter()
            .flat_map(|c| [c.label, c.keywords])
            .collect();
        ids.extend(command::PAGES.iter().map(|&r| nav_id(r)));
        ids.extend([
            "shell-key-ctrl",
            "shell-key-alt",
            "shell-key-shift",
            "shell-key-left",
            "shell-key-right",
            "shell-search-placeholder",
            "shell-history-meta",
            "shell-interrupted-toast",
            "shell-activity-button-interrupted",
            "shell-landmark-sheet",
            "op-features-enable",
            "job-status-completed",
            "ui-badge-partial",
            "fmt-utc",
        ]);
        for id in ids {
            assert_ne!(m.text(id), id, "{id} is in the catalog");
        }
    }
}
