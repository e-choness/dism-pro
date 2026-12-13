//! TD-0009 A6.4, A6.9: the Preview drawer's All changes tab on `fixtures/preview.rs`: nothing per
//! change until it opens (U31), A2's table over every change (a client's row count is the plan's
//! length), sorting by a header, the filter and its empty line, and each cell's text.

#![allow(missing_docs)]

#[path = "../benches/fixtures/preview.rs"]
mod preview_page;

use dpro_app::{
    app::Msg,
    preview::{PreviewMsg, PreviewTab, rows::COL_SIZE},
    table::Order,
};
use dpro_ui::{
    Input, KeyCode, Mods,
    views::preview::{CHANGES, FILTER, GROUPS},
};
use preview_page::{Run, Step, key, plan};

fn tab(run: &mut Run, t: PreviewTab) {
    run.step(Step::Update(Msg::Preview(PreviewMsg::Tab(t))));
}

fn changes(n: u32) -> Run {
    let mut run = Run::opened(plan(n));
    tab(&mut run, PreviewTab::Changes);
    run
}

#[test]
fn nothing_per_change_until_all_changes_opens() {
    let mut run = Run::opened(plan(2_000));
    let vm = run.model.vm.as_ref().expect("open");
    assert!(vm.changes().is_none(), "no table yet");
    tab(&mut run, PreviewTab::Changes);
    let vm = run.model.vm.as_ref().expect("open");
    assert_eq!(vm.changes().expect("made").rows(), 2_000);
    assert!(run.part(CHANGES).is_some() && run.part(FILTER).is_some());
    assert!(run.part(GROUPS).is_none(), "Summary's rows went");
}

#[test]
fn a_client_sees_every_change_as_a_row() {
    let mut run = Run::accessible(preview_page::Model::opened(plan(100_000)));
    tab(&mut run, PreviewTab::Changes);
    let tree = run.ui.a11y_tree();
    let table = run
        .ak(&tree, run.part(CHANGES).expect("table"))
        .expect("in the tree");
    assert_eq!(table.row_count(), Some(100_000));
}

#[test]
fn a_header_sorts_and_again_the_other_way() {
    let mut run = changes(2_000);
    run.step(Step::Update(Msg::Preview(PreviewMsg::ChangesSort(
        COL_SIZE,
    ))));
    let vm = run.model.vm.as_ref().expect("open");
    let t = vm.changes().expect("table");
    let (col, first) = t.sort().expect("sorted");
    assert_eq!(col, COL_SIZE);
    run.step(Step::Update(Msg::Preview(PreviewMsg::ChangesSort(
        COL_SIZE,
    ))));
    let vm = run.model.vm.as_ref().expect("open");
    let (_, second) = vm.changes().expect("table").sort().expect("sorted");
    assert_ne!(first, second);
    assert!(matches!(second, Order::Ascending | Order::Descending));
}

#[test]
fn the_filter_narrows_the_rows_and_says_when_none_match() {
    let mut run = changes(2_000);
    let field = run.part(FILTER).expect("filter");
    run.ui.set_focus(Some(field));
    run.frame();
    for c in "cache-b".chars() {
        run.step(Step::Input(Input::Char(c)));
    }
    let shown = {
        let vm = run.model.vm.as_ref().expect("open");
        vm.changes().expect("table").view().len()
    };
    assert!(0 < shown && shown < 2_000, "{shown}");
    for c in "zzz".chars() {
        run.step(Step::Input(Input::Char(c)));
    }
    let vm = run.model.vm.as_ref().expect("open");
    assert_eq!(vm.changes().expect("table").view().len(), 0);
    assert!(!run.model.text.filter_none.is_empty(), "No changes match");
    run.step(key(KeyCode::Escape, Mods::default()));
}

#[test]
fn a_model_s_focus_request_lands_on_the_first_node_with_its_key() {
    use dpro_ui::views::preview::{TABS, TYPE_INSTEAD, TYPED};
    let mut run = Run::opened(plan(50));
    assert!(
        !run.ui.focus_key(TABS),
        "a tab list's container takes no focus"
    );
    let instead = run.part(TYPE_INSTEAD).expect("Confirm by typing instead");
    assert!(run.ui.focus_key(TYPE_INSTEAD));
    assert_eq!(run.ui.focus(), Some(instead));
    run.step(Step::Update(Msg::Preview(PreviewMsg::TypeInstead)));
    assert!(run.ui.focus_key(TYPED));
    assert_eq!(run.ui.focus(), run.part(TYPED));
}
