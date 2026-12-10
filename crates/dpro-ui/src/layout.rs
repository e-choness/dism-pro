//! Layout: the flexbox subset of [`Style`](crate::Style) (TD-0009 §5.1).
//!
//! - Children that don't grow take their natural size along the axis: fixed, or measured from
//!   their content (height for width, for wrapping text).
//! - Growing children share what the others leave, by `grow` and within their min and max,
//!   whatever their content (CSS's `flex: 1`, a basis of 0). Table cells get equal widths and
//!   their text trims; a page's body fills the window under its header.
//! - With nothing growing, `justify` places the free space.
//! - Across the axis, `align` places children or stretches them. A glyph is a line-high square
//!   wherever it sits: stretching leaves it as it is.
//! - A [wrapping](crate::Style::wrap) row puts its children on lines (TD-0009 A3.5 addition 3):
//!   each line is laid out as a row of its own, growing children from their `min.w`, and lines
//!   stack with the row's gap between them. Each child is measured a bounded number of times
//!   and placed once, so it costs O(children).
//! - A check box's children are its label lines (A3.5 addition 9): a column after its box, a
//!   line and a half from its start, as a check box's own label is.
//!
//! `measure` caches a node's natural size for the width it was offered, until the node or a
//! descendant changes. `arrange` skips a subtree that is clean and keeps its rectangle, so a frame
//! lays out only what changed.
//!
//! Damage: a node whose rectangle changed damages where it was and where it is. That covers its
//! descendants, which paint inside it, so they add nothing more.
//!
//! A [data table](crate::Element::table) lays itself out (`table.rs`): its columns are tracks its
//! header and rows share, and its rows sit at their index times the row height, so building only
//! the rows in view measures no text.
//!
//! Children that don't fit overflow their parent. Painting clips them, and a scroll viewport
//! (`scroll.rs`) scrolls them: they're laid out as if it weren't scrolled, so a scroll lays out
//! nothing, and their damage goes where they show, clipped to it. A viewport's content may be
//! as wide as it likes along an axis it scrolls across.

use crate::{
    geom::{Insets, Point, Rect, Size},
    style::{Align, Axis, Dim, Justify, Style, clamp},
    text::{TextSystem, count},
    tree::{NIL, Role},
    ui::{ROOT, Ui},
};

impl<M> Ui<M> {
    /// Whether the next [`layout`](Self::layout) has work to do: something changed in a way
    /// layout sees since the last one. An animation frame (a hover fade, a slide) has none.
    #[must_use]
    pub fn needs_layout(&self) -> bool {
        self.nodes[ROOT as usize].dirty
    }

    /// Lays out what changed since the last layout, damaging what moved.
    pub fn layout(&mut self, text: &mut dyn TextSystem) {
        let window = Rect::new(0.0, 0.0, self.viewport.w, self.viewport.h);
        self.shown = Shown {
            shift: Point::default(),
            clip: window,
        };
        self.arrange(ROOT, window, text, false);
        self.layout_fields(text);
        // A node revealed before it was placed: where it is now.
        let pending = std::mem::replace(&mut self.reveal_after, NIL);
        if pending != NIL {
            self.reveal(pending);
        }
        // Nodes may have moved, appeared or been enabled under a pointer that stayed still. While
        // a thumb or a column's divider is dragged the hover stays where it was: the content
        // moving past the pointer lights nothing (A2.4).
        if let Some(p) = self.pointer
            && self.drag.is_none()
            && self.divider.is_none()
        {
            let hit = self.hit(p);
            self.pointer_over(hit);
        }
    }

    /// Whether menu item `i`'s menu has a check item: then every item's label there starts past
    /// a gutter for the checks, a line and a half wide, as a check box's label does.
    pub(crate) fn in_check_menu(&self, i: u32) -> bool {
        let n = &self.nodes[i as usize];
        if n.role != Role::MenuItem || n.parent == NIL {
            return false;
        }
        let mut c = self.nodes[n.parent as usize].first;
        while c != NIL {
            if self.nodes[c as usize].is_check_item() {
                return true;
            }
            c = self.nodes[c as usize].next;
        }
        false
    }

