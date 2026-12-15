//! Islands Dark palette, modelled on the JetBrains "Islands Dark" UI theme.

use gpui_kit::{
    component::{Theme, ThemeMode, highlighter::HighlightThemeStyle},
    *,
};
use std::sync::Arc;

/// Window background showing between the islands.
pub const FRAME: u32 = 0x2b2d30;
/// Island (panel) surface.
pub const ISLAND: u32 = 0x1e1f22;
/// Raised controls on an island: badges, welcome buttons, grid header.
pub const RAISED: u32 = 0x2b2d30;
pub const HOVER: u32 = 0x313338;
pub const SELECTED: u32 = 0x2e436e;
pub const BORDER: u32 = 0x393b40;
pub const GRID_LINE: u32 = 0x2b2d30;

pub const TEXT: u32 = 0xdfe1e5;
pub const MUTED: u32 = 0x8c8f96;
pub const FAINT: u32 = 0x6f737a;

pub const ACCENT: u32 = 0x3574f0;
pub const RUN: u32 = 0x5fb865;
pub const ERROR: u32 = 0xf75464;
pub const DIM: u32 = 0x00000099;
pub const PROJECT: u32 = 0xe06c4b;

// Icon tints in the database tree.
pub const DB_ICON: u32 = 0x548af7;
pub const TABLE_ICON: u32 = 0x8c8f96;
pub const KEY_ICON: u32 = 0xf2c55c;
pub const FOLDER_ICON: u32 = 0x8c8f96;

pub const UI_FONT: &str = ".SystemUIFont";
pub const MONO_FONT: &str = "JetBrains Mono";

pub fn apply(cx: &mut App) {
    Theme::change(ThemeMode::Dark, None, cx);
    let theme = Theme::global_mut(cx);
    theme.font_size = px(13.);
    theme.mono_font_family = MONO_FONT.into();
    theme.mono_font_size = px(13.);

    let colors = &mut theme.colors;
    colors.background = rgb(ISLAND).into();
    colors.foreground = rgb(TEXT).into();
    colors.border = rgb(BORDER).into();
    colors.input = rgb(BORDER).into();
    colors.muted = rgb(RAISED).into();
    colors.muted_foreground = rgb(MUTED).into();
    colors.primary = rgb(ACCENT).into();
    colors.accent = rgb(HOVER).into();
    colors.selection = rgba(0x214283cc).into();
    colors.caret = rgb(TEXT).into();
    colors.popover = rgb(FRAME).into();
    colors.title_bar = rgb(FRAME).into();
    colors.title_bar_border = rgb(FRAME).into();
    colors.scrollbar = rgba(0x00000000).into();
    colors.scrollbar_thumb = rgba(0x5a5d6366).into();
    colors.scrollbar_thumb_hover = rgba(0x5a5d63aa).into();

    // The editor style has private fields, so it is set through its serde form.
    let mut highlight = (*theme.highlight_theme).clone();
    let mut style = serde_json::to_value(&highlight.style).unwrap_or_default();
    if let serde_json::Value::Object(map) = &mut style {
        map.extend(
            serde_json::json!({
                "editor.background": "#1e1f22",
                "editor.foreground": "#bcbec4",
                "editor.active_line.background": "#26282e",
                "editor.line_number": "#4b5059",
                "editor.active_line_number": "#a1a3ab",
                "syntax": {
                    "keyword": { "color": "#cf8e6d" },
                    "string": { "color": "#6aab73" },
                    "number": { "color": "#2aacb8" },
                    "boolean": { "color": "#cf8e6d" },
                    "constant": { "color": "#c77dbb" },
                    "comment": { "color": "#7a7e85", "font_style": "italic" },
                    "function": { "color": "#56a8f5" },
                    "type": { "color": "#cf8e6d" },
                    "operator": { "color": "#bcbec4" },
                    "punctuation": { "color": "#bcbec4" },
                    "property": { "color": "#c77dbb" },
                    "variable": { "color": "#bcbec4" }
                }
            })
            .as_object()
            .cloned()
            .unwrap_or_default(),
        );
    }
    match serde_json::from_value::<HighlightThemeStyle>(style) {
        Ok(style) => {
            highlight.style = style;
            theme.highlight_theme = Arc::new(highlight);
        }
        Err(error) => eprintln!("dbcraft: editor colors not applied: {error}"),
    }
}

pub fn set_editor_font_size(size: f32, cx: &mut App) {
    Theme::global_mut(cx).mono_font_size = px(size);
}
