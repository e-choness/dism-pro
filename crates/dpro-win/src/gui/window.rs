//! The top-level window, its message loop and its presenters (TD-0009 §5.1, §5.2).
//!
//! **Presenter.** [`Window::new`] makes the devices [`Compose`] allows before the window, because
//! a composed window needs `WS_EX_NOREDIRECTIONBITMAP` from creation, and GDI can't draw such a
//! window. Without devices it makes a GDI window. If the swap chain can't be shown in the new
//! window, that window is destroyed and a GDI one made for the same handler. A composed window's
//! canvas is plain memory; a GDI window's is the DIB. A lost device is rebuilt in the same window
//! (TD-0009 §5.2), and the handler hears the new [`Presenter`].
//!
//! **Ownership.** [`Window::new`] boxes the window's [`State`] and hands it to the window at
//! `WM_NCCREATE` (`GWLP_USERDATA`). The state is freed after `WM_NCDESTROY`. Only shared references
//! to it exist, and everything that changes is a cell, so the window procedure may be re-entered:
//! `DestroyWindow`, `SetWindowPos` and the modal move/size loop all call it again before they
//! return. A depth count keeps the state alive until the outermost call into it returns, so a
//! window destroyed in the middle of handling a message never frees memory a caller still uses.
//!
//! **UI Automation.** The adapter is made before the window shows, as `accesskit_windows`
//! requires. Answering `WM_GETOBJECT` and raising UI Automation events can both bring a nested
//! `WM_GETOBJECT`, so both happen with nothing borrowed.
//!
//! **Environment.** At `WM_CREATE` the window subscribes to session changes (remote desktop) and to
//! battery saver, the two signals that aren't broadcast to every window, and unsubscribes at
//! `WM_DESTROY`. Every signal re-reads the [`Env`]; only a changed one reaches the handler, so the
//! bursts of `WM_SETTINGCHANGE` that one switch in Settings sends cost no repaint.

use std::{
    cell::{Cell, RefCell},
    fmt,
    ptr::{null, null_mut},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use accesskit_windows::Adapter;
use windows::Win32::UI::Accessibility::{IRawElementProviderSimple, UiaReturnRawElementProvider};

use windows_sys::{
    Win32::{
        Foundation::{
            ERROR_CLASS_ALREADY_EXISTS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, POINT,
            RECT, WPARAM,
        },
        Graphics::{
            Dwm::{
                DWMSBT_MAINWINDOW, DWMSBT_NONE, DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE,
                DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute,
            },
            Gdi::{
                BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, BitBlt, CreateCompatibleDC,
                CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, EndPaint, GdiFlush,
                HBITMAP, HDC, HGDIOBJ, InvalidateRect, PAINTSTRUCT, SRCCOPY, ScreenToClient,
                SelectObject,
            },
        },
        System::{
            LibraryLoader::GetModuleHandleW,
            Power::{
                HPOWERNOTIFY, RegisterPowerSettingNotification, UnregisterPowerSettingNotification,
            },
            RemoteDesktop::{
                NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification,
                WTSUnRegisterSessionNotification,
            },
        },
        UI::{
            HiDpi::{
                AdjustWindowRectExForDpi, GetDpiForSystem, GetDpiForWindow, GetSystemMetricsForDpi,
            },
            Input::KeyboardAndMouse::{
                GetDoubleClickTime, GetKeyState, ReleaseCapture, SetCapture, TME_LEAVE,
                TME_NONCLIENT, TRACKMOUSEEVENT, TrackMouseEvent, VK_CONTROL, VK_LWIN, VK_MENU,
                VK_RWIN, VK_SHIFT,
            },
            WindowsAndMessaging::{
                CREATESTRUCTW, CW_USEDEFAULT, CreateWindowExW, DBT_DEVICEARRIVAL,
                DBT_DEVICEREMOVECOMPLETE, DBT_DEVTYP_VOLUME, DEV_BROADCAST_HDR,
                DEVICE_NOTIFY_WINDOW_HANDLE, DefWindowProcW, DestroyWindow, DispatchMessageW,
                GWLP_USERDATA, GetClientRect, GetMessageTime, GetMessageW, GetSystemMetrics,
                GetWindowLongPtrW, HCURSOR, HTCAPTION, HTCLIENT, HTCLOSE, HTMAXBUTTON, HTMINBUTTON,
                HTTOP, HTTOPLEFT, HTTOPRIGHT, IDC_ARROW, IDC_IBEAM, IDC_SIZEWE, IsZoomed,
                KillTimer, LoadCursorW, MINMAXINFO, MSG, NCCALCSIZE_PARAMS, PBT_POWERSETTINGCHANGE,
                PostMessageW, PostQuitMessage, RegisterClassExW, SC_MAXIMIZE, SC_MINIMIZE,
                SC_RESTORE, SIZE_MINIMIZED, SM_CXDOUBLECLK, SM_CXPADDEDBORDER, SM_CYDOUBLECLK,
                SM_CYFRAME, SW_SHOWNORMAL, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
                SWP_NOSIZE, SWP_NOZORDER, SetCursor, SetTimer, SetWindowLongPtrW, SetWindowPos,
                ShowWindow, TranslateMessage, WM_CAPTURECHANGED, WM_CHAR, WM_CLOSE, WM_CREATE,
                WM_DESTROY, WM_DEVICECHANGE, WM_DPICHANGED, WM_DWMCOMPOSITIONCHANGED,
                WM_ERASEBKGND, WM_GETMINMAXINFO, WM_GETOBJECT, WM_KEYDOWN, WM_KEYUP, WM_KILLFOCUS,
                WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MOUSEHWHEEL, WM_MOUSEMOVE,
                WM_MOUSEWHEEL, WM_NCCALCSIZE, WM_NCCREATE, WM_NCDESTROY, WM_NCHITTEST,
                WM_NCLBUTTONDBLCLK, WM_NCLBUTTONDOWN, WM_NCLBUTTONUP, WM_NCMOUSEMOVE, WM_PAINT,
                WM_POWERBROADCAST, WM_RBUTTONDOWN, WM_SETCURSOR, WM_SETFOCUS, WM_SETTINGCHANGE,
                WM_SIZE, WM_SYSCOLORCHANGE, WM_SYSCOMMAND, WM_SYSKEYDOWN, WM_SYSKEYUP,
                WM_THEMECHANGED, WM_TIMECHANGE, WM_TIMER, WM_WTSSESSION_CHANGE, WM_XBUTTONDOWN,
                WNDCLASS_STYLES, WNDCLASSEXW, WS_EX_NOREDIRECTIONBITMAP, WS_OVERLAPPEDWINDOW,
            },
        },
    },
    core::{BOOL, HRESULT, w},
};

use super::{
    Backdrop, Cursor, Event, Frame, Handler, Mods, NcHit, PointPx, PopupKind, Presenter, Realized,
    RectPx, SizePx, Surface, WindowCmd, WindowOptions, WindowPlacement,
    a11y::{Initial, Realizing, Requests, ToUiThread, WM_APP_A11Y, WM_APP_REALIZE},
    clipboard,
    compose::{Composer, Device, Gpu, Rects, after_loss},
    env::{Env, GUID_POWER_SAVING_STATUS, WM_APP_ENV, Watch},
    file_dialog::{Pending, Pick},
    probe,
    wake::{WM_APP_WAKE, Waker, Wakes},
};
use crate::{
    error::{Result, last_os_error},
    wide::WideCString,
};

mod popup;

use popup::Popups;

const CLASS: *const u16 = w!("dismpro.window");
const FRAME_TIMER: usize = 1;
/// One frame at 60 Hz, rounded down: `SetTimer`'s resolution is the system tick anyway.
const FRAME_MS: u32 = 16;
/// A presenter rebuild that comes sooner than [`REBUILD_GAP`] after the last one waits on this
/// timer, so a device that fails at once costs a rebuild a second, not one per paint.
const REBUILD_TIMER: usize = 2;
const REBUILD_GAP: Duration = Duration::from_secs(1);
/// The one-shot timer behind [`WindowCx::wake_after`].
const WAKE_TIMER: usize = 3;
/// The DPI that is 100 %.
const BASE_DPI: u32 = 96;
/// `WinUser.h`'s value; windows-sys files it under `Win32_UI_Controls`, a large feature for one
/// constant.
const WM_MOUSELEAVE: u32 = 0x02A3;
/// `WinUser.h`'s value, filed with [`WM_MOUSELEAVE`].
const WM_NCMOUSELEAVE: u32 = 0x02A2;
/// `WM_APPCOMMAND`: a command key or button, such as the mouse's back button.
const WM_APPCOMMAND: u32 = 0x0319;
/// `APPCOMMAND_BROWSER_BACKWARD` and `_FORWARD`, in `WM_APPCOMMAND`'s high word.
const APPCOMMAND_BROWSER_BACKWARD: usize = 1;
const APPCOMMAND_BROWSER_FORWARD: usize = 2;
/// `WM_WINDOWPOSCHANGED`: the window moved or was sized.
const WM_WINDOWPOSCHANGED: u32 = 0x0047;
/// `WM_QUERYENDSESSION`: may the session end?
const WM_QUERYENDSESSION: u32 = 0x0011;
/// `WM_ENDSESSION`: the session ends (`wParam` TRUE) or doesn't.
const WM_ENDSESSION: u32 = 0x0016;

/// `uxtheme.h`'s `MARGINS`, which windows-sys also files under `Win32_UI_Controls`.
#[repr(C)]
struct Margins {
    left: i32,
    right: i32,
    top: i32,
    bottom: i32,
}

// Linked as windows-sys links dwmapi (raw-dylib, verbatim), so the import table has one entry
// for it.
#[link(name = "dwmapi.dll", kind = "raw-dylib", modifiers = "+verbatim")]
unsafe extern "system" {
    fn DwmExtendFrameIntoClientArea(hwnd: HWND, margins: *const Margins) -> HRESULT;
}

/// A top-level window that presents its [`Handler`]'s frames. `!Send`: a window belongs to the
/// thread that created it, which runs its loop.
pub struct Window {
    hwnd: HWND,
    life: Rc<Cell<Life>>,
    /// It opens maximized: its saved placement was ([`WindowOptions::placement`]).
    maximize: bool,
    /// Tests: one test's windows at a time.
    #[cfg(test)]
    _serial: serial::Serial,
}

/// Tests run on threads of their own, and under Wine (T2) another test's new window takes the
/// activation, which dismisses this test's popups as the user's click elsewhere would. Each
/// window holds one lock while its thread has any (a popup's owner already does), so the window
/// tests run one after another. T3 runs them with `--test-threads 1` for the same reason. Every
/// `file_dialog` test that enters COM takes it too (slice 6e): under Wine 10, a thread entering
/// and leaving apartments while another shows the dialog can hang both.
#[cfg(test)]
pub(super) mod serial {
    use std::{
        cell::RefCell,
        sync::{Mutex, MutexGuard, PoisonError},
    };

    static LOCK: Mutex<()> = Mutex::new(());

    thread_local! {
        /// This thread's windows, and the lock while there are any.
        static HELD: RefCell<(usize, Option<MutexGuard<'static, ()>>)> =
            const { RefCell::new((0, None)) };
    }

    #[derive(Debug)]
    pub(in crate::gui) struct Serial(());

    impl Serial {
        /// Waits for other threads' windows to go, unless this thread holds the lock already.
        pub(in crate::gui) fn take() -> Self {
            HELD.with(|held| {
                let mut held = held.borrow_mut();
                if held.0 == 0 {
                    // A failed test's poison doesn't fail the tests after it.
                    held.1 = Some(LOCK.lock().unwrap_or_else(PoisonError::into_inner));
                }
                held.0 += 1;
            });
            Self(())
        }
    }

    impl Drop for Serial {
        fn drop(&mut self) {
            HELD.with(|held| {
                let mut held = held.borrow_mut();
                held.0 -= 1;
                if held.0 == 0 {
                    held.1 = None;
                }
            });
        }
    }
}

impl fmt::Debug for Window {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Window")
            .field("hwnd", &self.hwnd)
            .field("life", &self.life.get())
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Life {
    /// `CreateWindowExW` hasn't reached `WM_NCCREATE`: the state is still [`Window::new`]'s.
    Unborn,
    Alive,
    /// `WM_NCDESTROY` came; the state is freed once nothing uses it.
    Gone,
}

impl Window {
    /// Creates the window, hidden, with its client area at `options.size` scaled to its monitor,
    /// presenting as `options.compose` allows. The handler gets [`Event::Presenter`],
    /// [`Event::Env`], [`Event::Dpi`] and [`Event::Resize`] before this returns.
    ///
    /// # Errors
    /// The title holds a NUL, or the class or window can't be created.
    pub fn new(options: &WindowOptions<'_>, handler: Box<dyn Handler>) -> Result<Self> {
        let (mut handler, mut gpu) = (handler, Gpu::open(options.compose));
        // Twice at most: a window without devices never hands the handler back.
        loop {
            match Self::create(options, handler, gpu.take())? {
                Made::Window(window) => return Ok(window),
                Made::Gdi(back) => handler = back,
            }
        }
    }

    /// The window, composed with `gpu` if given. If the swap chain can't be shown in it, it's
    /// destroyed, and the handler comes back for a GDI window.
    fn create(
        options: &WindowOptions<'_>,
        handler: Box<dyn Handler>,
        gpu: Option<Gpu>,
    ) -> Result<Made> {
        // Before the window exists: it mustn't take another test's activation.
        #[cfg(test)]
        let serial = serial::Serial::take();
        let title = WideCString::new(options.title)?;
        // SAFETY: no preconditions; a null name means this executable.
        let instance = unsafe { GetModuleHandleW(null()) };
        register_class(instance, CLASS, 0)?;
        // SAFETY: no preconditions.
        let system_dpi = unsafe { GetDpiForSystem() };
        let life = Rc::new(Cell::new(Life::Unborn));
        let composed = gpu.is_some();
        let presenter = Presenter {
            composed,
            hardware: gpu.as_ref().is_some_and(|g| !g.warp()),
            device_lost: false,
        };
        let custom = options.custom_frame;
        let state = Box::into_raw(Box::new(State {
            custom_frame: custom,
            ..State::new(
                handler,
                presenter,
                options.min_size,
                system_dpi,
                Rc::clone(&life),
            )
        }));
        let (w, h) = outer_size(options.size, system_dpi, custom);
        let ex_style = if composed {
            WS_EX_NOREDIRECTIONBITMAP
        } else {
            0
        };
        // SAFETY: the class is registered, the strings outlive the call, and `state` is a live
        // allocation the window takes at WM_NCCREATE.
        let hwnd = unsafe {
            CreateWindowExW(
                ex_style,
                CLASS,
                title.as_ptr(),
                WS_OVERLAPPEDWINDOW,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                w,
                h,
                null_mut(),
                null_mut(),
                instance,
                state.cast(),
            )
        };
        if hwnd.is_null() {
            let error = last_os_error("CreateWindowExW");
            if life.get() == Life::Unborn {
                // SAFETY: the window never took the state, so this is its only owner.
                drop(unsafe { Box::from_raw(state) });
            }
            return Err(error.into());
        }
        let mut window = Self {
            hwnd,
            life,
            maximize: false,
            #[cfg(test)]
            _serial: serial,
        };
        let maximize = place(hwnd, options, system_dpi);
        frame_changed(hwnd, custom);
        // SAFETY: hwnd is this thread's window of our class.
        unsafe { with_state(hwnd, |s| s.track_normal(hwnd)) };
        window.maximize = maximize;
        // WM_SIZE may not have come during creation.
        // SAFETY: hwnd is this thread's window of our class.
        unsafe { with_state(hwnd, |s| s.sync_size(hwnd)) };
        if let Some(gpu) = gpu {
            // SAFETY: as above.
            let shown = unsafe { with_state(hwnd, |s| s.show_swap_chain(hwnd, gpu)) };
            if shown != Some(true) {
                // SAFETY: as above. No message is being handled, so nothing holds the handler.
                if let Some(handler) = unsafe { with_state(hwnd, State::give_back) }.flatten() {
                    // Destroying the window frees its state, which now holds an inert handler.
                    drop(window);
                    return Ok(Made::Gdi(handler));
                }
            }
        } else {
            probe::presenter(false, false);
        }
        // SAFETY: as above. Not inside WM_GETOBJECT, and before the window shows, as
        // `Adapter::new` requires: UI Automation learns the window serves it before any client asks.
        unsafe {
            with_state(hwnd, |s| {
                s.requests.attach(hwnd);
                let actions = ToUiThread(Arc::clone(&s.requests));
                let realizer = Realizing(Arc::clone(&s.requests));
                let adapter =
                    Adapter::with_realizer(accesskit_windows::HWND(hwnd), false, actions, realizer);
                if let Ok(mut slot) = s.a11y.try_borrow_mut() {
                    *slot = Some(adapter);
                }
            })
        };
        Ok(Made::Window(window))
    }

    /// Shows the window, maximized if its saved placement was; its first frame paints once the
    /// loop runs.
    pub fn show(&self) {
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWMAXIMIZED;
        if self.life.get() == Life::Alive {
            let how = if self.maximize {
                SW_SHOWMAXIMIZED
            } else {
                SW_SHOWNORMAL
            };
            // SAFETY: hwnd is live.
            unsafe { ShowWindow(self.hwnd, how) };
        }
    }

    /// Runs this thread's message loop until the window is destroyed.
    ///
    /// # Errors
    /// `GetMessageW` failed.
    pub fn run(&self) -> Result<()> {
        // SAFETY: plain data; all-zero is a valid value.
        let mut msg: MSG = unsafe { std::mem::zeroed() };
        loop {
            // SAFETY: msg is a live local.
            match unsafe { GetMessageW(&raw mut msg, null_mut(), 0, 0) } {
                0 => return Ok(()),
                -1 => return Err(last_os_error("GetMessageW").into()),
                _ => {}
            }
            probe::message(msg.message);
            // SAFETY: msg is the message GetMessageW just filled.
            unsafe {
                TranslateMessage(&raw const msg);
                DispatchMessageW(&raw const msg);
            }
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        if self.life.get() == Life::Alive {
            // SAFETY: hwnd is live and belongs to this thread; a main window's popups go first.
            // WM_NCDESTROY frees the state.
            unsafe {
                with_state(self.hwnd, |s| {
                    if s.kind == Kind::Main {
                        s.destroy_popups();
                    }
                });
                DestroyWindow(self.hwnd);
            }
        }
    }
}

/// What [`Window::create`] made.
enum Made {
    Window(Window),
    /// The composed window couldn't show its swap chain and is gone; its handler, for a GDI one.
    Gdi(Box<dyn Handler>),
}

/// Holds a destroyed window's place after its handler moved to a new window.
struct Inert;

impl Handler for Inert {
    fn event(&mut self, _: Event, _: &mut WindowCx<'_>) -> bool {
        false
    }

    fn paint(&mut self, _: &mut Frame<'_>) {}
}

/// Registers a window class of this module (`dismpro.window`, or a popup's), once per process.
fn register_class(instance: HINSTANCE, name: *const u16, style: WNDCLASS_STYLES) -> Result<()> {
    let class = WNDCLASSEXW {
        cbSize: u32::try_from(size_of::<WNDCLASSEXW>()).unwrap_or(0),
        style,
        lpfnWndProc: Some(proc),
        hInstance: instance,
        // SAFETY: a system cursor, loaded by id.
        hCursor: unsafe { LoadCursorW(null_mut(), IDC_ARROW) },
        lpszClassName: name,
        // SAFETY: plain data; all-zero is a valid value for the remaining fields.
        ..unsafe { std::mem::zeroed() }
    };
    // SAFETY: the class's name is a static and its procedure lives for the process.
    if unsafe { RegisterClassExW(&raw const class) } == 0 {
        // SAFETY: no preconditions; read right after the failed call.
        if unsafe { GetLastError() } != ERROR_CLASS_ALREADY_EXISTS {
            return Err(last_os_error("RegisterClassExW").into());
        }
    }
    Ok(())
}

/// What the handler may ask of its window while it handles an event. An event for a popup gets
/// its owner's: the window's size, DPI and timers are the main window's, and the popup is reached
/// through [`surface`](Self::surface) and [`invalidate_in`](Self::invalidate_in).
pub struct WindowCx<'a> {
    /// The main window.
    hwnd: HWND,
    state: &'a State,
    surface: Surface,
}

impl fmt::Debug for WindowCx<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WindowCx")
            .field("hwnd", &self.hwnd)
            .field("surface", &self.surface)
            .finish_non_exhaustive()
    }
}

impl WindowCx<'_> {
    /// The handler changed `r` of the main window: the next `WM_PAINT` asks it to paint, then
    /// presents `r`. A popup's are [`invalidate_in`](Self::invalidate_in)'s.
    pub fn invalidate(&mut self, r: RectPx) {
        self.state.invalidate_rect(self.hwnd, r);
    }

    /// Whether the handler wants [`Event::Frame`]s, every 16 ms, until it says otherwise.
    pub fn want_frames(&mut self, on: bool) {
        if self.state.frames.get() == on {
            return;
        }
        let ok = if on {
            // SAFETY: hwnd is live; WM_TIMER comes through the loop (no callback).
            unsafe { SetTimer(self.hwnd, FRAME_TIMER, FRAME_MS, None) != 0 }
        } else {
            // SAFETY: hwnd is live; the timer is this window's.
            unsafe { KillTimer(self.hwnd, FRAME_TIMER) };
            true
        };
        self.state.frames.set(on && ok);
    }

    /// Sends [`Event::Wake`] once, `ms` milliseconds from now (the system makes it at least 10),
    /// replacing an earlier request; `None` cancels it. A caret blinks on it, and stops asking.
    pub fn wake_after(&mut self, ms: Option<u32>) {
        match ms {
            Some(ms) => {
                // SAFETY: hwnd is live; WM_TIMER comes through the loop (no callback). Setting the
                // same id again replaces the timer.
                let ok = unsafe { SetTimer(self.hwnd, WAKE_TIMER, ms, None) } != 0;
                self.state.wake.set(ok);
            }
            None => {
                if self.state.wake.replace(false) {
                    // SAFETY: hwnd is live; the timer is this window's.
                    unsafe { KillTimer(self.hwnd, WAKE_TIMER) };
                }
            }
        }
    }

    /// The clipboard's text, its first `max_units` UTF-16 code units at most; `None` if it holds
    /// none, or another window kept it open.
    #[must_use]
    pub fn clipboard_text(&self, max_units: usize) -> Option<String> {
        clipboard::read(self.hwnd, max_units)
    }

    /// Puts `text` on the clipboard. Returns whether it's there.
    pub fn set_clipboard_text(&mut self, text: &str) -> bool {
        clipboard::write(self.hwnd, text)
    }

    /// Destroys the window, and its popups, once the handler returns, ending [`Window::run`].
    pub fn close(&mut self) {
        self.state.close.set(true);
    }

    /// Does what a caption button does (TD-0009 A5.5), once the handler returns: posted, so the
    /// window's answer (its size, [`Event::Close`]) reaches the handler as events of their own.
    pub fn window_cmd(&mut self, cmd: WindowCmd) {
        let command = |sc: u32| (WM_SYSCOMMAND, WPARAM::try_from(sc).unwrap_or(0));
        let (msg, wp) = match cmd {
            WindowCmd::Minimize => command(SC_MINIMIZE),
            WindowCmd::ToggleMaximize if self.is_maximized() => command(SC_RESTORE),
            WindowCmd::ToggleMaximize => command(SC_MAXIMIZE),
            WindowCmd::Close => (WM_CLOSE, 0),
        };
        // SAFETY: hwnd is live; the message comes back through the loop.
        unsafe { PostMessageW(self.hwnd, msg, wp, 0) };
    }

    /// Sets the reason Windows shows for not ending the session while a job runs, or clears it
    /// (`None`), through `ShutdownBlockReasonCreate` and `ShutdownBlockReasonDestroy`; meanwhile
    /// `WM_QUERYENDSESSION` is answered FALSE (TD-0009 A5.5). Reasons should be short.
    pub fn block_shutdown(&mut self, reason: Option<&str>) {
        use windows_sys::Win32::System::Shutdown::{
            ShutdownBlockReasonCreate, ShutdownBlockReasonDestroy,
        };
        match reason {
            Some(reason) => {
                let wide: Vec<u16> = reason.encode_utf16().chain([0]).collect();
                // SAFETY: hwnd is live and ours; wide is NUL-terminated and outlives the call.
                unsafe { ShutdownBlockReasonCreate(self.hwnd, wide.as_ptr()) };
                self.state.shutdown_blocked.set(true);
            }
            None => {
                if self.state.shutdown_blocked.replace(false) {
                    // SAFETY: hwnd is live and ours.
                    unsafe { ShutdownBlockReasonDestroy(self.hwnd) };
                }
            }
        }
    }

    /// Whether a shutdown block reason is set ([`block_shutdown`](Self::block_shutdown)).
    #[must_use]
    pub fn shutdown_blocked(&self) -> bool {
        self.state.shutdown_blocked.get()
    }

    /// Whether the main window is maximized, for its Maximize button's Restore look.
    #[must_use]
    pub fn is_maximized(&self) -> bool {
        // SAFETY: hwnd is live.
        unsafe { IsZoomed(self.hwnd) != 0 }
    }

    /// The main window's placement now: its last normal rectangle, whether it's maximized, and
    /// its DPI. Saved at close, it's where [`WindowOptions::placement`] opens it next time.
    #[must_use]
    pub fn placement(&self) -> WindowPlacement {
        WindowPlacement {
            normal: self.state.normal.get(),
            maximized: self.is_maximized(),
            dpi: u16::try_from(self.state.dpi.get()).unwrap_or(96),
        }
    }

    /// The main window's DPI; 96 is 100 %.
    #[must_use]
    pub fn dpi(&self) -> u32 {
        self.state.dpi.get()
    }

    /// The main window's client area, in physical pixels.
    #[must_use]
    pub fn size(&self) -> SizePx {
        self.state.size.get()
    }

    /// Windows' settings as the handler last heard them ([`Event::Env`]).
    #[must_use]
    pub fn env(&self) -> Env {
        self.state.env.get()
    }

    /// How the window presents, as [`Event::Presenter`] last said.
    #[must_use]
    pub fn presenter(&self) -> Presenter {
        self.state.presenter.get()
    }

    /// The system backdrop behind the client area, for the materials the handler paints: Mica
    /// under glass, none under solid. A GDI window is opaque and has none, so it ignores this.
    pub fn set_backdrop(&mut self, backdrop: Backdrop) {
        self.state.backdrop.set(backdrop);
        if self.state.composed {
            apply_backdrop(self.hwnd, backdrop);
        }
    }

    /// Asks for the system's file dialog (TD-0009 A3.5 (12)): the window shows it, modal to
    /// itself, once the handler has returned, and the answer comes back through
    /// [`Handler::picked`]. Returns false, asking nothing, while another pick is asked for or up.
    pub fn pick(&mut self, pick: &Pick<'_>) -> bool {
        self.state.picks.request(pick)
    }

    /// From now on this window answers every pick
    /// [`Unavailable`](super::file_dialog::PickError::Unavailable) at once, without COM, as a
    /// `WinPE` without the dialog does: the model opens the in-app picker. For a host whose model
    /// wants the in-app picker on a Windows that has the dialog (the picker probe, the fallback's
    /// tests; A3.10 item 9's switch, if one comes). The answer's code is
    /// `HRESULT_FROM_WIN32(ERROR_NOT_SUPPORTED)` from `WindowCx::without_file_dialog`, unless the
    /// dialog was found unavailable already.
    pub fn without_file_dialog(&mut self) {
        self.state.picks.refuse();
    }

    /// A [`Waker`] for this window: another thread wakes it with one, and the handler hears
    /// [`Event::Wake`] (TD-0009 §5.3).
    #[must_use]
    pub fn waker(&self) -> Waker {
        Waker(Arc::clone(&self.state.wakes))
    }

    /// Draws the title bar and frame dark or light, to match the client area (and a composed
    /// window's Mica). Windows before 10 20H1, and `WinPE` without DWM, keep their frame.
    pub fn set_dark_frame(&mut self, dark: bool) {
        let on = BOOL::from(dark);
        // SAFETY: hwnd is live; the attribute's value is one BOOL, read during the call.
        unsafe {
            DwmSetWindowAttribute(
                self.hwnd,
                u32::try_from(DWMWA_USE_IMMERSIVE_DARK_MODE).unwrap_or(0),
                (&raw const on).cast(),
                u32::try_from(size_of::<BOOL>()).unwrap_or(0),
            )
        };
    }
}

/// The window's side of the handler: its canvas and what it tracks between messages.
struct State {
    handler: RefCell<Box<dyn Handler>>,
    /// The client area's pixels; `None` while the client area is empty.
    canvas: RefCell<Option<Canvas>>,
    /// The composition presenter; `None` in a GDI window, and in a composed one until its swap
    /// chain shows (or after every rebuild failed: the next paint tries again).
    composer: RefCell<Option<Composer>>,
    /// Made to be composed (`WS_EX_NOREDIRECTIONBITMAP`): GDI can't draw it.
    composed: bool,
    /// As the handler last heard it.
    presenter: Cell<Presenter>,
    /// When the device was last lost.
    lost_at: Cell<Option<Instant>>,
    /// When the presenter was last rebuilt.
    rebuilt_at: Cell<Option<Instant>>,
    /// A rebuild waits on [`REBUILD_TIMER`], for this device.
    rebuild_on: Cell<Option<Device>>,
    /// What the handler damaged since the last present, for a composed window.
    damage: RefCell<Rects>,
    /// The system backdrop the handler asked for.
    backdrop: Cell<Backdrop>,
    /// Destroying the window ends the loop; not for a composed window whose handler moved to a
    /// GDI one.
    quit_on_destroy: Cell<bool>,
    size: Cell<SizePx>,
    dpi: Cell<u32>,
    min_size: (u32, u32),
    /// The handler damaged something it hasn't painted yet.
    dirty: Cell<bool>,
    /// The frame timer runs.
    frames: Cell<bool>,
    /// The wake timer runs.
    wake: Cell<bool>,
    /// The first half of a surrogate pair a `WM_CHAR` brought; 0 if none.
    surrogate: Cell<u16>,
    /// The system's arrow and I-beam.
    cursors: [HCURSOR; 3],
    /// The handler asked to close.
    close: Cell<bool>,
    /// The handler draws the title bar ([`WindowOptions::custom_frame`]); never a popup.
    custom_frame: bool,
    /// The last normal-state window rectangle, in screen pixels (TD-0009 A5.5): what
    /// [`WindowCx::placement`] saves. A main window's alone.
    normal: Cell<[i32; 4]>,
    /// A shutdown block reason is set ([`WindowCx::block_shutdown`]): `WM_QUERYENDSESSION` is
    /// answered FALSE meanwhile. A main window's alone.
    shutdown_blocked: Cell<bool>,
    /// `TrackMouseEvent` will send `WM_NCMOUSELEAVE`: the pointer came over a caption button.
    nc_tracking: Cell<bool>,
    /// The handler last heard the pointer over a caption button.
    nc_over: Cell<bool>,
    /// `TrackMouseEvent` will send `WM_MOUSELEAVE`.
    tracking: Cell<bool>,
    /// The primary button is down, and the window holds the pointer.
    pressed: Cell<bool>,
    /// Serves the handler's tree to UI Automation; made once the window exists.
    a11y: RefCell<Option<Adapter>>,
    /// Clients' requests, queued on UI Automation's threads.
    requests: Arc<Requests>,
    /// The adapter serves a placeholder (the handler was busy at the first request), so the next
    /// update must be the whole tree.
    a11y_whole: Cell<bool>,
    /// UI Automation holds a provider of ours; it's told to let go when the window is destroyed.
    a11y_served: Cell<bool>,
    /// Windows' settings, as last sent to the handler.
    env: Cell<Env>,
    /// The thread watching the settings Windows doesn't broadcast (the text size); `None` if it
    /// couldn't start, or after `WM_DESTROY`.
    watch: Cell<Option<Watch>>,
    /// The battery saver subscription; 0 if there is none.
    power: Cell<HPOWERNOTIFY>,
    /// Subscribed to session changes.
    sessions: Cell<bool>,
    /// The main window, or which popup of which window.
    kind: Kind,
    /// A main window's popups (`popup.rs`); empty for a popup.
    popups: Popups,
    /// A popup is being hidden: losing the activation then is no dismiss.
    hiding: Cell<bool>,
    /// A popup is losing the activation: hiding it then gives nothing back.
    deactivating: Cell<bool>,
    /// A popup's presenter was lost for good: its next show makes a new window.
    broken: Cell<bool>,
    /// Calls into the state that haven't returned.
    depth: Cell<u32>,
    life: Rc<Cell<Life>>,
    /// The pick the handler asked for, run once it returns (`file_dialog.rs`, slice 6e).
    picks: Pending,
    /// Dispatches past their handler's return that haven't finished: a dispatch nested in one
    /// (a message its popups or UI Automation sent) leaves the pick to the outermost.
    finishing: Cell<u32>,
    /// What this window's [`Waker`]s share (`wake.rs`, slice 6e).
    wakes: Arc<Wakes>,
}

/// What a window of this module is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Main,
    /// A popup, owned by `owner`, whose handler serves it.
    Popup {
        owner: HWND,
        kind: PopupKind,
    },
}