    /// The natural outer size of `i` when `avail` logical pixels of width are available.
    pub(crate) fn measure(&mut self, i: u32, avail: f32, text: &mut dyn TextSystem) -> Size {
        {
            // A menu item's size depends on its siblings (the checks' gutter), which its cache
            // doesn't see: menus are a few items, measured when their menu is.
            let n = &self.nodes[i as usize];
            if n.cache_valid
                && n.measured_for.to_bits() == avail.to_bits()
                && n.role != Role::MenuItem
            {
                return n.measured;
            }
        }
        let n = &self.nodes[i as usize];
        let s = n.style;
        let outer_w = clamp(fixed(s.width).unwrap_or(avail), s.min.w, s.max.w);
        let inner_w = (outer_w - s.padding.horizontal()).max(0.0);
        let content = if fixed(s.width).is_some() && fixed(s.height).is_some() {
            // The content can't change the size; `arrange` measures it when placing it.
            Size::ZERO
        } else if let Some(size) = (n.role == Role::Grid)
            .then(|| self.grid_natural(i, text))
            .flatten()
        {
            size
        } else if n.first == NIL {
            match n.role {
                // A progress bar and a separator are as big as their styles make them, as is a
                // table or a row with nothing in it.
                Role::Container | Role::Progress | Role::Separator | Role::Grid | Role::Row => {
                    Size::ZERO
                }
                // A glyph is a line square; its text is only its name (A3.5 addition 1).
                Role::Label if n.is_glyph() => {
                    let line = text.measure("", &n.text_style, f32::INFINITY).height;
                    Size { w: line, h: line }
                }
                // Its label past the checks' gutter.
                Role::MenuItem if self.in_check_menu(i) => {
                    let gutter = text.measure("", &n.text_style, f32::INFINITY).height * 1.5;
                    let m = text.measure(&n.text, &n.text_style, (inner_w - gutter).max(0.0));
                    Size {
                        w: gutter + m.width,
                        h: m.height,
                    }
                }
                Role::Label
                | Role::Button
                | Role::Tab
                | Role::MenuItem
                | Role::Tooltip
                | Role::Cell
                | Role::ColumnHeader => {
                    let m = text.measure(&n.text, &n.text_style, inner_w);
                    Size {
                        w: m.width,
                        h: m.height,
                    }
                }
                // Its value, then a chevron a line square.
                Role::ComboBox => {
                    let line = text.measure("", &n.text_style, f32::INFINITY).height;
                    let m = text.measure(&n.text, &n.text_style, (inner_w - line).max(0.0));
                    Size {
                        w: m.width + line,
                        h: m.height.max(line),
                    }
                }
                // As wide as the view makes it, a line high: its text never changes its size.
                Role::Field => Size {
                    w: 0.0,
                    h: text.measure("", &n.text_style, f32::INFINITY).height,
                },
                Role::CheckBox | Role::Radio => {
                    // The box (or circle) is a line high, with half a line before the label.
                    let line = text.measure("", &n.text_style, f32::INFINITY).height;
                    let label_w = (inner_w - line * 1.5).max(0.0);
                    let m = text.measure(&n.text, &n.text_style, label_w);
                    Size {
                        w: line * 1.5 + m.width,
                        h: m.height.max(line),
                    }
                }
            }
        } else if n.role == Role::CheckBox {
            // Its label lines, after the box as its own label would be (A3.5 addition 9).
            let line = text.measure("", &n.text_style, f32::INFINITY).height;
            let lines = self.measure_children(i, (inner_w - line * 1.5).max(0.0), text);
            Size {
                w: line * 1.5 + lines.w,
                h: lines.h.max(line),
            }
        } else {
            self.measure_children(i, inner_w, text)
        };
        let size = Size {
            w: clamp(
                fixed(s.width).unwrap_or(content.w + s.padding.horizontal()),
                s.min.w,
                s.max.w,
            ),
            h: clamp(
                fixed(s.height).unwrap_or(content.h + s.padding.vertical()),
                s.min.h,
                s.max.h,
            ),
        };
        let n = &mut self.nodes[i as usize];
        n.cache_valid = true;
        n.measured_for = avail;
        n.measured = size;
        size
    }

    /// The children's natural extent: their sizes along the axis plus gaps, by the largest across.
    ///
    /// In a row of a known width, growing children count as the widths `arrange` will give them,
    /// and are measured at those widths, so wrapping text is as tall as it will be.
    fn measure_children(&mut self, i: u32, inner_w: f32, text: &mut dyn TextSystem) -> Size {
        let (axis, gap, first, wrap) = {
            let n = &self.nodes[i as usize];
            (n.style.axis, n.style.gap, n.first, n.style.wrap)
        };
        if wrap && axis == Axis::Row {
            return self.measure_lines(first, inner_w, gap, text);
        }
        let (mut main, mut cross, mut len, mut grow) = (0.0f32, 0.0f32, 0usize, 0.0f32);
        let flex = axis == Axis::Row && inner_w.is_finite();
        let mut c = first;
        while c != NIL {
            let child_grow = self.nodes[c as usize].style.grow.max(0.0);
            if flex && child_grow > 0.0 {
                grow += child_grow;
            } else {
                let (child_main, child_cross) = along(axis, self.measure(c, inner_w, text));
                main += child_main;
                cross = cross.max(child_cross);
            }
            len += 1;
            c = self.nodes[c as usize].next;
        }
        main += gap * count(len.saturating_sub(1));
        if grow > 0.0 {
            let space = (inner_w - main).max(0.0);
            let mut c = first;
            while c != NIL {
                let s = self.nodes[c as usize].style;
                if s.grow > 0.0 {
                    let w = clamp(space * s.grow / grow, s.min.w, s.max.w);
                    main += w;
                    cross = cross.max(self.measure(c, w, text).h);
                }
                c = self.nodes[c as usize].next;
            }
        }
        match axis {
            Axis::Row => Size { w: main, h: cross },
            Axis::Column => Size { w: cross, h: main },
        }
    }

    /// Puts `i` at `rect` and lays out its children. `covered`: an ancestor already damaged both
    /// its old and new rectangles, which hold this node's. It shows as [`Ui::shown`] says.
    pub(crate) fn arrange(&mut self, i: u32, rect: Rect, text: &mut dyn TextSystem, covered: bool) {
        let (moved, dirty, old) = {
            let n = &self.nodes[i as usize];
            (n.rect != rect, n.dirty, n.rect)
        };
        if !moved && !dirty {
            return;
        }
        let mut covered = covered;
        if moved {
            self.a11y_touch(i);
            if !covered {
                let shown = self.shown;
                self.damage_rect(shown.place(old));
                self.damage_rect(shown.place(rect));
            }
            covered = true;
        } else if !covered && self.nodes[i as usize].first == NIL {
            // A leaf whose content changed in place (text, style) repaints where it is.
            self.damage_rect(self.shown.place(rect));
        }
        let n = &mut self.nodes[i as usize];
        n.rect = rect;
        n.dirty = false;
        if n.first != NIL {
            self.arrange_children(i, text, covered);
        } else if n.scroll != NIL {
            // An empty viewport: nothing to scroll.
            let s = n.scroll;
            self.scroll_laid_out(s, Size::ZERO, text);
        }
    }

