//! The retained tree's pieces: keys, node ids, roles, the per-frame [`Element`] description, and
//! the long-lived node behind it (TD-0009 §5.1).

use dpro_app::table::{Order, Tri};

use crate::{
    field::TextEdit,
    geom::{Insets, Rect, Size},
    scroll::{Axes, ScrollInfo},
    style::{Axis, Dim, Style},
    text::{Icon, TextStyle},
    theme::{
        Tone,
        tokens::{font, popup, radius},
    },
};

/// A node's identity among its siblings. Reconciling matches nodes by key, so a key must be
/// unique among siblings and stable across frames: a name, or a data row's id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Key(pub u64);

impl Key {
    /// A key from a name (FNV-1a of its bytes).
    #[must_use]
    #[allow(clippy::cast_lossless, reason = "u64::from isn't const")]
    pub const fn name(s: &str) -> Self {
        let b = s.as_bytes();
        let mut h = 0xcbf2_9ce4_8422_2325_u64;
        let mut i = 0;
        while i < b.len() {
            h ^= b[i] as u64;
            h = h.wrapping_mul(0x0100_0000_01b3);
            i += 1;
        }
        Self(h)
    }

    /// A key from a position or a data id, scrambled (splitmix64) so that ids and name hashes
    /// don't collide in practice.
    #[must_use]
    pub const fn index(i: u64) -> Self {
        let mut z = i.wrapping_add(0x9e37_79b9_7f4a_7c15);
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        Self(z ^ (z >> 31))
    }
}

/// A live node. Stable for the node's lifetime, so it can name the node to UI Automation; never
/// reused for another node.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NodeId {
    pub(crate) index: u32,
    pub(crate) generation: u32,
}

/// What a node is, for input and UI Automation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// Lays out its children; not interactive.
    Container,
    Label,
    /// Emits its message when pressed. May hold children (a table row).
    Button,
    /// Emits its message when toggled; the view owns the state.
    CheckBox,
    /// One line of editable text (`field.rs`); the view owns the value.
    Field,
    /// One of a [tab list](Group::Tabs)'s tabs: picked or not, and its message picks it.
    Tab,
    /// One of a [radio group](Group::Radios)'s options: picked or not, and its message picks it.
    Radio,
    /// How far a job has come, as a bar: a fraction from 0 to 1. Not interactive.
    Progress,
    /// A [menu](Element::menu)'s item, or a dropdown list's [option](Element::option): its
    /// message invokes or picks it. Hovering it focuses it, except in a
    /// [suggestion list](Group::Suggestions), whose options never take focus.
    MenuItem,
    /// A [dropdown](Element::combo): shows its value, and its message opens its list.
    ComboBox,
    /// A [line](Element::separator) between a menu's groups of items. Not interactive.
    Separator,
    /// A tooltip window's [text](Element::tooltip_text). Not interactive.
    Tooltip,
    /// A [data table](Element::table): a header of column headers over a scroll viewport of rows
    /// (`table.rs`). Not interactive itself.
    Grid,
    /// A table's row: focusable, the arrows move the current row, and its cells are its children.
    Row,
    /// A row's cell: its text, or its check box. Not interactive: a click goes to its row.
    Cell,
    /// A column's header: focusable, and a sortable one's message sorts by it.
    ColumnHeader,
}

impl Role {
    pub(crate) fn interactive(self) -> bool {
        matches!(
            self,
            Self::Button
                | Self::CheckBox
                | Self::Field
                | Self::Tab
                | Self::Radio
                | Self::MenuItem
                | Self::ComboBox
                | Self::Row
                | Self::ColumnHeader
        )
    }
}

/// A container whose items the arrow keys move through (TD-0009 §4.3): the whole group is one Tab
/// stop, which lands on its picked item (or its first), and Home and End go to its ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    /// [Tabs](Element::tab), in a row: Left and Right move focus and pick, wrapping.
    Tabs,
    /// [Radio buttons](Element::radio): every arrow key moves focus and picks, wrapping, as
    /// Windows' radio buttons do.
    Radios,
    /// Items the arrows move focus through along the container's axis, without picking or
    /// wrapping (a navigation rail): Enter or Space opens one.
    List,
    /// A [menu](Element::menu)'s items: Up and Down move focus, wrapping, as Windows menus do;
    /// Enter or Space invokes. A disabled item can be focused, not invoked.
    Menu,
    /// A dropdown list's [options](Element::options): Up and Down move focus without wrapping,
    /// and Enter or Space picks.
    Options,
    /// A table's rows (`table.rs`): one Tab stop, landing on the current row. The table moves
    /// the current row; focus follows it.
    Rows,
    /// A list box whose [options](Element::option) never take focus (TD-0009 A3.5 addition 7):
    /// the palette's results. Hover only paints; a click sends the option's message and keyboard
    /// focus stays where it was (the field). Tab skips it, and the field that drives it moves the
    /// highlight with its [step](Element::step). A client sees a list box of options, each placed
    /// among the options alone, so headers don't count.
    Suggestions,
    /// A [toolbar](Element::toolbar) (addition 8): one Tab stop; Left and Right move focus through
    /// its items without wrapping, and Home and End go to its ends. A client sees a toolbar.
    Toolbar,
    /// A custom title bar's caption buttons (TD-0009 A5.4): Tab skips them, as it does Windows'
    /// own title bars, whose keyboard path is Alt+Space and Alt+F4. A click and UI Automation's
    /// Invoke work as on any button. A client sees the buttons alone, in the title bar.
    Caption,
}

/// How a node is painted, in theme tokens only (doc 05 §4). Changing it repaints the node; it never
/// changes layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Look {
    /// The background, if any.
    pub fill: Option<Tone>,
    /// A one-pixel border inside the edge, if any.
    pub border: Option<Tone>,
    pub radius: Radius,
    /// The color of the node's text.
    pub ink: Tone,
}

impl Look {
    /// Nothing but primary text.
    pub const PLAIN: Self = Self {
        fill: None,
        border: None,
        radius: Radius::None,
        ink: Tone::Text,
    };

    /// The primary button (doc 05; artboard 06): the accent, text on it. Give it semibold text.
    pub const PRIMARY: Self = Self {
        fill: Some(Tone::Accent),
        border: None,
        radius: Radius::Control,
        ink: Tone::OnAccent,
    };

    /// A secondary button: the quiet control layer (`layer.control` on glass) in a hairline.
    pub const SECONDARY: Self = Self {
        fill: Some(Tone::Subtle),
        border: Some(Tone::Border),
        radius: Radius::Control,
        ink: Tone::Text,
    };

    /// A danger button, as Hold to apply is: the danger color, text on it. Give it semibold text.
    pub const DANGER: Self = Self {
        fill: Some(Tone::Danger),
        border: None,
        radius: Radius::Control,
        ink: Tone::OnAccent,
    };

    /// The outlined danger button (TD-0009 §12 item 10, decision #45): danger text in
    /// `danger.border`, danger at 30 %, on whatever is under it. A danger action that isn't the
    /// page's main one. The border is as faint as a secondary button's hairline; the text says
    /// what the control is.
    pub const DANGER_OUTLINE: Self = Self {
        fill: None,
        border: Some(Tone::DangerBorder),
        radius: Radius::Control,
        ink: Tone::Danger,
    };

    /// A button that is only its text until hovered or pressed (caption buttons, icon buttons).
    pub const SUBTLE: Self = Self {
        fill: None,
        border: None,
        radius: Radius::Control,
        ink: Tone::Text,
    };

    /// Artboard 08's segmented tab list: the tabs on a quiet track (ink at 6 %).
    pub const TABS: Self = Self {
        fill: Some(Tone::Hover),
        border: None,
        radius: Radius::Control,
        ink: Tone::Text,
    };

    /// A tab not picked: secondary text on the track.
    pub const TAB: Self = Self {
        fill: None,
        border: None,
        radius: Radius::Control,
        ink: Tone::TextSecondary,
    };

