//! TD-0009 A6.9: the drawer's state machine (A6.4) and the typed confirmation.

#![expect(clippy::unwrap_used, reason = "test helpers: any error fails the test")]

#[path = "../benches/fixtures/plans.rs"]
mod plans;

use std::sync::Arc;

use dpro_app::{
    engine::{
        ApplyRefusal, EngineCommand as C, EngineEvent as E, PlanError, SharedPlan, TargetKey,
    },
    preview::{
        ConfirmUi, Open, PreviewEffect as Fx, PreviewError, PreviewModel, PreviewMsg as M,
        PreviewOrigin, PreviewState as S, PreviewTab, PreviewVm, confirm::TYPED_MAX,
        model::INLINE_MAX,
    },
};
use dpro_core::{
    id::JobId,
    plan::{Confirmation, Plan},
    request::OpRequest,
    review::{Approval, Approver, Drift, PlanId, RequestId},
    target::Target,
    units::UnixMillis,
};

const T: TargetKey = TargetKey(3);

fn open_msg(op: OpRequest) -> Open {
    Open {
        origin: PreviewOrigin::Page,
        target: T,
        spec: Target::Online {
            windows_dir: r"C:\Windows".into(),
        },
        op,
        hidden: 2,
    }
}

fn features() -> OpRequest {
    OpRequest::Features {
        names: vec!["TelnetClient".into()],
        enable: true,
    }
}

/// A drawer that asked for its plan.
fn opened() -> PreviewVm {
    let mut fx = Vec::new();
    let vm = PreviewVm::open(open_msg(features()), &mut fx);
    assert_eq!(vm.state(), &S::Planning);
    assert_eq!(
        fx,
        [Fx::Engine(C::Plan {
            req: vm.req(),
            target: T,
            op: features(),
        })]
    );
    vm
}

fn send(vm: &mut PreviewVm, msg: M) -> Vec<Fx> {
    let mut fx = Vec::new();
    vm.update(msg, &mut fx);
    fx
}

/// Delivers `plan` for the drawer's request; returns its id.
fn planned(vm: &mut PreviewVm, plan: Plan) -> (PlanId, Vec<Fx>) {
    let id = PlanId::next();
    let fx = send(
        vm,
        M::Engine(E::Planned {
            req: vm.req(),
            id,
            plan: SharedPlan(Arc::new(plan)),
            made_at: plans::MADE_AT,
        }),
    );
    (id, fx)
}

/// A ready drawer over `plan`.
fn ready(plan: Plan) -> (PreviewVm, PlanId) {
    let mut vm = opened();
    let (id, fx) = planned(&mut vm, plan);
    assert_eq!(fx, []);
    assert_eq!(vm.state(), &S::Ready);
    (vm, id)
}

/// A plan that needs `level`: 3 reversible changes, 1 permanent, or 60 with one permanent.
fn plan_needing(level: Confirmation) -> Plan {
    let plan = match level {
        Confirmation::Click => plans::ungrouped(1),
        Confirmation::Hold => plans::native_irreversible(),
        Confirmation::TypedCount => plans::grouped(60),
    };
    assert_eq!(plan.required_confirmation(), level);
    plan
}

fn approval(confirmation: Confirmation, typed: Option<u64>) -> Approval {
    Approval {
        confirmation,
        typed,
        by: Approver::User,
    }
}

fn typed(vm: &mut PreviewVm, text: &str) {
    let end = u32::try_from(vm.confirm().text().len()).unwrap();
    let fx = send(
        vm,
        M::Typed {
            start: 0,
            end,
            insert: text.into(),
        },
    );
    assert_eq!(fx, []);
}