impl Kind {
    fn surface(self) -> Surface {
        match self {
            Self::Main => Surface::Main,
            Self::Popup { kind, .. } => Surface::Popup(kind),
        }
    }
}

/// Runs `f` on `hwnd`'s state, if it still has one. The state outlives `f` even if `f` destroys
/// the window: the outermost call frees it once it returns.
///
/// # Safety
/// `hwnd` is a window of this module's class, on this thread (or a destroyed one).
unsafe fn with_state<R>(hwnd: HWND, f: impl FnOnce(&State) -> R) -> Option<R> {
    // SAFETY: the caller's contract: the user data is 0 or the State set at WM_NCCREATE, which is
    // freed only below.
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const State;
    if ptr.is_null() {
        return None;
    }
    // SAFETY: live, as above. Only shared references to it exist.
    let s = unsafe { &*ptr };
    s.depth.set(s.depth.get() + 1);
    let r = f(s);
    s.depth.set(s.depth.get() - 1);
    if s.depth.get() == 0 && s.life.get() == Life::Gone {
        // SAFETY: the window is gone and cleared its user data, and no call into the state is
        // left: this was the last reference, and `s` isn't used again.
        drop(unsafe { Box::from_raw(ptr.cast_mut()) });
    }
    Some(r)
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_NCCREATE {
        // SAFETY: for WM_NCCREATE, lp points to this CreateWindowExW call's CREATESTRUCTW, whose
        // lpCreateParams is the State that Window::new allocated.
        let state = unsafe { (*(lp as *const CREATESTRUCTW)).lpCreateParams }.cast::<State>();
        // SAFETY: hwnd is the window being created; the window owns the state from here.
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, state as isize) };
        // SAFETY: live; Window::new holds no reference to it while CreateWindowExW runs.
        unsafe { (*state).life.set(Life::Alive) };
    }
    let on_state = |s: &State| {
        if msg == WM_NCDESTROY {
            // SAFETY: the window is being destroyed; nothing reads its user data again.
            unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
            s.life.set(Life::Gone);
            return None;
        }
        s.handle(hwnd, msg, wp, lp)
    };
    // SAFETY: hwnd is a window of our class on this thread: the system calls us for no other.
    let handled = unsafe { with_state(hwnd, on_state) };
    match handled.flatten() {
        Some(result) => result,
        // SAFETY: default handling, with the arguments we were given.
        None => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

impl State {
    /// A new window's state, presenting as `presenter` says; the window takes it at `WM_NCCREATE`.
    fn new(
        handler: Box<dyn Handler>,
        presenter: Presenter,
        min_size: (u32, u32),
        dpi: u32,
        life: Rc<Cell<Life>>,
    ) -> Self {
        Self {
            handler: RefCell::new(handler),
            canvas: RefCell::new(None),
            composer: RefCell::new(None),
            composed: presenter.composed,
            presenter: Cell::new(presenter),
            lost_at: Cell::new(None),
            rebuilt_at: Cell::new(None),
            rebuild_on: Cell::new(None),
            damage: RefCell::new(Rects::default()),
            backdrop: Cell::new(Backdrop::None),
            quit_on_destroy: Cell::new(true),
            size: Cell::new(SizePx::default()),
            dpi: Cell::new(dpi),
            min_size,
            dirty: Cell::new(false),
            frames: Cell::new(false),
            wake: Cell::new(false),
            surrogate: Cell::new(0),
            // SAFETY: system cursors, by their predefined ids; shared, never destroyed.
            cursors: unsafe {
                [
                    LoadCursorW(null_mut(), IDC_ARROW),
                    LoadCursorW(null_mut(), IDC_IBEAM),
                    LoadCursorW(null_mut(), IDC_SIZEWE),
                ]
            },
            close: Cell::new(false),
            custom_frame: false,
            normal: Cell::new([0; 4]),
            shutdown_blocked: Cell::new(false),
            nc_tracking: Cell::new(false),
            nc_over: Cell::new(false),
            tracking: Cell::new(false),
            pressed: Cell::new(false),
            a11y: RefCell::new(None),
            requests: Arc::new(Requests::default()),
            a11y_whole: Cell::new(false),
            a11y_served: Cell::new(false),
            env: Cell::new(Env::default()),
            watch: Cell::new(None),
            power: Cell::new(0),
            sessions: Cell::new(false),
            kind: Kind::Main,
            popups: Popups::default(),
            hiding: Cell::new(false),
            deactivating: Cell::new(false),
            broken: Cell::new(false),
            depth: Cell::new(0),
            life,
            picks: Pending::default(),
            finishing: Cell::new(0),
            wakes: Arc::new(Wakes::default()),
        }
    }

    /// The message's result, or `None` for default handling.
    fn handle(&self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        let own = match self.kind {
            Kind::Main => self.owner_message(hwnd, msg, wp, lp),
            Kind::Popup { owner, kind } => self.popup_message(hwnd, owner, kind, msg, wp, lp),
        };
        if let Some(result) = own {
            return result;
        }
        if let Some(result) = self.frame_message(hwnd, msg, wp, lp) {
            return Some(result);
        }
        match msg {
            WM_CREATE => {
                self.subscribe(hwnd);
                self.send(hwnd, Event::Presenter(self.presenter.get()));
                let env = Env::read();
                self.env.set(env);
                self.send(hwnd, Event::Env(env));
                // SAFETY: hwnd is live.
                let dpi = unsafe { GetDpiForWindow(hwnd) };
                if dpi != 0 {
                    self.dpi.set(dpi);
                }
                self.send(hwnd, Event::Dpi(self.dpi.get()));
            }
            // Broadcast to every top-level window: theme, colors, accessibility settings, the
            // user's formats, the clock's time and zone.
            WM_SETTINGCHANGE | WM_SYSCOLORCHANGE | WM_THEMECHANGED | WM_WTSSESSION_CHANGE
            | WM_TIMECHANGE => {
                self.env_changed(hwnd);
                return None;
            }
            WM_POWERBROADCAST if u32::try_from(wp).ok() == Some(PBT_POWERSETTINGCHANGE) => {
                self.env_changed(hwnd);
                return Some(1);
            }
            WM_SIZE => {
                // Resized or minimized: its popups no longer stand by their anchors.
                if self.kind == Kind::Main {
                    self.dismiss_popups(hwnd);
                }
                // Minimized, the canvas is kept for the restore.
                if u32::try_from(wp).ok() != Some(SIZE_MINIMIZED) {
                    self.resize(hwnd, low(lp), high(lp));
                }
            }
            WM_DPICHANGED => {
                self.dismiss_popups(hwnd);
                let dpi = u32::try_from((wp >> 16) & 0xFFFF).unwrap_or(BASE_DPI);
                self.dpi.set(dpi);
                self.send(hwnd, Event::Dpi(dpi));
                // SAFETY: for WM_DPICHANGED, lp points to the suggested window rectangle.
                let r = unsafe { *(lp as *const RECT) };
                // SAFETY: hwnd is live (or destroyed, and the call fails). WM_SIZE follows.
                unsafe {
                    SetWindowPos(
                        hwnd,
                        null_mut(),
                        r.left,
                        r.top,
                        r.right.saturating_sub(r.left),
                        r.bottom.saturating_sub(r.top),
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    )
                };
            }
            WM_GETMINMAXINFO => {
                let (w, h) = outer_size(self.min_size, self.dpi.get(), self.custom_frame);
                // SAFETY: for WM_GETMINMAXINFO, lp points to the MINMAXINFO to fill.
                let info = unsafe { &mut *(lp as *mut MINMAXINFO) };
                info.ptMinTrackSize.x = w;
                info.ptMinTrackSize.y = h;
            }
            // The canvas covers the client area; erasing would only flicker.
            WM_ERASEBKGND => return Some(1),
            WM_PAINT if self.composed => self.compose(hwnd),
            WM_PAINT => self.paint(hwnd),
            WM_DWMCOMPOSITIONCHANGED if self.composed => self.dwm_restarted(hwnd),
            WM_TIMER if wp == FRAME_TIMER => {
                self.send(hwnd, Event::Frame);
            }
            WM_TIMER if wp == REBUILD_TIMER => self.rebuild_due(hwnd),
            WM_TIMER if wp == WAKE_TIMER => {
                // One shot: the handler asks again if it needs to.
                self.wake.set(false);
                // SAFETY: hwnd is live; the timer is this window's.
                unsafe { KillTimer(hwnd, WAKE_TIMER) };
                self.send(hwnd, Event::Wake);
            }
            // Over the client area the handler picks the shape; elsewhere the system does.
            WM_SETCURSOR if low(lp) == HTCLIENT => {
                if !self.set_cursor() {
                    return None;
                }
                return Some(1);
            }
            WM_SETFOCUS | WM_KILLFOCUS => {
                let focused = msg == WM_SETFOCUS;
                self.send(hwnd, Event::Focus(focused));
                self.a11y_focus(focused);
            }
            WM_CLOSE => {
                self.send(hwnd, Event::Close);
            }
            WM_GETOBJECT => return self.get_object(wp, lp),
            WM_APP_A11Y => self.a11y_requests(hwnd),
            WM_APP_REALIZE => self.realize(hwnd, wp),
            WM_APP_ENV => self.env_changed(hwnd),
            WM_APP_WAKE => self.woken(hwnd),
            WM_DESTROY => self.destroyed(hwnd),
            _ => return self.input(hwnd, msg, wp, lp),
        }
        Some(0)
    }

    /// `WM_APP_A11Y`: clients' queued requests, each to the handler.
    fn a11y_requests(&self, hwnd: HWND) {
        for request in self.requests.drain() {
            self.dispatch(hwnd, |h, cx| h.a11y_action(&request, cx));
        }
    }

    /// `WM_APP_REALIZE`: a client waits for a table's row, the realize numbered `id` (TD-0009
    /// A2.5). The dispatch serves the update the handler made before the answer goes back, so the
    /// client's second look finds the row. A busy handler can't answer.
    fn realize(&self, hwnd: HWND, id: WPARAM) {
        let answer = self
            .requests
            .realize_request(id)
            .and_then(|request| self.dispatch(hwnd, |h, cx| h.a11y_realize(&request, cx)))
            .unwrap_or(Realized::Unavailable);
        self.requests.realize_answer(id, answer);
    }

    /// `WM_APP_WAKE`: a [`Waker`] woke the window. The flag is cleared first, so a wake meanwhile
    /// posts again rather than wait for this one.
    fn woken(&self, hwnd: HWND) {
        self.wakes.clear();
        self.send(hwnd, Event::Wake);
    }

    /// The custom frame's messages, as [`handle`](Self::handle) answers them: `None` for
    /// any other message.
    fn frame_message(&self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_NCCALCSIZE if self.custom_frame && wp != 0 => Some(nc_calc_size(hwnd, wp, lp)),
            WM_NCHITTEST if self.custom_frame => Some(self.nc_hit_test(hwnd, wp, lp)),
            _ => None,
        }
    }

    /// `WM_NCHITTEST` for a custom frame (TD-0009 A5.5): the system's answer on the sides and
    /// bottom; the top resize border while not maximized; elsewhere the handler's
    /// [`hit_test`](Handler::hit_test), or the client's while the handler is busy.
    fn nc_hit_test(&self, hwnd: HWND, wp: WPARAM, lp: LPARAM) -> LRESULT {
        // SAFETY: default handling, with the arguments we were given.
        let system = unsafe { DefWindowProcW(hwnd, WM_NCHITTEST, wp, lp) };
        if system != hit_code(HTCLIENT) {
            return system;
        }
        let p = client_point(hwnd, lp);
        // SAFETY: hwnd is live.
        if unsafe { IsZoomed(hwnd) } == 0 {
            let border = resize_border(hwnd);
            if p.y < border {
                let width = i32::try_from(self.size.get().w).unwrap_or(i32::MAX);
                return hit_code(if p.x < border {
                    HTTOPLEFT
                } else if p.x >= width.saturating_sub(border) {
                    HTTOPRIGHT
                } else {
                    HTTOP
                });
            }
        }
        let hit = self
            .handler
            .try_borrow()
            .map_or(NcHit::Client, |h| h.hit_test(p));
        hit_code(match hit {
            NcHit::Client => HTCLIENT,
            NcHit::Caption => HTCAPTION,
            NcHit::Minimize => HTMINBUTTON,
            NcHit::Maximize => HTMAXBUTTON,
            NcHit::Close => HTCLOSE,
        })
    }

    /// A non-client message over a custom frame's caption button (`HTMINBUTTON`, `HTMAXBUTTON`,
    /// `HTCLOSE`), as the client's pointer input: the handler shows the hover and press, and its
    /// button's click does what the button does. Not passed to `DefWindowProc`, which would draw
    /// and track the classic buttons. `None` for any other.
    fn nc_button(&self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        let code = u32::try_from(wp).ok()?;
        if !self.custom_frame || !matches!(code, HTMINBUTTON | HTMAXBUTTON | HTCLOSE) {
            return None;
        }
        let at = client_point(hwnd, lp);
        match msg {
            WM_NCMOUSEMOVE => {
                if !self.nc_tracking.get() {
                    let mut track = TRACKMOUSEEVENT {
                        cbSize: u32::try_from(size_of::<TRACKMOUSEEVENT>()).unwrap_or(0),
                        dwFlags: TME_LEAVE | TME_NONCLIENT,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    // SAFETY: track is a live local naming this window.
                    let ok = unsafe { TrackMouseEvent(&raw mut track) };
                    self.nc_tracking.set(ok != 0);
                }
                self.nc_over.set(true);
                self.send(hwnd, Event::PointerMove(at));
            }
            WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK => {
                // As WM_LBUTTONDOWN: held until the button goes up, which then comes as
                // WM_LBUTTONUP.
                self.pressed.set(true);
                // SAFETY: hwnd is live; WM_CAPTURECHANGED goes to the window losing the capture.
                unsafe { SetCapture(hwnd) };
                let mods = mods();
                self.send(
                    hwnd,
                    Event::PointerDown {
                        at,
                        mods,
                        double: false,
                    },
                );
            }
            // Only without the capture, which the press took.
            WM_NCLBUTTONUP => {
                self.send(hwnd, Event::PointerUp(at));
            }
            _ => return None,
        }
        Some(0)
    }

    /// `WM_DESTROY`: unsubscribes, lets UI Automation go, and ends the loop. Windows has destroyed
    /// a main window's popups already, as it does owned windows.
    fn destroyed(&self, hwnd: HWND) {
        if self.kind == Kind::Main {
            self.destroy_popups();
        }
        self.unsubscribe(hwnd);
        self.requests.detach();
        self.wakes.detach();
        if self.a11y_served.get() {
            // UI Automation may release what it holds for this window (the documented call for a
            // window that served it).
            // SAFETY: hwnd is live until this message returns.
            unsafe {
                UiaReturnRawElementProvider(
                    accesskit_windows::HWND(hwnd),
                    accesskit_windows::WPARAM(0),
                    accesskit_windows::LPARAM(0),
                    None::<&IRawElementProviderSimple>,
                )
            };
        }
        if self.quit_on_destroy.get() {
            // SAFETY: ends this thread's message loop.
            unsafe { PostQuitMessage(0) };
        }
    }

    /// `WM_DWMCOMPOSITIONCHANGED` (DWM restarted): the frame and backdrop are set again, and a
    /// device it invalidated is rebuilt on the same kind (not a loss: the adapter is fine).
    fn dwm_restarted(&self, hwnd: HWND) {
        extend_frame(hwnd);
        apply_backdrop(hwnd, self.backdrop.get());
        let healthy = self
            .composer
            .try_borrow()
            .ok()
            .and_then(|c| c.as_ref().map(Composer::healthy));
        if healthy == Some(false) {
            let device = if self.presenter.get().hardware {
                Device::Hardware
            } else {
                Device::Warp
            };
            self.rebuild(hwnd, device);
        }
    }

    /// [`REBUILD_TIMER`] fired: the rebuild that waited runs now.
    fn rebuild_due(&self, hwnd: HWND) {
        // SAFETY: hwnd is live; the timer is this window's. One shot.
        unsafe { KillTimer(hwnd, REBUILD_TIMER) };
        if let Some(device) = self.rebuild_on.take() {
            self.rebuilt_at.set(None);
            self.rebuild(hwnd, device);
        }
    }

    /// Pointer and keyboard messages, as [`handle`](Self::handle).
    fn input(&self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_MOUSEMOVE => {
                if !self.tracking.get() {
                    let mut track = TRACKMOUSEEVENT {
                        cbSize: u32::try_from(size_of::<TRACKMOUSEEVENT>()).unwrap_or(0),
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    // SAFETY: track is a live local naming this window.
                    let ok = unsafe { TrackMouseEvent(&raw mut track) };
                    self.tracking.set(ok != 0);
                }
                self.send(hwnd, Event::PointerMove(point(lp)));
                // WM_SETCURSOR came before the handler saw the move; and while the window holds
                // the pointer (selecting text), it doesn't come at all.
                self.set_cursor();
            }
            WM_MOUSELEAVE => {
                self.tracking.set(false);
                if !self.pressed.get() {
                    self.send(hwnd, Event::PointerLeave);
                }
            }
            // The surface under the pointer hears it; handled either way, so DefWindowProc never
            // passes it on to an owner as well.
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                let main = match self.kind {
                    Kind::Main => hwnd,
                    Kind::Popup { owner, .. } => owner,
                };
                self.with_owner(|o| o.wheel(main, msg == WM_MOUSEHWHEEL, wp, lp));
            }
            WM_LBUTTONDOWN => {
                self.pressed.set(true);
                // SAFETY: hwnd is live; WM_CAPTURECHANGED goes to the window losing the capture.
                unsafe { SetCapture(hwnd) };
                let at = point(lp);
                let double = double_click(hwnd, WM_LBUTTONDOWN, at);
                let held = mods();
                let mods = Mods {
                    shift: wp & MK_SHIFT != 0,
                    ctrl: wp & MK_CONTROL != 0,
                    ..held
                };
                self.send(hwnd, Event::PointerDown { at, mods, double });
            }
            WM_LBUTTONUP => {
                // Cleared first: releasing sends WM_CAPTURECHANGED, which must not cancel.
                if self.pressed.replace(false) {
                    // SAFETY: no preconditions.
                    unsafe { ReleaseCapture() };
                }
                self.send(hwnd, Event::PointerUp(point(lp)));
            }
            // The other buttons go the default way, but end a double-click: left, right, left is
            // two clicks, not a double-click.
            WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN => {
                double_click(hwnd, msg, point(lp));
                return None;
            }
            WM_CAPTURECHANGED => {
                // Another window took the pointer mid-press: the press is cancelled.
                if self.pressed.replace(false) {
                    self.send(hwnd, Event::PointerLeave);
                }
            }
            WM_KEYDOWN | WM_SYSKEYDOWN | WM_KEYUP | WM_SYSKEYUP => {
                let event = Event::Key {
                    vk: u16::try_from(wp & 0xFFFF).unwrap_or(0),
                    down: matches!(msg, WM_KEYDOWN | WM_SYSKEYDOWN),
                    mods: mods(),
                };
                // A key the handler didn't use goes on to the system (Alt+F4, Alt+Space, F10).
                if self.send(hwnd, event) != Some(true) {
                    return None;
                }
            }
            WM_CHAR => {
                let Some(c) = self.char_of(u16::try_from(wp & 0xFFFF).unwrap_or(0)) else {
                    return Some(0);
                };
                if self.send(hwnd, Event::Char(c)) != Some(true) {
                    return None;
                }
            }
            WM_NCMOUSEMOVE | WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK | WM_NCLBUTTONUP => {
                let used = self.nc_button(hwnd, msg, wp, lp);
                // Off the caption buttons onto the caption: still non-client, so no leave comes.
                if used.is_none() && msg == WM_NCMOUSEMOVE && self.nc_over.replace(false) {
                    self.send(hwnd, Event::PointerLeave);
                }
                return used;
            }
            WM_APPCOMMAND | WM_DEVICECHANGE | WM_WINDOWPOSCHANGED | WM_QUERYENDSESSION
            | WM_ENDSESSION => {
                return self.device(hwnd, msg, wp, lp);
            }
            WM_NCMOUSELEAVE => {
                self.nc_tracking.set(false);
                if self.nc_over.replace(false) && !self.pressed.get() {
                    self.send(hwnd, Event::PointerLeave);
                }
                return None;
            }
            _ => return None,
        }
        Some(0)
    }

    /// `WM_APPCOMMAND` (the mouse's back and forward buttons), `WM_DEVICECHANGE` (a volume came
    /// or went) and `WM_WINDOWPOSCHANGED` (the normal rectangle to save): the last two the main
    /// window's alone. `WM_WINDOWPOSCHANGED` goes on to `DefWindowProc`, which sends `WM_SIZE`.
    /// `WM_QUERYENDSESSION` is FALSE while a shutdown block is set, and `WM_ENDSESSION` then tells
    /// the handler ([`Event::EndSession`]).
    fn device(&self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        if msg == WM_QUERYENDSESSION {
            // FALSE while a job runs (TD-0009 A5.5): Windows shows the block's reason.
            return Some(LRESULT::from(!self.shutdown_blocked.get()));
        }
        if msg == WM_ENDSESSION {
            if wp != 0 && self.kind == Kind::Main && self.shutdown_blocked.get() {
                self.send(hwnd, Event::EndSession);
            }
            return Some(0);
        }
        if msg == WM_WINDOWPOSCHANGED {
            if self.kind == Kind::Main {
                self.track_normal(hwnd);
            }
            return None;
        }
        if msg == WM_APPCOMMAND {
            let back = browser_history(lp)?;
            return (self.send(hwnd, Event::History(back)) == Some(true)).then_some(1);
        }
        if self.kind == Kind::Main && volume_changed(wp, lp) {
            self.send(hwnd, Event::Volumes);
        }
        None
    }

    /// Keeps the window's rectangle while it's neither minimized nor maximized.
    fn track_normal(&self, hwnd: HWND) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowRect, IsIconic};
        // SAFETY: hwnd is live.
        if unsafe { IsIconic(hwnd) != 0 || IsZoomed(hwnd) != 0 } {
            return;
        }
        let mut r = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        // SAFETY: hwnd is live; r is a valid out pointer.
        if unsafe { GetWindowRect(hwnd, &raw mut r) } != 0 {
            self.normal.set([r.left, r.top, r.right, r.bottom]);
        }
    }

    /// The character a `WM_CHAR` code unit completes: a surrogate pair's first half waits for its
    /// second, and an unpaired half is dropped.
    fn char_of(&self, unit: u16) -> Option<char> {
        match unit {
            0xD800..=0xDBFF => {
                self.surrogate.set(unit);
                None
            }
            0xDC00..=0xDFFF => match self.surrogate.replace(0) {
                0 => None,
                high => char::decode_utf16([high, unit]).next()?.ok(),
            },
            _ => {
                self.surrogate.set(0);
                char::from_u32(u32::from(unit))
            }
        }
    }

    /// Shows the handler's cursor. False if the handler is busy, and the class's arrow shows.
    fn set_cursor(&self) -> bool {
        let Ok(handler) = self.handler.try_borrow() else {
            return false;
        };
        let cursor = match handler.cursor() {
            Cursor::Arrow => self.cursors[0],
            Cursor::IBeam => self.cursors[1],
            Cursor::SizeWE => self.cursors[2],
        };
        // SAFETY: a system cursor; no other preconditions.
        unsafe { SetCursor(cursor) };
        true
    }

    /// Hands `event` to the handler. Returns whether the handler used it, or `None` if the handler
    /// is busy: it pumped messages while handling an earlier one, and this one is dropped.
    fn send(&self, hwnd: HWND, event: Event) -> Option<bool> {
        self.dispatch(hwnd, |h, cx| h.event(event, cx))
    }

    /// Subscribes to the signals that aren't broadcast: session changes, battery saver and the
    /// text size, before the first reading of [`Env`] so no change falls between. Each may be
    /// unavailable (no session manager); the window then misses that change only. Its
    /// [`Waker`]s reach it from here on.
    fn subscribe(&self, hwnd: HWND) {
        self.wakes.attach(hwnd);
        self.watch.set(Watch::start(hwnd));
        // SAFETY: hwnd is live; unsubscribed at WM_DESTROY.
        self.sessions
            .set(unsafe { WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) } != 0);
        // SAFETY: as above; the GUID is a static. Windows sends the current state at once, which
        // matches the first reading and so reaches no one.
        self.power.set(unsafe {
            RegisterPowerSettingNotification(
                hwnd,
                &raw const GUID_POWER_SAVING_STATUS,
                DEVICE_NOTIFY_WINDOW_HANDLE,
            )
        });
    }

    fn unsubscribe(&self, hwnd: HWND) {
        // Stops the watch thread and waits for it: it only posts, so it never waits on this one.
        drop(self.watch.take());
        if self.sessions.take() {
            // SAFETY: hwnd is live until WM_DESTROY returns, and subscribed.
            unsafe { WTSUnRegisterSessionNotification(hwnd) };
        }
        let power = self.power.take();
        if power != 0 {
            // SAFETY: the handle RegisterPowerSettingNotification returned, released once.
            unsafe { UnregisterPowerSettingNotification(power) };
        }
    }

    /// Windows signaled a change: the handler hears of it if a setting it sees changed. A busy
    /// handler misses it, and the next signal tries again.
    fn env_changed(&self, hwnd: HWND) {
        let env = Env::read();
        if env == self.env.get() {
            return;
        }
        let heard = self.env.replace(env);
        if self.send(hwnd, Event::Env(env)).is_none() {
            self.env.set(heard);
        }
    }

    /// Runs `f` on the handler for this window: its own, or a popup's owner's, as
    /// [`dispatch_as`](Self::dispatch_as) does. `None` if the handler is busy, or a popup's owner
    /// is going.
    fn dispatch<R>(
        &self,
        hwnd: HWND,
        f: impl FnOnce(&mut dyn Handler, &mut WindowCx<'_>) -> R,
    ) -> Option<R> {
        match self.kind {
            Kind::Main => self.dispatch_as(hwnd, Surface::Main, f),
            Kind::Popup { owner, kind } => {
                // SAFETY: a popup's owner is a window of this module's class on this thread,
                // alive while its popups are (it destroys them first).
                unsafe { with_state(owner, |o| o.dispatch_as(owner, Surface::Popup(kind), f)) }
                    .flatten()
            }
        }
    }

    /// On a main window's state: runs `f` on the handler for `surface`, then does what it asked
    /// of the popups, serves what changed to UI Automation (the window's tree and each popup's),
    /// and destroys the window if the handler asked. `None` if the handler is busy, or (for a
    /// popup) the window is being destroyed.
    fn dispatch_as<R>(
        &self,
        hwnd: HWND,
        surface: Surface,
        f: impl FnOnce(&mut dyn Handler, &mut WindowCx<'_>) -> R,
    ) -> Option<R> {
        if surface != Surface::Main && self.popups.closing.get() {
            return None;
        }
        let r = {
            let mut handler = self.handler.try_borrow_mut().ok()?;
            let mut cx = WindowCx {
                hwnd,
                state: self,
                surface,
            };
            f(&mut **handler, &mut cx)
        };
        // Showing a popup activates it, and that reaches the handler in a dispatch nested here,
        // which mustn't start the dialog's modal loop in the middle of this one's work.
        self.finishing.set(self.finishing.get() + 1);
        self.apply_popups(hwnd);
        self.a11y_sync();
        self.a11y_notify();
        self.a11y_sync_popups();
        if self.close.take() {
            self.destroy_popups();
            // SAFETY: hwnd is live. The state outlives this call (with_state's depth count).
            unsafe { DestroyWindow(hwnd) };
        }
        self.finishing.set(self.finishing.get() - 1);
        self.run_pick(hwnd);
        Some(r)
    }

    /// The pick the handler asked for, now that it has returned and nothing of it is borrowed
    /// (TD-0009 A3.5 (12)): the dialog's modal loop dispatches this window's messages meanwhile,
    /// and its answer goes to [`Handler::picked`]. Only from the outermost dispatch, once its
    /// popups and UI Automation are served. Nothing once the window is going, and no answer if it
    /// went while the dialog was up (a close that the modal loop dispatched, which takes the
    /// dialog with it as an owned window).
    fn run_pick(&self, hwnd: HWND) {
        if self.kind != Kind::Main || self.life.get() != Life::Alive || self.finishing.get() != 0 {
            return;
        }
        if let Some(picked) = self.picks.run(hwnd)
            && self.life.get() == Life::Alive
        {
            self.dispatch_as(hwnd, Surface::Main, |h, cx| h.picked(picked, cx));
        }
    }

    /// Runs `f` on the state whose handler serves this window: its own, or a popup's owner's.
    /// `None` once a popup's owner is gone.
    fn with_owner<R>(&self, f: impl FnOnce(&Self) -> R) -> Option<R> {
        match self.kind {
            Kind::Main => Some(f(self)),
            // SAFETY: as in `dispatch`; after the owner's WM_NCDESTROY its user data is 0, and
            // this is None.
            Kind::Popup { owner, .. } => unsafe { with_state(owner, f) },
        }
    }

    /// The handler changed `r`: the next `WM_PAINT` asks it to paint, then presents `r`.
    fn invalidate_rect(&self, hwnd: HWND, r: RectPx) {
        if r.x1 <= r.x0 || r.y1 <= r.y0 {
            return;
        }
        let rect = RECT {
            left: r.x0,
            top: r.y0,
            right: r.x1,
            bottom: r.y1,
        };
        // SAFETY: hwnd is live, and rect a live local. Sends no message.
        unsafe { InvalidateRect(hwnd, &raw const rect, 0) };
        self.dirty.set(true);
        if self.composed
            && let Ok(mut damage) = self.damage.try_borrow_mut()
        {
            damage.push(r);
        }
    }

    /// Asks the handler (this window's, or a popup's owner's) to paint this window's canvas.
    /// False if it's busy.
    fn paint_canvas(&self, pixels: &mut [u32], size: SizePx) -> bool {
        let surface = self.kind.surface();
        self.with_owner(|o| {
            let Ok(mut handler) = o.handler.try_borrow_mut() else {
                return false;
            };
            handler.paint(&mut Frame {
                pixels,
                size,
                surface,
            });
            true
        }) == Some(true)
    }

    /// `WM_GETOBJECT`: the adapter answers, asking the handler (a popup's owner's) for this
    /// surface's tree on the first request.
    fn get_object(&self, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        self.with_owner(|o| {
            let answer = {
                let mut adapter = self.a11y.try_borrow_mut().ok()?;
                let adapter = adapter.as_mut()?;
                let mut initial = Initial {
                    handler: o.handler.try_borrow_mut().ok(),
                    surface: self.kind.surface(),
                    placeholder: false,
                };
                let answer = adapter.handle_wm_getobject(
                    accesskit_windows::WPARAM(wp),
                    accesskit_windows::LPARAM(lp),
                    &mut initial,
                )?;
                if initial.placeholder {
                    self.a11y_whole.set(true);
                }
                answer
            };
            self.a11y_served.set(true);
            // With nothing borrowed: handing UI Automation the provider may bring WM_GETOBJECT
            // again.
            let result: accesskit_windows::LRESULT = answer.into();
            Some(result.0)
        })
        .flatten()
    }

    /// Gives the adapter what changed in this surface's tree (the handler's, or a popup's
    /// owner's), then raises the events that makes. Until a client has asked for the tree,
    /// nothing is asked of the handler.
    fn a11y_sync(&self) {
        if !self.a11y_served.get() {
            return;
        }
        let surface = self.kind.surface();
        let events = self
            .with_owner(|o| {
                let mut adapter = self.a11y.try_borrow_mut().ok()?;
                let adapter = adapter.as_mut()?;
                let mut handler = o.handler.try_borrow_mut().ok()?;
                let update = if self.a11y_whole.get() {
                    let tree = handler.a11y_tree(surface);
                    self.a11y_whole.set(tree.is_none());
                    tree
                } else {
                    handler.a11y_update(surface)
                }?;
                adapter.update_if_active(|| update)
            })
            .flatten();
        // With nothing borrowed: raising events may bring WM_GETOBJECT.
        if let Some(events) = events {
            events.raise();
        }
    }

    /// Raises the handler's notices as UI Automation notifications on the main window's root
    /// (TD-0009 A4.5), after [`a11y_sync`](Self::a11y_sync) has served the tree they speak of.
    /// A popup raises none: it lacks the Window pattern. Until a client has asked for the tree,
    /// nothing is asked of the handler. Returns how many notices reached the adapter, and how many
    /// it queued: none where Windows has no `UiaRaiseNotificationEvent` (before 10 1709).
    fn a11y_notify(&self) -> (usize, usize) {
        if self.kind != Kind::Main || !self.a11y_served.get() {
            return (0, 0);
        }
        let mut notices = Vec::new();
        if let Ok(mut handler) = self.handler.try_borrow_mut() {
            handler.a11y_notices(Surface::Main, &mut notices);
        }
        if notices.is_empty() {
            return (0, 0);
        }
        let events: Vec<_> = {
            let Ok(mut adapter) = self.a11y.try_borrow_mut() else {
                return (0, 0);
            };
            let Some(adapter) = adapter.as_mut() else {
                return (0, 0);
            };
            let mut activity = String::new();
            notices
                .iter()
                .filter_map(|n| {
                    n.activity_id(&mut activity);
                    adapter.notify(n.uia_kind(), n.processing(), &n.text, &activity)
                })
                .collect()
        };
        let queued = events.len();
        // With nothing borrowed, as in `a11y_sync`.
        for events in events {
            events.raise();
        }
        (notices.len(), queued)
    }

    /// Tells UI Automation whether the window has the keyboard focus.
    fn a11y_focus(&self, focused: bool) {
        let events = {
            let Ok(mut adapter) = self.a11y.try_borrow_mut() else {
                return;
            };
            adapter
                .as_mut()
                .and_then(|a| a.update_window_focus_state(focused))
        };
        if let Some(events) = events {
            events.raise();
        }
    }

    /// Recreates the canvas at the client area's new size and tells the handler.
    fn resize(&self, hwnd: HWND, w: u32, h: u32) {
        let size = SizePx { w, h };
        let Ok(mut canvas) = self.canvas.try_borrow_mut() else {
            return;
        };
        if w == 0 || h == 0 || (size == self.size.get() && canvas.is_some()) {
            return;
        }
        // The old buffer goes first, so there's never more than one (TD-0009 §7 U7).
        *canvas = None;
        *canvas = Canvas::new(size, self.composed);
        drop(canvas);
        self.size.set(size);
        if self.composed {
            // The handler damages everything for the new canvas; the old damage is moot.
            if let Ok(mut damage) = self.damage.try_borrow_mut() {
                damage.clear();
            }
            let lost = self
                .composer
                .try_borrow_mut()
                .ok()
                .and_then(|mut c| c.as_mut().map(|c| c.resize(size).is_err()));
            if lost == Some(true) {
                self.lost(hwnd);
            }
        }
        self.send(hwnd, Event::Resize(size));
    }

    /// Resizes to the client area as it is now.
    fn sync_size(&self, hwnd: HWND) {
        let mut r = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        // SAFETY: hwnd is live, and r a live local.
        if unsafe { GetClientRect(hwnd, &raw mut r) } != 0 {
            let w = u32::try_from(r.right).unwrap_or(0);
            let h = u32::try_from(r.bottom).unwrap_or(0);
            self.resize(hwnd, w, h);
        }
    }

    /// `WM_PAINT`: the handler paints its damage into the canvas, then the update region is
    /// copied to the screen. A region the system invalidated is in the canvas already.
    fn paint(&self, hwnd: HWND) {
        // SAFETY: plain data; all-zero is a valid value.
        let mut ps: PAINTSTRUCT = unsafe { std::mem::zeroed() };
        // SAFETY: hwnd is live, and ps a live local for BeginPaint to fill.
        let dc = unsafe { BeginPaint(hwnd, &raw mut ps) };
        if !dc.is_null()
            && let Ok(mut canvas) = self.canvas.try_borrow_mut()
            && let Some(Canvas::Dib(dib)) = canvas.as_mut()
        {
            if self.dirty.get() {
                // SAFETY: no preconditions. GDI may still be reading the bitmap for an earlier
                // copy; this waits for it before the handler writes the pixels.
                unsafe { GdiFlush() };
                let size = dib.size;
                if self.paint_canvas(dib.pixels(), size) {
                    self.dirty.set(false);
                }
            }
            let r = ps.rcPaint;
            // SAFETY: both DCs are live, and BeginPaint clipped dc to the update region.
            unsafe {
                BitBlt(
                    dc,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    dib.dc,
                    r.left,
                    r.top,
                    SRCCOPY,
                )
            };
        }
        // SAFETY: pairs with BeginPaint above.
        unsafe { EndPaint(hwnd, &raw const ps) };
        self.repaint_if_busy(hwnd);
        probe::painted();
    }

    /// `WM_PAINT` in a composed window: the handler paints its damage into the canvas, and the
    /// composer uploads and presents it. DWM keeps what's on screen, so a region the system
    /// invalidated needs nothing.
    fn compose(&self, hwnd: HWND) {
        // SAFETY: plain data; all-zero is a valid value.
        let mut ps: PAINTSTRUCT = unsafe { std::mem::zeroed() };
        // SAFETY: hwnd is live, and ps a live local. Validates the update region: the window has
        // no redirection bitmap, so its DC draws nothing.
        unsafe {
            BeginPaint(hwnd, &raw mut ps);
            EndPaint(hwnd, &raw const ps);
        }
        if self.composer.try_borrow().is_ok_and(|c| c.is_none()) {
            // Every rebuild failed so far: try again.
            self.rebuild(hwnd, after_loss(self.lost_at.get(), Instant::now()));
        }
        let lost = {
            let Ok(mut canvas) = self.canvas.try_borrow_mut() else {
                return;
            };
            let Some(canvas) = canvas.as_mut() else {
                return;
            };
            let Ok(mut damage) = self.damage.try_borrow_mut() else {
                return;
            };
            let mut painted = Rects::default();
            if self.dirty.get() {
                let size = canvas.size();
                if self.paint_canvas(canvas.pixels(), size) {
                    self.dirty.set(false);
                    painted = std::mem::take(&mut *damage);
                }
            }
            let Ok(mut composer) = self.composer.try_borrow_mut() else {
                return;
            };
            composer.as_mut().is_some_and(|c| {
                (!painted.is_empty() || c.due()) && c.present(canvas.pixels(), &painted).is_err()
            })
        };
        if lost {
            self.lost(hwnd);
        }
        self.repaint_if_busy(hwnd);
        probe::painted();
    }

    /// The handler was busy at a paint: its damage waits for the next one, of the whole window.
    fn repaint_if_busy(&self, hwnd: HWND) {
        if self.dirty.get() {
            // SAFETY: hwnd is live. Sends no message.
            unsafe { InvalidateRect(hwnd, null(), 0) };
        }
    }

    /// Shows `gpu`'s swap chain in this new window, over its system backdrop. False if it can't.
    fn show_swap_chain(&self, hwnd: HWND, gpu: Gpu) -> bool {
        let warp = gpu.warp();
        let Some(composer) = Composer::new(gpu, hwnd, self.size.get()) else {
            return false;
        };
        let Ok(mut slot) = self.composer.try_borrow_mut() else {
            return false;
        };
        *slot = Some(composer);
        extend_frame(hwnd);
        apply_backdrop(hwnd, self.backdrop.get());
        probe::presenter(true, warp);
        true
    }

    /// Takes the handler out of a window about to be destroyed, for a GDI window: an [`Inert`] one
    /// takes its place, and destroying this window doesn't end the loop.
    fn give_back(&self) -> Option<Box<dyn Handler>> {
        let mut handler = self.handler.try_borrow_mut().ok()?;
        self.quit_on_destroy.set(false);
        Some(std::mem::replace(&mut *handler, Box::new(Inert)))
    }

    /// The device was lost (TD-0009 §5.2): rebuilt on hardware, or on WARP after a second loss
    /// within a minute.
    fn lost(&self, hwnd: HWND) {
        if let Kind::Popup { owner, .. } = self.kind {
            self.popup_lost(hwnd, owner);
            return;
        }
        let now = Instant::now();
        let device = after_loss(self.lost_at.replace(Some(now)), now);
        self.rebuild(hwnd, device);
    }

    /// A new presenter in place of the old one, on `device` or else WARP, presented whole at the
    /// next paint. The handler hears if the presenter changed; if no device can be made, the next
    /// paint tries again. Within [`REBUILD_GAP`] of the last rebuild, the old one goes now and
    /// the new one waits on [`REBUILD_TIMER`].
    fn rebuild(&self, hwnd: HWND, device: Device) {
        // A popup presents on its owner's devices, whatever kind they are.
        if let Kind::Popup { owner, .. } = self.kind {
            self.popup_lost(hwnd, owner);
            return;
        }
        let now = Instant::now();
        let soon = self
            .rebuilt_at
            .get()
            .is_some_and(|t| now.saturating_duration_since(t) < REBUILD_GAP);
        let warp = {
            let Ok(mut slot) = self.composer.try_borrow_mut() else {
                return;
            };
            // The old one goes first: a window has one composition target at a time.
            *slot = None;
            if soon || self.rebuild_on.get().is_some() {
                if self.rebuild_on.replace(Some(device)).is_none() {
                    let gap = u32::try_from(REBUILD_GAP.as_millis()).unwrap_or(u32::MAX);
                    // SAFETY: hwnd is live; WM_TIMER comes through the loop (no callback).
                    if unsafe { SetTimer(hwnd, REBUILD_TIMER, gap, None) } == 0 {
                        // No timer: the next paint tries again.
                        self.rebuild_on.set(None);
                    }
                }
                return;
            }
            self.rebuilt_at.set(Some(now));
            let size = self.size.get();
            let made = match device {
                Device::Hardware => Composer::open(hwnd, size, Device::Hardware),
                Device::Warp => None,
            }
            .or_else(|| Composer::open(hwnd, size, Device::Warp));
            let Some(composer) = made else {
                return;
            };
            let on_warp = composer.warp();
            *slot = Some(composer);
            on_warp
        };
        probe::presenter(true, warp);
        let was = self.presenter.get();
        let now = Presenter {
            composed: true,
            hardware: !warp,
            // Hardware lost for WARP: the materials fall back to solid (TD-0009 §5.2).
            device_lost: warp && (was.hardware || was.device_lost),
        };
        if now != was {
            self.presenter.set(now);
            self.send(hwnd, Event::Presenter(now));
        }
        // SAFETY: hwnd is live. Sends no message; the paint presents the canvas whole.
        unsafe { InvalidateRect(hwnd, null(), 0) };
    }
}

/// Lets DWM draw the system backdrop under all of a composed window's client area.
fn extend_frame(hwnd: HWND) {
    let all = Margins {
        left: -1,
        right: -1,
        top: -1,
        bottom: -1,
    };
    // SAFETY: hwnd is live, and the margins a live local read during the call. Without DWM
    // (`WinPE`) it fails, and nothing changes.
    unsafe { DwmExtendFrameIntoClientArea(hwnd, &raw const all) };
}

/// Sets the system backdrop DWM draws behind a composed window. Before Windows 11 22H2 the
/// attribute doesn't exist and nothing changes; the caller composes only from there.
fn apply_backdrop(hwnd: HWND, backdrop: Backdrop) {
    let kind = match backdrop {
        Backdrop::None => DWMSBT_NONE,
        Backdrop::Mica => DWMSBT_MAINWINDOW,
        Backdrop::Transient => DWMSBT_TRANSIENTWINDOW,
    };
    // SAFETY: hwnd is live; the attribute's value is one DWM_SYSTEMBACKDROP_TYPE, read during the
    // call.
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            u32::try_from(DWMWA_SYSTEMBACKDROP_TYPE).unwrap_or(0),
            (&raw const kind).cast(),
            u32::try_from(size_of_val(&kind)).unwrap_or(0),
        )
    };
}

