//! TD-0009 A6.9: the grouping pass. Named, derived and mixed rows, gaps between named groups,
//! totals against `PlanSummary` (and a proptest), reasons, days, `ReversibleVia`, restarts.

#![expect(clippy::unwrap_used, reason = "test helpers: any error fails the test")]

#[path = "../benches/fixtures/plans.rs"]
mod plans;

use dpro_app::preview::{GroupTitle, PreviewModel, model::REASONS_SHOWN};
use dpro_core::{
    id::TargetId,
    plan::{
        Change, ChangeKind, Confirmation, OpDescriptor, OsBuild, Plan, PlanBuilder, Reversibility,
    },
    units::{Bytes, UnixMillis},
};
use plans::{DAY, GROUPS, MADE_AT};
use proptest::prelude::*;

fn builder() -> PlanBuilder {
    PlanBuilder::new(
        TargetId([1; 16]),
        OsBuild {
            major: 10,
            minor: 0,
            build: 26100,
            revision: 1,
        },
        OpDescriptor {
            id: "test".into(),
            title_key: "op-test".into(),
            category: "test".into(),
            cancellable: true,
        },
    )
}

/// What a test change is: its kind's tag, reversibility tag, restart, bytes.
#[derive(Clone, Copy, Debug)]
struct Spec {
    kind: u8,
    rev: u8,
    restart: bool,
    bytes: u64,
}

fn push(b: &mut PlanBuilder, i: usize, s: Spec) {
    let name = b.atom(&format!("thing-{i}")).unwrap();
    let reason = b.atom(&format!("rev-{}", s.rev)).unwrap();
    let kind = match s.kind % 4 {
        0 => ChangeKind::FileQuarantine {
            path: name,
            bytes: Bytes(s.bytes),
            unique_bytes: Bytes(s.bytes / 2),
        },
        1 => ChangeKind::FileDelete {
            path: name,
            bytes: Bytes(s.bytes),
            unique_bytes: Bytes(s.bytes),
        },
        2 => ChangeKind::PackageRemove { identity: name },
        _ => ChangeKind::FeatureState {
            name,
            enable: false,
            source: None,
        },
    };
    // A delete is always permanent (PlanBuilder refuses anything else).
    let rev = if s.kind % 4 == 1 { 3 } else { s.rev % 4 };
    let reversibility = match rev {
        0 => Reversibility::Reversible,
        1 => Reversibility::ReversibleUntil {
            until: UnixMillis(MADE_AT.0 + DAY * u64::from(s.rev)),
        },
        2 => Reversibility::ReversibleVia {
            inverse: Box::new(ChangeKind::FeatureState {
                name,
                enable: true,
                source: None,
            }),
        },
        _ => Reversibility::Irreversible { reason },
    };
    b.push(Change {
        kind,
        reversibility,
        reboot_required: s.restart,
    })
    .unwrap();
}

const fn spec(kind: u8, rev: u8) -> Spec {
    Spec {
        kind,
        rev,
        restart: false,
        bytes: 1_000,
    }
}

fn model(plan: &Plan) -> PreviewModel {
    PreviewModel::build(plan, MADE_AT)
}

fn check_totals(plan: &Plan, m: &PreviewModel) {
    let s = plan.summary();
    let t = m.totals;
    assert_eq!(t.changes, s.changes);
    assert_eq!(t.unique_bytes, s.unique_bytes);
    assert_eq!(t.permanent, s.irreversible);
    assert_eq!(t.undoable + t.permanent, t.changes);
    assert_eq!(t.earliest, s.earliest_deadline);
    assert_eq!(m.groups.iter().map(|g| g.changes).sum::<u64>(), t.changes);
    let bytes = m.groups.iter().map(|g| g.unique_bytes.0).sum::<u64>();
    assert_eq!(bytes, t.unique_bytes.0);
    assert_eq!(
        m.groups.iter().map(|g| g.permanent).sum::<u64>(),
        t.permanent
    );
    assert_eq!(m.groups.iter().map(|g| g.restart).sum::<u64>(), t.restart);
    assert_eq!(m.required, plan.required_confirmation());
    assert_eq!(m.made_at, MADE_AT);
}

