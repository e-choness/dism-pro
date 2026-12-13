//! Synthetic plans for the preview's benches and tests (TD-0009 A6.7): deterministic, so Ir
//! counts repeat.
//! - [`grouped`]: `n` `FileQuarantine` changes over 7 named groups, WTF-8 paths averaging about
//!   90 bytes, one in 1,000 not valid UTF-8, a mix of reversibility and restarts;
//! - [`ungrouped`]: `n` changes of 6 kinds with no groups;
//! - [`native_irreversible`]: one `Native` change that can't be undone.

#![allow(dead_code, reason = "each bench and test uses some of the fixtures")]
#![allow(
    clippy::expect_used,
    reason = "fixtures: a failure to build one fails the bench or test"
)]

use dpro_core::{
    id::TargetId,
    plan::{Change, ChangeKind, OpDescriptor, OsBuild, Plan, PlanBuilder, Reversibility},
    units::{Bytes, UnixMillis},
};

/// When the fixtures' plans were made: deadlines are counted from here.
pub(crate) const MADE_AT: UnixMillis = UnixMillis(1_800_000_000_000);
/// A day in milliseconds.
pub(crate) const DAY: u64 = 86_400_000;
/// The named groups of [`grouped`].
pub(crate) const GROUPS: u32 = 7;

const BUILD: OsBuild = OsBuild {
    major: 10,
    minor: 0,
    build: 26100,
    revision: 1,
};

fn builder(id: &str) -> PlanBuilder {
    PlanBuilder::new(
        TargetId([7; 16]),
        BUILD,
        OpDescriptor {
            id: id.into(),
            title_key: format!("op-{id}"),
            category: "clean".into(),
            cancellable: true,
        },
    )
}

/// A cheap deterministic sequence (xorshift), so the fixtures don't need a crate.
struct Seq(u64);

