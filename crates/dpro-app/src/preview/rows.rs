//! The All changes tab's rows (TD-0009 A6.5): a plan as A2's `RowSource`, for the table's sort
//! and filter keys.

use dpro_core::plan::{ACTIONS, ChangeKind, Plan, Reversibility, Subject};

use crate::table::{Cell, ColumnId, RowKey, RowSource};

/// What the change does.
pub const COL_ACTION: ColumnId = ColumnId(0);
/// What it's done to: a path, a name, a key.
pub const COL_SUBJECT: ColumnId = ColumnId(1);
/// The bytes it frees, for file changes.
pub const COL_SIZE: ColumnId = ColumnId(2);
/// How it's undone.
pub const COL_UNDO: ColumnId = ColumnId(3);

/// How a change is undone, as the Undo column says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum UndoClass {
    Undoable = 0,
    Until = 1,
    Via = 2,
    Permanent = 3,
}

/// The tab's texts in the window's locale, resolved once per locale.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ActionLabels {
    /// By [`dpro_core::plan::ChangeKind::action_index`].
    pub actions: [Box<str>; ACTIONS],
    /// By [`UndoClass`].
    pub undo: [Box<str>; 4],
}

/// A plan's changes as table rows. A row's key is the change's index: a plan never changes.
#[derive(Clone, Copy, Debug)]
pub struct PlanRows<'a> {
    plan: &'a Plan,
    labels: &'a ActionLabels,
}

impl<'a> PlanRows<'a> {
    #[must_use]
    pub const fn new(plan: &'a Plan, labels: &'a ActionLabels) -> Self {
        Self { plan, labels }
    }
}

impl RowSource for PlanRows<'_> {
    fn len(&self) -> u32 {
        u32::try_from(self.plan.changes().len()).unwrap_or(u32::MAX)
    }

    fn key(&self, row: u32) -> RowKey {
        RowKey(u64::from(row))
    }

    fn cell(&self, row: u32, col: ColumnId) -> Cell<'_> {
        let Some(c) = self.plan.changes().get(row as usize) else {
            return Cell::Empty;
        };
        match col {
            COL_ACTION => Cell::Text(&self.labels.actions[c.kind.action_index()]),
            COL_SUBJECT => {
                let (Subject::One(atom) | Subject::KeyValue(atom, _)) = c.kind.subject();
                let bytes = self.plan.strings().get(*atom).unwrap_or_default();
                Cell::Mono(valid_prefix(bytes))
            }
            COL_SIZE => match c.kind {
                ChangeKind::FileQuarantine { unique_bytes, .. }
                | ChangeKind::FileDelete { unique_bytes, .. } => Cell::Size(unique_bytes),
                _ => Cell::Empty,
            },
            COL_UNDO => Cell::Text(&self.labels.undo[undo_class(&c.reversibility) as usize]),
            _ => Cell::Empty,
        }
    }
}

/// How `r` is undone.
#[must_use]
pub const fn undo_class<S>(r: &Reversibility<S>) -> UndoClass {
    match r {
        Reversibility::Reversible => UndoClass::Undoable,
        Reversibility::ReversibleUntil { .. } => UndoClass::Until,
        Reversibility::ReversibleVia { .. } => UndoClass::Via,
        Reversibility::Irreversible { .. } => UndoClass::Permanent,
    }
}

/// The longest valid UTF-8 prefix: a name that isn't valid UTF-8 sorts and filters by it.
fn valid_prefix(bytes: &[u8]) -> &str {
    match std::str::from_utf8(bytes) {
        Ok(s) => s,
        Err(e) => std::str::from_utf8(&bytes[..e.valid_up_to()]).unwrap_or_default(),
    }
}
