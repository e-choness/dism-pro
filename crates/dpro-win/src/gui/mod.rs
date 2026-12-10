//! The GUI's Win32 platform (TD-0009 §5.1; feature `gui`): a top-level window and its message loop,
//! its two presenters, the animation timer, DirectWrite text, and the probes G1 measures with.
//!
//! The boundary has no `dpro-ui` types, because layers point down; `dpro-ui`'s `platform` module
//! adapts it. A [`Handler`] gets [`Event`]s and paints [`Frame`]s, and the window presents them.
//!
//! - **Presenting.** The handler names what it damaged with [`WindowCx::invalidate`]. On `WM_PAINT`
//!   it paints that into the canvas ([`Handler::paint`]), premultiplied BGRA, and the window
//!   presents it. Which presenter is chosen once, when the window is made ([`Compose`]), and the
//!   handler hears which ([`Event::Presenter`]):
//!   - **GDI.** The canvas is a top-down 32-bit DIB section, so the toolkit paints straight into
//!     the memory GDI copies from: no conversion and no staging copy. The window copies each
//!     rectangle of the update region to the screen. A region the system invalidated (an uncovered
//!     window) is copied from the canvas, which still holds it, without asking the handler.
//!   - **Composition** (`compose`): the canvas is uploaded into a `DirectComposition` swap chain,
//!     which DWM composes over the system backdrop ([`WindowCx::set_backdrop`]), so pixels the
//!     handler leaves translucent show Mica. Only damage is uploaded. A lost device is rebuilt,
//!     on WARP after a second loss within a minute.
//! - **Frames.** While the handler wants frames ([`WindowCx::want_frames`], animations running), a
//!   16 ms timer sends [`Event::Frame`]. The timer is killed when they stop, so a settled window
//!   has no timer and its thread sleeps in `GetMessageW` (U6).
//! - **DPI.** The process is per-monitor DPI aware (v2) through its manifest. Positions and sizes
//!   are physical pixels, and [`Event::Dpi`] says when the scale changes.
//! - **Text.** [`text::Text`] lays out with DirectWrite and rasterizes glyph coverage, which the
//!   handler blends into its frame.
//! - **UI Automation** through `accesskit_windows`, which answers clients from its own copy of the
//!   handler's tree. The first request (`WM_GETOBJECT`) asks [`Handler::a11y_tree`]; after every
//!   event the window asks [`Handler::a11y_update`] for the changes. Clients' requests (Invoke,
//!   Toggle, Select, Focus) arrive on UI Automation's threads; they are queued, the window is woken
//!   with one posted message, and they reach [`Handler::a11y_action`] on the UI thread.
//! - **Environment.** [`Event::Env`] gives Windows' look-and-motion settings ([`env::Env`]) at
//!   creation and whenever one of them changes, so the handler re-themes live (TD-0009 §5.2).
//! - **Text input.** Typed characters come as [`Event::Char`] after their key (`TranslateMessage`
//!   runs in the loop; an input method's result arrives the same way). The handler reads and
//!   writes the clipboard's text through [`WindowCx`], asks for a one-shot [`Event::Wake`] to
//!   blink a caret ([`WindowCx::wake_after`]), and picks the pointer's shape
//!   ([`Handler::cursor`]).
//! - **Popups** (TD-0009 amendment A1): menus, a dropdown's list and tooltips are windows of their
//!   own, owned by the main window, on its thread, each with its own canvas, presenter and UI
//!   Automation adapter. The one handler serves them all: events, paints and trees say which
//!   [`Surface`] they're for. The handler opens and closes them through [`WindowCx::show_popup`]
//!   and [`WindowCx::hide_popup`], which take effect once it returns. Menus and lists take
//!   activation and keyboard focus, and the main window keeps its active frame meanwhile;
//!   tooltips take neither, nor clicks. A popup that must close (a click outside it, another
//!   window activated, the main window moving) sends [`Event::Dismiss`]. One hidden window per
//!   kind is kept, so opening again creates nothing.
//! - **Picking a path** (TD-0009 A3.5 (12), slice 6e): the handler asks for the system's file
//!   dialog with [`WindowCx::pick`]; the window runs it once the handler has returned, and the
//!   answer comes back through [`Handler::picked`] ([`file_dialog`]).
//! - **Waking** (§5.3): work finished on another thread wakes the window's with a [`Waker`], and
//!   the handler hears [`Event::Wake`].

mod a11y;
mod clipboard;
mod compose;
pub mod env;
pub mod file_dialog;
pub mod locale;
mod lru;
pub mod probe;
pub mod text;
mod wake;
mod window;

