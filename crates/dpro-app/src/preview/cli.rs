//! The command box (TD-0009 A6.3): the `dismpro-cli` command that makes the same plan, quoted
//! so PowerShell and Command Prompt pass every argument unchanged.

use dpro_core::{request::OpRequest, target::Target};

/// Past this many characters the box warns that Command Prompt can't take the line.
pub const CLI_LONG: usize = 8_191;
/// Past this many characters the box warns that no shell can (`CreateProcess`'s limit).
pub const CLI_TOO_LONG: usize = 32_766;

/// A rendered command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CliText {
    pub text: String,
    /// An argument needed single quotes: PowerShell only (`preview-cli-shell`).
    pub shell_only: bool,
    /// The text's length in characters.
    pub len: usize,
}

/// `dismpro-cli --target <spec> <args…>` for `op` on `target`, or `None` when an argument
/// can't be written (a path that isn't valid Unicode).
#[must_use]
pub fn cli_command(target: &Target, op: &OpRequest) -> Option<CliText> {
    let args = op.cli_args()?;
    let mut text = String::from("dismpro-cli --target ");
    let mut shell_only = false;
    push_arg(&mut text, &spec(target)?, &mut shell_only);
    for arg in &args {
        text.push(' ');
        push_arg(&mut text, arg, &mut shell_only);
    }
    let len = text.chars().count();
    Some(CliText {
        text,
        shell_only,
        len,
    })
}

/// TD-0002 §4's grammar: `online`, `D:` for a volume's root, the root's path, `image:<dir>`.
fn spec(target: &Target) -> Option<String> {
    Some(match target {
        Target::Online { .. } => "online".to_owned(),
        Target::OfflineInstall { root, .. } => {
            let root = root.to_str()?;
            let b = root.as_bytes();
            let drive_root = b.len() == 3 && b[0].is_ascii_alphabetic() && &b[1..] == b":\\";
            if drive_root {
                root[..2].to_owned()
            } else {
                root.to_owned()
            }
        }
        Target::MountedImage { mount_dir, .. } => format!("image:{}", mount_dir.to_str()?),
    })
}

/// Bare when every byte is safe in both shells and it doesn't start with `~ @ #`.
fn bare(arg: &str) -> bool {
    !arg.is_empty()
        && !arg.starts_with(['~', '@', '#'])
        && arg
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:\\/+=,-".contains(&b))
}

/// Appends `arg` quoted for both shells where it can be (A6.3): bare; in double quotes, with the
/// backslashes before the closing quote doubled (the MSVC rules); or, holding `` $ ` " % ``,
/// in PowerShell's single quotes with `'` doubled, which marks the command PowerShell only.
fn push_arg(out: &mut String, arg: &str, shell_only: &mut bool) {
    if bare(arg) {
        out.push_str(arg);
    } else if !arg.contains(['$', '`', '"', '%']) {
        out.push('"');
        out.push_str(arg);
        let trailing = arg.len() - arg.trim_end_matches('\\').len();
        out.extend(std::iter::repeat_n('\\', trailing));
        out.push('"');
    } else {
        *shell_only = true;
        out.push('\'');
        out.push_str(&arg.replace('\'', "''"));
        out.push('\'');
    }
}
