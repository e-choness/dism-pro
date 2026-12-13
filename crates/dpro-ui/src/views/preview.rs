//! The Preview drawer (TD-0009 A6.4): every change before it applies, in A3's drawer frame.
//!
//! [`view`] draws a [`PreviewVm`] with its text, which the binary formats from the catalog
//! ([`PreviewText`]): the header (title, target line, figure, badges, planned time), the Summary
//! tab's group rows, the warnings, the command box, and a footer whose primary action is the plan's
//! confirmation level's: Apply, Hold to apply (with "Confirm by typing instead"), or the typed
//! field and "Apply {n} changes". While planning, building, checking or applying, a status line
//! says so; a stale plan or a refusal shows A3's inline error panel.

use dpro_app::{app::Msg, preview::PreviewVm};

use crate::{Cx, Key, composite::BadgeTone};

/// The drawer, a scope at the end of the page's row.
pub const PREVIEW: Key = Key::name("preview");
/// The tab list: Summary and All changes.
pub const TABS: Key = Key::name("preview.tabs");
/// The Summary tab.
pub const TAB_SUMMARY: Key = Key::name("preview.tab.summary");
/// The All changes tab.
pub const TAB_CHANGES: Key = Key::name("preview.tab.changes");
/// The status line: planning, counting, checking, starting, or nothing to do.
pub const STATUS: Key = Key::name("preview.status");
/// The Summary's group rows, one stop.
pub const GROUPS: Key = Key::name("preview.groups");
/// The warnings, each a callout.
pub const WARNINGS: Key = Key::name("preview.warnings");
/// The command box.
pub const CLI: Key = Key::name("preview.cli");
/// The command box's code block.
pub const CLI_CODE: Key = Key::name("preview.cli.code");
/// The stale or refusal panel.
pub const ERROR: Key = Key::name("preview.error");
/// "Confirm by typing instead", before Cancel.
pub const TYPE_INSTEAD: Key = Key::name("preview.type-instead");
/// The typed confirmation's field.
pub const TYPED: Key = Key::name("preview.typed");

/// One Summary row: a named group, or an action's changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupText {
    /// The group's name, or the action's (`preview-group-*`, an action label).
    pub name: String,
    /// `preview-group-detail` or `preview-group-mixed`.
    pub detail: String,
    /// Its unique size; empty when nothing is freed.
    pub size: String,
    /// "Undoable", "Undoable 7 days", "{p} permanent" or "Permanent".
    pub undo: String,
    pub tone: BadgeTone,
    /// `preview-restart`, or empty.
    pub restart: String,
}

/// A warning above the command box: a callout.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WarningText {
    pub title: String,
    /// Its text: for the permanent warning, a reason a line; empty for none.
    pub text: String,
}

/// A2's inline error panel: a stale plan, a refusal, a planning error.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ErrorText {
    /// `preview-stale-title`, `preview-error-apply` or `preview-error-plan`.
    pub title: String,
    /// The reason.
    pub message: String,
    /// `preview-review-again` or `ui-error-retry`; empty for none.
    pub action: String,
}

/// The drawer's text, resolved by the binary for the state it shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PreviewText {
    /// `preview-title` or `preview-title-undo`: the drawer's name and heading.
    pub title: String,
    /// `preview-target`.
    pub target: String,
    /// The large figure ("2.3 GB", or the count when nothing is freed) and its caption.
    pub figure: String,
    pub caption: String,
    /// The badges: text, tone and description (empty for none).
    pub badges: Vec<(String, BadgeTone, String)>,
    /// `preview-planned-at`.
    pub planned_at: String,
    /// The pane's description: `preview-announce-ready`'s sentence and the target line.
    pub description: String,
    /// `preview-tab-summary`, `preview-tab-changes`.
    pub tabs: [String; 2],
    /// `preview-planning`, `-building`, `-checking`, `-starting` or `-empty`; empty for none.
    pub status: String,
    pub groups: Vec<GroupText>,
    pub warnings: Vec<WarningText>,
    /// `preview-cli-label`, `ui-code-copy`, `preview-cli-shell` (empty unless PowerShell only),
    /// and the length note (empty unless long).
    pub cli_label: String,
    pub cli_copy: String,
    pub cli_shell: String,
    pub cli_note: String,
    /// `ui-drawer-close`, `ui-drawer-cancel`, `a11y-landmark-region`.
    pub close: String,
    pub cancel: String,
    pub region: String,
    /// The primary action: `preview-apply`, `preview-apply-hold` or `preview-confirm-apply`.
    pub apply: String,
    /// `preview-apply-hold-tip`, the hold button's description.
    pub hold_tip: String,
    /// `preview-confirm-typing`.
    pub type_instead: String,
    /// `preview-confirm-label` or `-label-permanent`: the typed field's name.
    pub confirm_label: String,
    /// `preview-confirm-mismatch`, once Enter was pressed on a mismatch; else empty.
    pub mismatch: String,
    /// `ui-busy-target`: Apply's description while a job runs on the target; else empty.
    pub busy: String,
    pub error: Option<ErrorText>,
}

/// The Preview drawer over `vm`, a pane at the end of the page's row (or a `sheet` over it).
pub fn view(vm: &PreviewVm, text: &PreviewText, sheet: bool, cx: &mut Cx<'_, Msg>) {
    // MEASURE (slice 3.3c): the stub draws nothing.
    let _ = (vm, text, sheet, cx);
}
