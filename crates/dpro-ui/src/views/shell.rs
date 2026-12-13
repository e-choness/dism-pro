//! The app shell's view over [`App`] (TD-0009 A5.4, A5.5): the title bar with the target pill
//! and the caption buttons, the target switcher, the rail and the page. Slice 5b drew the custom
//! frame's bar and the switcher; 5c adds `[≡]`, Activity and Settings in the bar, the rail, and
//! the pages by route (Settings › Appearance). The palette comes later in 5c, Activity in 5d.
//!
//! The view formats nothing: every string it shows is in [`ShellText`], which the binary fills
//! from its catalog whenever [`App::rev`] moves (U8: no allocation per frame).

use std::path::Path;

use dpro_app::{
    app::{App, FrameCmd, Msg, PaletteMsg, PrefsMsg, Route, TargetMsg},
    command,
    engine::{JobState, TargetKey},
    picker::Listing,
    prefs::{Glass, ThemePref},
    sheet::PickerMsg,
    targets::PillState,
};

use crate::{
    Align, Axis, Cells, Column, ColumnId, Cx, Dim, Element, Icon, Insert, Insets, Justify, Key,
    Landmark, Live, Look, Radius, Row, RowKey, RowLines, Size, Status, Style, Table, TableEvent,
    TextEdit, TextStyle, Tone, Track, Tri,
    composite::{
        BadgeTone, ErrorPanel, ErrorTone, PaletteRow, PaletteView, PathPicker, Toast, ToastTone,
        drawer_is_sheet,
    },
    tokens::{self, shell},
};

use super::preview::{self, PreviewText};

/// The title bar: Windows drags, double-clicks and snaps on it ([`Part::Caption`]).
pub const TITLE_BAR: Key = Key::name("titlebar");
/// The caption buttons' group, which Tab skips.
pub const CAPTION_BUTTONS: Key = Key::name("caption");
/// Minimize's key.
pub const CAPTION_MIN: Key = Key::name("caption-minimize");
/// Maximize's (or Restore's) key.
pub const CAPTION_MAX: Key = Key::name("caption-maximize");
/// Close's key.
pub const CAPTION_CLOSE: Key = Key::name("caption-close");
/// The target pill, which opens the switcher.
pub const PILL: Key = Key::name("target");
/// The switcher's menu.
pub const SWITCHER: Key = Key::name("switcher");
/// `[≡]`, which docks the rail collapsed or full.
pub const RAIL_TOGGLE: Key = Key::name("rail-toggle");
/// The title bar's Activity button.
pub const BAR_ACTIVITY: Key = Key::name("activity");
/// The title bar's Settings button.
pub const BAR_SETTINGS: Key = Key::name("settings");
/// The title bar's search box (an icon button below `BREAK_COMPACT`): it opens the palette.
pub const BAR_SEARCH: Key = Key::name("search");
/// The rail and the page, side by side.
pub const BODY: Key = Key::name("body");
/// The rail, the Navigation landmark.
pub const RAIL: Key = Key::name("rail");
/// The rail's pages, a list: one Tab stop.
pub const RAIL_LIST: Key = Key::name("pages");
/// The rail's Overview.
pub const NAV_OVERVIEW: Key = Key::name("overview");
/// The rail's Activity.
pub const NAV_ACTIVITY: Key = Key::name("activity");
/// The page, the Main landmark.
pub const PAGE: Key = Key::name("page");
/// Settings › Appearance's theme choices.
pub const THEME: Key = Key::name("theme");
/// Settings › Appearance's glass switch.
pub const GLASS: Key = Key::name("glass");
/// The command palette, in its popup.
pub const PALETTE: Key = Key::name("palette");
/// Activity's history, a table.
pub const HISTORY: Key = Key::name("history");
/// Activity's Undo… for the current row (A6.5).
pub const HISTORY_UNDO: Key = Key::name("history-undo");
/// Choose a folder…'s in-app picker, a sheet in place of the rail and the page.
pub const PICKER: Key = Key::name("picker");
/// The picker's columns: Name, and Date modified (which a narrow window may hide).
fn picker_columns(text: &PickerText) -> [Column<'_>; 2] {
    [
        Column {
            id: ColumnId(0),
            header: &text.columns[0],
            width: Track::Share(1.0),
            min: tokens::picker::NAME_MIN,
            align: Align::Start,
            mono: false,
            sort: None,
            hideable: false,
        },
        Column {
            id: ColumnId(1),
            header: &text.columns[1],
            width: Track::Fixed(tokens::picker::MODIFIED_W),
            min: tokens::picker::MODIFIED_MIN,
            align: Align::Start,
            mono: false,
            sort: None,
            hideable: true,
        },
    ]
}

/// The picker's drive list, in its popup.
pub const DRIVE_LIST: Key = Key::name("drives");