#[test]
fn named_groups_become_rows_in_plan_order() {
    let plan = plans::grouped(70_000);
    let m = model(&plan);
    check_totals(&plan, &m);
    assert_eq!(m.groups.len(), GROUPS as usize);
    for (g, row) in m.groups.iter().enumerate() {
        let GroupTitle::Named { key, subject } = row.title else {
            panic!("row {g} isn't named: {:?}", row.title);
        };
        let key = plan.strings().resolve_lossy(key).unwrap();
        assert_eq!(key, format!("group-clean-{g}"));
        assert_eq!(subject.is_some(), g % 2 == 0);
        assert_eq!(row.changes, 10_000);
        assert_eq!(row.action, Some("change-file_quarantine"));
    }
    // 2 of each 100 are permanent; 1 of each 50 restarts; the 7th group expires first.
    assert_eq!(m.totals.permanent, 1_400);
    assert_eq!(m.totals.restart, 1_400);
    assert_eq!(m.totals.expiring, 63_000);
    let earliest = m.totals.earliest.unwrap();
    assert_eq!(earliest, UnixMillis(MADE_AT.0 + DAY * 7 / 2));
    assert_eq!(m.days_left(earliest), 4);
    assert_eq!(m.groups[6].earliest, Some(earliest));
    assert_eq!(m.groups[0].earliest, Some(UnixMillis(MADE_AT.0 + DAY * 7)));
    assert_eq!(m.required, Confirmation::TypedCount);
}

#[test]
fn ungrouped_changes_get_a_row_per_action_where_it_first_appears() {
    let plan = plans::ungrouped(60_000);
    let m = model(&plan);
    check_totals(&plan, &m);
    let actions: Vec<_> = m.groups.iter().map(|g| g.title).collect();
    assert_eq!(
        actions,
        [
            "change-file_quarantine",
            "change-file_delete",
            "change-reg_delete",
            "change-feature_disable",
            "change-package_remove",
            "change-service_start",
        ]
        .map(GroupTitle::Action)
    );
    for row in &m.groups {
        assert_eq!(row.changes, 10_000);
        let GroupTitle::Action(key) = row.title else {
            unreachable!()
        };
        assert_eq!(row.action, Some(key));
    }
    assert_eq!(m.totals.via, 10_000);
    assert_eq!(m.totals.restart, 10_000);
}

#[test]
fn gaps_between_named_groups_and_mixed_actions() {
    let mut b = builder();
    let first = b.atom("group-a").unwrap();
    let second = b.atom("group-b").unwrap();
    b.begin_group(first, None).unwrap();
    push(&mut b, 0, spec(0, 0));
    push(&mut b, 1, spec(1, 3)); // another action: the row is mixed
    b.end_group();
    push(&mut b, 2, spec(2, 3)); // a gap: derived rows, in order
    push(&mut b, 3, spec(0, 0));
    push(&mut b, 4, spec(2, 3));
    b.begin_group(second, None).unwrap();
    push(&mut b, 5, spec(0, 1));
    b.end_group();
    push(&mut b, 6, spec(0, 0)); // joins the derived quarantine row made at change 3
    let plan = b.finish();
    let m = model(&plan);
    check_totals(&plan, &m);
    let rows: Vec<_> = m
        .groups
        .iter()
        .map(|g| (g.title, g.action, g.changes))
        .collect();
    let quarantine = "change-file_quarantine";
    let removal = "change-package_remove";
    assert_eq!(
        rows,
        [
            (
                GroupTitle::Named {
                    key: first,
                    subject: None
                },
                None,
                2
            ),
            (GroupTitle::Action(removal), Some(removal), 2),
            (GroupTitle::Action(quarantine), Some(quarantine), 2),
            (
                GroupTitle::Named {
                    key: second,
                    subject: None
                },
                Some(quarantine),
                1
            ),
        ]
    );
}

#[test]
fn reasons_most_frequent_first_and_the_rest_counted() {
    let mut b = builder();
    let mut i = 0;
    // rev tags 3, 7, 11, 15, 19 are all Irreversible (tag % 4 == 3) with distinct reasons.
    for (rev, count) in [(3, 1), (7, 4), (11, 2), (15, 4), (19, 3)] {
        for _ in 0..count {
            push(&mut b, i, spec(1, rev));
            i += 1;
        }
    }
    let plan = b.finish();
    let m = model(&plan);
    let names: Vec<_> = m
        .reasons
        .iter()
        .map(|&(a, n)| (plan.strings().resolve_lossy(a).unwrap().into_owned(), n))
        .collect();
    let want = [
        ("rev-7", 4),
        ("rev-15", 4),
        ("rev-19", 3),
        ("rev-11", 2),
        ("rev-3", 1),
    ];
    assert_eq!(names, want.map(|(r, n)| (r.to_owned(), n)));
    assert_eq!(m.shown_reasons().len(), REASONS_SHOWN);
    assert_eq!(m.more_reasons(), 2);
}

#[test]
fn days_round_up_and_are_at_least_one() {
    let m = model(&plans::native_irreversible());
    let at = |days_x100: u64| UnixMillis(MADE_AT.0 + DAY * days_x100 / 100);
    assert_eq!(m.days_left(at(650)), 7);
    assert_eq!(m.days_left(at(700)), 7);
    assert_eq!(m.days_left(at(701)), 8);
    assert_eq!(m.days_left(at(10)), 1);
    assert_eq!(m.days_left(at(0)), 1);
    assert_eq!(
        m.days_left(UnixMillis(MADE_AT.0 - DAY)),
        1,
        "a deadline already past"
    );
}

