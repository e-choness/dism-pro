//! TD-0009 A6.5, A6.9: the facade's apply. An unknown plan, a weak approval, a wrong typed count,
//! a tripped token and a drifted target are each refused with the journal folder untouched;
//! `started` comes only after `Begin` is durable; a cancel after it ends the job as cancelled;
//! the store keeps 4 plans; discard forgets one; undo goes through `OpRequest::Undo`.

#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "test helpers: any error fails the test"
)]

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use dpro_core::{
    OsError,
    cancel::CancelToken,
    id::{JobId, TargetId},
    plan::{
        Change, ChangeKind, Confirmation, OpDescriptor, OsBuild, Plan, PlanBuilder, Reversibility,
    },
};
use dpro_engine::{
    basis::Drift,
    facade::{Approval, Approver, Facade, FacadeTarget, PLANS_KEPT, PlanFailure, Refusal},
    job::{Applied, Backend},
    journal::{self, JobStatus},
    ops::Probed,
    paths,
    registry::{FakeRegistry, Hive, Value},
    request::OpRequest,
    undo::{self, UndoError},
};

const CURRENT_VERSION: &str = r"Microsoft\Windows NT\CurrentVersion";
const TARGET: TargetId = TargetId([3; 16]);
const BUILD: OsBuild = OsBuild {
    major: 10,
    minor: 0,
    build: 26100,
    revision: 1,
};

fn registry(build: &str) -> FakeRegistry {
    FakeRegistry::default()
        .with_value(
            Hive::Software,
            CURRENT_VERSION,
            "CurrentBuildNumber",
            Value::Str(build.into()),
        )
        .with_value(Hive::Software, CURRENT_VERSION, "UBR", Value::Dword(1))
}

/// A target in a scratch folder whose plans disable `n` features, `permanent` of them for good.
struct Fake {
    reg: Option<FakeRegistry>,
    windows: PathBuf,
    volume: PathBuf,
    permanent: u32,
    applied: Vec<String>,
}

impl Fake {
    fn new(name: &str) -> Self {
        let volume =
            std::env::temp_dir().join(format!("dpro-facade-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&volume); // ignore: a leftover from an earlier run, or nothing
        let windows = volume.join("Windows");
        fs::create_dir_all(&windows).unwrap();
        Self {
            reg: Some(registry("26100")),
            windows,
            volume,
            permanent: 0,
            applied: Vec::new(),
        }
    }

    fn journal_files(&self) -> usize {
        fs::read_dir(paths::journal_dir(&self.volume)).map_or(0, Iterator::count)
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.volume); // ignore: best-effort cleanup
    }
}

fn feature_plan(n: u32, permanent: u32) -> Plan {
    let op = OpDescriptor {
        id: "features.disable".into(),
        title_key: "op-features-disable".into(),
        category: "features".into(),
        cancellable: true,
    };
    let mut b = PlanBuilder::new(TARGET, BUILD, op);
    let reason = b.atom("rev-native").unwrap();
    for i in 0..n {
        let name = b.atom(&format!("Feature{i}")).unwrap();
        let kind = ChangeKind::FeatureState {
            name,
            enable: false,
            source: None,
        };
        let reversibility = if i < permanent {
            Reversibility::Irreversible { reason }
        } else {
            Reversibility::ReversibleVia {
                inverse: Box::new(ChangeKind::FeatureState {
                    name,
                    enable: true,
                    source: None,
                }),
            }
        };
        b.push(Change {
            kind,
            reversibility,
            reboot_required: false,
        })
        .unwrap();
    }
    b.finish()
}

struct Recording<'a>(&'a mut Vec<String>);

impl Backend for Recording<'_> {
    fn capture_inverse(
        &mut self,
        _change: &Change<String>,
    ) -> Result<Option<ChangeKind<String>>, OsError> {
        Ok(None)
    }

    fn apply(&mut self, change: &Change<String>) -> Result<Applied, OsError> {
        self.0.push(format!("{:?}", change.kind));
        Ok(Applied::Done)
    }
}

impl FacadeTarget for Fake {
    type Registry = FakeRegistry;
    type Backend<'a> = Recording<'a>;

