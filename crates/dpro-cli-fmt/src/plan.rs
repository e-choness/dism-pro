//! Plan preview text: the CLI equivalent of the Preview drawer (TD-0001 §4, TD-0002 §4).

use dpro_core::{
    plan::{ChangeKind, PlanDoc, Reversibility, Subject},
    units::Bytes,
};

use crate::{
    messages::Messages,
    table::{Table, render},
    units::{format_bytes, format_utc},
};

/// Fluent id of what a change does, for the "Action" column ([`ChangeKind::action_key`]).
#[must_use]
pub fn action_id(kind: &ChangeKind<String>) -> &'static str {
    kind.action_key()
}

/// The main object a change acts on, for the "Object" column ([`ChangeKind::subject`]); a
/// registry value shows as `key\value`.
#[must_use]
pub fn subject(kind: &ChangeKind<String>) -> String {
    match kind.subject() {
        Subject::One(s) => s.clone(),
        Subject::KeyValue(key, value) => format!(r"{key}\{value}"),
    }
}

/// Summary line plus a table of every change.
#[must_use]
pub fn render_plan(plan: &PlanDoc, m: &Messages, width: usize) -> String {
    if plan.changes.is_empty() {
        return format!("{}\n", m.text("cli-nothing-to-do"));
    }
    let s = &plan.summary;
    let mut out = m.text(&plan.op.title_key);
    out.push('\n');
    out.push_str(&m.get(
        "cli-plan-summary",
        &[
            ("count", &s.changes),
            ("bytes", &format_bytes(s.unique_bytes, m)),
            ("irreversible", &s.irreversible),
        ],
    ));
    out.push_str("\n\n");

    let mut table = Table::new(&[
        (m.text("col-action"), false),
        (m.text("col-object"), false),
        (m.text("col-size"), true),
        (m.text("col-undo"), false),
    ]);
    for c in &plan.changes {
        let (bytes, _) = c.kind.freed();
        let size = if bytes == Bytes::ZERO {
            String::new()
        } else {
            format_bytes(bytes, m)
        };
        let mut badge = match &c.reversibility {
            Reversibility::Irreversible { .. } => m.text("badge-permanent"),
            Reversibility::ReversibleUntil { until } => {
                m.get("badge-undoable-until", &[("until", &format_utc(*until, m))])
            }
            Reversibility::Reversible | Reversibility::ReversibleVia { .. } => {
                m.text("badge-undoable")
            }
        };
        if c.reboot_required {
            badge.push_str(" · ");
            badge.push_str(&m.text("badge-reboot"));
        }
        table.push(vec![
            m.text(action_id(&c.kind)),
            subject(&c.kind),
            size,
            badge,
        ]);
    }
    out.push_str(&render(&table, width));
    out
}

#[cfg(test)]
mod tests {
    use dpro_core::{
        id::TargetId,
        plan::{Change, OpDescriptor, OsBuild, PLAN_SCHEMA, PlanSummary},
    };

    use super::*;

    fn doc(changes: Vec<Change<String>>, summary: PlanSummary) -> PlanDoc {
        PlanDoc {
            schema: PLAN_SCHEMA.into(),
            target: TargetId([0; 16]),
            os_build: OsBuild {
                major: 10,
                minor: 0,
                build: 26100,
                revision: 0,
            },
            op: OpDescriptor {
                id: "x".into(),
                title_key: "op-features-disable".into(),
                category: "x".into(),
                cancellable: true,
            },
            changes,
            groups: Vec::new(),
            summary,
        }
    }

    #[test]
    fn empty_plan_says_nothing_to_do() {
        assert_eq!(
            render_plan(&doc(vec![], PlanSummary::default()), &Messages::en_us(), 80),
            "Nothing to do.\n"
        );
    }

    #[test]
    fn renders_summary_and_rows() {
        let change = Change {
            kind: ChangeKind::FeatureState {
                name: "SMB1Protocol".into(),
                enable: false,
                source: None,
            },
            reversibility: Reversibility::Irreversible {
                reason: "rev-x".into(),
            },
            reboot_required: true,
        };
        let summary = PlanSummary {
            changes: 1,
            irreversible: 1,
            reboot_required: true,
            ..PlanSummary::default()
        };
        let out = render_plan(&doc(vec![change], summary), &Messages::en_us(), 100);
        assert!(
            out.starts_with("Disable Windows features\nChanges: 1 · Size: 0 B · Permanent: 1\n"),
            "{out}"
        );
        assert!(out.contains("Disable feature"));
        assert!(out.contains("SMB1Protocol"));
        assert!(out.contains("Permanent · Reboot"));
    }

    #[test]
    fn undo_deadlines_are_dates() {
        let change = Change {
            kind: ChangeKind::FileQuarantine {
                path: r"C:\x".into(),
                bytes: Bytes(1),
                unique_bytes: Bytes(1),
            },
            reversibility: Reversibility::ReversibleUntil {
                until: dpro_core::units::UnixMillis(951_868_800_000),
            },
            reboot_required: false,
        };
        let summary = PlanSummary {
            changes: 1,
            ..PlanSummary::default()
        };
        let out = render_plan(&doc(vec![change], summary), &Messages::en_us(), 120);
        assert!(out.contains("Undoable until 2000-03-01 00:00 UTC"), "{out}");
    }
}