#[test]
#[ignore = "slice 3.3b: lands with the code"]
fn a_plan_makes_the_drawer_ready_and_an_empty_one_says_so() {
    let (vm, id) = ready(plan_needing(Confirmation::Click));
    assert_eq!(vm.plan().unwrap().id, id);
    assert_eq!(vm.model().unwrap().totals.changes, 1);
    assert_eq!(vm.confirm().level(), Confirmation::Click);
    assert_eq!(vm.tab(), PreviewTab::Summary);
    assert_eq!(vm.hidden(), 2);
    assert!(vm.apply_enabled());

    let mut vm = opened();
    let (_, fx) = planned(&mut vm, plans::ungrouped(0));
    assert_eq!(fx, []);
    assert_eq!(vm.state(), &S::Empty);
    assert!(!vm.apply_enabled());
}

#[test]
#[ignore = "slice 3.3b: lands with the code"]
fn a_large_plan_is_counted_off_the_thread_and_stale_models_are_dropped() {
    let mut vm = opened();
    let n = u32::try_from(INLINE_MAX).unwrap() + 1;
    let plan = plans::grouped(n);
    let (_, fx) = planned(&mut vm, plan);
    assert_eq!(vm.state(), &S::Building);
    let [Fx::Build { req, plan, made_at }] = fx.as_slice() else {
        panic!("{fx:?}");
    };
    assert_eq!(*req, vm.req());
    assert_eq!(*made_at, plans::MADE_AT);
    let model = Box::new(PreviewModel::build(&plan.0, *made_at));

    let old = M::Built {
        req: RequestId::next(),
        model: model.clone(),
    };
    assert_eq!(send(&mut vm, old), []);
    assert_eq!(vm.state(), &S::Building);
    assert!(!vm.apply_enabled());
    assert_eq!(send(&mut vm, M::Built { req: *req, model }), []);
    assert_eq!(vm.state(), &S::Ready);
    assert_eq!(vm.confirm().level(), Confirmation::TypedCount);
}

#[test]
#[ignore = "slice 3.3b: lands with the code"]
fn click_applies_with_its_button() {
    let (mut vm, id) = ready(plan_needing(Confirmation::Click));
    let fx = send(&mut vm, M::Apply);
    assert_eq!(
        fx,
        [Fx::Engine(C::Apply {
            target: T,
            plan: id,
            approval: approval(Confirmation::Click, None),
        })]
    );
    assert_eq!(vm.state(), &S::Applying);
    assert_eq!(send(&mut vm, M::Apply), [], "one approval");
}

#[test]
#[ignore = "slice 3.3b: lands with the code"]
fn hold_applies_when_the_hold_completes_or_by_typing_instead() {
    let (mut vm, id) = ready(plan_needing(Confirmation::Hold));
    assert_eq!(send(&mut vm, M::Apply), [], "Hold has no click");
    let fx = send(&mut vm, M::HoldDone);
    assert_eq!(
        fx,
        [Fx::Engine(C::Apply {
            target: T,
            plan: id,
            approval: approval(Confirmation::Hold, None),
        })]
    );

    for swap in [M::Invoked, M::TypeInstead] {
        let (mut vm, id) = ready(plan_needing(Confirmation::Hold));
        assert_eq!(send(&mut vm, swap), [Fx::FocusTyped]);
        assert!(vm.confirm().typing());
        assert_eq!(send(&mut vm, M::HoldDone), [], "the hold is gone");
        typed(&mut vm, "2");
        assert!(!vm.apply_enabled());
        assert_eq!(send(&mut vm, M::Apply), []);
        typed(&mut vm, "1");
        assert!(vm.apply_enabled());
        let fx = send(&mut vm, M::Apply);
        assert_eq!(
            fx,
            [Fx::Engine(C::Apply {
                target: T,
                plan: id,
                approval: approval(Confirmation::TypedCount, Some(1)),
            })]
        );
    }
}

#[test]
#[ignore = "slice 3.3b: lands with the code"]
fn typed_count_applies_only_once_the_count_matches() {
    let (mut vm, id) = ready(plan_needing(Confirmation::TypedCount));
    assert!(vm.confirm().typing());
    assert_eq!(send(&mut vm, M::HoldDone), []);
    assert_eq!(send(&mut vm, M::Invoked), [], "already typing");
    assert_eq!(send(&mut vm, M::Apply), []);
    typed(&mut vm, "6O");
    assert_eq!(send(&mut vm, M::Apply), []);
    typed(&mut vm, "60");
    let fx = send(&mut vm, M::Apply);
    assert_eq!(
        fx,
        [Fx::Engine(C::Apply {
            target: T,
            plan: id,
            approval: approval(Confirmation::TypedCount, Some(60)),
        })]
    );
}