    /// The picked tab: a surface in a hairline (the canvas's raised segment), in primary text.
    /// Give it semibold text. High contrast shows the pick as a highlight ([`Tone::Segment`],
    /// TD-0009 A4.5).
    pub const TAB_SELECTED: Self = Self {
        fill: Some(Tone::Segment),
        border: Some(Tone::Border),
        radius: Radius::Control,
        ink: Tone::Text,
    };
}

impl Default for Look {
    fn default() -> Self {
        Self::PLAIN
    }
}

/// A corner radius token.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Radius {
    #[default]
    None,
    /// Badges and check boxes.
    Small,
    Control,
    Card,
    /// Drawers and dialogs.
    Drawer,
    /// Half the node's shorter side (TD-0009 A3.5 addition 2): the target pill, dots, and the
    /// ends of a job's bar.
    Pill,
}

impl Radius {
    /// In logical pixels, on a box `size` big: a pill's is half its shorter side, so its ends
    /// are half circles (a square box makes a circle); the others are fixed tokens.
    #[must_use]
    pub const fn logical(self, size: Size) -> f32 {
        match self {
            Self::None => 0.0,
            Self::Small => radius::SMALL,
            Self::Control => radius::CONTROL,
            Self::Card => radius::CARD,
            Self::Drawer => radius::DRAWER,
            Self::Pill => size.w.min(size.h).max(0.0) / 2.0,
        }
    }
}

/// One node as a view describes it for this frame. Cheap: the text is borrowed from the
/// view-model and copied only when it changed.
#[derive(Debug)]
pub struct Element<'s, M> {
    pub(crate) key: Key,
    pub(crate) role: Role,
    pub(crate) style: Style,
    pub(crate) text: &'s str,
    pub(crate) text_style: TextStyle,
    pub(crate) look: Look,
    pub(crate) msg: Option<M>,
    pub(crate) check: Tri,
    pub(crate) enabled: bool,
    pub(crate) selected: Option<bool>,
    /// Its [tooltip](Self::tooltip), empty for none.
    pub(crate) tip: &'s str,
    /// Popup state few nodes have, as [`rare`] flags: a tooltip, a context menu, whether what it
    /// opens is open. Building a node with none tests this one byte and skips the rest.
    pub(crate) rare: u8,
    /// What only its role describes.
    pub(crate) extra: Extra<'s, M>,
    /// Its heading level or landmark, and what [`a11y_text`](Self::a11y_text) is (TD-0009 A4.5),
    /// which few elements have: zero on the rest. One byte, in the struct's padding.
    pub(crate) a11y: A11yProps,
    /// Its shortcut, its region's kind or a description beside its tooltip, as
    /// [`a11y`](Self::a11y) says. An `Option`, whose `None` an element sets in one store.
    pub(crate) a11y_text: Option<&'s str>,
}

/// [`Element::rare`]'s flags, which a node keeps as they were last built. (Measured on the shell
/// fixture: as separate fields compared for every node, rebuilding a view in which nothing changed
/// cost 9.5 % more.)
pub(crate) mod rare {
    /// A [context](super::Element::context) request on it, or inside it, asks for the model's menu.
    pub(crate) const CONTEXT: u8 = 1;
    /// It opens a popup (a dropdown, a menu button), so a client sees whether it's open.
    pub(crate) const EXPANDABLE: u8 = 2;
    /// What it opens is open.
    pub(crate) const EXPANDED: u8 = 4;
    /// It has a [tooltip](super::Element::tooltip).
    pub(crate) const TIP: u8 = 8;
    /// It's a [scroll viewport](super::Element::scroll) along x, along y (TD-0009 A2).
    pub(crate) const SCROLL_X: u8 = 16;
    pub(crate) const SCROLL_Y: u8 = 32;
    pub(crate) const SCROLL: u8 = SCROLL_X | SCROLL_Y;
    /// Its `tip` is a [description](super::Element::describe) and shows no tooltip (TD-0009
    /// A3.5 addition 4).
    pub(crate) const DESC: u8 = 64;
    /// A node's flag, never an element's, whose bit 128 stays free: its side slot holds A4.5's
    /// properties (`a11y.rs`). In these flags, an update tests it with them at no cost.
    pub(crate) const PROPS: u8 = 128;

    /// Whether what a node with flags `r` opens is open; `None` if it opens nothing.
    pub(crate) const fn expanded(r: u8) -> Option<bool> {
        if r & EXPANDABLE == 0 {
            None
        } else {
            Some(r & EXPANDED != 0)
        }
    }

    /// The flags of a node that opens a popup, open if `open`.
    pub(crate) const fn expandable(r: u8, open: bool) -> u8 {
        let r = r & !EXPANDED | EXPANDABLE;
        if open { r | EXPANDED } else { r }
    }
}

/// What only some roles describe. One at a time, so an [`Element`] carries one field for all of
/// them, and building a node of any other role skips them all.
#[derive(Debug)]
pub(crate) enum Extra<'s, M> {
    None,
    /// A field's accessible name, what it shows while it's empty, its edits as the view's
    /// messages (`None` for a read-only field), and what Up (`true`, more) and Down send
    /// (TD-0009 A3.5 addition 6).
    Field {
        label: &'s str,
        placeholder: &'s str,
        on_edit: Option<fn(TextEdit) -> M>,
        step: Option<fn(bool) -> M>,
    },
    /// A container whose items the arrow keys move through.
    Group(Group),
    /// A progress bar's fraction, 0 to 1.
    Progress(f32),
    /// What UI Automation's Invoke sends for a [hold](Element::hold) button, instead of its
    /// message.
    Hold(fn() -> M),
    /// A dropdown's accessible name, and what Up and Down send while it's closed: the next
    /// option (`true`) or the one before.
    Combo {
        label: &'s str,
        step: Option<fn(bool) -> M>,
    },
    /// A column header's sort: by its column, which way, or not.
    Sort(Option<Order>),
    /// A menu item that's a check item: its [`check`](Element::check) shows, and a client sees
    /// a menu check box.
    Check,

    /// A [glyph](Element::glyph)'s icon (TD-0009 A3.5 addition 1): its node's value
    /// ([`glyph_value`]).
    Glyph(Icon),

    /// A [live region](Element::live)'s politeness (A3.5 addition 5, A4.5).
    Live(Live),

    /// A container whose children are [presentational](Element::presentation): its node's value
    /// ([`PRESENTATION`]).
    Presentation,

    /// A two-line table cell's first line's length in its text (TD-0009 A3.5 (10), slice 6b): its
    /// node's value ([`lines_value`](crate::table::lines_value)).
    Lines(u32),
    /// A [scope](Element::scope) and what Esc sends to it (A3.5 addition 10, slice 6d).
    Scope {
        on_escape: Option<fn() -> M>,
    },
    /// A [dialog](Element::dialog) (TD-0009 A3.5 addition 12): its node's value ([`DIALOG`]).
    Dialog,
}

/// A [dialog](Element::dialog)'s value, as a presentation container's is: a container has no
/// other.
pub(crate) const DIALOG: f32 = 2.0;

/// A check item's value ([`Element::menu_check`]): its node's `value`, as a column header's sort
/// is its.
pub(crate) const CHECK_ITEM: f32 = 1.0;

/// A [presentation](Element::presentation) container's value, as a check item's is: a container
/// has no other.
pub(crate) const PRESENTATION: f32 = 1.0;

/// A [glyph](Element::glyph)'s icon as its node's `value`, as a check item's is: one more than
/// its place in [`Icon::ALL`], so no glyph's is 0. A label has no other value, and a new icon
/// changes the value, which repaints the glyph.
pub(crate) fn glyph_value(icon: Icon) -> f32 {
    // `Icon::ALL` lists the icons in declaration order, so the discriminant is the place.
    f32::from(icon as u8 + 1)
}

// Copy whatever `M` is: it holds no `M`, only functions that make one, so building a node drops
// nothing of it (measured on the shell fixture: with an `M` here, rebuilding a view in which
// nothing changed cost 7 % more).
impl<M> Clone for Extra<'_, M> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<M> Copy for Extra<'_, M> {}

