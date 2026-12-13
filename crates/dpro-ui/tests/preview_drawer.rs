//! TD-0009 A6.9: the Preview drawer's views (A6.4) on `fixtures/preview.rs`, over a fake engine:
//! the header and Summary of a ready plan, the planning status, the three footers, the hold and
//! its Invoke, the typed confirmation, Apply's hand-off (focus back to the opener), what a client
//! sees, and 24 px targets.

#![allow(missing_docs)]

#[path = "../benches/fixtures/preview.rs"]
mod preview_page;

use dpro_app::{
    app::Msg,
    preview::{PreviewMsg, PreviewState},
};
use dpro_core::{
    plan::Confirmation,
    review::{Approval, Approver},
};
use dpro_ui::{
    Input, KeyCode, Mods, Role,
    accesskit::Role as AkRole,
    composite::{DRAWER_CANCEL, DRAWER_CLOSE, DRAWER_PRIMARY},
    tokens::motion::HOLD_MS,
    views::preview::{GROUPS, PREVIEW, STATUS, TABS, TYPE_INSTEAD, TYPED, WARNINGS},
};
use preview_page::{FRAME_MS, Model, OPEN, ROW, Run, Step, key, key_up, plan, plan_at};

const NONE: Mods = Mods {
    shift: false,
    ctrl: false,
    alt: false,
    win: false,
};

/// Whether `id` is `root` or under it.
fn under(run: &Run, id: dpro_ui::NodeId, root: dpro_ui::NodeId) -> bool {
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        if n == id {
            return true;
        }
        stack.extend(run.ui.children(n));
    }
    false
}

fn open(run: &mut Run) {
    run.step(Step::Update(Msg::Preview(PreviewMsg::ReviewAgain)));
    run.settle();
}

/// Types `s` into the focused field.
fn type_text(run: &mut Run, s: &str) {
    for c in s.chars() {
        run.step(Step::Input(Input::Char(c)));
    }
}

/// Holds Enter on the focused node for `ms`, a frame at a time, and lets go.
fn hold_enter(run: &mut Run, ms: u64) {
    run.step(key(KeyCode::Enter, NONE));
    for _ in 0..ms.div_ceil(FRAME_MS) {
        run.step(Step::Tick(FRAME_MS));
    }
    run.step(key_up(KeyCode::Enter));
}

#[test]
#[ignore = "slice 3.3c: lands with the code"]
fn a_ready_plan_shows_its_header_summary_warnings_and_footer() {
    let run = Run::opened(plan(2_000));
    let vm = run.model.vm.as_ref().expect("open");
    assert_eq!(vm.state(), &PreviewState::Ready);
    let groups = vm.model().expect("counted").groups.len();
    assert!(run.find(&[ROW, PREVIEW]).is_some(), "the drawer");
    for part in [
        TABS,
        GROUPS,
        WARNINGS,
        DRAWER_CLOSE,
        DRAWER_CANCEL,
        DRAWER_PRIMARY,
    ] {
        assert!(run.part(part).is_some(), "{part:?}");
    }
    assert!(run.part(STATUS).is_none(), "no status line when ready");
    let rows = run.ui.children(run.part(GROUPS).expect("rows")).count();
    assert_eq!(rows, groups, "a row per group");
}

#[test]
#[ignore = "slice 3.3c: lands with the code"]
fn while_planning_it_shows_the_status_and_cancel_only() {
    let mut model = Model::new(plan(100));
    // Opened, but the plan not yet answered: the engine is held back.
    model.vm = Some(dpro_app::preview::PreviewVm::open(
        dpro_app::preview::Open {
            origin: dpro_app::preview::PreviewOrigin::Page,
            target: preview_page::TARGET,
            spec: dpro_core::target::Target::Online {
                windows_dir: r"C:\Windows".into(),
            },
            op: dpro_core::request::OpRequest::Features {
                names: vec!["TelnetClient".into()],
                enable: true,
            },
            hidden: 0,
        },
        &mut Vec::new(),
    ));
    preview_page::text(model.vm.as_ref().expect("open"), &mut model.text);
    let run = Run::with(model);
    assert!(run.part(STATUS).is_some(), "Working out what would change…");
    assert!(run.part(DRAWER_CANCEL).is_some());
    assert!(run.part(DRAWER_PRIMARY).is_none(), "nothing to apply yet");
    assert!(run.part(GROUPS).is_none());
}

