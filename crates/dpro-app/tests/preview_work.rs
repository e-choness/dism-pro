//! TD-0009 A6.3: the drawer's work. At `INLINE_MAX` changes or fewer the Summary's pass, a sort
//! and a filter answer at once; above, on a thread that wakes the UI thread once its answer can
//! be polled. Other effects are given back.

#[path = "../benches/fixtures/plans.rs"]
mod plans;

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use dpro_app::{
    engine::SharedPlan,
    preview::{
        ActionLabels, PreviewEffect, PreviewModel, PreviewMsg, model::INLINE_MAX,
        rows::COL_SUBJECT, work::PreviewWorker,
    },
    table::{Order, Query, TableModel},
};
use dpro_core::{plan::ACTION_KEYS, review::RequestId};

fn labels() -> ActionLabels {
    ActionLabels {
        actions: ACTION_KEYS.map(Into::into),
        undo: ["undoable", "until", "via", "permanent"].map(Into::into),
    }
}

fn worker() -> (PreviewWorker, Arc<AtomicUsize>) {
    let woken = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&woken);
    let mut w = PreviewWorker::new(Box::new(move || {
        count.fetch_add(1, Ordering::SeqCst);
    }));
    w.set_labels(labels());
    (w, woken)
}

fn shared(n: u32) -> SharedPlan {
    SharedPlan(Arc::new(plans::grouped(n)))
}

/// Polls `w` for 10 s at most.
fn answer(w: &mut PreviewWorker) -> PreviewMsg {
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(msg) = w.poll() {
            return msg;
        }
        assert!(Instant::now() < until, "no answer in 10 s");
        std::thread::yield_now();
    }
}

#[test]
fn a_small_plan_s_summary_answers_at_once_as_the_pass_counts_it() {
    let (mut w, woken) = worker();
    let plan = shared(50);
    let req = RequestId::next();
    let msg = w
        .run(PreviewEffect::Build {
            req,
            plan: plan.clone(),
            made_at: plans::MADE_AT,
        })
        .unwrap()
        .expect("inline");
    let PreviewMsg::Built { req: got, model } = msg else {
        panic!("{msg:?}");
    };
    assert_eq!(got, req);
    assert_eq!(*model, PreviewModel::build(&plan.0, plans::MADE_AT));
    assert_eq!(woken.load(Ordering::SeqCst), 0, "nothing to wake for");
}

#[test]
fn a_large_plan_s_summary_comes_from_a_thread_that_wakes_the_ui() {
    let (mut w, woken) = worker();
    let n = u32::try_from(INLINE_MAX).unwrap() + 1;
    let plan = shared(n);
    let req = RequestId::next();
    let now = w
        .run(PreviewEffect::Build {
            req,
            plan,
            made_at: plans::MADE_AT,
        })
        .unwrap();
    assert!(now.is_none(), "off the UI thread");
    let PreviewMsg::Built { req: got, model } = answer(&mut w) else {
        panic!("not Built");
    };
    assert_eq!((got, model.totals.changes), (req, u64::from(n)));
    // The thread wakes the UI right after it sends.
    let until = Instant::now() + Duration::from_secs(10);
    while woken.load(Ordering::SeqCst) == 0 && Instant::now() < until {
        std::thread::yield_now();
    }
    assert_eq!(woken.load(Ordering::SeqCst), 1);
}

#[test]
fn a_sort_orders_every_row_and_a_filter_keeps_those_that_match() {
    let (mut w, _) = worker();
    let n = u32::try_from(INLINE_MAX).unwrap() + 1;
    let plan = shared(n);
    let by = (COL_SUBJECT, Order::Descending);
    let mut table = TableModel::new(n);
    let generation = table.begin_sort();
    w.run(PreviewEffect::SortChanges {
        generation,
        by,
        plan: plan.clone(),
    })
    .unwrap();
    let PreviewMsg::ChangesSorted(sorted) = answer(&mut w) else {
        panic!("not sorted");
    };
    assert_eq!((sorted.generation, sorted.by), (generation, by));
    let mut rows = sorted.rows.clone();
    rows.sort_unstable();
    assert_eq!(rows, (0..n).collect::<Vec<_>>(), "each row once");

    let small = shared(200);
    let msg = w
        .run(PreviewEffect::FilterChanges {
            generation: table.begin_filter(),
            query: Query::new("cache-b"),
            plan: small,
        })
        .unwrap()
        .expect("inline");
    let PreviewMsg::ChangesFiltered(f) = msg else {
        panic!("{msg:?}");
    };
    assert!(
        !f.rows.is_empty() && f.rows.len() < 200,
        "{} of 200",
        f.rows.len()
    );
    assert!(f.rows.windows(2).all(|p| p[0] < p[1]), "ascending");
}

#[test]
fn other_effects_are_given_back() {
    let (mut w, _) = worker();
    let back = w.run(PreviewEffect::FocusTyped);
    assert_eq!(back, Err(PreviewEffect::FocusTyped));
}