#[test]
#[ignore = "slice 3.3b: lands with the code"]
fn matches_drops_separators_and_refuses_the_rest() {
    let mut c = ConfirmUi::new(Confirmation::TypedCount);
    let mut set = |text: &str| {
        let end = u32::try_from(c.text().len()).unwrap();
        c.edit(0, end, text);
        c.matches(100_000)
    };
    for yes in [
        "100000",
        "100 000",
        "100,000",
        "100.000",
        "100'000",
        "100\u{2019}000",
        "100\u{a0}000",
        "100\u{202f}000",
        " 100000 ",
        "0100000",
    ] {
        assert!(set(yes), "{yes:?}");
    }
    for no in [
        "",
        " ",
        "100k",
        "10000",
        "1000000",
        "99999999999999999999999",
        "-100000",
        ",.",
    ] {
        assert!(!set(no), "{no:?}");
    }
}

#[test]
#[ignore = "slice 3.3b: lands with the code"]
fn edits_stay_within_the_field_and_on_character_boundaries() {
    let mut c = ConfirmUi::new(Confirmation::TypedCount);
    c.edit(0, 0, "12");
    c.edit(1, 1, "\u{202f}");
    assert_eq!(c.text(), "1\u{202f}2");
    c.edit(2, 3, "x"); // inside the 3-byte U+202F: ignored
    assert_eq!(c.text(), "1\u{202f}2");
    c.edit(9, 9, "3"); // past the end: ignored
    assert_eq!(c.text(), "1\u{202f}2");
    let long = "9".repeat(TYPED_MAX + 8);
    c.edit(0, 5, &long);
    assert!(c.text().len() <= TYPED_MAX, "{}", c.text().len());
    let click = ConfirmUi::new(Confirmation::Click);
    assert!(!click.typing());
    let mut hold = ConfirmUi::new(Confirmation::Hold);
    hold.type_instead();
    assert!(hold.typing());
}

#[test]
#[ignore = "slice 3.3b: lands with the code"]
fn started_closes_and_announces_refusals_keep_the_drawer() {
    let (mut vm, id) = ready(plan_needing(Confirmation::Click));
    send(&mut vm, M::Apply);
    let other = send(
        &mut vm,
        M::Engine(E::Started {
            plan: PlanId::next(),
            job: JobId::from_parts(UnixMillis(1), 1),
        }),
    );
    assert_eq!(other, [], "another plan's answer");
    let job = JobId::from_parts(UnixMillis(1), 2);
    let fx = send(&mut vm, M::Engine(E::Started { plan: id, job }));
    assert_eq!(fx, [Fx::Announce("preview-applying"), Fx::Close]);

    let refused = |why| {
        let (mut vm, id) = ready(plan_needing(Confirmation::Click));
        send(&mut vm, M::Apply);
        let fx = send(&mut vm, M::Engine(E::Refused { plan: id, why }));
        (vm, fx)
    };
    let (vm, fx) = refused(ApplyRefusal::Cancelled);
    assert_eq!(fx, [Fx::Announce("preview-not-started")]);
    assert_eq!(vm.state(), &S::Ready);
    let (vm, fx) = refused(ApplyRefusal::Stale(Drift::Servicing));
    assert_eq!(fx, []);
    assert_eq!(vm.state(), &S::Stale(Drift::Servicing));
    assert!(!vm.apply_enabled());
    for why in [
        ApplyRefusal::Journal,
        ApplyRefusal::TargetGone,
        ApplyRefusal::Busy,
        ApplyRefusal::UnknownPlan,
        ApplyRefusal::Approval,
    ] {
        let (vm, _) = refused(why);
        assert_eq!(vm.state(), &S::Failed(PreviewError::Apply(why)));
    }
}

