//! What a page (or the CLI) asks the engine to plan (TD-0009 A6.5): one variant per mutating
//! operation the GUI and `dismpro-cli` share. Modules add theirs (TD-0010: `Clean { rules }`).

use std::{borrow::Cow, path::PathBuf};

use dpro_core::id::JobId;

/// A request to plan one operation on a target. The target travels beside it (A5's `TargetKey`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpRequest {
    /// `features enable|disable <name>…`.
    Features { names: Vec<String>, enable: bool },
    /// `packages remove <identity>…`.
    PackagesRemove { identities: Vec<String> },
    /// `drivers add <inf|folder>… [--recurse] [--force-unsigned]`.
    DriversAdd {
        paths: Vec<PathBuf>,
        recurse: bool,
        force_unsigned: bool,
    },
    /// `drivers remove <oemN.inf>… [--allow-boot-critical]`.
    DriversRemove {
        published: Vec<String>,
        allow_boot_critical: bool,
    },
    /// `health restore [--source <path>]… [--limit-access]`.
    HealthRestore {
        sources: Vec<PathBuf>,
        limit_access: bool,
    },
    /// `purge`.
    Purge,
    /// `journal undo <job>`: the undo plan of a journaled job.
    Undo { job: JobId },
}

impl OpRequest {
    /// The `dismpro-cli` arguments after `--target <spec>` that plan the same thing, or `None`
    /// when the CLI can't say it exactly (a path that isn't valid Unicode). Never `--yes`: a
    /// pasted command prints the plan and asks (TD-0009 A6.10 item 7). An operand that starts
    /// with `-` follows `--`, so the parser reads it as a name.
    #[must_use]
    pub fn cli_args(&self) -> Option<Vec<Cow<'_, str>>> {
        let mut out: Vec<Cow<'_, str>> = Vec::new();
        match self {
            Self::Features { names, enable } => {
                words(
                    &mut out,
                    &["features", if *enable { "enable" } else { "disable" }],
                );
                operands(&mut out, names.iter().map(|n| Some(n.as_str())))?;
            }
            Self::PackagesRemove { identities } => {
                words(&mut out, &["packages", "remove"]);
                operands(&mut out, identities.iter().map(|n| Some(n.as_str())))?;
            }
            Self::DriversAdd {
                paths,
                recurse,
                force_unsigned,
            } => {
                words(&mut out, &["drivers", "add"]);
                flags(
                    &mut out,
                    &[
                        (*recurse, "--recurse"),
                        (*force_unsigned, "--force-unsigned"),
                    ],
                );
                operands(&mut out, paths.iter().map(|p| p.to_str()))?;
            }
            Self::DriversRemove {
                published,
                allow_boot_critical,
            } => {
                words(&mut out, &["drivers", "remove"]);
                flags(&mut out, &[(*allow_boot_critical, "--allow-boot-critical")]);
                operands(&mut out, published.iter().map(|n| Some(n.as_str())))?;
            }
            Self::HealthRestore {
                sources,
                limit_access,
            } => {
                words(&mut out, &["health", "restore"]);
                for s in sources {
                    out.push(Cow::Borrowed("--source"));
                    out.push(Cow::Borrowed(s.to_str()?));
                }
                flags(&mut out, &[(*limit_access, "--limit-access")]);
            }
            Self::Purge => words(&mut out, &["purge"]),
            Self::Undo { job } => {
                words(&mut out, &["journal", "undo"]);
                out.push(Cow::Owned(job.to_string()));
            }
        }
        Some(out)
    }
}

fn words(out: &mut Vec<Cow<'_, str>>, words: &[&'static str]) {
    out.extend(words.iter().map(|&w| Cow::Borrowed(w)));
}

fn flags(out: &mut Vec<Cow<'_, str>>, flags: &[(bool, &'static str)]) {
    out.extend(
        flags
            .iter()
            .filter(|(on, _)| *on)
            .map(|&(_, f)| Cow::Borrowed(f)),
    );
}

/// The operands, after `--` when any starts with `-`; `None` if one can't be text.
fn operands<'a>(
    out: &mut Vec<Cow<'a, str>>,
    items: impl Iterator<Item = Option<&'a str>> + Clone,
) -> Option<()> {
    if items.clone().any(|s| s.is_some_and(|s| s.starts_with('-'))) {
        out.push(Cow::Borrowed("--"));
    }
    for s in items {
        out.push(Cow::Borrowed(s?));
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn joined(r: &OpRequest) -> String {
        r.cli_args().unwrap().join(" ")
    }

    #[test]
    fn each_request_says_its_command() {
        let names = |v: &[&str]| v.iter().map(|&s| s.to_owned()).collect::<Vec<_>>();
        assert_eq!(
            joined(&OpRequest::Features {
                names: names(&["TelnetClient", "SMB1Protocol"]),
                enable: true
            }),
            "features enable TelnetClient SMB1Protocol"
        );
        assert_eq!(
            joined(&OpRequest::DriversAdd {
                paths: vec![PathBuf::from(r"C:\drv")],
                recurse: true,
                force_unsigned: false
            }),
            r"drivers add --recurse C:\drv"
        );
        assert_eq!(
            joined(&OpRequest::HealthRestore {
                sources: vec![PathBuf::from(r"D:\sources\install.wim")],
                limit_access: true
            }),
            r"health restore --source D:\sources\install.wim --limit-access"
        );
        assert_eq!(joined(&OpRequest::Purge), "purge");
        assert_eq!(
            joined(&OpRequest::Features {
                names: names(&["-odd"]),
                enable: false
            }),
            "features disable -- -odd",
            "a name that looks like a flag"
        );
        let all = [
            OpRequest::PackagesRemove {
                identities: names(&["P~1"]),
            },
            OpRequest::DriversRemove {
                published: names(&["oem3.inf"]),
                allow_boot_critical: true,
            },
            OpRequest::Undo {
                job: JobId::from_parts(dpro_core::units::UnixMillis(1), 2),
            },
        ];
        for r in &all {
            assert!(!joined(r).contains("--yes"));
        }
    }
}