/// The client area's pixels: GDI's DIB section, or memory a composed window uploads from.
enum Canvas {
    Dib(Dib),
    Memory(Vec<u32>, SizePx),
}

impl Canvas {
    /// `None` if the size doesn't fit or memory runs out; the window then shows nothing until its
    /// next resize.
    fn new(size: SizePx, composed: bool) -> Option<Self> {
        if !composed {
            return Dib::new(size).map(Self::Dib);
        }
        let len = usize::try_from(u64::from(size.w) * u64::from(size.h)).ok()?;
        let mut pixels = Vec::new();
        pixels.try_reserve_exact(len).ok()?;
        pixels.resize(len, 0);
        Some(Self::Memory(pixels, size))
    }

    fn size(&self) -> SizePx {
        match self {
            Self::Dib(dib) => dib.size,
            Self::Memory(_, size) => *size,
        }
    }

    fn pixels(&mut self) -> &mut [u32] {
        match self {
            Self::Dib(dib) => dib.pixels(),
            Self::Memory(pixels, _) => pixels,
        }
    }
}

/// The canvas: a top-down 32-bit DIB section selected into its own memory DC.
struct Dib {
    dc: HDC,
    bitmap: HBITMAP,
    /// The DC's bitmap before ours, put back before the DC is deleted.
    old: HGDIOBJ,
    bits: *mut u32,
    len: usize,
    size: SizePx,
}