#[test]
#[ignore = "slice 3.3b: lands with the code"]
fn activation_and_a_finished_job_check_the_plan_early() {
    let (mut vm, id) = ready(plan_needing(Confirmation::Click));
    assert_eq!(send(&mut vm, M::TargetJobEnded(TargetKey(9))), []);
    let check = [Fx::Engine(C::Check {
        target: T,
        plan: id,
    })];
    assert_eq!(send(&mut vm, M::AppActivated), check);
    assert_eq!(vm.state(), &S::Checking);
    assert!(vm.apply_enabled(), "a hold may complete while checking");
    let answer = |drift| M::Engine(E::Checked { plan: id, drift });
    assert_eq!(send(&mut vm, answer(None)), []);
    assert_eq!(vm.state(), &S::Ready);
    assert_eq!(send(&mut vm, M::TargetJobEnded(T)), check);
    assert_eq!(send(&mut vm, answer(Some(Drift::OtherJob))), []);
    assert_eq!(vm.state(), &S::Stale(Drift::OtherJob));
    assert_eq!(
        send(&mut vm, M::AppActivated),
        [],
        "only a ready plan is checked"
    );

    let mut planning = opened();
    assert_eq!(send(&mut planning, M::AppActivated), []);
}

#[test]
#[ignore = "slice 3.3b: lands with the code"]
fn apply_waits_while_the_target_is_busy() {
    let (mut vm, _) = ready(plan_needing(Confirmation::Click));
    assert_eq!(
        send(
            &mut vm,
            M::Busy {
                target: TargetKey(9),
                busy: true
            }
        ),
        []
    );
    assert!(vm.apply_enabled(), "another target's job");
    send(
        &mut vm,
        M::Busy {
            target: T,
            busy: true,
        },
    );
    assert!(vm.busy());
    assert!(!vm.apply_enabled());
    assert_eq!(send(&mut vm, M::Apply), []);
    send(
        &mut vm,
        M::Busy {
            target: T,
            busy: false,
        },
    );
    assert!(vm.apply_enabled());
}

#[test]
#[ignore = "slice 3.3b: lands with the code"]
fn switching_target_closes_and_forgets_the_plan() {
    let (mut vm, id) = ready(plan_needing(Confirmation::Click));
    assert_eq!(send(&mut vm, M::TargetSwitched(T)), []);
    let fx = send(&mut vm, M::TargetSwitched(TargetKey(9)));
    assert_eq!(
        fx,
        [
            Fx::Engine(C::Discard {
                target: T,
                plan: id
            }),
            Fx::Close
        ]
    );
}

#[test]
#[ignore = "slice 3.3b: lands with the code"]
fn cancel_does_what_the_state_needs() {
    let mut vm = opened();
    let fx = send(&mut vm, M::Cancel);
    assert_eq!(fx, [Fx::Engine(C::CancelPlan(vm.req())), Fx::Close]);

    for plan in [plan_needing(Confirmation::Click), plans::ungrouped(0)] {
        let mut vm = opened();
        let (id, _) = planned(&mut vm, plan);
        let fx = send(&mut vm, M::Cancel);
        assert_eq!(
            fx,
            [
                Fx::Engine(C::Discard {
                    target: T,
                    plan: id
                }),
                Fx::Close
            ]
        );
    }

    let (mut vm, id) = ready(plan_needing(Confirmation::Click));
    send(&mut vm, M::Apply);
    assert_eq!(send(&mut vm, M::Cancel), [Fx::Engine(C::CancelApply(id))]);
    assert_eq!(
        vm.state(),
        &S::Applying,
        "the engine answers Refused(Cancelled) or Started"
    );
}

