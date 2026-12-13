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
    cell::Cell,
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
        ApplyRefusal, EngineCommand, EngineEvent, Facts, HISTORY_PAGE, HistoryRow, JobState,
        Outbox, PlanError, SharedPlan, TargetKey, TargetRow,
    },
};
use dpro_core::{
    cancel::CancelToken,
    id::JobId,
    request::OpRequest,
    review::{Approval, Drift, PlanId, RequestId},
    target::Target,
};
use dpro_engine::{
    facade::Refusal,
    identity,
    journal::{self, JobStatus, JournalEntry},
    paths,
    target_spec::TargetSpec,
};

use crate::servicing::{Host, Servicing, Unavailable, ended, plan_error, refusal, serve};

/// The command queue's length (A5.5).
pub(crate) const COMMANDS: usize = 64;
/// The plans and applies whose cancel tokens are kept.
const CANCELS: usize = 16;

/// What a kept cancel token stops.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cancel {
    Plan(RequestId),
    Apply(PlanId),
}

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
    /// The facade's thread (A6.5), started with the bridge. By default, one whose targets all
    /// read as gone.
    ///
    /// # Errors
    /// The thread couldn't be spawned.
    fn servicing(&self) -> std::io::Result<Servicing> {
        Servicing::start(|rx| serve(&mut Unavailable, &rx))
    }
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
        let servicing = engine.servicing()?;
        let thread = {
            let outbox = Arc::clone(&outbox);
            thread::Builder::new()
                .name("bridge".into())
                .spawn(move || run(engine, servicing, &rx, &outbox, requested))?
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
    servicing: Servicing,
    rx: &Receiver<EngineCommand>,
    outbox: &Arc<Outbox>,
    requested: Option<(TargetSpec, String)>,
) {
    let mut state = State {
        engine,
        servicing,
        shared: Arc::clone(outbox),
        cancels: Vec::new(),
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
    /// The facade's thread: plans, checks and applies run there.
    servicing: Servicing,
    /// The outbox, for the facade's thread to answer into.
    shared: Arc<Outbox>,
    /// The tokens of the plans and applies in flight, newest last; at most [`CANCELS`].
    cancels: Vec<(Cancel, CancelToken)>,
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
            EngineCommand::Plan { req, target, op } => self.plan(req, target, op),
            EngineCommand::CancelPlan(req) => self.cancel(Cancel::Plan(req)),
            EngineCommand::Check { target, plan } => self.check(target, plan),
            EngineCommand::Apply {
                target,
                plan,
                approval,
            } => self.apply(target, plan, approval),
            EngineCommand::CancelApply(plan) => self.cancel(Cancel::Apply(plan)),
            EngineCommand::Discard { target, plan } => {
                if let Some(t) = self.target(target) {
                    self.servicing
                        .submit(Box::new(move |h: &mut dyn Host| h.discard(&t, plan)));
                }
            }
            EngineCommand::Shutdown => {}
        }
    }

    fn target(&self, key: TargetKey) -> Option<Target> {
        self.known
            .iter()
            .find(|k| k.key == key)
            .map(|k| k.target.clone())
    }

    /// A token for `what`, kept until [`CANCELS`] newer ones came.
    fn token(&mut self, what: Cancel) -> CancelToken {
        let token = CancelToken::new();
        if self.cancels.len() == CANCELS {
            self.cancels.remove(0);
        }
        self.cancels.push((what, token.clone()));
        token
    }

    fn cancel(&mut self, what: Cancel) {
        if let Some((_, token)) = self.cancels.iter().find(|(w, _)| *w == what) {
            token.cancel();
        }
    }

    /// Plans on the facade's thread, which answers `Planned` or `PlanFailed`; nothing once the
    /// drawer cancelled it.
    fn plan(&mut self, req: RequestId, key: TargetKey, op: OpRequest) {
        let outbox = Arc::clone(&self.shared);
        let Some(target) = self.target(key) else {
            outbox.push(EngineEvent::PlanFailed {
                req,
                error: PlanError::TargetGone,
            });
            return;
        };
        let cancel = self.token(Cancel::Plan(req));
        let sent = self.servicing.submit(Box::new(move |h: &mut dyn Host| {
            let event = match h.plan(&target, op, &cancel) {
                Ok((id, plan)) => Some(EngineEvent::Planned {
                    req,
                    id,
                    plan: SharedPlan(plan),
                    made_at: paths::now(),
                }),
                Err(failure) => {
                    plan_error(failure).map(|error| EngineEvent::PlanFailed { req, error })
                }
            };
            if let Some(event) = event {
                outbox.push(event);
            }
        }));
        if !sent {
            self.shared.push(EngineEvent::Stopped);
        }
    }

    /// The early check, answered as `Checked`: a plan the engine forgot reads as current, and
    /// the apply says so.
    fn check(&mut self, key: TargetKey, plan: PlanId) {
        let outbox = Arc::clone(&self.shared);
        let Some(target) = self.target(key) else {
            outbox.push(EngineEvent::Checked {
                plan,
                drift: Some(Drift::TargetGone),
            });
            return;
        };
        self.servicing.submit(Box::new(move |h: &mut dyn Host| {
            let drift = match h.check(&target, plan) {
                Err(Refusal::Stale(drift)) => Some(drift),
                Err(Refusal::TargetGone) => Some(Drift::TargetGone),
                _ => None,
            };
            outbox.push(EngineEvent::Checked { plan, drift });
        }));
    }

    /// Applies on the facade's thread: `Started` once the journal's `Begin` is durable, the
    /// job's progress, then `JobEnded`; or `Refused`.
    fn apply(&mut self, key: TargetKey, plan: PlanId, approval: Approval) {
        let outbox = Arc::clone(&self.shared);
        let Some(target) = self.target(key) else {
            outbox.push(EngineEvent::Refused {
                plan,
                why: ApplyRefusal::TargetGone,
            });
            return;
        };
        let cancel = self.token(Cancel::Apply(plan));
        self.servicing.submit(Box::new(move |h: &mut dyn Host| {
            // The job's id, once `started` has it, for its progress.
            let job = Cell::new(None);
            let mut started = |id: JobId| {
                job.set(Some(id));
                outbox.push(EngineEvent::Started { plan, job: id });
            };
            let mut progress = |done: u32, total: u32| {
                if let Some(id) = job.get() {
                    outbox.push(EngineEvent::Progress {
                        job: id,
                        done,
                        total,
                    });
                }
            };
            let result = h.apply(
                &target,
                plan,
                approval,
                &cancel,
                &mut started,
                &mut progress,
            );
            match result {
                Ok(s) => outbox.push(EngineEvent::JobEnded {
                    target: key,
                    job: s.job,
                    state: ended(&s),
                }),
                Err(r) => outbox.push(EngineEvent::Refused {
                    plan,
                    why: refusal(&r),
                }),
            }
        }));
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
pub(crate) fn spec_of(target: &Target) -> TargetSpec {
    match target {
        Target::Online { .. } => TargetSpec::Online,
        Target::OfflineInstall { root, .. } => TargetSpec::Root(root.clone()),
        Target::MountedImage { mount_dir, .. } => TargetSpec::Image(mount_dir.clone()),
    }
}

#[cfg(windows)]
impl Engine for WindowsEngine {
    /// DISM's facade thread: the API and a session per target, on one thread (A6.5).
    fn servicing(&self) -> std::io::Result<Servicing> {
        Servicing::start(|rx| crate::servicing::dism::run(&rx))
    }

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

    /// A facade's host that plans 3 reversible changes, applies with two progress steps, and
    /// reads as drifted when `stale`. `Purge` fails as offline-only.
    struct FakeHost {
        stale: bool,
        plans: Vec<PlanId>,
    }

    impl Host for FakeHost {
        fn plan(
            &mut self,
            _: &Target,
            op: OpRequest,
            cancel: &CancelToken,
        ) -> Result<(PlanId, Arc<dpro_core::plan::Plan>), dpro_engine::facade::PlanFailure>
        {
            use dpro_engine::facade::PlanFailure;
            if cancel.is_cancelled() {
                return Err(PlanFailure::Cancelled);
            }
            if matches!(op, OpRequest::Purge) {
                return Err(PlanFailure::OfflineOnly);
            }
            if matches!(op, OpRequest::Features { .. }) {
                // A slow plan: it waits for its token, 5 s at most.
                let deadline = Instant::now() + Duration::from_secs(5);
                while !cancel.is_cancelled() && Instant::now() < deadline {
                    thread::sleep(Duration::from_millis(1));
                }
                return Err(PlanFailure::Cancelled);
            }
            let id = PlanId::next();
            self.plans.push(id);
            Ok((id, Arc::new(crate::plans::reversible(3))))
        }

        fn check(&mut self, _: &Target, id: PlanId) -> Result<(), Refusal> {
            if !self.plans.contains(&id) {
                Err(Refusal::UnknownPlan)
            } else if self.stale {
                Err(Refusal::Stale(Drift::OtherJob))
            } else {
                Ok(())
            }
        }

        fn apply(
            &mut self,
            _: &Target,
            id: PlanId,
            _: Approval,
            _: &CancelToken,
            started: &mut dyn FnMut(JobId),
            progress: &mut dyn FnMut(u32, u32),
        ) -> Result<dpro_engine::facade::Started, Refusal> {
            use dpro_engine::job::JobSummary;
            if !self.plans.contains(&id) {
                return Err(Refusal::UnknownPlan);
            }
            self.plans.retain(|p| *p != id);
            started(job(9));
            progress(1, 2);
            progress(2, 2);
            Ok(dpro_engine::facade::Started {
                job: job(9),
                result: Ok(JobSummary {
                    status: JobStatus::Completed,
                    applied: 2,
                    failed: 0,
                    reboot_required: false,
                    syncs: 1,
                }),
            })
        }

        fn discard(&mut self, _: &Target, id: PlanId) {
            self.plans.retain(|p| *p != id);
        }
    }

    /// [`Fake`] with [`FakeHost`] as its facade's thread.
    struct WithHost {
        fake: Fake,
        stale: bool,
    }

    impl Engine for WithHost {
        fn discover(&mut self) -> Vec<Target> {
            self.fake.discover()
        }
        fn facts(&mut self, target: &Target) -> Option<identity::Facts> {
            self.fake.facts(target)
        }
        fn resolve(&mut self, spec: &TargetSpec) -> Option<Target> {
            self.fake.resolve(spec)
        }
        fn history(&mut self, target: &Target) -> Option<Vec<JournalEntry>> {
            self.fake.history(target)
        }
        fn servicing(&self) -> std::io::Result<Servicing> {
            let stale = self.stale;
            Servicing::start(move |rx| {
                serve(
                    &mut FakeHost {
                        stale,
                        plans: Vec::new(),
                    },
                    &rx,
                );
            })
        }
    }

    /// Drains until an event `want` matches came, for a few seconds at most; the events up to
    /// it.
    fn until(bridge: &Bridge, want: impl Fn(&EngineEvent) -> bool) -> Vec<EngineEvent> {
        let mut out = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !out.iter().any(&want) {
            assert!(Instant::now() < deadline, "no such event in {out:?}");
            bridge.outbox.drain(&mut out);
            thread::sleep(Duration::from_millis(1));
        }
        out
    }

    /// A bridge over [`WithHost`] that has listed its targets: the online one's key.
    fn listed(stale: bool) -> (Bridge, TargetKey) {
        let bridge = Bridge::start(
            WithHost {
                fake: fake(),
                stale,
            },
            None,
        )
        .unwrap();
        bridge.send(EngineCommand::Discover).unwrap();
        let got = until(&bridge, |e| matches!(e, EngineEvent::Targets { .. }));
        let Some(EngineEvent::Targets { rows, .. }) = got.last() else {
            panic!("{got:?}");
        };
        (bridge, rows[0].key)
    }

    fn approval() -> Approval {
        Approval {
            confirmation: dpro_core::plan::Confirmation::Click,
            typed: None,
            by: dpro_core::review::Approver::User,
        }
    }

    #[test]
    fn a_plan_is_checked_applied_with_its_progress_and_its_job_ends() {
        let (mut bridge, key) = listed(false);
        let req = RequestId::next();
        bridge
            .send(EngineCommand::Plan {
                req,
                target: key,
                op: OpRequest::Undo { job: job(1) },
            })
            .unwrap();
        let got = until(&bridge, |e| matches!(e, EngineEvent::Planned { .. }));
        let Some(&EngineEvent::Planned {
            req: answered,
            id,
            ref plan,
            ..
        }) = got.last()
        else {
            panic!("{got:?}");
        };
        assert_eq!((answered, plan.0.changes().len()), (req, 3));

        bridge
            .send(EngineCommand::Check {
                target: key,
                plan: id,
            })
            .unwrap();
        let got = until(&bridge, |e| matches!(e, EngineEvent::Checked { .. }));
        assert_eq!(
            got.last(),
            Some(&EngineEvent::Checked {
                plan: id,
                drift: None
            })
        );

        bridge
            .send(EngineCommand::Apply {
                target: key,
                plan: id,
                approval: approval(),
            })
            .unwrap();
        let got = until(&bridge, |e| matches!(e, EngineEvent::JobEnded { .. }));
        assert!(
            got.contains(&EngineEvent::Started {
                plan: id,
                job: job(9)
            }),
            "{got:?}"
        );
        assert!(
            got.iter().any(
                |e| matches!(e, EngineEvent::Progress { job: j, done: 2, total: 2 } if *j == job(9))
            ),
            "{got:?}"
        );
        // Progress drains after the queued events: its slot holds the latest only.
        assert!(
            got.contains(&EngineEvent::JobEnded {
                target: key,
                job: job(9),
                state: JobState::Completed
            }),
            "{got:?}"
        );

        // Applied, the plan is gone: a second apply is refused before anything starts.
        bridge
            .send(EngineCommand::Apply {
                target: key,
                plan: id,
                approval: approval(),
            })
            .unwrap();
        let got = until(&bridge, |e| matches!(e, EngineEvent::Refused { .. }));
        assert_eq!(
            got.last(),
            Some(&EngineEvent::Refused {
                plan: id,
                why: ApplyRefusal::UnknownPlan
            })
        );
        assert!(bridge.shutdown());
    }

    #[test]
    fn a_stale_target_a_failed_plan_and_an_unknown_target_say_why() {
        let (mut bridge, key) = listed(true);
        bridge
            .send(EngineCommand::Plan {
                req: RequestId::next(),
                target: key,
                op: OpRequest::Undo { job: job(1) },
            })
            .unwrap();
        let got = until(&bridge, |e| matches!(e, EngineEvent::Planned { .. }));
        let Some(&EngineEvent::Planned { id, .. }) = got.last() else {
            panic!("{got:?}");
        };
        bridge
            .send(EngineCommand::Check {
                target: key,
                plan: id,
            })
            .unwrap();
        let got = until(&bridge, |e| matches!(e, EngineEvent::Checked { .. }));
        assert_eq!(
            got.last(),
            Some(&EngineEvent::Checked {
                plan: id,
                drift: Some(Drift::OtherJob)
            })
        );

        let req = RequestId::next();
        bridge
            .send(EngineCommand::Plan {
                req,
                target: key,
                op: OpRequest::Purge,
            })
            .unwrap();
        let got = until(&bridge, |e| matches!(e, EngineEvent::PlanFailed { .. }));
        assert_eq!(
            got.last(),
            Some(&EngineEvent::PlanFailed {
                req,
                error: PlanError::OfflineOnly
            })
        );

        let req = RequestId::next();
        bridge
            .send(EngineCommand::Plan {
                req,
                target: TargetKey(999),
                op: OpRequest::Purge,
            })
            .unwrap();
        let got = until(&bridge, |e| matches!(e, EngineEvent::PlanFailed { .. }));
        assert_eq!(
            got.last(),
            Some(&EngineEvent::PlanFailed {
                req,
                error: PlanError::TargetGone
            })
        );
        assert!(bridge.shutdown());
    }

    #[test]
    fn a_cancelled_plan_stops_and_answers_nothing() {
        let (mut bridge, key) = listed(false);
        let slow = RequestId::next();
        bridge
            .send(EngineCommand::Plan {
                req: slow,
                target: key,
                op: OpRequest::Features {
                    names: vec!["x".into()],
                    enable: true,
                },
            })
            .unwrap();
        bridge.send(EngineCommand::CancelPlan(slow)).unwrap();
        // The facade's thread runs in order: this plan answers once the slow one stopped.
        let req = RequestId::next();
        bridge
            .send(EngineCommand::Plan {
                req,
                target: key,
                op: OpRequest::Undo { job: job(1) },
            })
            .unwrap();
        let started = Instant::now();
        let got = until(&bridge, |e| matches!(e, EngineEvent::Planned { .. }));
        assert!(
            started.elapsed() < Duration::from_secs(4),
            "the token stopped it"
        );
        assert!(
            got.iter().all(|e| !matches!(
                e,
                EngineEvent::Planned { req: r, .. } | EngineEvent::PlanFailed { req: r, .. }
                    if *r == slow
            )),
            "{got:?}"
        );
        assert!(bridge.shutdown());
    }
}