    fn plan(&mut self, op: &OpRequest, _cancel: &CancelToken) -> Result<Plan, PlanFailure> {
        match op {
            OpRequest::Features { names, .. } => Ok(feature_plan(
                u32::try_from(names.len()).unwrap(),
                self.permanent,
            )),
            OpRequest::Undo { job } => {
                let file = paths::journal_file(&self.volume, *job);
                let build = self
                    .reg
                    .as_ref()
                    .and_then(dpro_engine::identity::os_build)
                    .unwrap();
                undo::undo_plan(&self.volume, (TARGET, build), &file, |_, _| {
                    Ok::<_, io::Error>(Probed::default())
                })
                .map(|(plan, _)| plan)
                .map_err(|e| match e {
                    UndoError::Refused { why, .. } => PlanFailure::Undo(why),
                    other => panic!("{other}"),
                })
            }
            other => panic!("not faked: {other:?}"),
        }
    }

    fn registry(&self) -> Option<FakeRegistry> {
        self.reg.clone()
    }

    fn windows_dir(&self) -> &Path {
        &self.windows
    }

    fn volume_root(&self) -> &Path {
        &self.volume
    }

    fn secure_state_dir(&self) -> io::Result<()> {
        fs::create_dir_all(paths::state_dir(&self.volume))
    }

    fn backend(&mut self, _job: JobId) -> Recording<'_> {
        Recording(&mut self.applied)
    }
}

fn features(n: usize) -> OpRequest {
    OpRequest::Features {
        names: (0..n).map(|i| format!("Feature{i}")).collect(),
        enable: false,
    }
}

const fn approval(confirmation: Confirmation, typed: Option<u64>) -> Approval {
    Approval {
        confirmation,
        typed,
        by: Approver::User,
    }
}

const CLICK: Approval = approval(Confirmation::Click, None);

#[test]
fn each_refusal_leaves_the_journal_folder_untouched() {
    let mut f = Facade::new(Fake::new("refusals"));
    f.target_mut().permanent = 1;
    let token = CancelToken::new();
    let (id, plan) = f.plan(features(60), &token).unwrap();
    assert_eq!(plan.required_confirmation(), Confirmation::TypedCount);
    let never = |_: JobId| panic!("started");
    let unknown = unknown_id();
    assert!(!f.holds(unknown));

    let refusals = [
        f.apply(unknown, CLICK, &token, never),
        f.apply(id, CLICK, &token, never),
        f.apply(id, approval(Confirmation::Hold, None), &token, never),
        f.apply(
            id,
            approval(Confirmation::TypedCount, Some(59)),
            &token,
            never,
        ),
        f.apply(id, approval(Confirmation::TypedCount, None), &token, never),
    ];
    assert!(matches!(refusals[0], Err(Refusal::UnknownPlan)));
    for r in &refusals[1..] {
        assert!(
            matches!(
                r,
                Err(Refusal::Approval {
                    needed: Confirmation::TypedCount
                })
            ),
            "{r:?}"
        );
    }
    let typed = approval(Confirmation::TypedCount, Some(60));
    let cancelled = CancelToken::new();
    cancelled.cancel();
    assert!(matches!(
        f.apply(id, typed, &cancelled, never),
        Err(Refusal::Cancelled)
    ));
    f.target_mut().reg = Some(registry("26200"));
    assert!(matches!(
        f.apply(id, typed, &token, never),
        Err(Refusal::Stale(Drift::OsBuild { .. }))
    ));
    f.target_mut().reg = None;
    assert!(matches!(
        f.apply(id, typed, &token, never),
        Err(Refusal::Stale(Drift::TargetGone))
    ));
    assert!(
        !paths::state_dir(f.target().volume_root()).exists(),
        "nothing written"
    );
    assert_eq!(f.target().applied, Vec::<String>::new());
    assert!(
        f.holds(id),
        "a refused plan stays, for Review again or Apply again"
    );
}

/// A plan id another facade stored.
fn unknown_id() -> dpro_engine::facade::PlanId {
    let mut other = Facade::new(Fake::new("other"));
    other.plan(features(1), &CancelToken::new()).unwrap().0
}

