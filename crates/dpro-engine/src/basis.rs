//! What a plan was made against, and whether the target has moved since (TD-0009 A6.5, TD-0001
//! §5.2 step 1). Captured on the target's actor in the request that plans, and checked in the
//! request that journals and applies, before anything is written: a stale plan is refused with
//! no journal left behind. The same check runs early, when the app is activated again or a job on
//! the target ends, so the user learns it before holding for 1.5 s.
//!
//! From 4.1 on, file plans add the USN cursor of each volume they touch (decision #10, S-04);
//! [`Drift::Files`] is its answer.

use std::path::Path;

use dpro_core::plan::{ChangeKind, OsBuild, Plan};

use crate::{identity, registry::RegistryView, servicing::Stamp};

/// What a plan was made against.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Basis {
    os_build: OsBuild,
    /// The servicing stamp, with the target's journal folder in it.
    stamp: Stamp,
    /// Whether the plan goes through DISM (features, packages, drivers, health), so a servicing
    /// change makes it stale. Any plan is stale after another job on the target.
    servicing: bool,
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

impl Basis {
    /// What `plan` is made against, read now from the target whose `SOFTWARE` hive `reg` shows.
    /// A build that can't be read falls back to the plan's.
    #[must_use]
    pub fn capture(
        reg: &impl RegistryView,
        windows_dir: &Path,
        volume_root: &Path,
        plan: &Plan,
    ) -> Self {
        Self {
            os_build: identity::os_build(reg).unwrap_or(plan.os_build),
            stamp: Stamp::of(reg, windows_dir, volume_root),
            servicing: plan.changes().iter().any(|c| goes_through_dism(&c.kind)),
        }
    }

    /// Whether the target is still as it was: two registry values, the build, two file stats
    /// (U32: ≤ 2 ms). `reg` is `None` when the target's registry can't be opened.
    ///
    /// # Errors
    /// The first [`Drift`] found: the target gone, the build, servicing, then another job.
    pub fn check(
        &self,
        reg: Option<&impl RegistryView>,
        windows_dir: &Path,
        volume_root: &Path,
    ) -> Result<(), Drift> {
        let Some(reg) = reg.filter(|_| windows_dir.is_dir()) else {
            return Err(Drift::TargetGone);
        };
        let now = identity::os_build(reg).ok_or(Drift::TargetGone)?;
        if now != self.os_build {
            return Err(Drift::OsBuild {
                then: self.os_build,
                now,
            });
        }
        let moved = self
            .stamp
            .changed(&Stamp::of(reg, windows_dir, volume_root));
        if self.servicing && moved.servicing && self.stamp.is_usable() {
            return Err(Drift::Servicing);
        }
        if moved.journal {
            return Err(Drift::OtherJob);
        }
        Ok(())
    }
}

/// Changes DISM applies, which a servicing change elsewhere can make wrong.
fn goes_through_dism<S>(kind: &ChangeKind<S>) -> bool {
    matches!(
        kind,
        ChangeKind::FeatureState { .. }
            | ChangeKind::PackageAdd { .. }
            | ChangeKind::PackageRemove { .. }
            | ChangeKind::DriverAdd { .. }
            | ChangeKind::DriverRemove { .. }
            | ChangeKind::Native { .. }
    )
}
