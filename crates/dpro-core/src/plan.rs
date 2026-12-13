//! The plan model (TD-0001 §5.1): an inert list of changes, previewed before anything is
//! applied. Plans hold no OS handles and are safe to serialize, diff and send to helpers.
//!
//! Changes are generic over their string type `S`: in memory `S = Atom` (indices into the
//! plan's [`Interner`]), and in the JSON document ([`PlanDoc`]) `S = String`.
//! [`ChangeKind::try_map`] converts between the two.

use serde::{Deserialize, Serialize};

use crate::{
    Error,
    id::TargetId,
    intern::{Atom, Interner},
    units::{Bytes, UnixMillis},
};

/// Current plan schema name (TD-0002 §5.4: every JSON document names its schema).
pub const PLAN_SCHEMA: &str = "plan.v1";

/// Windows build the plan was made against; re-checked at apply time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct OsBuild {
    pub major: u32,
    pub minor: u32,
    pub build: u32,
    /// Update build revision (UBR).
    pub revision: u32,
}

/// What produced the plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpDescriptor {
    /// Stable operation id, e.g. `clean.temp-files`.
    pub id: String,
    /// Fluent message id of the title.
    pub title_key: String,
    pub category: String,
    /// Whether a running job can stop mid-change (coarse native ops often can't).
    pub cancellable: bool,
}

/// Registry value data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RegData<S> {
    Sz(S),
    ExpandSz(S),
    /// NUL-separated strings.
    MultiSz(S),
    Dword(u32),
    Qword(u64),
    /// Raw bytes, held in the arena.
    Binary(S),
}

/// Service start type (SCM `SERVICE_*_START` values 0–4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StartType {
    Boot,
    System,
    Auto,
    Demand,
    Disabled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppxScope {
    CurrentUser,
    AllUsers,
    /// De-provision for new users.
    Provisioned,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExternalKind {
    Uninstaller,
    Installer,
}

/// One mutation. Strings are `S`; see the module docs.
///
/// **Never reorder or remove variants**: the journal's binary encoding stores the variant
/// index. Add new kinds at the end. (Serde's default external tagging is used because the
/// journal format, postcard, can't decode internally tagged enums.)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind<S> {
    /// Same-volume rename into the job's quarantine folder.
    FileQuarantine {
        path: S,
        bytes: Bytes,
        unique_bytes: Bytes,
    },
    /// Always irreversible.
    FileDelete {
        path: S,
        bytes: Bytes,
        unique_bytes: Bytes,
    },
    /// Reboot-time move into quarantine for files in use (TD-0014/0015 addendum).
    PendingQuarantine {
        path: S,
        dest: S,
    },
    RegSet {
        key: S,
        value: S,
        new: RegData<S>,
    },
    /// `value: None` deletes the whole key.
    RegDelete {
        key: S,
        value: Option<S>,
    },
    ServiceStart {
        name: S,
        new: StartType,
    },
    /// `captured_config` is the serialized config used to recreate the service on undo.
    ServiceDelete {
        name: S,
        captured_config: S,
    },
    TaskState {
        path: S,
        enabled: bool,
    },
    /// `xml` is the task definition, re-registered on undo.
    TaskDelete {
        path: S,
        xml: S,
    },
    StartupEntry {
        id: S,
        enabled: bool,
    },
    FirewallRuleDelete {
        rule: S,
    },
    FeatureState {
        name: S,
        enable: bool,
        source: Option<S>,
    },
    AppxRemove {
        full_name: S,
        scope: AppxScope,
    },
    PackageAdd {
        path: S,
    },
    PackageRemove {
        identity: S,
    },
    DriverAdd {
        inf: S,
    },
    DriverRemove {
        published: S,
    },
    /// Expert-only; undo restores the full registry subtree in `keys`.
    MsiRegistrationDelete {
        product_code: S,
        keys: S,
    },
    /// Coarse DISM/WIMGAPI call; `api` names it and `args` is its serialized arguments.
    Native {
        api: S,
        args: S,
    },
    /// Third-party code. Always irreversible; journaled for audit only.
    ExternalProgram {
        command: S,
        kind: ExternalKind,
    },
    /// Moves a quarantined file back: the inverse of `FileQuarantine`, produced by undo.
    /// Not in TD-0001 §5.1's list (needs an addendum).
    FileRestore {
        quarantined: S,
        path: S,
    },
}