impl<'s, M> Element<'s, M> {
    pub(crate) fn new(key: Key, role: Role, text: &'s str, msg: Option<M>) -> Self {
        Self {
            key,
            role,
            style: Style::default(),
            text,
            text_style: TextStyle::default(),
            look: Look::PLAIN,
            msg,
            check: Tri::Off,
            enabled: true,
            selected: None,
            tip: "",
            rare: 0,
            extra: Extra::None,
            a11y: A11yProps::NONE,
            a11y_text: None,
        }
    }

    /// A container for children.
    #[must_use]
    pub fn stack(key: Key) -> Self {
        Self::new(key, Role::Container, "", None)
    }

    /// A data table (TD-0009 A2): give it to [`Cx::table`](crate::Cx::table), which builds its
    /// header of column headers and its scroll viewport of rows. Give it a height (fixed, a max,
    /// or grown into its parent): only the rows in view are built, and it has no natural height
    /// short of all of them. [Name](Self::name) it, for assistive technology.
    #[must_use]
    pub fn table(key: Key) -> Self {
        Self::new(key, Role::Grid, "", None)
    }

    /// A scroll viewport (TD-0009 A2): a container whose children scroll along `axes` when they
    /// don't fit it, clipped to it. The wheel, its bar, Page Up, Page Down, Ctrl+Home and Ctrl+End
    /// scroll it, and focus moving into it scrolls the focused node into view. With no tab stop
    /// inside, it's one itself and its arrows scroll it: name it then, for assistive technology.
    /// Give it a size along `axes` (fixed, a max, or grown into its parent), or it's as big as its
    /// content and never scrolls.
    #[must_use]
    pub fn scroll(key: Key, axes: Axes) -> Self {
        Self {
            rare: axes.flags(),
            ..Self::stack(key)
        }
    }

    /// A container for [tabs](Self::tab), in a row: one Tab stop, Left and Right pick
    /// ([`Group::Tabs`]). Name it.
    #[must_use]
    pub fn tabs(key: Key) -> Self {
        Self {
            extra: Extra::Group(Group::Tabs),
            style: Style {
                axis: Axis::Row,
                ..Style::default()
            },
            ..Self::stack(key)
        }
    }

    /// A container for [radio buttons](Self::radio): one Tab stop, the arrow keys pick
    /// ([`Group::Radios`]). Name it.
    #[must_use]
    pub fn radios(key: Key) -> Self {
        Self {
            extra: Extra::Group(Group::Radios),
            ..Self::stack(key)
        }
    }

    /// A container for [selectable](Self::selected) buttons, a navigation rail's pages: one Tab
    /// stop, the arrow keys move focus along its axis, Enter or Space opens ([`Group::List`]).
    /// Name it.
    #[must_use]
    pub fn list(key: Key) -> Self {
        Self {
            extra: Extra::Group(Group::List),
            ..Self::stack(key)
        }
    }

    /// A menu (TD-0009 A1): the content of a menu popup, a column of
    /// [items](Self::menu_item) and [separators](Self::separator). It's one Tab stop, and Up and
    /// Down move through its items, wrapping ([`Group::Menu`]). The surface in a hairline,
    /// padded; the window's corners are DWM's. It fills its window's height, and scrolls when
    /// its items are taller.
    #[must_use]
    pub fn menu(key: Key) -> Self {
        Self {
            extra: Extra::Group(Group::Menu),
            style: Style {
                padding: Insets::all(popup::PADDING),
                // The window is the items' height, or at most `popup::MAX_HEIGHT` of the work
                // area: growing to it, the menu is its viewport, and taller items scroll (A2.4).
                grow: 1.0,
                ..Style::default()
            },
            look: POPUP,
            rare: rare::SCROLL_Y,
            ..Self::stack(key)
        }
    }

    /// A menu item; `msg` invokes it, from a click, Enter, Space or UI Automation's Invoke, and
    /// the host closes the menu after. Hovering it focuses it. Disabled, it can still be focused
    /// from the keyboard, and [tooltip](Self::tooltip) text can say why it's disabled. With
    /// children (its label and its accelerator), `label` is only its accessible name.
    #[must_use]
    pub fn menu_item(key: Key, label: &'s str, msg: M) -> Self {
        Self {
            style: item_style(),
            look: Look {
                radius: Radius::Small,
                ..Look::PLAIN
            },
            ..Self::new(key, Role::MenuItem, label, Some(msg))
        }
    }

    /// A menu's check item, `on` or not: a check shows beside it, and `msg` toggles it. Every
    /// label in a menu that has one starts past the checks, lined up.
    #[must_use]
    pub fn menu_check(key: Key, label: &'s str, on: bool, msg: M) -> Self {
        Self {
            check: if on { Tri::On } else { Tri::Off },
            extra: Extra::Check,
            ..Self::menu_item(key, label, msg)
        }
    }

    /// A hairline between a menu's groups of items, 4 px from each.
    #[must_use]
    pub fn separator(key: Key) -> Self {
        Self {
            style: Style {
                height: Dim::Fixed(popup::SEPARATOR),
                ..Style::default()
            },
            ..Self::new(key, Role::Separator, "", None)
        }
    }

    /// A dropdown's list: the content of a list popup, a column of [options](Self::option).
    /// It's one Tab stop, Up and Down move focus without wrapping, and Enter or Space picks
    /// ([`Group::Options`]). Looks as a [menu](Self::menu) does.
    #[must_use]
    pub fn options(key: Key) -> Self {
        Self {
            extra: Extra::Group(Group::Options),
            ..Self::menu(key)
        }
    }

    /// One of a dropdown list's options, `selected` (the value now) or not; `msg` picks it, and
    /// the host closes the list after. Give the selected one [`Tone::Selected`] if it should show.
    #[must_use]
    pub fn option(key: Key, label: &'s str, selected: bool, msg: M) -> Self {
        Self {
            selected: Some(selected),
            ..Self::menu_item(key, label, msg)
        }
    }

    /// A dropdown (UI Automation's combo box), showing `value` with a chevron at its end and
    /// named `label`; `msg` asks the model to open its list, from a click, Enter, Space, Alt+Down,
    /// F4 or UI Automation's Expand. `expanded` says whether the list is open. Up and Down change
    /// the value without opening it once given a [step](Self::step).
    #[must_use]
    pub fn combo(key: Key, label: &'s str, value: &'s str, expanded: bool, msg: M) -> Self {
        Self {
            extra: Extra::Combo { label, step: None },
            rare: rare::expandable(0, expanded),
            style: item_style(),
            look: Look::SECONDARY,
            ..Self::new(key, Role::ComboBox, value, Some(msg))
        }
    }

    /// What Up and Down send instead of passing on:
    /// - while a [dropdown](Self::combo) is closed and focused, `step(true)` on Down for the next
    ///   option, `step(false)` on Up for the one before;
    /// - while a [field](Self::field) is focused, `step(true)` on Up for more (a number's next
    ///   value, a list's highlight moving up), `step(false)` on Down for less (TD-0009 A3.5
    ///   addition 6). Page Up and Page Down still pass on.
    ///
    /// Other roles ignore it.
    #[must_use]
    pub fn step(mut self, on_step: fn(bool) -> M) -> Self {
        if let Extra::Combo { step, .. } | Extra::Field { step, .. } = &mut self.extra {
            *step = Some(on_step);
        }
        self
    }

    /// A tooltip window's text, in caption type, wrapping at
    /// [`TIP_MAX_W`](crate::tokens::popup::TIP_MAX_W): what the host shows for
    /// [`Ui::tooltip`](crate::Ui::tooltip).
    #[must_use]
    pub fn tooltip_text(key: Key, text: &'s str) -> Self {
        Self {
            style: Style {
                padding: Insets::xy(popup::TIP_PAD_X, popup::TIP_PAD_Y),
                max: Size {
                    w: popup::TIP_MAX_W,
                    h: f32::INFINITY,
                },
                ..Style::default()
            },
            text_style: TextStyle {
                size: font::CAPTION,
                wrap: true,
                ..TextStyle::default()
            },
            look: POPUP,
            ..Self::new(key, Role::Tooltip, text, None)
        }
    }

