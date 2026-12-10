//! Command-line parsing (TD-0002 §4, §5.1). Pure: no I/O, tested in C1.

use std::{ffi::OsString, path::PathBuf};

use dpro_core::id::JobId;
use dpro_mcp::catalog::Toolset;
use lexopt::{Arg, Parser, ValueExt};

/// The `--target` grammar, shared with `dismpro.exe` (TD-0009 A5.5).
pub(crate) use dpro_engine::target_spec::TargetSpec as TargetSel;

/// What a mutating command does with its plan (TD-0002 §4). `--dry-run` and `--yes` are
/// mutually exclusive, so they're one setting rather than two flags.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum ApplyMode {
    /// Print the plan, then ask on a console or stop with exit 3.
    #[default]
    Ask,
    /// `--dry-run`: print the plan and stop.
    DryRun,
    /// `--yes`: apply without asking (permanent changes still need `--allow-irreversible`).
    Yes,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Global {
    pub(crate) target: TargetSel,
    pub(crate) json: bool,
    pub(crate) mode: ApplyMode,
    pub(crate) allow_irreversible: bool,
    pub(crate) sources: Vec<PathBuf>,
    pub(crate) limit_access: bool,
}

impl Default for Global {
    fn default() -> Self {
        Self {
            target: TargetSel::Online,
            json: false,
            mode: ApplyMode::Ask,
            allow_irreversible: false,
            sources: Vec::new(),
            limit_access: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Command {
    Help,
    Version,
    TargetsList,
    PackagesList,
    PackagesRemove(Vec<String>),
    FeaturesList,
    FeaturesSet {
        enable: bool,
        names: Vec<String>,
    },
    /// `drivers list [--all]` (TD-0002 §5.6): third-party packages; `all` adds the inbox ones.
    DriversList {
        all: bool,
    },
    /// `drivers add <inf|folder>... [--recurse] [--force-unsigned]`.
    DriversAdd {
        paths: Vec<PathBuf>,
        recurse: bool,
        force_unsigned: bool,
    },
    /// `drivers remove <oemN.inf>... [--allow-boot-critical]`.
    DriversRemove {
        names: Vec<String>,
        allow_boot_critical: bool,
    },
    Health {
        scan: bool,
    },
    HealthRestore,
    RebootReasons,
    JournalList,
    JournalShow(JournalRef),
    JournalUndo(JournalRef),
    Purge,
    /// The MCP server on stdio (TD-0013), optionally narrowed to some toolsets.
    Mcp {
        toolsets: Option<Vec<Toolset>>,
    },
    /// The elevated agent broker for one user's fronts (internal; TD-0013 §15).
    AgentBroker {
        user_sid: String,
    },
}

/// A journaled job: by id (looked up in the target's journal folder) or by file path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum JournalRef {
    Id(JobId),
    File(PathBuf),
}

impl JournalRef {
    fn parse(s: &str) -> Self {
        s.parse()
            .map_or_else(|_| Self::File(PathBuf::from(s)), Self::Id)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Cli {
    pub(crate) global: Global,
    pub(crate) command: Command,
}

/// A usage error, already worded for `cli-error-usage`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UsageError(pub(crate) String);

impl From<lexopt::Error> for UsageError {
    fn from(e: lexopt::Error) -> Self {
        Self(e.to_string())
    }
}

/// Parses arguments **without** the program name.
pub(crate) fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Cli, UsageError> {
    let mut p = Parser::from_args(args);
    let mut g = Global::default();
    let mut words: Vec<String> = Vec::new();
    let mut help = false;
    let mut version = false;
    let mut dry_run = false;
    let mut yes = false;
    let mut toolsets: Option<String> = None;
    let mut agent_broker = false;
    let mut user_sid: Option<String> = None;
    let mut driver_flags: Vec<DriverFlag> = Vec::new();
    while let Some(arg) = p.next()? {
        match arg {
            Arg::Long("all") => driver_flags.push(DriverFlag::All),
            Arg::Long("recurse") => driver_flags.push(DriverFlag::Recurse),
            Arg::Long("force-unsigned") => driver_flags.push(DriverFlag::ForceUnsigned),
            Arg::Long("allow-boot-critical") => driver_flags.push(DriverFlag::AllowBootCritical),
            Arg::Short('h') | Arg::Long("help") => help = true,
            Arg::Short('V') | Arg::Long("version") => version = true,
            Arg::Long("json") => g.json = true,
            Arg::Long("dry-run") => dry_run = true,
            Arg::Long("yes") | Arg::Short('y') => yes = true,
            Arg::Long("allow-irreversible") => g.allow_irreversible = true,
            Arg::Long("limit-access") => g.limit_access = true,
            Arg::Long("source") => g.sources.push(PathBuf::from(p.value()?)),
            Arg::Long("target") => g.target = target(&p.value()?.string()?)?,
            Arg::Long("toolsets") => toolsets = Some(p.value()?.string()?),
            // Internal: how the MCP front starts its elevated broker (TD-0013 §15).
            Arg::Long("agent-broker") => agent_broker = true,
            Arg::Long("user-sid") => user_sid = Some(p.value()?.string()?),
            Arg::Value(v) => words.push(v.string()?),
            other => return Err(other.unexpected().into()),
        }
    }
    g.mode = match (dry_run, yes) {
        (true, true) => return Err(UsageError("--dry-run and --yes can't be combined".into())),
        (true, false) => ApplyMode::DryRun,
        (false, true) => ApplyMode::Yes,
        (false, false) => ApplyMode::Ask,
    };
    let mut command = if help {
        Command::Help
    } else if version {
        Command::Version
    } else if agent_broker {
        if !words.is_empty() {
            return Err(UsageError("--agent-broker takes no command".into()));
        }
        let sid = user_sid
            .take()
            .ok_or_else(|| UsageError("--agent-broker needs --user-sid".into()))?;
        Command::AgentBroker { user_sid: sid }
    } else {
        command(&words)?
    };
    if user_sid.is_some() {
        return Err(UsageError(
            "--user-sid goes only with --agent-broker".into(),
        ));
    }
    if let Some(list) = toolsets {
        let Command::Mcp { toolsets } = &mut command else {
            return Err(UsageError("--toolsets goes only with mcp".into()));
        };
        *toolsets = Some(parse_toolsets(&list)?);
    }
    // `drivers add --recurse --help` asks for help, which needs no checking.
    if !matches!(command, Command::Help | Command::Version) {
        for flag in driver_flags {
            flag.apply(&mut command)?;
        }
    }
    Ok(Cli { global: g, command })
}

/// The `drivers` options (TD-0002 §5.6), parsed anywhere on the line like the global ones, then
/// set on the command they belong to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DriverFlag {
    All,
    Recurse,
    ForceUnsigned,
    AllowBootCritical,
}

impl DriverFlag {
    fn apply(self, command: &mut Command) -> Result<(), UsageError> {
        match (self, command) {
            (Self::All, Command::DriversList { all }) => *all = true,
            (Self::Recurse, Command::DriversAdd { recurse, .. }) => *recurse = true,
            (Self::ForceUnsigned, Command::DriversAdd { force_unsigned, .. }) => {
                *force_unsigned = true;
            }
            (
                Self::AllowBootCritical,
                Command::DriversRemove {
                    allow_boot_critical,
                    ..
                },
            ) => *allow_boot_critical = true,
            (flag, _) => {
                let (name, with) = match flag {
                    Self::All => ("--all", "drivers list"),
                    Self::Recurse => ("--recurse", "drivers add"),
                    Self::ForceUnsigned => ("--force-unsigned", "drivers add"),
                    Self::AllowBootCritical => ("--allow-boot-critical", "drivers remove"),
                };
                return Err(UsageError(format!("{name} goes only with {with}")));
            }
        }
        Ok(())
    }
}

/// `core,maintain`: the toolsets an MCP client's configuration asks for (TD-0013 §10).
fn parse_toolsets(list: &str) -> Result<Vec<Toolset>, UsageError> {
    let mut sets = Vec::new();
    for name in list.split(',').map(str::trim) {
        let set = Toolset::parse(name).ok_or_else(|| {
            let known: Vec<&str> = Toolset::ALL.iter().map(|t| t.name()).collect();
            UsageError(format!(
                "unknown toolset {name:?} (known: {})",
                known.join(", ")
            ))
        })?;
        if !sets.contains(&set) {
            sets.push(set);
        }
    }
    Ok(sets)
}

pub(crate) fn target(s: &str) -> Result<TargetSel, UsageError> {
    dpro_engine::target_spec::parse(s).map_err(|e| UsageError(e.to_string()))
}

fn command(words: &[String]) -> Result<Command, UsageError> {
    let w: Vec<&str> = words.iter().map(String::as_str).collect();
    let rest = |n: usize| words[n..].to_vec();
    let need = |n: usize, what: &str| {
        if words.len() > n {
            Ok(())
        } else {
            Err(UsageError(format!("{what} needs at least one name")))
        }
    };
    Ok(match w.as_slice() {
        [] => Command::Help,
        ["targets", "list"] | ["targets"] => Command::TargetsList,
        ["packages", "list"] | ["packages"] => Command::PackagesList,
        ["packages", "remove", ..] => {
            need(2, "packages remove")?;
            Command::PackagesRemove(rest(2))
        }
        ["features", "list"] | ["features"] => Command::FeaturesList,
        ["features", verb @ ("enable" | "disable"), ..] => {
            need(2, "features enable/disable")?;
            Command::FeaturesSet {
                enable: *verb == "enable",
                names: rest(2),
            }
        }
        ["drivers", "list"] | ["drivers"] => Command::DriversList { all: false },
        ["drivers", "add", ..] => {
            need(2, "drivers add")?;
            Command::DriversAdd {
                paths: words[2..].iter().map(PathBuf::from).collect(),
                recurse: false,
                force_unsigned: false,
            }
        }
        ["drivers", "remove", ..] => {
            need(2, "drivers remove")?;
            Command::DriversRemove {
                names: rest(2),
                allow_boot_critical: false,
            }
        }
        ["health", "check"] => Command::Health { scan: false },
        ["health", "scan"] => Command::Health { scan: true },
        ["health", "restore"] => Command::HealthRestore,
        ["reboot-reasons"] => Command::RebootReasons,
        ["journal", "list"] | ["journal"] => Command::JournalList,
        ["journal", "show", job] => Command::JournalShow(JournalRef::parse(job)),
        ["journal", "undo", job] => Command::JournalUndo(JournalRef::parse(job)),
        ["purge"] => Command::Purge,
        ["mcp"] => Command::Mcp { toolsets: None },
        _ => return Err(UsageError(format!("unknown command {:?}", words.join(" ")))),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Result<Cli, UsageError> {
        parse(s.split_whitespace().map(OsString::from))
    }

    #[test]
    fn commands() {
        let cases: &[(&str, Command)] = &[
            ("", Command::Help),
            ("--help", Command::Help),
            ("targets list", Command::TargetsList),
            ("--version", Command::Version),
            ("packages", Command::PackagesList),
            (
                "packages remove A B",
                Command::PackagesRemove(vec!["A".into(), "B".into()]),
            ),
            (
                "features disable SMB1Protocol",
                Command::FeaturesSet {
                    enable: false,
                    names: vec!["SMB1Protocol".into()],
                },
            ),
            (
                "features enable X",
                Command::FeaturesSet {
                    enable: true,
                    names: vec!["X".into()],
                },
            ),
            ("drivers", Command::DriversList { all: false }),
            ("drivers list --all", Command::DriversList { all: true }),
            (
                "drivers add D:\\drv\\a.inf --recurse D:\\more --force-unsigned",
                Command::DriversAdd {
                    paths: vec!["D:\\drv\\a.inf".into(), "D:\\more".into()],
                    recurse: true,
                    force_unsigned: true,
                },
            ),
            (
                "drivers remove oem3.inf",
                Command::DriversRemove {
                    names: vec!["oem3.inf".into()],
                    allow_boot_critical: false,
                },
            ),
            (
                "--allow-boot-critical drivers remove oem3.inf oem4.inf",
                Command::DriversRemove {
                    names: vec!["oem3.inf".into(), "oem4.inf".into()],
                    allow_boot_critical: true,
                },
            ),
            ("drivers add x.inf --recurse --help", Command::Help),
            ("health check", Command::Health { scan: false }),
            ("health scan", Command::Health { scan: true }),
            ("health restore", Command::HealthRestore),
            ("reboot-reasons", Command::RebootReasons),
            ("journal list", Command::JournalList),
            (
                "journal show j.dpj",
                Command::JournalShow(JournalRef::File("j.dpj".into())),
            ),
            (
                "journal undo 01JBCDEFGHJKMNPQRSTVWXYZ01",
                Command::JournalUndo(JournalRef::Id(
                    "01JBCDEFGHJKMNPQRSTVWXYZ01".parse().unwrap(),
                )),
            ),
            ("purge", Command::Purge),
            ("mcp", Command::Mcp { toolsets: None }),
            (
                "mcp --toolsets maintain,core,maintain",
                Command::Mcp {
                    toolsets: Some(vec![Toolset::Maintain, Toolset::Core]),
                },
            ),
            (
                "--agent-broker --user-sid S-1-5-21-1-2-3-1001",
                Command::AgentBroker {
                    user_sid: "S-1-5-21-1-2-3-1001".into(),
                },
            ),
        ];
        for (args, expected) in cases {
            assert_eq!(&p(args).unwrap().command, expected, "{args}");
        }
    }

    #[test]
    fn globals_anywhere() {
        let cli = p("features --json disable --target D: X --dry-run").unwrap();
        assert!(cli.global.json);
        assert_eq!(cli.global.mode, ApplyMode::DryRun);
        assert_eq!(p("-y purge").unwrap().global.mode, ApplyMode::Yes);
        assert_eq!(p("purge").unwrap().global.mode, ApplyMode::Ask);
        assert_eq!(cli.global.target, TargetSel::Root(PathBuf::from("D:\\")));
        let cli = p("--target image:C:\\mnt --source E:\\sources\\install.wim --limit-access health restore").unwrap();
        assert_eq!(
            cli.global.target,
            TargetSel::Image(PathBuf::from("C:\\mnt"))
        );
        assert_eq!(
            cli.global.sources,
            [PathBuf::from("E:\\sources\\install.wim")]
        );
        assert!(cli.global.limit_access);
    }

    #[test]
    fn usage_errors() {
        for bad in [
            "packages remove",
            "features enable",
            "frobnicate",
            "--target nowhere targets",
            "--color never targets",
            "--bogus targets",
            "--dry-run --yes features disable X",
            "journal show",
            "mcp --toolsets",
            "mcp --toolsets core,bogus",
            "mcp --toolsets ,",
            "targets --toolsets core",
            "--agent-broker",
            "--agent-broker mcp --user-sid S-1-5-18",
            "mcp --user-sid S-1-5-18",
            "drivers add",
            "drivers remove",
            "drivers list --recurse",
            "drivers remove oem3.inf --all",
            "drivers add a.inf --allow-boot-critical",
            "features enable X --force-unsigned",
        ] {
            assert!(p(bad).is_err(), "{bad}");
        }
    }

    /// The request a parsed command plans, for the round trip below.
    fn op_request(cli: &Cli) -> Option<dpro_engine::request::OpRequest> {
        use dpro_engine::request::OpRequest as R;
        let g = &cli.global;
        Some(match &cli.command {
            Command::FeaturesSet { enable, names } => R::Features {
                names: names.clone(),
                enable: *enable,
            },
            Command::PackagesRemove(identities) => R::PackagesRemove {
                identities: identities.clone(),
            },
            Command::DriversAdd {
                paths,
                recurse,
                force_unsigned,
            } => R::DriversAdd {
                paths: paths.clone(),
                recurse: *recurse,
                force_unsigned: *force_unsigned,
            },
            Command::DriversRemove {
                names,
                allow_boot_critical,
            } => R::DriversRemove {
                published: names.clone(),
                allow_boot_critical: *allow_boot_critical,
            },
            Command::HealthRestore => R::HealthRestore {
                sources: g.sources.clone(),
                limit_access: g.limit_access,
            },
            Command::Purge => R::Purge,
            Command::JournalUndo(JournalRef::Id(job)) => R::Undo { job: *job },
            _ => return None,
        })
    }

    /// TD-0009 A6.9: every request's `cli_args`, after `--target online`, parse back to the same
    /// request, with the CLI asking (no `--yes`): the drawer's command box plans what it shows.
    #[test]
    fn every_requests_cli_args_parse_back_to_it() {
        use dpro_engine::request::OpRequest as R;
        let s = |v: &[&str]| v.iter().map(|&x| x.to_owned()).collect::<Vec<_>>();
        let requests = [
            R::Features {
                names: s(&["TelnetClient", "Microsoft-Hyper-V-All"]),
                enable: true,
            },
            R::Features {
                names: s(&["-starts-with-a-dash"]),
                enable: false,
            },
            R::PackagesRemove {
                identities: s(&["Package_for_KB5000001~31bf3856ad364e35~amd64~~10.0.1.0"]),
            },
            R::DriversAdd {
                paths: vec![
                    PathBuf::from(r"C:\drivers\net.inf"),
                    PathBuf::from(r"D:\more"),
                ],
                recurse: true,
                force_unsigned: true,
            },
            R::DriversAdd {
                paths: vec![PathBuf::from("a.inf")],
                recurse: false,
                force_unsigned: false,
            },
            R::DriversRemove {
                published: s(&["oem12.inf"]),
                allow_boot_critical: true,
            },
            R::HealthRestore {
                sources: vec![
                    PathBuf::from(r"E:\sources\install.wim"),
                    PathBuf::from("F:"),
                ],
                limit_access: true,
            },
            R::HealthRestore {
                sources: vec![],
                limit_access: false,
            },
            R::Purge,
            R::Undo {
                job: JobId::from_parts(dpro_core::units::UnixMillis(1_765_000_000_000), 7),
            },
        ];
        for r in requests {
            let mut args: Vec<OsString> = vec!["--target".into(), "online".into()];
            args.extend(r.cli_args().unwrap().iter().map(|a| OsString::from(&**a)));
            let cli = parse(args).unwrap_or_else(|e| panic!("{r:?}: {e:?}"));
            assert_eq!(cli.global.mode, ApplyMode::Ask, "{r:?}");
            assert_eq!(cli.global.target, TargetSel::Online);
            assert_eq!(op_request(&cli).as_ref(), Some(&r));
        }
    }
}
