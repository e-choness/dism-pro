//! The command registry (TD-0009 A5.5, §5.1): every command the palette lists and the
//! accelerators run, with its availability as data, so the table is `static` and testable.
//!
//! A command is [available](available) when its [`When`] holds for the app as it is. The palette
//! lists the available commands that are [`Command::palette`], then "Go to" each page, then
//! "Switch to" each target ([`entry_refs`]). An accelerator runs its command only while it's
//! available ([`for_accel`]); a key that matches none goes on to the system.

use crate::{
    app::{App, Route},
    engine::TargetKey,
};

/// A command's stable id: what the recent list saves (`prefs::UiState::recent`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CommandId(pub &'static str);

/// The key of an [`Accel`], apart from its modifiers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccelKey {
    /// A letter, as its upper-case ASCII byte (`b'K'`), which is also its virtual-key code.
    Letter(u8),
    Left,
    Right,
    F5,
}

/// A key and its modifiers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "one flag per modifier key, as Windows reports them"
)]
pub struct Accel {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub key: AccelKey,
}

impl Accel {
    const fn ctrl(key: AccelKey) -> Self {
        Self {
            ctrl: true,
            alt: false,
            shift: false,
            key,
        }
    }

    const fn alt(key: AccelKey) -> Self {
        Self {
            ctrl: false,
            alt: true,
            shift: false,
            key,
        }
    }

    const fn bare(key: AccelKey) -> Self {
        Self {
            ctrl: false,
            alt: false,
            shift: false,
            key,
        }
    }
}

/// When a command is available.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    Always,
    /// A target is active.
    HasTarget,
    /// Back has somewhere to go.
    CanGoBack,
    /// Forward has somewhere to go.
    CanGoForward,
}

/// One command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Command {
    pub id: CommandId,
    /// Its name, a Fluent ID.
    pub label: &'static str,
    /// Other words the palette matches it by, a Fluent ID.
    pub keywords: &'static str,
    pub accel: Option<Accel>,
    /// A danger command opens the drawer or a confirmation and never applies (§5.2). None in 3.2.
    pub danger: bool,
    pub when: When,
    /// Whether the palette lists it: opening the palette from the palette is no command.
    pub palette: bool,
}

/// Opens the command palette (Ctrl+K), in a text field too.
pub const PALETTE: CommandId = CommandId("palette.open");
/// Back through the routes visited (Alt+Left, the mouse's back button).
pub const BACK: CommandId = CommandId("nav.back");
/// Forward again (Alt+Right, the mouse's forward button).
pub const FORWARD: CommandId = CommandId("nav.forward");
/// Refreshes the page (F5): in 3.2, lists the targets again.
pub const REFRESH: CommandId = CommandId("page.refresh");
/// Docks the rail collapsed or full (`[≡]`).
pub const RAIL: CommandId = CommandId("rail.toggle");
/// Opens the target switcher.
pub const SWITCH_TARGET: CommandId = CommandId("target.switch");
/// Choose a folder… to look in for Windows.
pub const CHOOSE_FOLDER: CommandId = CommandId("target.choose-folder");

/// Every command, in the palette's order for an empty query after the recent ones.
pub static REGISTRY: &[Command] = &[
    Command {
        id: PALETTE,
        label: "shell-cmd-palette",
        keywords: "shell-cmd-palette-keywords",
        accel: Some(Accel::ctrl(AccelKey::Letter(b'K'))),
        danger: false,
        when: When::Always,
        palette: false,
    },
    Command {
        id: SWITCH_TARGET,
        label: "shell-cmd-switch-target",
        keywords: "shell-cmd-switch-target-keywords",
        accel: None,
        danger: false,
        when: When::Always,
        palette: true,
    },
    Command {
        id: CHOOSE_FOLDER,
        label: "shell-cmd-choose-folder",
        keywords: "shell-cmd-choose-folder-keywords",
        accel: None,
        danger: false,
        when: When::Always,
        palette: true,
    },
    Command {
        id: REFRESH,
        label: "shell-cmd-refresh",
        keywords: "shell-cmd-refresh-keywords",
        accel: Some(Accel::bare(AccelKey::F5)),
        danger: false,
        when: When::Always,
        palette: true,
    },
    Command {
        id: BACK,
        label: "shell-cmd-back",
        keywords: "shell-cmd-back-keywords",
        accel: Some(Accel::alt(AccelKey::Left)),
        danger: false,
        when: When::CanGoBack,
        palette: true,
    },
    Command {
        id: FORWARD,
        label: "shell-cmd-forward",
        keywords: "shell-cmd-forward-keywords",
        accel: Some(Accel::alt(AccelKey::Right)),
        danger: false,
        when: When::CanGoForward,
        palette: true,
    },
    Command {
        id: RAIL,
        label: "shell-cmd-rail",
        keywords: "shell-cmd-rail-keywords",
        accel: None,
        danger: false,
        when: When::Always,
        palette: true,
    },
];

