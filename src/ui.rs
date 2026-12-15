//! Small stateless building blocks shared by the workspace panels.

use crate::theme::*;
use gpui_kit::{
    assets::IconName,
    component::{Icon, tooltip::Tooltip},
    prelude::*,
    *,
};

pub fn icon(name: IconName, size: f32, color: u32) -> Icon {
    Icon::new(name).size(px(size)).text_color(rgb(color))
}

pub fn island() -> Div {
    div()
        .h_full()
        .flex()
        .flex_col()
        .bg(rgb(ISLAND))
        .rounded(px(10.))
        .overflow_hidden()
}

pub fn separator() -> impl IntoElement {
    div().w(px(1.)).h(px(16.)).mx(px(3.)).bg(rgb(BORDER))
}

/// The title bar starts a window drag on mouse down; controls inside it must not.
fn no_drag<T: InteractiveElement>(element: T) -> T {
    element.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

/// Text plus icons with a hover background, as in the title bar widgets.
pub fn chip(id: impl Into<ElementId>) -> Stateful<Div> {
    no_drag(
        div()
            .id(id)
            .h(px(28.))
            .px_2()
            .rounded(px(6.))
            .flex()
            .items_center()
            .gap(px(6.))
            .hover(|s| s.bg(rgb(HOVER))),
    )
}

pub fn tool_button(
    id: impl Into<ElementId>,
    glyph: IconName,
    tip: &'static str,
    active: bool,
) -> Stateful<Div> {
    no_drag(
        div()
            .id(id)
            .size(px(28.))
            .flex_shrink_0()
            .rounded(px(6.))
            .flex()
            .items_center()
            .justify_center()
            .when(active, |d| d.bg(rgb(0x393b40)))
            .when(!active, |d| d.hover(|s| s.bg(rgb(HOVER))))
            .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
            .child(icon(glyph, 16., if active { TEXT } else { MUTED })),
    )
}

pub fn text_button(
    id: impl Into<ElementId>,
    label: &'static str,
    tip: &'static str,
) -> Stateful<Div> {
    no_drag(
        div()
            .id(id)
            .h(px(28.))
            .px(px(6.))
            .rounded(px(6.))
            .flex()
            .items_center()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(MUTED))
            .hover(|s| s.bg(rgb(HOVER)))
            .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
            .child(label),
    )
}

pub fn tree_row(
    id: impl Into<ElementId>,
    depth: usize,
    expanded: Option<bool>,
    glyph: impl IntoElement,
    label: impl Into<SharedString>,
    selected: bool,
) -> Stateful<Div> {
    let chevron = div()
        .w(px(14.))
        .flex_shrink_0()
        .flex()
        .justify_center()
        .children(expanded.map(|open| {
            icon(
                if open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                },
                12.,
                MUTED,
            )
        }));
    div()
        .id(id)
        .h(px(26.))
        .mx(px(6.))
        .pl(px(6. + depth as f32 * 16.))
        .pr_2()
        .rounded(px(6.))
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(6.))
        .whitespace_nowrap()
        .when(selected, |d| d.bg(rgb(SELECTED)))
        .when(!selected, |d| d.hover(|s| s.bg(rgb(HOVER))))
        .child(chevron)
        .child(glyph)
        .child(label.into())
}

pub fn hint(text: impl Into<SharedString>) -> impl IntoElement {
    div()
        .text_color(rgb(FAINT))
        .overflow_hidden()
        .text_ellipsis()
        .child(text.into())
}

pub fn badge(text: impl Into<SharedString>) -> impl IntoElement {
    div()
        .px(px(4.))
        .rounded(px(4.))
        .border_1()
        .border_color(rgb(BORDER))
        .text_size(px(11.))
        .text_color(rgb(FAINT))
        .child(text.into())
}

