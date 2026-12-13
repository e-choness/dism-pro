//! The grouping pass (TD-0009 A6.5): one walk over a plan builds the drawer's Summary, whose size
//! depends on its groups and reasons, never on its changes.

use dpro_core::{
    intern::Atom,
    plan::{Confirmation, Plan},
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

impl PreviewModel {
    /// One pass over `plan` in order.
    #[must_use]
    pub fn build(plan: &Plan, made_at: UnixMillis) -> Self {
        // Slice 3.3b's measure commit: the pass lands with the code.
        Self {
            totals: Totals::default(),
            groups: Vec::new(),
            reasons: Vec::new(),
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
        let _ = until;
        0
    }
}
