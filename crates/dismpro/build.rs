//! Embeds `dismpro.manifest` into `dismpro.exe` (TD-0009 A5.5), as dismpro-cli's build.rs embeds
//! its own: resource 1 (`RT_MANIFEST`), with the file's own trustInfo.
#![allow(
    clippy::print_stdout,
    reason = "cargo reads build-script directives from stdout"
)]

use std::{env, path::Path};

fn main() -> Result<(), env::VarError> {
    println!("cargo:rerun-if-changed=dismpro.manifest");
    let windows = env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows");
    let msvc = env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|e| e == "msvc");
    if !(windows && msvc) {
        return Ok(());
    }
    let manifest = Path::new(&env::var("CARGO_MANIFEST_DIR")?).join("dismpro.manifest");
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!(
        "cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}",
        manifest.display()
    );
    println!("cargo:rustc-link-arg-bins=/MANIFESTUAC:NO");
    Ok(())
}
