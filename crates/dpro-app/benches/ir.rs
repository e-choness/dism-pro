//! TD-0009 §7 U10 and U11 as instruction counts: the deterministic gate (doc 04 §3).
//!
//! gungraun runs each benchmark once under Callgrind and counts the instructions of the benchmark
//! function alone. Building the fixture (`setup`) and dropping what the function returns aren't
//! counted. The inputs are the criterion benches' (`palette.rs`, `table.rs`), whose timings stay
//! advisory.
//!
//! Setups keep everything they build alive, and benchmarks return it, so nothing is freed before
//! the count starts. Otherwise the benchmark's first large allocation pays for glibc merging the
//! freed chunks (`malloc_consolidate`): 21.9 M of the 25.4 M instructions first counted for
//! `apply`, whose setup had dropped the 100k rows.
//!
//! A refresh (TD-0009 A2.5, written before the code) is the new data's key map, built off the UI
//! thread, then installed on it: the checks, the current row and the Shift anchor carried over by
//! key, the view kept in its order.
//!
//! `announce` (TD-0009 A4.7 U20, slice 7b): one coalesced progress event through the announcer,
//! spoken (`crossing`), within its step (`suppressed`), and with all eight slots taken
//! (`eight_jobs`).
//!
//! `shell::engine_drain` (TD-0009 A5.7 U27, roadmap 3.2 slice 5a): one wake's drain of the bridge's
//! outbox into the app, ten state events and 10,000 coalesced progress reports.
//!
//! `preview_100k` and `preview_5k` (TD-0009 A6.7 U29, U30, roadmap 3.3 slice 3.3b): the Preview
//! drawer's grouping pass over 100k changes in 7 named groups, 100k ungrouped changes of 6 kinds and
//! 5,000 grouped ones, and installing the 100k model in a drawer that waits for it.
//!
//! C1: `docker compose run --rm bench-gate` fails when a count is more than 5 % over
//! `benches/baseline.json`; `bench-gate -- --update` rewrites that file from the run.

#![allow(missing_docs)]

#[path = "fixtures/apps.rs"]
mod apps;
#[path = "fixtures/palette.rs"]
mod commands;
#[path = "fixtures/plans.rs"]
mod plans;

use std::{hint::black_box, sync::Arc};

use apps::{Apps, NAME, ROWS, SEARCHED, SIZE};
use dpro_app::{
    announce::{Announcement, Announcer},
    app::{App, Effect, Msg},
    engine::{EngineEvent, Facts, Outbox, SharedPlan, TargetKey, TargetRow},
    palette::{PaletteEntry, Score, rank},
    prefs::UiState,
    preview::{Open, PreviewEffect, PreviewModel, PreviewMsg, PreviewOrigin, PreviewVm},
    table::{
        Cell, ColumnId, FilterIndex, Order, Pick, Query, RowKey, RowMap, RowSource, SortKeys,
        TableModel,
    },
};
use dpro_core::{
    id::{JobId, TargetId},
    plan::{OsBuild, Plan},
    progress::Progress,
    request::OpRequest,
    review::PlanId,
    target::Target,
    units::UnixMillis,
};
use gungraun::{
    Callgrind, LibraryBenchmarkConfig, library_benchmark, library_benchmark_group, main,
};

/// U10: the palette and one query, with the result buffer the palette keeps between keystrokes.
struct Palette {
    entries: Vec<PaletteEntry>,
    out: Vec<(u32, Score)>,
    query: &'static str,
}

fn palette(query: &'static str) -> Palette {
    // Keeps these benches on the criterion bench's queries.
    assert!(
        commands::QUERIES.contains(&query),
        "{query:?} isn't in fixtures/palette.rs QUERIES"
    );
    let entries = commands::entries();
    Palette {
        out: Vec::with_capacity(entries.len()),
        entries,
        query,
    }
}

#[library_benchmark]
#[bench::empty(args = (""), setup = palette)]
#[bench::r(args = ("r"), setup = palette)]
#[bench::re(args = ("re"), setup = palette)]
#[bench::rem(args = ("rem"), setup = palette)]
#[bench::remove(args = ("remove"), setup = palette)]
#[bench::remove_p(args = ("remove p"), setup = palette)]
#[bench::initials(args = ("rp"), setup = palette)]
#[bench::keyword(args = ("servicing"), setup = palette)]
#[bench::no_match(args = ("zqx"), setup = palette)]
fn keystroke(mut p: Palette) -> Palette {
    rank(black_box(p.query), &p.entries, &mut p.out);
    p
}

