//! The grouping pass (TD-0009 A6.5): one walk over a plan builds the drawer's Summary, whose size
//! depends on its groups and reasons, never on its changes.

use dpro_core::{
    intern::Atom,
    plan::{ACTION_KEYS, ACTIONS, Change, Confirmation, Plan, Reversibility},
    units::{Bytes, UnixMillis},
};

/// Plans up to this many changes are grouped inline in `update`; larger ones off the UI thread.
pub const INLINE_MAX: u64 = 5_000;
/// Distinct permanent reasons the Summary names; the rest are counted.
pub const REASONS_SHOWN: usize = 3;
/// A day in milliseconds.
pub const DAY_MS: u64 = 86_400_000;

/// Counts over the whole plan.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    pub changes: u64,
    pub unique_bytes: Bytes,
    /// Changes that can be undone: `Reversible`, `ReversibleUntil` and `ReversibleVia`.
    pub undoable: u64,
    pub undoable_unique: Bytes,
    /// Of those, undoable only until a deadline.
    pub expiring: u64,
    /// The earliest deadline.
    pub earliest: Option<UnixMillis>,
    /// Changes that can't be undone.
    pub permanent: u64,
    /// Changes that finish at the next restart.
    pub restart: u64,
    /// Changes undone by applying their inverse (best effort).
    pub via: u64,
}

/// A Summary row's title.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupTitle {
    /// A group the operation named: its Fluent ID and what it's about.
    Named { key: Atom, subject: Option<Atom> },
    /// Changes outside every group, by what they do (`change-*`).
    Action(&'static str),
}

/// One Summary row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GroupRow {
    pub title: GroupTitle,
    /// The action every change in the row does; `None` when they differ.
    pub action: Option<&'static str>,
    pub changes: u64,
    pub unique_bytes: Bytes,
    pub permanent: u64,
    pub earliest: Option<UnixMillis>,
    pub restart: u64,
}

impl GroupRow {
    const fn new(title: GroupTitle, action: &'static str) -> Self {
        Self {
            title,
            action: Some(action),
            changes: 0,
            unique_bytes: Bytes::ZERO,
            permanent: 0,
            earliest: None,
            restart: 0,
        }
    }
}

/// The drawer's Summary of one plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewModel {
    pub totals: Totals,
    /// In plan order: a row appears where its first change is.
    pub groups: Vec<GroupRow>,
    /// Distinct permanent reasons and their counts, most frequent first (ties: first seen).
    pub reasons: Vec<(Atom, u64)>,
    pub required: Confirmation,
    /// When the plan was made: days are counted from here, so they don't tick.
    pub made_at: UnixMillis,
}

/// No derived row yet for an action.
const NONE: u32 = u32::MAX;

fn earlier(a: Option<UnixMillis>, b: UnixMillis) -> UnixMillis {
    a.map_or(b, |a| a.min(b))
}

impl PreviewModel {
    /// One pass over `plan` in order: changes inside a named group add to its row, the others to
    /// their action's row, made where the action first appears. Reads no strings; allocates only
    /// as rows and reasons appear.
    #[must_use]
    pub fn build(plan: &Plan, made_at: UnixMillis) -> Self {
        let mut totals = Totals::default();
        let mut rows: Vec<GroupRow> = Vec::new();
        let mut reasons: Vec<(Atom, u64)> = Vec::new();
        let mut derived = [NONE; ACTIONS];
        let mut named = plan.groups().iter().peekable();
        // The row of the named group the walk is in, and where that group ends.
        let mut current: Option<(usize, u32)> = None;
        for (i, change) in (0u32..).zip(plan.changes()) {
            if current.is_some_and(|(_, end)| i >= end) {
                current = None;
            }
            if current.is_none()
                && let Some(g) = named.next_if(|g| g.start == i)
            {
                let action = change.kind.action_key();
                let title = GroupTitle::Named {
                    key: g.title_key,
                    subject: g.subject,
                };
                rows.push(GroupRow::new(title, action));
                current = Some((rows.len() - 1, g.start + g.len));
            }
            let index = change.kind.action_index();
            let row = match current {
                Some((row, _)) => row,
                None if derived[index] != NONE => derived[index] as usize,
                None => {
                    rows.push(GroupRow::new(
                        GroupTitle::Action(ACTION_KEYS[index]),
                        ACTION_KEYS[index],
                    ));
                    derived[index] = u32::try_from(rows.len() - 1).unwrap_or(NONE);
                    rows.len() - 1
                }
            };
            add(&mut totals, &mut rows[row], &mut reasons, change);
        }
        // Stable: equal counts keep the order they were first seen in.
        reasons.sort_by_key(|&(_, n)| std::cmp::Reverse(n));
        Self {
            totals,
            groups: rows,
            reasons,
            required: plan.required_confirmation(),
            made_at,
        }
    }

    /// The reasons the Summary names.
    #[must_use]
    pub fn shown_reasons(&self) -> &[(Atom, u64)] {
        &self.reasons[..self.reasons.len().min(REASONS_SHOWN)]
    }

    /// How many more distinct reasons there are.
    #[must_use]
    pub fn more_reasons(&self) -> usize {
        self.reasons.len().saturating_sub(REASONS_SHOWN)
    }

    /// Whole days from the plan's making to `until`, rounded up, at least 1.
    #[must_use]
    pub fn days_left(&self, until: UnixMillis) -> u64 {
        until
            .0
            .saturating_sub(self.made_at.0)
            .div_ceil(DAY_MS)
            .max(1)
    }
}

/// Adds one change to the totals, its row and the reasons.
fn add(t: &mut Totals, row: &mut GroupRow, reasons: &mut Vec<(Atom, u64)>, c: &Change<Atom>) {
    let (_, unique) = c.kind.freed();
    t.changes += 1;
    t.unique_bytes = t.unique_bytes.saturating_add(unique);
    row.changes += 1;
    row.unique_bytes = row.unique_bytes.saturating_add(unique);
    if row.action.is_some_and(|a| a != c.kind.action_key()) {
        row.action = None;
    }
    if c.reboot_required {
        t.restart += 1;
        row.restart += 1;
    }
    match &c.reversibility {
        Reversibility::Irreversible { reason } => {
            t.permanent += 1;
            row.permanent += 1;
            match reasons.iter_mut().find(|(a, _)| a == reason) {
                Some((_, n)) => *n += 1,
                None => reasons.push((*reason, 1)),
            }
            return;
        }
        Reversibility::ReversibleUntil { until } => {
            t.expiring += 1;
            t.earliest = Some(earlier(t.earliest, *until));
            row.earliest = Some(earlier(row.earliest, *until));
        }
        Reversibility::ReversibleVia { .. } => t.via += 1,
        Reversibility::Reversible => {}
    }
    t.undoable += 1;
    t.undoable_unique = t.undoable_unique.saturating_add(unique);
}
