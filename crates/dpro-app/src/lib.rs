//! Application layer: view-models, commands, navigation, palette. View-models are plain data
//! with no toolkit types.
//!
//! Layer: application.
//! Allowed workspace dependencies: `dpro-core`, `dpro-rules`, `dpro-engine`.

#![forbid(unsafe_code)]

pub mod announce;
pub mod app;
pub mod badges;
pub mod command;
pub mod display;
pub mod engine;
mod fold;
pub mod palette;
pub mod picker;
pub mod prefs;
pub mod preview;
pub mod sheet;
pub mod table;
pub mod targets;

/// A revision counter. Views compare it to skip rebuilding what didn't change (TD-0009 §5.1).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rev(u32);

impl Rev {
    /// Marks a change. Wraps: views only compare for equality.
    pub fn bump(&mut self) {
        self.0 = self.0.wrapping_add(1);
    }
}