fn apps(col: ColumnId, order: Order) -> (Apps, ColumnId, Order) {
    (Apps::new(ROWS), col, order)
}

// U11 off the UI thread: the first click on a header builds the column's keys, then sorts.
#[library_benchmark]
#[bench::text(args = (NAME, Order::Ascending), setup = apps)]
#[bench::size(args = (SIZE, Order::Descending), setup = apps)]
fn sort_first((apps, col, order): (Apps, ColumnId, Order)) -> (Apps, SortKeys, Vec<u32>) {
    let keys = SortKeys::build(black_box(&apps), col);
    let rows = keys.order(order);
    (apps, keys, rows)
}

fn name_keys() -> (Apps, SortKeys) {
    let apps = Apps::new(ROWS);
    let keys = SortKeys::build(&apps, NAME);
    (apps, keys)
}

// A later click on the same header reuses the keys.
#[library_benchmark]
#[bench::text(setup = name_keys)]
fn sort_again((apps, keys): (Apps, SortKeys)) -> (Apps, SortKeys, Vec<u32>) {
    let rows = black_box(&keys).order(Order::Descending);
    (apps, keys, rows)
}

fn all_apps() -> Apps {
    Apps::new(ROWS)
}

// Built once per data load, like the sort keys.
#[library_benchmark]
#[bench::three_columns(setup = all_apps)]
fn filter_index(apps: Apps) -> (Apps, FilterIndex) {
    let index = FilterIndex::build(black_box(&apps), &SEARCHED);
    (apps, index)
}

/// U11 filtering: a fresh query scans every row; a narrower one rechecks the previous matches.
struct Filter {
    index: FilterIndex,
    query: Query,
    previous: Option<(Query, Vec<u32>)>,
    out: Vec<u32>,
    _apps: Apps,
}

fn filter(query: &str, previous: Option<&str>) -> Filter {
    let apps = Apps::new(ROWS);
    let index = FilterIndex::build(&apps, &SEARCHED);
    let previous = previous.map(|q| {
        let q = Query::new(q);
        let mut rows = Vec::with_capacity(ROWS as usize);
        index.filter(&q, None, &mut rows);
        (q, rows)
    });
    Filter {
        index,
        query: Query::new(query),
        previous,
        out: Vec::with_capacity(ROWS as usize),
        _apps: apps,
    }
}

#[library_benchmark]
#[bench::first_keystroke(args = ("c", None), setup = filter)]
#[bench::two_terms(args = ("contoso up", None), setup = filter)]
#[bench::narrow(args = ("contoso upd", Some("contoso up")), setup = filter)]
fn filter_rows(mut f: Filter) -> Filter {
    let previous = f.previous.as_ref().map(|(q, rows)| (q, rows.as_slice()));
    f.index.filter(black_box(&f.query), previous, &mut f.out);
    f
}

/// U11 on the UI thread: install a sort result and a filter result, recomposing the view.
struct Results {
    model: TableModel,
    order: Vec<u32>,
    query: Query,
    matches: Vec<u32>,
    fixture: (Apps, SortKeys, FilterIndex),
}

fn results() -> Results {
    let apps = Apps::new(ROWS);
    let keys = SortKeys::build(&apps, NAME);
    let index = FilterIndex::build(&apps, &SEARCHED);
    let query = Query::new("contoso up");
    let mut matches = Vec::with_capacity(ROWS as usize);
    index.filter(&query, None, &mut matches);
    Results {
        model: TableModel::new(ROWS),
        order: keys.order(Order::Ascending),
        query,
        matches,
        fixture: (apps, keys, index),
    }
}

#[library_benchmark]
#[bench::sort_and_filter(setup = results)]
fn apply(r: Results) -> (TableModel, (Apps, SortKeys, FilterIndex)) {
    let Results {
        mut model,
        order,
        query,
        matches,
        fixture,
    } = r;
    let s = model.begin_sort();
    model.finish_sort(s, (NAME, Order::Ascending), black_box(order));
    let f = model.begin_filter();
    model.finish_filter(f, query, black_box(matches));
    (model, fixture)
}

/// The U11 table refreshed (TD-0009 A2.5): the same 100k programs, 500 gone from the top, 500 new
/// at the end, so every other row moves 500 places. Row `r` has key `r + 500`.
struct Refreshed(u32);