/// What a node is in the custom frame's title bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// The drag area: the bar, and what in it isn't interactive.
    Caption,
    Minimize,
    /// Maximize, or Restore while maximized.
    Maximize,
    Close,
}

/// The title bar part of the node keyed `key`, for the window's hit test; `None` for any other
/// node. The pill and any other interactive node in the bar stay the page's.
#[must_use]
pub fn part(key: Key) -> Option<Part> {
    match key {
        TITLE_BAR => Some(Part::Caption),
        CAPTION_MIN => Some(Part::Minimize),
        CAPTION_MAX => Some(Part::Maximize),
        CAPTION_CLOSE => Some(Part::Close),
        _ => None,
    }
}

/// The strings the shell shows, resolved and formatted by the binary.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShellText {
    /// `shell-title`.
    pub title: String,
    /// The pill: the kind ("This PC") or the state's line (`ui-target-detecting`,
    /// `shell-target-none`, `shell-target-gone`).
    pub pill: String,
    /// The pill's second part, `shell-target-detail`; empty when there's none.
    pub pill_detail: String,
    /// The page's title (`shell-nav-overview`).
    pub page_title: String,
    /// Overview's facts as label and value pairs: edition, version, Windows folder.
    pub facts: Vec<(String, String)>,
    /// The info bar's line, `shell-target-arg-invalid`; empty when there's none.
    pub info: String,
    /// The caption buttons' names: `shell-caption-minimize`, `-maximize`, `-restore`, `-close`.
    pub caption: [String; 4],
    /// The switcher's targets, each with its line (kind and detail).
    pub switcher: Vec<(TargetKey, String)>,
    /// `shell-target-refresh`.
    pub refresh: String,
    /// `shell-target-choose-folder`.
    pub choose_folder: String,
    /// The rail's name, `shell-nav-pages`.
    pub rail: String,
    /// `[≡]`'s name: `shell-rail-show` while the rail is collapsed, else `shell-rail-hide`.
    pub rail_toggle: String,
    /// The search box's placeholder, `shell-search-placeholder`, and its name.
    pub search: String,
    /// The palette's keys on the search box's keycap: Ctrl+K.
    pub search_keys: String,
    /// The pages' labels: `shell-nav-overview`, `-activity`, `-settings`.
    pub nav: [String; 3],
    /// Activity's empty page, `shell-activity-empty`.
    pub activity_empty: String,
    pub activity: ActivityText,
    /// The Activity button's name while interrupted jobs wait: `shell-activity-button-interrupted`;
    /// empty otherwise (its name is the page's).
    pub activity_button: String,
    pub toast: ToastText,
    /// Settings › Appearance's heading, `shell-settings-appearance`.
    pub appearance: String,
    /// `shell-settings-theme`.
    pub theme: String,
    /// The theme's choices: `shell-settings-theme-system`, `-light`, `-dark`.
    pub themes: [String; 3],
    /// `shell-settings-glass`.
    pub glass: String,
    /// The title bar region's kind, `shell-landmark-title-bar`.
    pub title_bar_region: String,
    pub palette: PaletteText,
    pub picker: PickerText,
    /// The Preview drawer's, while it's open (A6.4).
    pub preview: PreviewText,
}

/// Activity's strings, and each history row's, formatted when the history came.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ActivityText {
    pub intro: String,
    /// `shell-history-title`.
    pub history: String,
    pub empty: String,
    pub unreadable: String,
    /// Job and State.
    pub columns: [String; 2],
    /// Per row: the op's title, `shell-history-meta`, and the state's word.
    pub rows: Vec<[String; 3]>,
    /// `shell-history-undo`: opens the drawer on the current job's undo.
    pub undo: String,
}

/// The interrupted job's toast: formatted while it shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ToastText {
    /// `ui-toast-region`.
    pub region: String,
    /// The job's title (its op's).
    pub title: String,
    /// `shell-interrupted-toast`.
    pub line: String,
    pub view: String,
    pub dismiss: String,
}

/// The interrupted job's toast (TD-0009 A5.5): View opens Activity; Resolve joins with A6.
pub fn toast(app: &App, text: &ShellText, cx: &mut Cx<'_, Msg>) {
    let Some(job) = app.toast else {
        return;
    };
    let t = &text.toast;
    cx.toast(
        Key::index(job.time().0),
        &Toast {
            tone: ToastTone::Warning,
            region: &t.region,
            title: &t.title,
            line: &t.line,
            progress: None,
            actions: [Some((&t.view, Msg::ToastView)), None],
            dismiss: (&t.dismiss, Msg::ToastDismiss),
        },
    );
}

/// The in-app picker's strings (`ui-picker-*`, the drawer's Close and Cancel).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PickerText {
    pub title: String,
    pub close: String,
    pub cancel: String,
    pub path: String,
    pub up: String,
    pub drives: String,
    pub select: String,
    /// The sheet's landmark kind, `shell-landmark-sheet`.
    pub region: String,
    pub loading: String,
    pub empty: String,
    pub details: String,
    pub copy: String,
    /// The columns' headers: Name and Date modified.
    pub columns: [String; 2],
    /// The error panel's title for the sheet's error now; empty without one.
    pub error: String,
    /// Each drive's line in the drive list.
    pub drive_lines: Vec<String>,
}