    fn arrange_children(&mut self, i: u32, text: &mut dyn TextSystem, covered: bool) {
        // A table's parts lay themselves out.
        if self.arrange_table(i, text, covered) {
            return;
        }
        let (s, first, scroll) = {
            let n = &self.nodes[i as usize];
            (n.style, n.first, n.scroll)
        };
        let inner = self.children_box(i, text);
        // A viewport's children show elsewhere until it's done; nothing else changes it.
        let outer = (scroll != NIL).then(|| self.enter_viewport(i, s.axis));
        if s.wrap && s.axis == Axis::Row {
            let content = self.arrange_lines(first, s, inner, text, covered);
            if let Some((outer, _)) = outer {
                self.leave_viewport(scroll, outer, s.padding, content, text);
            }
            return;
        }
        let across = outer.is_some_and(|(_, across)| across);
        let (inner_main, inner_cross) = along(
            s.axis,
            Size {
                w: inner.w,
                h: inner.h,
            },
        );

        // Pass 1: the natural sizes of children that don't grow, and the totals.
        let (used, grow, len) = self.natural_pass(first, s, inner, inner_main, across, text);
        let mut free = (inner_main - used).max(0.0);

        // Growing children share the free space; what their max sizes leave is placed by `justify`.
        if grow > 0.0 {
            let space = free;
            let mut c = first;
            while c != NIL {
                let node = &mut self.nodes[c as usize];
                let g = node.style.grow.max(0.0);
                if g > 0.0 {
                    node.main = clamp(
                        space * g / grow,
                        node.style.min_main(s.axis),
                        node.style.max_main(s.axis),
                    );
                    free -= node.main;
                }
                c = node.next;
            }
            free = free.max(0.0);
        }
        let (mut at, between) = justify(s.justify, free, len, s.gap);

        // Pass 2: cross sizes (height for the final width in a row), then place. A viewport
        // keeps the content's extent.
        let (mut end_main, mut end_cross) = (0.0f32, 0.0f32);
        let mut c = first;
        while c != NIL {
            let main = self.nodes[c as usize].main;
            let cross = self.child_cross(c, s.axis, s.align, main, inner_cross, across, text);
            let offset = match s.align {
                Align::Start | Align::Stretch => 0.0,
                Align::Center => room(inner_cross - cross, across) / 2.0,
                Align::End => room(inner_cross - cross, across),
            };
            let rect = match s.axis {
                Axis::Row => Rect::new(inner.x + at, inner.y + offset, main, cross),
                Axis::Column => Rect::new(inner.x + offset, inner.y + at, cross, main),
            };
            if scroll != NIL {
                end_main = end_main.max(at + main);
                end_cross = end_cross.max(offset + cross);
            }
            at += main + between;
            let next = self.nodes[c as usize].next;
            self.arrange(c, rect, text, covered);
            c = next;
        }
        if let Some((outer, _)) = outer {
            let (width, height) = match s.axis {
                Axis::Row => (end_main, end_cross),
                Axis::Column => (end_cross, end_main),
            };
            let content = Size {
                w: width,
                h: height,
            };
            self.leave_viewport(scroll, outer, s.padding, content, text);
        }
    }

    /// Where node `i`'s children go: inside its padding, and a check box's after its box, a line
    /// and a half from its start (A3.5 addition 9).
    fn children_box(&self, i: u32, text: &mut dyn TextSystem) -> Rect {
        let n = &self.nodes[i as usize];
        let mut inner = n.rect.inset(n.style.padding);
        if n.role == Role::CheckBox {
            let line = text.measure("", &n.text_style, f32::INFINITY).height;
            let gutter = (line * 1.5).min(inner.w);
            inner.x += gutter;
            inner.w -= gutter;
        }
        inner
    }

    /// Viewport `scroll`'s children are laid out, `content` (inside its `padding`) in all: what
    /// shows is `outer` again, and the viewport knows its content's extent.
    fn leave_viewport(
        &mut self,
        scroll: u32,
        outer: Shown,
        padding: Insets,
        content: Size,
        text: &mut dyn TextSystem,
    ) {
        self.shown = outer;
        let content = Size {
            w: content.w + padding.horizontal(),
            h: content.h + padding.vertical(),
        };
        self.scroll_laid_out(scroll, content, text);
    }

    /// The natural extent of a wrapping row's children from `first`, in `inner_w` (possibly
    /// infinite: then they're one line): its widest line by its lines' heights and the gaps.
    fn measure_lines(
        &mut self,
        first: u32,
        inner_w: f32,
        gap: f32,
        text: &mut dyn TextSystem,
    ) -> Size {
        let (mut w, mut h, mut lines) = (0.0f32, 0.0f32, 0usize);
        let mut c = first;
        while c != NIL {
            let line = self.line_from(c, inner_w, gap, text);
            let free = self.grow_line(line, inner_w);
            // Its children and gaps, grown: all of the row but what's left.
            w = w.max(if inner_w.is_finite() {
                inner_w - free
            } else {
                line.used
            });
            h += self.line_height(line, inner_w, text);
            lines += 1;
            c = line.end;
        }
        Size {
            w,
            h: h + gap * count(lines.saturating_sub(1)),
        }
    }

    /// Lays out a wrapping row's children from `first` in `inner`, with `s`'s gap, justify and
    /// align. Returns their extent, for a viewport.
    fn arrange_lines(
        &mut self,
        first: u32,
        s: Style,
        inner: Rect,
        text: &mut dyn TextSystem,
        covered: bool,
    ) -> Size {
        let (mut wide, mut top) = (0.0f32, 0.0f32);
        let mut start = first;
        while start != NIL {
            let line = self.line_from(start, inner.w, s.gap, text);
            let free = self.grow_line(line, inner.w);
            let high = self.line_height(line, inner.w, text);
            let (mut at, between) = justify(s.justify, free, line.len, s.gap);
            let mut c = line.first;
            while c != line.end {
                let (main, cs) = {
                    let n = &self.nodes[c as usize];
                    (n.main, n.style)
                };
                let natural = self.child_height(c, inner.w, text);
                let cross =
                    if s.align == Align::Stretch && cs.height.is_content() && self.stretches(c) {
                        clamp(high, cs.min.h, cs.max.h)
                    } else {
                        natural
                    };
                let offset = match s.align {
                    Align::Start | Align::Stretch => 0.0,
                    Align::Center => (high - cross) / 2.0,
                    Align::End => high - cross,
                };
                let rect = Rect::new(inner.x + at, inner.y + top + offset, main, cross);
                wide = wide.max(at + main);
                at += main + between;
                let next = self.nodes[c as usize].next;
                self.arrange(c, rect, text, covered);
                c = next;
            }
            top += high + s.gap;
            start = line.end;
        }
        Size {
            w: wide,
            h: (top - s.gap).max(0.0),
        }
    }

