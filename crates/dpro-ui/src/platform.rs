//! The Win32 platform (TD-0009 §5.1): a [`Ui`] hosted in a `dpro_win::gui::Window`.
//!
//! `dpro-win` owns the window, its loop and its presenters, and knows nothing of the toolkit;
//! [`Host`] adapts one to the other. Each event goes through the frame pipeline (§5.2): input is
//! dispatched and its messages update the [`Model`], the view is rebuilt and laid out, and the
//! damage is handed to the window. On `WM_PAINT` the damage is painted into the window's canvas,
//! which the window then presents. While an animation runs the window ticks the clock every frame;
//! once they all end it stops, so a settled window wakes for nothing (U6).
//!
//! [`DirectWrite`] is the [`TextSystem`] over `dpro_win`'s DirectWrite text.
//!
//! **Presenter** (TD-0009 §5.2). [`run`] decides what the window may compose with:
//! nothing in `WinPE` or before Windows 11 22H2 (no system backdrop), any device for
//! `--materials glass`, else a hardware one. The window reports which it got, and again if a lost
//! device changes it.
//!
//! **Environment.** The window reports Windows' settings at creation and on every change. The
//! host turns them, and the presenter, into the theme (high contrast's system colors, else dark or
//! light, as glass or solid), the motion (*Animation effects* off is reduced motion), the
//! [`Materials`] and the window's backdrop (Mica under glass). A new theme repaints the whole
//! window once; any other change repaints nothing.
//!
//! **Text input.** Typed characters go to the focused field. A copy, cut or paste a field asks
//! for is done with the clipboard's text right after the input. The caret blinks on the window's
//! one-shot wake, set again after every event for when it's next due, and cancelled once it rests
//! (U6). It follows Windows' blink rate and width, and shows only while the window has keyboard
//! focus. Over a field the pointer is an I-beam.
//!
//! **Popups** (TD-0009 A1, `popups.rs`). The model's menu or dropdown list, and the toolkit's
//! tooltip, each show in a popup window of the main one, with a [`Ui`] of its own. So do slice
//! 6c's palette, dialog and toast. Every surface's events reach this one handler, marked with the
//! surface they're for.
//!
//! **Picking a path** (TD-0009 A3.5 (12), slice 6e). The model asks for the system's file dialog
//! through [`Model::picks`], after the event's update; the window shows it once the event is
//! done, never inside [`Ui::dispatch`], and the answer comes back as the message the model named.
//! Where there's no system dialog the answer is [`file_dialog::PickError::Unavailable`] (the
//! window remembers it for the session), and the model opens the in-app picker
//! ([`Cx::path_picker`]). A5's `Effect::Pick` replaces the hook.
//!
//! **Waking** (§5.3). The model gets the window's [`Waker`] once ([`Model::attach`]), for work it
//! runs off the UI thread (the in-app picker's listing): a wake sends the window
//! [`Event::Wake`], and the model polls in [`Model::wake`].

mod popups;

use std::time::Instant;

use dpro_win::gui::{
    self, Backdrop, Compose, Event, Frame, Handler, PointPx, Presenter, Realize, Realized, SizePx,
    Surface, Window, WindowCx, WindowOptions, text,
};
pub use dpro_win::gui::{Waker, file_dialog};

use crate::{Activity, Notice, NoticeKind};
use crate::{
    Bytes, Canvas, Caret, CaretStop, ClipboardRequest, Color, Cursor, Cx, Formats, GlyphSink, Icon,
    Input, Key, KeyCode, KeyEvent, MAX_FIELD_LEN, Mods, Motion, NodeId, Point, Popup, PopupKind,
    Rect, Scheme, Size, SizeUnits, SysColors, TextMetrics, TextStyle, TextSystem, Theme, Ui,
    UnixMillis, format_size,
    materials::{
        Environment, GLASS_BUILD, GlassPref, Materials, PresenterKind, SolidReason, materials,
    },
};

/// Text measured and drawn with DirectWrite.
#[derive(Debug)]
pub struct DirectWrite(text::Text);

impl DirectWrite {
    /// # Errors
    /// DirectWrite or its system font collection is unavailable.
    pub fn new() -> Result<Self, dpro_win::Error> {
        text::Text::new().map(Self)
    }
}

impl TextSystem for DirectWrite {
    fn measure(&mut self, text: &str, style: &TextStyle, max_width: f32) -> TextMetrics {
        let m = self.0.measure(text, &text_style(*style), max_width);
        TextMetrics {
            width: m.width,
            height: m.height,
            lines: m.lines,
            trimmed: m.trimmed,
        }
    }

    fn draw(
        &mut self,
        text: &str,
        style: &TextStyle,
        rect: Rect,
        scale: f32,
        sink: &mut dyn GlyphSink,
    ) {
        self.0.draw(
            text,
            &text_style(*style),
            rect_f(rect),
            scale,
            &mut Masks(sink),
        );
    }

    fn icon(&mut self, icon: Icon, rect: Rect, scale: f32, sink: &mut dyn GlyphSink) {
        self.0
            .icon(icon.codepoint(), rect_f(rect), scale, &mut Masks(sink));
    }

    fn caret_stops(&mut self, text: &str, style: &TextStyle, out: &mut Vec<CaretStop>) {
        out.clear();
        self.0.caret_stops(text, &text_style(*style), |index, x| {
            out.push(CaretStop { index, x });
        });
    }
}

/// The painter's sink, as the one `dpro_win`'s text draws into.
struct Masks<'a>(&'a mut dyn GlyphSink);

impl text::Sink for Masks<'_> {
    fn mask(&mut self, x: i32, y: i32, width: u32, coverage: &[u8]) {
        self.0.mask(x, y, width, coverage);
    }
}

fn text_style(s: TextStyle) -> text::Style {
    text::Style {
        size: s.size,
        weight: s.weight,
        mono: s.mono,
        wrap: s.wrap,
    }
}

fn rect_f(r: Rect) -> text::RectF {
    text::RectF {
        x: r.x,
        y: r.y,
        w: r.w,
        h: r.h,
    }
}

/// A view-model and its view: what a [`Host`] shows.
pub trait Model {
    type Msg: Clone;