impl Dib {
    /// `None` if the size doesn't fit GDI or memory runs out; the window then shows nothing until
    /// its next resize.
    fn new(size: SizePx) -> Option<Self> {
        let len = usize::try_from(u64::from(size.w) * u64::from(size.h)).ok()?;
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: u32::try_from(size_of::<BITMAPINFOHEADER>()).ok()?,
                biWidth: i32::try_from(size.w).ok()?,
                // Negative: rows run top to bottom, as the canvas's do.
                biHeight: -i32::try_from(size.h).ok()?,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                // SAFETY: plain data; all-zero is a valid value for the remaining fields.
                ..unsafe { std::mem::zeroed() }
            },
            // SAFETY: as above; a 32-bit BI_RGB DIB has no color table.
            ..unsafe { std::mem::zeroed() }
        };
        // SAFETY: a memory DC compatible with the screen; deleted on every path below.
        let dc = unsafe { CreateCompatibleDC(null_mut()) };
        if dc.is_null() {
            return None;
        }
        let mut bits = null_mut();
        // SAFETY: dc is live, info describes a 32-bit DIB, and bits is a live out-pointer.
        let bitmap = unsafe {
            CreateDIBSection(
                dc,
                &raw const info,
                DIB_RGB_COLORS,
                &raw mut bits,
                null_mut(),
                0,
            )
        };
        if bitmap.is_null() || bits.is_null() {
            // SAFETY: what was created above, deleted once.
            unsafe {
                if !bitmap.is_null() {
                    DeleteObject(bitmap);
                }
                DeleteDC(dc);
            }
            return None;
        }
        // SAFETY: both are live, and the bitmap is in no other DC.
        let old = unsafe { SelectObject(dc, bitmap) };
        Some(Self {
            dc,
            bitmap,
            old,
            bits: bits.cast(),
            len,
            size,
        })
    }

    fn pixels(&mut self) -> &mut [u32] {
        // SAFETY: bits is the DIB's memory: `len` 32-bit pixels (rows of a 32-bit DIB need no
        // padding), page-aligned, alive until drop. `&mut self` makes this the only view.
        unsafe { std::slice::from_raw_parts_mut(self.bits, self.len) }
    }
}