    /// The line of a wrapping row's children that starts at `first`, `w` wide (possibly
    /// infinite), `gap` apart. Each child's basis, which [`grow_line`](Self::grow_line) grows,
    /// goes in its `main`: its `min.w` if it grows, else its natural width; either at most `w`.
    /// A line takes children while their bases and gaps fit, and always takes one.
    fn line_from(&mut self, first: u32, w: f32, gap: f32, text: &mut dyn TextSystem) -> Line {
        let mut line = Line {
            first,
            end: first,
            used: 0.0,
            grow: 0.0,
            len: 0,
        };
        let mut c = first;
        while c != NIL {
            let s = self.nodes[c as usize].style;
            let grow = s.grow.max(0.0);
            let basis = if grow > 0.0 {
                s.min.w
            } else {
                self.measure(c, w, text).w
            }
            .min(w);
            let used = if line.len == 0 {
                basis
            } else {
                line.used + gap + basis
            };
            // A hair of slack, as painting has: these sums went through layout's arithmetic.
            if line.len > 0 && used > w + 1e-3 {
                break;
            }
            self.nodes[c as usize].main = basis;
            line.used = used;
            line.grow += grow;
            line.len += 1;
            c = self.nodes[c as usize].next;
        }
        line.end = c;
        line
    }

    /// Grows `line`'s growing children from their bases into what's left of `w`, by grow and
    /// within their min and max (and `w`). Returns what's left after, which `justify` places:
    /// nothing when `w` is infinite, where the children don't grow.
    fn grow_line(&mut self, line: Line, w: f32) -> f32 {
        let space = (w - line.used).max(0.0);
        if !space.is_finite() {
            return 0.0;
        }
        let mut free = space;
        if line.grow > 0.0 {
            let mut c = line.first;
            while c != line.end {
                let n = &mut self.nodes[c as usize];
                let (grow, min, max) = (n.style.grow.max(0.0), n.style.min.w, n.style.max.w);
                if grow > 0.0 {
                    let grown = clamp(n.main + space * grow / line.grow, min, max).min(w);
                    free -= grown - n.main;
                    n.main = grown;
                }
                c = n.next;
            }
        }
        free.max(0.0)
    }

    /// The height of a wrapping row's `line`, `w` wide: its tallest child's.
    fn line_height(&mut self, line: Line, w: f32, text: &mut dyn TextSystem) -> f32 {
        let mut high = 0.0f32;
        let mut c = line.first;
        while c != line.end {
            high = high.max(self.child_height(c, w, text));
            c = self.nodes[c as usize].next;
        }
        high
    }

    /// The natural height of a wrapping row's child `c` at the width its line gives it: a
    /// growing child's grown width, else (its natural width, or the row's when it's wider) as
    /// measured for the row's width `w`, which the measure cache already holds.
    fn child_height(&mut self, c: u32, w: f32, text: &mut dyn TextSystem) -> f32 {
        let n = &self.nodes[c as usize];
        let avail = if n.style.grow > 0.0 { n.main } else { w };
        self.measure(c, avail, text).h
    }

    /// Viewport `i`'s children are next: they show moved by its offset and inside it, which
    /// [`Ui::shown`] now says. Returns where `i` shows, to put back after them, and whether it
    /// scrolls across `axis`, which frees its children's cross size.
    pub(crate) fn enter_viewport(&mut self, i: u32, axis: Axis) -> (Shown, bool) {
        let outer = self.shown;
        let n = &self.nodes[i as usize];
        let by = self.content_shift(n.scroll);
        let cross = match axis {
            Axis::Row => 1,
            Axis::Column => 0,
        };
        let across = self.scrolls[n.scroll as usize].axes[cross];
        self.shown = Shown {
            shift: Point {
                x: outer.shift.x + by.x,
                y: outer.shift.y + by.y,
            },
            clip: outer.place(n.rect),
        };
        (outer, across)
    }

    /// The natural size along the parent's axis of a child that doesn't grow, kept in `main`
    /// for pass 2.
    /// Pass 1 of [`arrange_children`](Self::arrange_children): the natural sizes of the children
    /// that don't grow, then what they and the gaps use, the growing children's total `grow`,
    /// and the count. In a row whose children overflow `inner_main` (the growing ones at their
    /// `min.w`), the [`Shrink`](crate::Dim::Shrink) children give way first.
    fn natural_pass(
        &mut self,
        first: u32,
        s: Style,
        inner: Rect,
        inner_main: f32,
        across: bool,
        text: &mut dyn TextSystem,
    ) -> (f32, f32, usize) {
        let (mut used, mut grow, mut len) = (0.0f32, 0.0f32, 0usize);
        let mut mins = 0.0f32;
        let mut c = first;
        while c != NIL {
            let g = self.nodes[c as usize].style.grow.max(0.0);
            if g > 0.0 {
                grow += g;
                mins += self.nodes[c as usize].style.min.w;
                self.nodes[c as usize].main = 0.0;
            } else {
                used += self.child_main(c, s.axis, s.align, inner, across, text);
            }
            len += 1;
            c = self.nodes[c as usize].next;
        }
        used += s.gap * count(len.saturating_sub(1));
        let over = used + mins - inner_main;
        if s.axis == Axis::Row && over > 0.0 {
            used -= self.shrink_children(first, over);
        }
        (used, grow, len)
    }

