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
    let _ = (target, op);
    None
}
