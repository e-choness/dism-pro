//! TD-0009 A6.7 U30: with the Preview drawer open over 100,000 changes, a warm frame allocates
//! nothing (U8): frames that change nothing, and Tab moving focus through the drawer.

#![allow(missing_docs)]

#[path = "../benches/fixtures/preview.rs"]
mod preview_page;

use std::alloc::System;

use dpro_core::plan::Confirmation;
use dpro_ui::{KeyCode, Mods};
use preview_page::{FRAME_MS, Run, Step, key, key_up, plan_at};
use stats_alloc::{INSTRUMENTED_SYSTEM, Region, StatsAlloc};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

#[test]
#[ignore = "slice 3.3c: lands with the code"]
fn a_warm_frame_over_100k_changes_allocates_nothing() {
    let mut run = Run::opened(plan_at(Confirmation::TypedCount));
    assert!(run.model.vm.is_some(), "open");
    let mut steps = vec![Step::Tick(FRAME_MS), Step::Tick(FRAME_MS)];
    for _ in 0..6 {
        steps.push(key(KeyCode::Tab, Mods::default()));
        steps.push(key_up(KeyCode::Tab));
    }
    for _ in 0..2 {
        for s in &steps {
            run.step(s.clone());
        }
    }
    let region = Region::new(GLOBAL);
    for s in &steps {
        run.step(s.clone());
    }
    let stats = region.change();
    assert_eq!(
        (stats.allocations, stats.reallocations),
        (0, 0),
        "{} events: {stats:?}",
        steps.len()
    );
    drop(run.model.vm.take().expect("still open"));
}
