//! The Preview drawer's text (TD-0009 A6.4): [`PreviewVm`]'s state in the catalog's words
//! (`i18n/en-US/preview.ftl`), for `dpro-ui`'s [`views::preview`](dpro_ui::views::preview).

use dpro_app::{
    engine::{ApplyRefusal, PlanError, UndoReason},
    preview::{
        ActionLabels, GroupTitle, PreviewError, PreviewState, PreviewVm,
        model::{GroupRow, Totals},
    },
};
use dpro_cli_fmt::{
    messages::Messages,
    units::{format_bytes, format_utc},
};
use dpro_core::{
    plan::{ACTION_KEYS, Confirmation},
    request::OpRequest,
    review::Drift,
    units::UnixMillis,
};
use dpro_ui::{
    composite::BadgeTone,
    views::preview::{ErrorText, GroupText, PreviewText, WarningText},
};

/// A day, in milliseconds.
const DAY_MS: u64 = 86_400_000;
/// Command Prompt's longest command line, in characters.
const CMD_MAX: usize = 8_191;
/// The longest command line Windows takes (`CreateProcess`), in characters.
const WINDOWS_MAX: usize = 32_767;

/// What the drawer's text needs besides the view-model: the target as the pill names it, and
/// for an undo, the undone job's title.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Context<'a> {
    /// "This PC", "Offline install (D:\Windows)": `preview-target`'s `$target`.
    pub(crate) target: &'a str,
    /// The target isn't the running Windows: `preview-warn-offline`.
    pub(crate) offline: bool,
    /// The undone job's op title, for `preview-title-undo`.
    pub(crate) undo_op: Option<&'a str>,
    /// The title of the job running on the target, for `ui-busy-target`.
    pub(crate) busy_job: &'a str,
}

/// All changes' action and undo labels, resolved once per locale.
pub(crate) fn labels(m: &Messages) -> ActionLabels {
    ActionLabels {
        actions: ACTION_KEYS.map(|k| m.text(k).into_boxed_str()),
        undo: [
            "badge-undoable",
            "preview-undo-until",
            "preview-undo-via",
            "badge-permanent",
        ]
        .map(|id| m.text(id).into_boxed_str()),
    }
}

/// The drawer's text for `vm`'s state. The labels are kept: they're the locale's.
pub(crate) fn text(m: &Messages, vm: &PreviewVm, cx: Context<'_>, t: &mut PreviewText) {
    let labels = std::mem::take(&mut t.labels);
    *t = PreviewText {
        labels: if labels.actions[0].is_empty() {
            self::labels(m)
        } else {
            labels
        },
        ..frame(m, vm, cx)
    };
    t.status = status(m, vm);
    t.error = error(m, vm, cx);
    let (Some(plan), Some(model)) = (vm.plan(), vm.model()) else {
        return;
    };
    let totals = &model.totals;
    let n = totals.changes;
    t.tabs[1] = m.get("preview-tab-changes", &[("count", &n)]);
    figure(m, totals, t);
    badges(m, totals, plan.made_at, t);
    t.planned_at = m.get(
        "preview-planned-at",
        &[("time", &format_utc(plan.made_at, m))],
    );
    t.description = format!(
        "{} {}",
        m.get(
            "preview-announce-ready",
            &[
                ("total", &t.figure),
                ("count", &n),
                ("permanent", &totals.permanent)
            ],
        ),
        t.target
    );
    let strings = plan.plan.0.strings();
    for g in &model.groups {
        let name = match g.title {
            GroupTitle::Named { key, .. } => strings
                .resolve_lossy(key)
                .ok()
                .map(|id| m.text(&id))
                .unwrap_or_default(),
            GroupTitle::Action(key) => m.text(key),
        };
        t.groups.push(group(m, g, name));
    }
    warnings(m, vm, cx, t);
    if vm.confirm().typing() {
        let id = if totals.permanent > 0 {
            "preview-confirm-label-permanent"
        } else {
            "preview-confirm-label"
        };
        t.confirm_label = m.get(id, &[("count", &n), ("permanent", &totals.permanent)]);
        t.apply = m.get("preview-confirm-apply", &[("count", &n)]);
    }
    if vm.changes().is_some_and(|c| c.view().is_empty()) && !vm.filter().is_empty() {
        t.filter_none = m.get("preview-filter-none", &[("filter", &vm.filter())]);
    }
    if let Some(cli) = vm.cli() {
        t.cli_label = m.text("preview-cli-label");
        t.cli_copy = m.text("ui-code-copy");
        if cli.shell_only {
            t.cli_shell = m.text("preview-cli-shell");
        }
        if cli.len > WINDOWS_MAX {
            t.cli_note = m.get("preview-cli-too-long", &[("max", &WINDOWS_MAX)]);
        } else if cli.len > CMD_MAX {
            t.cli_note = m.get("preview-cli-long", &[("max", &CMD_MAX)]);
        }
    }
}

