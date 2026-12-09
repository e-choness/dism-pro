//! The app shell's view over [`App`] (TD-0009 A5.4, A5.5): the title bar with the target pill
//! and the caption buttons, the target switcher, and the page. Slice 5b draws the custom frame's
//! bar (the drag area, Minimize, Maximize or Restore, Close) and the switcher; the rail, the
//! palette and Activity come in 5c and 5d.
//!
//! The view formats nothing: every string it shows is in [`ShellText`], which the binary fills
//! from its catalog whenever [`App::rev`] moves (U8: no allocation per frame).

use dpro_app::{
    app::{App, FrameCmd, Msg, TargetMsg},
    engine::TargetKey,
    targets::PillState,
};

use crate::{
    Align, Axis, Cx, Element, Icon, Insets, Justify, Key, Landmark, Look, Radius, Size, Style,
    TextStyle, Tone,
    tokens::{self, shell},
};

/// The title bar: Windows drags, double-clicks and snaps on it ([`Part::Caption`]).
pub const TITLE_BAR: Key = Key::name("titlebar");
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
}

const BODY: TextStyle = TextStyle {
    size: tokens::font::BODY,
    weight: tokens::font::REGULAR,
    mono: false,
    wrap: false,
};
const STRONG: TextStyle = TextStyle {
    weight: tokens::font::SEMIBOLD,
    ..BODY
};
const PAGE_TITLE: TextStyle = TextStyle {
    size: tokens::font::DISPLAY,
    weight: tokens::font::SEMIBOLD,
    ..BODY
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

/// The whole window.
pub fn view(app: &App, text: &ShellText, cx: &mut Cx<'_, Msg>) {
    title_bar(app, text, cx);
    page(text, cx);
}

/// The title, the target pill, the drag area and the caption buttons.
fn title_bar(app: &App, text: &ShellText, cx: &mut Cx<'_, Msg>) {
    let space = tokens::SPACE;
    cx.add_with(
        Element::stack(TITLE_BAR).style(Style {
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
        }),
        |cx| {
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
            caption_buttons(app, text, cx);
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

/// Minimize, Maximize or Restore, and Close: as tall as the bar, `CAPTION_BUTTON_W` wide.
fn caption_buttons(app: &App, text: &ShellText, cx: &mut Cx<'_, Msg>) {
    let [minimize, maximize, restore, close] = &text.caption;
    let (max_icon, max_name) = if app.maximized {
        (Icon::ChromeRestore, restore)
    } else {
        (Icon::ChromeMaximize, maximize)
    };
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

/// Overview: the page's title, an info bar's line if `--target` didn't resolve, and the facts.
fn page(text: &ShellText, cx: &mut Cx<'_, Msg>) {
    let space = tokens::SPACE;
    cx.add_with(
        Element::stack(Key::name("page"))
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
                        .text_style(TextStyle { wrap: true, ..BODY })
                        .look(Look {
                            ink: Tone::Warn,
                            ..Look::PLAIN
                        }),
                );
            }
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
        },
    );
}