    /// Describes the page; called after every change.
    fn view(&self, cx: &mut Cx<'_, Self::Msg>);

    /// Handles a message from the view.
    fn update(&mut self, msg: Self::Msg);

    /// The menu or dropdown list the model has open (TD-0009 A1.5), if any. After every event
    /// the host opens, moves or hides its window to match.
    fn popup(&self) -> Option<Popup<Self::Msg>> {
        None
    }

    /// What the open [`popup`](Self::popup) shows: one [`Element::menu`](crate::Element::menu)
    /// or [`Element::options`](crate::Element::options), with its items.
    fn popup_view(&self, _cx: &mut Cx<'_, Self::Msg>) {}

    /// The message that opens the context menu of the node keyed `key`, which a context request
    /// (Shift+F10, the Menu key, a right-click) found: it's marked
    /// [`context`](crate::Element::context), focused, and picked if it's selectable. `None` if
    /// it has no menu.
    fn context_menu(&self, _key: Key) -> Option<Self::Msg> {
        None
    }

    /// The size units' labels, from the app's catalog (TD-0009 A2.5): a table's sizes read
    /// with them. By default, the number alone.
    fn size_units(&self) -> SizeUnits {
        SizeUnits::default()
    }

    // Slice 6c (TD-0009 A3.5 addition 13).

    /// Whether the model's toast shows. After every event the host shows, rebuilds or hides the
    /// toast window, at the owner's bottom end, to match; it never takes activation.
    fn toast(&self) -> bool {
        false
    }

    /// What the [`toast`](Self::toast) window shows: one [`Cx::toast`].
    fn toast_view(&self, _cx: &mut Cx<'_, Self::Msg>) {}

    /// The message a key pressed in the main window sends that no part of the page used: the
    /// app's accelerators (Ctrl+K opens the palette). `None` if it's none.
    fn accelerator(&self, _key: KeyEvent) -> Option<Self::Msg> {
        None
    }

    /// The message the mouse's back button (`back`) or forward button sends, or a keyboard's
    /// browser keys: Back and Forward through the pages. `None` if it's none.
    fn history(&self, _back: bool) -> Option<Self::Msg> {
        None
    }

    // Slice 7b (TD-0009 A4.5).

    /// The model's clock (TD-0009 A4.5): after every event, before the view is built, at
    /// `now_ms` on the window's monotonic clock. Work that follows time runs here, such as a
    /// simulated job's progress. Returns how long until it wants the clock again; by default,
    /// never, so a settled window wakes for nothing (U6).
    fn wake(&mut self, _now_ms: u64) -> Option<u64> {
        None
    }

    /// Hands the model's waiting notices to `f` (TD-0009 A4.4's announcements, their text
    /// resolved from the catalog), after every event; the host queues them with [`Ui::notify`].
    fn notices(&mut self, _f: impl FnMut(Notice<'_>)) {}

    /// The window was activated again (the user came back to it): A6's drawer checks its plan
    /// early.
    fn activated(&mut self) {}

    /// Text the model asks to put on the clipboard (A6's command box), taken after every event;
    /// [`copied`](Self::copied) says whether it went.
    fn copy_request(&mut self) -> Option<String> {
        None
    }

    /// Whether the text [`copy_request`](Self::copy_request) gave is on the clipboard: `false`
    /// when another app holds it.
    fn copied(&mut self, _ok: bool) {}

    /// The control the model asks to focus, taken after every event once the view is built: the
    /// first node keyed so, if it takes focus (A6's typed confirmation, once the user chose it).
    fn focus_request(&mut self) -> Option<Key> {
        None
    }

    // Slice 6e (TD-0009 A3.5 (12), §5.3).

    /// The window's [`Waker`], once, before the first frame: work the model runs on another
    /// thread wakes the window with it, and the model takes its results in [`wake`](Self::wake).
    fn attach(&mut self, _waker: Waker) {}

    /// Hands the pick the model asks for, if any, to `f`: what the system dialog picks, and the
    /// message its answer comes back as. After every event, once the view is built; the model
    /// forgets the request once handed. The host takes it unless an answer is still to come, and
    /// the window shows the dialog once the event is done.
    fn picks(
        &mut self,
        _f: impl FnMut(&file_dialog::Pick<'_>, fn(file_dialog::Picked) -> Self::Msg),
    ) {
    }

    // Roadmap 3.2 (TD-0009 A5.5).

    /// The user asked to close the window (Close, Alt+F4, the taskbar). `true` closes it now;
    /// `false` keeps it open, and the model shows why (A5: the close-while-running dialog). By
    /// default, it closes.
    fn close_requested(&mut self) -> bool {
        true
    }

    /// The window is closing, at `placement`: the model may save it, to open there next time
    /// ([`WindowOptions::placement`](gui::WindowOptions::placement), TD-0009 A5.5).
    fn closing(&mut self, _placement: gui::WindowPlacement) {}

    /// What the node keyed `key` is in a custom title bar ([`WindowOptions::custom_frame`]): the
    /// drag area, or a caption button. Asked on every `WM_NCHITTEST`, from the deepest node under
    /// the point up to the first interactive one; `None` for most keys. By default, none, and
    /// the whole window is the page's.
    fn frame_part(&self, _key: Key) -> Option<gui::NcHit> {
        None
    }

    /// Takes the frame command the model asks for, if any (a caption button's, by click, key or
    /// UI Automation's Invoke), after every event; the window does it once the event is done.
    fn window_cmd(&mut self) -> Option<gui::WindowCmd> {
        None
    }

    /// The window was maximized (`true`) or restored: the Maximize button shows Restore.
    fn maximized(&mut self, _on: bool) {}

    /// A volume arrived or left (a disk, a VHD, media): the model may look for targets again.
    fn volumes_changed(&mut self) {}

    /// Why the session mustn't end now (`shell-shutdown-block` while a job runs), or `None`: the
    /// host keeps the window's shutdown block in step (TD-0009 A5.5).
    fn shutdown_block(&self) -> Option<&str> {
        None
    }

    /// The session ends though a shutdown block was set: cancel what runs, which the journal reads
    /// as interrupted at the next start if it doesn't finish.
    fn session_ending(&mut self) {}

    /// The light or dark the user chose for the app (Settings › Appearance); `None` follows
    /// Windows' app mode. High contrast wins either way. Asked after every event.
    fn scheme(&self) -> Option<Scheme> {
        None
    }

    /// Whether the user let the app use glass (`Auto`) or not (`Off`); `None` keeps the host's
    /// preference. `--materials glass` wins either way. Asked after every event.
    fn glass(&self) -> Option<GlassPref> {
        None
    }
}

/// The user's formats (TD-0009 A2.5): Windows' days, moments and decimal separator, with the
/// app's unit labels.
struct UserFormats {
    locale: gui::locale::Locale,
    units: SizeUnits,
}

impl Formats for UserFormats {
    fn size(&self, bytes: Bytes, out: &mut String) {
        format_size(bytes, self.locale.decimal(), &self.units, out);
    }

    fn date(&self, day: UnixMillis, out: &mut String) {
        self.locale.date(day, out);
    }

    fn time(&self, t: UnixMillis, out: &mut String) {
        self.locale.time(t, out);
    }
}

/// A window's [`Handler`]: the [`Ui`] of a [`Model`], with its text system, theme and materials.
pub struct Host<P: Model> {
    ui: Ui<P::Msg>,
    model: P,
    text: Box<dyn TextSystem>,
    theme: Theme,
    glass: GlassPref,
    materials: Materials,
    /// Windows' settings, once the window has sent them.
    env: Option<gui::env::Env>,
    presenter: Presenter,
    msgs: Vec<P::Msg>,
    /// The animation clock's zero.
    start: Instant,
    /// When the window's wake is set for, on that clock: the caret's next blink, or a tooltip's
    /// next change.
    wake_due: Option<u64>,
    /// The popup windows' UIs, in [`popups::KINDS`]' order: a menu, a dropdown's list, the
    /// tooltip, the palette, the toast and a dialog.
    layers: [popups::Layer<P::Msg>; 6],
    /// Which of the menu, the list, the palette and the dialog shows the model's popup.
    open: Option<gui::PopupKind>,
    /// Whose tip the tooltip window shows, and its text.
    tip_for: Option<(Surface, NodeId)>,
    tip_text: String,
    /// The main window's focus as F6 left it for the toast, given back when the main window has
    /// the keyboard again (TD-0009 A4.4, slice 7c).
    toast_return: Option<crate::FocusMemo>,
    /// The model has the window's [`Waker`] (slice 6e).
    attached: bool,
    /// The window is maximized, as the model last heard.
    maximized: bool,
    /// The model's theme and glass choices, as the materials were last made for them.
    look: (Option<Scheme>, Option<GlassPref>),
    /// The window answers every pick Unavailable, so the model's in-app picker opens
    /// ([`Host::without_file_dialog`]).
    no_file_dialog: bool,
    /// What the answer to the pick the window will show, or shows, becomes (slice 6e).
    pick_on: Option<fn(file_dialog::Picked) -> P::Msg>,
}

/// What new settings or a new presenter changed in how the window looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Restyle {
    /// A new theme: everything repaints, and the frame follows dark or light.
    theme: bool,
    /// Glass came (`true`) or went: the backdrop follows.
    glass: Option<bool>,
}

impl<P: Model> std::fmt::Debug for Host<P> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Host")
            .field("viewport", &self.ui.viewport())
            .field("scale", &self.ui.scale())
            .field("scheme", &self.theme.scheme())
            .field("materials", &self.materials)
            .finish_non_exhaustive()
    }
}

impl<P: Model> Host<P> {
    /// The window sends its presenter, Windows' settings, its DPI and its size before the first
    /// frame, so the [`Ui`] starts empty, light and solid. `glass` is `--materials`, which wins over
    /// the model's [glass](Model::glass) when it isn't `Auto`; the model's theme and glass are read
    /// now, so the first frame has them.
    #[must_use]
    pub fn new(model: P, text: Box<dyn TextSystem>, glass: GlassPref) -> Self {
        let look = (model.scheme(), model.glass());
        Self {
            ui: Ui::new(Size { w: 0.0, h: 0.0 }, 1.0, Motion::STANDARD),
            model,
            text,
            theme: Theme::LIGHT,
            glass,
            materials: Materials::Solid(SolidReason::NoHardwareGpu),
            env: None,
            presenter: Presenter::default(),
            msgs: Vec::with_capacity(4),
            start: Instant::now(),
            wake_due: None,
            layers: std::array::from_fn(|_| popups::Layer::new()),
            open: None,
            tip_for: None,
            tip_text: String::new(),
            toast_return: None,
            attached: false,
            maximized: false,
            look,
            no_file_dialog: false,
            pick_on: None,
        }
    }

    /// The window shows no system file dialog: from its first event it answers every pick
    /// [`file_dialog::PickError::Unavailable`] at once, as a `WinPE` without the dialog does, and
    /// the model opens its in-app picker ([`WindowCx::without_file_dialog`]). For the picker
    /// probe's `--in-app` and the fallback's tests, which take the path `WinPE` takes on a Windows
    /// that has the dialog.
    #[must_use]
    pub fn without_file_dialog(mut self) -> Self {
        self.no_file_dialog = true;
        self
    }

    /// The hosted model.
    #[must_use]
    pub fn model(&self) -> &P {
        &self.model
    }

    /// What the window shows, and why it's solid if it is (Settings › Appearance's line).
    #[must_use]
    pub fn materials(&self) -> Materials {
        self.materials
    }

    #[must_use]
    pub fn theme(&self) -> &Theme {
        &self.theme
    }

    /// Windows' settings changed (or arrived): the motion, the caret and the text size follow,
    /// and the look.
    fn set_env(&mut self, env: gui::env::Env) -> Restyle {
        if self.env.map(|e| e.locale) != Some(env.locale) {
            // The user's formats, read now; every value cell is formatted again.
            self.ui.set_formats(UserFormats {
                locale: gui::locale::Locale::user(),
                units: self.model.size_units(),
            });
        }
        self.env = Some(env);
        self.ui.set_motion(Motion::system(env.animations));
        self.ui.set_caret(Caret {
            width: env.caret_width.max(1),
            blink_ms: env.caret_blink_ms,
        });
        // Percent to a factor; `Env`'s default, 0, is clamped to 1.
        let text_scale = f32::from(env.text_scale) / 100.0;
        self.ui.set_text_scale(text_scale);
        self.ui.set_tooltip_delay(env.tooltip_ms);
        // High contrast shows the full scroll bar always (TD-0009 A2.10 item 3).
        let auto_hide = env.auto_hide_scroll_bars && !env.high_contrast;
        self.ui.set_wheel(env.wheel_lines, env.wheel_chars);
        self.ui.set_drag_distance(env.drag_px);
        self.ui.set_auto_hide_scroll_bars(auto_hide);
        for layer in &mut self.layers {
            layer.ui.set_motion(Motion::system(env.animations));
            layer.ui.set_text_scale(text_scale);
            layer.ui.set_tooltip_delay(env.tooltip_ms);
            layer.ui.set_wheel(env.wheel_lines, env.wheel_chars);
            layer.ui.set_auto_hide_scroll_bars(auto_hide);
            layer.ui.set_message_duration(env.message_ms);
        }
        self.restyle()
    }

    /// The window's presenter changed (or was chosen): the look follows.
    fn set_presenter(&mut self, presenter: Presenter) -> Restyle {
        self.presenter = presenter;
        self.restyle()
    }

    /// The model's theme or glass, if either changed since the materials were made: the materials
    /// and theme made again for them.
    fn model_look(&mut self) -> Option<Restyle> {
        let look = (self.model.scheme(), self.model.glass());
        (look != self.look).then(|| {
            self.look = look;
            self.restyle()
        })
    }

    /// The materials and the theme for the settings and presenter as they are. A new theme
    /// repaints everything.
    fn restyle(&mut self) -> Restyle {
        let Some(env) = self.env else {
            return Restyle::default();
        };
        let was_glass = matches!(self.materials, Materials::Glass { .. });
        let (scheme, pref) = self.look;
        // `--materials glass` or `solid` wins over the model's choice.
        let pref = match (self.glass, pref) {
            (GlassPref::Auto, Some(pref)) => pref,
            (glass, _) => glass,
        };
        self.materials = materials(&environment(&env, self.presenter), pref);
        let glass = matches!(self.materials, Materials::Glass { .. });
        let theme = if glass {
            theme_of(&env, scheme).glass()
        } else {
            theme_of(&env, scheme)
        };
        let new_theme = theme != self.theme;
        if new_theme {
            self.theme = theme;
            self.ui.repaint_all();
            for layer in &mut self.layers {
                layer.ui.repaint_all();
            }
        }
        Restyle {
            theme: new_theme,
            glass: (glass != was_glass).then_some(glass),
        }
    }

    /// Tells the window what changed: the frame's dark or light, and the backdrop.
    fn apply(&self, restyle: Restyle, cx: &mut WindowCx<'_>) {
        if restyle.theme {
            cx.set_dark_frame(self.theme.scheme() == Scheme::Dark);
        }
        if let Some(glass) = restyle.glass {
            cx.set_backdrop(if glass {
                Backdrop::Mica
            } else {
                Backdrop::None
            });
        }
    }

    /// The user asked to close: if the model lets it, it hears the placement and the window
    /// closes (`None`, nothing more to do); otherwise it stays open.
    fn close_asked(&mut self, cx: &mut WindowCx<'_>) -> Option<bool> {
        if !self.model.close_requested() {
            return Some(true);
        }
        self.model.closing(cx.placement());
        cx.close();
        None
    }

    /// Dispatches `input` and updates the model with the messages it produced.
    fn input(&mut self, input: Input) -> bool {
        let used = self.ui.dispatch(input, &mut self.msgs);
        for msg in self.msgs.drain(..) {
            self.model.update(msg);
        }
        used
    }

    /// Carries out the copy, cut or paste the last input asked for, with the clipboard's text, and
    /// updates the model with the edit.
    fn clipboard(&mut self, cx: &mut WindowCx<'_>) {
        if let Some(text) = self.model.copy_request() {
            let ok = cx.set_clipboard_text(&text);
            self.model.copied(ok);
        }
        let Some(request) = self.ui.take_clipboard() else {
            return;
        };
        match request {
            ClipboardRequest::Copy => {
                cx.set_clipboard_text(self.ui.selected_text());
            }
            ClipboardRequest::Cut => {
                if cx.set_clipboard_text(self.ui.selected_text()) {
                    self.ui.cut_selection(&mut self.msgs);
                }
            }
            ClipboardRequest::Paste => {
                // A field holds at most MAX_FIELD_LEN bytes, and every code unit is at least one.
                if let Some(text) = cx.clipboard_text(MAX_FIELD_LEN) {
                    self.ui.paste(&text, &mut self.msgs);
                }
            }
        }
        for msg in self.msgs.drain(..) {
            self.model.update(msg);
        }
    }

    /// Rebuilds and lays out the view and the popups, and hands each surface's damage to its
    /// window.
    fn frame(&mut self, cx: &mut WindowCx<'_>) {
        // The model's clock, before the view: a job's progress may move (TD-0009 A4.5).
        let clock = self.now_ms();
        let model_wake = self.model.wake(clock);
        // A context request asks the model for that node's menu.
        if let Some(key) = self
            .ui
            .take_context()
            .and_then(|id| self.ui.info(id))
            .map(|n| n.key)
            && let Some(msg) = self.model.context_menu(key)
        {
            self.model.update(msg);
        }
        let scrim = self.wants_scrim();
        self.ui.set_scrim(scrim);
        self.build();
        // A menu or a list whose anchor went away closes (A1.8).
        if self.ui.popup_anchor().is_none()
            && let Some(popup) = self.model.popup()
            && matches!(popup.kind, PopupKind::Menu | PopupKind::List)
        {
            self.model.update(popup.on_close);
            self.build();
        }
        self.queue_notices();
        self.request_pick(cx);
        if let Some(cmd) = self.model.window_cmd() {
            cx.window_cmd(cmd);
        }
        // Settings › Appearance changed the theme or glass: restyled live, before the damage.
        if let Some(restyle) = self.model_look() {
            self.apply(restyle, cx);
        }
        // A job started or ended: the session's end is blocked while one runs.
        let reason = self.model.shutdown_block();
        if reason.is_some() != cx.shutdown_blocked() {
            cx.block_shutdown(reason);
        }
        self.sync_popup(cx);
        self.sync_toast(cx);
        // Before the damage goes out: a blink damages the caret.
        let now = self.now_ms();
        let next = [
            self.ui.caret_timer(now),
            self.ui.tooltip_timer(now),
            self.layers[0].ui.tooltip_timer(now),
            self.layers[1].ui.tooltip_timer(now),
            self.popup_timers(now),
            model_wake.map(|ms| ms.saturating_sub(now.saturating_sub(clock))),
        ]
        .into_iter()
        .flatten()
        .min();
        self.sync_tip(cx);
        for r in self.ui.damage() {
            cx.invalidate(popups::gui_px(*r));
        }
        self.popup_damage(cx);
        let frames =
            self.ui.wants_frame() || self.layers.iter().any(|l| l.shown && l.ui.wants_frame());
        cx.want_frames(frames);
        let due = next.map(|ms| now.saturating_add(ms));
        if due != self.wake_due {
            self.wake_due = due;
            cx.wake_after(next.map(|ms| u32::try_from(ms).unwrap_or(u32::MAX)));
        }
    }

    /// Rebuilds and lays out the main view, and once more if a table asks: a new table guesses
    /// its rows' height and view until a layout has measured them, and a scroll can bring other
    /// rows into view than it built (TD-0009 A2.5).
    fn build(&mut self) {
        // Again if a table asks (its first build guesses its rows), and once more after a
        // column's fit, which layout measures and the model takes (TD-0009 A2.4).
        for _ in 0..3 {
            let model = &self.model;
            self.ui.build(|c| model.view(c));
            self.ui.layout(self.text.as_mut());
            self.ui.take_messages(&mut self.msgs);
            let fitted = !self.msgs.is_empty();
            for msg in self.msgs.drain(..) {
                self.model.update(msg);
            }
            if !fitted && !self.ui.wants_build() {
                break;
            }
        }
        if let Some(key) = self.model.focus_request() {
            self.ui.focus_key(key);
        }
    }

    fn now_ms(&self) -> u64 {
        u64::try_from(self.start.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// The model's notices, queued for the window to raise once it has served the tree
    /// (TD-0009 A4.5). Without a client they're dropped at once.
    fn queue_notices(&mut self) {
        let ui = &mut self.ui;
        self.model.notices(|n| ui.notify(n));
    }

    /// The pick the model asks for, unless an answer is still to come (TD-0009 A3.5 (12)): the
    /// window shows the dialog once this event is done, and [`Handler::picked`] brings the answer.
    fn request_pick(&mut self, cx: &mut WindowCx<'_>) {
        let pending = &mut self.pick_on;
        self.model.picks(|pick, on| {
            if pending.is_none() && cx.pick(pick) {
                *pending = Some(on);
            }
        });
    }
}

impl<P: Model> Host<P> {
    /// The main window got the keyboard (`true`) or lost it. Back from the toast F6 entered
    /// (F6, Esc, a dismiss), focus goes where it was: to its node found by its keys, or where the
    /// successor rule moved it if that went (A4.4).
    fn focused(&mut self, active: bool) {
        self.ui.set_active(active);
        if active {
            self.model.activated();
        }
        if active && let Some(memo) = self.toast_return.take() {
            self.ui.return_focus(&memo);
        }
    }

    /// An event for the main window. Returns whether it was used, or `None` once the window is
    /// closing (no frame follows).
    fn main_event(&mut self, event: Event, cx: &mut WindowCx<'_>) -> Option<bool> {
        let scale = self.ui.scale();
        let at = |p: PointPx| Point {
            x: logical(p.x, scale),
            y: logical(p.y, scale),
        };
        let used = match event {
            Event::Dpi(dpi) => {
                self.ui.set_scale(scale_of(dpi));
                true
            }
            Event::Resize(SizePx { w, h }) => {
                self.ui.set_viewport(Size {
                    w: logical_size(w, scale),
                    h: logical_size(h, scale),
                });
                // The window's canvas is new and blank.
                self.ui.repaint_all();
                let maximized = cx.is_maximized();
                if maximized != self.maximized {
                    self.maximized = maximized;
                    self.model.maximized(maximized);
                }
                true
            }
            Event::Volumes => {
                self.model.volumes_changed();
                true
            }
            Event::EndSession => {
                self.model.session_ending();
                false
            }
            Event::History(back) => self
                .model
                .history(back)
                .map(|m| self.model.update(m))
                .is_some(),
            Event::PointerMove(p) => self.input(Input::PointerMove(at(p))),
            Event::PointerDown {
                at: p,
                mods,
                double,
            } => self.input(Input::Press {
                at: at(p),
                mods: mods_of(mods),
                double,
            }),
            Event::Char(c) => self.input(Input::Char(c)),
            Event::PointerUp(p) => self.input(Input::PointerUp(at(p))),
            Event::PointerLeave => self.input(Input::PointerLeave),
            Event::Key { vk, down, mods } => self.main_key(vk, down, mods, cx),
            Event::ContextMenu(p) => self.input(Input::ContextMenu(p.map(at))),
            // A wheel over the window closes its menu or list, whose anchor it may scroll away
            // (TD-0009 A2.4), and scrolls what's under the pointer.
            Event::Wheel {
                delta,
                horizontal,
                at: p,
            } => {
                let open = self.model.popup().is_some();
                self.close_popup();
                let used = self.input(Input::Wheel {
                    at: at(p),
                    delta,
                    horizontal,
                });
                used || open
            }
            // Only a popup is dismissed.
            Event::Dismiss => false,
            Event::Presenter(presenter) => {
                let restyle = self.set_presenter(presenter);
                self.apply(restyle, cx);
                true
            }
            Event::Env(env) => {
                let restyle = self.set_env(env);
                self.apply(restyle, cx);
                true
            }
            Event::Focus(active) => {
                self.focused(active);
                false
            }
            Event::Wake => {
                // One shot: it's gone, and the frame sets the next.
                self.wake_due = None;
                let now = self.now_ms();
                self.wake_popups(now);
                true
            }
            Event::Frame => {
                let now = self.now_ms();
                // A hold that comes to its end sends its message here; a popup's hover eases.
                self.ui.tick(now, &mut self.msgs);
                for layer in self.layers.iter_mut().filter(|l| l.shown) {
                    layer.ui.tick(now, &mut self.msgs);
                }
                for msg in self.msgs.drain(..) {
                    self.model.update(msg);
                }
                true
            }
            // The model may keep the window open, to ask first (TD-0009 A5.5: a running job).
            Event::Close => return self.close_asked(cx),
        };
        Some(used)
    }
}

impl<P: Model> Handler for Host<P> {
    fn event(&mut self, event: Event, cx: &mut WindowCx<'_>) -> bool {
        if !self.attached {
            self.attached = true;
            if self.no_file_dialog {
                cx.without_file_dialog();
            }
            self.model.attach(cx.waker());
        }
        let used = match cx.surface() {
            Surface::Main => match self.main_event(event, cx) {
                Some(used) => used,
                None => return true,
            },
            Surface::Popup(kind) if popups::hands_back(kind, &event) => {
                cx.activate(Surface::Main);
                true
            }
            Surface::Popup(kind) => self.popup_event(kind, event),
        };
        self.clipboard(cx);
        self.frame(cx);
        used
    }

    fn paint(&mut self, frame: &mut Frame<'_>) {
        let (ui, theme) = match frame.surface {
            Surface::Main => (&mut self.ui, self.theme),
            Surface::Popup(kind) => {
                let theme = self.popup_theme(kind);
                (&mut self.layers[popups::slot(kind)].ui, theme)
            }
        };
        if let Some(mut canvas) = Canvas::new(frame.pixels, frame.size.w, frame.size.h) {
            ui.paint(&mut canvas, self.text.as_mut(), &theme);
        }
        ui.clear_damage();
    }

    /// The model's part for the deepest node under `p` or its nearest keyed ancestor, up to the
    /// first interactive node; the page's elsewhere (TD-0009 A5.5).
    fn hit_test(&self, p: PointPx) -> gui::NcHit {
        let scale = self.ui.scale();
        let at = Point {
            x: logical(p.x, scale),
            y: logical(p.y, scale),
        };
        self.ui
            .frame_part(at, |key| self.model.frame_part(key))
            .unwrap_or_default()
    }

    fn cursor(&self) -> gui::Cursor {
        match self.ui.cursor() {
            Cursor::Text => gui::Cursor::IBeam,
            Cursor::Arrow => gui::Cursor::Arrow,
            Cursor::SizeWE => gui::Cursor::SizeWE,
        }
    }

    fn a11y_tree(&mut self, surface: Surface) -> Option<accesskit::TreeUpdate> {
        Some(self.ui_of(surface).a11y_tree())
    }

    fn a11y_update(&mut self, surface: Surface) -> Option<accesskit::TreeUpdate> {
        self.ui_of(surface).a11y_update()
    }

    /// The main view's notices (TD-0009 A4.5); popups have none.
    fn a11y_notices(&mut self, surface: Surface, out: &mut Vec<gui::Notice>) {
        if surface == Surface::Main {
            self.ui.take_notices(|n| out.push(gui_notice(n)));
        }
    }

    /// Runs like a click (or a focus move), then the frame shows it and the window serves it.
    /// Collapse closes the open popup (the dropdown's); an item's message in a popup closes it
    /// first, as a click does.
    fn a11y_action(&mut self, request: &accesskit::ActionRequest, cx: &mut WindowCx<'_>) {
        let surface = cx.surface();
        if surface == Surface::Main && request.action == accesskit::Action::Collapse {
            self.close_popup();
            self.frame(cx);
            return;
        }
        let ui = match surface {
            Surface::Main => &mut self.ui,
            Surface::Popup(kind) => &mut self.layers[popups::slot(kind)].ui,
        };
        if ui.a11y_action(request, &mut self.msgs) {
            match surface {
                Surface::Main => {
                    for msg in self.msgs.drain(..) {
                        self.model.update(msg);
                    }
                }
                Surface::Popup(kind) => self.popup_messages(kind),
            }
            self.frame(cx);
        }
    }

    /// A client waits for a table's row (TD-0009 A2.5): it's revealed, or searched for by name in
    /// the view and the one found revealed, then the frame builds it; the window serves the
    /// update before the client looks again. Tables are on the main surface only.
    fn a11y_realize(&mut self, request: &Realize, cx: &mut WindowCx<'_>) -> Realized {
        if cx.surface() != Surface::Main {
            return Realized::Unavailable;
        }
        let (Realize::Row { tree, table, .. } | Realize::Named { tree, table, .. }) = request;
        let Some(table) = (*tree == accesskit::TreeId::ROOT)
            .then(|| self.ui.a11y_node(*table))
            .flatten()
        else {
            return Realized::NotFound;
        };
        // An index past u32's rows is past every table's end.
        let found = match request {
            Realize::Row { row, .. } => {
                let row = u32::try_from(*row).ok();
                if !row.is_some_and(|row| self.ui.realize(table, row)) {
                    return Realized::NotFound;
                }
                self.frame(cx);
                row
            }
            Realize::Named { after, name, .. } => {
                let after = after.map(|at| u32::try_from(at).unwrap_or(u32::MAX));
                if !self.ui.find_row(table, after, name) {
                    return Realized::NotFound;
                }
                self.frame(cx);
                self.ui.take_found(table)
            }
        };
        found.map_or(Realized::NotFound, |at| Realized::Row(at as usize))
    }

    /// The system dialog's answer (TD-0009 A3.5 (12)) becomes the message the model named, and
    /// the frame shows what it did.
    fn picked(&mut self, picked: file_dialog::Picked, cx: &mut WindowCx<'_>) {
        if let Some(on) = self.pick_on.take() {
            self.model.update(on(picked));
        }
        self.frame(cx);
    }
}

impl<P: Model> Host<P> {
    /// The UI that `surface` shows.
    fn ui_of(&mut self, surface: Surface) -> &mut Ui<P::Msg> {
        match surface {
            Surface::Main => &mut self.ui,
            Surface::Popup(kind) => &mut self.layers[popups::slot(kind)].ui,
        }
    }
}

/// Opens a window on `host` and runs it until it closes. The window composes as Windows and the
/// host's glass preference allow ([`compose_for`]), whatever `options.compose` says.
///
/// # Errors
/// The window couldn't be created, or its message loop failed.
pub fn run<P: Model + 'static>(
    options: &WindowOptions<'_>,
    host: Host<P>,
) -> Result<(), dpro_win::Error> {
    let options = WindowOptions {
        compose: compose_for(&gui::env::Env::read(), host.glass),
        ..*options
    };
    let window = Window::new(&options, Box::new(host))?;
    window.show();
    window.run()
}

/// What a window may compose with (TD-0009 §5.2): nothing where there's no system backdrop
/// (`WinPE`, Windows before 11 22H2), any device when glass is forced (`--materials glass`, which
/// G1 runs on WARP), else a hardware one. Every other reason for solid materials can change while
/// the window is open, so the window composes and the materials decide.
#[must_use]
pub const fn compose_for(env: &gui::env::Env, pref: GlassPref) -> Compose {
    if env.winpe || env.build < GLASS_BUILD {
        Compose::Never
    } else if matches!(pref, GlassPref::Force) {
        Compose::Any
    } else {
        Compose::Hardware
    }
}

/// The materials' view of Windows' settings and the window's presenter.
const fn environment(env: &gui::env::Env, presenter: Presenter) -> Environment {
    Environment {
        winpe: env.winpe,
        build: env.build,
        presenter: if presenter.composed {
            PresenterKind::Composition
        } else {
            PresenterKind::Gdi
        },
        // A device lost for WARP still means the machine has a GPU: the reason is the loss.
        hardware_gpu: presenter.hardware || presenter.device_lost,
        device_lost: presenter.device_lost,
        transparency: env.transparency,
        high_contrast: env.high_contrast,
        remote: env.remote,
        battery_saver: env.battery_saver,
    }
}

/// High contrast's system colors, else the model's light or dark if it chose one (Settings ›
/// Appearance, TD-0009 A5.4), else the app mode's scheme (TD-0009 §4.4).
const fn theme_of(env: &gui::env::Env, scheme: Option<Scheme>) -> Theme {
    if env.high_contrast {
        let c = env.colors;
        Theme::high_contrast(SysColors {
            window: Color::hex(c.window),
            window_text: Color::hex(c.window_text),
            highlight: Color::hex(c.highlight),
            highlight_text: Color::hex(c.highlight_text),
            hot_light: Color::hex(c.hot_light),
            gray_text: Color::hex(c.gray_text),
            btn_face: Color::hex(c.btn_face),
            btn_text: Color::hex(c.btn_text),
        })
    } else {
        match scheme {
            Some(Scheme::Dark) => Theme::DARK,
            Some(Scheme::Light) => Theme::LIGHT,
            _ if env.dark => Theme::DARK,
            _ => Theme::LIGHT,
        }
    }
}

/// Physical pixels per logical pixel at `dpi`.
fn scale_of(dpi: u32) -> f32 {
    f32::from(u16::try_from(dpi).unwrap_or(u16::MAX)) / 96.0
}

/// A physical coordinate in logical pixels.
#[allow(
    clippy::cast_precision_loss,
    reason = "window coordinates are far below f32's 2^24 exact integers"
)]
fn logical(v: i32, scale: f32) -> f32 {
    v as f32 / scale
}

/// A physical size in logical pixels.
#[allow(
    clippy::cast_precision_loss,
    reason = "window sizes are far below f32's 2^24 exact integers"
)]
fn logical_size(v: u32, scale: f32) -> f32 {
    v as f32 / scale
}

