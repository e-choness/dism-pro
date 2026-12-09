//! TD-0009 A5.7 U27: the UI thread's cost of one engine wake, a drain of the bridge's outbox
//! into the app (ten state events and 10,000 progress reports coalesced to one).
//!
//! Budget ≤ 2 ms per drain (doc 04 §5). C1: `docker compose run --rm bench -p dpro-app --bench
//! shell`. Advisory timings; the gate is `shell::engine_drain`'s instruction count in `ir.rs`.

#![allow(missing_docs)]

use std::{hint::black_box, path::PathBuf};

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use dpro_app::{
    app::{App, Msg},
    engine::{EngineEvent, Facts, Outbox, TargetKey, TargetRow},
    prefs::UiState,
};
use dpro_core::{
    id::{JobId, TargetId},
    plan::OsBuild,
    target::Target,
    units::UnixMillis,
};

fn queued() -> (Outbox, App) {
    let rows = (0..10u8)
        .map(|n| TargetRow {
            key: TargetKey(n.into()),
            target: Target::OfflineInstall {
                root: PathBuf::from(format!("{}:\\", char::from(b'D' + n))),
                windows_dir: PathBuf::from("Windows"),
            },
            facts: None,
            readable: true,
        })
        .collect();
    let mut app = App::new(UiState::default(), false);
    app.update(
        Msg::Engine(EngineEvent::Targets {
            rows,
            requested: None,
        }),
        &mut Vec::new(),
    );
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
    (outbox, app)
}

fn engine_drain(c: &mut Criterion) {
    let mut events = Vec::with_capacity(32);
    let mut fx = Vec::with_capacity(16);
    c.bench_function("shell_engine_drain", |b| {
        b.iter_batched(
            queued,
            |(outbox, mut app)| {
                outbox.drain(&mut events);
                for event in events.drain(..) {
                    app.update(Msg::Engine(black_box(event)), &mut fx);
                }
                fx.clear();
                (outbox, app)
            },
            BatchSize::SmallInput,
        );
    });
}

criterion_group!(benches, engine_drain);
criterion_main!(benches);
