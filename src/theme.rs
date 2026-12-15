//! Tokyo Night (Night variant) palette and JetBrains Mono font setup.

use std::sync::Arc;

use eframe::egui::{Color32, Context, FontData, FontDefinitions, FontFamily, Stroke, Visuals};

const JETBRAINS_MONO: &[u8] = include_bytes!("../assets/JetBrainsMono-Regular.ttf");

const fn hex(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

pub const BG: Color32 = hex(0x1a1b26);
pub const BG_DARK: Color32 = hex(0x16161e);
pub const BG_HIGHLIGHT: Color32 = hex(0x292e42);
pub const BG_VISUAL: Color32 = hex(0x283457);
pub const FG: Color32 = hex(0xc0caf5);
pub const FG_DARK: Color32 = hex(0xa9b1d6);
pub const COMMENT: Color32 = hex(0x565f89);
pub const TERMINAL_BLACK: Color32 = hex(0x414868);
pub const BLUE: Color32 = hex(0x7aa2f7);
pub const CYAN: Color32 = hex(0x7dcfff);
pub const GREEN: Color32 = hex(0x9ece6a);
pub const ORANGE: Color32 = hex(0xff9e64);
pub const YELLOW: Color32 = hex(0xe0af68);
pub const RED: Color32 = hex(0xf7768e);

pub fn apply(ctx: &Context) {
    let mut v = Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = BG;
    v.faint_bg_color = BG_DARK;
    v.extreme_bg_color = BG_DARK;
    v.code_bg_color = BG_HIGHLIGHT;
    v.hyperlink_color = CYAN;
    v.warn_fg_color = YELLOW;
    v.error_fg_color = RED;
    v.selection.bg_fill = BG_VISUAL;
    v.selection.stroke = Stroke::new(1.0, FG);
    v.window_stroke = Stroke::new(1.0, TERMINAL_BLACK);

    let w = &mut v.widgets;
    w.noninteractive.bg_fill = BG;
    w.noninteractive.bg_stroke = Stroke::new(1.0, TERMINAL_BLACK);
    w.noninteractive.fg_stroke = Stroke::new(1.0, FG_DARK);
    w.inactive.bg_fill = BG_HIGHLIGHT;
    w.inactive.weak_bg_fill = BG_HIGHLIGHT;
    w.inactive.fg_stroke = Stroke::new(1.0, FG_DARK);
    w.hovered.bg_fill = TERMINAL_BLACK;
    w.hovered.weak_bg_fill = TERMINAL_BLACK;
    w.hovered.fg_stroke = Stroke::new(1.5, FG);
    w.active.bg_fill = BG_VISUAL;
    w.active.weak_bg_fill = BG_VISUAL;
    // egui derives "strong" text (headings, bold) from the active stroke;
    // default fonts have no bold face, so colour carries the emphasis.
    w.active.fg_stroke = Stroke::new(2.0, BLUE);

    ctx.set_visuals(v);
    ctx.set_fonts(fonts());
}

fn fonts() -> FontDefinitions {
    let mut defs = FontDefinitions::default();
    defs.font_data.remove("Hack");
    defs.font_data.remove("Ubuntu-Light");
    defs.font_data.insert(
        "JetBrainsMono".to_owned(),
        Arc::new(FontData::from_static(JETBRAINS_MONO)),
    );
    for family in [FontFamily::Proportional, FontFamily::Monospace] {
        let list = defs.families.entry(family).or_default();
        list.retain(|name| name != "Hack" && name != "Ubuntu-Light");
        list.insert(0, "JetBrainsMono".to_owned());
    }
    defs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jetbrains_mono_is_primary_for_every_family_with_emoji_fallback() {
        let defs = fonts();
        assert!(defs.font_data.contains_key("JetBrainsMono"));
        assert!(!defs.font_data.contains_key("Hack"));
        assert!(!defs.font_data.contains_key("Ubuntu-Light"));
        for family in [FontFamily::Proportional, FontFamily::Monospace] {
            let chain = &defs.families[&family];
            assert_eq!(chain.first().map(String::as_str), Some("JetBrainsMono"));
            assert!(chain.iter().any(|name| name == "NotoEmoji-Regular"));
        }
    }
}
