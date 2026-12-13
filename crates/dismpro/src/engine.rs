//! The bridge (TD-0009 A5.5): one thread that owns the engine side (discovery, target identity;
//! actors, journals and jobs from slice 5d on) and talks to the UI through two queues. Commands
//! come over a `sync_channel(64)` the UI only `try_send`s to, so it never blocks; events go into
//! [`dpro_app::engine::Outbox`], which wakes the UI thread.
//!
//! The engine side is a trait, [`Engine`], so `tests/bridge.rs` drives the bridge with a fake
//! one on Linux. [`WindowsEngine`] is the real one.
//!
//! The thread blocks in `recv()` with no timeout while nothing is waiting, so an idle app has no
//! timer and no wake (U6). Only while a wake failed (no window yet, a full message queue) does it
//! wait 50 ms at a time and retry, so a last event is never stranded.

use std::{
    panic::{self, AssertUnwindSafe},
    path::PathBuf,
    sync::{
        Arc,
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use dpro_app::{
    display::display_text,
    engine::{
        EngineCommand, EngineEvent, Facts, HISTORY_PAGE, HistoryRow, JobState, Outbox, TargetKey,
        TargetRow,
    },
};
use dpro_core::target::Target;
use dpro_engine::{
    identity,
    journal::{self, JobStatus, JournalEntry},
    target_spec::TargetSpec,
};

/// The command queue's length (A5.5).
pub(crate) const COMMANDS: usize = 64;
/// How often a failed wake is retried while events wait.
pub(crate) const RETRY: Duration = Duration::from_millis(50);
/// How long [`Bridge::shutdown`] waits for the thread.
pub(crate) const JOIN: Duration = Duration::from_secs(5);
/// The longest edition name kept (A5.8).
const MAX_TEXT: usize = 128;

/// What the bridge needs from the system: discovery and identity. `Send`, because the bridge
/// thread owns it.
pub(crate) trait Engine: Send + 'static {
    /// Every target, online first.
    fn discover(&mut self) -> Vec<Target>;
    /// A target's identity and edition; `None` when its registry can't be read.
    fn facts(&mut self, target: &Target) -> Option<identity::Facts>;
    /// The target a spec names, if it's a Windows installation.
    fn resolve(&mut self, spec: &TargetSpec) -> Option<Target>;
    /// The target's journal, oldest first; `None` when its folder can't be read.
    fn history(&mut self, target: &Target) -> Option<Vec<JournalEntry>>;
}

/// Why a command wasn't sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NotSent {
    /// The queue is full: `shell-engine-busy`.
    Busy,
    /// The thread is gone: `shell-engine-stopped`.
    Stopped,
}

/// The UI's handle on the bridge thread.
#[derive(Debug)]
pub(crate) struct Bridge {
    commands: SyncSender<EngineCommand>,
    pub(crate) outbox: Arc<Outbox>,
    thread: Option<JoinHandle<()>>,
}

impl Bridge {
    /// Starts the thread. `requested` is `--target`'s spec, resolved first: its target becomes
    /// the requested one in the first listing, or [`EngineEvent::NotWindows`] says it isn't one.
    ///
    /// # Errors
    /// The thread couldn't be spawned.
    pub(crate) fn start(
        engine: impl Engine,
        requested: Option<(TargetSpec, String)>,
    ) -> std::io::Result<Self> {
        let (commands, rx) = mpsc::sync_channel(COMMANDS);
        let outbox = Arc::new(Outbox::default());
        let thread = {
            let outbox = Arc::clone(&outbox);
            thread::Builder::new()
                .name("bridge".into())
                .spawn(move || run(engine, &rx, &outbox, requested))?
        };
        Ok(Self {
            commands,
            outbox,
            thread: Some(thread),
        })
    }

    /// Queues `command` without waiting.
    ///
    /// # Errors
    /// [`NotSent::Busy`] if the queue is full, [`NotSent::Stopped`] if the thread is gone.
    pub(crate) fn send(&self, command: EngineCommand) -> Result<(), NotSent> {
        self.commands.try_send(command).map_err(|e| match e {
            TrySendError::Full(_) => NotSent::Busy,
            TrySendError::Disconnected(_) => NotSent::Stopped,
        })
    }