/// The palette's strings: its own (`ui-palette-*`), and each entry's.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PaletteText {
    pub name: String,
    pub field: String,
    pub placeholder: String,
    pub results: String,
    /// The Esc keycap.
    pub esc: String,
    /// `ui-palette-none` while nothing matches a query; empty otherwise.
    pub status: String,
    pub hints: [String; 3],
    /// Each entry's label, detail and keys, in entry order (`PaletteVm::refs`).
    pub rows: Vec<(String, String, String)>,
}

const BODY_TEXT: TextStyle = TextStyle {
    size: tokens::font::BODY,
    weight: tokens::font::REGULAR,
    mono: false,
    wrap: false,
};
const STRONG: TextStyle = TextStyle {
    weight: tokens::font::SEMIBOLD,
    ..BODY_TEXT
};
const PAGE_TITLE: TextStyle = TextStyle {
    size: tokens::font::DISPLAY,
    weight: tokens::font::SEMIBOLD,
    ..BODY_TEXT
};
const SECTION: TextStyle = TextStyle {
    size: tokens::font::SUBTITLE,
    weight: tokens::font::SEMIBOLD,
    ..BODY_TEXT
};
/// The rail's current page: the selected fill.
const RAIL_SELECTED: Look = Look {
    fill: Some(Tone::Selected),
    ..Look::SUBTLE
};
/// A caption button: square corners, the subtle button's hover and press layers.
const CAPTION: Look = Look {
    radius: Radius::None,
    ..Look::SUBTLE
};

fn row(gap: f32) -> Style {
    Style {
        axis: Axis::Row,
        gap,
        align: Align::Center,
        ..Style::default()
    }
}

fn column(gap: f32) -> Style {
    Style {
        axis: Axis::Column,
        gap,
        ..Style::default()
    }
}

/// The whole window: the title bar, then the rail and the page.
pub fn view(app: &App, text: &ShellText, cx: &mut Cx<'_, Msg>) {
    title_bar(app, text, cx);
    cx.add_with(
        Element::stack(BODY).style(Style {
            grow: 1.0,
            axis: Axis::Row,
            align: Align::Stretch,
            ..Style::default()
        }),
        |cx| {
            if app.sheet.open {
                folder_picker(app, &text.picker, cx);
                return;
            }
            // The Preview drawer beside the page, or over it as a sheet when the window is narrow
            // (A3.5 (6)).
            let sheet = drawer_is_sheet(cx.viewport().w);
            let drawer = app.preview.as_deref();
            if drawer.is_none() || !sheet {
                rail(app, text, cx);
                page(app, text, cx);
            }
            if let Some(vm) = drawer {
                preview::view(vm, &text.preview, sheet, cx);
            }
        },
    );
}

fn picker_path(edit: TextEdit) -> Msg {
    Msg::Picker(PickerMsg::Edit {
        start: edit.start,
        end: edit.end,
        insert: inserted(edit.insert),
    })
}

fn picker_close() -> Msg {
    Msg::Picker(PickerMsg::Close)
}

fn picker_table(event: TableEvent) -> Msg {
    Msg::Picker(match event {
        TableEvent::Current(at) => PickerMsg::Current(at),
        TableEvent::Activate(at) => PickerMsg::Activate(at),
        _ => PickerMsg::Ignored,
    })
}