impl Seq {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

/// A path of 60 to 120 bytes; every 1,000th has a lone surrogate's WTF-8 bytes in it.
fn path(seq: &mut Seq, i: u32, out: &mut Vec<u8>) {
    out.clear();
    out.extend_from_slice(br"C:\Users\Someone\AppData\Local\Temp\cache-");
    let len = 60 + usize::try_from(seq.below(61)).unwrap_or(0);
    let mut k = u64::from(i);
    while out.len() + 4 < len {
        out.push(b'a' + u8::try_from(k % 26).unwrap_or(0));
        k = k / 26 + seq.below(7);
    }
    if i % 1_000 == 999 {
        out.extend_from_slice(&[0xED, 0xA0, 0x80]); // U+D800 as WTF-8
    }
    out.extend_from_slice(format!("{:x}", i % 4_096).as_bytes());
}

/// `n` file quarantines over [`GROUPS`] named groups of near-equal size. Of each 100 changes,
/// 90 can be undone until a deadline 7 days out (the 7th group's 3.5), 8 can be undone, and 2
/// are permanent with one of three reasons; one in 50 needs a restart.
#[must_use]
pub(crate) fn grouped(n: u32) -> Plan {
    let mut b = builder("clean.temp");
    let mut seq = Seq(0x9E37_79B9_7F4A_7C15);
    let titles = (0..GROUPS)
        .map(|g| b.atom(&format!("group-clean-{g}")).expect("atom"))
        .collect::<Vec<_>>();
    let reasons =
        ["rev-in-use", "rev-no-quarantine", "rev-native"].map(|r| b.atom(r).expect("atom"));
    let subject = b.atom(r"C:\Users\Someone").expect("atom");
    let mut bytes = Vec::with_capacity(128);
    let per_group = n.div_ceil(GROUPS);
    for i in 0..n {
        let g = i / per_group.max(1);
        if i % per_group.max(1) == 0 {
            let subject = g.is_multiple_of(2).then_some(subject);
            b.begin_group(titles[g as usize], subject).expect("group");
        }
        path(&mut seq, i, &mut bytes);
        let path = b.atom_bytes(&bytes).expect("atom");
        let size = 512 + seq.below(1 << 20);
        let days = if g == GROUPS - 1 {
            DAY * 7 / 2
        } else {
            DAY * 7
        };
        let reversibility = match i % 100 {
            0 | 1 => Reversibility::Irreversible {
                reason: reasons[(i / 100 % 3) as usize],
            },
            2..=9 => Reversibility::Reversible,
            _ => Reversibility::ReversibleUntil {
                until: UnixMillis(MADE_AT.0 + days),
            },
        };
        b.push(Change {
            kind: ChangeKind::FileQuarantine {
                path,
                bytes: Bytes(size),
                unique_bytes: Bytes(size - size / 8),
            },
            reversibility,
            reboot_required: i % 50 == 0,
        })
        .expect("push");
    }
    b.finish()
}

/// `n` changes of 6 kinds in turn, outside every group: quarantines, deletes, registry
/// deletes, feature disables, package removals and service start types.
#[must_use]
pub(crate) fn ungrouped(n: u32) -> Plan {
    let mut b = builder("mixed");
    let mut seq = Seq(0xD1B5_4A32_D192_ED03);
    let reason = b.atom("rev-native").expect("atom");
    let mut bytes = Vec::with_capacity(128);
    for i in 0..n {
        path(&mut seq, i, &mut bytes);
        let s = b.atom_bytes(&bytes).expect("atom");
        let size = Bytes(4_096 + seq.below(1 << 16));
        let (kind, reversibility) = match i % 6 {
            0 => (
                ChangeKind::FileQuarantine {
                    path: s,
                    bytes: size,
                    unique_bytes: size,
                },
                Reversibility::ReversibleUntil {
                    until: UnixMillis(MADE_AT.0 + DAY * 7),
                },
            ),
            1 => (
                ChangeKind::FileDelete {
                    path: s,
                    bytes: size,
                    unique_bytes: size,
                },
                Reversibility::Irreversible { reason },
            ),
            2 => (
                ChangeKind::RegDelete {
                    key: s,
                    value: None,
                },
                Reversibility::Reversible,
            ),
            3 => (
                ChangeKind::FeatureState {
                    name: s,
                    enable: false,
                    source: None,
                },
                Reversibility::ReversibleVia {
                    inverse: Box::new(ChangeKind::FeatureState {
                        name: s,
                        enable: true,
                        source: None,
                    }),
                },
            ),
            4 => (
                ChangeKind::PackageRemove { identity: s },
                Reversibility::Irreversible { reason },
            ),
            _ => (
                ChangeKind::ServiceStart {
                    name: s,
                    new: dpro_core::plan::StartType::Disabled,
                },
                Reversibility::Reversible,
            ),
        };
        b.push(Change {
            kind,
            reversibility,
            reboot_required: i % 6 == 3,
        })
        .expect("push");
    }
    b.finish()
}

/// One `Native` change that can't be undone.
#[must_use]
pub(crate) fn native_irreversible() -> Plan {
    let mut b = builder("native");
    let api = b.atom("SetSystemFileCacheSize").expect("atom");
    let args = b.atom("0 0 0").expect("atom");
    let reason = b.atom("rev-native").expect("atom");
    b.push(Change {
        kind: ChangeKind::Native { api, args },
        reversibility: Reversibility::Irreversible { reason },
        reboot_required: false,
    })
    .expect("push");
    b.finish()
}

/// `n` registry deletes that can all be undone: a plan that asks only for a click.
#[must_use]
pub(crate) fn reversible(n: u32) -> Plan {
    let mut b = builder("reversible");
    let mut seq = Seq(0x9E37_79B9_7F4A_7C15);
    let mut bytes = Vec::with_capacity(128);
    for i in 0..n {
        path(&mut seq, i, &mut bytes);
        let key = b.atom_bytes(&bytes).expect("atom");
        b.push(Change {
            kind: ChangeKind::RegDelete { key, value: None },
            reversibility: Reversibility::Reversible,
            reboot_required: false,
        })
        .expect("push");
    }
    b.finish()
}
