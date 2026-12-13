//! The All changes tab's rows (TD-0009 A6.5): a plan as A2's `RowSource`, for the table's sort
//! and filter keys.

use dpro_core::plan::{ACTIONS, Plan};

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
#[derive(Clone, Debug, PartialEq, Eq)]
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
        // Slice 3.3b's measure commit: the cells land with the code.
        let _ = (row, col, self.labels);
        Cell::Empty
    }
}