pub use a11y::{Activity, Notice, NoticeKind};
pub use accesskit;
pub use accesskit_windows::{Realize, Realized};
pub use compose::Compose;
pub use wake::Waker;
pub use window::{Window, WindowCx};

/// How a window puts its frames on screen (TD-0009 §5.2), as [`Event::Presenter`] reports it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Presenter {
    /// `DirectComposition`, over the system backdrop; otherwise GDI, which is always opaque.
    pub composed: bool,
    /// Composed on a hardware device, not WARP.
    pub hardware: bool,
    /// A lost device moved the window to WARP: a second loss within a minute, or no hardware
    /// device to rebuild on.
    pub device_lost: bool,
}

/// The system backdrop DWM draws behind a composed window's client area (ADR-0007).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Backdrop {
    /// None: the solid materials, which paint the client area opaque.
    #[default]
    None,
    /// Mica, the main window's glass.
    Mica,
    /// Desktop acrylic for transient windows (`DWMSBT_TRANSIENTWINDOW`): a popup's glass.
    Transient,
}

/// What kind of window a popup is (TD-0009 A1.5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PopupKind {
    /// A menu: activates and takes keyboard focus.
    Menu,
    /// A dropdown's list: activates and takes keyboard focus.
    List,
    /// A tooltip: never activates, never takes focus, and clicks pass through it.
    Tooltip,
    /// The command palette (TD-0009 A3.5 (3)): activates and takes keyboard focus; a click
    /// outside it or losing activation dismisses it.
    Palette,
    /// A job's toast (A3.5 (7)): never activates on show or click, takes clicks, and stays when
    /// the owner loses activation; only [`WindowCx::activate`] (F6) gives it the keyboard.
    Toast,
    /// A dialog over the owner (A3.5 (13)): activates and takes keyboard focus, and isn't
    /// dismissed by a click outside it or losing activation; clicks on the owner are eaten.
    Dialog,
}

impl PopupKind {
    pub(crate) const ALL: [Self; 6] = [
        Self::Menu,
        Self::List,
        Self::Tooltip,
        Self::Palette,
        Self::Toast,
        Self::Dialog,
    ];

    pub(crate) const fn index(self) -> usize {
        match self {
            Self::Menu => 0,
            Self::List => 1,
            Self::Tooltip => 2,
            Self::Palette => 3,
            Self::Toast => 4,
            Self::Dialog => 5,
        }
    }
}

/// Which of a window's surfaces an event, a paint or a tree is for: the window itself, or one
/// of its popups.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Surface {
    #[default]
    Main,
    Popup(PopupKind),
}

/// A size in physical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SizePx {
    pub w: u32,
    pub h: u32,
}

/// A point in physical pixels, relative to the client area's top left.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PointPx {
    pub x: i32,
    pub y: i32,
}

/// A rectangle in physical pixels, half-open: `[x0, x1) × [y0, y1)`, like `RECT`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RectPx {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

/// Modifier keys held during a key event.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "one flag per modifier key, as Windows reports them"
)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub win: bool,
}