    /// A row overflowing by `over`: its [`Shrink`](crate::Dim::Shrink) children give it up, each
    /// by its share of how far they are over their minimums, down to them. Returns what they gave.
    fn shrink_children(&mut self, first: u32, over: f32) -> f32 {
        let mut slack = 0.0f32;
        let mut c = first;
        while c != NIL {
            let n = &self.nodes[c as usize];
            if n.style.grow <= 0.0 && n.style.width == Dim::Shrink {
                slack += (n.main - n.style.min.w).max(0.0);
            }
            c = n.next;
        }
        if slack <= 0.0 {
            return 0.0;
        }
        let over = over.min(slack);
        let mut c = first;
        while c != NIL {
            let n = &mut self.nodes[c as usize];
            if n.style.grow <= 0.0 && n.style.width == Dim::Shrink {
                let give = (n.main - n.style.min.w).max(0.0) * over / slack;
                n.main -= give;
            }
            c = n.next;
        }
        over
    }

    fn child_main(
        &mut self,
        c: u32,
        axis: Axis,
        align: Align,
        inner: Rect,
        across: bool,
        text: &mut dyn TextSystem,
    ) -> f32 {
        let main = match axis {
            Axis::Row => self.measure(c, inner.w, text).w,
            Axis::Column => {
                // Height for the width the child will get across the column.
                let w = self.cross_width(c, align, inner.w, across, text);
                self.measure(c, w, text).h
            }
        };
        self.nodes[c as usize].main = main;
        main
    }

    /// A child's size across the parent's axis, given its final `main` size. `across`: the
    /// parent is a viewport scrolling across its axis, so the child isn't held to its size.
    #[allow(
        clippy::too_many_arguments,
        reason = "one child's layout state, passed down rather than kept"
    )]
    fn child_cross(
        &mut self,
        c: u32,
        axis: Axis,
        align: Align,
        main: f32,
        inner_cross: f32,
        across: bool,
        text: &mut dyn TextSystem,
    ) -> f32 {
        match axis {
            Axis::Column => self.cross_width(c, align, inner_cross, across, text),
            Axis::Row if across => self.natural_cross(c, axis, align, main, inner_cross, text),
            Axis::Row => {
                let s = self.nodes[c as usize].style;
                if align == Align::Stretch && s.height.is_content() && self.stretches(c) {
                    clamp(inner_cross, s.min.h, s.max.h)
                } else {
                    self.measure(c, main, text).h.min(inner_cross.max(s.min.h))
                }
            }
        }
    }

    /// The width a child gets in a column `inner_w` wide; with `across` (a viewport scrolling
    /// across it), its natural width, and at least the column's when it stretches.
    fn cross_width(
        &mut self,
        c: u32,
        align: Align,
        inner_w: f32,
        across: bool,
        text: &mut dyn TextSystem,
    ) -> f32 {
        if across {
            return self.natural_cross(c, Axis::Column, align, f32::INFINITY, inner_w, text);
        }
        let s = self.nodes[c as usize].style;
        if align == Align::Stretch && s.width.is_content() && self.stretches(c) {
            clamp(inner_w, s.min.w, s.max.w)
        } else {
            self.measure(c, inner_w, text).w.min(inner_w.max(s.min.w))
        }
    }

    /// In a viewport scrolling across its `axis`, a child's natural size across it: in a row its
    /// height at width `main`, in a column its width. A stretching child is at least
    /// `inner_cross`. Out of line: other parents never come here.
    #[inline(never)]
    fn natural_cross(
        &mut self,
        c: u32,
        axis: Axis,
        align: Align,
        main: f32,
        inner_cross: f32,
        text: &mut dyn TextSystem,
    ) -> f32 {
        let s = self.nodes[c as usize].style;
        let measured = self.measure(c, main, text);
        let (natural, auto) = match axis {
            Axis::Row => (measured.h, s.height.is_content()),
            Axis::Column => (measured.w, s.width.is_content()),
        };
        if align == Align::Stretch && auto && self.stretches(c) {
            natural.max(inner_cross)
        } else {
            natural
        }
    }

    /// Whether a stretching parent stretches child `c`: everything but a glyph, which stays a
    /// line-high square (A3.5 addition 1).
    fn stretches(&self, c: u32) -> bool {
        !self.nodes[c as usize].is_glyph()
    }
}

/// Where a line's first child goes along the axis, and the space between children: `justify`
/// placing `free` among `len` children `gap` apart.
fn justify(justify: Justify, free: f32, len: usize, gap: f32) -> (f32, f32) {
    match justify {
        Justify::Center => (free / 2.0, gap),
        Justify::End => (free, gap),
        Justify::SpaceBetween if len > 1 => (0.0, gap + free / count(len - 1)),
        Justify::Start | Justify::SpaceBetween => (0.0, gap),
    }
}

/// One line of a [wrapping](crate::Style::wrap) row's children: from `first` to the child
/// before `end` (or the last).
#[derive(Clone, Copy, Debug)]
struct Line {
    first: u32,
    end: u32,
    /// The children's bases and the gaps between them.
    used: f32,
    /// The growing children's grow, in all.
    grow: f32,
    len: usize,
}

fn fixed(d: Dim) -> Option<f32> {
    match d {
        Dim::Auto | Dim::Shrink => None,
        Dim::Fixed(v) => Some(v),
    }
}

/// The room a child centered or put at the end has across its parent, `free`. Across an axis
/// its viewport scrolls, a child wider than the view starts at the view's start: no offset
/// reaches content before it (CSS's `safe` alignment).
fn room(free: f32, across: bool) -> f32 {
    if across { free.max(0.0) } else { free }
}

/// Where a subtree shows: moved by the viewports above it, and inside them.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Shown {
    /// What its viewports' offsets move it by (logical).
    shift: Point,
    /// What of the window shows it.
    clip: Rect,
}

