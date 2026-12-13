//! What reviewing a plan carries between the UI and the engine (TD-0009 A6.5): the plan's name,
//! the request's, the approval, and why a plan went stale. Plain data, here so `dpro-app` (no OS
//! deps) and `dpro-engine` share one definition.

use std::sync::atomic::{AtomicU64, Ordering};

use crate::plan::{Confirmation, OsBuild};

/// A stored plan's name: per process, never reused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PlanId(u64);

impl PlanId {
    /// A name no plan of this process had.
    #[must_use]
    pub fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// One plan request from the UI; answers to an older request are dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RequestId(pub u64);

impl RequestId {
    /// A request id no request of this process had.
    #[must_use]
    pub fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// What the user (or, with A8, an agent) gave to apply a plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Approval {
    pub confirmation: Confirmation,
    /// The count typed, for [`Confirmation::TypedCount`].
    pub typed: Option<u64>,
    pub by: Approver,
}

/// Who approved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Approver {
    User,
}

/// How the target moved since a plan was made: why it's stale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Drift {
    /// The OS was updated: a new build, or a new revision of it.
    OsBuild { then: OsBuild, now: OsBuild },
    /// Servicing changed the target (CBS's pair or `Sessions.xml` moved): another tool or
    /// Windows Update installed or removed something.
    Servicing,
    /// A DISM Pro job ran on the target, from this process or another (the agent broker).
    OtherJob,
    /// Files the plan touches changed (4.1 on, decision #10).
    Files { changed: u32 },
    /// The target can't be read any more: an image unmounted, a disk removed.
    TargetGone,
}