impl Drop for Dib {
    fn drop(&mut self) {
        // SAFETY: the objects new() created, released once, the bitmap after leaving the DC.
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

/// The window size for a client area of `client` at 100 %, at `dpi`. A custom frame's client
/// area starts at the window's top: only the sides and bottom keep a border.
fn outer_size(client: (u32, u32), dpi: u32, custom_frame: bool) -> (i32, i32) {
    let scale = |v: u32| i32::try_from(u64::from(v) * u64::from(dpi) / u64::from(BASE_DPI));
    let mut r = RECT {
        left: 0,
        top: 0,
        right: scale(client.0).unwrap_or(i32::MAX / 2),
        bottom: scale(client.1).unwrap_or(i32::MAX / 2),
    };
    // SAFETY: r is a live local. On failure r stays the client area, which is close enough.
    unsafe { AdjustWindowRectExForDpi(&raw mut r, WS_OVERLAPPEDWINDOW, 0, 0, dpi) };
    let top = if custom_frame { 0 } else { r.top };
    (r.right.saturating_sub(r.left), r.bottom.saturating_sub(top))
}

/// Has a new custom-frame window's frame recalculated (Custom Window Frame Using DWM):
/// `WM_NCCALCSIZE`, then `WM_SIZE`, come back through the procedure. Nothing for a system frame.
fn frame_changed(hwnd: HWND, custom: bool) {
    if !custom {
        return;
    }
    // SAFETY: hwnd is live.
    unsafe {
        SetWindowPos(
            hwnd,
            null_mut(),
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        )
    };
}

/// `WM_NCCALCSIZE` with wParam TRUE, for a custom frame (TD-0009 A5.5): the system's client
/// rectangle with its top put back to the window's, so the sides and bottom keep their resize
/// borders and the caption is the handler's. Maximized, the window reaches past the monitor by
/// the resize border, so the top is inset by that much.
fn nc_calc_size(hwnd: HWND, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let params = lp as *mut NCCALCSIZE_PARAMS;
    // SAFETY: for WM_NCCALCSIZE with wParam TRUE, lp points to the NCCALCSIZE_PARAMS whose first
    // rectangle is the proposed window rectangle, ours to change during the message.
    let top = unsafe { (*params).rgrc[0].top };
    // SAFETY: default handling, with the arguments we were given.
    let result = unsafe { DefWindowProcW(hwnd, WM_NCCALCSIZE, wp, lp) };
    // SAFETY: hwnd is live.
    let inset = if unsafe { IsZoomed(hwnd) } != 0 {
        resize_border(hwnd)
    } else {
        0
    };
    // SAFETY: as above; DefWindowProcW wrote the client rectangle there.
    unsafe { (*params).rgrc[0].top = top.saturating_add(inset) };
    result
}

/// The resize border's thickness at the window's DPI, in pixels: the frame and its padding
/// (`SM_CYFRAME + SM_CXPADDEDBORDER`), which a maximized window reaches past the monitor by.
fn resize_border(hwnd: HWND) -> i32 {
    // SAFETY: hwnd is live; 0 if it isn't.
    let dpi = match unsafe { GetDpiForWindow(hwnd) } {
        0 => BASE_DPI,
        dpi => dpi,
    };
    // SAFETY: no preconditions; 0 for an index the system doesn't know.
    unsafe {
        GetSystemMetricsForDpi(SM_CYFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)
    }
}

/// A non-client message's point (screen coordinates, signed: `GET_X_LPARAM`) in `hwnd`'s client
/// area.
fn client_point(hwnd: HWND, lp: LPARAM) -> PointPx {
    let mut p = POINT {
        x: signed(low(lp)),
        y: signed(high(lp)),
    };
    // SAFETY: hwnd is live; p is a live local. On failure p stays the screen point.
    unsafe { ScreenToClient(hwnd, &raw mut p) };
    PointPx { x: p.x, y: p.y }
}

/// A hit-test code as `WM_NCHITTEST`'s result.
fn hit_code(code: u32) -> LRESULT {
    LRESULT::try_from(code).unwrap_or(0)
}

/// Sizes a new window for its monitor's DPI, then moves it to its saved placement if that's on
/// screen. Returns whether it should open maximized.
fn place(hwnd: HWND, options: &WindowOptions<'_>, system_dpi: u32) -> bool {
    // SAFETY: hwnd is live.
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi != 0 && dpi != system_dpi {
        // It opened on a monitor whose scale isn't the primary's.
        let (w, h) = outer_size(options.size, dpi, options.custom_frame);
        let flags = SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE;
        // SAFETY: hwnd is live; WM_SIZE comes back through the procedure.
        unsafe { SetWindowPos(hwnd, null_mut(), 0, 0, w, h, flags) };
    }
    options
        .placement
        .is_some_and(|p| restore(hwnd, p) && p.maximized)
}

/// Moves a new window to `p`'s rectangle if a 100 × 52 epx strip of its title bar lies in the
/// work area of the monitor there, then scales its size if that monitor's DPI isn't `p.dpi`
/// (TD-0009 A5.5). Returns whether it moved; a placement off every monitor is ignored.
fn restore(hwnd: HWND, p: WindowPlacement) -> bool {
    use windows_sys::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromRect,
    };
    let [left, top, right, bottom] = p.normal;
    let (w, h) = (right.saturating_sub(left), bottom.saturating_sub(top));
    if w <= 0 || h <= 0 || p.dpi == 0 {
        return false;
    }
    let rect = RECT {
        left,
        top,
        right,
        bottom,
    };
    // SAFETY: rect is valid for the call.
    let monitor = unsafe { MonitorFromRect(&raw const rect, MONITOR_DEFAULTTONULL) };
    if monitor.is_null() {
        return false;
    }
    let mut info = MONITORINFO {
        cbSize: u32::try_from(size_of::<MONITORINFO>()).unwrap_or(0),
        rcMonitor: rect,
        rcWork: rect,
        dwFlags: 0,
    };
    // SAFETY: monitor is a live handle, and info's size is set.
    if unsafe { GetMonitorInfoW(monitor, &raw mut info) } == 0 {
        return false;
    }
    let work = info.rcWork;
    if !bar_shows(
        p.normal,
        p.dpi,
        [work.left, work.top, work.right, work.bottom],
    ) {
        return false;
    }
    let flags = SWP_NOZORDER | SWP_NOACTIVATE;
    // SAFETY: hwnd is live; WM_SIZE (and WM_DPICHANGED) come back through the procedure.
    unsafe { SetWindowPos(hwnd, null_mut(), left, top, w, h, flags) };
    // SAFETY: hwnd is live.
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi != 0 && dpi != u32::from(p.dpi) {
        let scale =
            |v: i32| i32::try_from(i64::from(v) * i64::from(dpi) / i64::from(p.dpi)).unwrap_or(v);
        // SAFETY: as above.
        unsafe { SetWindowPos(hwnd, null_mut(), left, top, scale(w), scale(h), flags) };
    }
    true
}

/// Whether a window at `normal`, in screen pixels at `dpi`, has a strip of its title bar 100 epx
/// wide and 52 epx tall inside `work`.
fn bar_shows(normal: [i32; 4], dpi: u16, work: [i32; 4]) -> bool {
    let epx = |v: i64| v * i64::from(dpi) / 96;
    let [left, top, right, _] = normal.map(i64::from);
    let [wl, wt, wr, wb] = work.map(i64::from);
    right.min(wr) - left.max(wl) >= epx(100) && top >= wt && top + epx(52) <= wb
}

/// Back (`true`) or Forward, if a `WM_APPCOMMAND` is `APPCOMMAND_BROWSER_BACKWARD` or `_FORWARD`.
/// The window answers TRUE when the handler used it; otherwise `DefWindowProc` offers it to the
/// parent.
fn browser_history(lp: LPARAM) -> Option<bool> {
    // GET_APPCOMMAND_LPARAM: the high word without the device bits (FAPPCOMMAND_MASK).
    #[allow(clippy::cast_sign_loss, reason = "the bits of an LPARAM")]
    match ((lp as usize) >> 16) & 0x0FFF {
        APPCOMMAND_BROWSER_BACKWARD => Some(true),
        APPCOMMAND_BROWSER_FORWARD => Some(false),
        _ => None,
    }
}

/// Whether a `WM_DEVICECHANGE` is a volume's arrival or removal (`DBT_DEVTYP_VOLUME`).
fn volume_changed(wp: WPARAM, lp: LPARAM) -> bool {
    let event = u32::try_from(wp).unwrap_or(0);
    if !matches!(event, DBT_DEVICEARRIVAL | DBT_DEVICEREMOVECOMPLETE) || lp == 0 {
        return false;
    }
    // SAFETY: for these two events lp points to a DEV_BROADCAST_HDR that starts the device's
    // structure, readable during the message; its size is checked before its type is trusted.
    let header = unsafe { &*(lp as *const DEV_BROADCAST_HDR) };
    usize::try_from(header.dbch_size).unwrap_or(0) >= size_of::<DEV_BROADCAST_HDR>()
        && header.dbch_devicetype == DBT_DEVTYP_VOLUME
}

/// The low word of an `LPARAM`, unsigned (`LOWORD`).
fn low(lp: LPARAM) -> u32 {
    u32::try_from(lp & 0xFFFF).unwrap_or(0)
}

/// The high word of an `LPARAM`, unsigned (`HIWORD`).
fn high(lp: LPARAM) -> u32 {
    u32::try_from((lp >> 16) & 0xFFFF).unwrap_or(0)
}

/// A word of an `LPARAM` as a signed coordinate (`GET_X_LPARAM`): positions left of or above the
/// client area, while the window holds the pointer, are negative.
fn signed(word: u32) -> i32 {
    let w = i32::try_from(word).unwrap_or(0);
    if w >= 0x8000 { w - 0x1_0000 } else { w }
}

/// `WM_LBUTTONDOWN`'s `wParam` flags for Shift and Ctrl (WinUser.h's `MK_SHIFT`, `MK_CONTROL`).
const MK_SHIFT: WPARAM = 0x0004;
const MK_CONTROL: WPARAM = 0x0008;

/// A button press that could begin a double-click.
#[derive(Clone, Copy)]
struct Press {
    hwnd: HWND,
    /// Its message: `WM_LBUTTONDOWN`, `WM_RBUTTONDOWN`, ...
    button: u32,
    at: PointPx,
    /// Its message time.
    time: i32,
}

thread_local! {
    /// The last press on any of this thread's windows (the main window and its popups). A
    /// double-click's second press clears it, so a third begins anew.
    static LAST_PRESS: Cell<Option<Press>> = const { Cell::new(None) };
}

/// Whether `button` pressed at `at` on `hwnd`, now (the message's time), is a double-click's
/// second, as Windows counts them: the same button on the same window as the last press on any
/// of the thread's windows, within `GetDoubleClickTime` of it, and within the double-click
/// rectangle (`SM_CXDOUBLECLK` by `SM_CYDOUBLECLK`) centered on it.
fn double_click(hwnd: HWND, button: u32, at: PointPx) -> bool {
    // SAFETY: no preconditions; the time of the message being handled.
    let now = unsafe { GetMessageTime() };
    // SAFETY: no preconditions.
    let (limit, w, h) = unsafe {
        (
            GetDoubleClickTime(),
            GetSystemMetrics(SM_CXDOUBLECLK),
            GetSystemMetrics(SM_CYDOUBLECLK),
        )
    };
    LAST_PRESS.with(|last| {
        let double = last.get().is_some_and(|p| {
            // Message times wrap after 49.7 days; the difference doesn't.
            let elapsed = now.wrapping_sub(p.time).unsigned_abs();
            p.hwnd == hwnd
                && p.button == button
                && elapsed <= limit
                && 2 * (at.x - p.at.x).abs() <= w
                && 2 * (at.y - p.at.y).abs() <= h
        });
        last.set((!double).then_some(Press {
            hwnd,
            button,
            at,
            time: now,
        }));
        double
    })
}

fn point(lp: LPARAM) -> PointPx {
    PointPx {
        x: signed(low(lp)),
        y: signed(high(lp)),
    }
}

fn mods() -> Mods {
    // SAFETY: no preconditions; the high bit is set while the key is down.
    let down = |vk: u16| unsafe { GetKeyState(i32::from(vk)) } < 0;
    Mods {
        shift: down(VK_SHIFT),
        ctrl: down(VK_CONTROL),
        alt: down(VK_MENU),
        win: down(VK_LWIN) || down(VK_RWIN),
    }
}

#[cfg(test)]
mod tests {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        PM_REMOVE, PeekMessageW, PostMessageW, SendMessageW,
    };

    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::gui::{Activity, Compose, Notice, NoticeKind, Realize, compose::on_wine};

