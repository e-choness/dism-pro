//! The app shell's view over [`App`] (TD-0009 A5.4, A5.5): the title bar with the target pill,
//! and the page. Slice 5a draws the bar's title and pill and the Overview page (the active
//! target's facts); the caption buttons, the rail, the palette and Activity come in 5b to 5d.
//!
//! The view formats nothing: every string it shows is in [`ShellText`], which the binary fills
//! from its catalog whenever [`App::rev`] moves (U8: no allocation per frame).

use dpro_app::{
    app::{App, Msg},
    targets::PillState,
};

use crate::{
    Align, Axis, Cx, Element, Insets, Justify, Key, Landmark, Look, Size, Style, TextStyle, Tone,
    tokens::{self, shell},
};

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

/// The title, the target pill and the drag area (5a: the system draws the caption above it).
fn title_bar(app: &App, text: &ShellText, cx: &mut Cx<'_, Msg>) {
    let space = tokens::SPACE;
    cx.add_with(
        Element::stack(Key::name("titlebar")).style(Style {
            padding: Insets::xy(space[3], 0.0),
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
        },
    );
}

/// The target pill: the kind, then the detail. A3 draws its tones and ▾, and 5b opens the
/// switcher from it.
fn pill(app: &App, text: &ShellText, cx: &mut Cx<'_, Msg>) {
    let state = app.targets.state;
    let ink = match state {
        PillState::Detecting | PillState::None => Tone::TextSecondary,
        PillState::Gone => Tone::Warn,
        PillState::Active => Tone::Accent,
    };
    let space = tokens::SPACE;
    cx.add_with(
        Element::stack(Key::name("target")).style(row(space[1])),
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
        },
    );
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
