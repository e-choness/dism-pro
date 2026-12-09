//! The UI state file (TD-0009 §5.4, A5.5): where the window was, the theme, glass, the rail, table
//! layouts and recent commands. Encoding only; `dismpro::state` reads and writes the file
//! (`ProgramData\DismPro\ui\state.v1`, admin-only, a bounded read).
//!
//! The bytes are `b"DPUI"`, a little-endian `u16` version (1), then postcard. Anything else (a
//! wrong magic, a newer version, a decode error, trailing bytes) reads as the defaults, and the
//! next save rewrites it. Caps keep a crafted file small: 20 recent commands, 32 table layouts, 64
//! columns per layout, ids of at most 64 bytes. The file holds no paths, targets or data.

use serde::{Deserialize, Serialize};

/// The file's first bytes.
pub const MAGIC: [u8; 4] = *b"DPUI";
/// The format this build writes and reads.
pub const VERSION: u16 = 1;
/// The most bytes the file may have; the read is bounded to it.
pub const MAX_BYTES: usize = 64 * 1024;
/// The most recent commands kept.
pub const MAX_RECENT: usize = 20;
/// The most table layouts kept.
pub const MAX_TABLES: usize = 32;
/// The most columns one layout keeps.
pub const MAX_COLUMNS: usize = 64;
/// The longest id (command or table) kept, in bytes.
pub const MAX_ID: usize = 64;

/// The user's theme.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemePref {
    /// Follow Windows.
    #[default]
    System,
    Light,
    Dark,
}

/// The user's glass setting (Settings › Appearance). `--materials` overrides it for a run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Glass {
    /// Glass where the machine and Windows' settings allow it.
    #[default]
    Auto,
    /// Always solid.
    Off,
}

/// The window's last normal-state rectangle in screen coordinates, physical pixels, at `dpi`;
/// never `rcNormalPosition`, which is in workspace coordinates (A5.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Placement {
    /// Left, top, right, bottom.
    pub normal: [i32; 4],
    pub maximized: bool,
    pub dpi: u16,
}

impl Placement {
    /// Width and height, if the rectangle isn't empty or inverted.
    #[must_use]
    pub fn size(&self) -> Option<(i32, i32)> {
        let [left, top, right, bottom] = self.normal;
        let (width, height) = (right.checked_sub(left)?, bottom.checked_sub(top)?);
        (width > 0 && height > 0).then_some((width, height))
    }
}

/// A table's columns as the user left them (§13): widths in epx, hidden ones, the sort.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableLayout {
    pub table: String,
    pub widths: Vec<(String, u16)>,
    pub hidden: Vec<String>,
    /// The sort column and whether it's descending.
    pub sort: Option<(String, bool)>,
}

/// Everything the file holds.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiState {
    pub placement: Option<Placement>,
    pub theme: ThemePref,
    pub glass: Glass,
    /// `None`: by the window's width.
    pub rail_collapsed: Option<bool>,
    pub tables: Vec<TableLayout>,
    /// Newest first.
    pub recent: Vec<String>,
}