/// The command with id `id`, if this build has it.
#[must_use]
pub fn get(id: &str) -> Option<&'static Command> {
    REGISTRY.iter().find(|c| c.id.0 == id)
}

/// Whether `when` holds for `app`.
#[must_use]
pub fn holds(when: When, app: &App) -> bool {
    match when {
        When::Always => true,
        When::HasTarget => app.targets.active.is_some(),
        When::CanGoBack => app.nav.can_go_back(),
        When::CanGoForward => app.nav.can_go_forward(),
    }
}

/// The commands available now, in registry order (§5.1).
pub fn available(app: &App) -> impl Iterator<Item = &'static Command> + '_ {
    REGISTRY.iter().filter(|c| holds(c.when, app))
}

/// The available command `accel` runs, if any.
#[must_use]
pub fn for_accel(app: &App, accel: Accel) -> Option<CommandId> {
    available(app)
        .find(|c| c.accel == Some(accel))
        .map(|c| c.id)
}

/// What a palette entry does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryRef {
    Command(CommandId),
    /// "Go to { $page }".
    Page(Route),
    /// "Switch to { $target }".
    Target(TargetKey),
}

/// The pages "Go to" lists, in the rail's order, then Settings.
pub const PAGES: [Route; 3] = [Route::Overview, Route::Activity, Route::Settings];

/// The palette's entries for `app` into `out`: the available commands it lists, then each page
/// but the current one, then each target but the active one. At most a few dozen in 3.2; U10
/// allows 1,000.
pub fn entry_refs(app: &App, out: &mut Vec<EntryRef>) {
    out.clear();
    out.extend(
        available(app)
            .filter(|c| c.palette)
            .map(|c| EntryRef::Command(c.id)),
    );
    out.extend(
        PAGES
            .iter()
            .filter(|&&r| r != app.route)
            .map(|&r| EntryRef::Page(r)),
    );
    out.extend(
        app.targets
            .rows
            .iter()
            .filter(|row| app.targets.active != Some(row.key))
            .map(|row| EntryRef::Target(row.key)),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{app::Msg, prefs::UiState};

    #[test]
    fn ids_are_unique_and_known_to_the_recent_list() {
        for (i, c) in REGISTRY.iter().enumerate() {
            assert!(
                REGISTRY[..i]
                    .iter()
                    .all(|o| o.id != c.id && o.accel.is_none_or(|a| Some(a) != c.accel)),
                "{:?} is listed once, its accelerator too",
                c.id
            );
            assert_eq!(get(c.id.0), Some(c));
            assert!(c.id.0.len() <= crate::prefs::MAX_ID);
        }
        assert_eq!(get("no.such"), None);
    }

    #[test]
    fn back_and_forward_come_and_go_with_the_history() {
        let mut app = App::new(UiState::default(), false);
        let back = Accel::alt(AccelKey::Left);
        let forward = Accel::alt(AccelKey::Right);
        assert_eq!(for_accel(&app, back), None, "nowhere to go back to");
        assert_eq!(
            for_accel(&app, Accel::ctrl(AccelKey::Letter(b'K'))),
            Some(PALETTE)
        );
        app.update(Msg::Navigate(Route::Activity), &mut Vec::new());
        assert_eq!(for_accel(&app, back), Some(BACK));
        assert_eq!(for_accel(&app, forward), None);
        app.update(Msg::Back, &mut Vec::new());
        assert_eq!(for_accel(&app, forward), Some(FORWARD));
        let mut refs = Vec::new();
        entry_refs(&app, &mut refs);
        assert!(refs.contains(&EntryRef::Command(FORWARD)));
        assert!(!refs.contains(&EntryRef::Command(BACK)));
        assert!(
            !refs.contains(&EntryRef::Command(PALETTE)),
            "not from the palette"
        );
        assert!(
            !refs.contains(&EntryRef::Page(Route::Overview)),
            "the current page"
        );
        assert!(refs.contains(&EntryRef::Page(Route::Settings)));
    }
}
