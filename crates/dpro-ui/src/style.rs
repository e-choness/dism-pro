//! Layout style: a flexbox subset (TD-0009 §5.1). Rows and columns with gap, padding, cross-axis
//! alignment, main-axis justification and grow; fixed sizes; min/max constraints. The data table
//! has its own grid tracks; card grids wrap ([`Style::wrap`]).

use crate::geom::{Insets, Size};

/// The direction children are laid out in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Axis {
    Row,
    #[default]
    Column,
}

/// Where children sit across the axis.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
    Start,
    Center,
    End,
    /// Children without a fixed cross size fill the cross axis.
    #[default]
    Stretch,
}

/// How free space along the axis is shared when no child grows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Justify {
    #[default]
    Start,
    Center,
    End,
    SpaceBetween,
}

/// A box dimension.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Dim {
    /// From the content.
    #[default]
    Auto,
    /// Logical pixels.
    Fixed(f32),
    /// From the content, but a row's child that doesn't grow gives width up, down to its `min.w`,
    /// when the row's children overflow it: by how far each is over its minimum (CSS's
    /// `flex-shrink`, opt-in; TD-0009 A5.5). Text trims with an ellipsis. Elsewhere it is `Auto`.
    Shrink,
}

impl Dim {
    /// Whether the size comes from the content: `Auto` or `Shrink`.
    pub(crate) fn is_content(self) -> bool {
        !matches!(self, Self::Fixed(_))
    }
}

/// How a node and its children are laid out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style {
    pub axis: Axis,
    /// Space between children along the axis.
    pub gap: f32,
    pub padding: Insets,
    pub align: Align,
    pub justify: Justify,
    /// This node's share of its parent's free space along the parent's axis.
    pub grow: f32,
    pub width: Dim,
    pub height: Dim,
    pub min: Size,
    pub max: Size,
    /// A row whose children go on as many lines as they need (TD-0009 §5's wrap, A3.5 addition
    /// 3); card grids use it. Off by default, so no existing layout changes. A column ignores it.
    ///
    /// - A child's basis is its `min.w` if it grows, else its natural width. A line takes
    ///   children while their bases and gaps fit; a child wider than the row gets a line of its
    ///   own, clamped to the row.
    /// - On each line the growing children split what's left, from their bases, within their
    ///   min and max; `justify` places what remains.
    /// - A line is as high as its tallest child, and `align` places each child in its line.
    ///   Lines start at the logical start, and `gap` separates lines as it does children.
    pub wrap: bool,
}

impl Default for Style {
    /// A column that stretches its children, with no gap, padding or constraints.
    fn default() -> Self {
        Self {
            axis: Axis::Column,
            gap: 0.0,
            padding: Insets::default(),
            align: Align::Stretch,
            justify: Justify::Start,
            grow: 0.0,
            width: Dim::Auto,
            height: Dim::Auto,
            min: Size::ZERO,
            max: Size::INFINITE,
            wrap: false,
        }
    }
}

/// `v` within `[min, max]`; `min` wins when they cross, as in CSS.
pub(crate) fn clamp(v: f32, min: f32, max: f32) -> f32 {
    v.min(max).max(min)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamping_lets_min_win() {
        assert_eq!(clamp(5.0, 0.0, 3.0), 3.0);
        assert_eq!(clamp(-1.0, 0.0, 3.0), 0.0);
        assert_eq!(clamp(5.0, 4.0, 3.0), 4.0);
        assert_eq!(clamp(f32::INFINITY, 0.0, f32::INFINITY), f32::INFINITY);
    }
}
