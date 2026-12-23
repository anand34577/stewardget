//! Themes, accent colours, fonts and the egui style built from them.

use std::sync::Arc;

use downweave_core::{Accent, Status, Theme};
use egui::{
    Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Shadow, Stroke, TextStyle, Visuals,
};

/// Height shared by buttons, text fields, combo boxes and sliders, so rows of
/// mixed controls line up.
pub const CONTROL_H: f32 = 28.0;

/// Type scale (points). Body text is `MD`; everything else steps from it.
pub mod size {
    pub const SM: f32 = 12.0;
    pub const MD: f32 = 13.0;
    pub const LG: f32 = 15.0;
    pub const XL: f32 = 18.0;
    pub const DISPLAY: f32 = 26.0;
}

/// Corner radii. One step per kind of thing, so the same kind of element is
/// rounded the same way everywhere: `XS` tags and key caps, `SM` items inside
/// menus and lists, `MD` controls (buttons, fields, drop-downs, nav entries),
/// `LG` groups and menus, `XL` dialogs. Small on purpose: this is a tool, and
/// tight corners keep dense rows crisp. Switches stay fully round.
pub mod radius {
    pub const XS: u8 = 3;
    pub const SM: u8 = 4;
    pub const MD: u8 = 6;
    pub const LG: u8 = 8;
    pub const XL: u8 = 10;
}

/// Letter spacing for short upper-case overlines (section titles, column heads).
pub const CAPS_TRACKING: f32 = 0.2;

static REDUCED_MOTION: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether the system asks for less motion (Windows: Settings > Accessibility >
/// Visual effects > Animation effects off). Looping and decorative animation is
/// skipped then, and transitions are instant. Read when the appearance is applied.
pub fn reduced_motion() -> bool {
    REDUCED_MOTION.load(std::sync::atomic::Ordering::Relaxed)
}

#[cfg(windows)]
fn system_reduces_motion() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW};
    let mut enabled: i32 = 1;
    // SAFETY: SPI_GETCLIENTAREAANIMATION writes one BOOL to the pointer we pass.
    let ok = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut enabled).cast(), 0) };
    ok != 0 && enabled == 0
}

#[cfg(not(windows))]
fn system_reduces_motion() -> bool {
    false
}

#[derive(Clone, Copy)]
pub struct Palette {
    /// The canvas pages are drawn on.
    pub bg: Color32,
    /// The window shell around the canvas: sidebar, header and status bar.
    pub sidebar: Color32,
    pub card: Color32,
    pub card_hover: Color32,
    pub border: Color32,
    /// Outline of inputs and other controls; stronger than `border`.
    pub control_border: Color32,
    pub input_bg: Color32,
    pub track: Color32,
    pub text: Color32,
    pub text_dim: Color32,
    /// The accent as ink: links, live progress, the selected entry's icon.
    pub accent: Color32,
    /// The accent as a surface under white text: primary buttons and switches.
    /// Deeper than `accent` in dark themes, where the ink has to be light.
    pub accent_fill: Color32,
    /// Text and icons drawn on top of `accent_fill` and `red_fill`.
    pub on_accent: Color32,
    /// The red of a destructive button.
    pub red_fill: Color32,
    pub green: Color32,
    pub yellow: Color32,
    pub red: Color32,
    pub dark: bool,
}

