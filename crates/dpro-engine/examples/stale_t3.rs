//! T3 probe of the facade's stale check on a real offline image (TD-0009 A6.3, A6.9, U32). It
//! checks the design's two unverified claims, through the facade with `DismBackend`:
//! - `DISM.exe /Image:… /Enable-Feature` (or `/Disable-Feature`) moves the CBS pair or
//!   `Sessions.xml`, so a plan made before it is refused as `Stale(Servicing)`;
//! - a journal file another process creates moves the journal folder, so a plan made before it
//!   is refused as `Stale(OtherJob)`.
//!
//! Neither refusal may leave a journal file. Between them a fresh plan applies, and the probe
//! times the basis check and the hand-off to `started` (U32, advisory). It leaves the image as
//! it was: DISM.exe flips the feature and back, and the facade undoes its own job.
//!
//! ```text
//! stale_t3 <image root> [feature]     default feature: TelnetClient (as smoke.ps1)
//! stale_t3 --create-job <volume>      (the child) adds a file to the volume's journal folder
//! ```
//!
//! A dev tool, never shipped; the T3 job runs it elevated.

use std::process::ExitCode;

fn main() -> ExitCode {
    #[cfg(windows)]
    {
        probe::main()
    }
    #[cfg(not(windows))]
    {
        ExitCode::FAILURE
    }
}

#[cfg(windows)]
mod probe {
    use std::{
        env, fs,
        io::Write as _,
        path::{Path, PathBuf},
        process::{Command, ExitCode},
        time::{Duration, Instant},
    };

    use dpro_core::{cancel::CancelToken, plan::Plan};
    use dpro_engine::{
        basis::Drift,
        dism_target::DismTarget,
        facade::{Approval, Approver, Facade, PlanId, Refusal},
        journal::JobStatus,
        paths,
        request::OpRequest,
        target_spec::{Resolved, TargetSpec},
        undo,
    };
    use dpro_win::dism::{DismApi, LogLevel};

    /// One report line on stdout.
    macro_rules! say {
        ($($arg:tt)*) => {{
            // ignore: a closed stdout only loses the report.
            let _ = writeln!(std::io::stdout().lock(), $($arg)*);
        }};
    }

    type Probe<'api> = Facade<DismTarget<'api>>;