    /// A tab in a [tab list](Self::tabs), `selected` or not; `msg` picks it, from a click,
    /// Enter, Space, the arrow keys or UI Automation's Select. The view chooses its look
    /// ([`Look::TAB`], [`Look::TAB_SELECTED`]).
    #[must_use]
    pub fn tab(key: Key, label: &'s str, selected: bool, msg: M) -> Self {
        Self {
            selected: Some(selected),
            look: Look::TAB,
            ..Self::new(key, Role::Tab, label, Some(msg))
        }
    }

    /// A radio button in a [radio group](Self::radios), `selected` or not; `msg` picks it, as
    /// for a [tab](Self::tab). Drawn as a circle a line high, then its label.
    #[must_use]
    pub fn radio(key: Key, label: &'s str, selected: bool, msg: M) -> Self {
        Self {
            selected: Some(selected),
            ..Self::new(key, Role::Radio, label, Some(msg))
        }
    }

    /// A progress bar, `fraction` (0 to 1, clamped) of the way: a pill-shaped track as wide and
    /// high as its style makes it, filled from the start in the accent. Name it; UI Automation
    /// reads it as a range value from 0 to 100.
    #[must_use]
    pub fn progress(key: Key, fraction: f32) -> Self {
        Self {
            extra: Extra::Progress(if fraction.is_nan() {
                0.0
            } else {
                fraction.clamp(0.0, 1.0)
            }),
            ..Self::new(key, Role::Progress, "", None)
        }
    }

    /// Makes a button a hold button (TD-0009 §5.2, doc 05 §4): its message is sent only after a
    /// continuous press of [`motion::HOLD_MS`](crate::tokens::motion::HOLD_MS), by the pointer
    /// held on it, or Enter or Space held while it has focus, timed on the frame clock. Letting
    /// go earlier sends nothing. While held, it fills from its start toward its end. UI
    /// Automation's Invoke, which can't hold, sends `invoke()` instead: the typed confirmation
    /// (§8). For danger buttons ([`Look::DANGER`]); other roles ignore it.
    #[must_use]
    pub fn hold(mut self, invoke: fn() -> M) -> Self {
        if self.role == Role::Button {
            self.extra = Extra::Hold(invoke);
        }
        self
    }

    #[must_use]
    pub fn text(key: Key, text: &'s str) -> Self {
        Self::new(key, Role::Label, text, None)
    }

    /// Shows `label` when it has no children; with children (a row), `label` is its accessible
    /// name.
    #[must_use]
    pub fn button(key: Key, label: &'s str, msg: M) -> Self {
        Self {
            look: Look {
                radius: Radius::Control,
                ..Look::PLAIN
            },
            ..Self::new(key, Role::Button, label, Some(msg))
        }
    }

    #[must_use]
    pub fn toggle(key: Key, label: &'s str, state: Tri, msg: M) -> Self {
        Self {
            check: state,
            ..Self::new(key, Role::CheckBox, label, Some(msg))
        }
    }

    /// A one-line text field showing `value`. Each edit reaches the view as `on_edit(edit)`; the
    /// view applies it to its copy ([`TextEdit::apply`]) and passes the result as `value` next
    /// frame. Give it a [name](Self::name) for assistive technology, a
    /// [placeholder](Self::placeholder) if it's empty at first, and a [step](Self::step) if Up and
    /// Down change its value.
    #[must_use]
    pub fn field(key: Key, value: &'s str, on_edit: fn(TextEdit) -> M) -> Self {
        Self {
            extra: Extra::Field {
                label: "",
                placeholder: "",
                on_edit: Some(on_edit),
                step: None,
            },
            // A text box: a surface inside a border.
            look: Look {
                fill: Some(Tone::Surface),
                border: Some(Tone::Border),
                radius: Radius::Control,
                ..Look::PLAIN
            },
            ..Self::new(key, Role::Field, value, None)
        }
    }

    /// A field whose text can be selected and copied, but not changed.
    #[must_use]
    pub fn read_only(mut self) -> Self {
        if let Extra::Field { on_edit, .. } = &mut self.extra {
            *on_edit = None;
        }
        self
    }

    /// What a field shows, in secondary text, while it's empty; UI Automation's help text then.
    #[must_use]
    pub fn placeholder(mut self, text: &'s str) -> Self {
        if let Extra::Field { placeholder, .. } = &mut self.extra {
            *placeholder = text;
        }
        self
    }

    /// The message Enter sends while the field has focus (a palette runs its command).
    #[must_use]
    pub fn submit(mut self, msg: M) -> Self {
        self.msg = Some(msg);
        self
    }

    // The setters assign a field of `self` rather than build `Self { field, ..self }`, which
    // copied the whole element for every call (measured on the shell fixture: 20 Ir a `look`).

    #[must_use]
    pub fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    #[must_use]
    pub fn text_style(mut self, text_style: TextStyle) -> Self {
        self.text_style = text_style;
        self
    }

    #[must_use]
    pub fn look(mut self, look: Look) -> Self {
        self.look = look;
        self
    }

    /// A disabled node takes no input and no focus.
    #[must_use]
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Makes the node an item of a set the user picks from (a table row, a rail page), currently
    /// picked or not: UI Automation's selection item. The view still chooses its look.
    #[must_use]
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = Some(selected);
        self
    }

    /// The accessible name of a container, which draws no text ("Pages" for a rail, a table's
    /// title), or of a field, whose text is its value. Labels and buttons are named by their text.
    #[must_use]
    pub fn name(mut self, name: &'s str) -> Self {
        match &mut self.extra {
            Extra::Field { label, .. } | Extra::Combo { label, .. } => *label = name,
            _ => self.text = name,
        }
        self
    }

    /// Text the toolkit shows in a tooltip while the pointer rests on the node, or at once when
    /// the keyboard focuses it ([`Ui::tooltip`](crate::Ui::tooltip)); assistive technology reads
    /// it as the node's description, whether it shows or not. A command's label and its
    /// accelerator, or why it's disabled. Disabled nodes show theirs too. A
    /// [description](Self::describe), given before or after, is the description instead, and
    /// the tooltip still shows, unless the node also has a [shortcut](Self::shortcut).
    #[must_use]
    pub fn tooltip(mut self, text: &'s str) -> Self {
        if self.rare & rare::DESC != 0 {
            // A description alone is kept where the tooltip goes: it moves beside it if there's
            // room, and otherwise wins over it (A3.5 addition 4).
            if text.is_empty() || self.a11y.text().is_some() {
                return self;
            }
            self.a11y_text = Some(self.tip);
            self.a11y = self.a11y.with_text(Some(A11yText::Description));
            self.rare &= !rare::DESC;
        }
        self.tip = text;
        self.rare = if text.is_empty() {
            self.rare & !rare::TIP
        } else {
            self.rare | rare::TIP
        };
        self
    }

    /// A context request (a right-click, Shift+F10, the Menu key) on this node or inside it
    /// focuses it, picks it if it's [selectable](Self::selected), and asks the model for its
    /// context menu (`Model::context_menu`).
    #[must_use]
    pub fn context(mut self) -> Self {
        self.rare |= rare::CONTEXT;
        self
    }

    /// Says whether the popup this node opens is open (a menu button): UI Automation's
    /// `ExpandCollapse`. A [dropdown](Self::combo) has it already.
    #[must_use]
    pub fn expanded(mut self, expanded: bool) -> Self {
        self.rare = rare::expandable(self.rare, expanded);
        self
    }
}

// The toolkit additions of TD-0009 A3.5 (1–9) and A4's slice 7a, which slice 6a lands. Each of the
// slice's three tracks fills its own block below: the planned API is in place, and each stub
// does what its comment says until its track lands.