impl Palette {
    /// `system_dark` resolves [`Theme::System`].
    pub fn new(theme: Theme, accent: Accent, system_dark: bool) -> Self {
        let theme = match theme {
            Theme::System if system_dark => Theme::Dark,
            Theme::System => Theme::Light,
            t => t,
        };
        let rgb = Color32::from_rgb;
        // What the dark themes share; each one replaces the surfaces.
        let base = Self {
            bg: Color32::BLACK,
            sidebar: Color32::BLACK,
            card: Color32::BLACK,
            card_hover: Color32::BLACK,
            border: Color32::BLACK,
            control_border: Color32::BLACK,
            input_bg: Color32::BLACK,
            track: Color32::BLACK,
            text: Color32::WHITE,
            text_dim: Color32::GRAY,
            accent: Color32::TRANSPARENT,
            accent_fill: Color32::TRANSPARENT,
            on_accent: Color32::WHITE,
            red_fill: rgb(0xCC, 0x3D, 0x37),
            green: rgb(0x6C, 0xC0, 0x8B),
            yellow: rgb(0xDD, 0xA8, 0x4A),
            red: rgb(0xF0, 0x83, 0x7B),
            dark: true,
        };
        let mut p = match theme {
            Theme::Light | Theme::System => Self {
                bg: rgb(0xFF, 0xFF, 0xFF),
                sidebar: rgb(0xF2, 0xF3, 0xF5),
                card: rgb(0xFF, 0xFF, 0xFF),
                card_hover: rgb(0xF1, 0xF2, 0xF5),
                border: rgb(0xE2, 0xE4, 0xE8),
                control_border: rgb(0xC9, 0xCD, 0xD4),
                input_bg: rgb(0xFF, 0xFF, 0xFF),
                track: rgb(0xE3, 0xE6, 0xEA),
                text: rgb(0x17, 0x19, 0x1C),
                text_dim: rgb(0x5A, 0x61, 0x6B),
                green: rgb(0x1C, 0x7A, 0x44),
                yellow: rgb(0x95, 0x5A, 0x00),
                red: rgb(0xC4, 0x30, 0x2B),
                dark: false,
                ..base
            },
            // Graphite: neutral greys with a trace of blue, lighter towards the reader.
            Theme::Dark => Self {
                bg: rgb(0x1C, 0x1E, 0x22),
                sidebar: rgb(0x16, 0x18, 0x1B),
                card: rgb(0x22, 0x25, 0x2A),
                card_hover: rgb(0x2A, 0x2E, 0x34),
                border: rgb(0x2F, 0x33, 0x38),
                control_border: rgb(0x46, 0x4C, 0x54),
                input_bg: rgb(0x17, 0x19, 0x1C),
                track: rgb(0x34, 0x3A, 0x41),
                text: rgb(0xE6, 0xE8, 0xEB),
                text_dim: rgb(0x9D, 0xA4, 0xAE),
                ..base
            },
            // For OLED screens and dark rooms: nearly black, not black, so text does not glare.
            Theme::Midnight => Self {
                bg: rgb(0x11, 0x12, 0x14),
                sidebar: rgb(0x0C, 0x0D, 0x0F),
                card: rgb(0x17, 0x19, 0x1C),
                card_hover: rgb(0x1F, 0x22, 0x26),
                border: rgb(0x25, 0x28, 0x2D),
                control_border: rgb(0x3B, 0x40, 0x47),
                input_bg: rgb(0x0C, 0x0D, 0x0F),
                track: rgb(0x2A, 0x2E, 0x33),
                text: rgb(0xE4, 0xE6, 0xE9),
                text_dim: rgb(0x96, 0x9D, 0xA7),
                ..base
            },
            Theme::Ocean => Self {
                bg: rgb(0x14, 0x22, 0x31),
                sidebar: rgb(0x0F, 0x1A, 0x26),
                card: rgb(0x1A, 0x2A, 0x3B),
                card_hover: rgb(0x22, 0x35, 0x49),
                border: rgb(0x27, 0x3A, 0x4E),
                control_border: rgb(0x3F, 0x56, 0x6D),
                input_bg: rgb(0x0F, 0x1A, 0x26),
                track: rgb(0x2C, 0x40, 0x56),
                text: rgb(0xE3, 0xEB, 0xF3),
                text_dim: rgb(0x9B, 0xAE, 0xC2),
                ..base
            },
        };
        (p.accent, p.accent_fill) = accent_colors(accent, p.dark);
        p
    }

    pub fn status(&self, status: Status) -> Color32 {
        match status {
            Status::Queued => self.text_dim,
            Status::Connecting | Status::Downloading => self.accent,
            Status::Verifying => self.accent,
            Status::Paused => self.yellow,
            Status::Completed => self.green,
            Status::Failed => self.red,
        }
    }

