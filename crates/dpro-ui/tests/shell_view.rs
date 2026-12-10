//! TD-0009 A5.4 (roadmap 3.2 slice 5a): the app shell's first view. The pill is a skeleton line
//! until discovery answers, then names the target; Overview is the Main landmark with the target's
//! facts. Strings come from `ShellText`, never from the view.

#![expect(
    clippy::expect_used,
    clippy::panic,
    reason = "test helpers: a node that isn't there fails the test"
)]

use std::path::PathBuf;

use dpro_app::{
    app::{App, Msg},
    engine::{EngineEvent, Facts, TargetKey, TargetRow},
    prefs::UiState,
};
use dpro_core::{id::TargetId, plan::OsBuild, target::Target};
use dpro_ui::{
    FakeText, Key, Motion, Point, Size, Ui,
    tokens::shell as shell_tokens,
    views::shell::{self, Part, ShellText, view},
};

fn text(pill: &str) -> ShellText {
    ShellText {
        title: "DISM Pro".into(),
        pill: pill.into(),
        pill_detail: String::new(),
        page_title: "Overview".into(),
        facts: Vec::new(),
        info: String::new(),
        caption: [
            "Minimize".into(),
            "Maximize".into(),
            "Restore".into(),
            "Close".into(),
        ],
        ..ShellText::default()
    }
}

fn built(app: &App, text: &ShellText) -> Ui<Msg> {
    let mut ui = Ui::new(
        Size {
            w: 1000.0,
            h: 700.0,
        },
        1.0,
        Motion::STANDARD,
    );
    ui.build(|cx| view(app, text, cx));
    ui.layout(&mut FakeText);
    ui
}

fn shown<'a>(ui: &'a Ui<Msg>, path: &[Key]) -> &'a str {
    let id = ui
        .find(path)
        .unwrap_or_else(|| panic!("no node at {path:?}"));
    ui.info(id).expect("its info").text
}

#[test]
fn the_pill_waits_for_discovery_then_names_the_target() {
    let mut app = App::new(UiState::default(), false);
    let ui = built(&app, &text("Looking for Windows installations…"));
    let pill = [
        Key::name("titlebar"),
        Key::name("target"),
        Key::name("kind"),
    ];
    assert_eq!(shown(&ui, &pill), "Looking for Windows installations…");
    let bar = ui.info(ui.find(&[Key::name("titlebar")]).unwrap()).unwrap();
    assert!(
        bar.rect.h >= shell_tokens::TITLE_BAR,
        "the bar keeps its least height"
    );

    let facts = Facts {
        id: TargetId([1; 16]),
        build: OsBuild {
            major: 10,
            minor: 0,
            build: 26100,
            revision: 2033,
        },
        edition: "Professional".into(),
    };
    app.update(
        Msg::Engine(EngineEvent::Targets {
            rows: vec![TargetRow {
                key: TargetKey(0),
                target: Target::Online {
                    windows_dir: PathBuf::from("C:\\Windows"),
                },
                facts: Some(facts),
                readable: true,
            }],
            requested: None,
        }),
        &mut Vec::new(),
    );
    let mut t = text("This PC");
    t.pill_detail = "Professional 10.0.26100.2033 · C:\\Windows".into();
    t.facts = vec![("Edition".into(), "Professional".into())];
    let ui = built(&app, &t);
    assert_eq!(shown(&ui, &pill), "This PC");
    let detail = [
        Key::name("titlebar"),
        Key::name("target"),
        Key::name("detail"),
    ];
    assert_eq!(shown(&ui, &detail), t.pill_detail);
    let value = [
        Key::name("page"),
        Key::name("facts"),
        Key::index(0),
        Key::name("value"),
    ];
    assert_eq!(shown(&ui, &value), "Professional");
}

#[test]
fn an_info_line_shows_only_when_there_is_one() {
    let app = App::new(UiState::default(), false);
    let ui = built(&app, &text("No Windows found"));
    assert!(ui.find(&[Key::name("page"), Key::name("info")]).is_none());
    let mut t = text("No Windows found");
    t.info = "“nowhere” isn't a Windows installation DISM Pro can open.".into();
    let ui = built(&app, &t);
    assert_eq!(shown(&ui, &[Key::name("page"), Key::name("info")]), t.info);
}

/// TD-0009 A5.5's hit test, as the window asks it: the bar and what in it isn't interactive drag;
/// the pill is the page's; each caption button is its own part, at the bar's end, in order.
#[test]
fn the_title_bar_drags_except_on_the_pill_and_its_buttons_are_parts() {
    let app = App::new(UiState::default(), false);
    let ui = built(&app, &text("This PC"));
    let rect = |path: &[Key]| {
        let id = ui
            .find(path)
            .unwrap_or_else(|| panic!("no node at {path:?}"));
        ui.info(id).expect("its info").rect
    };
    let at = |r: dpro_ui::Rect| Point {
        x: r.x + r.w / 2.0,
        y: r.y + r.h / 2.0,
    };
    let part = |p: Point| ui.frame_part(p, shell::part);
    let bar = rect(&[shell::TITLE_BAR]);
    assert_eq!(
        part(at(rect(&[shell::TITLE_BAR, Key::name("title")]))),
        Some(Part::Caption)
    );
    assert_eq!(
        part(at(rect(&[shell::TITLE_BAR, Key::name("drag")]))),
        Some(Part::Caption)
    );
    assert_eq!(
        part(at(rect(&[shell::TITLE_BAR, shell::PILL]))),
        None,
        "the pill clicks"
    );
    let buttons = [
        (shell::CAPTION_MIN, Part::Minimize),
        (shell::CAPTION_MAX, Part::Maximize),
        (shell::CAPTION_CLOSE, Part::Close),
    ];
    let mut x = 0.0;
    for (key, want) in buttons {
        let r = rect(&[shell::TITLE_BAR, key]);
        assert_eq!(part(at(r)), Some(want));
        assert!(r.x > x, "{want:?} follows the one before");
        assert!(r.w >= shell_tokens::CAPTION_BUTTON_W && r.h >= shell_tokens::TITLE_BAR);
        x = r.x;
    }
    let close = rect(&[shell::TITLE_BAR, shell::CAPTION_CLOSE]);
    assert!(
        (close.x + close.w - (bar.x + bar.w)).abs() < 0.5,
        "Close ends the bar"
    );
    let below = Point {
        x: bar.x + 10.0,
        y: bar.y + bar.h + 40.0,
    };
    assert_eq!(part(below), None, "the page");
}
