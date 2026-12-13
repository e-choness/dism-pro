//! The Preview drawer (TD-0009 A6.4): every change before it applies, in A3's drawer frame.
//!
//! [`view`] draws a [`PreviewVm`] with its text, which the binary formats from the catalog
//! ([`PreviewText`]): the header (title, figure, badges), the pane's description (the ready
//! sentence and the target line), then in the body the target line and planned time, a status line
//! while planning, counting, checking or starting, A3's panel for a stale plan or a refusal, the
//! tabs, the Summary's group rows (a two-line table), the warnings and the command box. The
//! footer's primary action is the plan's level's: Apply, Hold to apply with "Confirm by typing
//! instead" before Cancel, or the typed field and "Apply {n} changes", enabled only while it
//! matches. Nothing applies until the plan is counted; Esc never cancels an apply in flight.

use dpro_app::{
    app::Msg,
    preview::{
        ActionLabels, PlanRows, PreviewMsg, PreviewState, PreviewTab, PreviewVm,
        rows::{COL_ACTION, COL_SIZE, COL_SUBJECT, COL_UNDO},
    },
    table::{Cell as AppCell, RowSource},
};
use dpro_core::plan::Confirmation;

use crate::{
    Align, Column, ColumnId, Cx, Element, Insets, Key, Look, Order, Row, RowKey, RowLines, Style,
    Table, TableEvent, TextEdit, TextStyle, Tone, Track,
    composite::{
        BadgeSpec, BadgeTone, Callout, DrawerFooter, DrawerFrame, DrawerPrimary, FooterLead,
    },
    field::Insert,
    tokens::{SPACE, drawer, font},
};

/// The drawer, a scope at the end of the page's row.
pub const PREVIEW: Key = Key::name("preview");
/// The target line and the planned time, under the header.
pub const META: Key = Key::name("preview.meta");
/// The tab list: Summary and All changes.
pub const TABS: Key = Key::name("preview.tabs");
/// The Summary tab.
pub const TAB_SUMMARY: Key = Key::name("preview.tab.summary");
/// The All changes tab.
pub const TAB_CHANGES: Key = Key::name("preview.tab.changes");
/// The status line: planning, counting, checking, starting, or nothing to do.
pub const STATUS: Key = Key::name("preview.status");
/// The Summary's group rows: a table, one Tab stop.
pub const GROUPS: Key = Key::name("preview.groups");
/// The warnings, each a callout.
pub const WARNINGS: Key = Key::name("preview.warnings");
/// The command box.
pub const CLI: Key = Key::name("preview.cli");
/// The command box's code block.
pub const CLI_CODE: Key = Key::name("preview.cli.code");
/// The stale or refusal panel.
pub const ERROR: Key = Key::name("preview.error");
/// The panel's action: Review again, or Try again.
pub const ERROR_ACTION: Key = Key::name("preview.error.action");
/// All changes' filter field.
pub const FILTER: Key = Key::name("preview.filter");
/// All changes' table.
pub const CHANGES: Key = Key::name("preview.changes");
/// All changes' line when the filter matches nothing.
pub const FILTER_NONE: Key = Key::name("preview.filter.none");
/// "Confirm by typing instead", before Cancel.
pub const TYPE_INSTEAD: Key = Key::name("preview.type-instead");
/// The typed confirmation's field.
pub const TYPED: Key = Key::name("preview.typed");

/// Badges the header shows at most: undoable, permanent, restart.
const BADGES: usize = 4;

/// One Summary row: a named group, or an action's changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupText {
    /// The group's name, or the action's (`preview-group-*`, an action label).
    pub name: String,
    /// `preview-group-detail` or `preview-group-mixed`.
    pub detail: String,
    /// Its unique size; empty when nothing is freed.
    pub size: String,
    /// "Undoable", "Undoable 7 days", "{p} permanent" or "Permanent", then "· Restart".
    pub undo: String,
    pub tone: BadgeTone,
}

/// A warning above the command box: a callout.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WarningText {
    pub title: String,
    /// Its text: for the permanent warning, a reason a line; empty for none.
    pub text: String,
}