/// Whether and how a change can be undone. Variant order is part of the journal format.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reversibility<S> {
    /// The exact inverse is captured in the journal at apply time.
    Reversible,
    /// Reversible until a deadline, e.g. the quarantine TTL.
    ReversibleUntil { until: UnixMillis },
    /// Undone by applying `inverse`, best effort (e.g. re-enable a feature).
    ReversibleVia { inverse: Box<ChangeKind<S>> },
    /// `reason` is a Fluent message id explaining why.
    Irreversible { reason: S },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change<S> {
    pub kind: ChangeKind<S>,
    pub reversibility: Reversibility<S>,
    pub reboot_required: bool,
}

impl<S> ChangeKind<S> {
    /// Stable snake-case name, as used in JSON.
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            Self::FileQuarantine { .. } => "file_quarantine",
            Self::FileDelete { .. } => "file_delete",
            Self::PendingQuarantine { .. } => "pending_quarantine",
            Self::RegSet { .. } => "reg_set",
            Self::RegDelete { .. } => "reg_delete",
            Self::ServiceStart { .. } => "service_start",
            Self::ServiceDelete { .. } => "service_delete",
            Self::TaskState { .. } => "task_state",
            Self::TaskDelete { .. } => "task_delete",
            Self::StartupEntry { .. } => "startup_entry",
            Self::FirewallRuleDelete { .. } => "firewall_rule_delete",
            Self::FeatureState { .. } => "feature_state",
            Self::AppxRemove { .. } => "appx_remove",
            Self::PackageAdd { .. } => "package_add",
            Self::PackageRemove { .. } => "package_remove",
            Self::DriverAdd { .. } => "driver_add",
            Self::DriverRemove { .. } => "driver_remove",
            Self::MsiRegistrationDelete { .. } => "msi_registration_delete",
            Self::Native { .. } => "native",
            Self::ExternalProgram { .. } => "external_program",
            Self::FileRestore { .. } => "file_restore",
        }
    }

    /// Kinds that can never be undone, whatever the caller claims (TD-0001 §5.1).
    #[must_use]
    pub fn is_always_irreversible(&self) -> bool {
        matches!(self, Self::FileDelete { .. } | Self::ExternalProgram { .. })
    }

    /// Whether the change touches the boot configuration or the partition layout, which always
    /// asks for the typed count (TD-0009 A6.5). False for every kind today: P-22's TD (4.7) sets
    /// it for the kinds it adds.
    #[must_use]
    #[allow(
        clippy::unused_self,
        reason = "per kind once P-22 adds boot kinds (TD-0009 A6.5)"
    )]
    pub const fn touches_boot(&self) -> bool {
        false
    }

    /// The object the change acts on, borrowed: what the preview's and the CLI's Object column
    /// show (TD-0009 A6.5).
    #[must_use]
    pub fn subject(&self) -> Subject<'_, S> {
        use ChangeKind as K;
        match self {
            K::FileQuarantine { path, .. }
            | K::FileDelete { path, .. }
            | K::PendingQuarantine { path, .. }
            | K::TaskState { path, .. }
            | K::TaskDelete { path, .. }
            | K::PackageAdd { path }
            | K::FileRestore { path, .. } => Subject::One(path),
            K::RegSet { key, value, .. }
            | K::RegDelete {
                key,
                value: Some(value),
            } => Subject::KeyValue(key, value),
            K::RegDelete { key, value: None } => Subject::One(key),
            K::ServiceStart { name, .. }
            | K::ServiceDelete { name, .. }
            | K::FeatureState { name, .. } => Subject::One(name),
            K::StartupEntry { id, .. } => Subject::One(id),
            K::FirewallRuleDelete { rule } => Subject::One(rule),
            K::AppxRemove { full_name, .. } => Subject::One(full_name),
            K::PackageRemove { identity } => Subject::One(identity),
            K::DriverAdd { inf } => Subject::One(inf),
            K::DriverRemove { published } => Subject::One(published),
            K::MsiRegistrationDelete { product_code, .. } => Subject::One(product_code),
            K::Native { api, .. } => Subject::One(api),
            K::ExternalProgram { command, .. } => Subject::One(command),
        }
    }

    /// The Fluent ID of what the change does (`change-*`), for the Action column.
    #[must_use]
    pub fn action_key(&self) -> &'static str {
        ACTION_KEYS[self.action_index()]
    }

    /// Where [`Self::action_key`] is in [`ACTION_KEYS`]: a table index for per-action counts.
    #[must_use]
    pub const fn action_index(&self) -> usize {
        match self {
            Self::FileQuarantine { .. } => 0,
            Self::FileDelete { .. } => 1,
            Self::PendingQuarantine { .. } => 2,
            Self::RegSet { .. } => 3,
            Self::RegDelete { .. } => 4,
            Self::ServiceStart { .. } => 5,
            Self::ServiceDelete { .. } => 6,
            Self::TaskState { .. } => 7,
            Self::TaskDelete { .. } => 8,
            Self::StartupEntry { .. } => 9,
            Self::FirewallRuleDelete { .. } => 10,
            Self::FeatureState { enable: true, .. } => 11,
            Self::FeatureState { enable: false, .. } => 12,
            Self::AppxRemove { .. } => 13,
            Self::PackageAdd { .. } => 14,
            Self::PackageRemove { .. } => 15,
            Self::DriverAdd { .. } => 16,
            Self::DriverRemove { .. } => 17,
            Self::MsiRegistrationDelete { .. } => 18,
            Self::Native { .. } => 19,
            Self::ExternalProgram { .. } => 20,
            Self::FileRestore { .. } => 21,
        }
    }

    /// (bytes, unique bytes) this change frees; zero for non-file changes.
    #[must_use]
    pub fn freed(&self) -> (Bytes, Bytes) {
        match self {
            Self::FileQuarantine {
                bytes,
                unique_bytes,
                ..
            }
            | Self::FileDelete {
                bytes,
                unique_bytes,
                ..
            } => (*bytes, *unique_bytes),
            _ => (Bytes::ZERO, Bytes::ZERO),
        }
    }

    /// Converts every string with `f`, keeping everything else.
    ///
    /// # Errors
    /// The first error returned by `f`.
    pub fn try_map<T, E>(self, f: &mut impl FnMut(S) -> Result<T, E>) -> Result<ChangeKind<T>, E> {
        use ChangeKind as K;
        Ok(match self {
            K::FileQuarantine {
                path,
                bytes,
                unique_bytes,
            } => K::FileQuarantine {
                path: f(path)?,
                bytes,
                unique_bytes,
            },
            K::FileDelete {
                path,
                bytes,
                unique_bytes,
            } => K::FileDelete {
                path: f(path)?,
                bytes,
                unique_bytes,
            },
            K::PendingQuarantine { path, dest } => K::PendingQuarantine {
                path: f(path)?,
                dest: f(dest)?,
            },
            K::RegSet { key, value, new } => K::RegSet {
                key: f(key)?,
                value: f(value)?,
                new: new.try_map(f)?,
            },
            K::RegDelete { key, value } => K::RegDelete {
                key: f(key)?,
                value: value.map(&mut *f).transpose()?,
            },
            K::ServiceStart { name, new } => K::ServiceStart {
                name: f(name)?,
                new,
            },
            K::ServiceDelete {
                name,
                captured_config,
            } => K::ServiceDelete {
                name: f(name)?,
                captured_config: f(captured_config)?,
            },
            K::TaskState { path, enabled } => K::TaskState {
                path: f(path)?,
                enabled,
            },
            K::TaskDelete { path, xml } => K::TaskDelete {
                path: f(path)?,
                xml: f(xml)?,
            },
            K::StartupEntry { id, enabled } => K::StartupEntry {
                id: f(id)?,
                enabled,
            },
            K::FirewallRuleDelete { rule } => K::FirewallRuleDelete { rule: f(rule)? },
            K::FeatureState {
                name,
                enable,
                source,
            } => K::FeatureState {
                name: f(name)?,
                enable,
                source: source.map(&mut *f).transpose()?,
            },
            K::AppxRemove { full_name, scope } => K::AppxRemove {
                full_name: f(full_name)?,
                scope,
            },
            K::PackageAdd { path } => K::PackageAdd { path: f(path)? },
            K::PackageRemove { identity } => K::PackageRemove {
                identity: f(identity)?,
            },
            K::DriverAdd { inf } => K::DriverAdd { inf: f(inf)? },
            K::DriverRemove { published } => K::DriverRemove {
                published: f(published)?,
            },
            K::MsiRegistrationDelete { product_code, keys } => K::MsiRegistrationDelete {
                product_code: f(product_code)?,
                keys: f(keys)?,
            },
            K::Native { api, args } => K::Native {
                api: f(api)?,
                args: f(args)?,
            },
            K::ExternalProgram { command, kind } => K::ExternalProgram {
                command: f(command)?,
                kind,
            },
            K::FileRestore { quarantined, path } => K::FileRestore {
                quarantined: f(quarantined)?,
                path: f(path)?,
            },
        })
    }
}