#[test]
#[ignore = "slice 3.3b: lands with the code"]
fn an_open_while_applying_waits_for_the_answer() {
    let (mut vm, id) = ready(plan_needing(Confirmation::Click));
    send(&mut vm, M::Apply);
    let next = OpRequest::Purge;
    assert_eq!(send(&mut vm, M::Open(Box::new(open_msg(next.clone())))), []);
    assert_eq!(vm.state(), &S::Applying);
    let job = JobId::from_parts(UnixMillis(1), 3);
    let fx = send(&mut vm, M::Engine(E::Started { plan: id, job }));
    assert_eq!(
        fx,
        [
            Fx::Announce("preview-applying"),
            Fx::Engine(C::Plan {
                req: vm.req(),
                target: T,
                op: next.clone(),
            }),
        ]
    );
    assert_eq!(vm.state(), &S::Planning);
    assert_eq!(vm.request(), &next);

    // Not applying: the new request replaces the plan at once.
    let (mut vm, id) = ready(plan_needing(Confirmation::Click));
    let fx = send(&mut vm, M::Open(Box::new(open_msg(next.clone()))));
    assert_eq!(
        fx,
        [
            Fx::Engine(C::Discard {
                target: T,
                plan: id
            }),
            Fx::Engine(C::Plan {
                req: vm.req(),
                target: T,
                op: next,
            }),
        ]
    );
}

#[test]
#[ignore = "slice 3.3b: lands with the code"]
fn answers_to_older_requests_are_dropped() {
    let mut vm = opened();
    let old = RequestId::next();
    let fx = send(
        &mut vm,
        M::Engine(E::Planned {
            req: old,
            id: PlanId::next(),
            plan: SharedPlan(Arc::new(plans::ungrouped(1))),
            made_at: plans::MADE_AT,
        }),
    );
    assert_eq!(fx, [], "a plan nobody waits for is the engine's to drop");
    assert_eq!(vm.state(), &S::Planning);
    let failed = |req| {
        M::Engine(E::PlanFailed {
            req,
            error: PlanError::TargetGone,
        })
    };
    assert_eq!(send(&mut vm, failed(old)), []);
    assert_eq!(vm.state(), &S::Planning);
    let req = vm.req();
    assert_eq!(send(&mut vm, failed(req)), []);
    assert_eq!(
        vm.state(),
        &S::Failed(PreviewError::Plan(PlanError::TargetGone))
    );
}

#[test]
#[ignore = "slice 3.3b: lands with the code"]
fn review_again_plans_the_same_request_anew() {
    let (mut vm, id) = ready(plan_needing(Confirmation::Click));
    send(&mut vm, M::Tab(PreviewTab::Changes));
    send(&mut vm, M::AppActivated);
    send(
        &mut vm,
        M::Engine(E::Checked {
            plan: id,
            drift: Some(Drift::Servicing),
        }),
    );
    let before = vm.req();
    let fx = send(&mut vm, M::ReviewAgain);
    assert_ne!(vm.req(), before);
    assert_eq!(
        fx,
        [
            Fx::Engine(C::Discard {
                target: T,
                plan: id
            }),
            Fx::Engine(C::Plan {
                req: vm.req(),
                target: T,
                op: features(),
            }),
        ]
    );
    assert_eq!(vm.state(), &S::Planning);
    assert_eq!(vm.tab(), PreviewTab::Summary);
    assert!(vm.plan().is_none());
}

#[test]
#[ignore = "slice 3.3b: lands with the code"]
fn undo_origin_and_the_command_box() {
    let mut fx = Vec::new();
    let job = JobId::from_parts(UnixMillis(5), 6);
    let mut open = open_msg(OpRequest::Undo { job });
    open.origin = PreviewOrigin::Undo { job };
    let mut vm = PreviewVm::open(open, &mut fx);
    assert_eq!(vm.origin(), PreviewOrigin::Undo { job });
    let cli = vm.cli().unwrap().text.clone();
    assert_eq!(
        cli,
        format!("dismpro-cli --target online journal undo {job}")
    );
    assert_eq!(send(&mut vm, M::CopyCli), [Fx::CopyText(cli)]);
}