/// What the window tells its [`Handler`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    PointerMove(PointPx),
    /// The primary button went down; the window captures the pointer until it goes up. `mods` are
    /// the Shift and Ctrl Windows sends with it (and Alt and Windows as they are), and `double` says
    /// it's the second press of a double-click: within the double-click time and rectangle of the
    /// press before, which wasn't one itself (Windows' own count, without `CS_DBLCLKS`).
    PointerDown {
        at: PointPx,
        mods: Mods,
        double: bool,
    },
    PointerUp(PointPx),
    /// The pointer left the client area.
    PointerLeave,
    /// A key went down (auto-repeat included) or up, by virtual-key code.
    Key {
        vk: u16,
        down: bool,
        mods: Mods,
    },
    /// A typed character (`WM_CHAR`), after its key; a surrogate pair comes as one character, and
    /// an unpaired surrogate not at all. Control characters come too (Backspace is U+0008).
    Char(char),
    /// The client area's size. Sent before the first paint, and the canvas is new and blank each
    /// time, so the handler damages all of it.
    Resize(SizePx),
    /// The window's DPI (96 is 100 %). Sent before the first [`Event::Resize`] and whenever the
    /// window moves to a monitor with another scale; the new size follows.
    Dpi(u32),
    /// Keyboard focus came to the window, or left it.
    Focus(bool),
    /// How the window presents. Sent first, before [`Event::Env`], and again when a lost device
    /// changes it.
    Presenter(Presenter),
    /// Windows' settings for how the window looks and moves. Sent before [`Event::Dpi`], then
    /// whenever any of them changes.
    Env(env::Env),
    /// The frame timer fired: advance the animations.
    Frame,
    /// The time [`WindowCx::wake_after`] asked for came.
    Wake,
    /// The user asked to close the window. It closes when the handler calls [`WindowCx::close`].
    /// From a popup (Alt+F4 in a menu), the popup should close.
    Close,
    /// A context menu was asked for (`WM_CONTEXTMENU`): a right-click at a point in the client
    /// area, or the keyboard (`None`: Shift+F10, the Menu key).
    ContextMenu(Option<PointPx>),
    /// The wheel turned (`WM_MOUSEWHEEL`, `WM_MOUSEHWHEEL`) with the pointer at a point in this
    /// surface's client area: `delta` in 120ths of a notch, positive away from the user, or with
    /// `horizontal` to the right. It goes to the surface under the pointer, whichever window
    /// Windows sent it to (the one under the pointer, or with *Scroll inactive windows* off the
    /// focused one); one outside them all reaches nobody.
    Wheel {
        delta: i32,
        horizontal: bool,
        at: PointPx,
    },
    /// The popup this event is for must close: a click outside it, another window activated, the
    /// main window moving, resizing, minimizing or changing DPI, or its presenter lost. The
    /// handler hides it ([`WindowCx::hide_popup`]).
    Dismiss,
    /// A volume arrived or left (`WM_DEVICECHANGE` for `DBT_DEVTYP_VOLUME`, which Windows sends
    /// every top-level window): a disk plugged in, a VHD attached, media inserted (TD-0009 A5.5).
    Volumes,
    /// Back (`true`) or Forward: the mouse's side buttons or a keyboard's browser keys
    /// (`WM_APPCOMMAND`'s `APPCOMMAND_BROWSER_BACKWARD` and `_FORWARD`, TD-0009 A5.4). Return
    /// `true` if it was used; otherwise Windows offers it to the parent.
    History(bool),
    /// The session is ending though a shutdown block was set ([`WindowCx::block_shutdown`]):
    /// cancel what runs. The process ends soon after this returns.
    EndSession,
}

/// The canvas for one paint: the window's pixels, premultiplied BGRA (`0xAARRGGBB`), row after row
/// with no padding. It keeps its pixels between paints, so only damage needs painting.
pub struct Frame<'a> {
    pub pixels: &'a mut [u32],
    pub size: SizePx,
    /// The window or popup it's the canvas of.
    pub surface: Surface,
}

impl std::fmt::Debug for Frame<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Frame")
            .field("size", &self.size)
            .field("surface", &self.surface)
            .finish_non_exhaustive()
    }
}

/// The pointer's shape over the client area.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Cursor {
    #[default]
    Arrow,
    /// The I-beam, over text that can be selected or edited.
    IBeam,
    /// The left-right arrows, over a column's divider and while it's dragged.
    SizeWE,
}