impl<S> RegData<S> {
    fn try_map<T, E>(self, f: &mut impl FnMut(S) -> Result<T, E>) -> Result<RegData<T>, E> {
        Ok(match self {
            Self::Sz(s) => RegData::Sz(f(s)?),
            Self::ExpandSz(s) => RegData::ExpandSz(f(s)?),
            Self::MultiSz(s) => RegData::MultiSz(f(s)?),
            Self::Dword(v) => RegData::Dword(v),
            Self::Qword(v) => RegData::Qword(v),
            Self::Binary(s) => RegData::Binary(f(s)?),
        })
    }
}

impl<S> Reversibility<S> {
    fn try_map<T, E>(self, f: &mut impl FnMut(S) -> Result<T, E>) -> Result<Reversibility<T>, E> {
        Ok(match self {
            Self::Reversible => Reversibility::Reversible,
            Self::ReversibleUntil { until } => Reversibility::ReversibleUntil { until },
            Self::ReversibleVia { inverse } => Reversibility::ReversibleVia {
                inverse: Box::new((*inverse).try_map(f)?),
            },
            Self::Irreversible { reason } => Reversibility::Irreversible { reason: f(reason)? },
        })
    }
}

impl<S> Change<S> {
    /// Converts every string with `f`.
    ///
    /// # Errors
    /// The first error returned by `f`.
    pub fn try_map<T, E>(self, f: &mut impl FnMut(S) -> Result<T, E>) -> Result<Change<T>, E> {
        Ok(Change {
            kind: self.kind.try_map(f)?,
            reversibility: self.reversibility.try_map(f)?,
            reboot_required: self.reboot_required,
        })
    }
}

