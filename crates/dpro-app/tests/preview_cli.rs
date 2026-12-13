//! TD-0009 A6.9: the command box. `cli_command` for each target kind and `OpRequest`, its quoting
//! read back by a reference splitter written to Microsoft's rules (A6.3), and the PowerShell-only
//! single quotes.

#![expect(clippy::unwrap_used, reason = "test helpers: any error fails the test")]

use std::path::PathBuf;

use dpro_app::preview::{cli::CLI_LONG, cli_command};
use dpro_core::{id::JobId, request::OpRequest, target::Target, units::UnixMillis};

fn online() -> Target {
    Target::Online {
        windows_dir: r"C:\Windows".into(),
    }
}

/// Microsoft's rules for `CommandLineToArgvW` and the MSVC runtime, the arguments after the
/// program name: whitespace separates outside quotes; `2n` backslashes before a quote are `n`
/// and the quote toggles; `2n + 1` are `n` and a literal quote; other backslashes are literal.
fn split_msvc(line: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut any = false;
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\\' {
            let start = i;
            while i < chars.len() && chars[i] == '\\' {
                i += 1;
            }
            let n = i - start;
            if i < chars.len() && chars[i] == '"' {
                cur.extend(std::iter::repeat_n('\\', n / 2));
                if n % 2 == 1 {
                    cur.push('"');
                    i += 1;
                }
            } else {
                cur.extend(std::iter::repeat_n('\\', n));
            }
            any = true;
            continue;
        }
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            ' ' | '\t' if !quoted => {
                if any {
                    args.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            _ => {
                cur.push(c);
                any = true;
            }
        }
        i += 1;
    }
    if any {
        args.push(cur);
    }
    args
}

/// PowerShell's single quotes: literal text, `''` for a quote. Other tokens as `split_msvc`.
fn split_powershell(line: &str) -> Vec<String> {
    let mut args = Vec::new();
    for token in tokens(line) {
        if let Some(inner) = token.strip_prefix('\'') {
            args.push(inner.strip_suffix('\'').unwrap().replace("''", "'"));
        } else {
            args.extend(split_msvc(&token));
        }
    }
    args
}

