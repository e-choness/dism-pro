//! TD-0009 A6.5, roadmap 3.3 slice 3.3d: the app around the drawer. Activity's Undo… opens it on
//! the current job's undo; a job it started keeps its target busy until the bridge says the job
//! ended, when the history is read again; switching targets closes a drawer that isn't applying.

#![expect(
    clippy::expect_used,
    reason = "test helpers: a missing effect fails the test"
)]

#[path = "../benches/fixtures/plans.rs"]
mod plans;

use std::{path::PathBuf, sync::Arc};

use dpro_app::{
    app::{App, Effect, Msg, TargetMsg},
    engine::{EngineCommand, EngineEvent, HistoryRow, JobState, SharedPlan, TargetKey, TargetRow},
    prefs::UiState,
    preview::{PreviewEffect, PreviewModel, PreviewMsg, PreviewOrigin, PreviewState},
};
use dpro_core::{
    id::JobId,
    request::OpRequest,
    review::{PlanId, RequestId},
    target::Target,
    units::UnixMillis,
};

const T: TargetKey = TargetKey(0);

fn job(n: u64) -> JobId {
    JobId::from_parts(UnixMillis(1_000 * n), 0)
}

fn row(key: u16, root: &str) -> TargetRow {
    TargetRow {
        key: TargetKey(key),
        target: if key == 0 {
            Target::Online {
                windows_dir: PathBuf::from(r"C:\Windows"),
            }
        } else {
            Target::OfflineInstall {
                root: PathBuf::from(root),
                windows_dir: PathBuf::from("Windows"),
            }
        },
        facts: None,
        readable: true,
    }
}

fn history_row(n: u64, undone_by: Option<u64>) -> HistoryRow {
    HistoryRow {
        job: job(n),
        op: "features.enable".into(),
        created: UnixMillis(1_000 * n),
        applied: 2,
        state: JobState::Completed,
        undone_by: undone_by.map(job),
    }
}

/// The online target active, with `D:\` beside it; its history: job 2, then job 1, undone by 2.
fn app() -> App {
    let mut app = App::new(UiState::default(), false);
    let mut fx = Vec::new();
    app.update(
        Msg::Engine(EngineEvent::Targets {
            rows: vec![row(0, ""), row(1, r"D:\")],
            requested: None,
        }),
        &mut fx,
    );
    app.update(
        Msg::Engine(EngineEvent::History {
            target: T,
            rows: Some(vec![history_row(2, None), history_row(1, Some(2))]),
        }),
        &mut fx,
    );
    app
}

/// The plan request the effects ask for.
fn plan_req(fx: &[Effect]) -> Option<(RequestId, OpRequest)> {
    fx.iter().find_map(|e| match e {
        Effect::Engine(EngineCommand::Plan { req, target, op }) if *target == T => {
            Some((*req, op.clone()))
        }
        _ => None,
    })
}

/// Undo… on the current row; the plan comes and is counted. The plan's id.
fn reviewed(app: &mut App) -> PlanId {
    let mut fx = Vec::new();
    app.update(Msg::HistoryCurrent(0), &mut fx);
    app.update(Msg::UndoCurrent, &mut fx);
    let (req, _) = plan_req(&fx).expect("a plan is asked for");
    let id = PlanId::next();
    let plan = SharedPlan(Arc::new(plans::reversible(3)));
    fx.clear();
    app.update(
        Msg::Engine(EngineEvent::Planned {
            req,
            id,
            plan: plan.clone(),
            made_at: plans::MADE_AT,
        }),
        &mut fx,
    );
    // A plan this small is counted inline; a larger one asks the binary.
    if fx
        .iter()
        .any(|e| matches!(e, Effect::Preview(PreviewEffect::Build { .. })))
    {
        let model = Box::new(PreviewModel::build(&plan.0, plans::MADE_AT));
        app.update(Msg::Preview(PreviewMsg::Built { req, model }), &mut fx);
    }
    assert_eq!(
        app.preview.as_deref().map(|vm| vm.state().clone()),
        Some(PreviewState::Ready)
    );
    id
}

#[test]
fn undo_opens_the_drawer_on_the_current_job_s_undo_only_if_it_can_be() {
    let mut app = app();
    let mut fx = Vec::new();
    app.update(Msg::UndoCurrent, &mut fx);
    assert!(app.preview.is_none(), "no current row");
    app.update(Msg::HistoryCurrent(1), &mut fx);
    app.update(Msg::UndoCurrent, &mut fx);
    assert!(app.preview.is_none(), "job 1 was undone already");

    app.update(Msg::HistoryCurrent(0), &mut fx);
    fx.clear();
    app.update(Msg::UndoCurrent, &mut fx);
    let vm = app.preview.as_deref().expect("open");
    assert_eq!(vm.origin(), PreviewOrigin::Undo { job: job(2) });
    assert_eq!(vm.target(), T);
    assert_eq!(
        plan_req(&fx).map(|p| p.1),
        Some(OpRequest::Undo { job: job(2) })
    );
}

#[test]
fn a_started_job_keeps_its_target_busy_until_it_ends_and_the_history_is_read_again() {
    let mut app = app();
    let id = reviewed(&mut app);
    let mut fx = Vec::new();
    app.update(Msg::Preview(PreviewMsg::Apply), &mut fx);
    assert!(
        fx.iter()
            .any(|e| matches!(e, Effect::Engine(EngineCommand::Apply { plan, .. }) if *plan == id)),
        "{fx:?}"
    );
    app.update(
        Msg::Engine(EngineEvent::Started {
            plan: id,
            job: job(9),
        }),
        &mut fx,
    );
    assert!(
        app.preview.is_none(),
        "the drawer closes once the job started"
    );
    assert_eq!(
        app.running
            .iter()
            .map(|r| (r.target, r.job))
            .collect::<Vec<_>>(),
        [(T, job(9))]
    );
    assert!(!app.running[0].title_key.is_empty(), "named by its op");

    // Opened again while the job runs: Apply says why it's disabled.
    reviewed(&mut app);
    let vm = app.preview.as_deref().expect("open");
    assert!(vm.busy() && !vm.apply_enabled(), "{:?}", vm.state());

    fx.clear();
    app.update(
        Msg::Engine(EngineEvent::JobEnded {
            target: T,
            job: job(9),
            state: JobState::Completed,
        }),
        &mut fx,
    );
    assert_eq!(app.running, []);
    let vm = app.preview.as_deref().expect("open");
    assert!(!vm.busy());
    assert!(
        fx.contains(&Effect::Engine(EngineCommand::Activate(T))),
        "the history is read again: {fx:?}"
    );
    assert!(
        fx.iter()
            .any(|e| matches!(e, Effect::Engine(EngineCommand::Check { .. }))),
        "the drawer checks its plan: {fx:?}"
    );
}

#[test]
fn coming_back_to_the_window_checks_and_switching_targets_closes_the_drawer() {
    let mut app = app();
    reviewed(&mut app);
    let mut fx = Vec::new();
    app.update(Msg::Activated, &mut fx);
    assert_eq!(
        app.preview.as_deref().map(|vm| vm.state().clone()),
        Some(PreviewState::Checking)
    );
    assert!(
        fx.iter()
            .any(|e| matches!(e, Effect::Engine(EngineCommand::Check { target: T, .. }))),
        "{fx:?}"
    );

    app.update(Msg::Target(TargetMsg::Pick(TargetKey(1))), &mut fx);
    assert!(app.preview.is_none(), "a drawer for another target closes");
}