    /// A wash of `color` for the fill behind a callout.
    pub fn tint(&self, color: Color32) -> Color32 {
        color.gamma_multiply(if self.dark { 0.12 } else { 0.07 })
    }

    /// Fill of the selected row or navigation entry.
    pub fn selected_fill(&self) -> Color32 {
        self.accent.gamma_multiply(if self.dark { 0.15 } else { 0.10 })
    }

    /// Dimmed backdrop behind modal dialogs.
    pub fn backdrop(&self) -> Color32 {
        if self.dark { Color32::from_black_alpha(165) } else { Color32::from_rgba_unmultiplied(23, 25, 28, 80) }
    }

    /// The shadow of things that float above the page: menus, dialogs, messages.
    /// Nothing that belongs to the page has one.
    pub fn shadow(&self, offset: i8, blur: u8) -> Shadow {
        let alpha = match (self.dark, blur) {
            (true, b) if b >= 18 => 140,
            (true, b) if b >= 8 => 70,
            (true, _) => 40,
            (false, b) if b >= 18 => 30,
            (false, b) if b >= 8 => 16,
            (false, _) => 10,
        };
        Shadow { offset: [0, offset], blur, spread: 0, color: Color32::from_black_alpha(alpha) }
    }

    pub fn apply(&self, ctx: &egui::Context) {
        let reduce = system_reduces_motion();
        REDUCED_MOTION.store(reduce, std::sync::atomic::Ordering::Relaxed);
        let mut visuals = if self.dark { Visuals::dark() } else { Visuals::light() };
        visuals.dark_mode = self.dark;
        visuals.panel_fill = self.sidebar;
        visuals.window_fill = self.card;
        visuals.window_stroke = Stroke::new(1.0, self.border);
        visuals.window_corner_radius = CornerRadius::same(radius::XL);
        visuals.menu_corner_radius = CornerRadius::same(radius::LG);
        visuals.window_shadow = self.shadow(8, 28);
        visuals.popup_shadow = self.shadow(4, 16);
        visuals.extreme_bg_color = self.input_bg;
        visuals.text_edit_bg_color = Some(self.input_bg);
        visuals.faint_bg_color = self.card_hover;
        visuals.hyperlink_color = self.accent;
        visuals.warn_fg_color = self.yellow;
        visuals.error_fg_color = self.red;
        visuals.selection.bg_fill = self.accent.gamma_multiply(if self.dark { 0.45 } else { 0.25 });
        visuals.selection.stroke = Stroke::new(1.5, self.accent);
        visuals.override_text_color = None;
        // Placeholder text must read as a hint, not as typed content.
        visuals.weak_text_color = Some(self.text_dim.gamma_multiply(0.8));
        visuals.slider_trailing_fill = true;
        visuals.handle_shape = egui::style::HandleShape::Circle;

        let radius = CornerRadius::same(radius::MD);
        let w = &mut visuals.widgets;
        w.noninteractive.bg_fill = self.card;
        w.noninteractive.weak_bg_fill = self.card;
        w.noninteractive.bg_stroke = Stroke::new(1.0, self.border);
        w.noninteractive.fg_stroke = Stroke::new(1.0, self.text);
        w.noninteractive.corner_radius = radius;
        let fills = [
            (&mut w.inactive, self.card_hover, self.control_border, self.text),
            (&mut w.hovered, self.track, self.accent.gamma_multiply(0.8), self.text),
            (&mut w.active, self.accent.gamma_multiply(0.35), self.accent, self.text),
            (&mut w.open, self.card_hover, self.accent, self.text),
        ];
        for (state, fill, stroke, fg) in fills {
            state.bg_fill = fill;
            state.weak_bg_fill = fill;
            state.corner_radius = radius;
            state.bg_stroke = Stroke::new(1.0, stroke);
            state.fg_stroke = Stroke::new(1.5, fg);
            state.expansion = 0.0;
        }
        // Slider rails and checkbox boxes use the inactive fill.
        w.inactive.bg_fill = self.track;
        // Drop-down boxes (and the few stock buttons) use the weak fill: make them
        // look like the text fields, outlined, with a stronger edge on hover.
        w.inactive.weak_bg_fill = self.input_bg;
        w.hovered.weak_bg_fill = self.input_bg;
        w.hovered.bg_stroke = Stroke::new(1.0, self.text_dim.gamma_multiply(0.7));
        w.open.weak_bg_fill = self.input_bg;

        // Both slots: `set_theme` only takes effect on a later frame, so the
        // "current" theme may still be the other one right now.
        ctx.set_visuals_of(egui::Theme::Dark, visuals.clone());
        ctx.set_visuals_of(egui::Theme::Light, visuals);
        ctx.all_styles_mut(|style| {
            style.text_styles = [
                (TextStyle::Heading, FontId::new(size::XL, semi())),
                (TextStyle::Body, FontId::new(size::MD, FontFamily::Proportional)),
                (TextStyle::Button, FontId::new(size::MD, FontFamily::Proportional)),
                (TextStyle::Small, FontId::new(size::SM, FontFamily::Proportional)),
                (TextStyle::Monospace, FontId::new(12.0, FontFamily::Monospace)),
            ]
            .into();
            let s = &mut style.spacing;
            s.item_spacing = egui::vec2(8.0, 6.0);
            s.button_padding = egui::vec2(10.0, 4.0);
            s.interact_size = egui::vec2(40.0, CONTROL_H);
            s.combo_height = 320.0;
            s.window_margin = Margin::same(20);
            s.menu_margin = Margin::same(6);
            s.slider_width = 180.0;
            s.icon_width = 18.0;
            s.icon_width_inner = 10.0;
            s.icon_spacing = 8.0;
            // Thin, quiet scroll bars in the theme's own colours (not the text colour).
            s.scroll = egui::style::ScrollStyle {
                bar_width: 6.0,
                foreground_color: false,
                ..egui::style::ScrollStyle::floating()
            };
            style.interaction.selectable_labels = false;
            // Fades, slides and toggles happen at once when the system asks for less motion.
            style.animation_time = if reduce { 0.0 } else { 0.15 };
            // Text that doesn't fit wraps (labels that say `truncate` still cut) instead of
            // widening the row, which would push its neighbours and the window's edge out.
            style.wrap_mode = Some(egui::TextWrapMode::Wrap);
        });
    }
}