/// Choose a folder…'s in-app picker (TD-0009 A3.8): a sheet over the body, where Windows has no
/// file dialog. Its Esc and focus return are the sheet's.
fn folder_picker(app: &App, text: &PickerText, cx: &mut Cx<'_, Msg>) {
    let sheet = &app.sheet;
    let folder = &sheet.folder;
    let status = match folder.listing() {
        _ if !folder.is_empty() => None,
        Listing::Loading => Some(text.loading.as_str()),
        Listing::Listed => Some(text.empty.as_str()),
        Listing::Idle | Listing::Failed(_) => None,
    }
    .map(|text| Status { text, action: None });
    let error = sheet.error().map(|_| ErrorPanel {
        tone: ErrorTone::Error,
        title: &text.error,
        code: "",
        api: "",
        next: "",
        log: None,
        expanded: sheet.details,
        details: (&text.details, Msg::Picker(PickerMsg::Details)),
        actions: [None, None],
        // The title is the whole error: nothing more to copy.
        copy: (&text.copy, Msg::Picker(PickerMsg::Ignored)),
        live: Live::Assertive,
    });
    let columns = picker_columns(text);
    let p = PathPicker {
        title: &text.title,
        close: picker_close,
        close_label: &text.close,
        path: (&text.path, folder.path(), picker_path),
        go: Msg::Picker(PickerMsg::Go),
        up: (
            &text.up,
            folder
                .folder()
                .is_some_and(|f| f.parent().is_some())
                .then_some(Msg::Picker(PickerMsg::Up)),
        ),
        drives: (
            &text.drives,
            folder.root().and_then(Path::to_str).unwrap_or(""),
            sheet.drives_open,
            Msg::Picker(PickerMsg::Drives),
        ),
        error,
        table: Table {
            rows: folder.len(),
            lines: RowLines::One,
            groups: &[],
            columns: &columns,
            widths: &[],
            hidden: &[],
            sorted: None,
            sort_status: ["", ""],
            checks: None,
            current: folder.table().current_view(),
            status,
            context: false,
            on: picker_table,
        },
        cancel: &text.cancel,
        select: (
            &text.select,
            folder
                .can_choose()
                .then_some(Msg::Picker(PickerMsg::Select)),
        ),
        region: &text.region,
    };
    cx.path_picker(PICKER, &p, |at, cells: &mut Cells<'_>| {
        let source = folder
            .table()
            .view()
            .get(at as usize)
            .copied()
            .unwrap_or(at);
        if let Some(e) = folder.entry(source) {
            cells.push(&e.name);
            match e.modified {
                Some(t) => cells.date(t),
                None => cells.push(""),
            }
        }
        Row {
            key: RowKey(u64::from(source)),
            check: None,
            locked: "",
        }
    });
}

/// The picker's drive list, in its popup: each drive, the shown one checked.
pub fn drive_list(app: &App, text: &ShellText, cx: &mut Cx<'_, Msg>) {
    let shown = app.sheet.folder.root();
    cx.add_with(Element::menu(DRIVE_LIST), |cx| {
        for (at, (drive, line)) in app
            .sheet
            .drives
            .iter()
            .zip(&text.picker.drive_lines)
            .enumerate()
        {
            let at = u32::try_from(at).unwrap_or(u32::MAX);
            cx.add(Element::menu_check(
                Key::index(u64::from(at)),
                line,
                shown == Some(drive.as_path()),
                Msg::Picker(PickerMsg::Drive(at)),
            ));
        }
    });
}

/// `[≡]`, the title, the target pill, the drag area, Activity and Settings, and the caption
/// buttons.
fn title_bar(app: &App, text: &ShellText, cx: &mut Cx<'_, Msg>) {
    let space = tokens::SPACE;
    cx.add_with(
        Element::stack(TITLE_BAR)
            .style(Style {
                padding: Insets {
                    left: space[3],
                    ..Insets::all(0.0)
                },
                min: Size {
                    w: 0.0,
                    h: shell::TITLE_BAR,
                },
                justify: Justify::Start,
                ..row(space[3])
            })
            // The first F6 region; UI Automation lists it as a custom landmark.
            .name(&text.title)
            .landmark(Landmark::Region {
                kind: &text.title_bar_region,
            }),
        |cx| {
            let width = cx.viewport().w;
            // Below BREAK_RAIL the rail is collapsed, and [≡] shows it in full until a page is
            // picked; at or above it, [≡] docks or undocks it, and that's saved.
            let toggle = if width < shell::BREAK_RAIL {
                Msg::RailOpen
            } else {
                Msg::Prefs(PrefsMsg::ToggleRail)
            };
            icon_button(RAIL_TOGGLE, Icon::Navigation, &text.rail_toggle, toggle, cx);
            if width >= shell::BREAK_COMPACT {
                cx.add(Element::text(Key::name("title"), &text.title).text_style(STRONG));
            }
            pill(app, text, width < shell::BREAK_MINIMAL, cx);
            // What's left between the pill and the buttons drags, never less than DRAG_MIN.
            cx.add(Element::stack(Key::name("drag")).style(Style {
                grow: 1.0,
                min: Size {
                    w: shell::DRAG_MIN,
                    h: 0.0,
                },
                ..Style::default()
            }));
            let [_, activity, settings] = &text.nav;
            search_box(text, width, cx);
            activity_button(app, activity, &text.activity_button, cx);
            icon_button(
                BAR_SETTINGS,
                Icon::Settings,
                settings,
                Msg::Navigate(Route::Settings),
                cx,
            );
            caption_buttons(app, text, cx);
        },
    );
}