/// The object a change acts on ([`ChangeKind::subject`]): one string, or a registry key and the
/// value under it, shown as `key\value`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Subject<'a, S> {
    One(&'a S),
    KeyValue(&'a S, &'a S),
}

/// A run of consecutive changes that the operation names as one unit: a Clean rule, a program's
/// leftovers in one folder (TD-0009 A6.5). Metadata only: not journaled, never needed to apply,
/// and optional in `plan.v1`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanGroup<S> {
    /// A Fluent ID, the module's (`clean-rule-temp-files`).
    pub title_key: S,
    /// Untrusted text shown after the title (a program's name), if any.
    pub subject: Option<S>,
    pub start: u32,
    pub len: u32,
}

impl<S> PlanGroup<S> {
    /// The changes it covers, as indices.
    #[must_use]
    pub fn range(&self) -> std::ops::Range<usize> {
        let start = self.start as usize;
        start..start + self.len as usize
    }

    fn try_map<T, E>(self, f: &mut impl FnMut(S) -> Result<T, E>) -> Result<PlanGroup<T>, E> {
        Ok(PlanGroup {
            title_key: f(self.title_key)?,
            subject: self.subject.map(&mut *f).transpose()?,
            start: self.start,
            len: self.len,
        })
    }
}

/// The confirmation a plan needs before it applies (doc 05 §2.7, TD-0001 §4, TD-0013 §4.2,
/// TD-0009 A6.5). Ordered: a stronger one satisfies a weaker one, so typing the count always
/// satisfies a hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Confirmation {
    /// Every change can be undone: Apply.
    Click,
    /// A permanent change among at most [`TYPED_ABOVE`] changes: hold to apply, or type the count.
    Hold,
    /// A permanent change among more than [`TYPED_ABOVE`], or any boot or partition change: type
    /// the count.
    TypedCount,
}