    /// Asks the thread to stop and waits for it, at most [`JOIN`]. A read still running past
    /// that is abandoned with the process (A5.5). Returns whether it ended.
    pub(crate) fn shutdown(&mut self) -> bool {
        let Some(thread) = self.thread.take() else {
            return true;
        };
        // A full queue still drains: the thread takes commands in order and ends at this one.
        let deadline = Instant::now() + JOIN;
        while let Err(TrySendError::Full(_)) = self.commands.try_send(EngineCommand::Shutdown) {
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(5));
        }
        while !thread.is_finished() {
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(5));
        }
        thread.join().is_ok()
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// The thread: commands until Shutdown or the UI's end of the channel goes. A panic becomes
/// [`EngineEvent::Stopped`].
fn run(
    engine: impl Engine,
    rx: &Receiver<EngineCommand>,
    outbox: &Outbox,
    requested: Option<(TargetSpec, String)>,
) {
    let mut state = State {
        engine,
        known: Vec::new(),
        next: 0,
        added: Vec::new(),
        requested: None,
    };
    let ran = panic::catch_unwind(AssertUnwindSafe(|| {
        if let Some((spec, shown)) = requested {
            state.request(&spec, &shown, outbox);
        }
        while let Some(command) = next(rx, outbox) {
            if command == EngineCommand::Shutdown {
                break;
            }
            state.handle(command, outbox);
        }
    }));
    if ran.is_err() {
        outbox.push(EngineEvent::Stopped);
    }
}

/// The next command: blocking with no timeout, unless a wake failed and events wait, when it
/// retries the wake every [`RETRY`]. `None` once the UI's end is gone.
fn next(rx: &Receiver<EngineCommand>, outbox: &Outbox) -> Option<EngineCommand> {
    loop {
        if !outbox.stranded() {
            return rx.recv().ok();
        }
        match rx.recv_timeout(RETRY) {
            Ok(command) => return Some(command),
            Err(RecvTimeoutError::Timeout) => outbox.retry_wake(),
            Err(RecvTimeoutError::Disconnected) => return None,
        }
    }
}

struct Known {
    key: TargetKey,
    target: Target,
    facts: Option<Facts>,
    readable: bool,
}

struct State<E> {
    engine: E,
    /// Every target listed so far, by key; keys are never reused.
    known: Vec<Known>,
    next: u16,
    /// Folders the user picked (or `--target` named) that discovery doesn't find by itself.
    added: Vec<Target>,
    /// The target the next listing reports as requested.
    requested: Option<Target>,
}

impl<E: Engine> State<E> {
    fn handle(&mut self, command: EngineCommand, outbox: &Outbox) {
        match command {
            EngineCommand::Discover => self.list(outbox),
            EngineCommand::AddFolder(path) => {
                let spec = TargetSpec::Root(PathBuf::from(&path));
                self.request(&spec, &path, outbox);
                self.list(outbox);
            }
            // Facts are read at listing; the journal when a target becomes the active one.
            EngineCommand::Activate(key) => {
                let Some(target) = self
                    .known
                    .iter()
                    .find(|k| k.key == key)
                    .map(|k| k.target.clone())
                else {
                    return;
                };
                let rows = self.engine.history(&target).map(|e| history_rows(&e));
                outbox.push(EngineEvent::History { target: key, rows });
            }
            // 3.3d wires the facade on the target's actor.
            EngineCommand::Shutdown
            | EngineCommand::Plan { .. }
            | EngineCommand::CancelPlan(_)
            | EngineCommand::Check { .. }
            | EngineCommand::Apply { .. }
            | EngineCommand::CancelApply(_)
            | EngineCommand::Discard { .. } => {}
        }
    }

    /// Resolves a spec the user gave; the next listing reports its target as requested.
    fn request(&mut self, spec: &TargetSpec, shown: &str, outbox: &Outbox) {
        match self.engine.resolve(spec) {
            Some(target) => {
                if !matches!(target, Target::Online { .. }) && !self.added.contains(&target) {
                    self.added.push(target.clone());
                }
                self.requested = Some(target);
            }
            None => outbox.push(EngineEvent::NotWindows(clean(shown))),
        }
    }