impl Shown {
    /// Where `r`, as layout placed it, shows: moved, and clipped.
    fn place(self, r: Rect) -> Rect {
        Rect::new(r.x + self.shift.x, r.y + self.shift.y, r.w, r.h).intersect(self.clip)
    }
}

/// `(main, cross)` of `size` for `axis`.
fn along(axis: Axis, size: Size) -> (f32, f32) {
    match axis {
        Axis::Row => (size.w, size.h),
        Axis::Column => (size.h, size.w),
    }
}

impl crate::style::Style {
    fn min_main(&self, axis: Axis) -> f32 {
        along(axis, self.min).0
    }

    fn max_main(&self, axis: Axis) -> f32 {
        along(axis, self.max).0
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        Align, Axis, Dim, Element, FakeText, Insets, Justify, Key, Motion, Rect, RectPx, Size,
        Style, TextStyle, Ui,
    };

    /// 10 px text: 5 px per character, 12.5 px lines.
    const SMALL: TextStyle = TextStyle {
        size: 10.0,
        weight: 400,
        mono: false,
        wrap: false,
    };

    fn ui(w: f32, h: f32) -> Ui<()> {
        Ui::new(Size { w, h }, 1.0, Motion::default())
    }

    fn rect(ui: &Ui<()>, path: &[u64]) -> Rect {
        let keys: Vec<Key> = path.iter().map(|&k| Key(k)).collect();
        ui.info(ui.find(&keys).unwrap()).unwrap().rect
    }

    fn fixed(w: f32, h: f32) -> Style {
        Style {
            width: Dim::Fixed(w),
            height: Dim::Fixed(h),
            ..Style::default()
        }
    }

    #[test]
    fn columns_stack_with_gap_and_padding_and_stretch_across() {
        let mut ui = ui(200.0, 100.0);
        ui.build(|cx| {
            let style = Style {
                padding: Insets::all(10.0),
                gap: 5.0,
                ..Style::default()
            };
            cx.add_with(Element::stack(Key(1)).style(style), |cx| {
                cx.add(Element::text(Key(2), "abcd").text_style(SMALL));
                cx.add(Element::stack(Key(3)).style(fixed(50.0, 20.0)));
            });
        });
        ui.layout(&mut FakeText);
        assert_eq!(rect(&ui, &[1]), Rect::new(0.0, 0.0, 200.0, 57.5));
        assert_eq!(rect(&ui, &[1, 2]), Rect::new(10.0, 10.0, 180.0, 12.5));
        // A fixed width isn't stretched.
        assert_eq!(rect(&ui, &[1, 3]), Rect::new(10.0, 27.5, 50.0, 20.0));
    }

    #[test]
    fn rows_share_free_space_by_grow_within_min_and_max() {
        let mut ui = ui(300.0, 50.0);
        let row = Style {
            axis: Axis::Row,
            ..Style::default()
        };
        ui.build(|cx| {
            cx.add_with(Element::stack(Key(1)).style(row), |cx| {
                cx.add(Element::stack(Key(2)).style(fixed(60.0, 10.0)));
                cx.add(Element::stack(Key(3)).style(Style {
                    grow: 1.0,
                    ..Style::default()
                }));
                cx.add(Element::stack(Key(4)).style(Style {
                    grow: 2.0,
                    max: Size {
                        w: 100.0,
                        h: f32::INFINITY,
                    },
                    ..Style::default()
                }));
            });
        });
        ui.layout(&mut FakeText);
        // 240 px free: 80 and 160, the second capped at 100. Stretched to the row's height,
        // which is its tallest child's.
        assert_eq!(rect(&ui, &[1, 2]), Rect::new(0.0, 0.0, 60.0, 10.0));
        assert_eq!(rect(&ui, &[1, 3]), Rect::new(60.0, 0.0, 80.0, 10.0));
        assert_eq!(rect(&ui, &[1, 4]), Rect::new(140.0, 0.0, 100.0, 10.0));
    }

    #[test]
    fn justify_and_align_place_children() {
        let mut ui = ui(100.0, 40.0);
        let style = |justify| Style {
            axis: Axis::Row,
            justify,
            align: Align::Center,
            height: Dim::Fixed(40.0),
            ..Style::default()
        };
        for (justify, xs) in [
            (Justify::Start, [0.0, 10.0, 20.0]),
            (Justify::Center, [35.0, 45.0, 55.0]),
            (Justify::End, [70.0, 80.0, 90.0]),
            (Justify::SpaceBetween, [0.0, 45.0, 90.0]),
        ] {
            ui.build(|cx| {
                cx.add_with(Element::stack(Key(1)).style(style(justify)), |cx| {
                    for k in 2..5 {
                        cx.add(Element::stack(Key(k)).style(fixed(10.0, 10.0)));
                    }
                });
            });
            ui.layout(&mut FakeText);
            for (k, x) in (2..5).zip(xs) {
                assert_eq!(
                    rect(&ui, &[1, k]),
                    Rect::new(x, 15.0, 10.0, 10.0),
                    "{justify:?}"
                );
            }
        }
    }

    #[test]
    fn wrapping_text_is_as_tall_as_the_width_it_gets() {
        let mut ui = ui(60.0, 100.0);
        let wrap = TextStyle {
            wrap: true,
            ..SMALL
        };
        ui.build(|cx| {
            // 3 words of 5 characters: 25 px each, 5 px spaces; two fit in 60 px.
            cx.add(Element::text(Key(1), "aaaaa bbbbb ccccc").text_style(wrap));
        });
        ui.layout(&mut FakeText);
        assert_eq!(rect(&ui, &[1]), Rect::new(0.0, 0.0, 60.0, 25.0));
        ui.set_viewport(Size { w: 100.0, h: 100.0 });
        ui.layout(&mut FakeText);
        assert_eq!(rect(&ui, &[1]), Rect::new(0.0, 0.0, 100.0, 12.5));
    }