/// What every state shows: the title, the target, the tabs and headers, the footer's words.
fn frame(m: &Messages, vm: &PreviewVm, cx: Context<'_>) -> PreviewText {
    let title = cx.undo_op.map_or_else(
        || m.text("preview-title"),
        |op| m.get("preview-title-undo", &[("op", &op)]),
    );
    let level = vm.confirm().level();
    PreviewText {
        title,
        target: m.get("preview-target", &[("target", &cx.target)]),
        tabs: [m.text("preview-tab-summary"), String::new()],
        columns: ["preview-col-group", "preview-col-size", "preview-col-undo"].map(|id| m.text(id)),
        change_columns: [
            "preview-col-action",
            "preview-col-object",
            "preview-col-size",
            "preview-col-undo",
        ]
        .map(|id| m.text(id)),
        filter: m.text("preview-filter"),
        sort_status: ["preview-sorted-ascending", "preview-sorted-descending"].map(|id| m.text(id)),
        close: m.text("ui-drawer-close"),
        cancel: m.text("ui-drawer-cancel"),
        region: m.text("a11y-landmark-region"),
        apply: match level {
            Confirmation::Click => m.text("preview-apply"),
            Confirmation::Hold if !vm.confirm().typing() => m.text("preview-apply-hold"),
            _ => String::new(),
        },
        hold_tip: m.text("preview-apply-hold-tip"),
        type_instead: m.text("preview-confirm-typing"),
        busy: if vm.busy() {
            m.get("ui-busy-target", &[("job", &cx.busy_job)])
        } else {
            String::new()
        },
        ..PreviewText::default()
    }
}

/// The status line for the states that have one.
fn status(m: &Messages, vm: &PreviewVm) -> String {
    match vm.state() {
        PreviewState::Planning => m.text("preview-planning"),
        PreviewState::Building => {
            let n = vm.plan().map_or(0, |p| p.plan.0.changes().len());
            m.get("preview-building", &[("count", &n)])
        }
        PreviewState::Checking => m.text("preview-checking"),
        PreviewState::Applying => m.text("preview-starting"),
        PreviewState::Empty => m.text("preview-empty"),
        _ => String::new(),
    }
}

/// The large figure and its caption: the size freed and the items, or the count alone.
fn figure(m: &Messages, totals: &Totals, t: &mut PreviewText) {
    let n = totals.changes;
    if totals.unique_bytes.0 > 0 {
        let bytes = format_bytes(totals.unique_bytes, m);
        t.figure = m.get("preview-total-free", &[("bytes", &bytes)]);
        t.caption = m.get("preview-total-items", &[("count", &n)]);
    } else {
        t.figure = m.get("preview-total-changes", &[("count", &n)]);
    }
}

/// Undoable, permanent, restart: the header's badges.
fn badges(m: &Messages, totals: &Totals, made_at: UnixMillis, t: &mut PreviewText) {
    if totals.undoable > 0 {
        let what = if totals.unique_bytes.0 > 0 {
            format_bytes(totals.undoable_unique, m)
        } else {
            totals.undoable.to_string()
        };
        let text = match totals.earliest {
            Some(until) if totals.expiring > 0 => {
                let days = until.0.saturating_sub(made_at.0) / DAY_MS;
                m.get(
                    "preview-badge-undoable-days",
                    &[("what", &what), ("days", &days)],
                )
            }
            _ => m.get("preview-badge-undoable", &[("what", &what)]),
        };
        t.badges.push((text, BadgeTone::Undoable, String::new()));
    }
    if totals.permanent > 0 {
        let id = if totals.permanent == totals.changes {
            "preview-badge-all-permanent"
        } else {
            "preview-badge-permanent"
        };
        t.badges
            .push((m.text(id), BadgeTone::Permanent, String::new()));
    }
    t.badges.push(if totals.restart > 0 {
        (
            m.text("preview-badge-restart"),
            BadgeTone::Caution,
            String::new(),
        )
    } else {
        (
            m.text("preview-badge-no-restart"),
            BadgeTone::Neutral,
            String::new(),
        )
    });
}