    /// Lists the targets: the online one's facts first, so the pill shows them in the first
    /// event (U24), then the others' facts one by one.
    fn list(&mut self, outbox: &Outbox) {
        let mut found = self.engine.discover();
        for target in &self.added {
            if !found.contains(target) {
                found.push(target.clone());
            }
        }
        // Online first, then offline installs, then images; discovery's order within each.
        found.sort_by_key(|t| match t {
            Target::Online { .. } => 0,
            Target::OfflineInstall { .. } => 1,
            Target::MountedImage { .. } => 2,
        });
        let keys: Vec<TargetKey> = found.iter().map(|t| self.key(t)).collect();
        for (target, &key) in found.iter().zip(&keys) {
            let online = matches!(target, Target::Online { .. });
            if online && self.known_mut(key).facts.is_none() {
                self.read_facts(key, target);
            }
        }
        let requested = self
            .requested
            .take()
            .and_then(|t| found.iter().position(|f| *f == t))
            .map(|i| keys[i]);
        outbox.push(EngineEvent::Targets {
            rows: self.rows(&keys),
            requested,
        });
        let mut unreadable = false;
        for (target, &key) in found.iter().zip(&keys) {
            if self.known_mut(key).facts.is_some() {
                continue;
            }
            match self.read_facts(key, target) {
                Some(facts) => outbox.push(EngineEvent::Facts(key, facts)),
                None => unreadable = true,
            }
        }
        if unreadable {
            // The disabled rows: listed again with `readable: false`.
            outbox.push(EngineEvent::Targets {
                rows: self.rows(&keys),
                requested: None,
            });
        }
    }

    fn rows(&self, keys: &[TargetKey]) -> Vec<TargetRow> {
        keys.iter()
            .filter_map(|&key| self.known.iter().find(|k| k.key == key))
            .map(|k| TargetRow {
                key: k.key,
                target: k.target.clone(),
                facts: k.facts.clone(),
                readable: k.readable,
            })
            .collect()
    }

    /// Reads and keeps a target's facts; `None` marks it unreadable.
    fn read_facts(&mut self, key: TargetKey, target: &Target) -> Option<Facts> {
        let facts = self.engine.facts(target).map(|f| Facts {
            id: f.target_id,
            build: f.os_build,
            edition: f.edition.as_deref().map_or_else(Box::default, clean),
        });
        let known = self.known_mut(key);
        known.readable = facts.is_some();
        known.facts.clone_from(&facts);
        facts
    }

    /// The target's key: the one it had, or a new one.
    fn key(&mut self, target: &Target) -> TargetKey {
        if let Some(k) = self.known.iter().find(|k| k.target == *target) {
            return k.key;
        }
        let key = TargetKey(self.next);
        self.next = self.next.wrapping_add(1);
        self.known.push(Known {
            key,
            target: target.clone(),
            facts: None,
            readable: true,
        });
        key
    }

    fn known_mut(&mut self, key: TargetKey) -> &mut Known {
        let i = self
            .known
            .iter()
            .position(|k| k.key == key)
            .unwrap_or_default();
        &mut self.known[i]
    }
}

/// A journal's jobs for Activity: newest first, at most [`HISTORY_PAGE`], each with the undo that
/// undid it. The op comes from a file on the target's disk, so it's cleaned as other disk text is.
fn history_rows(entries: &[JournalEntry]) -> Vec<HistoryRow> {
    entries
        .iter()
        .rev()
        .take(HISTORY_PAGE)
        .map(|e| HistoryRow {
            job: e.begin.job,
            op: clean(&e.begin.op),
            created: e.begin.created,
            applied: u32::try_from(e.report.applied.len()).unwrap_or(u32::MAX),
            state: match e.report.status {
                Some(JobStatus::Completed) => JobState::Completed,
                Some(JobStatus::Cancelled) => JobState::Cancelled,
                Some(JobStatus::Aborted) => JobState::Aborted,
                None => JobState::Interrupted,
            },
            undone_by: journal::undone_by(entries, e.begin.job),
        })
        .collect()
}

/// Text from a disk anyone may have prepared, made safe to show: controls escaped, at most
/// [`MAX_TEXT`] characters (A5.8).
fn clean(text: &str) -> Box<str> {
    let capped: String = text.chars().take(MAX_TEXT).collect();
    display_text(&capped).into()
}

/// The real engine: `dpro-engine`'s discovery and identity.
#[cfg(windows)]
#[derive(Debug, Default)]
pub(crate) struct WindowsEngine;

/// The spec that opens `target` again.
#[cfg(windows)]
fn spec_of(target: &Target) -> TargetSpec {
    match target {
        Target::Online { .. } => TargetSpec::Online,
        Target::OfflineInstall { root, .. } => TargetSpec::Root(root.clone()),
        Target::MountedImage { mount_dir, .. } => TargetSpec::Image(mount_dir.clone()),
    }
}

