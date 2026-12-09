//! `dismpro.exe`'s arguments (TD-0009 A5.5): `--target <spec>` in `dismpro-cli`'s grammar, and
//! the hidden probe arguments (`--materials`, `--size`, `--ui-probe first-frame|idle|target
//! --probe-out <file>`), which `dpro_win::gui::probe::Args` parses. Pure, so T1 tests it.

use std::ffi::OsString;

use dpro_engine::target_spec::{self, TargetSpec};

/// What `dismpro.exe` was started with.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Args {
    /// `--target`'s text.
    pub(crate) target: Option<String>,
    /// The rest, for the probe's parser.
    pub(crate) probe: Vec<OsString>,
}

impl Args {
    /// Takes `--target <spec>` out of `args`; the rest is the probe's.
    ///
    /// # Errors
    /// `--target` without a value.
    pub(crate) fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Self, String> {
        let mut parsed = Self::default();
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            if arg == "--target" {
                let value = args.next().ok_or("--target needs a value")?;
                parsed.target = Some(value.to_string_lossy().into_owned());
            } else {
                parsed.probe.push(arg);
            }
        }
        Ok(parsed)
    }

    /// `--target`'s spec with its text, or the text that doesn't parse. A bad spec starts the app
    /// normally with an info bar (A5.4), so it's kept, not refused.
    pub(crate) fn target(&self) -> Option<Result<(TargetSpec, String), String>> {
        let text = self.target.clone()?;
        Some(match target_spec::parse(&text) {
            Ok(spec) => Ok((spec, text)),
            Err(_) => Err(text),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn parse(args: &[&str]) -> Result<Args, String> {
        Args::parse(args.iter().map(OsString::from))
    }

    #[test]
    fn takes_the_target_and_leaves_the_rest() {
        let args = parse(&["--ui-probe", "target", "--target", "D:", "--probe-out", "o"]).unwrap();
        assert_eq!(
            args.target(),
            Some(Ok((
                TargetSpec::Root(PathBuf::from("D:\\")),
                "D:".to_owned()
            )))
        );
        assert_eq!(args.probe, ["--ui-probe", "target", "--probe-out", "o"]);
    }

    #[test]
    fn keeps_a_bad_spec_for_the_info_bar() {
        let args = parse(&["--target", "nowhere"]).unwrap();
        assert_eq!(args.target(), Some(Err("nowhere".to_owned())));
        assert!(parse(&["--target"]).is_err());
        assert_eq!(parse(&[]).unwrap().target(), None);
    }
}