/// The search box: the placeholder and the palette's keycap, `SEARCH_W` wide (`SEARCH_W_NARROW`
/// below `BREAK_RAIL`); below `BREAK_COMPACT`, an icon button. Either opens the palette.
fn search_box(text: &ShellText, width: f32, cx: &mut Cx<'_, Msg>) {
    let open = Msg::Command(command::PALETTE);
    if width < shell::BREAK_COMPACT {
        icon_button(BAR_SEARCH, Icon::Search, &text.search, open, cx);
        return;
    }
    let space = tokens::SPACE;
    let w = if width < shell::BREAK_RAIL {
        shell::SEARCH_W_NARROW
    } else {
        shell::SEARCH_W
    };
    let secondary = Look {
        ink: Tone::TextSecondary,
        ..Look::PLAIN
    };
    cx.add_with(
        Element::button(BAR_SEARCH, "", open)
            .name(&text.search)
            .style(Style {
                width: Dim::Fixed(w),
                min: Size {
                    w: 0.0,
                    h: shell::TITLE_ICON_BUTTON,
                },
                padding: Insets::xy(space[3], 0.0),
                ..row(space[2])
            })
            .look(Look::SECONDARY),
        |cx| {
            cx.add(Element::glyph(Key::name("glyph"), Icon::Search).look(secondary));
            cx.add(
                Element::text(Key::name("placeholder"), &text.search)
                    .style(Style {
                        grow: 1.0,
                        ..Style::default()
                    })
                    .look(secondary),
            );
            cx.add(Element::text(Key::name("keys"), &text.search_keys).look(secondary));
        },
    );
}

/// Activity, with a warn dot while an interrupted job waits for Resolve (a running job's accent dot
/// joins with A6, which starts jobs).
fn activity_button(app: &App, name: &str, interrupted_name: &str, cx: &mut Cx<'_, Msg>) {
    let interrupted = app.history.target.is_some()
        && app.history.target == app.targets.active
        && app.history.interrupted() > 0;
    if !interrupted {
        icon_button(
            BAR_ACTIVITY,
            Icon::History,
            name,
            Msg::Navigate(Route::Activity),
            cx,
        );
        return;
    }
    // The count of interrupted jobs is in its name while the dot shows.
    let name = if interrupted_name.is_empty() {
        name
    } else {
        interrupted_name
    };
    cx.add_with(
        Element::button(BAR_ACTIVITY, "", Msg::Navigate(Route::Activity))
            .name(name)
            .tooltip(name)
            .style(Style {
                align: Align::Start,
                justify: Justify::Center,
                min: Size {
                    w: shell::TITLE_ICON_BUTTON,
                    h: shell::TITLE_ICON_BUTTON,
                },
                padding: Insets::xy(0.0, tokens::SPACE[2]),
                ..row(0.0)
            })
            .look(Look::SUBTLE),
        |cx| {
            cx.add(Element::glyph(Key::name("glyph"), Icon::History));
            // Beside the glyph's top right: the layout has no overlay.
            cx.add(
                Element::stack(Key::name("dot"))
                    .style(Style {
                        width: Dim::Fixed(shell::BADGE_DOT),
                        height: Dim::Fixed(shell::BADGE_DOT),
                        ..Style::default()
                    })
                    .look(Look {
                        fill: Some(Tone::Warn),
                        radius: Radius::Pill,
                        ..Look::PLAIN
                    }),
            );
        },
    );
}

/// A 40 × 40 button showing `icon`, named and tipped `name`.
fn icon_button(key: Key, icon: Icon, name: &str, msg: Msg, cx: &mut Cx<'_, Msg>) {
    cx.add_with(
        // Named explicitly, so its glyph is presentational (A3.5 addition 9).
        Element::button(key, "", msg)
            .name(name)
            .tooltip(name)
            .style(Style {
                align: Align::Center,
                justify: Justify::Center,
                min: Size {
                    w: shell::TITLE_ICON_BUTTON,
                    h: shell::TITLE_ICON_BUTTON,
                },
                ..Style::default()
            })
            .look(Look::SUBTLE),
        |cx| {
            cx.add(Element::glyph(Key::name("glyph"), icon));
        },
    );
}

/// The target pill: the kind, then the detail and ▾. It opens the switcher. `minimal` (below
/// `BREAK_MINIMAL`), the detail is its tooltip.
fn pill(app: &App, text: &ShellText, minimal: bool, cx: &mut Cx<'_, Msg>) {
    let state = app.targets.state;
    let ink = match state {
        PillState::Detecting | PillState::None => Tone::TextSecondary,
        PillState::Gone => Tone::Warn,
        PillState::Active => Tone::Accent,
    };
    let space = tokens::SPACE;
    cx.add_with(
        Element::button(PILL, &text.pill, Msg::Target(TargetMsg::Toggle))
            .expanded(app.switcher)
            .tooltip(if minimal { &text.pill_detail } else { "" })
            .style(Style {
                padding: Insets::xy(space[3], space[1]),
                // A long detail (a server's edition) gives way before the drag area and the
                // buttons do: it trims with an ellipsis.
                width: Dim::Shrink,
                min: Size {
                    w: shell::PILL_MIN,
                    h: 0.0,
                },
                ..row(space[1])
            })
            .look(Look {
                radius: Radius::Pill,
                ..Look::SUBTLE
            }),
        |cx| {
            cx.add(
                Element::text(Key::name("kind"), &text.pill)
                    .text_style(STRONG)
                    .style(Style {
                        width: Dim::Shrink,
                        ..Style::default()
                    })
                    .look(Look { ink, ..Look::PLAIN }),
            );
            if !minimal && !text.pill_detail.is_empty() {
                cx.add(
                    Element::text(Key::name("detail"), &text.pill_detail)
                        .style(Style {
                            width: Dim::Shrink,
                            ..Style::default()
                        })
                        .look(Look {
                            ink: Tone::TextSecondary,
                            ..Look::PLAIN
                        }),
                );
            }
            cx.add(
                Element::glyph(Key::name("chevron"), Icon::ChevronDown).look(Look {
                    ink: Tone::TextSecondary,
                    ..Look::PLAIN
                }),
            );
        },
    );
}