    #[test]
    fn words_of_an_lparam() {
        let lp: LPARAM = 0x0002_FFFF;
        assert_eq!(low(lp), 0xFFFF);
        assert_eq!(high(lp), 2);
        assert_eq!(point(lp), PointPx { x: -1, y: 2 });
        assert_eq!(signed(0x7FFF), 0x7FFF);
        assert_eq!(signed(0x8000), -0x8000);
    }

    #[test]
    fn a_dib_is_one_top_down_buffer_of_the_client_size() {
        let mut dib = Dib::new(SizePx { w: 3, h: 2 }).expect("a 3x2 DIB");
        assert_eq!(dib.pixels().len(), 6);
        dib.pixels()[5] = 0xFF11_2233;
        assert_eq!(dib.pixels()[5], 0xFF11_2233);
        assert!(
            Dib::new(SizePx {
                w: u32::MAX,
                h: u32::MAX
            })
            .is_none()
        );
    }

    /// The events a [`Recorder`] got, shared with the test.
    type Log = Rc<RefCell<Vec<Event>>>;

    /// Records what its window tells it. It damages the whole canvas when resized, wants frames
    /// until it has had `frames` of them, and closes when asked.
    struct Recorder {
        events: Log,
        paints: Rc<Cell<u32>>,
        frames: u32,
    }

    impl Handler for Recorder {
        fn event(&mut self, event: Event, cx: &mut WindowCx<'_>) -> bool {
            self.events.borrow_mut().push(event);
            match event {
                Event::Resize(size) => {
                    let (x1, y1) = (i32::try_from(size.w), i32::try_from(size.h));
                    cx.invalidate(RectPx {
                        x0: 0,
                        y0: 0,
                        x1: x1.unwrap_or(0),
                        y1: y1.unwrap_or(0),
                    });
                    cx.want_frames(self.frames > 0);
                }
                Event::Frame => {
                    self.frames = self.frames.saturating_sub(1);
                    if self.frames == 0 {
                        cx.want_frames(false);
                        // SAFETY: a posted message to this test's live window.
                        unsafe { PostMessageW(cx.hwnd, WM_CLOSE, 0, 0) };
                    }
                }
                Event::Close => cx.close(),
                _ => {}
            }
            true
        }

        fn paint(&mut self, frame: &mut Frame<'_>) {
            frame.pixels.fill(0xFF33_6699);
            self.paints.set(self.paints.get() + 1);
        }
    }

    fn open(frames: u32) -> (Window, Log, Rc<Cell<u32>>) {
        open_with(frames, Compose::Never)
    }

    fn open_with(frames: u32, compose: Compose) -> (Window, Log, Rc<Cell<u32>>) {
        open_placed(frames, compose, None)
    }

    fn open_placed(
        frames: u32,
        compose: Compose,
        placement: Option<WindowPlacement>,
    ) -> (Window, Log, Rc<Cell<u32>>) {
        let events = Rc::new(RefCell::new(Vec::new()));
        let paints = Rc::new(Cell::new(0));
        let handler = Recorder {
            events: Rc::clone(&events),
            paints: Rc::clone(&paints),
            frames,
        };
        let options = WindowOptions {
            title: "dpro-win gui test",
            size: (320, 200),
            min_size: (100, 100),
            compose,
            custom_frame: false,
            placement,
        };
        let window = Window::new(&options, Box::new(handler)).expect("a window");
        (window, events, paints)
    }

    #[test]
    fn the_handler_learns_the_env_the_dpi_then_the_size_and_paints_its_damage() {
        let (window, events, paints) = open(0);
        let recorded = events.borrow().clone();
        let [
            Event::Presenter(presenter),
            Event::Env(env),
            Event::Dpi(dpi),
            ..,
        ] = recorded[..]
        else {
            panic!(
                "the first events aren't the presenter, the environment and the DPI: {recorded:?}"
            );
        };
        assert_eq!(presenter, Presenter::default(), "GDI");
        assert_eq!(env, Env::read());
        let scaled = |v: u32| v * dpi / BASE_DPI;
        assert_eq!(
            recorded.last(),
            Some(&Event::Resize(SizePx {
                w: scaled(320),
                h: scaled(200)
            })),
            "{recorded:?}"
        );
        // The handler damaged the canvas; painting asks it once, and only once.
        assert_eq!(paints.get(), 0);
        // SAFETY: a message sent to this test's live window, on its thread.
        unsafe { SendMessageW(window.hwnd, WM_PAINT, 0, 0) };
        assert_eq!(paints.get(), 1);
        // SAFETY: as above.
        unsafe { SendMessageW(window.hwnd, WM_PAINT, 0, 0) };
        assert_eq!(paints.get(), 1, "nothing new was damaged");
    }

    /// The last presenter the handler heard of.
    fn last_presenter(events: &Log) -> Option<Presenter> {
        events.borrow().iter().rev().find_map(|e| match e {
            Event::Presenter(p) => Some(*p),
            _ => None,
        })
    }

    /// T2 and T3: a window that may compose does, or (Wine) falls back to GDI for the same handler;
    /// either way the handler heard which, and paints its damage once.
    #[test]
    fn a_window_that_may_compose_presents_or_falls_back_to_gdi() {
        let (window, events, paints) = open_with(0, Compose::Any);
        let presenter = last_presenter(&events).expect("a presenter");
        println!("presenter: {presenter:?}");
        // SAFETY: this test's window, on its thread.
        let (composed, has_composer) =
            unsafe { with_state(window.hwnd, |s| (s.composed, s.composer.borrow().is_some())) }
                .expect("a live window");
        assert_eq!(presenter.composed, composed, "{:?}", events.borrow());
        assert_eq!(has_composer, composed);
        if !on_wine() {
            assert!(composed, "Windows always has WARP and DirectComposition");
        }
        assert!(!presenter.device_lost);
        // SAFETY: messages sent to this test's live window, on its thread.
        unsafe { SendMessageW(window.hwnd, WM_PAINT, 0, 0) };
        assert_eq!(paints.get(), 1);
        // SAFETY: as above.
        unsafe { SendMessageW(window.hwnd, WM_PAINT, 0, 0) };
        assert_eq!(paints.get(), 1, "nothing new was damaged");
    }

    /// T3: a lost device is rebuilt in the same window, and a move from hardware to WARP reaches
    /// the handler, so its materials go solid (TD-0009 §5.2).
    #[test]
    fn a_lost_device_is_rebuilt_and_leaving_hardware_is_heard() {
        let (window, events, paints) = open_with(0, Compose::Any);
        let hwnd = window.hwnd;
        // SAFETY: this test's window, on its thread (for every block below).
        if unsafe { with_state(hwnd, |s| s.composed) } != Some(true) {
            assert!(on_wine(), "{:?}", events.borrow());
            return;
        }
        // SAFETY: as above.
        let composer = |f: fn(&Composer) -> bool| unsafe {
            with_state(hwnd, |s| s.composer.borrow().as_ref().map(f)).flatten()
        };
        // SAFETY: as above.
        unsafe { SendMessageW(hwnd, WM_PAINT, 0, 0) };
        assert_eq!((paints.get(), composer(Composer::due)), (1, Some(false)));
        // As if it had composed on hardware: the runner has no GPU, so rebuilds land on WARP.
        let hardware = Presenter {
            composed: true,
            hardware: true,
            device_lost: false,
        };
        // SAFETY: as above.
        unsafe {
            with_state(hwnd, |s| {
                s.presenter.set(hardware);
                s.lost(hwnd);
            })
        };
        let warp = Presenter {
            composed: true,
            hardware: false,
            device_lost: true,
        };
        assert_eq!(last_presenter(&events), Some(warp));
        assert_eq!(composer(Composer::warp), Some(true));
        // A second loss within a minute, and a second of the last rebuild: the lost presenter
        // goes at once, and the new one, on WARP, waits on the timer.
        let heard = events.borrow().len();
        // SAFETY: as above.
        let waiting = unsafe {
            with_state(hwnd, |s| {
                s.lost(hwnd);
                s.rebuild_on.get()
            })
        };
        assert_eq!(waiting, Some(Some(Device::Warp)));
        assert_eq!(composer(Composer::warp), None);
        // Paints meanwhile neither rebuild nor spin.
        // SAFETY: as above.
        unsafe { SendMessageW(hwnd, WM_PAINT, 0, 0) };
        assert_eq!(composer(Composer::warp), None);
        // SAFETY: as above; the timer's message, as the loop would dispatch it.
        unsafe { SendMessageW(hwnd, WM_TIMER, REBUILD_TIMER, 0) };
        assert_eq!(composer(Composer::warp), Some(true));
        assert_eq!(events.borrow().len(), heard, "{:?}", events.borrow());
        // The new buffers show the canvas without the handler painting again.
        assert_eq!(composer(Composer::due), Some(true));
        // SAFETY: as above.
        unsafe { SendMessageW(hwnd, WM_PAINT, 0, 0) };
        assert_eq!((paints.get(), composer(Composer::due)), (1, Some(false)));
    }

    /// A settings signal reaches the handler only when a setting it sees changed.
    #[test]
    fn only_a_changed_environment_reaches_the_handler() {
        let (window, events, _) = open(0);
        let before = events.borrow().len();
        let power = WPARAM::try_from(PBT_POWERSETTINGCHANGE).expect("a WPARAM");
        // SAFETY: messages sent to this test's live window, on its thread.
        unsafe {
            SendMessageW(window.hwnd, WM_SETTINGCHANGE, 0, 0);
            SendMessageW(window.hwnd, WM_SYSCOLORCHANGE, 0, 0);
            SendMessageW(window.hwnd, WM_POWERBROADCAST, power, 0);
        };
        assert_eq!(events.borrow().len(), before, "{:?}", events.borrow());
        // As if the user switched apps to dark since the last reading.
        let real = Env::read();
        // SAFETY: this test's window, on its thread.
        unsafe {
            with_state(window.hwnd, |s| {
                s.env.set(Env {
                    dark: !real.dark,
                    ..real
                });
            })
        };
        // SAFETY: as above.
        unsafe { SendMessageW(window.hwnd, WM_SETTINGCHANGE, 0, 0) };
        assert_eq!(events.borrow().last(), Some(&Event::Env(real)));
        // SAFETY: as above.
        let heard = unsafe { with_state(window.hwnd, |s| s.env.get()) };
        assert_eq!(heard, Some(real));
    }