/// The accent as ink and as the fill of buttons. On light themes one shade does
/// both; on dark ones the ink is lighter and the fill deeper, so each stays readable.
fn accent_colors(accent: Accent, dark: bool) -> (Color32, Color32) {
    let rgb = Color32::from_rgb;
    let one = |c: Color32| (c, c);
    match (accent, dark) {
        (Accent::Blue, true) => (rgb(0x7F, 0xB0, 0xFF), rgb(0x2F, 0x6B, 0xDB)),
        (Accent::Blue, false) => one(rgb(0x1D, 0x5F, 0xD6)),
        (Accent::Teal, true) => (rgb(0x4C, 0xC3, 0xB2), rgb(0x0F, 0x7C, 0x70)),
        (Accent::Teal, false) => one(rgb(0x0B, 0x75, 0x69)),
        (Accent::Green, true) => (rgb(0x67, 0xC5, 0x87), rgb(0x2A, 0x7E, 0x48)),
        (Accent::Green, false) => one(rgb(0x1E, 0x7A, 0x3E)),
        (Accent::Amber, true) => (rgb(0xE0, 0xA3, 0x3E), rgb(0x99, 0x60, 0x10)),
        (Accent::Amber, false) => one(rgb(0x95, 0x5A, 0x00)),
        (Accent::Violet, true) => (rgb(0xAD, 0x97, 0xF5), rgb(0x72, 0x54, 0xD6)),
        (Accent::Violet, false) => one(rgb(0x65, 0x44, 0xC9)),
        (Accent::Rose, true) => (rgb(0xF0, 0x83, 0x9C), rgb(0xC9, 0x3F, 0x65)),
        (Accent::Rose, false) => one(rgb(0xC4, 0x2A, 0x55)),
    }
}

