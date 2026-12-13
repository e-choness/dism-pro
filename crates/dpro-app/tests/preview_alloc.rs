//! TD-0009 A6.7 U31: the preview's memory at 100k changes, counted exactly. The model is at most
//! 4 KiB plus 128 B per group row and never grows with the changes; installing it allocates
//! nothing per change; a 100k plan and its preview stay under TD-0001 G6's 64 MiB.
//!
//! One test only: the counting allocator is global, and `cargo test` runs tests on threads.

#![allow(missing_docs)]

#[path = "../benches/fixtures/plans.rs"]
mod plans;

use std::{alloc::System, sync::Arc};

use dpro_app::{
    engine::{EngineEvent, SharedPlan, TargetKey},
    preview::{Open, PreviewModel, PreviewMsg, PreviewOrigin, PreviewVm},
};
use dpro_core::{request::OpRequest, review::PlanId, target::Target};
use stats_alloc::{INSTRUMENTED_SYSTEM, Region, Stats, StatsAlloc};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

/// Bytes a region asked for, reallocations' growth included.
fn asked(s: &Stats) -> usize {
    s.bytes_allocated + usize::try_from(s.bytes_reallocated.max(0)).unwrap_or(0)
}

/// Bytes still held at the region's end.
fn held(s: &Stats) -> isize {
    let allocated = isize::try_from(s.bytes_allocated).unwrap_or(isize::MAX);
    let freed = isize::try_from(s.bytes_deallocated).unwrap_or(isize::MAX);
    allocated - freed + s.bytes_reallocated
}

#[test]
#[ignore = "slice 3.3b: lands with the code"]
fn the_preview_is_sized_by_its_groups() {
    let whole = Region::new(GLOBAL);
    let plan = Arc::new(plans::grouped(100_000));

    let region = Region::new(GLOBAL);
    let model = PreviewModel::build(&plan, plans::MADE_AT);
    let pass = region.change();
    let rows = model.groups.len();
    assert_eq!(rows, plans::GROUPS as usize);
    let bound = 4_096 + 128 * rows;
    assert!(
        asked(&pass) <= bound,
        "the pass asked {} B > {bound}: {pass:?}",
        asked(&pass)
    );
    assert!(pass.allocations <= rows + model.reasons.len(), "{pass:?}");

    // Installing it in a drawer that waits for it: nothing per change.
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
            plan: SharedPlan(Arc::clone(&plan)),
            made_at: plans::MADE_AT,
        }),
        &mut fx,
    );
    let msg = PreviewMsg::Built {
        req,
        model: Box::new(model),
    };
    let region = Region::new(GLOBAL);
    vm.update(msg, &mut fx);
    let install = region.change();
    assert!(
        asked(&install) <= 4_096,
        "install asked {} B: {install:?}",
        asked(&install)
    );
    assert!(vm.model().is_some());

    let total = held(&whole.change());
    assert!(total <= 64 << 20, "plan + preview hold {total} B");
    drop((vm, plan));
}