/// A3's inline panel: a stale plan, a refusal, a planning error.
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
    /// The badges: text, tone and description (empty for none); at most 4 are shown.
    pub badges: Vec<(String, BadgeTone, String)>,
    /// `preview-planned-at`.
    pub planned_at: String,
    /// The pane's description: `preview-announce-ready`'s sentence and the target line.
    pub description: String,
    /// `preview-tab-summary`, `preview-tab-changes`.
    pub tabs: [String; 2],
    /// The Summary table's headers: `preview-col-group`, `preview-col-size`, `preview-col-undo`.
    pub columns: [String; 3],
    /// All changes' headers: `preview-col-action`, `-object`, `-size`, `-undo`.
    pub change_columns: [String; 4],
    /// Its cells' action and undo labels (`change-*`, the undo classes').
    pub labels: ActionLabels,
    /// `preview-filter`: the filter field's name and placeholder.
    pub filter: String,
    /// `preview-filter-none`, while the filter matches nothing; else empty.
    pub filter_none: String,
    /// `preview-sorted-ascending`, `preview-sorted-descending`.
    pub sort_status: [String; 2],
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
    /// `ui-busy-target`: Apply's description while a job runs on the target; else empty.
    pub busy: String,
    pub error: Option<ErrorText>,
}

fn msg(m: PreviewMsg) -> Msg {
    Msg::Preview(m)
}

fn cancel() -> Msg {
    msg(PreviewMsg::Cancel)
}

/// Esc and Close while an apply is in flight: nothing (TD-0009 §4.3, Esc never cancels a job).
fn stay() -> Msg {
    Msg::Ignored
}

fn hold_done() -> Msg {
    msg(PreviewMsg::HoldDone)
}

fn invoked() -> Msg {
    msg(PreviewMsg::Invoked)
}

fn typed(edit: TextEdit) -> Msg {
    let insert = match edit.insert {
        Insert::Nothing => String::new(),
        Insert::Char(c) => c.to_string(),
        Insert::Text(t) => t.into(),
    };
    msg(PreviewMsg::Typed {
        start: edit.start,
        end: edit.end,
        insert,
    })
}

fn ignore(_: TableEvent) -> Msg {
    Msg::Ignored
}

/// The Preview drawer over `vm`, a pane at the end of the page's row (or a `sheet` over it).
pub fn view(vm: &PreviewVm, text: &PreviewText, sheet: bool, cx: &mut Cx<'_, Msg>) {
    let state = vm.state();
    let counted = vm.model().is_some();
    let applying = *state == PreviewState::Applying;
    let confirm = vm.confirm();
    let hold = confirm.level() == Confirmation::Hold && !confirm.typing();
    let primary = if !counted || *state == PreviewState::Empty {
        DrawerPrimary::None
    } else if hold {
        DrawerPrimary::Hold(&text.apply, hold_done, invoked)
    } else {
        DrawerPrimary::Apply(&text.apply, msg(PreviewMsg::Apply))
    };
    let lead = if !counted || *state == PreviewState::Empty {
        FooterLead::None
    } else if confirm.typing() {
        FooterLead::Field {
            key: TYPED,
            label: &text.confirm_label,
            value: confirm.text(),
            edit: typed,
            submit: msg(PreviewMsg::Apply),
        }
    } else if hold {
        FooterLead::Button(
            TYPE_INSTEAD,
            &text.type_instead,
            msg(PreviewMsg::TypeInstead),
        )
    } else {
        FooterLead::None
    };
    let description = if vm.busy() {
        text.busy.as_str()
    } else if hold {
        text.hold_tip.as_str()
    } else {
        ""
    };
    let mut badges = [BadgeSpec {
        text: "",
        tone: BadgeTone::Neutral,
        description: None,
    }; BADGES];
    let mut n = 0;
    for ((t, tone, d), slot) in text.badges.iter().zip(&mut badges) {
        *slot = BadgeSpec {
            text: t,
            tone: *tone,
            description: (!d.is_empty()).then_some(d.as_str()),
        };
        n += 1;
    }
    let frame = DrawerFrame {
        title: &text.title,
        summary: (!text.figure.is_empty()).then_some((text.figure.as_str(), text.caption.as_str())),
        badges: &badges[..n],
        description: &text.description,
        close: if applying { stay } else { cancel },
        close_label: &text.close,
        footer: DrawerFooter {
            lead,
            cancel: (&text.cancel, cancel()),
            primary,
            disabled: !vm.apply_enabled(),
            description,
        },
        sheet,
        region: &text.region,
    };
    if vm.tab() == PreviewTab::Changes && vm.changes().is_some() {
        cx.drawer_filled(PREVIEW, &frame, |cx| body(vm, text, cx));
    } else {
        cx.drawer(PREVIEW, &frame, |cx| body(vm, text, cx));
    }
}