impl RowSource for Refreshed {
    fn len(&self) -> u32 {
        self.0
    }
    fn key(&self, row: u32) -> RowKey {
        RowKey(u64::from(row) + 500)
    }
    fn cell(&self, _row: u32, _col: ColumnId) -> Cell<'_> {
        Cell::Empty
    }
}

/// The model of [`Apps`] with every tenth row checked and row 50,000 current, sorted by name,
/// and the refreshed data's key map, built off the UI thread.
struct Refresh {
    model: TableModel,
    map: RowMap,
    fixture: (Apps, Refreshed),
}

fn refresh() -> Refresh {
    let apps = Apps::new(ROWS);
    let mut model = TableModel::with_keys(RowMap::build(&apps));
    let s = model.begin_sort();
    model.finish_sort(
        s,
        (NAME, Order::Ascending),
        SortKeys::build(&apps, NAME).order(Order::Ascending),
    );
    for at in (0..ROWS).step_by(10) {
        model.pick(at, Pick::Toggle);
    }
    model.set_current(ROWS / 2);
    let new = Refreshed(ROWS);
    Refresh {
        model,
        map: RowMap::build(&new),
        fixture: (apps, new),
    }
}

fn refreshed() -> Refreshed {
    Refreshed(ROWS)
}

// Off the UI thread: the new data's keys, as a map from key to row.
#[library_benchmark]
#[bench::keys_100k(setup = refreshed)]
fn refresh_map(new: Refreshed) -> (RowMap, Refreshed) {
    (RowMap::build(black_box(&new)), new)
}

// On the UI thread: the checks, the current row and the anchor carried over by key, and the view
// kept in its order with the new rows after it.
#[library_benchmark]
#[bench::checks_10k(setup = refresh)]
fn refresh_apply(r: Refresh) -> (TableModel, (Apps, Refreshed)) {
    let Refresh {
        mut model,
        map,
        fixture,
    } = r;
    let g = model.begin_refresh();
    model.finish_refresh(g, black_box(map));
    (model, fixture)
}

// ---- announce (TD-0009 A4.7 U20, slice 7b) ---------------------------------------------------

/// The announcer, a job, its progress event and the event's time, as the UI thread gets one
/// coalesced progress message (A4.5): what U20's ≤ 10,000 Ir per event is measured on.
type ProgressEvent = (Announcer, JobId, Progress, u64);

fn job(n: u64) -> JobId {
    JobId::from_parts(UnixMillis(1_800_000_000_000), u128::from(n))
}

/// `jobs` jobs started at 0 ms and each spoken at 30 % a second apart from 3 s, then the last
/// one's `permille` at `now_ms`.
fn event_after(jobs: u64, permille: u64, now_ms: u64) -> ProgressEvent {
    let mut a = Announcer::new();
    for n in 0..jobs {
        a.started(job(n), 0);
    }
    let thirty = Progress {
        done: 300,
        total: 1000,
    };
    for n in 0..jobs {
        let _ = black_box(a.progress(job(n), thirty, 3_000 + 1_000 * n));
    }
    let p = Progress {
        done: permille,
        total: 1000,
    };
    (a, job(jobs - 1), p, now_ms)
}

/// One job's progress crosses from 30 to 41 %, 6 s after its last notice: it's spoken.
fn crossing() -> ProgressEvent {
    event_after(1, 410, 9_000)
}

/// One job's progress moves within its step (30 to 38 %): nothing is said.
fn suppressed() -> ProgressEvent {
    event_after(1, 380, 9_000)
}

/// Eight jobs, every slot taken: the last one crosses a step and is spoken.
fn eight_jobs() -> ProgressEvent {
    event_after(8, 410, 20_000)
}

#[library_benchmark]
#[bench::crossing(setup = crossing)]
#[bench::suppressed(setup = suppressed)]
#[bench::eight_jobs(setup = eight_jobs)]
fn progress_event((mut a, job, p, now): ProgressEvent) -> (Announcer, Option<Announcement>) {
    let said = a.progress(black_box(job), black_box(p), black_box(now));
    (a, said)
}

library_benchmark_group!(name = announce, benchmarks = progress_event);

// ---- end announce ------------------------------------------------------------------------------

// ---- shell (TD-0009 A5.7 U27, roadmap 3.2 slice 5a) --------------------------------------------

/// U27: what the UI thread does with one wake. The bridge queued ten state events (a target's
/// facts each) and 10,000 progress reports for one job, which the outbox coalesced to the latest;
/// one drain takes them all into the app.
struct Drain {
    outbox: Outbox,
    app: App,
    fx: Vec<Effect>,
    events: Vec<EngineEvent>,
}