impl UiState {
    /// The file's bytes.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut capped = self.clone();
        capped.cap(|_| true);
        let mut out = Vec::with_capacity(256);
        out.extend_from_slice(&MAGIC);
        out.extend_from_slice(&VERSION.to_le_bytes());
        // A plain struct of owned data always serializes; an empty payload reads as defaults.
        out.extend(postcard::to_allocvec(&capped).unwrap_or_default());
        out
    }

    /// Reads the file's bytes. Anything that isn't this version's file reads as the defaults.
    /// `known` says which recent command ids this build has: the others are dropped.
    #[must_use]
    pub fn decode(bytes: &[u8], known: impl Fn(&str) -> bool) -> Self {
        Self::try_decode(bytes)
            .map(|mut state| {
                state.cap(&known);
                state
            })
            .unwrap_or_default()
    }

    fn try_decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() > MAX_BYTES {
            return None;
        }
        let rest = bytes.strip_prefix(&MAGIC)?;
        let (version, payload) = rest.split_first_chunk::<2>()?;
        if u16::from_le_bytes(*version) != VERSION {
            return None;
        }
        let (state, trailing) = postcard::take_from_bytes::<Self>(payload).ok()?;
        trailing.is_empty().then_some(state)
    }

    /// Applies the caps, and drops recent commands `known` doesn't have, duplicates and
    /// overlong ids. A placement with an empty rectangle is dropped.
    fn cap(&mut self, known: impl Fn(&str) -> bool) {
        let mut seen = Vec::with_capacity(MAX_RECENT);
        self.recent.retain(|id| {
            let keep = id.len() <= MAX_ID && known(id) && !seen.contains(id);
            if keep {
                seen.push(id.clone());
            }
            keep
        });
        self.recent.truncate(MAX_RECENT);
        self.tables.retain(|t| t.table.len() <= MAX_ID);
        self.tables.truncate(MAX_TABLES);
        for t in &mut self.tables {
            t.widths.retain(|(id, _)| id.len() <= MAX_ID);
            t.widths.truncate(MAX_COLUMNS);
            t.hidden.retain(|id| id.len() <= MAX_ID);
            t.hidden.truncate(MAX_COLUMNS);
            if t.sort.as_ref().is_some_and(|(id, _)| id.len() > MAX_ID) {
                t.sort = None;
            }
        }
        if self.placement.is_some_and(|p| p.size().is_none()) {
            self.placement = None;
        }
    }

    /// Puts `id` first among the recent commands, keeping at most [`MAX_RECENT`].
    pub fn used(&mut self, id: &str) {
        self.recent.retain(|r| r != id);
        self.recent.insert(0, id.to_owned());
        self.recent.truncate(MAX_RECENT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(_: &str) -> bool {
        true
    }

    /// The file's bytes for `state` as it is, without [`UiState::encode`]'s caps.
    fn raw(state: &UiState) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend(postcard::to_allocvec(state).unwrap());
        out
    }

    fn sample() -> UiState {
        UiState {
            placement: Some(Placement {
                normal: [100, 80, 1380, 880],
                maximized: true,
                dpi: 144,
            }),
            theme: ThemePref::Dark,
            glass: Glass::Off,
            rail_collapsed: Some(true),
            tables: vec![TableLayout {
                table: "apps".into(),
                widths: vec![("name".into(), 240)],
                hidden: vec!["publisher".into()],
                sort: Some(("size".into(), true)),
            }],
            recent: vec!["nav.activity".into(), "settings.open".into()],
        }
    }

    #[test]
    fn round_trips() {
        let state = sample();
        let bytes = state.encode();
        assert!(bytes.starts_with(b"DPUI\x01\x00"));
        assert_eq!(UiState::decode(&bytes, all), state);
    }

    #[test]
    fn another_magic_version_or_trailing_bytes_read_as_defaults() {
        let bytes = sample().encode();
        let mut wrong = bytes.clone();
        wrong[0] = b'X';
        assert_eq!(UiState::decode(&wrong, all), UiState::default());
        let mut newer = bytes.clone();
        newer[4] = 2;
        assert_eq!(UiState::decode(&newer, all), UiState::default());
        let mut longer = bytes.clone();
        longer.push(0);
        assert_eq!(UiState::decode(&longer, all), UiState::default());
        assert_eq!(UiState::decode(&bytes[..3], all), UiState::default());
        assert_eq!(UiState::decode(&[], all), UiState::default());
    }

    #[test]
    fn unknown_and_surplus_commands_are_dropped() {
        let mut state = UiState::default();
        for n in 0..30 {
            state.recent.push(format!("cmd.{n}"));
        }
        state.recent.push("cmd.1".into());
        state.recent.insert(0, "gone.command".into());
        // A file another build (or anyone) wrote: uncapped.
        let read = UiState::decode(&raw(&state), |id| id.starts_with("cmd."));
        assert_eq!(read.recent.len(), MAX_RECENT);
        assert_eq!(read.recent[0], "cmd.0");
        assert!(!read.recent.iter().any(|id| id == "gone.command"));
    }

    #[test]
    fn caps_tables_and_drops_an_empty_placement() {
        let mut state = sample();
        state.tables = vec![TableLayout::default(); 40];
        state.placement = Some(Placement {
            normal: [10, 10, 10, 500],
            maximized: false,
            dpi: 96,
        });
        let read = UiState::decode(&raw(&state), all);
        assert_eq!(read.tables.len(), MAX_TABLES);
        assert_eq!(read.placement, None);
    }

    #[test]
    fn used_moves_a_command_first() {
        let mut state = sample();
        state.used("settings.open");
        assert_eq!(state.recent, ["settings.open", "nav.activity"]);
    }

    proptest::proptest! {
        #[test]
        fn decoding_never_panics(bytes in proptest::collection::vec(proptest::prelude::any::<u8>(), 0..512)) {
            let _ = UiState::decode(&bytes, all);
            let mut framed = b"DPUI\x01\x00".to_vec();
            framed.extend_from_slice(&bytes);
            let _ = UiState::decode(&framed, all);
        }
    }
}