fn body(vm: &PreviewVm, text: &PreviewText, cx: &mut Cx<'_, Msg>) {
    let secondary = Look {
        ink: Tone::TextSecondary,
        ..Look::PLAIN
    };
    cx.add_with(
        Element::stack(META).style(Style {
            gap: SPACE[0],
            ..Style::default()
        }),
        |cx| {
            cx.add(Element::text(Key::name("target"), &text.target).look(secondary));
            if !text.planned_at.is_empty() {
                cx.add(Element::text(Key::name("planned"), &text.planned_at).look(secondary));
            }
        },
    );
    if !text.status.is_empty() {
        cx.add(Element::text(STATUS, &text.status).text_style(PROSE));
    }
    if let Some(error) = &text.error {
        cx.callout(
            ERROR,
            &Callout {
                title: &error.title,
                text: &error.message,
            },
        );
        if !error.action.is_empty() {
            cx.add(
                Element::button(ERROR_ACTION, &error.action, msg(PreviewMsg::ReviewAgain))
                    .style(button())
                    .look(Look::SECONDARY),
            );
        }
    }
    let Some(model) = vm.model() else {
        return;
    };
    if model.totals.changes == 0 {
        return;
    }
    let tab = vm.tab();
    cx.add_with(Element::tabs(TABS).name(&text.title), |cx| {
        for (key, t, label) in [
            (TAB_SUMMARY, PreviewTab::Summary, &text.tabs[0]),
            (TAB_CHANGES, PreviewTab::Changes, &text.tabs[1]),
        ] {
            let on = tab == t;
            cx.add(
                Element::tab(key, label, on, msg(PreviewMsg::Tab(t)))
                    .look(if on { Look::TAB_SELECTED } else { Look::TAB })
                    .style(button()),
            );
        }
    });
    if tab == PreviewTab::Summary {
        summary(text, cx);
    } else {
        all_changes(vm, text, cx);
    }
}

/// The Summary: the group rows, the warnings, the command box.
fn summary(text: &PreviewText, cx: &mut Cx<'_, Msg>) {
    let columns = [
        Column {
            id: ColumnId(0),
            header: &text.columns[0],
            width: Track::Share(1.0),
            min: drawer::GROUP_MIN,
            align: Align::Start,
            mono: false,
            sort: None,
            hideable: false,
        },
        Column {
            id: ColumnId(1),
            header: &text.columns[1],
            width: Track::Fixed(drawer::SIZE_W),
            min: drawer::SIZE_W,
            align: Align::End,
            mono: false,
            sort: None,
            hideable: false,
        },
        Column {
            id: ColumnId(2),
            header: &text.columns[2],
            width: Track::Fixed(drawer::UNDO_W),
            min: drawer::UNDO_W,
            align: Align::Start,
            mono: false,
            sort: None,
            hideable: false,
        },
    ];
    let table = Table {
        rows: u32::try_from(text.groups.len()).unwrap_or(u32::MAX),
        lines: RowLines::Two,
        groups: &[],
        columns: &columns,
        widths: &[],
        hidden: &[],
        sorted: None,
        sort_status: ["", ""],
        checks: None,
        current: None,
        status: None,
        context: false,
        on: ignore,
    };
    cx.table(
        Element::table(GROUPS).name(&text.tabs[0]),
        &table,
        |at, cells| {
            if let Some(g) = text.groups.get(at as usize) {
                cells.two(&g.name, &g.detail);
                cells.push(&g.size);
                cells.badge(&g.undo, g.tone);
            }
            Row {
                key: RowKey(u64::from(at)),
                check: None,
                locked: "",
            }
        },
    );
    if !text.warnings.is_empty() {
        cx.add_with(
            Element::stack(WARNINGS).style(Style {
                gap: SPACE[2],
                ..Style::default()
            }),
            |cx| {
                for (i, w) in (0u64..).zip(&text.warnings) {
                    cx.callout(
                        Key::index(i),
                        &Callout {
                            title: &w.title,
                            text: &w.text,
                        },
                    );
                }
            },
        );
    }
}

