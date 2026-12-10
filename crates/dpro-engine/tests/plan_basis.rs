//! TD-0009 A6.5, A6.9: a plan's basis. A new build → `OsBuild`; the CBS pair or `Sessions.xml`
//! → `Servicing` for a DISM plan; the journal folder alone → `OtherJob`; the target missing →
//! `TargetGone`; nothing → `Ok`.

#![expect(clippy::unwrap_used, reason = "test helpers: any error fails the test")]

use std::{
    fs,
    path::{Path, PathBuf},
};

use dpro_core::{
    id::TargetId,
    plan::{Change, ChangeKind, OpDescriptor, OsBuild, Plan, PlanBuilder, Reversibility},
};
use dpro_engine::{
    basis::{Basis, Drift},
    paths,
    registry::{FakeRegistry, Hive, Value},
    servicing::{CBS_KEY, STAMP_VALUES},
};

const CURRENT_VERSION: &str = r"Microsoft\Windows NT\CurrentVersion";

/// A scratch target: `<root>\Windows\servicing\Sessions` and the volume `<root>`.
fn target(name: &str) -> (PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!("dpro-basis-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root); // ignore: a leftover from an earlier run, or nothing
    let windows = root.join("Windows");
    fs::create_dir_all(windows.join("servicing").join("Sessions")).unwrap();
    fs::write(sessions(&windows), "<Sessions/>").unwrap();
    (windows, root)
}

fn sessions(windows: &Path) -> PathBuf {
    windows
        .join("servicing")
        .join("Sessions")
        .join("Sessions.xml")
}

fn registry(build: &str, ubr: u32, cbs: u64) -> FakeRegistry {
    FakeRegistry::default()
        .with_value(
            Hive::Software,
            CURRENT_VERSION,
            "CurrentBuildNumber",
            Value::Str(build.into()),
        )
        .with_value(Hive::Software, CURRENT_VERSION, "UBR", Value::Dword(ubr))
        .with_value(Hive::Software, CBS_KEY, STAMP_VALUES[0], Value::Qword(cbs))
        .with_value(Hive::Software, CBS_KEY, STAMP_VALUES[1], Value::Dword(7))
}

/// A one-change plan: a feature (DISM) or a registry value (not DISM).
fn plan(dism: bool) -> Plan {
    let build = OsBuild {
        major: 10,
        minor: 0,
        build: 26100,
        revision: 1,
    };
    let op = OpDescriptor {
        id: "features.disable".into(),
        title_key: "op-features-disable".into(),
        category: "features".into(),
        cancellable: false,
    };
    let mut b = PlanBuilder::new(TargetId([1; 16]), build, op);
    let name = b.atom("TelnetClient").unwrap();
    let kind = if dism {
        ChangeKind::FeatureState {
            name,
            enable: false,
            source: None,
        }
    } else {
        ChangeKind::RegDelete {
            key: name,
            value: None,
        }
    };
    b.push(Change {
        kind,
        reversibility: Reversibility::Reversible,
        reboot_required: false,
    })
    .unwrap();
    b.finish()
}

#[test]
fn nothing_moved_is_fresh() {
    let (windows, volume) = target("fresh");
    let reg = registry("26100", 1, 133);
    let basis = Basis::capture(&reg, &windows, &volume, &plan(true));
    assert_eq!(basis.check(Some(&reg), &windows, &volume), Ok(()));
    fs::remove_dir_all(&volume).unwrap();
}

#[test]
fn a_new_build_or_revision_is_os_build() {
    let (windows, volume) = target("build");
    let basis = Basis::capture(&registry("26100", 1, 133), &windows, &volume, &plan(true));
    for (build, ubr) in [("26200", 1), ("26100", 2)] {
        let drift = basis.check(Some(&registry(build, ubr, 133)), &windows, &volume);
        assert!(
            matches!(drift, Err(Drift::OsBuild { then, now }) if then.revision == 1 && now != then),
            "{build}.{ubr}: {drift:?}"
        );
    }
    fs::remove_dir_all(&volume).unwrap();
}

#[test]
fn servicing_makes_a_dism_plan_stale_and_not_a_registry_one() {
    let (windows, volume) = target("servicing");
    let reg = registry("26100", 1, 133);
    let dism = Basis::capture(&reg, &windows, &volume, &plan(true));
    let other = Basis::capture(&reg, &windows, &volume, &plan(false));
    let moved = registry("26100", 1, 134);
    assert_eq!(
        dism.check(Some(&moved), &windows, &volume),
        Err(Drift::Servicing)
    );
    assert_eq!(other.check(Some(&moved), &windows, &volume), Ok(()));
    // CBS rewrote Sessions.xml, with the pair unchanged.
    let fresh = Basis::capture(&reg, &windows, &volume, &plan(true));
    fs::write(sessions(&windows), "<Sessions><Session/></Sessions>").unwrap();
    assert_eq!(
        fresh.check(Some(&reg), &windows, &volume),
        Err(Drift::Servicing)
    );
    fs::remove_dir_all(&volume).unwrap();
}

#[test]
fn another_job_on_the_target_is_other_job() {
    let (windows, volume) = target("job");
    let reg = registry("26100", 1, 133);
    // The first job ever creates the folder; a later one adds a file to it.
    let before_any = Basis::capture(&reg, &windows, &volume, &plan(false));
    let journal = paths::journal_dir(&volume);
    fs::create_dir_all(&journal).unwrap();
    assert_eq!(
        before_any.check(Some(&reg), &windows, &volume),
        Err(Drift::OtherJob)
    );
    let basis = Basis::capture(&reg, &windows, &volume, &plan(true));
    // Linux stamps times from a coarse clock (a few ms): a file written in the same tick leaves
    // the folder's last write as it was. Jobs are further apart than that; stale_t3 checks
    // Windows'.
    std::thread::sleep(std::time::Duration::from_millis(50));
    fs::write(journal.join("01JOB.dpj"), b"x").unwrap();
    assert_eq!(
        basis.check(Some(&reg), &windows, &volume),
        Err(Drift::OtherJob)
    );
    fs::remove_dir_all(&volume).unwrap();
}

#[test]
fn a_target_that_cant_be_read_is_gone() {
    let (windows, volume) = target("gone");
    let reg = registry("26100", 1, 133);
    let basis = Basis::capture(&reg, &windows, &volume, &plan(true));
    assert_eq!(
        basis.check(None::<&FakeRegistry>, &windows, &volume),
        Err(Drift::TargetGone),
        "no registry"
    );
    assert_eq!(
        basis.check(Some(&FakeRegistry::default()), &windows, &volume),
        Err(Drift::TargetGone),
        "no build in it"
    );
    fs::remove_dir_all(&volume).unwrap();
    assert_eq!(
        basis.check(Some(&reg), &windows, &volume),
        Err(Drift::TargetGone),
        "the image is gone"
    );
}
