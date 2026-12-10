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
    app::{App, Effect, Msg, PaletteMsg, PrefsMsg, Route},
    command,
    engine::{EngineEvent, Facts, TargetKey, TargetRow},
    palette::PaletteEntry,
    prefs::{ThemePref, UiState},
    sheet::PickerMsg,
};
use dpro_core::{id::TargetId, plan::OsBuild, target::Target};
use dpro_ui::{
    FakeText, Input, Key, KeyCode, KeyEvent, Mods, Motion, NodeId, Point, Size, Tri, Ui,
    accesskit::Role as AkRole,
    composite::{PALETTE_LIST, PALETTE_STATUS, PICKER_ERROR, PICKER_PATH},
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
        shell::BODY,
        shell::PAGE,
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
    assert!(
        ui.find(&[shell::BODY, shell::PAGE, Key::name("info")])
            .is_none()
    );
    let mut t = text("No Windows found");
    t.info = "“nowhere” isn't a Windows installation DISM Pro can open.".into();
    let ui = built(&app, &t);
    assert_eq!(
        shown(&ui, &[shell::BODY, shell::PAGE, Key::name("info")]),
        t.info
    );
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
        let r = rect(&[shell::TITLE_BAR, shell::CAPTION_BUTTONS, key]);
        assert_eq!(part(at(r)), Some(want));
        assert!(r.x > x, "{want:?} follows the one before");
        assert!(r.w >= shell_tokens::CAPTION_BUTTON_W && r.h >= shell_tokens::TITLE_BAR);
        x = r.x;
    }
    let close = rect(&[
        shell::TITLE_BAR,
        shell::CAPTION_BUTTONS,
        shell::CAPTION_CLOSE,
    ]);
    assert!(
        (close.x + close.w - (bar.x + bar.w)).abs() < 0.5,
        "Close ends the bar"
    );
    let below = Point {
        x: bar.x + 10.0,
        y: bar.y + bar.h + 40.0,
    };
    assert_eq!(part(below), None, "the page");
    // G1's caption probe (ui-gates.ps1, Custom frame): 262 epx in from the right, 26 down: the
    // gap between the search box and Activity, the bar's own whatever the pill's width.
    let probe = Point {
        x: bar.x + bar.w - 262.0,
        y: bar.y + 26.0,
    };
    assert_eq!(part(probe), Some(Part::Caption), "G1's caption probe drags");
    for key in [shell::RAIL_TOGGLE, shell::BAR_ACTIVITY, shell::BAR_SETTINGS] {
        assert_eq!(
            part(at(rect(&[shell::TITLE_BAR, key]))),
            None,
            "{key:?} clicks"
        );
    }
}

/// TD-0009 A5.4: Tab goes round the bar's pill and never lands on a caption button, as in
/// Windows' own title bars.
#[test]
fn tab_skips_the_caption_buttons() {
    let app = App::new(UiState::default(), false);
    let mut ui = built(&app, &text("This PC"));
    let pill = ui.find(&[shell::TITLE_BAR, shell::PILL]).expect("the pill");
    let caption = [shell::CAPTION_MIN, shell::CAPTION_MAX, shell::CAPTION_CLOSE].map(|key| {
        ui.find(&[shell::TITLE_BAR, shell::CAPTION_BUTTONS, key])
            .expect("a button")
    });
    let mut seen = Vec::new();
    for _ in 0..4 {
        let mut out = Vec::new();
        ui.dispatch(
            Input::Key(KeyEvent {
                key: KeyCode::Tab,
                down: true,
                mods: Mods::default(),
            }),
            &mut out,
        );
        seen.push(ui.focus());
    }
    assert!(
        seen.contains(&Some(pill)),
        "the pill is a Tab stop: {seen:?}"
    );
    for button in caption {
        assert!(
            !seen.contains(&Some(button)),
            "{button:?} is no Tab stop: {seen:?}"
        );
    }
}