/// Above this many changes, a plan with a permanent change needs the typed count.
pub const TYPED_ABOVE: u64 = 50;

/// The confirmation a plan with summary `s` needs (TD-0009 A6.5).
#[must_use]
pub const fn required_confirmation(s: &PlanSummary, touches_boot: bool) -> Confirmation {
    match (touches_boot, s.irreversible, s.changes) {
        (true, _, _) => Confirmation::TypedCount,
        (false, 0, _) => Confirmation::Click,
        (false, _, n) if n > TYPED_ABOVE => Confirmation::TypedCount,
        _ => Confirmation::Hold,
    }
}

/// Totals shown in the Preview drawer header, computed once when the plan is built.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanSummary {
    pub changes: u64,
    pub bytes: Bytes,
    /// Hard-link aware: bytes actually freed.
    pub unique_bytes: Bytes,
    pub irreversible: u64,
    pub reboot_required: bool,
    /// Earliest `ReversibleUntil` deadline, if any.
    pub earliest_deadline: Option<UnixMillis>,
}

impl PlanSummary {
    fn add<S>(&mut self, c: &Change<S>) {
        let (bytes, unique) = c.kind.freed();
        self.changes += 1;
        self.bytes = self.bytes.saturating_add(bytes);
        self.unique_bytes = self.unique_bytes.saturating_add(unique);
        self.reboot_required |= c.reboot_required;
        match &c.reversibility {
            Reversibility::Irreversible { .. } => self.irreversible += 1,
            Reversibility::ReversibleUntil { until } => {
                self.earliest_deadline =
                    Some(self.earliest_deadline.map_or(*until, |d| d.min(*until)));
            }
            Reversibility::Reversible | Reversibility::ReversibleVia { .. } => {}
        }
    }
}

/// Every [`ChangeKind::action_key`], in [`ChangeKind::action_index`] order.
pub const ACTION_KEYS: [&str; ACTIONS] = [
    "change-file_quarantine",
    "change-file_delete",
    "change-pending_quarantine",
    "change-reg_set",
    "change-reg_delete",
    "change-service_start",
    "change-service_delete",
    "change-task_state",
    "change-task_delete",
    "change-startup_entry",
    "change-firewall_rule_delete",
    "change-feature_enable",
    "change-feature_disable",
    "change-appx_remove",
    "change-package_add",
    "change-package_remove",
    "change-driver_add",
    "change-driver_remove",
    "change-msi_registration_delete",
    "change-native",
    "change-external_program",
    "change-file_restore",
];

/// How many distinct actions there are ([`ACTION_KEYS`]).
pub const ACTIONS: usize = 22;

/// An inert, previewable list of changes against one target.
#[derive(Debug, Clone)]
pub struct Plan {
    pub target: TargetId,
    pub os_build: OsBuild,
    pub op: OpDescriptor,
    strings: Interner,
    changes: Vec<Change<Atom>>,
    groups: Vec<PlanGroup<Atom>>,
    summary: PlanSummary,
    touches_boot: bool,
}

impl Plan {
    #[must_use]
    pub fn changes(&self) -> &[Change<Atom>] {
        &self.changes
    }

    #[must_use]
    pub fn strings(&self) -> &Interner {
        &self.strings
    }

    #[must_use]
    pub fn summary(&self) -> PlanSummary {
        self.summary
    }

    /// The groups the operation named: ascending, disjoint and non-empty. Changes outside every
    /// group are grouped by what they do (TD-0009 A6.5).
    #[must_use]
    pub fn groups(&self) -> &[PlanGroup<Atom>] {
        &self.groups
    }