#[test]
fn started_comes_after_begin_is_durable_and_the_plan_leaves_the_store() {
    let mut f = Facade::new(Fake::new("started"));
    let token = CancelToken::new();
    let (id, _) = f.plan(features(3), &token).unwrap();
    let volume = f.target().volume_root().to_path_buf();
    let mut seen = None;
    let started = f
        .apply(id, CLICK, &token, |job| {
            let bytes = fs::read(paths::journal_file(&volume, job)).unwrap();
            let rec = journal::read(&bytes).unwrap();
            assert_eq!(rec.begin.job, job);
            assert_eq!(rec.begin.op, "features.disable");
            assert!(rec.records.is_empty(), "nothing applied before started");
            seen = Some(job);
        })
        .unwrap();
    assert_eq!(seen, Some(started.job));
    let summary = started.result.unwrap();
    assert_eq!(summary.status, JobStatus::Completed);
    assert_eq!(summary.applied, 3);
    assert_eq!(f.target().applied.len(), 3);
    assert_eq!(f.target().journal_files(), 1);
    assert!(!f.holds(id));
    assert!(matches!(
        f.apply(id, CLICK, &token, |_| panic!("again")),
        Err(Refusal::UnknownPlan)
    ));
}

#[test]
fn a_cancel_after_begin_ends_the_job_cancelled() {
    let mut f = Facade::new(Fake::new("cancel"));
    let token = CancelToken::new();
    let (id, _) = f.plan(features(5), &token).unwrap();
    let started = f.apply(id, CLICK, &token, |_| token.cancel()).unwrap();
    let summary = started.result.unwrap();
    assert_eq!(summary.status, JobStatus::Cancelled);
    assert!(summary.applied < 5, "{summary:?}");
}

#[test]
fn another_job_on_the_target_makes_a_plan_stale() {
    let mut f = Facade::new(Fake::new("other-job"));
    let token = CancelToken::new();
    let (first, _) = f.plan(features(1), &token).unwrap();
    let (second, _) = f.plan(features(2), &token).unwrap();
    assert!(f.check(second).is_ok());
    f.apply(first, CLICK, &token, |_| {}).unwrap();
    // Linux stamps times from a coarse clock; the job's file can land in the plan's tick.
    std::thread::sleep(std::time::Duration::from_millis(50));
    let (third, _) = f.plan(features(1), &token).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(50));
    f.apply(third, CLICK, &token, |_| {}).unwrap();
    assert!(matches!(
        f.check(second),
        Err(Refusal::Stale(Drift::OtherJob))
    ));
    assert!(matches!(
        f.apply(second, CLICK, &token, |_| panic!("stale")),
        Err(Refusal::Stale(Drift::OtherJob))
    ));
}

#[test]
fn the_store_keeps_the_last_plans_and_discard_forgets_one() {
    let mut f = Facade::new(Fake::new("store"));
    let token = CancelToken::new();
    let ids: Vec<_> = (0..=PLANS_KEPT)
        .map(|_| f.plan(features(1), &token).unwrap().0)
        .collect();
    assert!(!f.holds(ids[0]), "the oldest went first");
    assert!(ids[1..].iter().all(|&id| f.holds(id)));
    f.discard(ids[2]);
    assert!(!f.holds(ids[2]));
    assert!(matches!(f.check(ids[2]), Err(Refusal::UnknownPlan)));
    let cancelled = CancelToken::new();
    cancelled.cancel();
    assert!(matches!(
        f.plan(features(1), &cancelled),
        Err(PlanFailure::Cancelled)
    ));
}

#[test]
fn undo_is_a_plan_like_any_other() {
    let mut f = Facade::new(Fake::new("undo"));
    let token = CancelToken::new();
    let (id, _) = f.plan(features(2), &token).unwrap();
    let job = f.apply(id, CLICK, &token, |_| {}).unwrap().job;

    let (undo, plan) = f.plan(OpRequest::Undo { job }, &token).unwrap();
    assert_eq!(plan.summary().changes, 2);
    assert!(
        plan.changes()
            .iter()
            .all(|c| matches!(c.kind, ChangeKind::FeatureState { enable: true, .. }))
    );
    let undid = f.apply(undo, CLICK, &token, |_| {}).unwrap().job;
    let bytes = fs::read(paths::journal_file(f.target().volume_root(), undid)).unwrap();
    assert_eq!(journal::read(&bytes).unwrap().begin.undoes, Some(job));

    let again = f.plan(OpRequest::Undo { job }, &token);
    assert!(
        matches!(again, Err(PlanFailure::Undo(undo::UndoRefusal::AlreadyUndone { by })) if by == undid),
        "{again:?}"
    );
    f.target_mut().reg = Some(registry("26200"));
    let moved = f.plan(OpRequest::Undo { job: undid }, &token);
    assert!(
        matches!(
            moved,
            Err(PlanFailure::Undo(undo::UndoRefusal::OtherBuild { .. }))
        ),
        "{moved:?}"
    );
}