pub fn welcome_button(
    id: &'static str,
    glyph: IconName,
    label: &'static str,
    focused: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(44.))
        .px_4()
        .rounded(px(8.))
        .flex()
        .items_center()
        .gap_2()
        .bg(rgb(RAISED))
        .border_2()
        .border_color(if focused { rgb(ACCENT) } else { rgb(RAISED) })
        .hover(|s| s.bg(rgb(HOVER)))
        .child(icon(glyph, 16., TEXT))
        .child(label)
}

pub fn footer_item(id: &'static str, glyph: IconName, label: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .px_2()
        .py_1()
        .rounded(px(6.))
        .flex()
        .items_center()
        .gap_1()
        .text_color(rgb(MUTED))
        .hover(|s| s.bg(rgb(HOVER)).text_color(rgb(TEXT)))
        .child(icon(glyph, 13., MUTED))
        .child(label)
}

pub fn grid_cell(width: f32) -> Div {
    div()
        .w(px(width))
        .flex_shrink_0()
        .h_full()
        .px_2()
        .flex()
        .items_center()
        .overflow_hidden()
        .whitespace_nowrap()
}

/// Dialog button: `primary` is the blue default action.
pub fn dialog_button(id: &'static str, label: &'static str, primary: bool) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(28.))
        .px_4()
        .rounded(px(6.))
        .flex()
        .items_center()
        .justify_center()
        .when(primary, |d| {
            d.bg(rgb(ACCENT))
                .text_color(rgb(0xffffff))
                .hover(|s| s.bg(rgb(0x4a84f5)))
        })
        .when(!primary, |d| {
            d.border_1()
                .border_color(rgb(0x4e5157))
                .hover(|s| s.bg(rgb(HOVER)))
        })
        .child(label)
}

/// A pill that is highlighted when selected, used for option groups in Settings.
pub fn choice(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(26.))
        .px_3()
        .rounded(px(6.))
        .flex()
        .items_center()
        .border_1()
        .border_color(if selected { rgb(ACCENT) } else { rgb(BORDER) })
        .when(selected, |d| d.bg(rgb(SELECTED)))
        .when(!selected, |d| d.hover(|s| s.bg(rgb(HOVER))))
        .child(label.into())
}

/// Tree / list icon for a data source engine.
pub fn kind_icon(kind: dbcraft::db::Kind) -> IconName {
    use dbcraft::db::Kind;
    match kind {
        Kind::Sqlite | Kind::Postgres | Kind::MySql | Kind::MariaDb => IconName::Database,
        Kind::Mongo => IconName::Leaf,
        Kind::Redis => IconName::Zap,
    }
}

pub fn kind_color(kind: dbcraft::db::Kind) -> u32 {
    use dbcraft::db::Kind;
    match kind {
        Kind::Sqlite => 0x6fa8dc,
        Kind::Postgres => 0x5b8fd9,
        Kind::MySql => 0x4aa3c8,
        Kind::MariaDb => 0xc99a5b,
        Kind::Mongo => 0x56b36b,
        Kind::Redis => 0xe0584d,
    }
}

/// The engine's logo where it has one (PostgreSQL, MySQL, MongoDB, Redis), else a tinted
/// database icon. `dim` fades it for sources that are not connected.
pub fn kind_glyph(kind: dbcraft::db::Kind, size: f32, color: u32, dim: bool) -> AnyElement {
    use dbcraft::db::Kind;
    let logo = match kind {
        Kind::Postgres => Some("brand/postgres.svg"),
        Kind::MySql => Some("brand/mysql.svg"),
        Kind::Mongo => Some("brand/mongodb.svg"),
        Kind::Redis => Some("brand/redis.svg"),
        Kind::Sqlite | Kind::MariaDb => None,
    };
    match logo {
        Some(path) => div()
            .size(px(size))
            .flex_shrink_0()
            .when(dim, |d| d.opacity(0.65))
            .child(img(path).size(px(size)))
            .into_any_element(),
        None => icon(kind_icon(kind), size, color).into_any_element(),
    }
}