    /// Characters reach the handler whole: a surrogate pair as one, an unpaired half not at all.
    /// The wake timer fires once.
    #[test]
    fn typed_characters_arrive_whole_and_a_wake_fires_once() {
        let (window, events, _) = open(0);
        let hwnd = window.hwnd;
        let before = events.borrow().len();
        // SAFETY: messages sent to this test's live window, on its thread.
        unsafe {
            SendMessageW(hwnd, WM_CHAR, 0x61, 0);
            // U+1F600: D83D DE00. Then a lone low half, and a high half another character ends.
            SendMessageW(hwnd, WM_CHAR, 0xD83D, 0);
            SendMessageW(hwnd, WM_CHAR, 0xDE00, 0);
            SendMessageW(hwnd, WM_CHAR, 0xDE00, 0);
            SendMessageW(hwnd, WM_CHAR, 0xD83D, 0);
            SendMessageW(hwnd, WM_CHAR, 0x62, 0);
        };
        let chars: Vec<Event> = events.borrow()[before..].to_vec();
        assert_eq!(
            chars,
            [Event::Char('a'), Event::Char('\u{1F600}'), Event::Char('b')]
        );
        // SAFETY: this test's window, on its thread.
        unsafe {
            with_state(hwnd, |state| {
                WindowCx {
                    hwnd,
                    state,
                    surface: Surface::Main,
                }
                .wake_after(Some(10));
            })
        };
        let pump = || {
            // SAFETY: plain data; all-zero is a valid value.
            let mut msg: MSG = unsafe { std::mem::zeroed() };
            // SAFETY: msg is a live local; the timer's message is dispatched to the window.
            while unsafe { PeekMessageW(&raw mut msg, null_mut(), 0, 0, PM_REMOVE) } != 0 {
                // SAFETY: msg is the message PeekMessageW just filled.
                unsafe { DispatchMessageW(&raw const msg) };
            }
        };
        let wakes = || {
            events
                .borrow()
                .iter()
                .filter(|e| **e == Event::Wake)
                .count()
        };
        let start = Instant::now();
        while wakes() == 0 && start.elapsed() < Duration::from_secs(5) {
            pump();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(wakes(), 1, "{:?}", events.borrow());
        // One shot: nothing more comes.
        std::thread::sleep(Duration::from_millis(60));
        pump();
        assert_eq!(wakes(), 1);
        // SAFETY: as above.
        assert_eq!(unsafe { with_state(hwnd, |s| s.wake.get()) }, Some(false));
        drop(window);
        // Take the WM_QUIT the destroyed window posted.
        pump();
    }

    #[test]
    fn frames_tick_until_the_handler_stops_them_and_closing_ends_the_loop() {
        let (window, events, _) = open(3);
        window.run().expect("the loop");
        let recorded = events.borrow().clone();
        let frames = recorded.iter().filter(|e| **e == Event::Frame).count();
        assert_eq!(frames, 3, "{recorded:?}");
        assert_eq!(recorded.last(), Some(&Event::Close));
        // The window is gone, and with it the state and the handler.
        assert_eq!(window.life.get(), Life::Gone);
        assert_eq!(Rc::strong_count(&events), 1);
        drop(window);
    }

    /// Serves a window with one button whose label counts its clicks, and logs what it's asked.
    /// A realize counts as a click, so the update after it differs.
    struct Accessible {
        log: Rc<RefCell<Vec<String>>>,
        clicks: u32,
        /// The updates served, which a client's thread can read.
        updates: Arc<AtomicUsize>,
        /// Notices' texts waiting to be asked for (TD-0009 A4.5).
        notices: Rc<RefCell<Vec<String>>>,
    }

    impl Accessible {
        fn new(log: &Rc<RefCell<Vec<String>>>) -> Self {
            Self {
                log: Rc::clone(log),
                clicks: 0,
                updates: Arc::new(AtomicUsize::new(0)),
                notices: Rc::default(),
            }
        }
    }

    impl Accessible {
        fn tree(&self) -> accesskit::TreeUpdate {
            use accesskit::{Action, Node, NodeId, Role, TreeId, TreeInfo, TreeUpdate};
            let mut root = Node::new(Role::Window);
            root.set_children(vec![NodeId(1)]);
            let mut button = Node::new(Role::Button);
            button.set_label(format!("clicked {}", self.clicks));
            button.add_action(Action::Click);
            TreeUpdate {
                nodes: vec![(NodeId(0), root), (NodeId(1), button)],
                tree: Some(TreeInfo::new(NodeId(0))),
                tree_id: TreeId::ROOT,
                focus: NodeId(0),
            }
        }
    }

    impl Handler for Accessible {
        fn event(&mut self, _: Event, _: &mut WindowCx<'_>) -> bool {
            true
        }

        fn paint(&mut self, _: &mut Frame<'_>) {}

        fn a11y_tree(&mut self, _: Surface) -> Option<accesskit::TreeUpdate> {
            self.log.borrow_mut().push("tree".into());
            Some(self.tree())
        }

        fn a11y_update(&mut self, _: Surface) -> Option<accesskit::TreeUpdate> {
            self.log.borrow_mut().push("update".into());
            self.updates.fetch_add(1, Ordering::SeqCst);
            Some(self.tree())
        }

        fn a11y_action(&mut self, request: &accesskit::ActionRequest, _: &mut WindowCx<'_>) {
            self.log
                .borrow_mut()
                .push(format!("{:?} {}", request.action, request.target_node.0));
            self.clicks += 1;
        }

        fn a11y_realize(&mut self, request: &Realize, _: &mut WindowCx<'_>) -> Realized {
            self.clicks += 1;
            match request {
                Realize::Row { row, .. } => {
                    self.log.borrow_mut().push(format!("realize row {row}"));
                    Realized::Row(*row)
                }
                Realize::Named { name, .. } => {
                    self.log.borrow_mut().push(format!("find {name}"));
                    Realized::NotFound
                }
            }
        }

        fn a11y_notices(&mut self, surface: Surface, out: &mut Vec<Notice>) {
            for text in self.notices.borrow_mut().drain(..) {
                self.log
                    .borrow_mut()
                    .push(format!("notice {text} ({surface:?})"));
                out.push(Notice {
                    text,
                    kind: NoticeKind::ActionCompleted,
                    important: false,
                    replace: true,
                    activity: Activity::Copy,
                });
            }
        }
    }

    fn accessible_window(log: &Rc<RefCell<Vec<String>>>) -> (Window, Arc<AtomicUsize>) {
        let handler = Accessible::new(log);
        let updates = Arc::clone(&handler.updates);
        let options = WindowOptions {
            title: "dpro-win a11y test",
            size: (200, 100),
            min_size: (100, 100),
            compose: Compose::Never,
            custom_frame: false,
            placement: None,
        };
        let window = Window::new(&options, Box::new(handler)).expect("a window");
        // UiaRootObjectId, as a UI Automation client's first request sends it.
        // SAFETY: a message sent to this test's live window, on its thread.
        unsafe { SendMessageW(window.hwnd, WM_GETOBJECT, 0, -25) };
        (window, updates)
    }

    /// Dispatches this thread's waiting messages.
    fn pump_all() {
        // SAFETY: plain data; all-zero is a valid value.
        let mut msg: MSG = unsafe { std::mem::zeroed() };
        // SAFETY: msg is a live local; each message goes to its window.
        while unsafe { PeekMessageW(&raw mut msg, null_mut(), 0, 0, PM_REMOVE) } != 0 {
            // SAFETY: msg is the message PeekMessageW just filled.
            unsafe { DispatchMessageW(&raw const msg) };
        }
    }

    fn row_7() -> Realize {
        Realize::Row {
            tree: accesskit::TreeId::ROOT,
            table: accesskit::NodeId(1),
            row: 7,
        }
    }

    /// T2: a client's thread waits while the UI thread builds the row; the update that holds it
    /// is served before the answer goes back.
    #[test]
    fn a_realize_waits_for_the_ui_thread_which_serves_its_update_first() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let (window, updates) = accessible_window(&log);
        // SAFETY: as above.
        let requests =
            unsafe { with_state(window.hwnd, |s| Arc::clone(&s.requests)) }.expect("a live window");
        let client = std::thread::spawn(move || {
            let found = requests.realize(&row_7());
            let missing = requests.realize(&Realize::Named {
                tree: accesskit::TreeId::ROOT,
                table: accesskit::NodeId(1),
                after: Some(7),
                name: "Zeta".into(),
            });
            (found, updates.load(Ordering::SeqCst), missing)
        });
        let start = Instant::now();
        while !client.is_finished() && start.elapsed() < Duration::from_secs(5) {
            pump_all();
            std::thread::yield_now();
        }
        let (found, served, missing) = client.join().expect("the client thread");
        assert_eq!(found, Realized::Row(7));
        assert_eq!(missing, Realized::NotFound);
        assert!(served >= 1, "the update came after the answer");
        assert_eq!(
            *log.borrow(),
            ["tree", "realize row 7", "update", "find Zeta", "update"]
        );
        drop(window);
        pump_all();
    }

    /// T2: on the UI thread itself, a realize can't wait for it; a client whose UI thread doesn't
    /// answer within the timeout gets nothing, and the late message runs nothing.
    #[test]
    fn a_realize_the_ui_thread_can_t_answer_is_unavailable() {
        assert_eq!(Requests::default().realize(&row_7()), Realized::Unavailable);
        let log = Rc::new(RefCell::new(Vec::new()));
        let (window, _) = accessible_window(&log);
        // SAFETY: as above.
        let requests =
            unsafe { with_state(window.hwnd, |s| Arc::clone(&s.requests)) }.expect("a live window");
        assert_eq!(requests.realize(&row_7()), Realized::Unavailable);
        // This thread doesn't pump while the client waits.
        let start = Instant::now();
        let answer = std::thread::spawn(move || requests.realize(&row_7()))
            .join()
            .expect("the client thread");
        let waited = start.elapsed();
        assert_eq!(answer, Realized::Unavailable);
        let timeout = Duration::from_millis(u64::from(crate::gui::a11y::REALIZE_TIMEOUT_MS));
        assert!(
            waited >= timeout.mul_f32(0.8) && waited < timeout * 4,
            "waited {waited:?}"
        );
        pump_all();
        assert_eq!(*log.borrow(), ["tree"]);
        drop(window);
        pump_all();
    }

    /// T2 (Wine's UI Automation): a client's first request gets the handler's tree; a request
    /// from another thread reaches the handler on the UI thread, and the change is served after.
    #[test]
    fn ui_automation_gets_the_tree_and_requests_reach_the_ui_thread() {
        use accesskit::{Action, ActionHandler, ActionRequest, NodeId, TreeId};
        let log = Rc::new(RefCell::new(Vec::new()));
        let handler = Accessible::new(&log);
        let options = WindowOptions {
            title: "dpro-win a11y test",
            size: (200, 100),
            min_size: (100, 100),
            compose: Compose::Never,
            custom_frame: false,
            placement: None,
        };
        let window = Window::new(&options, Box::new(handler)).expect("a window");
        // Events before any client asked don't ask the handler for its tree.
        // SAFETY: a message sent to this test's live window, on its thread.
        unsafe { SendMessageW(window.hwnd, WM_SETFOCUS, 0, 0) };
        assert_eq!(log.borrow().len(), 0, "{:?}", log.borrow());
        // UiaRootObjectId, as a UI Automation client's first request sends it.
        // SAFETY: as above.
        unsafe { SendMessageW(window.hwnd, WM_GETOBJECT, 0, -25) };
        assert_eq!(log.borrow().first().map(String::as_str), Some("tree"));
        // SAFETY: as above.
        let requests =
            unsafe { with_state(window.hwnd, |s| Arc::clone(&s.requests)) }.expect("a live window");
        std::thread::spawn(move || {
            ToUiThread(requests).do_action(ActionRequest {
                action: Action::Click,
                target_tree: TreeId::ROOT,
                target_node: NodeId(1),
                data: None,
            });
        })
        .join()
        .expect("the client thread");
        // SAFETY: plain data; all-zero is a valid value.
        let mut msg: MSG = unsafe { std::mem::zeroed() };
        // SAFETY: msg is a live local; the posted wake is dispatched to the window.
        while unsafe { PeekMessageW(&raw mut msg, null_mut(), 0, 0, PM_REMOVE) } != 0 {
            // SAFETY: msg is the message PeekMessageW just filled.
            unsafe { DispatchMessageW(&raw const msg) };
        }
        assert_eq!(*log.borrow(), ["tree", "Click 1", "update"]);
        drop(window);
        // SAFETY: as above; takes the WM_QUIT the destroyed window posted.
        while unsafe { PeekMessageW(&raw mut msg, null_mut(), 0, 0, PM_REMOVE) } != 0 {}
    }

    /// T2 (TD-0009 A4.5, slice 7b): the handler's notices are asked for only once a client has
    /// asked for the tree, then after every event, after its update; each reaches the adapter,
    /// which queues it where Windows has `UiaRaiseNotificationEvent`. Wine's
    /// `uiautomationcore` takes one path or the other without a panic; the test prints which.
    #[test]
    fn notices_reach_the_adapter_after_the_update_once_a_client_listens() {
        let log = Rc::new(RefCell::new(Vec::new()));
        let handler = Accessible::new(&log);
        let notices = Rc::clone(&handler.notices);
        notices.borrow_mut().push("Copied.".into());
        let options = WindowOptions {
            title: "dpro-win notice test",
            size: (200, 100),
            min_size: (100, 100),
            compose: Compose::Never,
            custom_frame: false,
            placement: None,
        };
        let window = Window::new(&options, Box::new(handler)).expect("a window");
        // An event before any client asked: the handler isn't asked, and the notice waits.
        // SAFETY: a message sent to this test's live window, on its thread.
        unsafe { SendMessageW(window.hwnd, WM_SETFOCUS, 0, 0) };
        assert!(log.borrow().is_empty(), "{:?}", log.borrow());
        assert_eq!(notices.borrow().len(), 1);
        // A client asks (UiaRootObjectId), then an event: the update, then the notice.
        // SAFETY: as above.
        unsafe { SendMessageW(window.hwnd, WM_GETOBJECT, 0, -25) };
        // SAFETY: as above.
        unsafe { SendMessageW(window.hwnd, WM_SETFOCUS, 0, 0) };
        assert_eq!(
            *log.borrow(),
            ["tree", "update", "notice Copied. (Main)"],
            "the notice comes after the update"
        );
        // One more, raised directly: it reaches the adapter, which queues it or, without the
        // function, drops it.
        notices.borrow_mut().push("Released early.".into());
        // SAFETY: the window is live, on this thread.
        let (handed, queued) =
            unsafe { with_state(window.hwnd, State::a11y_notify) }.expect("a live window");
        assert_eq!(handed, 1);
        assert!(queued <= 1, "{queued}");
        eprintln!(
            "UiaRaiseNotificationEvent under this uiautomationcore: {}",
            if queued == 1 {
                "found, the notice raised"
            } else {
                "missing, the notice dropped"
            }
        );
        drop(window);
        pump_all();
    }

    #[test]
    fn dropping_an_open_window_destroys_it_and_frees_the_handler() {
        let (window, events, _) = open(0);
        assert_eq!(Rc::strong_count(&events), 2);
        drop(window);
        assert_eq!(Rc::strong_count(&events), 1);
        // Destroying it posted WM_QUIT; take it, so the next test's loop doesn't end at once.
        // SAFETY: plain data; all-zero is a valid value.
        let mut msg: MSG = unsafe { std::mem::zeroed() };
        // SAFETY: msg is a live local; PM_REMOVE takes the message.
        while unsafe { PeekMessageW(&raw mut msg, null_mut(), 0, 0, PM_REMOVE) } != 0 {}
    }

    /// TD-0009 A2.4, slice 5b1: a press carries the Shift and Ctrl that Windows sends with it
    /// (`MK_SHIFT`, `MK_CONTROL`), and a second press within the double-click rectangle and time
    /// is a double-click; a third starts over, as Windows counts them. The window has no
    /// `CS_DBLCLKS`, so a popup's watch for presses outside it sees every press as a button-down.
    ///
    /// The presses are sent, not posted, so they all share the last queued message's time.
    #[test]
    fn a_press_carries_its_modifiers_and_a_quick_second_one_is_a_double_click() {
        const MK_SHIFT: WPARAM = 0x0004;
        const MK_CONTROL: WPARAM = 0x0008;
        let (window, events, _) = open(0);
        let press = |x: i16, y: i16, keys: WPARAM| {
            let lp = (LPARAM::from(y) << 16) | LPARAM::from(x);
            // SAFETY: messages sent to this test's live window, on its thread.
            unsafe {
                SendMessageW(window.hwnd, WM_LBUTTONDOWN, keys, lp);
                SendMessageW(window.hwnd, WM_LBUTTONUP, 0, lp);
            }
        };
        events.borrow_mut().clear();
        press(10, 10, MK_CONTROL);
        press(11, 10, MK_SHIFT);
        press(11, 10, 0);
        press(200, 10, 0);
        press(10, 10, MK_SHIFT | MK_CONTROL);
        let presses: Vec<(i32, bool, bool, bool)> = events
            .borrow()
            .iter()
            .filter_map(|e| match *e {
                Event::PointerDown { at, mods, double } => {
                    Some((at.x, mods.shift, mods.ctrl, double))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            presses,
            [
                (10, false, true, false),
                (11, true, false, true),
                (11, false, false, false),
                (200, false, false, false),
                (10, true, true, false),
            ],
            "the last is too far from the one before"
        );
        drop(window);
        // SAFETY: plain data; all-zero is a valid value.
        let mut msg: MSG = unsafe { std::mem::zeroed() };
        // SAFETY: msg is a live local; PM_REMOVE takes the message.
        while unsafe { PeekMessageW(&raw mut msg, null_mut(), 0, 0, PM_REMOVE) } != 0 {}
    }

    /// Windows counts a double-click on one button: a right-click between two quick left ones,
    /// on the same spot, makes them two clicks. (A left click on a row, a right-click for its
    /// menu, and a left click to dismiss it mustn't open the row.)
    #[test]
    fn another_button_between_two_presses_ends_a_double_click() {
        use windows_sys::Win32::UI::WindowsAndMessaging::WM_RBUTTONUP;
        let (window, events, _) = open(0);
        let lp: LPARAM = (LPARAM::from(10_i16) << 16) | LPARAM::from(10_i16);
        events.borrow_mut().clear();
        // SAFETY: messages sent to this test's live window, on its thread.
        unsafe {
            SendMessageW(window.hwnd, WM_LBUTTONDOWN, 0, lp);
            SendMessageW(window.hwnd, WM_LBUTTONUP, 0, lp);
            SendMessageW(window.hwnd, WM_RBUTTONDOWN, 0, lp);
            SendMessageW(window.hwnd, WM_RBUTTONUP, 0, lp);
            SendMessageW(window.hwnd, WM_LBUTTONDOWN, 0, lp);
            SendMessageW(window.hwnd, WM_LBUTTONUP, 0, lp);
            SendMessageW(window.hwnd, WM_LBUTTONDOWN, 0, lp);
            SendMessageW(window.hwnd, WM_LBUTTONUP, 0, lp);
        }
        let doubles: Vec<bool> = events
            .borrow()
            .iter()
            .filter_map(|e| match *e {
                Event::PointerDown { double, .. } => Some(double),
                _ => None,
            })
            .collect();
        assert_eq!(
            doubles,
            [false, false, true],
            "the third is the second's double"
        );
        drop(window);
        // SAFETY: plain data; all-zero is a valid value.
        let mut msg: MSG = unsafe { std::mem::zeroed() };
        // SAFETY: msg is a live local; PM_REMOVE takes the message.
        while unsafe { PeekMessageW(&raw mut msg, null_mut(), 0, 0, PM_REMOVE) } != 0 {}
    }

    /// Shows the shape its test sets.
    struct Shaped(Rc<Cell<Cursor>>);

    impl Handler for Shaped {
        fn event(&mut self, event: Event, cx: &mut WindowCx<'_>) -> bool {
            if event == Event::Close {
                cx.close();
            }
            true
        }

        fn paint(&mut self, _: &mut Frame<'_>) {}

        fn cursor(&self) -> Cursor {
            self.0.get()
        }
    }

    /// TD-0009 A2, slice 5b2: over the client area the handler's shape shows, the left-right
    /// arrows over a column divider among them.
    #[test]
    fn the_handler_s_cursor_shows_over_the_client_area() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetCursor, IDC_SIZEWE, WM_MOUSEMOVE};
        let shape = Rc::new(Cell::new(Cursor::Arrow));
        let options = WindowOptions {
            title: "dpro-win cursor test",
            size: (320, 200),
            min_size: (100, 100),
            compose: Compose::Never,
            custom_frame: false,
            placement: None,
        };
        let window = Window::new(&options, Box::new(Shaped(Rc::clone(&shape)))).expect("a window");
        let hwnd = window.hwnd;
        // As the system asks when the pointer moves over the client area.
        let lp = LPARAM::try_from(HTCLIENT | (WM_MOUSEMOVE << 16)).unwrap_or(1);
        for (cursor, id) in [
            (Cursor::SizeWE, IDC_SIZEWE),
            (Cursor::IBeam, IDC_IBEAM),
            (Cursor::Arrow, IDC_ARROW),
        ] {
            shape.set(cursor);
            // SAFETY: a message sent to this test's live window, on its thread.
            let handled = unsafe { SendMessageW(hwnd, WM_SETCURSOR, 0, lp) };
            assert_eq!(handled, 1, "{cursor:?}: the window set it");
            // SAFETY: system cursors by their predefined ids; GetCursor has no preconditions.
            let (shown, expected) = unsafe { (GetCursor(), LoadCursorW(null_mut(), id)) };
            assert_eq!(shown, expected, "{cursor:?}");
        }
        drop(window);
        // SAFETY: plain data; all-zero is a valid value.
        let mut msg: MSG = unsafe { std::mem::zeroed() };
        // SAFETY: msg is a live local; PM_REMOVE takes the message.
        while unsafe { PeekMessageW(&raw mut msg, null_mut(), 0, 0, PM_REMOVE) } != 0 {}
    }

    // Slice 6e: the pick after the event (TD-0009 A3.5 (12)) and the waker (§5.3).

    /// The dialog's title in these tests: the helper thread finds it by it.
    const PICK_TITLE: &str = "dpro-win gui test: pick";

    /// Asks for a pick on `p` (and a wake in 10 ms first, on `w`), and logs what it hears, in
    /// order, noting an answer that came while it was handling an event.
    struct Picker {
        log: Rc<RefCell<Vec<String>>>,
        handling: bool,
    }

    impl Handler for Picker {
        fn event(&mut self, event: Event, cx: &mut WindowCx<'_>) -> bool {
            if cx.surface() != Surface::Main {
                self.log.borrow_mut().push("popup".into());
                return true;
            }
            self.handling = true;
            match event {
                Event::Char(c @ ('p' | 'w' | 'n' | 'm')) => {
                    if c == 'w' {
                        cx.wake_after(Some(10));
                    }
                    if matches!(c, 'n' | 'm') {
                        cx.without_file_dialog();
                    }
                    if c == 'm' {
                        let at = RectPx {
                            x0: 100,
                            y0: 100,
                            x1: 300,
                            y1: 260,
                        };
                        cx.show_popup(PopupKind::Menu, at, Backdrop::None);
                    }
                    let asked = cx.pick(&Pick {
                        mode: crate::gui::file_dialog::PickMode::Folder,
                        title: PICK_TITLE,
                        start: None,
                    });
                    self.log.borrow_mut().push(format!("asked {asked}"));
                    // A second request while one waits is refused.
                    let again = cx.pick(&Pick {
                        mode: crate::gui::file_dialog::PickMode::Folder,
                        title: PICK_TITLE,
                        start: None,
                    });
                    self.log.borrow_mut().push(format!("again {again}"));
                }
                Event::Wake => self.log.borrow_mut().push("wake".into()),
                Event::Close => cx.close(),
                _ => {}
            }
            self.handling = false;
            true
        }

        fn paint(&mut self, frame: &mut Frame<'_>) {
            frame.pixels.fill(0xFF33_6699);
        }

        fn picked(&mut self, picked: crate::gui::file_dialog::Picked, _: &mut WindowCx<'_>) {
            let when = if self.handling { "inside" } else { "after" };
            let answer = match picked {
                Ok(None) => "cancelled",
                Ok(Some(_)) => "a path",
                Err(crate::gui::file_dialog::PickError::Unavailable(_)) => "unavailable",
                Err(crate::gui::file_dialog::PickError::Failed(_)) => "failed",
            };
            self.log
                .borrow_mut()
                .push(format!("picked {answer} {when}"));
        }
    }

    fn open_picker() -> (Window, Rc<RefCell<Vec<String>>>) {
        let log = Rc::new(RefCell::new(Vec::new()));
        let handler = Picker {
            log: Rc::clone(&log),
            handling: false,
        };
        let options = WindowOptions {
            title: "dpro-win gui test",
            size: (320, 200),
            min_size: (100, 100),
            compose: Compose::Never,
            custom_frame: false,
            placement: None,
        };
        let window = Window::new(&options, Box::new(handler)).expect("a window");
        (window, log)
    }

    fn pump_until(done: impl Fn() -> bool) {
        let start = Instant::now();
        while !done() && start.elapsed() < Duration::from_secs(5) {
            // SAFETY: plain data; all-zero is a valid value.
            let mut msg: MSG = unsafe { std::mem::zeroed() };
            // SAFETY: msg is a live local; the message is dispatched to its window.
            while unsafe { PeekMessageW(&raw mut msg, null_mut(), 0, 0, PM_REMOVE) } != 0 {
                // SAFETY: msg is the message PeekMessageW just filled.
                unsafe { DispatchMessageW(&raw const msg) };
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_pick_runs_after_the_event_and_its_answer_comes_back() {
        let (window, log) = open_picker();
        // Under Wine or Windows the dialog may show: the helper presses its Esc.
        let closer = crate::gui::file_dialog::tests::close_with_esc(PICK_TITLE);
        // SAFETY: a message sent to this test's live window, on its thread. The dialog's modal
        // loop (if one shows) runs before it returns.
        unsafe { SendMessageW(window.hwnd, WM_CHAR, 0x70, 0) };
        let found = closer.finish();
        let log = log.borrow().clone();
        let answer = if found {
            "picked cancelled after"
        } else {
            "picked unavailable after"
        };
        assert_eq!(log, ["asked true", "again false", answer]);
        drop(window);
        pump_until(|| true);
    }

    #[test]
    fn the_dialog_s_modal_loop_still_dispatches_the_window_s_messages() {
        let (window, log) = open_picker();
        let closer = crate::gui::file_dialog::tests::close_with_esc_after(
            PICK_TITLE,
            Duration::from_millis(500),
        );
        // SAFETY: as above.
        unsafe { SendMessageW(window.hwnd, WM_CHAR, 0x77, 0) };
        let found = closer.finish();
        let log = log.borrow().clone();
        if found {
            // The wake came through the dialog's loop, before its answer.
            assert_eq!(
                log,
                [
                    "asked true",
                    "again false",
                    "wake",
                    "picked cancelled after"
                ]
            );
        } else {
            eprintln!("window: no system dialog here, so no modal loop to test: {log:?}");
            assert_eq!(
                log,
                ["asked true", "again false", "picked unavailable after"]
            );
        }
        drop(window);
        pump_until(|| true);
    }

    /// A window told it has no dialog answers its pick Unavailable after the event, as where
    /// Windows has none, and every later one too: no dialog shows, so the helper finds none.
    #[test]
    fn a_window_without_the_dialog_answers_unavailable_after_the_event() {
        let (window, log) = open_picker();
        let closer = crate::gui::file_dialog::tests::close_with_esc(PICK_TITLE);
        // SAFETY: messages sent to this test's live window, on its thread.
        unsafe {
            SendMessageW(window.hwnd, WM_CHAR, usize::from(b'n'), 0);
            SendMessageW(window.hwnd, WM_CHAR, usize::from(b'p'), 0);
        }
        let found = closer.finish();
        let log = log.borrow().clone();
        assert!(!found, "no dialog showed: {log:?}");
        assert_eq!(
            log,
            [
                "asked true",
                "again false",
                "picked unavailable after",
                "asked true",
                "again false",
                "picked unavailable after"
            ]
        );
        drop(window);
        pump_until(|| true);
    }

    /// A popup shown by the event that asked for a pick is made, sized and activated as the
    /// window serves the event, which reaches the handler in dispatches nested in its own: the
    /// pick waits for the outermost to finish, so its modal loop never starts in the middle of
    /// that, and the answer comes after every one of them.
    #[test]
    fn a_pick_waits_for_the_popups_its_event_showed() {
        let (window, log) = open_picker();
        // SAFETY: a message sent to this test's live window, on its thread.
        unsafe { SendMessageW(window.hwnd, WM_CHAR, usize::from(b'm'), 0) };
        let log = log.borrow().clone();
        assert!(
            log.iter().filter(|e| *e == "popup").count() >= 2,
            "the menu heard its presenter and its size: {log:?}"
        );
        assert!(
            log.starts_with(&["asked true".to_owned(), "again false".to_owned()]),
            "{log:?}"
        );
        assert_eq!(
            log.last().map(String::as_str),
            Some("picked unavailable after"),
            "{log:?}"
        );
        assert_eq!(log.iter().filter(|e| e.starts_with("picked")).count(), 1);
        drop(window);
        pump_until(|| true);
    }

    /// A window closed while its dialog is up (the modal loop dispatches the close) takes the
    /// dialog with it, and hears no answer: there's no window to give it to.
    #[test]
    fn a_window_closed_while_its_dialog_is_up_hears_no_answer() {
        let (window, log) = open_picker();
        let closer =
            crate::gui::file_dialog::tests::close_owner_when_shown(PICK_TITLE, window.hwnd);
        // SAFETY: as above.
        unsafe { SendMessageW(window.hwnd, WM_CHAR, 0x70, 0) };
        let found = closer.finish();
        let log = log.borrow().clone();
        if found {
            assert_eq!(log, ["asked true", "again false"]);
            assert_eq!(window.life.get(), Life::Gone, "the close was heard");
        } else {
            assert_eq!(
                log,
                ["asked true", "again false", "picked unavailable after"]
            );
        }
        drop(window);
        pump_until(|| true);
    }

    #[test]
    fn a_waker_on_another_thread_sends_one_wake_until_it_is_heard() {
        let (window, events, _) = open(0);
        let hwnd = window.hwnd;
        // SAFETY: this test's window, on its thread.
        let waker = unsafe {
            with_state(hwnd, |state| {
                WindowCx {
                    hwnd,
                    state,
                    surface: Surface::Main,
                }
                .waker()
            })
        }
        .expect("the window's state");
        let heard = || {
            events
                .borrow()
                .iter()
                .filter(|e| **e == Event::Wake)
                .count()
        };
        // Three wakes before the thread looks: one message.
        let other = waker.clone();
        std::thread::spawn(move || {
            for _ in 0..3 {
                other.wake();
            }
        })
        .join()
        .expect("the waking thread");
        pump_until(|| heard() > 0);
        std::thread::sleep(Duration::from_millis(30));
        pump_until(|| true);
        assert_eq!(heard(), 1, "{:?}", events.borrow());
        // Heard: the next wake posts again.
        std::thread::spawn(move || waker.wake())
            .join()
            .expect("the waking thread");
        pump_until(|| heard() > 1);
        assert_eq!(heard(), 2);
        drop(window);
        pump_until(|| true);
    }

    /// A title bar 40 px high whose last 138 px are Minimize, Maximize and Close, 46 px each;
    /// `Char('m')` toggles maximize through [`WindowCx::window_cmd`].
    struct Framed {
        events: Log,
        width: Rc<Cell<i32>>,
    }

    impl Handler for Framed {
        fn event(&mut self, event: Event, cx: &mut WindowCx<'_>) -> bool {
            self.events.borrow_mut().push(event);
            match event {
                Event::Resize(size) => self.width.set(i32::try_from(size.w).unwrap_or(0)),
                Event::Char('m') => cx.window_cmd(WindowCmd::ToggleMaximize),
                Event::Close => cx.close(),
                _ => {}
            }
            true
        }

        fn paint(&mut self, frame: &mut Frame<'_>) {
            frame.pixels.fill(0xFF20_2020);
        }

        fn hit_test(&self, p: PointPx) -> NcHit {
            let from_end = self.width.get() - p.x;
            match (p.y < 40, from_end) {
                (false, _) => NcHit::Client,
                (true, 93..=138) => NcHit::Minimize,
                (true, 47..=92) => NcHit::Maximize,
                (true, 1..=46) => NcHit::Close,
                (true, _) => NcHit::Caption,
            }
        }
    }

    /// TD-0009 A5.5's frame, as A5.9 lists it: the client area is the asked size with the
    /// caption gone, `WM_NCHITTEST` answers 2, 8, 9, 20, 12, 13 and 14 at the caption, the
    /// buttons and the top border, a caption button's hover, press and leave reach the handler,
    /// and a volume's arrival is an event.
    #[test]
    fn a_custom_frame_gives_the_handler_the_caption_and_its_buttons() {
        let events: Log = Rc::new(RefCell::new(Vec::new()));
        let width = Rc::new(Cell::new(0));
        let handler = Framed {
            events: Rc::clone(&events),
            width: Rc::clone(&width),
        };
        let options = WindowOptions {
            title: "dpro-win custom frame test",
            size: (320, 200),
            min_size: (100, 100),
            compose: Compose::Never,
            custom_frame: true,
            placement: None,
        };
        let window = Window::new(&options, Box::new(handler)).expect("a window");
        let hwnd = window.hwnd;
        // SAFETY: hwnd is live.
        let dpi = unsafe { GetDpiForWindow(hwnd) }.max(1);
        let scaled = |v: i32| v * i32::try_from(dpi).unwrap() / 96;
        let mut client = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        // SAFETY: hwnd is live; client is a live local.
        unsafe { GetClientRect(hwnd, &raw mut client) };
        assert_eq!((client.right, client.bottom), (scaled(320), scaled(200)));
        assert_eq!(width.get(), scaled(320));

        // The client's top is the window's: no caption above it.
        let mut origin = POINT { x: 0, y: 0 };
        // SAFETY: hwnd is live; origin is a live local.
        unsafe { windows_sys::Win32::Graphics::Gdi::ClientToScreen(hwnd, &raw mut origin) };
        let mut outer = client;
        // SAFETY: hwnd is live; outer is a live local.
        unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect(hwnd, &raw mut outer) };
        assert_eq!(
            origin.y, outer.top,
            "the client area starts at the window's top"
        );

        let screen = |x: i32, y: i32| -> LPARAM {
            let (x, y) = (origin.x + x, origin.y + y);
            ((y & 0xFFFF) << 16 | (x & 0xFFFF)) as LPARAM
        };
        // SAFETY: a message to this test's live window.
        let hit = |x: i32, y: i32| unsafe { SendMessageW(hwnd, WM_NCHITTEST, 0, screen(x, y)) };
        let w = client.right;
        let border = resize_border(hwnd);
        assert!(border > 1, "a resize border: {border}");
        assert_eq!(hit(60, 20), 2, "the caption");
        assert_eq!(hit(w - 120, 20), 8, "Minimize");
        assert_eq!(hit(w - 70, 20), 9, "Maximize");
        assert_eq!(hit(w - 20, 20), 20, "Close");
        assert_eq!(hit(60, 100), 1, "the page");
        assert_eq!(hit(60, 0), 12, "the top border");
        assert_eq!(hit(0, 0), 13, "the top left corner");
        assert_eq!(hit(w - 1, 0), 14, "the top right corner");

        // A caption button's hover, press and release; the caption beside it leaves.
        let code = |c: u32| WPARAM::try_from(c).unwrap();
        events.borrow_mut().clear();
        // SAFETY: messages to this test's live window.
        unsafe {
            SendMessageW(hwnd, WM_NCMOUSEMOVE, code(HTMAXBUTTON), screen(w - 70, 20));
            SendMessageW(hwnd, WM_NCMOUSEMOVE, code(HTCAPTION), screen(60, 20));
            SendMessageW(hwnd, WM_NCLBUTTONDOWN, code(HTCLOSE), screen(w - 20, 20));
            SendMessageW(hwnd, WM_LBUTTONUP, 0, ((20 << 16) | (w - 20)) as LPARAM);
        }
        let heard: Vec<Event> = events.borrow().clone();
        assert_eq!(
            heard,
            [
                Event::PointerMove(PointPx { x: w - 70, y: 20 }),
                Event::PointerLeave,
                Event::PointerDown {
                    at: PointPx { x: w - 20, y: 20 },
                    mods: mods(),
                    double: false,
                },
                Event::PointerUp(PointPx { x: w - 20, y: 20 }),
            ]
        );

        // Maximize and restore, posted by the handler.
        window.show();
        // SAFETY: messages to this test's live window.
        unsafe { SendMessageW(hwnd, WM_CHAR, WPARAM::from(b'm'), 0) };
        // SAFETY: hwnd is live.
        pump_until(|| unsafe { IsZoomed(hwnd) } != 0);
        // SAFETY: hwnd is live.
        assert_ne!(unsafe { IsZoomed(hwnd) }, 0, "maximized");
        // SAFETY: messages to this test's live window.
        unsafe { SendMessageW(hwnd, WM_CHAR, WPARAM::from(b'm'), 0) };
        // SAFETY: hwnd is live.
        pump_until(|| unsafe { IsZoomed(hwnd) } == 0);
        // SAFETY: hwnd is live.
        assert_eq!(unsafe { IsZoomed(hwnd) }, 0, "restored");
        drop(window);
        pump_until(|| true);
    }

    /// A volume's arrival is an event (TD-0009 A5.5); a port's is not.
    #[test]
    fn a_volume_arriving_is_an_event_and_a_port_is_not() {
        let (window, events, _) = open(0);
        let hwnd = window.hwnd;
        let code = |c: u32| WPARAM::try_from(c).unwrap();
        // A volume arrives; a port's arrival is no volume's.
        let mut header = DEV_BROADCAST_HDR {
            dbch_size: u32::try_from(size_of::<DEV_BROADCAST_HDR>()).unwrap(),
            dbch_devicetype: DBT_DEVTYP_VOLUME,
            dbch_reserved: 0,
        };
        events.borrow_mut().clear();
        // SAFETY: messages to this test's live window; header outlives them.
        unsafe {
            SendMessageW(
                hwnd,
                WM_DEVICECHANGE,
                code(DBT_DEVICEARRIVAL),
                (&raw mut header) as LPARAM,
            );
            header.dbch_devicetype = windows_sys::Win32::UI::WindowsAndMessaging::DBT_DEVTYP_PORT;
            SendMessageW(
                hwnd,
                WM_DEVICECHANGE,
                code(DBT_DEVICEARRIVAL),
                (&raw mut header) as LPARAM,
            );
        }
        assert_eq!(events.borrow().as_slice(), [Event::Volumes]);
        drop(window);
        pump_until(|| true);
    }

    /// The mouse's back and forward buttons, as `WM_APPCOMMAND` brings them, are History events
    /// (TD-0009 A5.4), answered TRUE when used; other commands go the default way.
    #[test]
    fn browser_back_and_forward_are_history_events() {
        let (window, events, _) = open(0);
        let hwnd = window.hwnd;
        // The command in the high word, a mouse's (FAPPCOMMAND_MOUSE, 0x8000) as from XBUTTON1.
        let command = |c: isize| (c | 0x8000) << 16;
        events.borrow_mut().clear();
        // SAFETY: messages to this test's live window.
        let answers = unsafe {
            [
                SendMessageW(hwnd, WM_APPCOMMAND, hwnd as WPARAM, command(1)),
                SendMessageW(hwnd, WM_APPCOMMAND, hwnd as WPARAM, command(2)),
                // APPCOMMAND_VOLUME_MUTE: not ours.
                SendMessageW(hwnd, WM_APPCOMMAND, hwnd as WPARAM, command(8)),
            ]
        };
        assert_eq!(answers[..2], [1, 1]);
        assert_eq!(
            events.borrow().as_slice(),
            [Event::History(true), Event::History(false)]
        );
        drop(window);
        pump_until(|| true);
    }

    /// TD-0009 A5.5: while a shutdown block reason is set, `WM_QUERYENDSESSION` is answered FALSE
    /// and a session that ends anyway is an `EndSession` event; cleared, the session may end.
    #[test]
    fn a_shutdown_block_refuses_the_end_of_the_session_until_cleared() {
        let (window, events, _) = open(0);
        let hwnd = window.hwnd;
        let block = |reason: Option<&str>| {
            // SAFETY: this test's window, on its thread.
            unsafe {
                with_state(hwnd, |state| {
                    let mut cx = WindowCx {
                        hwnd,
                        state,
                        surface: Surface::Main,
                    };
                    cx.block_shutdown(reason);
                    cx.shutdown_blocked()
                })
            }
        };
        // SAFETY: messages to this test's live window.
        let query = || unsafe { SendMessageW(hwnd, WM_QUERYENDSESSION, 0, 0) };
        assert_eq!(query(), 1, "nothing blocks it");
        assert_eq!(block(Some("A job is running")), Some(true));
        assert_eq!(query(), 0, "a job runs");
        events.borrow_mut().clear();
        // SAFETY: as above.
        unsafe { SendMessageW(hwnd, WM_ENDSESSION, 1, 0) };
        assert_eq!(events.borrow().as_slice(), [Event::EndSession]);
        assert_eq!(block(None), Some(false));
        assert_eq!(query(), 1, "cleared");
        events.borrow_mut().clear();
        // SAFETY: as above.
        unsafe { SendMessageW(hwnd, WM_ENDSESSION, 1, 0) };
        assert!(events.borrow().is_empty(), "nothing to cancel");
        drop(window);
        pump_until(|| true);
    }

    /// TD-0009 A5.5: a saved placement is kept only if a 100 × 52 epx strip of the bar lies in
    /// the work area.
    #[test]
    fn a_bar_shows_only_inside_the_work_area() {
        let work = [0, 0, 1920, 1040];
        assert!(bar_shows([100, 100, 900, 700], 96, work));
        assert!(!bar_shows([100, -10, 900, 700], 96, work), "above the top");
        assert!(
            !bar_shows([100, 1000, 900, 1600], 96, work),
            "below the bottom"
        );
        assert!(
            !bar_shows([1850, 100, 2600, 700], 96, work),
            "70 px on screen"
        );
        assert!(bar_shows([1820, 100, 2600, 700], 96, work));
        assert!(
            !bar_shows([1820, 100, 2600, 700], 192, work),
            "100 epx is 200 px at 200 %"
        );
    }

    /// TD-0009 A5.5: a window opens at its saved rectangle, tracks it while normal, and opens
    /// maximized if it was; a rectangle off every monitor is ignored.
    #[test]
    fn a_saved_placement_is_where_it_opens_and_one_off_screen_is_not() {
        use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect;
        let rect_of = |hwnd: HWND| {
            let mut r = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            // SAFETY: a live test window; r is a valid out pointer.
            unsafe { GetWindowRect(hwnd, &raw mut r) };
            [r.left, r.top, r.right, r.bottom]
        };
        // SAFETY: no preconditions.
        let dpi = u16::try_from(unsafe { GetDpiForSystem() }).unwrap();
        let saved = WindowPlacement {
            normal: [60, 60, 560, 460],
            maximized: true,
            dpi,
        };
        let (window, _, _) = open_placed(0, Compose::Never, Some(saved));
        assert_eq!(rect_of(window.hwnd), saved.normal);
        assert!(window.maximize, "it opens maximized, as it was");
        // SAFETY: the test's live window, on this thread.
        let tracked = unsafe { with_state(window.hwnd, |s| s.normal.get()) };
        assert_eq!(tracked, Some(saved.normal));
        drop(window);
        pump_until(|| true);
        let off = WindowPlacement {
            normal: [-30_000, -30_000, -29_500, -29_600],
            maximized: true,
            dpi,
        };
        let (window, _, _) = open_placed(0, Compose::Never, Some(off));
        assert_ne!(rect_of(window.hwnd), off.normal);
        assert!(
            !window.maximize,
            "an ignored placement isn't maximized either"
        );
        drop(window);
        pump_until(|| true);
    }
}