/// A Summary row.
fn group(m: &Messages, g: &GroupRow, name: String) -> GroupText {
    let detail = g.action.map_or_else(
        || m.get("preview-group-mixed", &[("count", &g.changes)]),
        |a| {
            let action = m.text(a);
            m.get(
                "preview-group-detail",
                &[("action", &action), ("count", &g.changes)],
            )
        },
    );
    let mut undo = match g.permanent {
        0 => m.text("badge-undoable"),
        p if p == g.changes => m.text("badge-permanent"),
        p => m.get("preview-rev-some-permanent", &[("count", &p)]),
    };
    if g.restart > 0 {
        undo.push_str(" · ");
        undo.push_str(&m.text("preview-restart"));
    }
    GroupText {
        name,
        detail,
        size: if g.unique_bytes.0 > 0 {
            format_bytes(g.unique_bytes, m)
        } else {
            String::new()
        },
        undo,
        tone: if g.permanent == 0 {
            BadgeTone::Undoable
        } else {
            BadgeTone::Permanent
        },
    }
}

/// The warnings, in A6.4's order, each only when it applies.
fn warnings(m: &Messages, vm: &PreviewVm, cx: Context<'_>, t: &mut PreviewText) {
    let (Some(plan), Some(model)) = (vm.plan(), vm.model()) else {
        return;
    };
    let totals = &model.totals;
    if totals.permanent > 0 {
        let strings = plan.plan.0.strings();
        let mut text = String::new();
        for &(reason, _) in model.shown_reasons() {
            let id = strings.resolve_lossy(reason).unwrap_or_default();
            let mut line = m.text(&id);
            if id.is_empty() || line == *id {
                line = m.text("preview-reason-unknown");
            }
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&line);
        }
        let more = model.more_reasons();
        if more > 0 {
            text.push('\n');
            text.push_str(&m.get("preview-warn-more-reasons", &[("count", &more)]));
        }
        t.warnings.push(WarningText {
            title: m.get("preview-warn-permanent", &[("count", &totals.permanent)]),
            text,
        });
    }
    if cx.offline {
        t.warnings.push(WarningText {
            title: m.get("preview-warn-offline", &[("target", &cx.target)]),
            text: String::new(),
        });
    }
    if totals.restart > 0 {
        t.warnings.push(WarningText {
            title: m.get("preview-warn-restart", &[("count", &totals.restart)]),
            text: String::new(),
        });
    }
    if vm.hidden() > 0 {
        t.warnings.push(WarningText {
            title: m.get("preview-warn-hidden", &[("count", &vm.hidden())]),
            text: String::new(),
        });
    }
    if !plan.plan.0.op.cancellable {
        t.warnings.push(WarningText {
            title: m.text("preview-warn-no-stop"),
            text: String::new(),
        });
    }
}

/// What the announcement `id` the drawer asked for says, and whether it's spoken over other
/// speech: `preview-started` names `op`, the plan's title (the drawer may be closed by then);
/// a refusal or a stale plan is assertive (A6.4).
pub(crate) fn announcement(m: &Messages, id: &str, op: &str) -> (String, bool) {
    match id {
        "preview-started" => (m.get(id, &[("op", &op)]), false),
        "preview-announce-ready" | "preview-cli-copied" => (m.text(id), false),
        _ => (m.text(id), true),
    }
}

/// The plan's title, as `preview-started` names it.
pub(crate) fn op_title(m: &Messages, vm: &PreviewVm) -> Option<String> {
    vm.plan().map(|p| m.text(&p.plan.0.op.title_key))
}

/// A3's inline panel: a stale plan, a refusal or a planning error.
fn error(m: &Messages, vm: &PreviewVm, cx: Context<'_>) -> Option<ErrorText> {
    let (title, message, action) = match vm.state() {
        PreviewState::Stale(drift) => (
            "preview-stale-title",
            drift_text(m, drift, cx),
            "preview-review-again",
        ),
        PreviewState::Failed(PreviewError::Apply(why)) => (
            "preview-error-apply",
            refusal_text(m, why, cx),
            "preview-review-again",
        ),
        PreviewState::Failed(PreviewError::Plan(why)) => (
            "preview-error-plan",
            plan_error_text(m, vm, why, cx),
            "ui-error-retry",
        ),
        _ => return None,
    };
    Some(ErrorText {
        title: m.text(title),
        message,
        action: m.text(action),
    })
}

