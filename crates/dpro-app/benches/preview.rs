//! TD-0009 A6.7 U29 and U30's app half: the Preview drawer's grouping pass and installing its
//! model.
//!
//! Budgets: the pass ≤ 20 ms for 100k changes (off the UI thread), ≤ 1 ms for 5,000 (inline,
//! inside U2's 2 ms); installing a model ≤ 0.5 ms (O(groups)).
//! C1: `docker compose run --rm bench -p dpro-app --bench preview`. Advisory timings; the gate is
//! the instruction count in `ir.rs`.

#![allow(missing_docs)]

#[path = "fixtures/plans.rs"]
mod plans;

use std::{hint::black_box, sync::Arc};

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use dpro_app::{
    engine::{EngineEvent, SharedPlan, TargetKey},
    preview::{Open, PreviewModel, PreviewMsg, PreviewOrigin, PreviewVm},
};
use dpro_core::{request::OpRequest, review::PlanId, target::Target};

/// A drawer that got its plan and waits for the off-thread pass, and the pass's message.
fn waiting(plan: &Arc<dpro_core::plan::Plan>) -> (PreviewVm, PreviewMsg) {
    let mut fx = Vec::with_capacity(8);
    let open = Open {
        origin: PreviewOrigin::Page,
        target: TargetKey(0),
        spec: Target::Online {
            windows_dir: r"C:\Windows".into(),
        },
        op: OpRequest::Purge,
        hidden: 0,
    };
    let mut vm = PreviewVm::open(open, &mut fx);
    let req = vm.req();
    vm.update(
        PreviewMsg::Engine(EngineEvent::Planned {
            req,
            id: PlanId::next(),
            plan: SharedPlan(Arc::clone(plan)),
            made_at: plans::MADE_AT,
        }),
        &mut fx,
    );
    let model = Box::new(PreviewModel::build(plan, plans::MADE_AT));
    (vm, PreviewMsg::Built { req, model })
}

fn preview(c: &mut Criterion) {
    let grouped = Arc::new(plans::grouped(100_000));
    let ungrouped = plans::ungrouped(100_000);
    let small = plans::grouped(5_000);
    let mut g = c.benchmark_group("preview");
    g.bench_function("preview_build_100k_grouped", |b| {
        b.iter(|| black_box(PreviewModel::build(&grouped, plans::MADE_AT)));
    });
    g.bench_function("preview_build_100k_ungrouped", |b| {
        b.iter(|| black_box(PreviewModel::build(&ungrouped, plans::MADE_AT)));
    });
    g.bench_function("preview_build_5k", |b| {
        b.iter(|| black_box(PreviewModel::build(&small, plans::MADE_AT)));
    });
    g.bench_function("preview_install_100k", |b| {
        b.iter_batched(
            || (waiting(&grouped), Vec::with_capacity(8)),
            |((mut vm, msg), mut fx)| {
                vm.update(msg, &mut fx);
                (vm, fx)
            },
            BatchSize::SmallInput,
        );
    });
    g.finish();
}

criterion_group!(benches, preview);
criterion_main!(benches);