/// Minimize, Maximize or Restore, and Close: as tall as the bar, `CAPTION_BUTTON_W` wide, out of
/// the Tab order as in Windows' own title bars (Alt+Space and Alt+F4 are the keyboard's).
fn caption_buttons(app: &App, text: &ShellText, cx: &mut Cx<'_, Msg>) {
    let [minimize, maximize, restore, close] = &text.caption;
    let (max_icon, max_name) = if app.maximized {
        (Icon::ChromeRestore, restore)
    } else {
        (Icon::ChromeMaximize, maximize)
    };
    cx.add_with(Element::caption_buttons(CAPTION_BUTTONS), |cx| {
        for (key, icon, name, cmd) in [
            (
                CAPTION_MIN,
                Icon::ChromeMinimize,
                minimize,
                FrameCmd::Minimize,
            ),
            (CAPTION_MAX, max_icon, max_name, FrameCmd::ToggleMaximize),
            (CAPTION_CLOSE, Icon::ChromeClose, close, FrameCmd::Close),
        ] {
            cx.add_with(
                // Named explicitly, so its glyph is presentational (A3.5 addition 9).
                Element::button(key, "", Msg::Frame(cmd))
                    .name(name)
                    .style(Style {
                        align: Align::Center,
                        justify: Justify::Center,
                        min: Size {
                            w: shell::CAPTION_BUTTON_W,
                            h: shell::TITLE_BAR,
                        },
                        ..Style::default()
                    })
                    .look(CAPTION),
                |cx| {
                    cx.add(Element::glyph(Key::name("glyph"), icon));
                },
            );
        }
    });
}

/// The switcher's menu under the pill: each target, the active one checked, then Refresh list
/// and Choose a folder….
pub fn switcher(app: &App, text: &ShellText, cx: &mut Cx<'_, Msg>) {
    cx.add_with(Element::menu(SWITCHER), |cx| {
        for (key, line) in &text.switcher {
            cx.add(Element::menu_check(
                Key::index(u64::from(key.0)),
                line,
                app.targets.active == Some(*key),
                Msg::Target(TargetMsg::Pick(*key)),
            ));
        }
        if !text.switcher.is_empty() {
            cx.add(Element::separator(Key::name("separator")));
        }
        cx.add(Element::menu_item(
            Key::name("refresh"),
            &text.refresh,
            Msg::Target(TargetMsg::Refresh),
        ));
        cx.add(Element::menu_item(
            Key::name("choose-folder"),
            &text.choose_folder,
            Msg::Target(TargetMsg::ChooseFolder),
        ));
    });
}

/// The rail: the pages in 3.2, Overview and Activity (Settings is ⚙'s). Collapsed, items are icons
/// only, named and tipped by their label.
fn rail(app: &App, text: &ShellText, cx: &mut Cx<'_, Msg>) {
    let collapsed = if cx.viewport().w < shell::BREAK_RAIL {
        !app.rail_open
    } else {
        app.rail_collapsed()
    };
    let space = tokens::SPACE;
    let width = if collapsed {
        shell::RAIL_COLLAPSED_W
    } else {
        shell::RAIL_W
    };
    // The landmark goes on a plain container around the list (A4.5), as a web nav holds a ul.
    cx.add_with(
        Element::stack(RAIL)
            .style(Style {
                width: Dim::Fixed(width),
                align: Align::Stretch,
                ..column(0.0)
            })
            .name(&text.rail)
            .landmark(Landmark::Navigation),
        |cx| {
            cx.add_with(
                Element::list(RAIL_LIST)
                    .style(Style {
                        padding: Insets::all(space[2]),
                        align: Align::Stretch,
                        ..column(space[1])
                    })
                    .name(&text.rail),
                |cx| {
                    let [overview, activity, _] = &text.nav;
                    for (key, icon, label, route) in [
                        (NAV_OVERVIEW, Icon::Home, overview, Route::Overview),
                        (NAV_ACTIVITY, Icon::History, activity, Route::Activity),
                    ] {
                        let on = app.route == route;
                        let mut item = Element::button(key, label, Msg::Navigate(route))
                            .selected(on)
                            .style(Style {
                                min: Size {
                                    w: 0.0,
                                    h: shell::RAIL_ITEM,
                                },
                                padding: Insets::xy(space[3], 0.0),
                                ..row(space[3])
                            })
                            .look(if on { RAIL_SELECTED } else { Look::SUBTLE });
                        if collapsed {
                            item = item.tooltip(label);
                        }
                        cx.add_with(item, |cx| {
                            cx.add(Element::glyph(Key::name("glyph"), icon));
                            if !collapsed {
                                cx.add(Element::text(Key::name("label"), label));
                            }
                        });
                    }
                },
            );
        },
    );
}