    /// Whether any change touches the boot configuration or the partition layout.
    #[must_use]
    pub fn touches_boot(&self) -> bool {
        self.touches_boot
    }

    /// The confirmation this plan needs before it applies (TD-0009 A6.5).
    #[must_use]
    pub fn required_confirmation(&self) -> Confirmation {
        required_confirmation(&self.summary, self.touches_boot)
    }

    /// The JSON/export form, with every string resolved (lossy for invalid UTF-8).
    ///
    /// # Errors
    /// [`Error::UnknownAtom`] only if the plan is internally inconsistent.
    pub fn to_doc(&self) -> Result<PlanDoc, Error> {
        let mut resolve = |a: Atom| {
            self.strings
                .resolve_lossy(a)
                .map(std::borrow::Cow::into_owned)
        };
        let changes = self
            .changes
            .iter()
            .map(|c| c.clone().try_map(&mut resolve))
            .collect::<Result<_, _>>()?;
        let groups = self
            .groups
            .iter()
            .map(|g| g.clone().try_map(&mut resolve))
            .collect::<Result<_, _>>()?;
        Ok(PlanDoc {
            schema: PLAN_SCHEMA.to_owned(),
            target: self.target,
            os_build: self.os_build,
            op: self.op.clone(),
            changes,
            groups,
            summary: self.summary,
        })
    }

    /// Rebuilds a plan from its document. The summary is recomputed, never trusted.
    ///
    /// # Errors
    /// [`Error::Parse`] for an unknown schema, or groups that overlap, go backwards, are empty
    /// or pass the last change; otherwise as [`PlanBuilder::push`].
    pub fn from_doc(doc: PlanDoc) -> Result<Self, Error> {
        if doc.schema != PLAN_SCHEMA {
            return Err(Error::Parse {
                what: "plan schema",
                value: doc.schema,
            });
        }
        check_groups(&doc.groups, doc.changes.len())?;
        let mut b = PlanBuilder::new(doc.target, doc.os_build, doc.op);
        for c in doc.changes {
            let c = c.try_map(&mut |s: String| b.strings.intern_str(&s))?;
            b.push(c)?;
        }
        b.groups = doc
            .groups
            .into_iter()
            .map(|g| g.try_map(&mut |s: String| b.strings.intern_str(&s)))
            .collect::<Result<_, _>>()?;
        Ok(b.finish())
    }
}

/// Serialized plan (`plan.v1`); the JSON schema is pinned in TD-0002.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanDoc {
    pub schema: String,
    pub target: TargetId,
    pub os_build: OsBuild,
    pub op: OpDescriptor,
    pub changes: Vec<Change<String>>,
    /// Optional, and left out when empty, so a plan without groups serializes as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<PlanGroup<String>>,
    pub summary: PlanSummary,
}

/// Groups must be ascending, disjoint, non-empty and within `changes`.
fn check_groups<S>(groups: &[PlanGroup<S>], changes: usize) -> Result<(), Error> {
    let mut next = 0u64;
    for g in groups {
        let (start, len) = (u64::from(g.start), u64::from(g.len));
        if len == 0 || start < next || start + len > changes as u64 {
            return Err(Error::Parse {
                what: "plan groups",
                value: format!("{}+{}", g.start, g.len),
            });
        }
        next = start + len;
    }
    Ok(())
}

/// Builds a [`Plan`], enforcing the per-change invariants as changes are added.
#[derive(Debug)]
pub struct PlanBuilder {
    target: TargetId,
    os_build: OsBuild,
    op: OpDescriptor,
    strings: Interner,
    changes: Vec<Change<Atom>>,
    groups: Vec<PlanGroup<Atom>>,
    /// The group being filled, from `begin_group` until the next one or `end_group`.
    open: Option<PlanGroup<Atom>>,
    summary: PlanSummary,
    touches_boot: bool,
}