    pub(crate) fn main() -> ExitCode {
        let args: Vec<String> = env::args().skip(1).collect();
        let result = match args.as_slice() {
            [flag, volume] if flag == "--create-job" => create_job(Path::new(volume)),
            [root] => run(Path::new(root), "TelnetClient"),
            [root, feature] => run(Path::new(root), feature),
            _ => Err("usage: stale_t3 <image root> [feature]".to_owned()),
        };
        match result {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                say!("FAIL: {e}");
                ExitCode::FAILURE
            }
        }
    }

    /// The child: a job file from another process, as a second DISM Pro would write it.
    fn create_job(volume: &Path) -> Result<(), String> {
        let path = paths::journal_file(volume, paths::new_job_id());
        let mut file = fs::File::options()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        file.write_all(b"stale_t3").map_err(|e| e.to_string())?;
        say!("{}", path.display());
        Ok(())
    }

    fn run(root: &Path, feature: &str) -> Result<(), String> {
        let resolved =
            Resolved::new(&TargetSpec::Root(root.to_path_buf())).map_err(|e| e.to_string())?;
        let volume = resolved.volume_root.clone();
        hives("before the session", root);
        let api = DismApi::initialize(LogLevel::Errors, None, None).map_err(|e| e.to_string())?;
        let target = DismTarget::open(&api, resolved).map_err(|e| e.to_string())?;
        hives("with the session open", root);
        let mut f = Facade::new(target);
        say!("resolved: {:?}", f.target().resolved());
        match dpro_engine::registry::OfflineRegistry::load(&f.target().resolved().windows_dir) {
            Ok(r) => say!("offline registry: loads, dirty={}", r.is_dirty()),
            Err(e) => say!("offline registry: {e} ({e:?})"),
        }
        let enabled = undo::feature_entries(f.target().session())
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|e| e.name.eq_ignore_ascii_case(feature))
            .ok_or_else(|| format!("{feature} isn't in the image"))?
            .enabled;
        say!("{feature} enabled={enabled}");
        let flip = || OpRequest::Features {
            names: vec![feature.to_owned()],
            enable: !enabled,
        };
        let token = CancelToken::new();
        {
            use dpro_engine::facade::FacadeTarget as _;
            let t = Instant::now();
            let reg = f.target().registry();
            say!("target registry(): {} in {:?}", reg.is_some(), t.elapsed());
            let t = Instant::now();
            let direct = f.target_mut().plan(&flip(), &token);
            say!(
                "target plan(): {:?} in {:?}",
                direct.as_ref().map(|p| p.changes().len()),
                t.elapsed()
            );
            let t = Instant::now();
            let reg = f.target().registry();
            say!("target registry() after: {} in {:?}", reg.is_some(), t.elapsed());
        }

        // A6.3 verify 1: servicing from DISM.exe makes the plan stale.
        let (stale, _) = timed("plan", || f.plan(flip(), &token)).map_err(|e| format!("{e:?}"))?;
        let files = journal_files(&volume);
        dism_exe(root, feature, !enabled)?;
        dism_exe(root, feature, enabled)?;
        let refused = apply(&mut f, stale, &token);
        expect_stale(refused, |d| matches!(d, Drift::Servicing), "Servicing")?;
        same_files(&volume, files)?;

        // A fresh plan applies; time the check and the hand-off.
        let (fresh, _) = timed("plan", || f.plan(flip(), &token)).map_err(|e| format!("{e:?}"))?;
        time_checks(&f, fresh)?;
        let job = applied(&mut f, fresh, &token)?;

        // A6.3 verify 2: another process's job file makes the plan stale.
        let undo = OpRequest::Undo { job };
        let (other, _) = f.plan(undo.clone(), &token).map_err(|e| format!("{e:?}"))?;
        let files = journal_files(&volume);
        let child = child_job(&volume)?;
        let refused = apply(&mut f, other, &token);
        let _ = fs::remove_file(&child); // ignore: best-effort; a leftover only lists as unreadable
        expect_stale(refused, |d| matches!(d, Drift::OtherJob), "OtherJob")?;
        same_files(&volume, files)?;

        // Undo the facade's own job, leaving the image as it was.
        let (back, _) = f.plan(undo, &token).map_err(|e| format!("{e:?}"))?;
        applied(&mut f, back, &token)?;
        let now = undo::feature_entries(f.target().session())
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|e| e.name.eq_ignore_ascii_case(feature))
            .is_some_and(|e| e.enabled);
        if now != enabled {
            return Err(format!("{feature} enabled={now} after the undo"));
        }
        say!("ok: the image is as it was");
        Ok(())
    }

    /// Diagnostic: whether the image's hives read, and which hives Windows has loaded from it.
    fn hives(when: &str, root: &Path) {
        let config = root.join("Windows").join("System32").join("config");
        for name in ["SOFTWARE", "SYSTEM"] {
            match dpro_engine::regf::Regf::open(&config.join(name)) {
                Ok(h) => say!("hive {name} {when}: parsed, dirty={}", h.is_dirty()),
                Err(e) => say!("hive {name} {when}: {e} ({e:?})"),
            }
        }
        let out = std::process::Command::new("reg")
            .args(["query", r"HKLM\SYSTEM\CurrentControlSet\Control\hivelist"])
            .output();
        if let Ok(out) = out {
            for line in String::from_utf8_lossy(&out.stdout).lines() {
                if line.contains("t3-image") || line.to_ascii_uppercase().contains("TEMP") {
                    say!("hivelist {when}: {}", line.trim());
                }
            }
        }
    }

    fn approval(plan: &Plan) -> Approval {
        Approval {
            confirmation: plan.required_confirmation(),
            typed: Some(plan.summary().changes),
            by: Approver::User,
        }
    }

    fn apply(
        f: &mut Probe<'_>,
        id: PlanId,
        token: &CancelToken,
    ) -> Result<dpro_engine::facade::Started, Refusal> {
        let plan = f.plan_of(id).ok_or(Refusal::UnknownPlan)?;
        f.apply(id, approval(&plan), token, |job| {
            say!("FAIL: job {job} started");
        })
    }

    fn expect_stale(
        r: Result<dpro_engine::facade::Started, Refusal>,
        is: impl Fn(&Drift) -> bool,
        name: &str,
    ) -> Result<(), String> {
        match r {
            Err(Refusal::Stale(d)) if is(&d) => {
                say!("ok: refused as Stale({name})");
                Ok(())
            }
            Err(other) => Err(format!("expected Stale({name}), got {other:?}")),
            Ok(s) => Err(format!("expected Stale({name}), job {} ran", s.job)),
        }
    }

    /// Applies `id`; the job must complete. Prints the time to `started` (U32's hand-off).
    fn applied(
        f: &mut Probe<'_>,
        id: PlanId,
        token: &CancelToken,
    ) -> Result<dpro_core::id::JobId, String> {
        let plan = f.plan_of(id).ok_or("the plan went")?;
        let t = Instant::now();
        let mut handoff = None;
        let started = f
            .apply(id, approval(&plan), token, |_| handoff = Some(t.elapsed()))
            .map_err(|e| format!("apply refused: {e:?}"))?;
        let summary = started.result.map_err(|e| e.to_string())?;
        if summary.status != JobStatus::Completed || summary.failed != 0 {
            return Err(format!("job {}: {summary:?}", started.job));
        }
        say!(
            "ok: job {} applied {} change(s) in {:?}; hand-off to started {:?}",
            started.job,
            summary.applied,
            t.elapsed(),
            handoff.unwrap_or_default()
        );
        Ok(started.job)
    }

    /// U32: the check on the actor, without volumes (2 values + 2 stats; budget 2 ms).
    fn time_checks(f: &Probe<'_>, id: PlanId) -> Result<(), String> {
        let mut times: Vec<Duration> = Vec::with_capacity(20);
        for _ in 0..20 {
            let t = Instant::now();
            f.check(id).map_err(|e| format!("check: {e:?}"))?;
            times.push(t.elapsed());
        }
        times.sort_unstable();
        say!(
            "U32 check (advisory, budget 2 ms): p50 {:?}, max {:?} over {}",
            times[times.len() / 2],
            times[times.len() - 1],
            times.len()
        );
        Ok(())
    }

    fn timed<R>(what: &str, f: impl FnOnce() -> R) -> R {
        let t = Instant::now();
        let r = f();
        say!("{what}: {:?}", t.elapsed());
        r
    }

    fn journal_files(volume: &Path) -> usize {
        fs::read_dir(paths::journal_dir(volume)).map_or(0, Iterator::count)
    }

    fn same_files(volume: &Path, before: usize) -> Result<(), String> {
        let now = journal_files(volume);
        if now == before {
            say!("ok: no new journal file ({now})");
            Ok(())
        } else {
            Err(format!("journal files {before} -> {now}"))
        }
    }

    fn child_job(volume: &Path) -> Result<PathBuf, String> {
        let exe = env::current_exe().map_err(|e| e.to_string())?;
        let out = Command::new(exe)
            .arg("--create-job")
            .arg(volume)
            .output()
            .map_err(|e| e.to_string())?;
        let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        if !out.status.success() {
            return Err(format!("child: {text}"));
        }
        say!("child wrote {text}");
        Ok(PathBuf::from(text))
    }

    fn dism_exe(root: &Path, feature: &str, enable: bool) -> Result<(), String> {
        let windows = env::var_os("SystemRoot").ok_or("no SystemRoot")?;
        let dism = Path::new(&windows).join("System32").join("Dism.exe");
        let verb = if enable {
            "/Enable-Feature"
        } else {
            "/Disable-Feature"
        };
        let t = Instant::now();
        let out = Command::new(dism)
            .arg(format!("/Image:{}", root.display()))
            .arg(verb)
            .arg(format!("/FeatureName:{feature}"))
            .args(["/NoRestart", "/English"])
            .output()
            .map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(format!(
                "DISM.exe {verb} exit {:?}: {}",
                out.status.code(),
                String::from_utf8_lossy(&out.stdout).trim()
            ));
        }
        say!("DISM.exe {verb} {feature}: {:?}", t.elapsed());
        Ok(())
    }
}
