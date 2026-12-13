//! The footer's confirmation (TD-0009 A6.4): a click, a hold, or the count typed.

use dpro_core::plan::Confirmation;

/// The typed field's text is never longer than this (a count fits in 26 with separators).
pub const TYPED_MAX: usize = 32;

/// What the footer asks for, and the typed field when it shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfirmUi {
    level: Confirmation,
    /// The typed field shows: at `TypedCount`, or at `Hold` after "Confirm by typing instead"
    /// or UIA's Invoke on the hold.
    typing: bool,
    text: String,
}

impl ConfirmUi {
    #[must_use]
    pub fn new(level: Confirmation) -> Self {
        Self {
            level,
            typing: level == Confirmation::TypedCount,
            text: String::with_capacity(TYPED_MAX),
        }
    }

    #[must_use]
    pub const fn level(&self) -> Confirmation {
        self.level
    }

    #[must_use]
    pub const fn typing(&self) -> bool {
        self.typing
    }

    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Swaps a hold for the typed field. Nothing at `Click`.
    pub fn type_instead(&mut self) {
        if self.level == Confirmation::Hold {
            self.typing = true;
        }
    }

    /// Replaces bytes `start..end` of the field with `insert`, keeping it within
    /// [`TYPED_MAX`] bytes and on character boundaries. An edit outside the text, or one that
    /// splits a character, is ignored.
    pub fn edit(&mut self, start: u32, end: u32, insert: &str) {
        let at = |n: u32| usize::try_from(n).unwrap_or(usize::MAX);
        let (start, end) = (at(start), at(end));
        let fits = start <= end && end <= self.text.len();
        if !fits || !self.text.is_char_boundary(start) || !self.text.is_char_boundary(end) {
            return;
        }
        let room = TYPED_MAX.saturating_sub(self.text.len() - (end - start));
        let mut cut = insert.len().min(room);
        while !insert.is_char_boundary(cut) {
            cut -= 1;
        }
        self.text.replace_range(start..end, &insert[..cut]);
    }

    /// Whether the field says `count`: digits only once whitespace (U+00A0 and U+202F
    /// included) and `, . ' ’` are dropped, so "100 000", "100,000" and "100.000" all match
    /// 100000.
    #[must_use]
    pub fn matches(&self, count: u64) -> bool {
        let mut n: u64 = 0;
        let mut digits = 0;
        for c in self.text.chars() {
            if c.is_whitespace() || matches!(c, ',' | '.' | '\'' | '\u{2019}') {
                continue;
            }
            let Some(d) = c.to_digit(10).filter(|_| c.is_ascii_digit()) else {
                return false;
            };
            let Some(next) = n.checked_mul(10).and_then(|n| n.checked_add(u64::from(d))) else {
                return false;
            };
            n = next;
            digits += 1;
        }
        digits > 0 && n == count
    }
}