#[test]
fn one_native_permanent_change() {
    let plan = plans::native_irreversible();
    let m = model(&plan);
    check_totals(&plan, &m);
    assert_eq!(m.groups.len(), 1);
    assert_eq!(m.groups[0].title, GroupTitle::Action("change-native"));
    assert_eq!(m.groups[0].permanent, 1);
    assert_eq!(m.reasons.len(), 1);
    assert_eq!(m.required, Confirmation::Hold);
}

#[test]
fn reversible_via_counts_as_undoable_by_its_inverse() {
    let mut b = builder();
    push(&mut b, 0, spec(3, 2));
    push(&mut b, 1, spec(3, 2));
    push(&mut b, 2, spec(0, 0));
    let plan = b.finish();
    let m = model(&plan);
    check_totals(&plan, &m);
    assert_eq!(m.totals.via, 2);
    assert_eq!(m.totals.undoable, 3);
    assert_eq!(m.totals.permanent, 0);
    assert_eq!(m.required, Confirmation::Click);
}

fn arb_plan() -> impl Strategy<Value = Plan> {
    let change = (0u8..4, 0u8..12, any::<bool>(), 0u64..1 << 40).prop_map(|(k, r, x, n)| Spec {
        kind: k,
        rev: r,
        restart: x,
        bytes: n,
    });
    // Each change: its spec, and whether a new group starts (Some(open)) before it.
    let step = (change, prop::option::of(any::<bool>()));
    prop::collection::vec(step, 0..200).prop_map(|steps| {
        let mut b = builder();
        let title = b.atom("group").unwrap();
        for (i, (s, group)) in steps.into_iter().enumerate() {
            match group {
                Some(true) => b.begin_group(title, None).unwrap(),
                Some(false) => b.end_group(),
                None => {}
            }
            push(&mut b, i, s);
        }
        b.finish()
    })
}

proptest! {
    #[test]
    fn rows_sum_to_the_summary(plan in arb_plan()) {
        let m = model(&plan);
        check_totals(&plan, &m);
        prop_assert!(m.groups.iter().all(|g| g.changes > 0));
    }
}

#[test]
fn plan_rows_give_the_tables_text_and_keys() {
    use dpro_app::{
        preview::{
            ActionLabels, PlanRows,
            rows::{COL_ACTION, COL_SIZE, COL_SUBJECT, COL_UNDO, UndoClass, undo_class},
        },
        table::{Cell, ColumnId, RowKey, RowSource},
    };
    use dpro_core::plan::ACTION_KEYS;

    let labels = ActionLabels {
        actions: ACTION_KEYS.map(|k| k.to_uppercase().into_boxed_str()),
        undo: ["undo", "until", "via", "permanent"].map(Into::into),
    };
    let plan = plans::grouped(2_000);
    let rows = PlanRows::new(&plan, &labels);
    assert_eq!(rows.len(), 2_000);
    assert_eq!(rows.key(1_234), RowKey(1_234));
    assert_eq!(
        rows.cell(5, COL_ACTION),
        Cell::Text("CHANGE-FILE_QUARANTINE")
    );
    assert!(matches!(rows.cell(5, COL_SIZE), Cell::Size(b) if b.0 > 0));
    assert_eq!(rows.cell(0, COL_UNDO), Cell::Text("permanent"));
    assert_eq!(rows.cell(5, COL_UNDO), Cell::Text("undo"));
    assert_eq!(rows.cell(50, COL_UNDO), Cell::Text("until"));
    let Cell::Mono(ok) = rows.cell(998, COL_SUBJECT) else {
        panic!("not mono")
    };
    assert!(ok.starts_with(r"C:\Users\Someone\AppData\Local\Temp\cache-"));
    // Change 999's path holds a lone surrogate's bytes: its text stops before them.
    let Cell::Mono(broken) = rows.cell(999, COL_SUBJECT) else {
        panic!("not mono")
    };
    let raw = plan
        .strings()
        .resolve_lossy(match plan.changes()[999].kind {
            ChangeKind::FileQuarantine { path, .. } => path,
            _ => unreachable!(),
        });
    let lossy = raw.unwrap();
    assert!(lossy.contains('\u{FFFD}'));
    assert!(lossy.starts_with(broken) && broken.len() < lossy.len());
    assert_eq!(rows.cell(2_000, COL_ACTION), Cell::Empty, "past the end");
    assert_eq!(rows.cell(5, ColumnId(9)), Cell::Empty);

    let native = plans::native_irreversible();
    let rows = PlanRows::new(&native, &labels);
    assert_eq!(rows.cell(0, COL_SIZE), Cell::Empty, "not a file change");
    let via = Reversibility::ReversibleVia {
        inverse: Box::new(ChangeKind::PackageAdd { path: 0u32 }),
    };
    assert_eq!(undo_class(&via), UndoClass::Via);
}