/// The page for the route: its title, an info bar's line if there's one, then its content.
fn page(app: &App, text: &ShellText, cx: &mut Cx<'_, Msg>) {
    let space = tokens::SPACE;
    cx.add_with(
        Element::stack(PAGE)
            .style(Style {
                grow: 1.0,
                padding: Insets::all(if cx.viewport().w < shell::BREAK_COMPACT {
                    shell::PAGE_PAD_NARROW
                } else {
                    shell::PAGE_PAD
                }),
                max: Size {
                    w: shell::PAGE_MAX_W,
                    ..Size::INFINITE
                },
                ..column(space[4])
            })
            .name(&text.page_title)
            .landmark(Landmark::Main),
        |cx| {
            cx.add(
                Element::text(Key::name("heading"), &text.page_title)
                    .text_style(PAGE_TITLE)
                    .heading(1),
            );
            if !text.info.is_empty() {
                cx.add(
                    Element::text(Key::name("info"), &text.info)
                        .text_style(TextStyle {
                            wrap: true,
                            ..BODY_TEXT
                        })
                        .look(Look {
                            ink: Tone::Warn,
                            ..Look::PLAIN
                        }),
                );
            }
            match app.route {
                Route::Overview => overview(text, cx),
                Route::Activity => activity(app, &text.activity, cx),
                Route::Settings => appearance(app, text, cx),
            }
        },
    );
}

/// Activity: the intro, then the active target's history, newest first: each job's title over its
/// time and changes, and its state as a badge. Undo and Resolve join with A6's drawer (A5.10
/// item 3).
fn activity(app: &App, text: &ActivityText, cx: &mut Cx<'_, Msg>) {
    let secondary = Look {
        ink: Tone::TextSecondary,
        ..Look::PLAIN
    };
    let wrapped = TextStyle {
        wrap: true,
        ..BODY_TEXT
    };
    cx.add(
        Element::text(Key::name("intro"), &text.intro)
            .text_style(wrapped)
            .look(secondary),
    );
    cx.add(
        Element::text(Key::name("history-title"), &text.history)
            .text_style(SECTION)
            .heading(2),
    );
    let history = &app.history;
    if history.target.is_none() || history.target != app.targets.active {
        // The journal is being read: nothing to show yet.
        return;
    }
    let (line, look) = if history.unreadable {
        (
            &text.unreadable,
            Look {
                ink: Tone::Warn,
                ..Look::PLAIN
            },
        )
    } else if history.rows.is_empty() {
        (&text.empty, secondary)
    } else {
        history_table(app, text, cx);
        if app.undoable().is_some() {
            cx.add(
                Element::button(HISTORY_UNDO, &text.undo, Msg::UndoCurrent)
                    .style(super::preview::button())
                    .look(Look::SECONDARY),
            );
        }
        return;
    };
    cx.add(
        Element::text(Key::name("history-line"), line)
            .text_style(wrapped)
            .look(look),
    );
}

fn history_current(event: TableEvent) -> Msg {
    match event {
        TableEvent::Current(row) | TableEvent::Activate(row) => Msg::HistoryCurrent(row),
        // Not sortable, no columns to hide or fit, nothing to check.
        _ => Msg::Ignored,
    }
}

fn history_table(app: &App, text: &ActivityText, cx: &mut Cx<'_, Msg>) {
    let history = &app.history;
    let columns = [
        Column {
            id: ColumnId(0),
            header: &text.columns[0],
            width: Track::Share(1.0),
            min: tokens::picker::NAME_MIN,
            align: Align::Start,
            mono: false,
            sort: None,
            hideable: false,
        },
        Column {
            id: ColumnId(1),
            header: &text.columns[1],
            width: Track::Fixed(tokens::picker::MODIFIED_W),
            min: tokens::picker::MODIFIED_MIN,
            align: Align::Start,
            mono: false,
            sort: None,
            hideable: false,
        },
    ];
    let table = Table {
        rows: u32::try_from(history.rows.len()).unwrap_or(u32::MAX),
        lines: RowLines::Two,
        groups: &[],
        columns: &columns,
        widths: &[],
        hidden: &[],
        sorted: None,
        sort_status: ["", ""],
        checks: None,
        current: history.current,
        status: None,
        context: false,
        on: history_current,
    };
    let grid = Element::table(HISTORY)
        .style(Style {
            grow: 1.0,
            ..column(0.0)
        })
        .name(&text.history);
    cx.table(grid, &table, |at, cells: &mut Cells<'_>| {
        let i = at as usize;
        if let (Some(row), Some([title, meta, state])) = (history.rows.get(i), text.rows.get(i)) {
            cells.two(title, meta);
            let tone = match row.state {
                _ if row.undone_by.is_some() => BadgeTone::Neutral,
                JobState::Completed | JobState::Cancelled => BadgeTone::Neutral,
                JobState::Aborted | JobState::Interrupted => BadgeTone::Caution,
            };
            cells.badge(state, tone);
        }
        // Keyed by the job's time, so a row keeps its key as newer jobs come in above it.
        let key = history
            .rows
            .get(i)
            .map_or(u64::from(at), |r| r.job.time().0);
        Row {
            key: RowKey(key),
            check: None,
            locked: "",
        }
    });
}