    #[test]
    fn an_unchanged_frame_lays_out_and_damages_nothing() {
        let mut ui = ui(100.0, 100.0);
        let page = |ui: &mut Ui<()>, second: &str| {
            ui.build(|cx| {
                cx.add_with(Element::stack(Key(1)), |cx| {
                    cx.add(Element::text(Key(2), "first").text_style(SMALL));
                    cx.add(Element::text(Key(3), second).text_style(SMALL));
                    cx.add(Element::text(Key(4), "third").text_style(SMALL));
                });
            });
            ui.layout(&mut FakeText);
        };
        page(&mut ui, "second");
        ui.clear_damage();
        page(&mut ui, "second");
        assert_eq!(ui.damage(), [] as [RectPx; 0]);
        assert!(ui.nodes.iter().all(|n| !n.dirty));

        // New text, same size: only that line repaints.
        page(&mut ui, "SECOND");
        assert_eq!(
            ui.damage(),
            [RectPx {
                x0: 0,
                y0: 12,
                x1: 100,
                y1: 25
            }]
        );
    }

    #[test]
    fn moved_and_removed_nodes_damage_old_and_new_places() {
        let mut ui = ui(100.0, 100.0);
        let page = |ui: &mut Ui<()>, first: bool| {
            ui.build(|cx| {
                if first {
                    cx.add(Element::stack(Key(1)).style(fixed(10.0, 10.0)));
                }
                cx.add(Element::stack(Key(2)).style(fixed(10.0, 10.0)));
            });
            ui.layout(&mut FakeText);
        };
        page(&mut ui, true);
        ui.clear_damage();
        page(&mut ui, false);
        let px = |y0, y1| RectPx {
            x0: 0,
            y0,
            x1: 10,
            y1,
        };
        // Key 1's old place (also Key 2's new one), and Key 2's old place.
        let mut damage = ui.damage().to_vec();
        damage.sort_by_key(|r| r.y0);
        assert_eq!(damage, [px(0, 10), px(10, 20)]);
    }

    #[test]
    fn damage_is_in_physical_pixels_and_clipped_to_the_window() {
        let mut ui = Ui::<()>::new(Size { w: 100.0, h: 100.0 }, 1.5, Motion::default());
        assert_eq!(
            ui.damage(),
            [RectPx {
                x0: 0,
                y0: 0,
                x1: 150,
                y1: 150
            }]
        );
        ui.build(|cx| {
            cx.add(Element::stack(Key(1)).style(fixed(10.0, 200.0)));
        });
        ui.layout(&mut FakeText);
        ui.clear_damage();
        ui.build(|cx| {
            cx.add(Element::stack(Key(1)).style(fixed(20.0, 200.0)));
        });
        ui.layout(&mut FakeText);
        assert_eq!(
            ui.damage(),
            [RectPx {
                x0: 0,
                y0: 0,
                x1: 30,
                y1: 150
            }]
        );
    }

    #[test]
    fn growing_children_share_the_space_whatever_their_content() {
        let mut ui = ui(100.0, 100.0);
        let wrap = TextStyle {
            wrap: true,
            ..SMALL
        };
        let grow = Style {
            grow: 1.0,
            ..Style::default()
        };
        let row = Style {
            axis: Axis::Row,
            align: Align::Start,
            ..Style::default()
        };
        ui.build(|cx| {
            cx.add_with(Element::stack(Key(1)).style(row), |cx| {
                cx.add(Element::stack(Key(2)).style(fixed(40.0, 10.0)));
                // Words of 25 px and 5 px spaces: two words fit in the 60 px left.
                cx.add(
                    Element::text(Key(3), "aaaaa bbbbb ccccc")
                        .text_style(wrap)
                        .style(grow),
                );
            });
            cx.add_with(Element::stack(Key(4)).style(row), |cx| {
                cx.add(
                    Element::text(Key(5), "aaaaaaaaaaaaaaaaaaaaaaaa")
                        .text_style(SMALL)
                        .style(grow),
                );
                cx.add(Element::text(Key(6), "b").text_style(SMALL).style(grow));
            });
        });
        ui.layout(&mut FakeText);
        // The row is as tall as the text wrapped at the width it gets.
        assert_eq!(rect(&ui, &[1]), Rect::new(0.0, 0.0, 100.0, 25.0));
        assert_eq!(rect(&ui, &[1, 3]), Rect::new(40.0, 0.0, 60.0, 25.0));
        // Equal shares: the long text is trimmed, the short one gets room it doesn't need.
        assert_eq!(rect(&ui, &[4, 5]), Rect::new(0.0, 25.0, 50.0, 12.5));
        assert_eq!(rect(&ui, &[4, 6]), Rect::new(50.0, 25.0, 50.0, 12.5));
    }

    /// Counts measurements.
    struct Counting(u32);

    impl crate::TextSystem for Counting {
        fn measure(&mut self, text: &str, style: &TextStyle, max_width: f32) -> crate::TextMetrics {
            self.0 += 1;
            FakeText.measure(text, style, max_width)
        }

        fn draw(&mut self, _: &str, _: &TextStyle, _: Rect, _: f32, _: &mut dyn crate::GlyphSink) {}

        fn icon(&mut self, _: crate::Icon, _: Rect, _: f32, _: &mut dyn crate::GlyphSink) {}

        fn caret_stops(&mut self, text: &str, style: &TextStyle, out: &mut Vec<crate::CaretStop>) {
            FakeText.caret_stops(text, style, out);
        }
    }