/// A button's least height, as the footer's.
pub(crate) fn button() -> Style {
    Style {
        min: crate::Size {
            w: 0.0,
            h: drawer::BUTTON_H,
        },
        padding: Insets {
            left: SPACE[3],
            top: 0.0,
            right: SPACE[3],
            bottom: 0.0,
        },
        ..Style::default()
    }
}

const PROSE: TextStyle = TextStyle {
    size: font::BODY,
    weight: font::REGULAR,
    mono: false,
    wrap: true,
};

fn filter_edit(edit: TextEdit) -> Msg {
    let insert = match edit.insert {
        Insert::Nothing => String::new(),
        Insert::Char(c) => c.to_string(),
        Insert::Text(t) => t.into(),
    };
    msg(PreviewMsg::ChangesFilter {
        start: edit.start,
        end: edit.end,
        insert,
    })
}

fn changes_event(event: TableEvent) -> Msg {
    match event {
        TableEvent::Current(at) | TableEvent::Activate(at) => msg(PreviewMsg::ChangesCurrent(at)),
        TableEvent::Sort(col) => msg(PreviewMsg::ChangesSort(col)),
        _ => Msg::Ignored,
    }
}

/// All changes' columns, headed by `h`: Action, Object (monospace, the one that grows), Size and Undo.
fn change_columns(h: &[String; 4]) -> [Column<'_>; 4] {
    fn column(id: ColumnId, header: &str, width: f32, align: Align, mono: bool) -> Column<'_> {
        Column {
            id,
            header,
            width: Track::Fixed(width),
            min: width,
            align,
            mono,
            sort: Some(Order::Ascending),
            hideable: false,
        }
    }
    let mut subject = column(COL_SUBJECT, &h[1], drawer::GROUP_MIN, Align::Start, true);
    subject.width = Track::Share(1.0);
    [
        column(COL_ACTION, &h[0], drawer::ACTION_W, Align::Start, false),
        subject,
        column(COL_SIZE, &h[2], drawer::SIZE_W, Align::End, false),
        column(COL_UNDO, &h[3], drawer::UNDO_W, Align::Start, false),
    ]
}

/// All changes: the filter, then A2's table over every change, its object read from the plan's
/// strings as each row is built.
fn all_changes(vm: &PreviewVm, text: &PreviewText, cx: &mut Cx<'_, Msg>) {
    let (Some(t), Some(plan)) = (vm.changes(), vm.plan()) else {
        return;
    };
    cx.add(
        Element::field(FILTER, vm.filter(), filter_edit)
            .name(&text.filter)
            .placeholder(&text.filter)
            .style(Style {
                min: crate::Size {
                    w: 0.0,
                    h: drawer::BUTTON_H,
                },
                ..Style::default()
            }),
    );
    if !text.filter_none.is_empty() {
        cx.add(Element::text(FILTER_NONE, &text.filter_none).text_style(PROSE));
    }
    let columns = change_columns(&text.change_columns);
    let view = t.view();
    let table = Table {
        rows: u32::try_from(view.len()).unwrap_or(u32::MAX),
        lines: RowLines::One,
        groups: &[],
        columns: &columns,
        widths: &[],
        hidden: &[],
        sorted: t.sort(),
        sort_status: [&text.sort_status[0], &text.sort_status[1]],
        checks: None,
        current: t.current_view(),
        status: None,
        context: false,
        on: changes_event,
    };
    let rows = PlanRows::new(&plan.plan.0, &text.labels);
    cx.table(
        Element::table(CHANGES).name(&text.tabs[1]).style(Style {
            grow: 1.0,
            ..Style::default()
        }),
        &table,
        |at, cells| {
            let row = view.get(at as usize).copied().unwrap_or(at);
            for col in [COL_ACTION, COL_SUBJECT, COL_SIZE, COL_UNDO] {
                match rows.cell(row, col) {
                    AppCell::Text(s) | AppCell::Mono(s) => cells.push(s),
                    AppCell::Size(b) => cells.size(b),
                    _ => cells.push(""),
                }
            }
            Row {
                key: rows.key(row),
                check: None,
                locked: "",
            }
        },
    );
}