fn queued() -> Drain {
    let row = |n: u16| TargetRow {
        key: TargetKey(n),
        target: Target::OfflineInstall {
            root: std::path::PathBuf::from(format!(
                "{}:\\",
                char::from(b'D' + u8::try_from(n).unwrap())
            )),
            windows_dir: std::path::PathBuf::from("Windows"),
        },
        facts: None,
        readable: true,
    };
    let mut app = App::new(UiState::default(), false);
    let mut fx = Vec::with_capacity(16);
    app.update(
        Msg::Engine(EngineEvent::Targets {
            rows: (0..10).map(row).collect(),
            requested: None,
        }),
        &mut fx,
    );
    fx.clear();
    let outbox = Outbox::default();
    for n in 0..10 {
        outbox.push(EngineEvent::Facts(
            TargetKey(n),
            Facts {
                id: TargetId([7; 16]),
                build: OsBuild {
                    major: 10,
                    minor: 0,
                    build: 26100,
                    revision: 2033,
                },
                edition: "Professional".into(),
            },
        ));
    }
    let job = JobId::from_parts(UnixMillis(1_700_000_000_000), 1);
    for done in 0..10_000 {
        outbox.progress(job, done, 10_000);
    }
    Drain {
        outbox,
        app,
        fx,
        events: Vec::with_capacity(32),
    }
}

#[library_benchmark]
#[bench::progress_10k(setup = queued)]
fn engine_drain(mut d: Drain) -> Drain {
    d.outbox.drain(&mut d.events);
    for event in d.events.drain(..) {
        d.app.update(Msg::Engine(black_box(event)), &mut d.fx);
    }
    d
}

library_benchmark_group!(name = shell, benchmarks = engine_drain);

// ---- end shell ---------------------------------------------------------------------------------

// ---- preview (TD-0009 A6.7 U29, U30; slice 3.3b) ---------------------------------------------

fn grouped_100k() -> Plan {
    plans::grouped(100_000)
}

fn ungrouped_100k() -> Plan {
    plans::ungrouped(100_000)
}

fn grouped_5k() -> Plan {
    plans::grouped(5_000)
}

// U29: the grouping pass. The plan is returned so it's dropped after the count.
#[library_benchmark]
#[bench::grouped(setup = grouped_100k)]
#[bench::ungrouped(setup = ungrouped_100k)]
fn build(plan: Plan) -> (Plan, PreviewModel) {
    let model = PreviewModel::build(black_box(&plan), plans::MADE_AT);
    (plan, model)
}

#[library_benchmark]
#[bench::grouped(setup = grouped_5k)]
fn build_5k(plan: Plan) -> (Plan, PreviewModel) {
    let model = PreviewModel::build(black_box(&plan), plans::MADE_AT);
    (plan, model)
}

/// A drawer waiting for the off-thread pass at 100k changes, and the pass's message.
type Waiting = (PreviewVm, PreviewMsg, Vec<PreviewEffect>);

fn waiting() -> Waiting {
    let plan = Arc::new(plans::grouped(100_000));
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
    fx.clear();
    let model = Box::new(PreviewModel::build(&plan, plans::MADE_AT));
    (vm, PreviewMsg::Built { req, model }, fx)
}

// U30's app half: installing the model on the UI thread (O(groups)).
#[library_benchmark]
#[bench::model(setup = waiting)]
fn install((mut vm, msg, mut fx): Waiting) -> (PreviewVm, Vec<PreviewEffect>) {
    vm.update(black_box(msg), &mut fx);
    (vm, fx)
}

library_benchmark_group!(name = preview_100k, benchmarks = [build, install]);
library_benchmark_group!(name = preview_5k, benchmarks = build_5k);

// ---- end preview -------------------------------------------------------------------------------

library_benchmark_group!(name = palette_1000, benchmarks = keystroke);
library_benchmark_group!(
    name = table_100k,
    benchmarks = [
        sort_first,
        sort_again,
        filter_index,
        filter_rows,
        apply,
        refresh_map,
        refresh_apply
    ]
);

main!(
    // Instruction counts only: the cache simulation would slow every run for metrics nothing gates.
    config = LibraryBenchmarkConfig::default().tool(Callgrind::with_args(["--cache-sim=no"]));
    library_benchmark_groups = palette_1000, table_100k, announce, shell, preview_100k, preview_5k
);