/// The semibold text family, for titles and emphasis.
pub fn semi() -> FontFamily {
    FontFamily::Name("semibold".into())
}

/// The icon font family.
pub fn icon_family() -> FontFamily {
    FontFamily::Name("icons".into())
}

/// Installs IBM Plex Sans (UI text) and the Lucide icon font. egui's bundled
/// fonts stay as fallbacks for what Plex doesn't cover. The Plex files are IBM's
/// own, unchanged: its licence reserves the name for those.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let add = |fonts: &mut FontDefinitions, name: &str, bytes: &'static [u8]| {
        fonts.font_data.insert(name.to_owned(), Arc::new(FontData::from_static(bytes)));
    };
    add(&mut fonts, "plex", include_bytes!("../assets/IBMPlexSans-Regular.ttf"));
    add(&mut fonts, "plex-semibold", include_bytes!("../assets/IBMPlexSans-SemiBold.ttf"));
    // Plex draws a little smaller than its size says.
    for name in ["plex", "plex-semibold"] {
        if let Some(data) = fonts.font_data.get_mut(name) {
            Arc::make_mut(data).tweak.scale = 1.04;
        }
    }
    add(&mut fonts, "lucide", include_bytes!("../assets/lucide-subset.ttf"));

    let fallbacks = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let mut proportional = vec!["plex".to_owned()];
    proportional.extend(fallbacks.iter().cloned());
    let mut semibold = vec!["plex-semibold".to_owned()];
    semibold.extend(fallbacks);
    fonts.families.insert(FontFamily::Proportional, proportional);
    fonts.families.insert(semi(), semibold);
    fonts.families.insert(icon_family(), vec!["lucide".to_owned()]);
    ctx.set_fonts(fonts);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(c: Color32) -> f32 {
        let f = |v: u8| {
            let v = v as f32 / 255.0;
            if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * f(c.r()) + 0.7152 * f(c.g()) + 0.0722 * f(c.b())
    }

    fn contrast(a: Color32, b: Color32) -> f32 {
        let (x, y) = (luminance(a), luminance(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    /// Every ink on every surface it can sit on, in every theme and accent.
    #[test]
    fn text_is_readable_in_every_theme() {
        for theme in [Theme::Light, Theme::Dark, Theme::Midnight, Theme::Ocean] {
            for accent in Accent::ALL {
                let p = Palette::new(theme, accent, false);
                for (name, bg) in [("bg", p.bg), ("card", p.card), ("sidebar", p.sidebar), ("hover", p.card_hover)] {
                    let body = contrast(p.text, bg);
                    assert!(body >= 7.0, "{theme:?}/{accent:?}: text on {name} is {body:.1}:1");
                    let inks = [
                        ("dim", p.text_dim),
                        ("accent", p.accent),
                        ("green", p.green),
                        ("yellow", p.yellow),
                        ("red", p.red),
                    ];
                    for (ink, c) in inks {
                        let k = contrast(c, bg);
                        assert!(k >= 4.5, "{theme:?}/{accent:?}: {ink} on {name} is {k:.1}:1");
                    }
                }
                // Text on the selection wash.
                let selected = crate::widgets::lerp_color(p.bg, p.accent, if p.dark { 0.15 } else { 0.10 });
                for (ink, c) in [("text", p.text), ("dim", p.text_dim), ("accent", p.accent)] {
                    let k = contrast(c, selected);
                    assert!(k >= 4.5, "{theme:?}/{accent:?}: {ink} on a selected row is {k:.1}:1");
                }
                for (name, fill) in [("accent", p.accent_fill), ("red", p.red_fill)] {
                    let on = contrast(p.on_accent, fill);
                    assert!(on >= 4.5, "{theme:?}/{accent:?}: text on a {name} button is {on:.1}:1");
                    let edge = contrast(fill, p.bg);
                    assert!(edge >= 3.0, "{theme:?}/{accent:?}: a {name} button on the canvas is {edge:.1}:1");
                }
            }
        }
    }
}