#[test]
#[ignore = "slice 3.3c: lands with the code"]
fn focus_enters_on_the_first_control_never_on_apply() {
    for level in [
        Confirmation::Click,
        Confirmation::Hold,
        Confirmation::TypedCount,
    ] {
        let mut run = Run::with(Model::new(plan_at(level)));
        let opener = run.find(&[ROW, preview_page::PAGE, OPEN]).expect("opener");
        run.ui.set_focus(Some(opener));
        open(&mut run);
        let focus = run.ui.focus().expect("focus in the drawer");
        assert_ne!(Some(focus), run.part(DRAWER_PRIMARY), "{level:?}");
        let drawer = run.find(&[ROW, PREVIEW]).expect("open");
        assert!(
            under(&run, focus, drawer),
            "{level:?}: focus is in the drawer"
        );
    }
}

#[test]
#[ignore = "slice 3.3c: lands with the code"]
fn the_footer_follows_the_confirmation_level() {
    let click = Run::opened(plan_at(Confirmation::Click));
    let apply = click.part(DRAWER_PRIMARY).expect("Apply");
    assert_eq!(click.ui.info(apply).expect("info").text, "Apply");
    assert!(click.part(TYPE_INSTEAD).is_none() && click.part(TYPED).is_none());

    let hold = Run::opened(plan_at(Confirmation::Hold));
    let primary = hold.part(DRAWER_PRIMARY).expect("Hold to apply");
    assert_eq!(hold.ui.info(primary).expect("info").text, "Hold to apply");
    assert!(hold.part(TYPE_INSTEAD).is_some() && hold.part(TYPED).is_none());

    let typed = Run::opened(plan_at(Confirmation::TypedCount));
    assert!(typed.part(TYPED).is_some(), "the field");
    let primary = typed.part(DRAWER_PRIMARY).expect("Apply 100000 changes");
    assert!(
        !typed.ui.info(primary).expect("info").enabled,
        "until it matches"
    );
}

#[test]
#[ignore = "slice 3.3c: lands with the code"]
fn click_applies_and_the_drawer_closes_with_focus_back_on_the_opener() {
    let mut run = Run::with(Model::new(plan_at(Confirmation::Click)));
    let opener = run.find(&[ROW, preview_page::PAGE, OPEN]).expect("opener");
    run.ui.set_focus(Some(opener));
    open(&mut run);
    let apply = run.part(DRAWER_PRIMARY).expect("Apply");
    run.ui.set_focus(Some(apply));
    run.step(key(KeyCode::Enter, NONE));
    run.step(key_up(KeyCode::Enter));
    assert_eq!(
        run.model.approvals,
        [Approval {
            confirmation: Confirmation::Click,
            typed: None,
            by: Approver::User,
        }]
    );
    assert!(run.model.vm.is_none(), "closed on Started");
    assert_eq!(run.model.announced, ["preview-started"]);
    assert_eq!(
        run.ui.focus(),
        run.find(&[ROW, preview_page::PAGE, OPEN]),
        "back to the opener"
    );
}

#[test]
#[ignore = "slice 3.3c: lands with the code"]
fn a_hold_applies_only_when_it_completes() {
    let mut run = Run::opened(plan_at(Confirmation::Hold));
    let hold = run.part(DRAWER_PRIMARY).expect("Hold to apply");
    run.ui.set_focus(Some(hold));
    hold_enter(&mut run, 500);
    assert_eq!(run.model.approvals, [], "let go at 0.5 s");
    hold_enter(&mut run, u64::from(HOLD_MS) + 4 * FRAME_MS);
    assert_eq!(
        run.model
            .approvals
            .iter()
            .map(|a| a.confirmation)
            .collect::<Vec<_>>(),
        [Confirmation::Hold]
    );
}

#[test]
#[ignore = "slice 3.3c: lands with the code"]
fn invoke_on_the_hold_opens_the_typed_field_and_applies_nothing() {
    let mut run = Run::accessible(Model::opened(plan_at(Confirmation::Hold)));
    run.settle();
    let hold = run.part(DRAWER_PRIMARY).expect("Hold to apply");
    assert!(run.invoke(hold));
    assert_eq!(run.model.approvals, []);
    assert!(run.part(TYPED).is_some(), "the field instead");
    assert_eq!(run.model.focus_typed, 1, "focus moves into it");
}

