//! `dismpro.exe`: the GUI (TD-0009 A5), and later the approval UI (`--approval`, A8, ADR-0006).
//!
//! Layer: binary. May depend on any workspace crate except `dpro-sys` (go through `dpro-win`).
//!
//! The startup path (A5.5), with the work the first frame doesn't need kept off the UI thread:
//! 1. the arguments: `--target <spec>`, and the hidden probe arguments; the probe is armed;
//! 2. the catalog;
//! 3. the UI state file, one bounded read, because glass (and from slice 5b the placement, the
//!    theme and the rail) decide the first frame;
//! 4. the bridge thread, which starts discovery at once, in parallel with the rest;
//! 5. DirectWrite: without it a message box says so and the exit code is 1 (A5.10 item 9);
//! 6. the window and its first frame, the pill a skeleton until discovery answers. The paint that
//!    shows the target ends the `target` probe (U24).
//!
//! No DISM session opens at startup: pages open one on demand, on a target actor.

#![forbid(unsafe_code)]
// No console window for the GUI; ignored on non-Windows targets.
#![windows_subsystem = "windows"]
// The window is Windows-only; Linux (T1) builds and tests the pure parts.
#![cfg_attr(not(windows), allow(dead_code))]

mod args;
mod engine;
#[cfg(windows)]
mod preview;
mod servicing;
// The synthetic plans the benches and dpro-app's tests share, for the drawer's text tests.
#[cfg(test)]
#[path = "../../dpro-app/benches/fixtures/plans.rs"]
mod plans;
#[cfg(windows)]
mod shell;
#[cfg(windows)]
mod state;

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
    use std::process::ExitCode;

    use dpro_app::{app::App, engine::EngineEvent};
    use dpro_ui::{
        materials::GlassPref,
        platform::{self, DirectWrite, Host},
    };
    use dpro_win::gui::{
        self, Compose, WindowOptions, WindowPlacement,
        probe::{self, ForceMaterials},
    };

    use crate::{
        args::Args,
        engine::{Bridge, WindowsEngine},
        shell::{self, Shell},
        state,
    };

    /// The window's default client area at 100 % (TD-0009 §4.1), and its least.
    const SIZE: (u32, u32) = (1280, 800);
    const MIN_SIZE: (u32, u32) = (500, 400);

    pub(crate) fn main() -> ExitCode {
        let Ok(args) = Args::parse(std::env::args_os().skip(1)) else {
            return ExitCode::from(2);
        };
        let Ok(probe_args) = probe::Args::parse(args.probe.iter().cloned()) else {
            return ExitCode::from(2);
        };
        probe::arm(&probe_args);
        let strings = shell::catalog();
        // Recent commands this build doesn't have are dropped.
        let prefs = state::load(|id| dpro_app::command::get(id).is_some());
        let (requested, invalid) = match args.target() {
            Some(Ok(spec)) => (Some(spec), None),
            Some(Err(text)) => (None, Some(text)),
            None => (None, None),
        };
        let Ok(bridge) = Bridge::start(WindowsEngine, requested) else {
            return ExitCode::FAILURE;
        };
        if let Some(text) = invalid {
            bridge
                .outbox
                .push(EngineEvent::NotWindows(text.into_boxed_str()));
        }
        let Ok(text) = DirectWrite::new() else {
            gui::error_box(
                &strings.text("shell-title"),
                &strings.text("shell-no-directwrite"),
            );
            return ExitCode::FAILURE;
        };
        let glass = match probe_args.materials {
            // Settings › Appearance's glass is the model's (`Model::glass`), applied live.
            ForceMaterials::Auto => GlassPref::Auto,
            ForceMaterials::Solid => GlassPref::Off,
            ForceMaterials::Glass => GlassPref::Force,
        };
        let winpe = gui::env::Env::read().winpe;
        let title = strings.text("shell-title");
        let options = WindowOptions {
            title: &title,
            size: probe_args.size.unwrap_or(SIZE),
            min_size: MIN_SIZE,
            // `platform::run` decides.
            compose: Compose::Never,
            custom_frame: true,
            // Where it was closed, unless `--size` (G1) asks for a size.
            placement: prefs
                .placement
                .filter(|_| probe_args.size.is_none())
                .map(|p| WindowPlacement {
                    normal: p.normal,
                    maximized: p.maximized,
                    dpi: p.dpi,
                }),
        };
        let model = Shell::new(App::new(prefs, winpe), bridge, strings);
        match platform::run(&options, Host::new(model, Box::new(text), glass)) {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::FAILURE,
        }
    }
}