fn drift_text(m: &Messages, drift: &Drift, cx: Context<'_>) -> String {
    match drift {
        Drift::OsBuild { then, now } => m.get(
            "preview-stale-build",
            &[("then", &then.build), ("now", &now.build)],
        ),
        Drift::Servicing => m.text("preview-stale-servicing"),
        Drift::OtherJob => m.text("preview-stale-other-job"),
        Drift::Files { changed } => m.get("preview-stale-files", &[("count", changed)]),
        Drift::TargetGone => m.get("preview-stale-gone", &[("target", &cx.target)]),
    }
}

fn refusal_text(m: &Messages, why: &ApplyRefusal, cx: Context<'_>) -> String {
    match why {
        ApplyRefusal::Stale(drift) => drift_text(m, drift, cx),
        ApplyRefusal::Cancelled => m.text("preview-not-started"),
        ApplyRefusal::Approval => m.text("preview-error-approval"),
        ApplyRefusal::Journal => m.get("preview-error-journal", &[("volume", &cx.target)]),
        ApplyRefusal::TargetGone | ApplyRefusal::UnknownPlan => {
            m.get("preview-stale-gone", &[("target", &cx.target)])
        }
        ApplyRefusal::Busy => m.get("ui-busy-target", &[("job", &cx.busy_job)]),
    }
}

fn plan_error_text(m: &Messages, vm: &PreviewVm, why: &PlanError, cx: Context<'_>) -> String {
    match why {
        PlanError::Unknown { name, .. } => m.get(
            "preview-error-unknown",
            &[("name", name), ("target", &cx.target)],
        ),
        PlanError::Refused(text) => text.to_string(),
        PlanError::Undo(reason) => {
            let job = match vm.request() {
                OpRequest::Undo { job } => job.to_string(),
                _ => String::new(),
            };
            undo_text(m, *reason, &job)
        }
        PlanError::OfflineOnly | PlanError::Os(_) => m.text("preview-error-internal"),
        PlanError::TargetGone => m.get("preview-stale-gone", &[("target", &cx.target)]),
        PlanError::Busy => m.get("ui-busy-target", &[("job", &cx.busy_job)]),
    }
}