#[test]
#[ignore = "slice 3.3c: lands with the code"]
fn the_typed_field_enables_apply_only_on_the_count() {
    let mut run = Run::opened(plan_at(Confirmation::TypedCount));
    let field = run.part(TYPED).expect("the field");
    run.ui.set_focus(Some(field));
    run.frame();
    type_text(&mut run, "99999");
    let apply = |run: &Run| {
        run.ui
            .info(run.part(DRAWER_PRIMARY).expect("Apply"))
            .expect("info")
            .enabled
    };
    assert!(!apply(&run), "99999");
    for _ in 0..5 {
        run.step(key(KeyCode::Backspace, NONE));
    }
    type_text(&mut run, "100,000");
    assert!(apply(&run), "100,000");
    run.step(key(KeyCode::Enter, NONE));
    assert_eq!(
        run.model.approvals,
        [Approval {
            confirmation: Confirmation::TypedCount,
            typed: Some(100_000),
            by: Approver::User,
        }]
    );
}

#[test]
#[ignore = "slice 3.3c: lands with the code"]
fn a_client_sees_the_pane_named_and_described_and_the_hold_described() {
    let mut run = Run::accessible(Model::opened(plan_at(Confirmation::Hold)));
    let tree = run.ui.a11y_tree();
    let pane = run
        .ak(&tree, run.find(&[ROW, PREVIEW]).expect("open"))
        .expect("the pane");
    assert_eq!(pane.label(), Some("Review changes"));
    assert!(
        pane.description().is_some_and(|d| d.contains("permanent")),
        "{:?}",
        pane.description()
    );
    let tabs = run.ak(&tree, run.part(TABS).expect("tabs")).expect("tabs");
    assert_eq!(tabs.role(), AkRole::TabList);
    let hold = run
        .ak(&tree, run.part(DRAWER_PRIMARY).expect("hold"))
        .expect("hold");
    assert_eq!(
        hold.description(),
        Some("Hold until the bar fills to apply, or confirm by typing.")
    );
}

#[test]
#[ignore = "slice 3.3c: lands with the code"]
fn every_target_in_the_drawer_is_at_least_24_px() {
    let mut small = Vec::new();
    for level in [
        Confirmation::Click,
        Confirmation::Hold,
        Confirmation::TypedCount,
    ] {
        let run = Run::opened(plan_at(level));
        let mut stack = vec![run.find(&[ROW, PREVIEW]).expect("open")];
        let mut targets = 0;
        while let Some(id) = stack.pop() {
            stack.extend(run.ui.children(id));
            let Some(n) = run.ui.info(id) else { continue };
            if n.enabled && matches!(n.role, Role::Button | Role::Tab | Role::Field) {
                targets += 1;
                if n.rect.w < 24.0 || n.rect.h < 24.0 {
                    small.push(format!(
                        "{level:?}: {:?} {:?} is {:?}",
                        n.role, n.text, n.rect
                    ));
                }
            }
        }
        assert!(
            targets >= 5,
            "{level:?}: Close, tabs, Copy, Cancel, the primary"
        );
    }
    assert!(small.is_empty(), "{small:#?}");
}

#[test]
#[ignore = "slice 3.3c: lands with the code"]
fn esc_closes_a_ready_drawer_and_discards_its_plan() {
    let mut run = Run::with(Model::new(plan_at(Confirmation::Click)));
    let opener = run.find(&[ROW, preview_page::PAGE, OPEN]).expect("opener");
    run.ui.set_focus(Some(opener));
    open(&mut run);
    let commands = run.model.commands;
    run.step(key(KeyCode::Escape, NONE));
    assert!(run.model.vm.is_none());
    assert_eq!(run.model.commands, commands + 1, "Discard");
    assert_eq!(run.ui.focus(), run.find(&[ROW, preview_page::PAGE, OPEN]));
}

#[test]
fn the_fixture_plans_ask_for_their_levels() {
    for level in [
        Confirmation::Click,
        Confirmation::Hold,
        Confirmation::TypedCount,
    ] {
        let plan = plan_at(level);
        let model = dpro_app::preview::PreviewModel::build(&plan.0, preview_page::plans::MADE_AT);
        assert_eq!(model.required, level);
    }
}