/// Slice 6a's layout track: glyphs (A3.5 addition 1).
impl<M> Element<'_, M> {
    /// An icon-font glyph in its look's ink, drawn by [`TextSystem::icon`](crate::TextSystem::icon)
    /// at its text style's size: a line-high square, which a stretching parent doesn't stretch.
    /// Unnamed, it's decoration and hidden from assistive technology, as an empty label is;
    /// [named](Self::name), a client sees an image of that name, and the name never shows.
    #[must_use]
    pub fn glyph(key: Key, icon: Icon) -> Self {
        Self {
            extra: Extra::Glyph(icon),
            ..Self::new(key, Role::Label, "", None)
        }
    }
}

/// Slice 6a's input track: toolbars and suggestion lists (A3.5 additions 7 and 8). A field's
/// [step](Self::step) is its addition 6.
impl<M> Element<'_, M> {
    /// A toolbar, in a row: one Tab stop, Left and Right move focus through its items without
    /// wrapping (along whichever axis its style gives it), Home and End go to its ends
    /// ([`Group::Toolbar`]). Name it when a page can show more than one.
    #[must_use]
    pub fn toolbar(key: Key) -> Self {
        Self {
            extra: Extra::Group(Group::Toolbar),
            style: Style {
                axis: Axis::Row,
                ..Style::default()
            },
            ..Self::stack(key)
        }
    }

    /// A custom title bar's caption buttons, in a row, which Tab skips ([`Group::Caption`]).
    #[must_use]
    pub fn caption_buttons(key: Key) -> Self {
        Self {
            extra: Extra::Group(Group::Caption),
            style: Style {
                axis: Axis::Row,
                ..Style::default()
            },
            ..Self::stack(key)
        }
    }

    /// A list of suggestions under a field (the palette's results): [options](Self::option)
    /// that never take focus, so the field keeps it while one is highlighted
    /// ([`Group::Suggestions`]). Hovering one only paints it, a click sends its message, and Tab
    /// skips the list. Name it; the field that drives it stays the Tab stop, and its
    /// [step](Self::step) moves the highlight.
    #[must_use]
    pub fn suggestions(key: Key) -> Self {
        Self {
            extra: Extra::Group(Group::Suggestions),
            ..Self::stack(key)
        }
    }
}

/// Slice 6a's a11y track: A4.5's element properties (A3.5 additions 4 and 5, and A4's slice 7a).
/// Text is borrowed, as every element string is, so building a view allocates nothing.
impl<'s, M> Element<'s, M> {
    /// The accessible description (UI Automation's `FullDescription`) without a tooltip: what a
    /// badge's word means, a clickable card's value and detail, how to hold a hold button. It wins
    /// over a [tooltip](Self::tooltip)'s text, which is the description otherwise (A1). A node
    /// with a tooltip still shows it, given before or after (a disabled card's reason), unless
    /// it also has a [shortcut](Self::shortcut); one without shows none. Empty, it changes
    /// nothing.
    ///
    /// Without a tooltip, it's kept where a tooltip would be, flagged so that nothing shows (A3.5
    /// addition 4). Beside one, it's kept in [`Element::a11y_text`], which a shortcut takes
    /// first: the description then wins over the tooltip, as it would alone.
    #[must_use]
    pub fn describe(mut self, text: &'s str) -> Self {
        if text.is_empty() {
            return self;
        }
        if self.rare & rare::TIP != 0
            && matches!(self.a11y.text(), None | Some(A11yText::Description))
        {
            self.a11y_text = Some(text);
            self.a11y = self.a11y.with_text(Some(A11yText::Description));
        } else {
            self.tip = text;
            self.rare = self.rare & !rare::TIP | rare::DESC;
        }
        self
    }

    /// Puts `text`, a shortcut or a region's kind, in [`Element::a11y_text`]. A description
    /// there moves to `tip` and wins over the tooltip, so a client still reads it.
    fn set_a11y_text(&mut self, what: A11yText, text: &'s str) {
        if self.a11y.text() == Some(A11yText::Description) {
            self.tip = self.a11y_text.unwrap_or_default();
            self.rare = self.rare & !rare::TIP | rare::DESC;
        }
        self.a11y_text = Some(text);
        self.a11y = self.a11y.with_text(Some(what));
    }

    /// Makes a label, or a named container, a live region: a client announces its text when it
    /// appears or changes, without a focus move (TD-0009 §4.4, A4.4). Toasts and status lines are
    /// polite; a failure that comes unbidden is assertive. [`Live::Off`] makes it no live region.
    ///
    /// Other roles ignore it, as do a glyph and a container whose arrow keys move through its
    /// items.
    #[must_use]
    pub fn live(mut self, live: Live) -> Self {
        if matches!(self.role, Role::Label | Role::Container)
            && matches!(self.extra, Extra::None | Extra::Live(_))
        {
            self.extra = Extra::Live(live);
        }
        self
    }

    /// Makes a label a heading at `level`, 1 to 9: a page's title is 1, its sections' and cards'
    /// titles 2 (A4.4). A level outside them is clamped, so 0 is 1. A client reads the label's
    /// text as the heading's name.
    ///
    /// Other roles ignore it: a button, a card that's a button included, can't hold a heading.
    #[must_use]
    pub fn heading(mut self, level: u8) -> Self {
        if self.role == Role::Label {
            self.a11y = self.a11y.with_place(level.clamp(1, 9));
        }
        self
    }

    /// Makes a plain container a landmark that a screen reader jumps to (A4.4): the rail's is
    /// [`Landmark::Navigation`], the page [`Landmark::Main`] named by its title. Give it a
    /// [name](Self::name): a [region](Landmark::Region) without one is no landmark. A client
    /// sees the landmark in place of the group the container would be.
    ///
    /// A list, toolbar or tab list that is a landmark goes inside a plain container that
    /// carries the landmark, as a web `<nav>` holds a `<ul>`: it keeps its role, so a screen
    /// reader reads an item's place in it ("3 of 12"). Given to a container with a role of its
    /// own (one whose arrow keys move through its items), the landmark isn't applied, and a
    /// debug build asserts when a client reads the tree.
    ///
    /// Other roles ignore it.
    #[must_use]
    pub fn landmark(mut self, landmark: Landmark<'s>) -> Self {
        if self.role == Role::Container {
            let (place, kind) = match landmark {
                Landmark::Main => (LandmarkKind::Main, ""),
                Landmark::Navigation => (LandmarkKind::Navigation, ""),
                Landmark::Search => (LandmarkKind::Search, ""),
                Landmark::Region { kind } => (LandmarkKind::Region, kind),
            };
            self.a11y = self.a11y.with_place(place.place());
            if !kind.is_empty() {
                self.set_a11y_text(A11yText::Kind, kind);
            } else if self.a11y.text() == Some(A11yText::Kind) {
                self.a11y_text = None;
                self.a11y = self.a11y.with_text(None);
            }
        }
        self
    }

    /// The keys that run this command, as the command registry displays them ("Ctrl+K"): UI
    /// Automation's `AcceleratorKey` (A4.5, patch 10). Empty, it changes nothing.
    ///
    /// A container ignores it: it runs no command.
    #[must_use]
    pub fn shortcut(mut self, keys: &'s str) -> Self {
        if !keys.is_empty() && self.role != Role::Container {
            self.set_a11y_text(A11yText::Shortcut, keys);
        }
        self
    }
}

/// Slice 6a's settings rows (A3.5 (15)): text that names and describes a control beside it.
impl<M> Element<'_, M> {
    /// Makes a container's children presentational, as a check box's are (A3.5 addition 9):
    /// they're left out of the accessibility tree, because a control beside them is named and
    /// described by the same words, so they're read once. A settings row's label and
    /// description.
    ///
    /// Other roles ignore it, as does a container whose arrow keys move through its items or
    /// that's a live region.
    #[must_use]
    pub(crate) fn presentation(mut self) -> Self {
        if self.role == Role::Container && matches!(self.extra, Extra::None) {
            self.extra = Extra::Presentation;
        }
        self
    }
}