/// An undo the journal refuses, in the CLI's `journal-*` words (A6 open question 11).
fn undo_text(m: &Messages, reason: UndoReason, job: &str) -> String {
    match reason {
        UndoReason::OtherTarget => m.get("journal-other-target", &[("job", &job)]),
        UndoReason::OtherBuild { then, now } => m.get(
            "journal-other-build",
            &[("job", &job), ("then", &then), ("now", &now)],
        ),
        UndoReason::AlreadyUndone { by } => m.get(
            "journal-already-undone",
            &[("job", &job), ("by", &by.to_string())],
        ),
        UndoReason::NothingToUndo | UndoReason::Unreadable => {
            m.get("journal-nothing-to-undo", &[("job", &job)])
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use dpro_app::{
        engine::{EngineEvent, SharedPlan, TargetKey},
        preview::{Open, PreviewEffect, PreviewModel, PreviewMsg, PreviewOrigin, PreviewTab},
    };
    use dpro_core::{
        review::{Drift, PlanId},
        target::Target,
    };

    use super::*;
    use crate::{plans, shell::catalog};

    /// A drawer on `plan`, planned and counted.
    fn ready(plan: dpro_core::plan::Plan) -> PreviewVm {
        let mut fx = Vec::new();
        let mut vm = PreviewVm::open(
            Open {
                origin: PreviewOrigin::Page,
                target: TargetKey(1),
                spec: Target::Online {
                    windows_dir: r"C:\Windows".into(),
                },
                op: OpRequest::Purge,
                hidden: 2,
            },
            &mut fx,
        );
        let plan = SharedPlan(Arc::new(plan));
        vm.engine(
            EngineEvent::Planned {
                req: vm.req(),
                id: PlanId::next(),
                plan: plan.clone(),
                made_at: plans::MADE_AT,
            },
            &mut fx,
        );
        let model = Box::new(PreviewModel::build(&plan.0, plans::MADE_AT));
        vm.update(
            PreviewMsg::Built {
                req: vm.req(),
                model,
            },
            &mut fx,
        );
        vm
    }

    /// Every string the drawer shows, for the catalog check.
    fn strings(t: &PreviewText) -> Vec<String> {
        let mut all = vec![
            t.title.clone(),
            t.target.clone(),
            t.figure.clone(),
            t.caption.clone(),
            t.planned_at.clone(),
            t.description.clone(),
            t.filter.clone(),
            t.status.clone(),
            t.close.clone(),
            t.cancel.clone(),
            t.region.clone(),
            t.apply.clone(),
            t.hold_tip.clone(),
            t.type_instead.clone(),
            t.confirm_label.clone(),
        ];
        all.extend(t.tabs.iter().cloned());
        all.extend(t.columns.iter().cloned());
        all.extend(t.change_columns.iter().cloned());
        all.extend(t.sort_status.iter().cloned());
        all.extend(t.labels.actions.iter().map(ToString::to_string));
        all.extend(t.labels.undo.iter().map(ToString::to_string));
        all.extend(t.badges.iter().map(|b| b.0.clone()));
        for g in &t.groups {
            all.extend([
                g.name.clone(),
                g.detail.clone(),
                g.size.clone(),
                g.undo.clone(),
            ]);
        }
        for w in &t.warnings {
            all.extend([w.title.clone(), w.text.clone()]);
        }
        if let Some(e) = &t.error {
            all.extend([e.title.clone(), e.message.clone(), e.action.clone()]);
        }
        all
    }

    /// A missing ID shows as itself: none may.
    fn assert_resolved(t: &PreviewText) {
        for s in strings(t) {
            for prefix in ["preview-", "change-", "badge-", "ui-", "a11y-", "journal-"] {
                assert!(!s.contains(prefix), "{s:?} is an ID the catalog lacks");
            }
        }
    }

    const CX: Context<'static> = Context {
        target: "This PC (C:\\Windows)",
        offline: true,
        undo_op: None,
        busy_job: "",
    };

    #[test]
    fn a_counted_plan_reads_in_the_catalog_s_words() {
        let m = catalog();
        let vm = ready(plans::grouped(50));
        let mut t = PreviewText::default();
        text(&m, &vm, CX, &mut t);
        assert_resolved(&t);
        assert_eq!(t.title, "Review changes");
        assert_eq!(t.target, "Target: This PC (C:\\Windows)");
        assert!(t.figure.ends_with(" to free"), "{}", t.figure);
        assert_eq!(t.caption, "50 items");
        assert_eq!(t.tabs[1], "All changes (50)");
        assert_eq!(t.apply, "Hold to apply");
        assert_eq!(t.groups.len(), 7);
        assert!(t.description.starts_with(&t.figure));
        assert!(t.description.ends_with(&t.target));
        let titles: Vec<&str> = t.warnings.iter().map(|w| w.title.as_str()).collect();
        assert!(
            titles[0].ends_with("of these changes can't be undone"),
            "{titles:?}"
        );
        assert!(
            titles
                .iter()
                .any(|w| w.starts_with("These changes apply to"))
        );
        assert!(
            titles
                .iter()
                .any(|w| w.starts_with("2 of these were checked"))
        );
    }

    #[test]
    fn typing_stale_and_all_changes_read_in_the_catalog_s_words() {
        let m = catalog();
        let mut vm = ready(plans::grouped(100_000));
        let mut fx: Vec<PreviewEffect> = Vec::new();
        vm.update(PreviewMsg::Tab(PreviewTab::Changes), &mut fx);
        let mut t = PreviewText::default();
        text(&m, &vm, CX, &mut t);
        assert_resolved(&t);
        let permanent = vm.model().map_or(0, |m| m.totals.permanent);
        assert_eq!(
            t.confirm_label,
            format!("{permanent} of 100000 changes are permanent. Type 100000 to apply them all.")
        );
        assert_eq!(t.apply, "Apply 100000 changes");
        assert_eq!(t.labels.actions[0].as_ref(), m.text(ACTION_KEYS[0]));

        vm.update(PreviewMsg::AppActivated, &mut fx);
        vm.engine(
            EngineEvent::Checked {
                plan: vm.plan().map_or_else(PlanId::next, |p| p.id),
                drift: Some(Drift::OtherJob),
            },
            &mut fx,
        );
        text(&m, &vm, CX, &mut t);
        assert_resolved(&t);
        let e = t.error.as_ref().expect("stale");
        assert_eq!(e.title, "Things changed since you reviewed this");
        assert_eq!(e.message, "Another job changed this installation.");
        assert_eq!(e.action, "Review again");
    }

    #[test]
    fn announcements_name_the_op_and_refusals_are_assertive() {
        let m = catalog();
        let (said, important) = announcement(&m, "preview-started", "Clean up");
        assert_eq!(said, "Applying “Clean up”. Its progress is in Activity.");
        assert!(!important);
        assert_eq!(
            announcement(&m, "preview-not-started", ""),
            ("Not started.".into(), true)
        );
        assert_eq!(
            announcement(&m, "ui-copy-failed", "").0,
            m.text("ui-copy-failed")
        );
    }
}