/// TD-0009 A5.4 (slice 5c): the rail selects the current route; collapsed, it's 56 epx of icons,
/// each still named by its label.
#[test]
fn the_rail_selects_the_route_and_collapses_to_named_icons() {
    let mut app = App::new(UiState::default(), false);
    let mut t = text("This PC");
    t.nav = ["Overview".into(), "Activity".into(), "Settings".into()];
    let item = |key| [shell::BODY, shell::RAIL, shell::RAIL_LIST, key];
    let selected = |ui: &Ui<Msg>, key| {
        ui.info(ui.find(&item(key)).expect("a rail item"))
            .expect("its info")
            .selected
    };
    let ui = built(&app, &t);
    assert_eq!(selected(&ui, shell::NAV_OVERVIEW), Some(true));
    assert_eq!(selected(&ui, shell::NAV_ACTIVITY), Some(false));
    let rail = ui
        .info(ui.find(&[shell::BODY, shell::RAIL]).expect("the rail"))
        .expect("info");
    assert!(
        (rail.rect.w - shell_tokens::RAIL_W).abs() < 0.5,
        "{:?}",
        rail.rect
    );

    app.update(Msg::Navigate(Route::Activity), &mut Vec::new());
    app.update(Msg::Prefs(PrefsMsg::ToggleRail), &mut Vec::new());
    let ui = built(&app, &t);
    assert_eq!(selected(&ui, shell::NAV_ACTIVITY), Some(true));
    let rail = ui
        .info(ui.find(&[shell::BODY, shell::RAIL]).expect("the rail"))
        .expect("info");
    assert!(
        (rail.rect.w - shell_tokens::RAIL_COLLAPSED_W).abs() < 0.5,
        "{:?}",
        rail.rect
    );
    let mut path = item(shell::NAV_ACTIVITY).to_vec();
    assert_eq!(shown(&ui, &path), "Activity", "named by its label");
    path.push(Key::name("label"));
    assert!(ui.find(&path).is_none(), "no label text when collapsed");
}

/// TD-0009 A5.4 (slice 5c): Settings › Appearance shows the saved theme picked and glass's
/// switch, and its messages are the preferences'.
#[test]
fn appearance_shows_the_saved_theme_and_glass() {
    let mut app = App::new(UiState::default(), false);
    app.update(Msg::Navigate(Route::Settings), &mut Vec::new());
    app.update(
        Msg::Prefs(PrefsMsg::Theme(ThemePref::Dark)),
        &mut Vec::new(),
    );
    let mut t = text("This PC");
    t.themes = ["System".into(), "Light".into(), "Dark".into()];
    t.glass = "Glass".into();
    let ui = built(&app, &t);
    let page = [shell::BODY, shell::PAGE];
    let theme = |n: u64| {
        let path = [
            page[0],
            page[1],
            Key::name("theme-row"),
            shell::THEME,
            Key::index(n),
        ];
        ui.info(ui.find(&path).expect("a theme choice"))
            .expect("info")
            .selected
    };
    assert_eq!(
        [theme(0), theme(1), theme(2)],
        [Some(false), Some(false), Some(true)]
    );
    let glass = ui
        .info(ui.find(&[page[0], page[1], shell::GLASS]).expect("glass"))
        .expect("info");
    assert_eq!((glass.text, glass.check), ("Glass", Tri::On));
}