impl PlanBuilder {
    #[must_use]
    pub fn new(target: TargetId, os_build: OsBuild, op: OpDescriptor) -> Self {
        Self {
            target,
            os_build,
            op,
            strings: Interner::new(),
            changes: Vec::new(),
            groups: Vec::new(),
            open: None,
            summary: PlanSummary::default(),
            touches_boot: false,
        }
    }

    /// Pre-sizes for `n` changes.
    pub fn reserve(&mut self, n: usize) {
        self.changes.reserve(n);
    }

    /// Interns a string for use in this plan's changes.
    ///
    /// # Errors
    /// [`Error::ArenaFull`].
    pub fn atom(&mut self, s: &str) -> Result<Atom, Error> {
        self.strings.intern_str(s)
    }

    /// Interns raw bytes (WTF-8 paths, binary registry data).
    ///
    /// # Errors
    /// [`Error::ArenaFull`].
    pub fn atom_bytes(&mut self, s: &[u8]) -> Result<Atom, Error> {
        self.strings.intern(s)
    }

    /// Adds a change.
    ///
    /// # Errors
    /// [`Error::MustBeIrreversible`] for a `FileDelete`/`ExternalProgram` change that isn't
    /// marked irreversible; [`Error::UnknownAtom`] for an atom from another plan.
    pub fn push(&mut self, change: Change<Atom>) -> Result<(), Error> {
        let index = self.changes.len();
        if change.kind.is_always_irreversible()
            && !matches!(change.reversibility, Reversibility::Irreversible { .. })
        {
            return Err(Error::MustBeIrreversible {
                index,
                kind: change.kind.name(),
            });
        }
        // Validate atoms now so `to_doc` can't fail on a built plan.
        change.clone().try_map(&mut |a: Atom| {
            self.strings
                .get(a)
                .map(|_| ())
                .ok_or(Error::UnknownAtom(a.raw()))
        })?;
        self.summary.add(&change);
        self.touches_boot |= change.kind.touches_boot();
        self.changes.push(change);
        Ok(())
    }

    /// Changes pushed from now on belong to a new group titled `title_key` (a Fluent ID), with
    /// `subject` after it, until the next `begin_group` or [`end_group`](Self::end_group). A group
    /// left empty is dropped.
    ///
    /// # Errors
    /// [`Error::UnknownAtom`] for an atom from another plan.
    pub fn begin_group(&mut self, title_key: Atom, subject: Option<Atom>) -> Result<(), Error> {
        for a in std::iter::once(title_key).chain(subject) {
            self.strings.get(a).ok_or(Error::UnknownAtom(a.raw()))?;
        }
        self.end_group();
        self.open = Some(PlanGroup {
            title_key,
            subject,
            start: self.index(),
            len: 0,
        });
        Ok(())
    }

    /// Changes pushed from now on belong to no group.
    pub fn end_group(&mut self) {
        if let Some(mut g) = self.open.take() {
            g.len = self.index() - g.start;
            if g.len > 0 {
                self.groups.push(g);
            }
        }
    }

    /// The next change's index. A plan holds fewer than `u32::MAX` changes: the arena and memory
    /// give out long before (TD-0001 §7.3).
    fn index(&self) -> u32 {
        u32::try_from(self.changes.len()).unwrap_or(u32::MAX)
    }