/// Overview: the active target's facts.
fn overview(text: &ShellText, cx: &mut Cx<'_, Msg>) {
    let space = tokens::SPACE;
    cx.add_with(
        Element::stack(Key::name("facts")).style(column(space[1])),
        |cx| {
            for (n, (label, value)) in (0u64..).zip(&text.facts) {
                cx.add_with(Element::stack(Key::index(n)).style(row(space[2])), |cx| {
                    cx.add(Element::text(Key::name("label"), label).look(Look {
                        ink: Tone::TextSecondary,
                        ..Look::PLAIN
                    }));
                    cx.add(Element::text(Key::name("value"), value));
                });
            }
        },
    );
}

/// Settings › Appearance: the theme (Windows', light or dark) and glass, each applied live.
fn appearance(app: &App, text: &ShellText, cx: &mut Cx<'_, Msg>) {
    let space = tokens::SPACE;
    cx.add(
        Element::text(Key::name("appearance"), &text.appearance)
            .text_style(SECTION)
            .heading(2),
    );
    cx.add_with(
        Element::stack(Key::name("theme-row")).style(column(space[2])),
        |cx| {
            cx.add(Element::text(Key::name("label"), &text.theme));
            cx.add_with(
                Element::radios(THEME)
                    .name(&text.theme)
                    .style(column(space[1])),
                |cx| {
                    for ((n, pref), label) in (0u64..)
                        .zip([ThemePref::System, ThemePref::Light, ThemePref::Dark])
                        .zip(&text.themes)
                    {
                        cx.add(Element::radio(
                            Key::index(n),
                            label,
                            app.prefs.theme == pref,
                            Msg::Prefs(PrefsMsg::Theme(pref)),
                        ));
                    }
                },
            );
        },
    );
    let on = app.prefs.glass == Glass::Auto;
    cx.add(Element::toggle(
        GLASS,
        &text.glass,
        if on { Tri::On } else { Tri::Off },
        Msg::Prefs(PrefsMsg::Glass(if on { Glass::Off } else { Glass::Auto })),
    ));
}

/// The command palette (A5.4; A3 draws it): the ranked entries, the highlighted one, the status.
/// Built only while it's open.
pub fn palette(app: &App, text: &ShellText, cx: &mut Cx<'_, Msg>) {
    let p = &app.palette;
    let t = &text.palette;
    let rows: Vec<PaletteRow<'_>> = p
        .ranked
        .iter()
        .filter_map(|&(entry, _)| {
            let (label, detail, accel) = t.rows.get(entry as usize)?;
            Some(PaletteRow {
                entry,
                label,
                detail,
                accel,
                badge: None,
                enabled: true,
                reason: "",
            })
        })
        .collect();
    let [move_hint, open_hint, close_hint] = &t.hints;
    cx.palette(
        PALETTE,
        &PaletteView {
            name: &t.name,
            field: &t.field,
            placeholder: &t.placeholder,
            results: &t.results,
            esc: &t.esc,
            query: &p.query,
            on_edit: palette_edit,
            on_step: |up| Msg::Palette(PaletteMsg::Step(up)),
            on_run: Msg::Palette(PaletteMsg::Run),
            on_pick: |row| Msg::Palette(PaletteMsg::Pick(row)),
            rows: &rows,
            groups: &[],
            highlighted: p.highlighted,
            status: &t.status,
            hints: [move_hint, open_hint, close_hint],
        },
    );
}

/// The palette field's edit as the app's message.
fn palette_edit(edit: TextEdit) -> Msg {
    Msg::Palette(PaletteMsg::Edit {
        start: edit.start,
        end: edit.end,
        insert: inserted(edit.insert),
    })
}

/// What an edit puts in, as the app's messages carry it.
fn inserted(insert: Insert) -> String {
    match insert {
        Insert::Nothing => String::new(),
        Insert::Char(c) => c.to_string(),
        Insert::Text(t) => t.into(),
    }
}