/// Slice 6c's dialogs (A3.5 addition 12).
impl<'s, M> Element<'s, M> {
    /// A dialog named `name`: a container a client sees as a window that is a dialog (UI
    /// Automation's Window with `IsDialog`), whose adapter raises `WindowOpened` when it
    /// appears. The command palette and the dialog frame are one; give it a
    /// [description](Self::describe) for what a screen reader reads with its name.
    #[must_use]
    pub fn dialog(key: Key, name: &'s str) -> Self {
        Self {
            extra: Extra::Dialog,
            ..Self::stack(key)
        }
        .name(name)
    }
}

/// [`Element::a11y`]: A4.5's properties that few elements have, in one byte beside
/// [`Element::a11y_text`]. A heading's level or a landmark, and what that text is; zero for
/// none, so building a node tests this byte with its [`rare`] flags. The node keeps a copy in
/// its side slot.
///
/// The byte and one string, rather than A4.5's `Option<A11yProps>` of strings: the byte fits the
/// element's padding, so an element pays 16 bytes for them. (Measured on the shell fixture,
/// `interact::event.unchanged` in C1: 115,040 Ir before slice 6a's a11y track; 119,081 with an
/// `Option` of three strings and two bytes, 56 bytes on every element, tested on its own; 116,272
/// with this byte tested with the `rare` flags and one string.) An element holds one string: a
/// container's region kind, or a shortcut or a description beside a tooltip. A shortcut takes it
/// from a description, which then wins over the tooltip, as it would alone (A3.5 addition 4).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct A11yProps(u8);

impl A11yProps {
    pub(crate) const NONE: Self = Self(0);
    /// The low four bits: a label's heading level, 1 to 9, or a container's landmark,
    /// [`LandmarkKind::place`]. A node is one or the other.
    const PLACE: u8 = 0x0f;
    /// Bits 4 and 5: what [`Element::a11y_text`] is, [`A11yText::bits`].
    const TEXT: u8 = 0x30;

    pub(crate) const fn is_none(self) -> bool {
        self.0 == 0
    }

    /// Zero for none, so the reconciler tests them with the [`rare`] flags at once.
    pub(crate) const fn bits(self) -> u8 {
        self.0
    }

    /// Its heading level, 1 to 9; 0 for none.
    pub(crate) const fn heading(self) -> u8 {
        let place = self.0 & Self::PLACE;
        if place < LandmarkKind::Main.place() {
            place
        } else {
            0
        }
    }

    pub(crate) const fn landmark(self) -> Option<LandmarkKind> {
        let place = self.0 & Self::PLACE;
        if place == LandmarkKind::Main.place() {
            Some(LandmarkKind::Main)
        } else if place == LandmarkKind::Navigation.place() {
            Some(LandmarkKind::Navigation)
        } else if place == LandmarkKind::Search.place() {
            Some(LandmarkKind::Search)
        } else if place == LandmarkKind::Region.place() {
            Some(LandmarkKind::Region)
        } else {
            None
        }
    }

    /// What [`Element::a11y_text`] is, if anything.
    pub(crate) const fn text(self) -> Option<A11yText> {
        let bits = self.0 & Self::TEXT;
        if bits == A11yText::Shortcut.bits() {
            Some(A11yText::Shortcut)
        } else if bits == A11yText::Description.bits() {
            Some(A11yText::Description)
        } else if bits == A11yText::Kind.bits() {
            Some(A11yText::Kind)
        } else {
            None
        }
    }

    const fn with_place(self, place: u8) -> Self {
        Self(self.0 & !Self::PLACE | place)
    }

    const fn with_text(self, text: Option<A11yText>) -> Self {
        let bits = match text {
            Some(t) => t.bits(),
            None => 0,
        };
        Self(self.0 & !Self::TEXT | bits)
    }
}

/// What [`Element::a11y_text`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum A11yText {
    /// The keys that run it, as displayed.
    Shortcut,
    /// Its [description](Element::describe), beside a tooltip that shows its own text.
    Description,
    /// A [region](Landmark::Region)'s kind, the word a screen reader speaks for it.
    Kind,
}

impl A11yText {
    /// In [`A11yProps`]' bits 4 and 5.
    const fn bits(self) -> u8 {
        match self {
            Self::Shortcut => 0x10,
            Self::Description => 0x20,
            Self::Kind => 0x30,
        }
    }
}

/// A [`Landmark`] without its region's kind, which [`Element::a11y_text`] holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LandmarkKind {
    Main,
    Navigation,
    Search,
    Region,
}

impl LandmarkKind {
    /// In [`A11yProps`]' low four bits, past the heading levels.
    const fn place(self) -> u8 {
        match self {
            Self::Main => 10,
            Self::Navigation => 11,
            Self::Search => 12,
            Self::Region => 13,
        }
    }
}

/// How a [live region](Element::live) is announced (TD-0009 A3.5 addition 5, A4.5).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Live {
    /// Not live: the default.
    #[default]
    Off,
    /// After what the screen reader is saying: toasts and status lines.
    Polite,
    /// At once, interrupting: a failed or interrupted job's toast, and an error panel that came
    /// unbidden (A4.4).
    Assertive,
}

/// What kind of [landmark](Element::landmark) a container is (A4.5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Landmark<'s> {
    /// The page, named by its title.
    Main,
    /// The rail.
    Navigation,
    /// The palette's field row.
    Search,
    /// Any other region a screen reader should list (the drawer), with the word it speaks for its
    /// kind: `a11y-landmark-region`, resolved. A region needs a name.
    Region { kind: &'s str },
}

/// A menu's, a list's and a tooltip's look: the surface in a hairline, which high contrast draws
/// `stroke.contrast` wide ([`Tone::TransientBorder`], TD-0009 A4.4). Under glass the surface is
/// a translucent layer, so the window's acrylic shows through.
const POPUP: Look = Look {
    fill: Some(Tone::Surface),
    border: Some(Tone::TransientBorder),
    radius: Radius::None,
    ink: Tone::Text,
};

/// A menu item's, an option's and a dropdown's style: at least an item high, text 12 px from
/// its sides.
fn item_style() -> Style {
    Style {
        min: Size {
            w: 0.0,
            h: popup::ITEM_HEIGHT,
        },
        padding: Insets::xy(popup::ITEM_PAD, 0.0),
        ..Style::default()
    }
}

/// No node: the end of a sibling list, or no parent.
pub(crate) const NIL: u32 = u32::MAX;

/// An animation that hasn't had its first tick: no start time yet. `u64::MAX` ms on the
/// monotonic clock is never reached.
pub(crate) const NOT_STARTED: u64 = u64::MAX;

/// A node in the arena. Links are arena indices, so moving a node is O(1) and allocates nothing.
#[derive(Debug)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "independent per-node flags, read on hot paths"
)]
pub(crate) struct Node<M> {
    pub(crate) generation: u32,
    pub(crate) live: bool,
    pub(crate) key: Key,
    pub(crate) role: Role,
    pub(crate) style: Style,
    /// From the window's [`TextPool`](crate::pool::TextPool), and back to it when freed.
    pub(crate) text: String,
    pub(crate) text_style: TextStyle,
    pub(crate) look: Look,
    pub(crate) msg: Option<M>,
    pub(crate) check: Tri,
    pub(crate) enabled: bool,
    pub(crate) selected: Option<bool>,
    /// A field's slot in the Ui's field table; [`NIL`] for other roles.
    pub(crate) field: u32,
    /// The arrow keys move through this container's items.
    pub(crate) group: Option<Group>,
    /// A progress bar's fraction, 0 to 1; a column header's sort, a check item's mark, or a
    /// glyph's icon ([`glyph_value`]).
    pub(crate) value: f32,
    /// A hold button: its Invoke message is in the Ui's hold table.
    pub(crate) hold: bool,
    /// It has a group, a progress value, a hold, a dropdown's step or a politeness, which an
    /// element without them clears.
    pub(crate) special: bool,
    /// Its slot in the Ui's side table (a tooltip, a dropdown's name and step, a field's step);
    /// [`NIL`] if none.
    pub(crate) side: u32,
    /// A scroll viewport's slot in the Ui's scroll table (`scroll.rs`); [`NIL`] for other nodes.
    pub(crate) scroll: u32,
    /// A scroll viewport holds it (an ancestor is one): only then does it show anywhere but
    /// where layout put it. Set when it's linked, and kept as viewports come and go.
    pub(crate) in_viewport: bool,
    /// Whether what it opens is open; `None` if it opens nothing.
    pub(crate) expanded: Option<bool>,
    /// Context requests on it or inside it ask for the model's menu.
    pub(crate) context: bool,
    /// Its element's [`rare`] flags as last built, and [`rare::PROPS`]: with these and the new
    /// element's both 0, an update skips the popup state and A4.5's properties.
    pub(crate) rare: u8,
    /// How a client announces it as a [live region](Element::live): a label's or a container's
    /// (A3.5 addition 5). Not `live`, which says the arena slot is in use.
    pub(crate) politeness: Live,
    /// A check box or a named button holds it, so it's left out of the accessibility tree and the
    /// control is read once (A3.5 addition 9). Set when it's linked, and kept as the button's
    /// name comes and goes.
    pub(crate) presentational: bool,