/// Splits on spaces outside single or double quotes, keeping the quotes.
fn tokens(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote = None;
    for c in line.chars() {
        match (quote, c) {
            (None, ' ') => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                continue;
            }
            (None, '\'' | '"') => quote = Some(c),
            (Some(q), _) if q == c => quote = None,
            _ => {}
        }
        cur.push(c);
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// The command for `op` on `target`, split back; checks the prefix and returns the rest.
fn args_of(target: &Target, op: &OpRequest) -> (Vec<String>, bool) {
    let cli = cli_command(target, op).unwrap();
    assert_eq!(cli.len, cli.text.chars().count());
    let args = if cli.shell_only {
        split_powershell(&cli.text)
    } else {
        split_msvc(&cli.text)
    };
    assert_eq!(args[0], "dismpro-cli", "{}", cli.text);
    assert_eq!(args[1], "--target");
    (args[2..].to_vec(), cli.shell_only)
}

#[test]
#[ignore = "slice 3.3b: lands with the code"]
fn each_target_kind_writes_its_spec() {
    let op = OpRequest::Purge;
    let cases = [
        (online(), "online"),
        (
            Target::OfflineInstall {
                root: r"D:\".into(),
                windows_dir: "Windows".into(),
            },
            "D:",
        ),
        (
            Target::OfflineInstall {
                root: r"E:\mnt\win".into(),
                windows_dir: "Windows".into(),
            },
            r"E:\mnt\win",
        ),
        (
            Target::MountedImage {
                image: r"C:\images\install.wim".into(),
                index: 1,
                mount_dir: r"C:\mount".into(),
            },
            r"image:C:\mount",
        ),
    ];
    for (target, spec) in cases {
        let (args, _) = args_of(&target, &op);
        assert_eq!(args, [spec, "purge"]);
    }
    let text = cli_command(&online(), &op).unwrap().text;
    assert_eq!(text, "dismpro-cli --target online purge");
}

#[test]
#[ignore = "slice 3.3b: lands with the code"]
fn every_request_reads_back_as_its_arguments() {
    let job = JobId::from_parts(UnixMillis(7), 8);
    let ops = [
        OpRequest::Features {
            names: vec!["TelnetClient".into(), "Microsoft-Hyper-V".into()],
            enable: true,
        },
        OpRequest::PackagesRemove {
            identities: vec!["Package_for_KB5000001~31bf3856ad364e35~amd64~~10.0.1.0".into()],
        },
        OpRequest::DriversAdd {
            paths: vec![
                PathBuf::from(r"C:\Drivers\Net Card"),
                PathBuf::from("x.inf"),
            ],
            recurse: true,
            force_unsigned: false,
        },
        OpRequest::DriversRemove {
            published: vec!["oem12.inf".into()],
            allow_boot_critical: true,
        },
        OpRequest::HealthRestore {
            sources: vec![PathBuf::from(r"\\server\share\sxs\")],
            limit_access: true,
        },
        OpRequest::Purge,
        OpRequest::Undo { job },
    ];
    for op in ops {
        let (args, _) = args_of(&online(), &op);
        let want: Vec<String> = op
            .cli_args()
            .unwrap()
            .iter()
            .map(|a| a.clone().into_owned())
            .collect();
        assert_eq!(args[1..], want[..], "{op:?}");
    }
}

/// Microsoft's table (A6.3), as arguments the command box must pass unchanged: `a b c`,
/// `"ab\"c"`, `a\\\b`, `a\\\"b`, `a\\\\"b c" d e`, and a trailing backslash inside quotes.
#[test]
#[ignore = "slice 3.3b: lands with the code"]
fn quoting_survives_the_documented_cases_and_the_shell_characters() {
    let tricky = [
        "a b c",
        "ab\"c",
        r"a\\b",
        r#"a\"b"#,
        r"a\\b c",
        r"C:\My Dir\",
        r"C:\My Dir\\",
        "plain",
        "",
        "~start",
        "@start",
        "#start",
        "100%",
        "$env:x",
        "it's",
        "it's mine",
        "back`tick",
        "a'b$",
        "tab\there",
    ];
    for t in tricky {
        let op = OpRequest::Features {
            names: vec![t.into()],
            enable: false,
        };
        let (args, shell_only) = args_of(&online(), &op);
        assert_eq!(args.last().unwrap(), t, "{t:?}");
        let needs_single = t.contains(['$', '`', '"', '%']);
        assert_eq!(shell_only, needs_single, "{t:?}");
    }
}

#[test]
#[ignore = "slice 3.3b: lands with the code"]
fn bare_where_safe_and_quoted_where_not() {
    let text = |name: &str| {
        let op = OpRequest::Features {
            names: vec![name.into()],
            enable: true,
        };
        let t = cli_command(&online(), &op).unwrap().text;
        t.strip_prefix("dismpro-cli --target online features enable ")
            .unwrap()
            .to_owned()
    };
    assert_eq!(text("Microsoft-Hyper-V_All"), "Microsoft-Hyper-V_All");
    assert_eq!(text(r"C:\a/b+c=d,e.f:g"), r"C:\a/b+c=d,e.f:g");
    assert_eq!(text("a b"), "\"a b\"");
    assert_eq!(text("~x"), "\"~x\"");
    assert_eq!(text(r"C:\My Dir\"), r#""C:\My Dir\\""#);
    assert_eq!(text("a'b$"), "'a''b$'");
    assert_eq!(text(""), "\"\"");
}

#[test]
#[ignore = "slice 3.3b: lands with the code"]
fn long_commands_are_measured_and_bad_paths_refused() {
    let names: Vec<String> = (0..1_000).map(|i| format!("Feature-{i:04}")).collect();
    let op = OpRequest::Features {
        names,
        enable: true,
    };
    let cli = cli_command(&online(), &op).unwrap();
    assert!(cli.len > CLI_LONG, "{}", cli.len);

    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let bad = PathBuf::from(std::ffi::OsStr::from_bytes(b"\xff.inf"));
        let op = OpRequest::DriversAdd {
            paths: vec![bad],
            recurse: false,
            force_unsigned: false,
        };
        assert_eq!(cli_command(&online(), &op), None);
    }
}