/// The toolkit's key for a virtual-key code (`WinUser.h`'s `VK_*` values).
fn key_code(vk: u16) -> KeyCode {
    match vk {
        0x08 => KeyCode::Backspace,
        0x09 => KeyCode::Tab,
        0x0D => KeyCode::Enter,
        0x1B => KeyCode::Escape,
        0x20 => KeyCode::Space,
        0x21 => KeyCode::PageUp,
        0x22 => KeyCode::PageDown,
        0x23 => KeyCode::End,
        0x24 => KeyCode::Home,
        0x25 => KeyCode::Left,
        0x26 => KeyCode::Up,
        0x27 => KeyCode::Right,
        0x28 => KeyCode::Down,
        0x2D => KeyCode::Insert,
        0x2E => KeyCode::Delete,
        0x73 => KeyCode::F4,
        other => KeyCode::Other(other),
    }
}

/// The toolkit's modifiers for the window's.
const fn mods_of(m: gui::Mods) -> Mods {
    Mods {
        shift: m.shift,
        ctrl: m.ctrl,
        alt: m.alt,
        win: m.win,
    }
}

/// A notice as the window carries it (TD-0009 A4.5).
fn gui_notice(n: Notice<'_>) -> gui::Notice {
    gui::Notice {
        text: n.text.to_owned(),
        kind: match n.kind {
            NoticeKind::ItemAdded => gui::NoticeKind::ItemAdded,
            NoticeKind::ItemRemoved => gui::NoticeKind::ItemRemoved,
            NoticeKind::ActionCompleted => gui::NoticeKind::ActionCompleted,
            NoticeKind::ActionAborted => gui::NoticeKind::ActionAborted,
            NoticeKind::Other => gui::NoticeKind::Other,
        },
        important: n.important,
        replace: n.replace,
        activity: match n.activity {
            Activity::Progress(slot) => gui::Activity::Progress(slot),
            Activity::Copy => gui::Activity::Copy,
            Activity::Count => gui::Activity::Count,
            Activity::Hold => gui::Activity::Hold,
            Activity::Review => gui::Activity::Review,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Element, FakeText, Key};

    #[derive(Clone, Debug, PartialEq)]
    enum Msg {
        Pressed,
    }

    /// One button that counts its presses.
    #[derive(Default)]
    struct Counter {
        presses: u32,
    }

    impl Model for Counter {
        type Msg = Msg;

        fn view(&self, cx: &mut Cx<'_, Msg>) {
            cx.add(Element::button(Key::name("b"), "b", Msg::Pressed));
        }

        fn update(&mut self, msg: Msg) {
            match msg {
                Msg::Pressed => self.presses += 1,
            }
        }
    }

    /// A model with Settings › Appearance's two choices.
    #[derive(Default)]
    struct Looker {
        scheme: Option<Scheme>,
        glass: Option<GlassPref>,
    }

    impl Model for Looker {
        type Msg = Msg;

        fn view(&self, cx: &mut Cx<'_, Msg>) {
            cx.add(Element::button(Key::name("b"), "b", Msg::Pressed));
        }

        fn update(&mut self, _: Msg) {}

        fn scheme(&self) -> Option<Scheme> {
            self.scheme
        }

        fn glass(&self) -> Option<GlassPref> {
            self.glass
        }
    }

    /// TD-0009 A5.4 (slice 5c): the model's theme wins over the app mode from the first frame and
    /// changes live; high contrast wins over it. Its glass Off goes solid live and Auto comes
    /// back; `--materials glass` wins over Off.
    #[test]
    fn the_models_theme_and_glass_apply_live_under_high_contrast_and_materials() {
        let looker = Looker {
            scheme: Some(Scheme::Dark),
            glass: None,
        };
        let mut host = Host::new(looker, Box::new(FakeText), GlassPref::Auto);
        host.ui.set_viewport(Size { w: 200.0, h: 100.0 });
        let env = gui::env::Env {
            build: 26_100,
            transparency: true,
            animations: true,
            ..gui::env::Env::default()
        };
        host.set_env(env);
        assert_eq!(
            *host.theme(),
            Theme::DARK,
            "the model's dark over Windows' light"
        );
        assert_eq!(host.model_look(), None, "nothing changed");
        host.model.scheme = Some(Scheme::Light);
        assert!(host.model_look().is_some_and(|r| r.theme));
        assert_eq!(*host.theme(), Theme::LIGHT);
        host.model.scheme = None;
        host.model_look();
        let dark_mode = gui::env::Env { dark: true, ..env };
        host.set_env(dark_mode);
        assert_eq!(*host.theme(), Theme::DARK, "None follows the app mode");
        host.model.scheme = Some(Scheme::Light);
        host.set_env(gui::env::Env {
            high_contrast: true,
            ..dark_mode
        });
        host.model_look();
        assert_eq!(host.theme().scheme(), Scheme::HighContrast);

        // Glass: a composed window on hardware.
        let hardware = Presenter {
            composed: true,
            hardware: true,
            device_lost: false,
        };
        let mut host = Host::new(Looker::default(), Box::new(FakeText), GlassPref::Auto);
        host.set_presenter(hardware);
        host.set_env(env);
        assert!(matches!(host.materials(), Materials::Glass { .. }));
        host.model.glass = Some(GlassPref::Off);
        assert_eq!(
            host.model_look(),
            Some(Restyle {
                theme: true,
                glass: Some(false),
            })
        );
        assert_eq!(host.materials(), Materials::Solid(SolidReason::UserChoice));
        host.model.glass = Some(GlassPref::Auto);
        assert!(host.model_look().is_some_and(|r| r.glass == Some(true)));
        let looker = Looker {
            scheme: None,
            glass: Some(GlassPref::Off),
        };
        let mut forced = Host::new(looker, Box::new(FakeText), GlassPref::Force);
        forced.set_presenter(hardware);
        forced.set_env(env);
        assert!(matches!(forced.materials(), Materials::Glass { .. }));
    }

    #[derive(Clone, Debug, PartialEq)]
    enum Pick {
        OpenMenu,
        OpenList,
        Close,
    }

    /// A button with a tip that opens a menu, whose one item opens a list.
    #[derive(Default)]
    struct Picker {
        open: Option<crate::PopupKind>,
        closes: u32,
    }

    impl Model for Picker {
        type Msg = Pick;

        fn view(&self, cx: &mut Cx<'_, Pick>) {
            cx.add(Element::button(Key::name("b"), "b", Pick::OpenMenu).tooltip("tip"));
        }

        fn update(&mut self, msg: Pick) {
            match msg {
                Pick::OpenMenu => self.open = Some(crate::PopupKind::Menu),
                Pick::OpenList => self.open = Some(crate::PopupKind::List),
                Pick::Close => {
                    self.open = None;
                    self.closes += 1;
                }
            }
        }

        fn popup(&self) -> Option<Popup<Pick>> {
            self.open.map(|kind| Popup {
                kind,
                on_close: Pick::Close,
            })
        }

        fn popup_view(&self, cx: &mut Cx<'_, Pick>) {
            cx.add_with(Element::menu(Key::name("m")), |cx| {
                cx.add(Element::menu_item(
                    Key::name("list"),
                    "list",
                    Pick::OpenList,
                ));
            });
        }
    }

    /// An item's message runs after its menu closes, as a Windows menu's command does: one that
    /// opens another popup keeps it open (A1.4).
    #[test]
    fn an_item_s_message_comes_after_its_menu_closes() {
        let mut host = Host::new(Picker::default(), Box::new(FakeText), GlassPref::Auto);
        host.model.update(Pick::OpenMenu);
        let layer = &mut host.layers[popups::slot(gui::PopupKind::Menu)];
        layer.ui.set_viewport(Size { w: 200.0, h: 100.0 });
        let model = &host.model;
        layer.ui.build(|c| model.popup_view(c));
        layer.ui.layout(host.text.as_mut());
        layer.ui.focus_first(true);
        let enter = Event::Key {
            vk: 0x0D,
            down: true,
            mods: gui::Mods::default(),
        };
        assert!(host.popup_event(gui::PopupKind::Menu, enter));
        assert_eq!(host.model.closes, 1, "the menu closed");
        assert_eq!(
            host.model.popup().map(|p| p.kind),
            Some(crate::PopupKind::List),
            "and the list its item opened stays open"
        );
    }

    /// A dismissed tooltip window (the main window moved under it) takes the tip with it.
    #[test]
    fn a_dismissed_tooltip_hides_its_tip() {
        let mut host = Host::new(Picker::default(), Box::new(FakeText), GlassPref::Auto);
        host.ui.set_viewport(Size { w: 200.0, h: 100.0 });
        host.ui.set_active(true);
        let model = &host.model;
        host.ui.build(|c| model.view(c));
        host.ui.layout(host.text.as_mut());
        let at = host
            .ui
            .find(&[Key::name("b")])
            .and_then(|id| host.ui.info(id))
            .map(|n| n.rect.center())
            .expect("the button");
        let mut out = Vec::new();
        host.ui.dispatch(Input::PointerMove(at), &mut out);
        host.ui.tooltip_timer(0);
        host.ui
            .tooltip_timer(u64::from(crate::tokens::popup::TIP_DELAY_MS));
        assert_eq!(host.ui.tooltip().map(|(_, t)| t), Some("tip"));
        assert!(host.popup_event(gui::PopupKind::Tooltip, Event::Dismiss));
        assert_eq!(host.ui.tooltip(), None);
    }

    /// T2: a button's label set and inked by DirectWrite (Wine's fonts), inside the button.
    #[test]
    fn directwrite_inks_a_label_inside_its_button() {
        let text = DirectWrite::new().expect("DirectWrite");
        let mut host = Host::new(Counter::default(), Box::new(text), GlassPref::Auto);
        host.ui.set_scale(1.5);
        host.ui.set_viewport(Size { w: 200.0, h: 100.0 });
        let model = &host.model;
        host.ui.build(|c| model.view(c));
        host.ui.layout(host.text.as_mut());
        host.ui.repaint_all();
        let button = host
            .ui
            .find(&[Key::name("b")])
            .and_then(|id| host.ui.info(id))
            .map(|n| n.rect)
            .expect("the button");
        let (w, h) = (300_u32, 150_u32);
        let mut pixels = vec![0_u32; (w * h) as usize];
        let mut canvas = Canvas::new(&mut pixels, w, h).expect("a canvas");
        host.ui.paint(&mut canvas, host.text.as_mut(), &host.theme);
        // Dark pixels are the label's ink: the light theme's button and its border are light.
        let dark: Vec<(u32, u32)> = (0..h)
            .flat_map(|y| (0..w).map(move |x| (x, y)))
            .filter(|&(x, y)| {
                let p = pixels[(y * w + x) as usize];
                [p >> 16, p >> 8, p].iter().all(|c| c & 0xFF < 0x80)
            })
            .collect();
        assert!(dark.len() >= 4, "no ink: {} dark pixels", dark.len());
        for &(x, y) in &dark {
            let p = Point {
                x: logical(i32::try_from(x).unwrap_or(0), 1.5),
                y: logical(i32::try_from(y).unwrap_or(0), 1.5),
            };
            assert!(button.contains(p), "ink at {p:?} outside {button:?}");
        }
    }

    /// A model that says "Copied." once (TD-0009 A4.5, slice 7b).
    #[derive(Default)]
    struct Copier {
        said: bool,
    }

    impl Model for Copier {
        type Msg = Msg;

        fn view(&self, cx: &mut Cx<'_, Msg>) {
            cx.add(Element::button(Key::name("b"), "b", Msg::Pressed));
        }

        fn update(&mut self, _: Msg) {}

        fn notices(&mut self, mut f: impl FnMut(Notice<'_>)) {
            if !std::mem::replace(&mut self.said, true) {
                f(Notice::of(
                    &dpro_app::announce::Announcement::Copied,
                    "Copied.",
                ));
            }
        }
    }

    /// The model's notices reach the window as its own, for the main surface only, and only
    /// while a client listens.
    #[test]
    fn a_model_s_notice_reaches_the_window_while_a_client_listens() {
        let mut quiet = Host::new(Copier::default(), Box::new(FakeText), GlassPref::Auto);
        quiet.queue_notices();
        let mut out = Vec::new();
        quiet.a11y_notices(Surface::Main, &mut out);
        assert!(out.is_empty(), "no client, no notice");

        let mut host = Host::new(Copier::default(), Box::new(FakeText), GlassPref::Auto);
        drop(host.ui.a11y_tree());
        host.queue_notices();
        host.a11y_notices(Surface::Popup(gui::PopupKind::Menu), &mut out);
        assert!(out.is_empty(), "a popup has none");
        host.a11y_notices(Surface::Main, &mut out);
        assert_eq!(
            out,
            [gui::Notice {
                text: "Copied.".into(),
                kind: gui::NoticeKind::ActionCompleted,
                important: false,
                replace: true,
                activity: gui::Activity::Copy,
            }]
        );
        out.clear();
        host.a11y_notices(Surface::Main, &mut out);
        assert!(out.is_empty(), "taken once");
    }

    /// A page with "b" (while it isn't gone) and "c", and a toast with one button.
    #[derive(Default)]
    struct Toaster {
        gone: bool,
    }

    impl Model for Toaster {
        type Msg = Msg;

        fn view(&self, cx: &mut Cx<'_, Msg>) {
            if !self.gone {
                cx.add(Element::button(Key::name("b"), "b", Msg::Pressed));
            }
            cx.add(Element::button(Key::name("c"), "c", Msg::Pressed));
        }

        fn update(&mut self, _: Msg) {}

        fn toast(&self) -> bool {
            true
        }

        fn toast_view(&self, cx: &mut Cx<'_, Msg>) {
            cx.add(Element::button(
                Key::name("dismiss"),
                "dismiss",
                Msg::Pressed,
            ));
        }
    }

    /// Slice 7c (TD-0009 A4.4): back from the toast F6 entered, the main window's focus goes to
    /// its node, found by its keys though the page made it anew; or, if it went, stays where the
    /// successor rule put it.
    #[test]
    fn the_main_window_s_focus_comes_back_from_the_toast() {
        let mut host = Host::new(Toaster::default(), Box::new(FakeText), GlassPref::Auto);
        let rebuild = |host: &mut Host<Toaster>, gone: bool| {
            host.model.gone = gone;
            let model = &host.model;
            host.ui.build(|c| model.view(c));
            host.ui.layout(host.text.as_mut());
        };
        host.ui.set_viewport(Size { w: 200.0, h: 100.0 });
        rebuild(&mut host, false);
        let b = host.ui.find(&[Key::name("b")]);
        host.ui.set_focus(b);
        let layer = &mut host.layers[popups::slot(gui::PopupKind::Toast)];
        layer.ui.set_viewport(Size { w: 200.0, h: 100.0 });
        let model = &host.model;
        layer.ui.build(|c| model.toast_view(c));
        layer.ui.layout(host.text.as_mut());

        host.enter_toast();
        host.focused(false);
        let toast = &host.layers[popups::slot(gui::PopupKind::Toast)].ui;
        assert!(toast.focus().is_some(), "the toast's Dismiss has focus");
        rebuild(&mut host, true);
        rebuild(&mut host, false);
        let again = host.ui.find(&[Key::name("b")]);
        assert_ne!(again, b, "made anew");
        host.focused(true);
        assert_eq!(host.ui.focus(), again, "found by its keys");

        host.enter_toast();
        host.focused(false);
        rebuild(&mut host, true);
        let c = host.ui.find(&[Key::name("c")]);
        assert_eq!(host.ui.focus(), c, "the successor");
        host.focused(true);
        assert_eq!(host.ui.focus(), c, "it stays");
    }

    /// A model that asks for one pick (TD-0009 A3.5 (12), slice 6e) and keeps its answers.
    struct Asker {
        want: bool,
        title: &'static str,
        answers: std::rc::Rc<std::cell::RefCell<Vec<file_dialog::Picked>>>,
    }

    #[derive(Clone, Debug, PartialEq)]
    enum Asked {
        Answer(file_dialog::Picked),
    }

    impl Model for Asker {
        type Msg = Asked;

        fn view(&self, cx: &mut Cx<'_, Asked>) {
            cx.add(Element::button(
                Key::name("b"),
                "b",
                Asked::Answer(Ok(None)),
            ));
        }

        fn update(&mut self, msg: Asked) {
            let Asked::Answer(picked) = msg;
            self.answers.borrow_mut().push(picked);
        }

        fn picks(
            &mut self,
            mut f: impl FnMut(&file_dialog::Pick<'_>, fn(file_dialog::Picked) -> Asked),
        ) {
            if std::mem::take(&mut self.want) {
                let pick = file_dialog::Pick {
                    mode: file_dialog::PickMode::Folder,
                    title: self.title,
                    start: None,
                };
                f(&pick, Asked::Answer);
            }
        }
    }

    /// T2: the model's pick runs once the event that asked is done, and its answer comes back as
    /// the message the model named, once. The title holds a NUL, which fails the pick before any
    /// COM, so no dialog shows and nobody needs to close one.
    #[test]
    fn a_model_s_pick_comes_back_as_its_message() {
        let answers = std::rc::Rc::default();
        let model = Asker {
            want: true,
            title: "dpro-ui platform test: \0pick",
            answers: std::rc::Rc::clone(&answers),
        };
        let host = Host::new(model, Box::new(FakeText), GlassPref::Auto);
        let options = WindowOptions {
            title: "dpro-ui platform test: pick",
            size: (200, 100),
            min_size: (100, 100),
            compose: Compose::Never,
            custom_frame: false,
            placement: None,
        };
        // Its first event (before the window returns) frames, and the frame hands the pick over.
        let window = Window::new(&options, Box::new(host)).expect("a window");
        let answers: Vec<file_dialog::Picked> = answers.borrow().clone();
        match answers.as_slice() {
            [Err(file_dialog::PickError::Failed(e))] => assert_eq!(e.api, "IFileDialog::SetTitle"),
            other => panic!("expected one Failed answer, got {other:?}"),
        }
        drop(window);
    }

    #[test]
    fn keys_map_to_the_toolkit_s() {
        assert_eq!(key_code(0x09), KeyCode::Tab);
        assert_eq!(key_code(0x22), KeyCode::PageDown);
        assert_eq!(key_code(0x08), KeyCode::Backspace);
        assert_eq!(key_code(0x2D), KeyCode::Insert);
        assert_eq!(key_code(0x2E), KeyCode::Delete);
        assert_eq!(key_code(0x41), KeyCode::Other(0x41));
    }

    #[test]
    fn coordinates_scale_to_logical_pixels() {
        assert!((scale_of(144) - 1.5).abs() < f32::EPSILON);
        assert!((logical(150, 1.5) - 100.0).abs() < 1e-4);
        assert!((logical_size(1500, 1.5) - 1000.0).abs() < 1e-3);
    }

    #[test]
    fn a_press_at_a_physical_point_reaches_the_model() {
        let mut host = Host::new(Counter::default(), Box::new(FakeText), GlassPref::Auto);
        host.ui.set_scale(scale_of(144));
        host.ui.set_viewport(Size { w: 200.0, h: 100.0 });
        let model = &host.model;
        host.ui.build(|c| model.view(c));
        host.ui.layout(host.text.as_mut());
        let button = host
            .ui
            .find(&[Key::name("b")])
            .and_then(|id| host.ui.info(id))
            .map(|n| n.rect)
            .expect("the button");
        // The window reports physical pixels: (6, 6) at 150 % is (4, 4), inside the button at the
        // top left.
        let p = PointPx { x: 6, y: 6 };
        let point = Point {
            x: logical(p.x, host.ui.scale()),
            y: logical(p.y, host.ui.scale()),
        };
        assert!(button.contains(point), "{button:?} doesn't hold {point:?}");
        assert!(host.input(Input::PointerDown(point)));
        host.input(Input::PointerUp(point));
        assert_eq!(host.model().presses, 1);
    }

    /// TD-0009 §5.2: the theme, motion and materials follow Windows' settings, and only a new
    /// theme repaints.
    #[test]
    fn windows_settings_set_the_theme_motion_and_materials() {
        let mut host = Host::new(Counter::default(), Box::new(FakeText), GlassPref::Auto);
        host.ui.set_viewport(Size { w: 200.0, h: 100.0 });
        host.ui.clear_damage();
        let light = gui::env::Env {
            build: 26_100,
            transparency: true,
            animations: true,
            colors: gui::env::SysColors {
                window: 0xFF_FFFF,
                window_text: 0x00_0000,
                highlight: 0x00_78D7,
                highlight_text: 0xFF_FFFF,
                hot_light: 0x00_66CC,
                gray_text: 0x6D_6D6D,
                btn_face: 0xF0_F0F0,
                btn_text: 0x00_0000,
            },
            ..gui::env::Env::default()
        };
        // The presenter comes first, before any settings: nothing to decide yet.
        assert_eq!(host.set_presenter(Presenter::default()), Restyle::default());
        // Light is where the host starts: nothing to repaint.
        assert_eq!(host.set_env(light), Restyle::default());
        assert_eq!(host.ui.damage().len(), 0);
        assert_eq!(host.ui.motion(), Motion::STANDARD);
        // GDI never composes.
        assert_eq!(
            host.materials(),
            Materials::Solid(SolidReason::NoHardwareGpu)
        );
        // Dark: a new theme, all of it damaged.
        let dark = gui::env::Env {
            dark: true,
            ..light
        };
        assert!(host.set_env(dark).theme);
        assert_eq!(*host.theme(), Theme::DARK);
        assert_ne!(host.ui.damage().len(), 0);
        host.ui.clear_damage();
        // Reduced motion and transparency off change no pixel.
        let calm = gui::env::Env {
            animations: false,
            transparency: false,
            ..dark
        };
        assert_eq!(host.set_env(calm), Restyle::default());
        assert_eq!(host.ui.motion(), Motion::REDUCED);
        assert_eq!(host.ui.damage().len(), 0);
        // The text size (§12 item 7), in percent: a new size repaints, the same one doesn't, and
        // an unread one (0) is 100 %.
        let large = gui::env::Env {
            text_scale: 175,
            ..calm
        };
        assert_eq!(host.set_env(large), Restyle::default());
        assert!((host.ui.text_scale() - 1.75).abs() < 1e-6);
        assert_ne!(host.ui.damage().len(), 0);
        host.ui.clear_damage();
        host.set_env(large);
        assert_eq!(host.ui.damage().len(), 0);
        host.set_env(calm);
        assert!((host.ui.text_scale() - 1.0).abs() < 1e-6);
        host.ui.clear_damage();
        // High contrast: the system's colors, whatever the app mode.
        let hc = gui::env::Env {
            high_contrast: true,
            ..calm
        };
        assert!(host.set_env(hc).theme);
        assert_eq!(host.theme().scheme(), Scheme::HighContrast);
        assert_eq!(
            host.theme().color(crate::Tone::Accent),
            Color::hex(0x00_78D7)
        );
        // WinPE says so, whatever else holds.
        let pe = gui::env::Env { winpe: true, ..hc };
        host.set_env(pe);
        assert_eq!(host.materials(), Materials::Solid(SolidReason::WinPe));
    }

    /// TD-0009 §5.2: a composed window on hardware shows glass and asks for Mica; switching
    /// *Transparency effects* off goes solid live, and a lost device for WARP stays solid.
    #[test]
    fn a_composed_window_goes_glass_and_back_live() {
        let mut host = Host::new(Counter::default(), Box::new(FakeText), GlassPref::Auto);
        host.ui.set_viewport(Size { w: 200.0, h: 100.0 });
        let hardware = Presenter {
            composed: true,
            hardware: true,
            device_lost: false,
        };
        assert_eq!(host.set_presenter(hardware), Restyle::default());
        let env = gui::env::Env {
            build: 26_100,
            transparency: true,
            animations: true,
            ..gui::env::Env::default()
        };
        host.ui.clear_damage();
        let glass = Restyle {
            theme: true,
            glass: Some(true),
        };
        assert_eq!(host.set_env(env), glass);
        assert_eq!(
            host.materials(),
            Materials::Glass {
                in_app_acrylic: true
            }
        );
        assert_eq!(*host.theme(), Theme::LIGHT.glass());
        assert_ne!(host.ui.damage().len(), 0, "the new theme repaints");
        let solid = Restyle {
            theme: true,
            glass: Some(false),
        };
        let opaque = gui::env::Env {
            transparency: false,
            ..env
        };
        assert_eq!(host.set_env(opaque), solid);
        assert_eq!(*host.theme(), Theme::LIGHT);
        assert_eq!(host.set_env(env), glass);
        // Hardware lost for WARP: solid until the window is opened again.
        let warp = Presenter {
            hardware: false,
            device_lost: true,
            ..hardware
        };
        assert_eq!(host.set_presenter(warp), solid);
        assert_eq!(host.materials(), Materials::Solid(SolidReason::DeviceLost));
        // Forced glass (G1) composes on WARP.
        let mut forced = Host::new(Counter::default(), Box::new(FakeText), GlassPref::Force);
        forced.set_presenter(Presenter {
            hardware: false,
            ..hardware
        });
        assert_eq!(forced.set_env(env), glass);
        assert_eq!(
            forced.materials(),
            Materials::Glass {
                in_app_acrylic: false
            }
        );
    }

    #[test]
    fn a_window_composes_only_where_glass_can_show() {
        let env = gui::env::Env {
            build: GLASS_BUILD,
            ..gui::env::Env::default()
        };
        assert_eq!(compose_for(&env, GlassPref::Auto), Compose::Hardware);
        // Off may become Auto in Settings while the window is open.
        assert_eq!(compose_for(&env, GlassPref::Off), Compose::Hardware);
        assert_eq!(compose_for(&env, GlassPref::Force), Compose::Any);
        let old = gui::env::Env {
            build: GLASS_BUILD - 1,
            ..env
        };
        let pe = gui::env::Env { winpe: true, ..env };
        for env in [old, pe] {
            for pref in [GlassPref::Auto, GlassPref::Force] {
                assert_eq!(compose_for(&env, pref), Compose::Never);
            }
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    struct SizesMsg(crate::TableEvent);

    /// A table of one program: its size and the day it was installed (2026-11-06).
    struct Sizes;

    const DAY: UnixMillis = UnixMillis(1_793_923_200_000);

    const SIZE_COLUMNS: [crate::Column<'static>; 2] =
        [sizes_column(0, "Size"), sizes_column(1, "Installed")];

    const fn sizes_column(id: u16, header: &'static str) -> crate::Column<'static> {
        crate::Column {
            id: crate::ColumnId(id),
            header,
            width: crate::Track::Fixed(120.0),
            min: 64.0,
            align: crate::Align::Start,
            mono: false,
            sort: None,
            hideable: true,
        }
    }

    impl Model for Sizes {
        type Msg = SizesMsg;

        fn view(&self, cx: &mut Cx<'_, SizesMsg>) {
            let table = crate::Table {
                rows: 1,
                lines: crate::RowLines::One,
                groups: &[],
                columns: &SIZE_COLUMNS,
                widths: &[],
                hidden: &[],
                sorted: None,
                sort_status: [""; 2],
                checks: None,
                current: None,
                status: None,
                context: false,
                on: SizesMsg,
            };
            cx.table(
                Element::table(Key::name("t")).style(crate::Style {
                    height: crate::Dim::Fixed(150.0),
                    ..crate::Style::default()
                }),
                &table,
                |_, cells| {
                    cells.size(Bytes(1_536));
                    cells.date(DAY);
                    crate::Row {
                        key: crate::RowKey(0),
                        check: None,
                        locked: "",
                    }
                },
            );
        }

        fn update(&mut self, _: SizesMsg) {}

        fn size_units(&self) -> SizeUnits {
            SizeUnits::new(["{} B", "{} KB", "{} MB", "{} GB", "{} TB", "{} PB", "{} EB"])
        }
    }

    /// T2/T3 (TD-0009 A2.5, slice 5b3): a table's values read in the user's formats from the
    /// first settings, with the app's unit labels; the formats are read again only when their
    /// stamp changes.
    #[test]
    fn a_table_s_values_read_in_the_user_s_formats() {
        let mut host = Host::new(Sizes, Box::new(FakeText), GlassPref::Auto);
        host.ui.set_viewport(Size { w: 400.0, h: 200.0 });
        let env = gui::env::Env {
            locale: 1,
            ..gui::env::Env::default()
        };
        host.set_env(env);
        host.build();
        let cell = |host: &Host<Sizes>, col: u64| {
            let path = [
                Key::name("t"),
                crate::TABLE_BODY,
                Key::index(0),
                Key::index(col),
            ];
            let id = host.ui.find(&path).expect("a cell");
            host.ui.info(id).expect("live").text.to_owned()
        };
        let user = gui::locale::Locale::user();
        let mut day = String::new();
        user.date(DAY, &mut day);
        assert_eq!(cell(&host, 0), format!("1{}50 KB", user.decimal()));
        assert_eq!(cell(&host, 1), day);
        let generation = host.ui.formats_generation;
        host.set_env(env);
        assert_eq!(host.ui.formats_generation, generation, "the same formats");
        host.set_env(gui::env::Env { locale: 2, ..env });
        assert_ne!(host.ui.formats_generation, generation, "new formats");
    }
}