/// TD-0009 A5.4 (slice 5c): the open palette lists its ranked entries with the binary's strings,
/// the highlighted one selected, and says so when nothing matches.
#[test]
fn the_palette_shows_the_ranked_entries_and_the_highlight() {
    let mut app = App::new(UiState::default(), false);
    app.update(Msg::Command(command::PALETTE), &mut Vec::new());
    let mut t = text("This PC");
    let n = app.palette.refs.len();
    t.palette.rows = (0..n)
        .map(|i| (format!("Entry {i}"), String::new(), String::new()))
        .collect();
    let entries = t
        .palette
        .rows
        .iter()
        .map(|(label, _, _)| PaletteEntry::new(label, "", None))
        .collect();
    app.palette.set_entries(entries);
    app.update(Msg::Palette(PaletteMsg::Step(false)), &mut Vec::new());
    let build = |app: &App, t: &ShellText| {
        let mut ui = Ui::new(Size { w: 600.0, h: 400.0 }, 1.0, Motion::STANDARD);
        ui.build(|cx| shell::palette(app, t, cx));
        ui.layout(&mut FakeText);
        ui
    };
    let ui = build(&app, &t);
    let viewport = Key::name("dpro-ui.palette.viewport");
    let row = |ui: &Ui<Msg>, entry: u64| {
        ui.find(&[shell::PALETTE, viewport, PALETTE_LIST, Key::index(entry)])
            .and_then(|id| ui.info(id))
            .map(|info| (info.text.to_owned(), info.selected))
    };
    assert_eq!(row(&ui, 0), Some(("Entry 0".to_owned(), Some(false))));
    assert_eq!(
        row(&ui, 1),
        Some(("Entry 1".to_owned(), Some(true))),
        "Down moved"
    );
    assert!(ui.find(&[shell::PALETTE, PALETTE_STATUS]).is_none());

    app.update(
        Msg::Palette(PaletteMsg::Edit {
            start: 0,
            end: 0,
            insert: "zzz".into(),
        }),
        &mut Vec::new(),
    );
    t.palette.status = "No commands match “zzz”.".into();
    let ui = build(&app, &t);
    assert_eq!(row(&ui, 0), None, "nothing matches");
    assert_eq!(
        shown(&ui, &[shell::PALETTE, PALETTE_STATUS]),
        t.palette.status
    );
}

/// TD-0009 A5.4 (slice 5c): F6 goes title bar → rail → page and wraps; each region gets back the
/// focus it last had; Shift+F6 goes the other way; without wrapping it stops at the end (where
/// the host hands a shown toast the keyboard).
#[test]
fn f6_moves_through_the_regions_and_each_remembers_its_focus() {
    let mut app = App::new(UiState::default(), false);
    app.update(Msg::Navigate(Route::Settings), &mut Vec::new());
    let mut t = text("This PC");
    t.title_bar_region = "title bar".into();
    t.nav = ["Overview".into(), "Activity".into(), "Settings".into()];
    t.themes = ["System".into(), "Light".into(), "Dark".into()];
    let mut ui = built(&app, &t);
    let id = |ui: &Ui<Msg>, path: &[Key]| ui.find(path).expect("a node");
    let toggle = id(&ui, &[shell::TITLE_BAR, shell::RAIL_TOGGLE]);
    let pill = id(&ui, &[shell::TITLE_BAR, shell::PILL]);
    let overview = id(
        &ui,
        &[
            shell::BODY,
            shell::RAIL,
            shell::RAIL_LIST,
            shell::NAV_OVERVIEW,
        ],
    );
    let system = id(
        &ui,
        &[
            shell::BODY,
            shell::PAGE,
            Key::name("theme-row"),
            shell::THEME,
            Key::index(0),
        ],
    );
    assert_eq!(
        ui.cycle_region(true, false),
        Some(false),
        "from outside every region, a toast comes first"
    );
    assert_eq!(ui.focus(), None);
    assert_eq!(ui.cycle_region(true, true), Some(true));
    assert_eq!(ui.focus(), Some(toggle), "the title bar's first stop");
    let mut out = Vec::new();
    ui.dispatch(
        Input::Key(KeyEvent {
            key: KeyCode::Tab,
            down: true,
            mods: Mods::default(),
        }),
        &mut out,
    );
    assert_eq!(ui.focus(), Some(pill));
    assert_eq!(ui.cycle_region(true, true), Some(true));
    assert_eq!(ui.focus(), Some(overview), "the rail");
    assert_eq!(ui.cycle_region(true, true), Some(true));
    assert_eq!(ui.focus(), Some(system), "the page: the picked theme");
    assert_eq!(
        ui.cycle_region(true, false),
        Some(false),
        "the end, for a toast"
    );
    assert_eq!(ui.focus(), Some(system));
    assert_eq!(ui.cycle_region(true, true), Some(true));
    assert_eq!(ui.focus(), Some(pill), "the title bar gives back the pill");
    assert_eq!(ui.cycle_region(false, true), Some(true));
    assert_eq!(ui.focus(), Some(system), "Shift+F6 wraps back to the page");
}

