//! The app shell's view over [`App`] (TD-0009 A5.4, A5.5): the title bar with the target pill
//! and the caption buttons, the target switcher, the rail and the page. Slice 5b drew the custom
//! frame's bar and the switcher; 5c adds `[≡]`, Activity and Settings in the bar, the rail, and
//! the pages by route (Settings › Appearance). The palette comes later in 5c, Activity in 5d.
//!
//! The view formats nothing: every string it shows is in [`ShellText`], which the binary fills
//! from its catalog whenever [`App::rev`] moves (U8: no allocation per frame).

use dpro_app::{
    app::{App, FrameCmd, Msg, PaletteMsg, PrefsMsg, Route, TargetMsg},
    engine::TargetKey,
    prefs::{Glass, ThemePref},
    targets::PillState,
};

use crate::{
    Align, Axis, Cx, Dim, Element, Icon, Insert, Insets, Justify, Key, Landmark, Look, Radius,
    Size, Style, TextEdit, TextStyle, Tone, Tri,
    composite::{PaletteRow, PaletteView},
    tokens::{self, shell},
};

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
    /// The pages' labels: `shell-nav-overview`, `-activity`, `-settings`.
    pub nav: [String; 3],
    /// Activity's empty page, `shell-activity-empty`.
    pub activity_empty: String,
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
            rail(app, text, cx);
            page(app, text, cx);
        },
    );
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
            icon_button(
                RAIL_TOGGLE,
                Icon::Navigation,
                &text.rail_toggle,
                Msg::Prefs(PrefsMsg::ToggleRail),
                cx,
            );
            cx.add(Element::text(Key::name("title"), &text.title).text_style(STRONG));
            pill(app, text, cx);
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
            icon_button(
                BAR_ACTIVITY,
                Icon::History,
                activity,
                Msg::Navigate(Route::Activity),
                cx,
            );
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

/// The target pill: the kind, then the detail and ▾. It opens the switcher.
fn pill(app: &App, text: &ShellText, cx: &mut Cx<'_, Msg>) {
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
            .style(Style {
                padding: Insets::xy(space[3], space[1]),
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
                    .look(Look { ink, ..Look::PLAIN }),
            );
            if !text.pill_detail.is_empty() {
                cx.add(
                    Element::text(Key::name("detail"), &text.pill_detail).look(Look {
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
    let collapsed = app.rail_collapsed();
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
                padding: Insets::all(shell::PAGE_PAD),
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
                Route::Activity => {
                    cx.add(
                        Element::text(Key::name("empty"), &text.activity_empty)
                            .text_style(TextStyle {
                                wrap: true,
                                ..BODY_TEXT
                            })
                            .look(Look {
                                ink: Tone::TextSecondary,
                                ..Look::PLAIN
                            }),
                    );
                }
                Route::Settings => appearance(app, text, cx),
            }
        },
    );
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
    let insert = match edit.insert {
        Insert::Nothing => String::new(),
        Insert::Char(c) => c.to_string(),
        Insert::Text(t) => t.into(),
    };
    Msg::Palette(PaletteMsg::Edit {
        start: edit.start,
        end: edit.end,
        insert,
    })
}
