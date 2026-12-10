//! TD-0009 A6.5, A6.9: a plan's optional groups. `begin_group`/`end_group` make ascending,
//! disjoint, non-empty ranges; `plan.v1` carries them only when there are any; `from_doc` refuses
//! groups that overlap, go backwards, are empty or pass the last change.

#![expect(clippy::unwrap_used, reason = "test helpers: any error fails the test")]

use dpro_core::{
    id::TargetId,
    intern::Atom,
    plan::{
        Change, ChangeKind, OpDescriptor, OsBuild, Plan, PlanBuilder, PlanDoc, PlanGroup,
        Reversibility,
    },
    units::Bytes,
};
use proptest::prelude::*;

fn builder() -> PlanBuilder {
    let build = OsBuild {
        major: 10,
        minor: 0,
        build: 26100,
        revision: 1,
    };
    let op = OpDescriptor {
        id: "clean.temp-files".into(),
        title_key: "op-clean-temp".into(),
        category: "clean".into(),
        cancellable: true,
    };
    PlanBuilder::new(TargetId([7; 16]), build, op)
}

fn push_file(b: &mut PlanBuilder, path: &str) {
    let path = b.atom(path).unwrap();
    b.push(Change {
        kind: ChangeKind::FileQuarantine {
            path,
            bytes: Bytes(10),
            unique_bytes: Bytes(10),
        },
        reversibility: Reversibility::Reversible,
        reboot_required: false,
    })
    .unwrap();
}

fn ranges(plan: &Plan) -> Vec<(u32, u32)> {
    plan.groups().iter().map(|g| (g.start, g.len)).collect()
}

/// A plan of `n` changes, with the groups as they're begun and ended: `Some(i)` begins group `i`
/// before change `at`, `None` ends the open one.
fn grouped(n: u32, marks: &[(u32, Option<u32>)]) -> Plan {
    let mut b = builder();
    let titles: Vec<Atom> = (0..4)
        .map(|i| b.atom(&format!("clean-rule-{i}")).unwrap())
        .collect();
    for i in 0..n {
        for &(at, mark) in marks {
            if at == i {
                match mark {
                    Some(t) => b.begin_group(titles[t as usize], None).unwrap(),
                    None => b.end_group(),
                }
            }
        }
        push_file(&mut b, &format!(r"C:\t\{i}.tmp"));
    }
    b.finish()
}

#[test]
fn groups_run_from_begin_to_the_next_begin_or_end() {
    // 0-1 ungrouped, 2-4 in rule 0, 5-6 in rule 1, 7 ungrouped, 8-9 in rule 2 (closed by finish).
    let plan = grouped(10, &[(2, Some(0)), (5, Some(1)), (7, None), (8, Some(2))]);
    assert_eq!(ranges(&plan), [(2, 3), (5, 2), (8, 2)]);
    let titles: Vec<String> = plan
        .groups()
        .iter()
        .map(|g| {
            plan.strings()
                .resolve_lossy(g.title_key)
                .unwrap()
                .into_owned()
        })
        .collect();
    assert_eq!(titles, ["clean-rule-0", "clean-rule-1", "clean-rule-2"]);
}

#[test]
fn an_empty_group_is_dropped() {
    let plan = grouped(3, &[(1, Some(0)), (1, Some(1)), (2, None)]);
    assert_eq!(ranges(&plan), [(1, 1)], "rule 0 held nothing");
    let mut b = builder();
    let t = b.atom("clean-rule-0").unwrap();
    b.begin_group(t, None).unwrap();
    assert!(
        b.finish().groups().is_empty(),
        "a group left open and empty"
    );
}

#[test]
fn a_group_keeps_its_subject() {
    let mut b = builder();
    let t = b.atom("uninstall-leftovers").unwrap();
    let s = b.atom("Fabrikam Updater").unwrap();
    b.begin_group(t, Some(s)).unwrap();
    push_file(&mut b, r"C:\Program Files\Fabrikam\a.dll");
    let plan = b.finish();
    assert_eq!(plan.groups()[0].subject, Some(s));
}

#[test]
fn begin_group_refuses_a_foreign_atom() {
    let mut other = builder();
    for i in 0..5 {
        other.atom(&i.to_string()).unwrap();
    }
    let foreign = other.atom("4").unwrap();
    let mut b = builder();
    assert!(b.begin_group(foreign, None).is_err());
}

#[test]
fn json_carries_groups_only_when_there_are_any() {
    let ungrouped = grouped(3, &[]);
    let json = serde_json::to_string(&ungrouped.to_doc().unwrap()).unwrap();
    assert!(
        !json.contains("groups"),
        "plan.v1 without groups is as before: {json}"
    );

    let plan = grouped(6, &[(1, Some(0)), (4, Some(3))]);
    let doc = plan.to_doc().unwrap();
    let json = serde_json::to_string(&doc).unwrap();
    assert!(
        json.contains(r#""groups":[{"title_key":"clean-rule-0","subject":null,"start":1,"len":3}"#),
        "{json}"
    );
    let back: PlanDoc = serde_json::from_str(&json).unwrap();
    assert_eq!(back, doc);
    let rebuilt = Plan::from_doc(back).unwrap();
    assert_eq!(ranges(&rebuilt), ranges(&plan));
    assert_eq!(rebuilt.to_doc().unwrap(), doc);
}

fn with_groups(n: u32, groups: &[(u32, u32)]) -> PlanDoc {
    let mut doc = grouped(n, &[]).to_doc().unwrap();
    doc.groups = groups
        .iter()
        .map(|&(start, len)| PlanGroup {
            title_key: "clean-rule-0".to_owned(),
            subject: None,
            start,
            len,
        })
        .collect();
    doc
}

#[test]
fn from_doc_refuses_bad_groups() {
    for (bad, why) in [
        (&[(0, 3), (2, 2)][..], "overlapping"),
        (&[(4, 1), (1, 1)], "backwards"),
        (&[(1, 0)], "empty"),
        (&[(4, 3)], "past the end"),
        (&[(u32::MAX, 2)], "overflowing"),
    ] {
        assert!(Plan::from_doc(with_groups(6, bad)).is_err(), "{why}");
    }
    assert!(Plan::from_doc(with_groups(6, &[(0, 3), (3, 3)])).is_ok());
}

proptest! {
    /// `from_doc` accepts exactly the groups that are ascending, disjoint, non-empty and within
    /// the plan, and never panics on any.
    #[test]
    fn from_doc_accepts_exactly_valid_groups(
        n in 0u32..20,
        groups in prop::collection::vec((0u32..24, 0u32..6), 0..5),
    ) {
        let mut next = 0u64;
        let valid = groups.iter().all(|&(start, len)| {
            let (s, l) = (u64::from(start), u64::from(len));
            let ok = l > 0 && s >= next && s + l <= u64::from(n);
            next = s + l;
            ok
        });
        prop_assert_eq!(Plan::from_doc(with_groups(n, &groups)).is_ok(), valid);
    }
}
