//! The target pill's and switcher's view-model (TD-0009 A5.4, A5.5): the targets discovery found,
//! which one is active, and what the pill says meanwhile.

use dpro_core::target::Target;

use crate::{
    Rev,
    engine::{Facts, TargetKey, TargetRow},
};

/// What the pill shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PillState {
    /// Discovery hasn't answered: a skeleton, `ui-target-detecting`.
    #[default]
    Detecting,
    /// The active target.
    Active,
    /// No target: `shell-target-none` ("No Windows found").
    None,
    /// The active target's volume left: `shell-target-gone`.
    Gone,
}

/// The targets and the active one.
#[derive(Clone, Debug, Default)]
pub struct TargetsVm {
    pub rows: Vec<TargetRow>,
    pub active: Option<TargetKey>,
    pub state: PillState,
    /// Running in `WinPE`: the running system is listed but never preselected (A5.10 item 11).
    pub winpe: bool,
    /// The spec or folder that didn't resolve, for the info bar (`shell-target-arg-invalid`).
    pub not_windows: Option<Box<str>>,
    pub rev: Rev,
}

impl TargetsVm {
    #[must_use]
    pub fn new(winpe: bool) -> Self {
        Self {
            winpe,
            ..Self::default()
        }
    }

    /// The active target's row.
    #[must_use]
    pub fn active_row(&self) -> Option<&TargetRow> {
        let key = self.active?;
        self.rows.iter().find(|r| r.key == key)
    }

    /// Discovery answered. `requested` (`--target`, a picked folder) wins if it resolved. Else
    /// the active target stays if it's still listed, and the pill warns if it isn't: the user
    /// picks another, nothing switches by itself. With none active yet, the default: the running
    /// Windows, or in `WinPE` the only offline install. Returns the target to activate if it
    /// changed, or came back.
    pub fn listed(
        &mut self,
        rows: Vec<TargetRow>,
        requested: Option<TargetKey>,
    ) -> Option<TargetKey> {
        self.rows = rows;
        self.rev.bump();
        let listed = |key: TargetKey| self.rows.iter().any(|r| r.key == key && r.readable);
        if let Some(key) = requested.filter(|&k| listed(k)) {
            let changed = self.active != Some(key) || self.state != PillState::Active;
            self.active = Some(key);
            self.state = PillState::Active;
            return changed.then_some(key);
        }
        match self.active {
            Some(key) if listed(key) => {
                let back = self.state == PillState::Gone;
                self.state = PillState::Active;
                back.then_some(key)
            }
            Some(_) => {
                self.state = PillState::Gone;
                None
            }
            None => {
                self.active = self.default_target();
                self.state = if self.active.is_some() {
                    PillState::Active
                } else {
                    PillState::None
                };
                self.active
            }
        }
    }

    /// The running Windows, or in `WinPE` the one offline install if there's exactly one.
    fn default_target(&self) -> Option<TargetKey> {
        let readable = || self.rows.iter().filter(|r| r.readable);
        if self.winpe {
            let mut offline =
                readable().filter(|r| matches!(r.target, Target::OfflineInstall { .. }));
            match (offline.next(), offline.next()) {
                (Some(only), None) => Some(only.key),
                _ => None,
            }
        } else {
            readable()
                .find(|r| matches!(r.target, Target::Online { .. }))
                .map(|r| r.key)
        }
    }

    /// The user picked `key` in the switcher. Returns it if it's listed, readable and new.
    pub fn pick(&mut self, key: TargetKey) -> Option<TargetKey> {
        let ok = self.rows.iter().any(|r| r.key == key && r.readable);
        if !ok || self.active == Some(key) && self.state == PillState::Active {
            return None;
        }
        self.active = Some(key);
        self.state = PillState::Active;
        self.rev.bump();
        Some(key)
    }

    /// A target's facts arrived.
    pub fn facts(&mut self, key: TargetKey, facts: Facts) {
        if let Some(row) = self.rows.iter_mut().find(|r| r.key == key) {
            row.facts = Some(facts);
            self.rev.bump();
        }
    }

    /// The target's volume left. The pill warns if it was the active one.
    pub fn gone(&mut self, key: TargetKey) {
        self.rows.retain(|r| r.key != key);
        if self.active == Some(key) {
            self.state = PillState::Gone;
        }
        self.rev.bump();
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn online(key: u16) -> TargetRow {
        TargetRow {
            key: TargetKey(key),
            target: Target::Online {
                windows_dir: PathBuf::from("C:\\Windows"),
            },
            facts: None,
            readable: true,
        }
    }

    fn offline(key: u16, readable: bool) -> TargetRow {
        TargetRow {
            key: TargetKey(key),
            target: Target::OfflineInstall {
                root: PathBuf::from(format!(
                    "{}:\\",
                    char::from(b'D' + u8::try_from(key).unwrap())
                )),
                windows_dir: PathBuf::from("Windows"),
            },
            facts: None,
            readable,
        }
    }

    #[test]
    fn the_running_windows_is_the_default() {
        let mut vm = TargetsVm::new(false);
        assert_eq!(vm.state, PillState::Detecting);
        let changed = vm.listed(vec![offline(1, true), online(0)], None);
        assert_eq!(changed, Some(TargetKey(0)));
        assert_eq!(vm.state, PillState::Active);
        assert_eq!(
            vm.listed(vec![online(0), offline(1, true)], None),
            None,
            "it stays"
        );
    }

    #[test]
    fn a_requested_target_wins_and_an_unreadable_one_never_does() {
        let mut vm = TargetsVm::new(false);
        let changed = vm.listed(vec![online(0), offline(1, true)], Some(TargetKey(1)));
        assert_eq!(changed, Some(TargetKey(1)));
        let mut vm = TargetsVm::new(false);
        let changed = vm.listed(vec![online(0), offline(1, false)], Some(TargetKey(1)));
        assert_eq!(changed, Some(TargetKey(0)));
        assert_eq!(
            vm.pick(TargetKey(1)),
            None,
            "unreadable targets are disabled"
        );
    }

    #[test]
    fn winpe_preselects_only_a_single_offline_install() {
        let mut vm = TargetsVm::new(true);
        assert_eq!(
            vm.listed(vec![online(0), offline(1, true)], None),
            Some(TargetKey(1))
        );
        let mut vm = TargetsVm::new(true);
        assert_eq!(
            vm.listed(vec![online(0), offline(1, true), offline(2, true)], None),
            None
        );
        assert_eq!(vm.state, PillState::None);
    }

    #[test]
    fn a_volume_that_leaves_warns_until_another_is_picked() {
        let mut vm = TargetsVm::new(false);
        vm.listed(vec![online(0), offline(1, true)], Some(TargetKey(1)));
        vm.gone(TargetKey(1));
        assert_eq!(vm.state, PillState::Gone);
        assert_eq!(
            vm.listed(vec![online(0)], None),
            None,
            "nothing switches by itself"
        );
        assert_eq!(vm.state, PillState::Gone);
        assert_eq!(
            vm.listed(vec![online(0), offline(1, true)], None),
            Some(TargetKey(1)),
            "reattached, it comes back"
        );
        vm.gone(TargetKey(1));
        assert_eq!(vm.pick(TargetKey(0)), Some(TargetKey(0)));
        assert_eq!(vm.state, PillState::Active);
        assert_eq!(vm.pick(TargetKey(0)), None, "already active");
    }
}