/// TD-0009 A5.4 (slice 5c): a client sees the title bar as a named region (a custom landmark),
/// the rail as the Navigation landmark around its list, and the page as Main; the caption
/// buttons' row is left out, so the buttons are the title bar's.
#[test]
fn a_client_sees_the_shells_landmarks() {
    let app = App::new(UiState::default(), false);
    let mut t = text("This PC");
    t.title_bar_region = "title bar".into();
    t.rail = "Pages".into();
    let mut ui = built(&app, &t);
    let tree = ui.a11y_tree();
    let role = |path: &[Key]| {
        let id = ui.find(path).expect("a node");
        tree.nodes
            .iter()
            .find(|(ak, _)| ui.a11y_node(*ak) == Some(id))
            .map(|(_, n)| n.role())
    };
    assert_eq!(role(&[shell::TITLE_BAR]), Some(AkRole::Region));
    assert_eq!(role(&[shell::BODY, shell::RAIL]), Some(AkRole::Navigation));
    assert_eq!(
        role(&[shell::BODY, shell::RAIL, shell::RAIL_LIST]),
        Some(AkRole::List)
    );
    assert_eq!(role(&[shell::BODY, shell::PAGE]), Some(AkRole::Main));
    assert_eq!(
        role(&[
            shell::TITLE_BAR,
            shell::CAPTION_BUTTONS,
            shell::CAPTION_CLOSE
        ]),
        Some(AkRole::Button)
    );
}

/// The node keyed `key` under `from`, breadth first.
fn under(ui: &Ui<Msg>, from: NodeId, key: Key) -> Option<NodeId> {
    let mut queue = std::collections::VecDeque::from([from]);
    while let Some(id) = queue.pop_front() {
        for c in ui.children(id) {
            if ui.info(c).is_some_and(|n| n.key == key) {
                return Some(c);
            }
            queue.push_back(c);
        }
    }
    None
}