/// The application side of a [`Window`]. It must not pump messages (no modal loop) while it
/// handles an event: an event that arrives meanwhile is dropped.
pub trait Handler {
    /// Handles one event, and says whether it used it: a key it didn't use goes on to the system
    /// (Alt+F4, Alt+Space, F10). Damage goes to [`WindowCx::invalidate`] and is painted in
    /// [`Handler::paint`].
    fn event(&mut self, event: Event, cx: &mut WindowCx<'_>) -> bool;

    /// Paints what the handler damaged into the canvas; the window presents it after.
    fn paint(&mut self, frame: &mut Frame<'_>);

    /// The pointer's shape where it is, as of the last event: asked on `WM_SETCURSOR` and after
    /// every pointer move.
    fn cursor(&self) -> Cursor {
        Cursor::Arrow
    }

    /// What `p`, in the client area, is in a [custom frame](WindowOptions::custom_frame)'s title
    /// bar: asked on every `WM_NCHITTEST` there, so it must be cheap. Not asked while the handler
    /// handles an event (a nested message); the point is the client's then.
    fn hit_test(&self, p: PointPx) -> NcHit {
        let _ = p;
        NcHit::Client
    }

    /// The whole accessibility tree of `surface`, for a UI Automation client's first request
    /// there. From then on the window asks [`a11y_update`](Self::a11y_update) after every event.
    /// `None` serves an empty window until the next event, which then asks for the tree again.
    fn a11y_tree(&mut self, surface: Surface) -> Option<accesskit::TreeUpdate> {
        let _ = surface;
        None
    }

    /// What changed in `surface`'s tree since its tree or its last update; `None` if nothing a
    /// client sees did.
    fn a11y_update(&mut self, surface: Surface) -> Option<accesskit::TreeUpdate> {
        let _ = surface;
        None
    }

    /// A client's request (Invoke, Toggle, Select, Focus, Expand, Collapse), on the UI thread,
    /// for the surface [`WindowCx::surface`] names. Requests for nodes gone since are the
    /// handler's to ignore.
    fn a11y_action(&mut self, request: &accesskit::ActionRequest, cx: &mut WindowCx<'_>) {
        let _ = (request, cx);
    }

    /// A client asked for a table's row that isn't in the tree (TD-0009 A2.5): build it, scrolled
    /// into view, or search the table's view for a row by name and build the one found. On the UI
    /// thread, while the client's thread waits; the window serves the tree update this makes
    /// before the client looks again. [`Realized::Unavailable`] if the handler has no such table.
    fn a11y_realize(&mut self, request: &Realize, cx: &mut WindowCx<'_>) -> Realized {
        let _ = (request, cx);
        Realized::Unavailable
    }

    /// The notices waiting for a screen reader, oldest first, into `out` (TD-0009 A4.5). Asked
    /// after every event, once a client has asked for the tree, and only for [`Surface::Main`]:
    /// the window raises them on its root, after the tree update. Popups never raise one.
    fn a11y_notices(&mut self, surface: Surface, out: &mut Vec<Notice>) {
        let _ = (surface, out);
    }

    /// The answer to the pick the handler asked for with [`WindowCx::pick`] (TD-0009 A3.5
    /// (12)): the path, `Ok(None)` if the user cancelled, or why there's none. Comes after the
    /// event that asked, once the dialog closed; [`file_dialog::PickError::Unavailable`] at once
    /// where there's no system dialog.
    fn picked(&mut self, picked: file_dialog::Picked, cx: &mut WindowCx<'_>) {
        let _ = (picked, cx);
    }
}

/// What a point of a custom-frame window's client area is (TD-0009 A5.5): the handler's answer
/// to `WM_NCHITTEST` there. Windows drags, double-clicks and snaps on [`Caption`](Self::Caption),
/// and shows snap layouts over [`Maximize`](Self::Maximize).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NcHit {
    /// The page's own: it gets pointer events.
    #[default]
    Client,
    /// The title bar's drag area.
    Caption,
    Minimize,
    /// Maximize, or Restore while maximized.
    Maximize,
    Close,
}

/// What the handler may ask of the main window's frame ([`WindowCx::window_cmd`]), as the caption
/// buttons do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowCmd {
    Minimize,
    /// Maximize, or restore while maximized; Windows' animation and snap state stay.
    ToggleMaximize,
    /// As the frame's Close: the handler hears [`Event::Close`].
    Close,
}

/// How a [`Window`] starts.
#[derive(Clone, Copy, Debug)]
pub struct WindowOptions<'a> {
    pub title: &'a str,
    /// The client area, in pixels at 100 % scale; the window scales it to its monitor's DPI.
    pub size: (u32, u32),
    /// The smallest client area the user can size it to, at 100 % scale.
    pub min_size: (u32, u32),
    /// Which presenters it may use.
    pub compose: Compose,
    /// The handler draws the title bar (TD-0009 A5.5): the client area takes the caption's place,
    /// the sides and bottom keep the system's resize borders, and [`Handler::hit_test`] says
    /// where the caption and its buttons are.
    pub custom_frame: bool,
    /// Where the window was last closed ([`WindowCx::placement`]): it opens there again if a
    /// 100 × 52 epx strip of its title bar would lie in a monitor's work area, scaled if that
    /// monitor's DPI changed, and maximized if it was. Otherwise, or `None`, at `size` where
    /// Windows puts it (TD-0009 A5.5).
    pub placement: Option<WindowPlacement>,
}

/// A main window's last normal-state rectangle and whether it was maximized (TD-0009 A5.3,
/// A5.5): the rectangle the window tracks from `WM_WINDOWPOSCHANGED` in screen coordinates,
/// physical pixels at `dpi`, never `rcNormalPosition`, which is in workspace coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WindowPlacement {
    /// Left, top, right, bottom: the window's rectangle, its frame included.
    pub normal: [i32; 4],
    pub maximized: bool,
    pub dpi: u16,
}

/// Shows a modal error message with an OK button and no owner, for a GUI that can't start
/// (TD-0009 A5.10 item 9: no DirectWrite). Returns once the user dismisses it; does nothing if
/// a string holds a NUL.
pub fn error_box(title: &str, text: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    let (Ok(title), Ok(text)) = (
        crate::wide::WideCString::new(title),
        crate::wide::WideCString::new(text),
    ) else {
        return;
    };
    // SAFETY: both strings are NUL-terminated and outlive the call; no owner window is allowed.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR,
        )
    };
}
