//! Themes, accent colours, fonts and the egui style built from them.

use std::sync::Arc;

use egui::{
    Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Shadow, Stroke, TextStyle, Visuals,
};
use stewardget_core::{Accent, Category, Status, Theme};

/// Height shared by buttons, text fields, combo boxes and sliders, so rows of
/// mixed controls line up.
pub const CONTROL_H: f32 = 32.0;

/// Type scale (points). Body text is `MD`; everything else steps from it.
pub mod size {
    pub const SM: f32 = 12.5;
    pub const MD: f32 = 14.0;
    pub const LG: f32 = 16.0;
    pub const XL: f32 = 20.0;
    pub const DISPLAY: f32 = 34.0;
}

/// Corner radii. One step per kind of thing, so the same kind of element is
/// rounded the same way everywhere: `XS` tags and key caps, `SM` items inside
/// menus and lists, `MD` controls (buttons, fields, drop-downs, nav entries),
/// `LG` cards and tiles, `XL` large surfaces (the canvas, dialogs, the window).
/// Pills, toggles and round buttons stay fully round.
pub mod radius {
    pub const XS: u8 = 4;
    pub const SM: u8 = 6;
    pub const MD: u8 = 9;
    pub const LG: u8 = 12;
    pub const XL: u8 = 14;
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
    /// The canvas: the rounded surface pages are drawn on.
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
    pub accent: Color32,
    /// Text and icons drawn on top of `accent`.
    pub on_accent: Color32,
    /// The accent's partner hue: the far end of gradients (primary buttons, live
    /// progress, charts) and secondary highlights. Close enough in hue to read as
    /// one colour, far enough to give surfaces some life.
    pub accent2: Color32,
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
        let mut p = match theme {
            Theme::Light | Theme::System => Self {
                bg: rgb(247, 248, 251),
                sidebar: rgb(236, 238, 244),
                card: rgb(255, 255, 255),
                card_hover: rgb(241, 243, 249),
                border: rgb(224, 227, 236),
                control_border: rgb(208, 212, 223),
                input_bg: rgb(255, 255, 255),
                track: rgb(232, 234, 241),
                text: rgb(15, 17, 26),
                text_dim: rgb(86, 94, 114),
                accent: Color32::TRANSPARENT,
                on_accent: Color32::WHITE,
                accent2: Color32::TRANSPARENT,
                // Dark enough for small status text on the light background (4.5:1).
                green: rgb(4, 120, 87),
                yellow: rgb(180, 83, 9),
                red: rgb(220, 38, 38),
                dark: false,
            },
            Theme::Dark => Self {
                bg: rgb(15, 17, 25),
                sidebar: rgb(9, 10, 16),
                card: rgb(23, 26, 38),
                card_hover: rgb(32, 36, 52),
                border: rgb(39, 44, 62),
                control_border: rgb(58, 65, 88),
                input_bg: rgb(11, 13, 20),
                track: rgb(40, 45, 63),
                text: rgb(240, 242, 248),
                text_dim: rgb(158, 166, 190),
                ..Self::dark_base()
            },
            Theme::Midnight => Self {
                bg: rgb(9, 9, 11),
                sidebar: rgb(0, 0, 0),
                card: rgb(16, 16, 19),
                card_hover: rgb(25, 25, 30),
                border: rgb(32, 32, 38),
                control_border: rgb(52, 52, 60),
                input_bg: rgb(5, 5, 7),
                track: rgb(31, 31, 37),
                text: rgb(238, 238, 242),
                text_dim: rgb(145, 145, 157),
                ..Self::dark_base()
            },
            Theme::Ocean => Self {
                bg: rgb(11, 21, 37),
                sidebar: rgb(7, 14, 26),
                card: rgb(16, 29, 50),
                card_hover: rgb(23, 39, 65),
                border: rgb(30, 48, 77),
                control_border: rgb(46, 68, 104),
                input_bg: rgb(8, 17, 31),
                track: rgb(29, 46, 73),
                text: rgb(229, 237, 249),
                text_dim: rgb(143, 161, 189),
                ..Self::dark_base()
            },
        };
        let (a, b) = accent_colors(accent, p.dark);
        p.accent = a;
        p.accent2 = b;
        p.on_accent = if luminance(a) > 0.179 { Color32::BLACK } else { Color32::WHITE };
        p
    }

    fn dark_base() -> Self {
        Self {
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
            on_accent: Color32::WHITE,
            accent2: Color32::TRANSPARENT,
            green: Color32::from_rgb(52, 211, 153),
            yellow: Color32::from_rgb(251, 191, 36),
            red: Color32::from_rgb(248, 113, 113),
            dark: true,
        }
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

    /// Colour of a category: each kind of file has its own hue, so a list can be
    /// scanned by type at a glance. Tuned per theme to stay readable as an icon on
    /// a tint of itself.
    pub fn category(&self, category: Category) -> Color32 {
        const DARK: [(u8, u8, u8); 7] = [
            (244, 114, 182), // rose: video
            (167, 139, 250), // violet: audio
            (251, 191, 36),  // amber: images
            (96, 165, 250),  // blue: documents
            (251, 146, 60),  // orange: archives
            (45, 212, 191),  // teal: programs
            (163, 230, 53),  // lime: custom
        ];
        const LIGHT: [(u8, u8, u8); 7] =
            [(219, 39, 119), (124, 58, 237), (180, 110, 4), (37, 99, 235), (214, 76, 8), (13, 128, 118), (77, 124, 15)];
        let hue = |i: usize| {
            let (r, g, b) = if self.dark { DARK[i % 7] } else { LIGHT[i % 7] };
            Color32::from_rgb(r, g, b)
        };
        match category {
            Category::Video => hue(0),
            Category::Audio => hue(1),
            Category::Image => hue(2),
            Category::Document => hue(3),
            Category::Archive => hue(4),
            Category::Program => hue(5),
            Category::Other => self.text_dim,
            // Custom categories cycle through the palette, starting with a hue the
            // built-in ones don't use.
            Category::Custom(id) => hue(6 + id as usize),
        }
    }

    /// The two ends of primary buttons and live progress.
    pub fn gradient(&self) -> (Color32, Color32) {
        (self.accent, self.accent2)
    }

    /// A translucent wash of `color` for the fill behind a coloured icon, a status
    /// pill or a callout: strong enough to read as that colour on every surface.
    pub fn tint(&self, color: Color32) -> Color32 {
        color.gamma_multiply(if self.dark { 0.16 } else { 0.11 })
    }

    /// Fill of the selected row or navigation entry.
    pub fn selected_fill(&self) -> Color32 {
        self.accent.gamma_multiply(if self.dark { 0.17 } else { 0.10 })
    }

    /// Dimmed backdrop behind modal dialogs.
    pub fn backdrop(&self) -> Color32 {
        if self.dark { Color32::from_black_alpha(165) } else { Color32::from_rgba_unmultiplied(15, 17, 26, 90) }
    }

    /// Elevation: soft, neutral shadows that grow with `blur`. Dark themes need
    /// more opacity for the same perceived lift.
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

    /// Under a card: a soft lift that separates it from the canvas.
    pub fn card_shadow(&self) -> Shadow {
        self.shadow(1, 6)
    }

    /// A soft coloured halo under accent-filled controls (primary buttons, the
    /// live dot). Fainter on light themes, where colour carries further.
    pub fn glow(&self, color: Color32, blur: u8) -> Shadow {
        let strength = if self.dark { 0.40 } else { 0.28 };
        Shadow { offset: [0, 3], blur, spread: 0, color: color.gamma_multiply(strength) }
    }

    /// The hairline of light along the top edge of raised surfaces (cards, the
    /// canvas) that makes them read as lit from above.
    pub fn highlight(&self) -> Color32 {
        if self.dark { Color32::from_white_alpha(9) } else { Color32::from_white_alpha(180) }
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
        visuals.window_shadow = self.shadow(16, 48);
        visuals.popup_shadow = self.shadow(8, 24);
        visuals.extreme_bg_color = self.input_bg;
        visuals.text_edit_bg_color = Some(self.input_bg);
        visuals.code_bg_color = self.card_hover;
        visuals.faint_bg_color = self.card_hover;
        visuals.hyperlink_color = self.accent2;
        visuals.warn_fg_color = self.yellow;
        visuals.error_fg_color = self.red;
        visuals.selection.bg_fill = self.accent.gamma_multiply(if self.dark { 0.45 } else { 0.25 });
        visuals.selection.stroke = Stroke::new(1.5, self.accent);
        visuals.override_text_color = None;
        // Placeholder text must read as a hint, not as typed content.
        visuals.weak_text_color = Some(self.text_dim.gamma_multiply(0.8));
        visuals.slider_trailing_fill = true;
        visuals.handle_shape = egui::style::HandleShape::Circle;
        visuals.striped = false;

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
                (TextStyle::Monospace, FontId::new(13.0, FontFamily::Monospace)),
            ]
            .into();
            let s = &mut style.spacing;
            s.item_spacing = egui::vec2(8.0, 6.0);
            s.button_padding = egui::vec2(12.0, 5.0);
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

fn accent_colors(accent: Accent, dark: bool) -> (Color32, Color32) {
    // The accent and its gradient partner: a neighbouring hue of similar weight,
    // so text on either end stays readable (see the contrast test).
    let rgb = Color32::from_rgb;
    match (accent, dark) {
        (Accent::Violet, true) => (rgb(139, 108, 255), rgb(168, 85, 247)),
        (Accent::Violet, false) => (rgb(109, 74, 255), rgb(147, 51, 234)),
        (Accent::Blue, true) => (rgb(84, 142, 255), rgb(99, 102, 241)),
        (Accent::Blue, false) => (rgb(37, 99, 235), rgb(79, 70, 229)),
        (Accent::Teal, true) => (rgb(45, 212, 191), rgb(56, 189, 248)),
        (Accent::Teal, false) => (rgb(10, 120, 110), rgb(7, 120, 148)),
        (Accent::Green, true) => (rgb(74, 222, 128), rgb(45, 212, 191)),
        (Accent::Green, false) => (rgb(20, 128, 60), rgb(10, 120, 110)),
        (Accent::Amber, true) => (rgb(251, 191, 36), rgb(251, 146, 60)),
        (Accent::Amber, false) => (rgb(180, 92, 5), rgb(194, 65, 12)),
        (Accent::Rose, true) => (rgb(251, 113, 133), rgb(244, 114, 182)),
        (Accent::Rose, false) => (rgb(225, 29, 72), rgb(219, 39, 119)),
    }
}

fn luminance(c: Color32) -> f32 {
    let linear = |v: u8| {
        let v = v as f32 / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * linear(c.r()) + 0.7152 * linear(c.g()) + 0.0722 * linear(c.b())
}

/// The semibold Inter family, for titles and emphasis.
pub fn semi() -> FontFamily {
    FontFamily::Name("semibold".into())
}

/// The icon font family.
pub fn icon_family() -> FontFamily {
    FontFamily::Name("icons".into())
}

/// Installs Inter (UI text) and the Lucide icon font. egui's bundled fonts stay
/// as fallbacks for scripts Inter doesn't cover.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let add = |fonts: &mut FontDefinitions, name: &str, bytes: &'static [u8]| {
        fonts.font_data.insert(name.to_owned(), Arc::new(FontData::from_static(bytes)));
    };
    add(&mut fonts, "inter", include_bytes!("../assets/Inter-Regular.ttf"));
    add(&mut fonts, "inter-semibold", include_bytes!("../assets/Inter-SemiBold.ttf"));
    add(&mut fonts, "lucide", include_bytes!("../assets/lucide-subset.ttf"));

    let fallbacks = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let mut proportional = vec!["inter".to_owned()];
    proportional.extend(fallbacks.iter().cloned());
    let mut semibold = vec!["inter-semibold".to_owned()];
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

    /// Body text must be clearly readable and dimmed text at least AA-large readable
    /// on every surface it sits on, in every theme and accent.
    #[test]
    fn text_is_readable_in_every_theme() {
        for theme in [Theme::Light, Theme::Dark, Theme::Midnight, Theme::Ocean] {
            for accent in Accent::ALL {
                let p = Palette::new(theme, accent, false);
                for (name, bg) in [("bg", p.bg), ("card", p.card), ("sidebar", p.sidebar)] {
                    let body = contrast(p.text, bg);
                    let dim = contrast(p.text_dim, bg);
                    assert!(body >= 7.0, "{theme:?}/{accent:?}: text on {name} is {body:.1}:1");
                    assert!(dim >= 4.5, "{theme:?}/{accent:?}: dim text on {name} is {dim:.1}:1");
                }
                // Category icons sit on a tint of themselves on a card.
                for c in Category::ALL {
                    let fg = p.category(c);
                    let bg = crate::widgets::lerp_color(p.card, fg, if p.dark { 0.16 } else { 0.11 });
                    let k = contrast(fg, bg);
                    assert!(k >= 3.0, "{theme:?}/{accent:?}: {c:?} icon on its tint is {k:.1}:1");
                }
                let on = contrast(p.on_accent, p.accent);
                assert!(on >= 4.5, "{theme:?}/{accent:?}: text on the accent is {on:.1}:1");
                // Primary buttons run into the gradient's lighter end.
                let end = contrast(p.on_accent, p.gradient().1);
                assert!(end >= 4.5, "{theme:?}/{accent:?}: text on the gradient's end is {end:.1}:1");
            }
        }
    }
}