/// TD-0009 A3.8, A5.5 (slice 5c): where Windows has no folder dialog, Choose a folder… opens the
/// in-app picker as a sheet in place of the rail and the page, on the first drive that isn't a
/// floppy's; a refused path shows the binary's error; the drive list checks the shown drive.
#[test]
fn the_in_app_picker_takes_the_body_and_shows_its_error_and_drives() {
    let root = PathBuf::from(if cfg!(windows) { r"C:\" } else { "/" });
    let mut app = App::new(UiState::default(), false);
    let mut fx = Vec::new();
    app.update(
        Msg::Picker(PickerMsg::Open(vec![PathBuf::from(r"A:\"), root.clone()])),
        &mut fx,
    );
    assert!(
        matches!(fx.as_slice(), [Effect::List(r)] if r.path == root),
        "{fx:?}"
    );
    let mut t = text("This PC");
    t.picker.title = "Choose a folder".into();
    t.picker.path = "Path".into();
    let ui = built(&app, &t);
    let picker = ui.find(&[shell::BODY, shell::PICKER]).expect("the sheet");
    assert!(
        ui.find(&[shell::BODY, shell::RAIL]).is_none(),
        "the rail gives way"
    );
    let field = under(&ui, picker, PICKER_PATH).expect("the path field");
    assert_eq!(ui.info(field).expect("info").text, root.to_string_lossy());
    assert!(under(&ui, picker, PICKER_ERROR).is_none());

    let len = u32::try_from(app.sheet.folder.path().len()).expect("short");
    app.update(
        Msg::Picker(PickerMsg::Edit {
            start: 0,
            end: len,
            insert: "relative".into(),
        }),
        &mut fx,
    );
    app.update(Msg::Picker(PickerMsg::Go), &mut fx);
    t.picker.error = "“relative” isn't a full path.".into();
    let ui = built(&app, &t);
    let picker = ui.find(&[shell::BODY, shell::PICKER]).expect("the sheet");
    assert!(
        under(&ui, picker, PICKER_ERROR).is_some(),
        "the error panel"
    );

    app.update(Msg::Picker(PickerMsg::Drives), &mut fx);
    t.picker.drive_lines = vec![r"A:\".into(), root.to_string_lossy().into_owned()];
    let mut ui = Ui::new(Size { w: 200.0, h: 200.0 }, 1.0, Motion::STANDARD);
    ui.build(|cx| shell::drive_list(&app, &t, cx));
    let check = |n: u64| {
        let id = ui
            .find(&[shell::DRIVE_LIST, Key::index(n)])
            .expect("a drive");
        ui.info(id).expect("info").check
    };
    assert_eq!([check(0), check(1)], [Tri::Off, Tri::On]);

    app.update(Msg::Picker(PickerMsg::Close), &mut fx);
    let ui = built(&app, &t);
    assert!(ui.find(&[shell::BODY, shell::PICKER]).is_none());
    assert!(ui.find(&[shell::BODY, shell::RAIL]).is_some());
}

fn built_at(app: &App, text: &ShellText, w: f32) -> Ui<Msg> {
    let mut ui = Ui::new(Size { w, h: 700.0 }, 1.0, Motion::STANDARD);
    ui.build(|cx| view(app, text, cx));
    ui.layout(&mut FakeText);
    ui
}

/// TD-0009 A5.5: a long pill detail (a server's edition, as on G1's runner) trims with an ellipsis
/// before the drag area or the buttons give way: Close still ends at the window's edge, the drag
/// area keeps `DRAG_MIN`, and the pill keeps at least `PILL_MIN`.
#[test]
fn a_long_pill_detail_trims_and_keeps_the_buttons_in_the_window() {
    let app = App::new(UiState::default(), false);
    let mut t = text("This PC");
    t.pill_detail =
        "Windows Server 2025 Datacenter Evaluation 10.0.26100.4652 · C:\\ · amd64 · en-US".into();
    t.search = "Search commands and pages".into();
    for w in [1000.0, 1280.0, 800.0, 640.0] {
        let ui = built_at(&app, &t, w);
        let rect = |path: &[Key]| {
            ui.find(path)
                .and_then(|id| ui.info(id))
                .map(|i| i.rect)
                .expect("laid out")
        };
        let close = rect(&[
            shell::TITLE_BAR,
            shell::CAPTION_BUTTONS,
            shell::CAPTION_CLOSE,
        ]);
        assert!(
            (close.x + close.w - w).abs() < 0.5,
            "at {w}: Close ends at the edge ({close:?})"
        );
        let drag = rect(&[shell::TITLE_BAR, Key::name("drag")]);
        assert!(drag.w >= shell_tokens::DRAG_MIN - 0.5, "at {w}: {drag:?}");
        let pill = rect(&[shell::TITLE_BAR, shell::PILL]);
        assert!(pill.w >= shell_tokens::PILL_MIN - 0.5, "at {w}: {pill:?}");
        let detail = rect(&[shell::TITLE_BAR, shell::PILL, Key::name("detail")]);
        assert!(
            detail.x + detail.w <= pill.x + pill.w + 0.5,
            "at {w}: the detail stays in the pill"
        );
    }
}

/// TD-0009 A5.5's narrow widths: below 1000 epx the rail collapses ([≡] shows it in full until
/// a page is picked) and the search box narrows; below 800 the title hides and the search box is
/// an icon button; below 600 the pill drops its detail, which becomes its tooltip.
#[test]
fn narrow_widths_collapse_the_rail_hide_the_title_and_shrink_the_search_box() {
    let mut app = App::new(UiState::default(), false);
    let mut t = text("This PC");
    t.pill_detail = "Windows 11 Pro 10.0.26100.1 · C:\\".into();
    t.search = "Search commands and pages".into();
    let rect =
        |ui: &Ui<Msg>, path: &[Key]| ui.find(path).and_then(|id| ui.info(id)).map(|i| i.rect);
    let rail_w = |ui: &Ui<Msg>| rect(ui, &[shell::BODY, shell::RAIL]).expect("the rail").w;
    let search_w = |ui: &Ui<Msg>| {
        rect(ui, &[shell::TITLE_BAR, shell::BAR_SEARCH])
            .expect("search")
            .w
    };
    let title = [shell::TITLE_BAR, Key::name("title")];
    let detail = [shell::TITLE_BAR, shell::PILL, Key::name("detail")];

    let ui = built_at(&app, &t, 1000.0);
    assert_eq!(rail_w(&ui), shell_tokens::RAIL_W);
    assert_eq!(search_w(&ui), shell_tokens::SEARCH_W);
    assert!(rect(&ui, &title).is_some() && rect(&ui, &detail).is_some());

    let ui = built_at(&app, &t, 900.0);
    assert_eq!(rail_w(&ui), shell_tokens::RAIL_COLLAPSED_W);
    assert_eq!(search_w(&ui), shell_tokens::SEARCH_W_NARROW);
    app.update(Msg::RailOpen, &mut Vec::new());
    assert_eq!(
        rail_w(&built_at(&app, &t, 900.0)),
        shell_tokens::RAIL_W,
        "[≡] shows it"
    );
    app.update(Msg::Navigate(Route::Activity), &mut Vec::new());
    assert!(!app.rail_open, "picking a page collapses it again");

    let ui = built_at(&app, &t, 700.0);
    assert!(rect(&ui, &title).is_none(), "the title hides");
    assert_eq!(search_w(&ui), shell_tokens::TITLE_ICON_BUTTON);
    assert!(rect(&ui, &detail).is_some());

    let mut ui = built_at(&app, &t, 560.0);
    assert!(rect(&ui, &detail).is_none(), "the pill drops its detail");
    let pill = ui.find(&[shell::TITLE_BAR, shell::PILL]).expect("the pill");
    let tree = ui.a11y_tree();
    let described = tree
        .nodes
        .iter()
        .find(|(ak, _)| ui.a11y_node(*ak) == Some(pill))
        .and_then(|(_, n)| n.description().map(str::to_owned));
    assert_eq!(
        described.as_deref(),
        Some(t.pill_detail.as_str()),
        "its tooltip"
    );
}

/// TD-0009 A5.5 (slice 5d): Activity lists the active target's journal, newest first, each job's
/// title over its meta with its state as a badge; a late answer for another target is dropped;
/// an unreadable journal says so.
#[test]
fn activity_lists_the_active_targets_history() {
    use dpro_app::engine::{HistoryRow, JobState};
    use dpro_core::{id::JobId, units::UnixMillis};
    let mut app = App::new(UiState::default(), false);
    let mut fx = Vec::new();
    app.update(
        Msg::Engine(EngineEvent::Targets {
            rows: vec![TargetRow {
                key: TargetKey(0),
                target: Target::Online {
                    windows_dir: PathBuf::from("C:\\Windows"),
                },
                facts: None,
                readable: true,
            }],
            requested: None,
        }),
        &mut fx,
    );
    app.update(Msg::Navigate(Route::Activity), &mut fx);
    let row = |n: u64, state| HistoryRow {
        job: JobId::from_parts(UnixMillis(n), 0),
        op: "features.enable".into(),
        created: UnixMillis(n),
        applied: 2,
        state,
        undone_by: None,
    };
    let history = |target, rows| Msg::Engine(EngineEvent::History { target, rows });
    app.update(
        history(TargetKey(9), Some(vec![row(1, JobState::Completed)])),
        &mut fx,
    );
    assert_eq!(
        app.history.target, None,
        "another target's answer is dropped"
    );
    app.update(
        history(
            TargetKey(0),
            Some(vec![
                row(2, JobState::Interrupted),
                row(1, JobState::Completed),
            ]),
        ),
        &mut fx,
    );
    assert_eq!(app.history.interrupted(), 1);
    let mut t = text("This PC");
    t.activity.history = "History".into();
    t.activity.rows = vec![
        [
            "Enable Windows features".into(),
            "today · 2".into(),
            "Partially applied".into(),
        ],
        [
            "Enable Windows features".into(),
            "earlier · 2".into(),
            "Completed".into(),
        ],
    ];
    let mut ui = built(&app, &t);
    // The rows build once a layout has sized the table's viewport.
    ui.build(|cx| view(&app, &t, cx));
    ui.layout(&mut FakeText);
    let page = [shell::BODY, shell::PAGE];
    assert!(
        ui.find(&[page[0], page[1], shell::HISTORY]).is_some(),
        "the history table"
    );
    // Cells aren't nodes: a client reads them from the accessibility tree.
    let texts = a11y_texts(&mut ui);
    let activity = [shell::TITLE_BAR, shell::BAR_ACTIVITY];
    let dot = [activity[0], activity[1], Key::name("dot")];
    assert!(ui.find(&dot).is_some(), "an interrupted job dots Activity");
    t.activity_button = "Activity, interrupted jobs: 1".into();
    let mut named = built(&app, &t);
    assert_eq!(
        a11y_label(&mut named, &activity).as_deref(),
        Some("Activity, interrupted jobs: 1")
    );
    for want in ["Partially applied", "Completed", "today · 2"] {
        assert!(texts.iter().any(|s| s == want), "{want:?} in {texts:?}");
    }

    app.update(history(TargetKey(0), None), &mut fx);
    t.activity.unreadable = "This target's journal can't be read.".into();
    let ui = built(&app, &t);
    assert!(ui.find(&[page[0], page[1], shell::HISTORY]).is_none());
    assert_eq!(
        shown(&ui, &[page[0], page[1], Key::name("history-line")]),
        "This target's journal can't be read."
    );
}

/// Every name and description a client sees.
fn a11y_texts(ui: &mut Ui<Msg>) -> Vec<String> {
    let tree = ui.a11y_tree();
    tree.nodes
        .iter()
        .flat_map(|(_, n)| [n.label(), n.description()])
        .flatten()
        .map(str::to_owned)
        .collect()
}

/// The name a client sees on the node at `path`.
fn a11y_label(ui: &mut Ui<Msg>, path: &[Key]) -> Option<String> {
    let id = ui.find(path)?;
    let tree = ui.a11y_tree();
    tree.nodes
        .iter()
        .find(|(ak, _)| ui.a11y_node(*ak) == Some(id))
        .and_then(|(_, n)| n.label().map(str::to_owned))
}

/// TD-0009 A5.5 (slice 5d): the first history with an interrupted job raises a warning toast,
/// once a session; View opens Activity and takes the toast away.
#[test]
fn an_interrupted_job_raises_one_toast_whose_view_opens_activity() {
    use dpro_app::engine::{HistoryRow, JobState};
    use dpro_core::{id::JobId, units::UnixMillis};
    let mut app = App::new(UiState::default(), false);
    let mut fx = Vec::new();
    app.update(
        Msg::Engine(EngineEvent::Targets {
            rows: vec![TargetRow {
                key: TargetKey(0),
                target: Target::Online {
                    windows_dir: PathBuf::from("C:\\Windows"),
                },
                facts: None,
                readable: true,
            }],
            requested: None,
        }),
        &mut fx,
    );
    let job = JobId::from_parts(UnixMillis(5), 0);
    let interrupted = || {
        Msg::Engine(EngineEvent::History {
            target: TargetKey(0),
            rows: Some(vec![HistoryRow {
                job,
                op: "features.enable".into(),
                created: UnixMillis(5),
                applied: 1,
                state: JobState::Interrupted,
                undone_by: None,
            }]),
        })
    };
    app.update(interrupted(), &mut fx);
    assert_eq!(app.toast, Some(job));
    let mut t = text("This PC");
    t.toast.title = "Enable Windows features".into();
    t.toast.view = "View".into();
    let mut ui = Ui::new(Size { w: 360.0, h: 120.0 }, 1.0, Motion::STANDARD);
    ui.build(|cx| shell::toast(&app, &t, cx));
    ui.layout(&mut FakeText);
    assert!(a11y_texts(&mut ui).iter().any(|s| s == "View"));

    app.update(Msg::ToastView, &mut fx);
    assert_eq!((app.toast, app.route), (None, Route::Activity));
    app.update(interrupted(), &mut fx);
    assert_eq!(app.toast, None, "once a session");
}