#[cfg(windows)]
impl Engine for WindowsEngine {
    fn discover(&mut self) -> Vec<Target> {
        dpro_engine::discover::discover(&dpro_engine::discover::WindowsSystem)
    }

    fn facts(&mut self, target: &Target) -> Option<identity::Facts> {
        use dpro_engine::target_spec::Resolved;
        let facts = Resolved::new(&spec_of(target)).ok()?.facts();
        // An offline registry that couldn't be loaded reads as unknown.
        let unreadable =
            facts.os_build == identity::UNKNOWN_BUILD && !matches!(target, Target::Online { .. });
        (!unreadable).then_some(facts)
    }

    fn history(&mut self, target: &Target) -> Option<Vec<JournalEntry>> {
        use dpro_engine::{paths, target_spec::Resolved};
        let resolved = Resolved::new(&spec_of(target)).ok()?;
        journal::list(&paths::journal_dir(&resolved.volume_root)).ok()
    }

    fn resolve(&mut self, spec: &TargetSpec) -> Option<Target> {
        use dpro_engine::target_spec::Resolved;
        let resolved = Resolved::new(spec).ok()?;
        Some(match spec {
            TargetSpec::Online => Target::Online {
                windows_dir: resolved.windows_dir,
            },
            TargetSpec::Root(root) => Target::OfflineInstall {
                root: root.clone(),
                windows_dir: PathBuf::from("Windows"),
            },
            TargetSpec::Image(dir) => Target::MountedImage {
                image: PathBuf::new(),
                index: 0,
                mount_dir: dir.clone(),
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::Sender,
    };

    use dpro_core::{id::TargetId, plan::OsBuild};

    use super::*;

    const BUILD: OsBuild = OsBuild {
        major: 10,
        minor: 0,
        build: 26100,
        revision: 2033,
    };

    fn online() -> Target {
        Target::Online {
            windows_dir: PathBuf::from("C:\\Windows"),
        }
    }

    fn offline(root: &str) -> Target {
        Target::OfflineInstall {
            root: PathBuf::from(root),
            windows_dir: PathBuf::from("Windows"),
        }
    }

    /// Online and `D:\`; `E:\` is unreadable. Folders under `F:\` resolve.
    struct Fake {
        /// Discovery waits for a message here when set: a slow engine.
        gate: Option<Mutex<Receiver<()>>>,
    }

    impl Engine for Fake {
        fn discover(&mut self) -> Vec<Target> {
            if let Some(gate) = &self.gate {
                let _ = gate.lock().unwrap().recv();
            }
            vec![online(), offline("D:\\"), offline("E:\\")]
        }

        fn facts(&mut self, target: &Target) -> Option<identity::Facts> {
            if *target == offline("E:\\") {
                return None;
            }
            Some(identity::Facts {
                target_id: TargetId([1; 16]),
                os_build: BUILD,
                edition: Some("Professional\u{7}".into()),
            })
        }

        fn resolve(&mut self, spec: &TargetSpec) -> Option<Target> {
            match spec {
                TargetSpec::Online => Some(online()),
                TargetSpec::Root(root) if root.to_string_lossy().starts_with("F:") => {
                    Some(offline(&root.to_string_lossy()))
                }
                _ => None,
            }
        }

        /// Online: a job, then its undo; `D:\`: an interrupted job; `E:\`: unreadable.
        fn history(&mut self, target: &Target) -> Option<Vec<JournalEntry>> {
            if *target == offline("E:\\") {
                return None;
            }
            Some(if *target == online() {
                vec![
                    entry(1, None, Some(JobStatus::Completed)),
                    entry(2, Some(1), Some(JobStatus::Completed)),
                ]
            } else {
                vec![entry(3, None, None)]
            })
        }
    }

    fn job(n: u64) -> dpro_core::id::JobId {
        dpro_core::id::JobId::from_parts(dpro_core::units::UnixMillis(1_000 * n), 0)
    }

    fn entry(n: u64, undoes: Option<u64>, status: Option<JobStatus>) -> JournalEntry {
        use dpro_core::units::UnixMillis;
        JournalEntry {
            path: PathBuf::new(),
            begin: journal::Begin {
                job: job(n),
                target: TargetId([1; 16]),
                os_build: BUILD,
                created: UnixMillis(1_000 * n),
                op: if undoes.is_some() {
                    "journal.undo"
                } else {
                    "features.enable\u{1b}"
                }
                .into(),
                undoes: undoes.map(job),
            },
            report: journal::JobReport {
                status,
                applied: vec![0, 1],
                failed: Vec::new(),
                without_outcome: Vec::new(),
                reboot_required: false,
            },
            torn: false,
        }
    }

    fn fake() -> Fake {
        Fake { gate: None }
    }

    /// Drains until `n` events came, or a few seconds passed.
    fn events(bridge: &Bridge, n: usize) -> Vec<EngineEvent> {
        let mut out = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(5);
        while out.len() < n && Instant::now() < deadline {
            bridge.outbox.drain(&mut out);
            thread::sleep(Duration::from_millis(1));
        }
        out
    }

    fn attach_counting(bridge: &Bridge) -> Arc<AtomicUsize> {
        let wakes = Arc::new(AtomicUsize::new(0));
        let w = Arc::clone(&wakes);
        bridge.outbox.attach(move || {
            w.fetch_add(1, Ordering::SeqCst);
            true
        });
        wakes
    }

    #[test]
    fn the_first_listing_carries_the_online_facts_then_the_rest_follow() {
        let mut bridge = Bridge::start(fake(), None).unwrap();
        attach_counting(&bridge);
        bridge.send(EngineCommand::Discover).unwrap();
        let got = events(&bridge, 3);
        let EngineEvent::Targets { rows, requested } = &got[0] else {
            panic!("{got:?}");
        };
        assert_eq!(*requested, None);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].target, online());
        let facts = rows[0].facts.as_ref().expect("the online facts come first");
        assert_eq!(
            &*facts.edition, "Professional<U+0007>",
            "controls are escaped"
        );
        assert!(rows[1].facts.is_none(), "offline hives are read after");
        assert!(matches!(got[1], EngineEvent::Facts(key, _) if key == rows[1].key));
        let EngineEvent::Targets { rows: again, .. } = &got[2] else {
            panic!("{got:?}");
        };
        assert!(!again[2].readable, "E: is listed disabled");
        assert!(bridge.shutdown());
    }

    /// TD-0009 A5.5: activating a target reads its journal for Activity: newest first, each with
    /// the undo that undid it, its op cleaned; an interrupted job reads so; an unreadable folder is
    /// `None`.
    #[test]
    fn activating_a_target_reports_its_history() {
        let mut bridge = Bridge::start(fake(), None).unwrap();
        attach_counting(&bridge);
        bridge.send(EngineCommand::Discover).unwrap();
        let got = events(&bridge, 3);
        let EngineEvent::Targets { rows, .. } = &got[0] else {
            panic!("{got:?}");
        };
        let keys: Vec<_> = rows.iter().map(|r| r.key).collect();
        for &key in &keys {
            bridge.send(EngineCommand::Activate(key)).unwrap();
        }
        let got = events(&bridge, 3);
        let history = |i: usize| match &got[i] {
            EngineEvent::History { target, rows } if *target == keys[i] => rows.clone(),
            other => panic!("{other:?}"),
        };
        let online = history(0).expect("readable");
        assert_eq!(
            online.iter().map(|r| r.job).collect::<Vec<_>>(),
            [job(2), job(1)]
        );
        assert_eq!(
            (online[0].undone_by, online[1].undone_by),
            (None, Some(job(2)))
        );
        assert_eq!(
            &*online[1].op, "features.enable<U+001B>",
            "controls are escaped"
        );
        assert_eq!(
            (online[1].applied, online[1].state),
            (2, JobState::Completed)
        );
        let d = history(1).expect("readable");
        assert_eq!(d[0].state, JobState::Interrupted);
        assert_eq!(history(2), None, "E:'s journal can't be read");
        assert!(bridge.shutdown());
    }

    #[test]
    fn keys_are_stable_across_listings() {
        let mut bridge = Bridge::start(fake(), None).unwrap();
        attach_counting(&bridge);
        bridge.send(EngineCommand::Discover).unwrap();
        bridge.send(EngineCommand::Discover).unwrap();
        let got = events(&bridge, 4);
        let keys = |e: &EngineEvent| match e {
            EngineEvent::Targets { rows, .. } => rows.iter().map(|r| r.key).collect::<Vec<_>>(),
            _ => Vec::new(),
        };
        let listings: Vec<_> = got.iter().map(keys).filter(|k| !k.is_empty()).collect();
        assert!(listings.len() >= 2, "{got:?}");
        assert!(listings.windows(2).all(|w| w[0] == w[1]));
        assert!(bridge.shutdown());
    }

    #[test]
    fn a_requested_folder_is_listed_and_reported_and_a_bad_one_says_so() {
        let spec = (
            TargetSpec::Root(PathBuf::from("F:\\mnt")),
            "F:\\mnt".to_owned(),
        );
        let mut bridge = Bridge::start(fake(), Some(spec)).unwrap();
        attach_counting(&bridge);
        bridge.send(EngineCommand::Discover).unwrap();
        let got = events(&bridge, 1);
        let EngineEvent::Targets { rows, requested } = &got[0] else {
            panic!("{got:?}");
        };
        let key = requested.expect("F:\\mnt resolved");
        assert!(
            rows.iter()
                .any(|r| r.key == key && r.target == offline("F:\\mnt"))
        );
        bridge
            .send(EngineCommand::AddFolder("G:\\nothing".into()))
            .unwrap();
        let got = events(&bridge, 4);
        assert!(
            got.iter()
                .any(|e| *e == EngineEvent::NotWindows("G:\\nothing".into())),
            "{got:?}"
        );
        assert!(bridge.shutdown());
    }

    #[test]
    fn a_failed_wake_is_retried_until_it_goes_through() {
        let mut bridge = Bridge::start(fake(), None).unwrap();
        let tries = Arc::new(AtomicUsize::new(0));
        let ok = Arc::new(AtomicBool::new(false));
        let (t, o) = (Arc::clone(&tries), Arc::clone(&ok));
        bridge.outbox.attach(move || {
            t.fetch_add(1, Ordering::SeqCst);
            o.load(Ordering::SeqCst)
        });
        bridge.send(EngineCommand::Discover).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while tries.load(Ordering::SeqCst) < 6 && Instant::now() < deadline {
            thread::sleep(RETRY);
        }
        assert!(tries.load(Ordering::SeqCst) >= 6, "retried every 50 ms");
        ok.store(true, Ordering::SeqCst);
        thread::sleep(RETRY * 3);
        let settled = tries.load(Ordering::SeqCst);
        thread::sleep(RETRY * 4);
        assert_eq!(
            tries.load(Ordering::SeqCst),
            settled,
            "no retries once a wake went through"
        );
        assert_ne!(events(&bridge, 1), Vec::<EngineEvent>::new());
        assert!(bridge.shutdown());
    }

    #[test]
    fn a_full_queue_is_busy_and_never_blocks() {
        let (open, gate): (Sender<()>, _) = mpsc::channel();
        let slow = Fake {
            gate: Some(Mutex::new(gate)),
        };
        let mut bridge = Bridge::start(slow, None).unwrap();
        attach_counting(&bridge);
        // The first Discover blocks the thread; the queue then fills.
        let mut sent = 0;
        let refused = loop {
            match bridge.send(EngineCommand::Discover) {
                Ok(()) => sent += 1,
                Err(e) => break e,
            }
            assert!(sent <= COMMANDS + 1, "the queue is bounded");
        };
        assert_eq!(refused, NotSent::Busy);
        for _ in 0..=sent {
            let _ = open.send(());
        }
        assert!(bridge.shutdown(), "Shutdown joins once the queue drains");
    }

    #[test]
    fn a_panicking_engine_stops_the_bridge() {
        struct Panics;
        impl Engine for Panics {
            fn discover(&mut self) -> Vec<Target> {
                panic!("a bug");
            }
            fn facts(&mut self, _: &Target) -> Option<identity::Facts> {
                None
            }
            fn resolve(&mut self, _: &TargetSpec) -> Option<Target> {
                None
            }
            fn history(&mut self, _: &Target) -> Option<Vec<JournalEntry>> {
                None
            }
        }
        let mut bridge = Bridge::start(Panics, None).unwrap();
        attach_counting(&bridge);
        bridge.send(EngineCommand::Discover).unwrap();
        assert_eq!(events(&bridge, 1), [EngineEvent::Stopped]);
        assert!(bridge.shutdown());
        assert!(bridge.send(EngineCommand::Discover).is_err());
    }
}