    pub(crate) parent: u32,
    pub(crate) first: u32,
    pub(crate) last: u32,
    pub(crate) prev: u32,
    pub(crate) next: u32,

    /// Where the last layout put the node.
    pub(crate) rect: Rect,
    /// This node or a descendant changed since the last layout.
    pub(crate) dirty: bool,
    /// `measured` is the size for an available width of `measured_for`.
    pub(crate) cache_valid: bool,
    pub(crate) measured_for: f32,
    pub(crate) measured: Size,
    /// Scratch for the parent's layout pass: the size along its axis.
    pub(crate) main: f32,

    pub(crate) hovered: bool,
    pub(crate) pressed: bool,
    /// The hover highlight, 0 to 1, animated toward `hovered`.
    pub(crate) hover_t: f32,
    pub(crate) anim_from: f32,
    /// When the running animation started; [`NOT_STARTED`] until its first tick. Not an
    /// `Option`, whose 16 bytes made every node 8 bytes bigger (TD-0009 §13, slice 5a).
    pub(crate) anim_start: u64,
    /// In the window's animation set.
    pub(crate) animating: bool,
    /// Listed for the next accessibility update.
    pub(crate) a11y_dirty: bool,
}

impl<M> Node<M> {
    pub(crate) fn new(key: Key, role: Role) -> Self {
        Self {
            generation: 0,
            live: true,
            key,
            role,
            style: Style::default(),
            text: String::new(),
            text_style: TextStyle::default(),
            look: Look::PLAIN,
            msg: None,
            check: Tri::Off,
            enabled: true,
            selected: None,
            field: NIL,
            group: None,
            value: 0.0,
            hold: false,
            special: false,
            side: NIL,
            scroll: NIL,
            in_viewport: false,
            expanded: None,
            context: false,
            rare: 0,
            politeness: Live::Off,
            presentational: false,
            parent: NIL,
            first: NIL,
            last: NIL,
            prev: NIL,
            next: NIL,
            rect: Rect::default(),
            dirty: true,
            cache_valid: false,
            measured_for: f32::NAN,
            measured: Size::ZERO,
            main: 0.0,
            hovered: false,
            pressed: false,
            hover_t: 0.0,
            anim_from: 0.0,
            anim_start: NOT_STARTED,
            animating: false,
            a11y_dirty: false,
        }
    }

    /// Makes a freed node new again under `key` with the text buffer `text`, keeping its
    /// generation.
    pub(crate) fn reuse(&mut self, key: Key, role: Role, text: String) {
        let generation = self.generation;
        *self = Self::new(key, role);
        self.text = text;
        self.generation = generation;
    }

    pub(crate) fn interactive(&self) -> bool {
        self.enabled && self.role.interactive()
    }

    /// A menu's check item ([`Element::menu_check`]).
    pub(crate) fn is_check_item(&self) -> bool {
        self.role == Role::MenuItem && self.value.to_bits() == CHECK_ITEM.to_bits()
    }

    /// A container whose children are presentational ([`Element::presentation`]).
    pub(crate) fn is_presentation(&self) -> bool {
        self.role == Role::Container && self.value.to_bits() == PRESENTATION.to_bits()
    }

    /// A [dialog](Element::dialog) (TD-0009 A3.5 addition 12).
    pub(crate) fn is_dialog(&self) -> bool {
        self.role == Role::Container && self.value.to_bits() == DIALOG.to_bits()
    }

    /// A [glyph](Element::glyph)'s icon; `None` for every other node.
    pub(crate) fn glyph(&self) -> Option<Icon> {
        if !self.is_glyph() {
            return None;
        }
        Icon::ALL
            .into_iter()
            .find(|&icon| glyph_value(icon).to_bits() == self.value.to_bits())
    }

    /// A [glyph](Element::glyph): a label with a value, which is its icon's.
    pub(crate) fn is_glyph(&self) -> bool {
        self.role == Role::Label && self.value.to_bits() != 0
    }

    /// A two-line table cell's first line's length in its text, the rest its second (TD-0009
    /// A3.5 (10), slice 6b); `None` for every other node.
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a cell's value is a whole length below 2^24, or 0"
    )]
    pub(crate) fn lines(&self) -> Option<usize> {
        (self.role == Role::Cell && self.value.to_bits() != 0)
            .then(|| (self.value as usize).saturating_sub(1).min(self.text.len()))
    }

    /// The arrow keys can bring focus to it: an interactive node, or a disabled menu item, which
    /// Windows menus let the keyboard reach (TD-0009 A1.4).
    pub(crate) fn focusable(&self) -> bool {
        self.interactive() || self.role == Role::MenuItem
    }
}