    #[must_use]
    pub fn finish(mut self) -> Plan {
        self.end_group();
        Plan {
            target: self.target,
            os_build: self.os_build,
            op: self.op,
            strings: self.strings,
            changes: self.changes,
            groups: self.groups,
            summary: self.summary,
            touches_boot: self.touches_boot,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn op() -> OpDescriptor {
        OpDescriptor {
            id: "clean.temp-files".into(),
            title_key: "op-clean-temp".into(),
            category: "clean".into(),
            cancellable: true,
        }
    }

    fn builder() -> PlanBuilder {
        let build = OsBuild {
            major: 10,
            minor: 0,
            build: 26100,
            revision: 1,
        };
        PlanBuilder::new(TargetId([7; 16]), build, op())
    }

    #[test]
    fn change_kind_stays_small() {
        // Row storage instead of TD-0001's columnar layout relies on this (§7.3 budget).
        assert!(
            size_of::<ChangeKind<Atom>>() <= 32,
            "{}",
            size_of::<ChangeKind<Atom>>()
        );
    }

    #[test]
    fn summary_totals_and_deadline() {
        let mut b = builder();
        let a = b.atom(r"C:\Windows\Temp\a.tmp").unwrap();
        let reason = b.atom("rev-file-delete").unwrap();
        b.push(Change {
            kind: ChangeKind::FileQuarantine {
                path: a,
                bytes: Bytes(100),
                unique_bytes: Bytes(60),
            },
            reversibility: Reversibility::ReversibleUntil {
                until: UnixMillis(50),
            },
            reboot_required: false,
        })
        .unwrap();
        b.push(Change {
            kind: ChangeKind::FileDelete {
                path: a,
                bytes: Bytes(10),
                unique_bytes: Bytes(10),
            },
            reversibility: Reversibility::Irreversible { reason },
            reboot_required: true,
        })
        .unwrap();
        let s = b.finish().summary();
        assert_eq!(s.changes, 2);
        assert_eq!(s.bytes, Bytes(110));
        assert_eq!(s.unique_bytes, Bytes(70));
        assert_eq!(s.irreversible, 1);
        assert!(s.reboot_required);
        assert_eq!(s.earliest_deadline, Some(UnixMillis(50)));
    }

    #[test]
    fn always_irreversible_kinds_are_enforced() {
        let mut b = builder();
        let cmd = b.atom("unins000.exe /SILENT").unwrap();
        let err = b
            .push(Change {
                kind: ChangeKind::ExternalProgram {
                    command: cmd,
                    kind: ExternalKind::Uninstaller,
                },
                reversibility: Reversibility::Reversible,
                reboot_required: false,
            })
            .unwrap_err();
        assert!(matches!(
            err,
            Error::MustBeIrreversible {
                index: 0,
                kind: "external_program"
            }
        ));
    }

    #[test]
    fn foreign_atoms_are_rejected() {
        let mut other = Interner::new();
        for i in 0..10 {
            other.intern_str(&i.to_string()).unwrap();
        }
        let foreign = other.intern_str("9").unwrap();
        let mut b = builder();
        let err = b
            .push(Change {
                kind: ChangeKind::PackageRemove { identity: foreign },
                reversibility: Reversibility::Reversible,
                reboot_required: false,
            })
            .unwrap_err();
        assert!(matches!(err, Error::UnknownAtom(9)));
    }

    #[test]
    fn json_round_trip_preserves_the_plan() {
        let mut b = builder();
        let key = b.atom(r"HKLM\SOFTWARE\Example").unwrap();
        let value = b.atom("Enabled").unwrap();
        let feature = b.atom("SMB1Protocol").unwrap();
        b.push(Change {
            kind: ChangeKind::RegSet {
                key,
                value,
                new: RegData::Dword(0),
            },
            reversibility: Reversibility::Reversible,
            reboot_required: false,
        })
        .unwrap();
        b.push(Change {
            kind: ChangeKind::FeatureState {
                name: feature,
                enable: false,
                source: None,
            },
            reversibility: Reversibility::ReversibleVia {
                inverse: Box::new(ChangeKind::FeatureState {
                    name: feature,
                    enable: true,
                    source: None,
                }),
            },
            reboot_required: true,
        })
        .unwrap();
        let plan = b.finish();

        let doc = plan.to_doc().unwrap();
        let json = serde_json::to_string(&doc).unwrap();
        assert!(json.contains(r#""reg_set":{"#));
        assert!(json.contains(r#""new":{"dword":0}"#));
        let back: PlanDoc = serde_json::from_str(&json).unwrap();
        assert_eq!(back, doc);
        let rebuilt = Plan::from_doc(back).unwrap();
        assert_eq!(rebuilt.summary(), plan.summary());
        assert_eq!(rebuilt.to_doc().unwrap(), doc);
    }

    #[test]
    fn unknown_schema_is_rejected() {
        let mut doc = builder().finish().to_doc().unwrap();
        doc.schema = "plan.v99".into();
        assert!(Plan::from_doc(doc).is_err());
    }
}
