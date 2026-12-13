//! TD-0009 A6.9's G1 "Preview drawer" check: slice 3.3c's drawer (`fixtures/preview.rs`) over a
//! fake engine in a real window, with dpro-win's window, GDI presenter and DirectWrite text.
//! "Review changes" opens the drawer on a plan of `--plan N` changes (`plans::grouped`: 50 asks
//! for a hold, 100,000 for the typed count). Each approval the fake engine records is appended to
//! `--approvals <file>`, a line each: the level, then the typed count if any (`TypedCount
//! 100000`, `Hold`). It exits with 1 if DirectWrite is unavailable rather than measure a different
//! program.
//!
//! `preview --plan N --approvals <file> [--size WxH] [--materials auto|solid|glass] [--ui-probe
//! first-frame|idle --probe-out <file>]`. `.github/scripts/ui-gates.ps1` drives it through UI
//! Automation and the keyboard.

#![cfg_attr(windows, windows_subsystem = "windows")]

#[path = "../benches/fixtures/preview.rs"]
mod preview;

use std::process::ExitCode;

fn main() -> ExitCode {
    #[cfg(windows)]
    {
        win::main()
    }
    #[cfg(not(windows))]
    {
        ExitCode::FAILURE
    }
}

#[cfg(windows)]
mod win {
    use std::{ffi::OsString, fs::OpenOptions, io::Write as _, path::PathBuf, process::ExitCode};

    use dpro_app::app::Msg;
    use dpro_ui::{
        Cx,
        materials::GlassPref,
        platform::{self, DirectWrite, Host, Model},
    };
    use dpro_win::gui::{
        Compose, WindowOptions,
        probe::{self, Args, ForceMaterials},
    };

    use crate::preview;

    /// The page's view-model, as the platform hosts it, and where its approvals go.
    #[derive(Debug)]
    struct Page {
        model: preview::Model,
        out: PathBuf,
        written: usize,
    }

    impl Model for Page {
        type Msg = Msg;

        fn view(&self, cx: &mut Cx<'_, Msg>) {
            preview::view(&self.model, cx);
        }

        fn update(&mut self, msg: Msg) {
            self.model.update(msg);
            let new = &self.model.approvals[self.written..];
            if new.is_empty() {
                return;
            }
            if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&self.out) {
                for a in new {
                    let line = a.typed.map_or_else(
                        || format!("{:?}\n", a.confirmation),
                        |n| format!("{:?} {n}\n", a.confirmation),
                    );
                    f.write_all(line.as_bytes()).ok();
                }
            }
            self.written = self.model.approvals.len();
        }
    }

    pub(crate) fn main() -> ExitCode {
        let Some((changes, out, rest)) = own_args(std::env::args_os().skip(1)) else {
            return ExitCode::from(2);
        };
        let Ok(args) = Args::parse(rest) else {
            return ExitCode::from(2);
        };
        probe::arm(&args);
        let options = WindowOptions {
            title: "DISM Pro preview probe",
            size: args.size.unwrap_or((1000, 700)),
            min_size: (500, 400),
            // `platform::run` decides.
            compose: Compose::Never,
            custom_frame: false,
            placement: None,
        };
        let Ok(text) = DirectWrite::new() else {
            return ExitCode::FAILURE;
        };
        let glass = match args.materials {
            ForceMaterials::Auto => GlassPref::Auto,
            ForceMaterials::Solid => GlassPref::Off,
            ForceMaterials::Glass => GlassPref::Force,
        };
        let page = Page {
            model: preview::Model::new(preview::plan(changes)),
            out,
            written: 0,
        };
        match platform::run(&options, Host::new(page, Box::new(text), glass)) {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::FAILURE,
        }
    }

    /// `--plan N` and `--approvals <file>`, taken out of the arguments; the rest are the probe's.
    fn own_args(mut args: impl Iterator<Item = OsString>) -> Option<(u32, PathBuf, Vec<OsString>)> {
        let mut changes = None;
        let mut out = None;
        let mut rest = Vec::new();
        while let Some(arg) = args.next() {
            if arg == "--plan" {
                changes = Some(args.next()?.to_str()?.parse().ok()?);
            } else if arg == "--approvals" {
                out = Some(PathBuf::from(args.next()?));
            } else {
                rest.push(arg);
            }
        }
        Some((changes?, out?, rest))
    }
}
