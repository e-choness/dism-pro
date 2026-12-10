//! TD-0009 A6.5, A6.9: the confirmation a plan needs. Click when every change can be undone;
//! Hold for a permanent change among at most 50; the typed count above 50 with a permanent one,
//! or for any boot or partition change.

use dpro_core::{
    plan::{ChangeKind, Confirmation, PlanSummary, TYPED_ABOVE, required_confirmation},
    units::Bytes,
};

fn summary(changes: u64, irreversible: u64) -> PlanSummary {
    PlanSummary {
        changes,
        irreversible,
        ..PlanSummary::default()
    }
}

#[test]
fn the_truth_table() {
    use Confirmation::{Click, Hold, TypedCount};
    assert_eq!(TYPED_ABOVE, 50);
    for (changes, permanent, boot, want) in [
        (1, 0, false, Click),
        (100_000, 0, false, Click),
        (1, 1, false, Hold),
        (50, 1, false, Hold),
        (50, 50, false, Hold),
        (51, 1, false, TypedCount),
        (100_000, 100_000, false, TypedCount),
        (1, 0, true, TypedCount),
        (1, 1, true, TypedCount),
        (51, 0, true, TypedCount),
    ] {
        assert_eq!(
            required_confirmation(&summary(changes, permanent), boot),
            want,
            "{changes} changes, {permanent} permanent, boot {boot}"
        );
    }
}

#[test]
fn a_stronger_confirmation_satisfies_a_weaker_one() {
    use Confirmation::{Click, Hold, TypedCount};
    assert!(TypedCount > Hold && Hold > Click);
    assert!(TypedCount >= Hold, "typing the count satisfies a hold");
}

#[test]
fn no_kind_touches_boot_today() {
    let s = String::new;
    let kinds: Vec<ChangeKind<String>> = vec![
        ChangeKind::FileQuarantine {
            path: s(),
            bytes: Bytes(0),
            unique_bytes: Bytes(0),
        },
        ChangeKind::FileDelete {
            path: s(),
            bytes: Bytes(0),
            unique_bytes: Bytes(0),
        },
        ChangeKind::PendingQuarantine {
            path: s(),
            dest: s(),
        },
        ChangeKind::RegDelete {
            key: s(),
            value: None,
        },
        ChangeKind::ServiceDelete {
            name: s(),
            captured_config: s(),
        },
        ChangeKind::TaskState {
            path: s(),
            enabled: false,
        },
        ChangeKind::TaskDelete {
            path: s(),
            xml: s(),
        },
        ChangeKind::StartupEntry {
            id: s(),
            enabled: false,
        },
        ChangeKind::FirewallRuleDelete { rule: s() },
        ChangeKind::FeatureState {
            name: s(),
            enable: true,
            source: None,
        },
        ChangeKind::PackageAdd { path: s() },
        ChangeKind::PackageRemove { identity: s() },
        ChangeKind::DriverAdd { inf: s() },
        ChangeKind::DriverRemove { published: s() },
        ChangeKind::MsiRegistrationDelete {
            product_code: s(),
            keys: s(),
        },
        ChangeKind::Native {
            api: s(),
            args: s(),
        },
        ChangeKind::FileRestore {
            quarantined: s(),
            path: s(),
        },
    ];
    for k in &kinds {
        assert!(!k.touches_boot(), "{}", k.name());
    }
}

#[test]
fn action_keys_follow_the_kind_names() {
    let s = String::new;
    let enable = ChangeKind::FeatureState {
        name: s(),
        enable: true,
        source: None,
    };
    let disable = ChangeKind::FeatureState {
        name: s(),
        enable: false,
        source: None,
    };
    assert_eq!(enable.action_key(), "change-feature_enable");
    assert_eq!(disable.action_key(), "change-feature_disable");
    let k = ChangeKind::DriverRemove { published: s() };
    assert_eq!(k.action_key(), format!("change-{}", k.name()));
}