    /// A wrapping row, children 10 apart, placed by `align` in their lines.
    fn wrapping(align: Align) -> Element<'static, ()> {
        Element::stack(Key(1)).style(Style {
            axis: Axis::Row,
            gap: 10.0,
            align,
            wrap: true,
            ..Style::default()
        })
    }

    fn kid(k: u64, (w, h, grow): (f32, f32, f32)) -> Element<'static, ()> {
        Element::stack(Key(k)).style(Style {
            min: Size { w, h },
            grow,
            ..Style::default()
        })
    }

    #[test]
    fn a_line_places_its_children_by_align_within_its_height() {
        // 100 wide: the 30 and 40 share a line 30 high; the 50 goes on a line of its own.
        let kids = [(30.0, 10.0, 0.0), (40.0, 30.0, 0.0), (50.0, 20.0, 0.0)];
        for (align, first) in [
            (Align::Start, Rect::new(0.0, 0.0, 30.0, 10.0)),
            (Align::Center, Rect::new(0.0, 10.0, 30.0, 10.0)),
            (Align::End, Rect::new(0.0, 20.0, 30.0, 10.0)),
            (Align::Stretch, Rect::new(0.0, 0.0, 30.0, 30.0)),
        ] {
            let mut ui = ui(100.0, 200.0);
            ui.build(|cx| {
                cx.add_with(wrapping(align), |cx| {
                    for (k, size) in (2..).zip(kids) {
                        cx.add(kid(k, size));
                    }
                });
            });
            ui.layout(&mut FakeText);
            assert_eq!(rect(&ui, &[1, 2]), first, "{align:?}");
            assert_eq!(rect(&ui, &[1, 3]), Rect::new(40.0, 0.0, 40.0, 30.0));
            // The second line starts a gap under the first, and is its own child's height.
            assert_eq!(
                rect(&ui, &[1, 4]),
                Rect::new(0.0, 40.0, 50.0, 20.0),
                "{align:?}"
            );
            assert_eq!(rect(&ui, &[1]).h, 60.0, "{align:?}");
        }
    }

    #[test]
    fn a_wrapping_row_in_a_row_is_as_wide_as_its_widest_line() {
        // In 300 px, five 100s 10 apart go two to a line: 210 wide, 3 lines.
        let mut ui = ui(300.0, 200.0);
        ui.build(|cx| {
            let row = Style {
                axis: Axis::Row,
                align: Align::Start,
                ..Style::default()
            };
            cx.add_with(Element::stack(Key(9)).style(row), |cx| {
                cx.add_with(wrapping(Align::Start), |cx| {
                    for k in 2..7 {
                        cx.add(kid(k, (100.0, 20.0, 0.0)));
                    }
                });
            });
        });
        ui.layout(&mut FakeText);
        assert_eq!(rect(&ui, &[9, 1]), Rect::new(0.0, 0.0, 210.0, 80.0));
        assert_eq!(rect(&ui, &[9, 1, 6]), Rect::new(0.0, 60.0, 100.0, 20.0));
    }

    #[test]
    fn a_glyph_isnt_stretched_on_its_line() {
        let mut ui = ui(200.0, 100.0);
        ui.build(|cx| {
            cx.add_with(wrapping(Align::Stretch), |cx| {
                cx.add(kid(2, (50.0, 40.0, 0.0)));
                cx.add(Element::glyph(Key(3), crate::Icon::Info).text_style(SMALL));
            });
        });
        ui.layout(&mut FakeText);
        assert_eq!(rect(&ui, &[1, 3]), Rect::new(60.0, 0.0, 12.5, 12.5));
    }

    #[test]
    fn a_wrapping_row_measures_each_child_once_a_layout() {
        // 40 words of 5 to 14 characters, 5 px each: about 9 lines in 300 px.
        const WORDS: [&str; 40] = [
            "alpha",
            "bravo",
            "charlie",
            "delta",
            "echo",
            "foxtrot",
            "golf",
            "hotel",
            "india",
            "juliett",
            "kilo",
            "lima",
            "mike",
            "november",
            "oscar",
            "papa",
            "quebec",
            "romeo",
            "sierra",
            "tango",
            "uniform",
            "victor",
            "whiskey",
            "xray",
            "yankee",
            "zulu",
            "temporary",
            "files",
            "windows",
            "update",
            "delivery",
            "optimization",
            "thumbnails",
            "recycle",
            "bin",
            "logs",
            "dumps",
            "caches",
            "prefetch",
            "installers",
        ];
        let mut ui = ui(300.0, 400.0);
        let page = |ui: &mut Ui<()>, text: &mut Counting| {
            ui.build(|cx| {
                cx.add_with(wrapping(Align::Center), |cx| {
                    for (k, w) in (10..).zip(WORDS) {
                        cx.add(Element::text(Key(k), w).text_style(SMALL));
                    }
                });
            });
            ui.layout(text);
        };
        let mut text = Counting(0);
        page(&mut ui, &mut text);
        assert_eq!(text.0, 40, "the first layout");
        let lines: std::collections::BTreeSet<u32> =
            (10..50).map(|k| rect(&ui, &[1, k]).y.to_bits()).collect();
        assert!(lines.len() > 5, "{} lines", lines.len());
        // A resize rewraps them, measuring each once more; an unchanged frame measures none.
        ui.set_viewport(Size { w: 200.0, h: 400.0 });
        page(&mut ui, &mut text);
        assert_eq!(text.0, 80, "the resize");
        page(&mut ui, &mut text);
        assert_eq!(text.0, 80, "an unchanged frame");
    }

    #[test]
    fn only_what_changed_is_measured_again() {
        let mut ui = ui(100.0, 100.0);
        let page = |ui: &mut Ui<()>, second: &str, text: &mut Counting| {
            ui.build(|cx| {
                cx.add(Element::text(Key(1), "first"));
                cx.add(Element::text(Key(2), second));
                cx.add(Element::text(Key(3), "third"));
                // Fixed in both directions: its text can't change its size.
                cx.add(Element::button(Key(4), "fixed", ()).style(fixed(50.0, 20.0)));
            });
            ui.layout(text);
        };
        let mut text = Counting(0);
        page(&mut ui, "second", &mut text);
        assert_eq!(text.0, 3);
        page(&mut ui, "second", &mut text);
        assert_eq!(text.0, 3);
        page(&mut ui, "changed", &mut text);
        assert_eq!(text.0, 4);
    }
}