/// A read-only view of a node, for tests, probes and the accessibility tree.
#[derive(Clone, Copy, Debug, PartialEq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "a snapshot of independent flags"
)]
pub struct NodeInfo<'a> {
    pub role: Role,
    pub key: Key,
    pub rect: Rect,
    pub text: &'a str,
    /// The style its text is measured and drawn in: the view's, times Windows' text size.
    pub text_style: TextStyle,
    pub enabled: bool,
    pub check: Tri,
    /// Whether it's picked, for an item of a set the user picks from.
    pub selected: Option<bool>,
    /// Whether what it opens is open, for a node that opens a popup.
    pub expanded: Option<bool>,
    pub hovered: bool,
    pub pressed: bool,
    pub focused: bool,
    /// The animated hover highlight, 0 to 1.
    pub hover: f32,
    /// Where it's scrolled, for a scroll viewport.
    pub scroll: Option<ScrollInfo>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_stable_and_distinct() {
        const HEADER: Key = Key::name("header");
        assert_eq!(HEADER, Key::name("header"));
        assert_ne!(Key::name("header"), Key::name("headex"));
        assert_ne!(Key::index(0), Key::index(1));
        assert_ne!(Key::index(0), Key(0));
        // FNV-1a's published vector for "a".
        assert_eq!(Key::name("a").0, 0xaf63_dc4c_8601_ec8c);
    }

    #[test]
    fn only_enabled_controls_are_interactive() {
        let mut n: Node<()> = Node::new(Key(1), Role::Button);
        assert!(n.interactive());
        n.enabled = false;
        assert!(!n.interactive());
        for role in [
            Role::Container,
            Role::Label,
            Role::Progress,
            Role::Separator,
            Role::Tooltip,
            Role::Grid,
            Role::Cell,
        ] {
            assert!(!Node::<()>::new(Key(1), role).interactive(), "{role:?}");
        }
        for role in [
            Role::CheckBox,
            Role::Field,
            Role::Tab,
            Role::Radio,
            Role::MenuItem,
            Role::ComboBox,
            Role::Row,
            Role::ColumnHeader,
        ] {
            assert!(Node::<()>::new(Key(1), role).interactive(), "{role:?}");
        }
        // A disabled menu item can still be reached from the keyboard; a disabled button can't.
        let mut item: Node<()> = Node::new(Key(1), Role::MenuItem);
        item.enabled = false;
        assert!(item.focusable() && !item.interactive());
        n.enabled = false;
        assert!(!n.focusable());
    }

    #[test]
    fn a_pill_is_half_its_shorter_side_and_the_rest_are_tokens() {
        let size = |w, h| Size { w, h };
        assert_eq!(Radius::Pill.logical(size(120.0, 24.0)), 12.0);
        assert_eq!(Radius::Pill.logical(size(8.0, 8.0)), 4.0);
        assert_eq!(Radius::Pill.logical(size(-3.0, 8.0)), 0.0);
        for big in [size(0.0, 0.0), size(500.0, 500.0)] {
            assert_eq!(Radius::None.logical(big), 0.0);
            assert_eq!(Radius::Small.logical(big), radius::SMALL);
            assert_eq!(Radius::Control.logical(big), radius::CONTROL);
            assert_eq!(Radius::Card.logical(big), radius::CARD);
            assert_eq!(Radius::Drawer.logical(big), radius::DRAWER);
        }
    }

    #[test]
    fn a_glyphs_icon_is_its_value_and_only_a_label_has_one() {
        let mut n: Node<()> = Node::new(Key(1), Role::Label);
        assert_eq!(n.glyph(), None);
        for icon in Icon::ALL {
            n.value = glyph_value(icon);
            assert_eq!(n.glyph(), Some(icon));
        }
        // A check item's value is a menu item's, not an icon.
        let mut item: Node<()> = Node::new(Key(1), Role::MenuItem);
        item.value = CHECK_ITEM;
        assert_eq!((item.glyph(), item.is_glyph()), (None, false));
    }

    #[test]
    fn progress_is_a_clamped_fraction() {
        let value = |f: f32| match Element::<()>::progress(Key(1), f).extra {
            Extra::Progress(v) => v,
            _ => f32::NAN,
        };
        assert_eq!(
            [value(-1.0), value(0.41), value(2.0), value(f32::NAN)],
            [0.0, 0.41, 1.0, 0.0]
        );
    }

    /// TD-0009 A4.5: the heading level, landmark, shortcut and a description beside a tooltip
    /// cost an element 16 bytes over its 168 before slice 6a: their byte fits its padding, and
    /// their string is one. A field's step (A3.5 addition 6) costs its `Extra` 8 more. A node
    /// keeps the properties in its side slot, flagged in its `rare`, and its politeness and
    /// presentational flag fit its padding: it doesn't grow.
    #[test]
    fn the_a11y_properties_cost_an_element_a_string_and_a_node_nothing() {
        use std::mem::size_of;
        assert_eq!(size_of::<A11yProps>(), 1);
        assert_eq!(size_of::<Element<'_, ()>>(), 168 + 8 + 16);
        assert_eq!(size_of::<Element<'_, u64>>(), 184 + 8 + 16);
        assert_eq!((size_of::<Node<()>>(), size_of::<Node<u64>>()), (216, 232));
    }

    /// The parts of an element that A3.5 addition 4 and A4.5 set: its `tip` and whether it shows,
    /// and its A4.5 text, as what.
    fn parts(el: &Element<'static, ()>) -> (&'static str, u8, Option<(A11yText, &'static str)>) {
        (
            el.tip,
            el.rare & (rare::TIP | rare::DESC),
            el.a11y
                .text()
                .map(|what| (what, el.a11y_text.unwrap_or_default())),
        )
    }

    /// A3.5 addition 4: a description alone is kept in `tip`, flagged to show no tooltip. Beside
    /// a tooltip, given before or after, it's kept in the A4.5 text and the tooltip keeps `tip`.
    #[test]
    fn a_description_and_a_tooltip_each_keep_their_text() {
        let b = || Element::<()>::button(Key(1), "Apply", ());
        assert_eq!(
            parts(&b().describe("How to hold")),
            ("How to hold", rare::DESC, None)
        );
        for both in [
            b().tooltip("Hold it").describe("How to hold"),
            b().describe("How to hold").tooltip("Hold it"),
        ] {
            assert_eq!(
                parts(&both),
                (
                    "Hold it",
                    rare::TIP,
                    Some((A11yText::Description, "How to hold"))
                )
            );
        }
        // Empty text changes nothing.
        assert_eq!(
            parts(&b().tooltip("Hold it").describe("")),
            ("Hold it", rare::TIP, None)
        );
        assert_eq!(
            parts(&b().describe("How to hold").tooltip("")),
            ("How to hold", rare::DESC, None)
        );
    }

    /// A shortcut beside a tooltip and a description, in any order: the shortcut holds the A4.5
    /// text, and the description wins over the tooltip, as it would alone, so a client reads both.
    #[test]
    fn a_shortcut_takes_the_text_and_the_description_wins_over_the_tooltip() {
        let b = || Element::<()>::button(Key(1), "Apply", ());
        let want = (
            "How to hold",
            rare::DESC,
            Some((A11yText::Shortcut, "Ctrl+H")),
        );
        for all in [
            b().tooltip("Hold it")
                .describe("How to hold")
                .shortcut("Ctrl+H"),
            b().shortcut("Ctrl+H")
                .tooltip("Hold it")
                .describe("How to hold"),
            b().describe("How to hold")
                .shortcut("Ctrl+H")
                .tooltip("Hold it"),
            b().describe("How to hold")
                .tooltip("Hold it")
                .shortcut("Ctrl+H"),
        ] {
            assert_eq!(parts(&all), want);
        }
        assert_eq!(
            parts(&b().tooltip("Hold it").shortcut("Ctrl+H")),
            ("Hold it", rare::TIP, Some((A11yText::Shortcut, "Ctrl+H")))
        );
    }

    #[test]
    fn the_a11y_properties_apply_to_their_roles_only() {
        let props = |el: Element<'static, ()>| (el.a11y, el.a11y_text.unwrap_or_default());
        // A heading is a label's, clamped to 1 through 9.
        let heading = |el: Element<'static, ()>| el.a11y.heading();
        assert_eq!(heading(Element::text(Key(1), "Clean").heading(0)), 1);
        assert_eq!(heading(Element::text(Key(1), "Clean").heading(12)), 9);
        assert!(
            Element::<()>::button(Key(1), "Clean", ())
                .heading(1)
                .a11y
                .is_none()
        );
        // A landmark is a container's; a region keeps its kind, and another landmark drops it.
        let region = Element::<()>::stack(Key(1))
            .name("Changes")
            .landmark(Landmark::Region { kind: "region" });
        assert_eq!(region.a11y.landmark(), Some(LandmarkKind::Region));
        assert_eq!(region.a11y.heading(), 0);
        assert_eq!(parts(&region), ("", 0, Some((A11yText::Kind, "region"))));
        let main = Element::<()>::stack(Key(1))
            .landmark(Landmark::Region { kind: "region" })
            .landmark(Landmark::Main);
        assert_eq!(main.a11y.landmark(), Some(LandmarkKind::Main));
        assert_eq!(parts(&main), ("", 0, None));
        assert_eq!(
            props(Element::text(Key(1), "Clean").landmark(Landmark::Main)),
            (A11yProps::NONE, "")
        );
        // A shortcut goes on anything but a container; an empty one sets nothing. A heading and
        // a shortcut share the byte.
        assert_eq!(
            props(Element::button(Key(1), "Go", ()).shortcut("")),
            (A11yProps::NONE, "")
        );
        assert_eq!(
            props(Element::stack(Key(1)).shortcut("Ctrl+G")),
            (A11yProps::NONE, "")
        );
        let both = Element::<()>::text(Key(1), "Go")
            .heading(2)
            .shortcut("Ctrl+G");
        assert_eq!(both.a11y.heading(), 2);
        assert_eq!(parts(&both).2, Some((A11yText::Shortcut, "Ctrl+G")));
        // A live region is a label's or a container's.
        assert!(matches!(
            Element::<()>::button(Key(1), "Go", ())
                .live(Live::Polite)
                .extra,
            Extra::None
        ));
        assert!(matches!(
            Element::<()>::text(Key(1), "Ready")
                .live(Live::Assertive)
                .extra,
            Extra::Live(Live::Assertive)
        ));
    }
}
