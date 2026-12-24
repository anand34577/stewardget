//! Downweave's own window frame: the header doubles as the title bar, with
//! window buttons, dragging, double-click to maximise and resizable edges.
//! Used unless the system title bar is chosen in Settings.

use egui::viewport::ResizeDirection;
use egui::{Color32, CornerRadius, Id, Order, Rect, Response, Sense, Stroke, Ui, ViewportCommand, pos2, vec2};

use crate::theme::Palette;

/// Whether Downweave draws the window buttons itself (macOS keeps its traffic lights).
pub const OWN_BUTTONS: bool = !cfg!(target_os = "macos");

/// Width kept free for the macOS traffic lights at the top left.
pub const TRAFFIC_LIGHTS_W: f32 = if cfg!(target_os = "macos") { 72.0 } else { 0.0 };

fn maximized(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.viewport().maximized.unwrap_or(false) || i.viewport().fullscreen.unwrap_or(false))
}

/// Makes the empty parts of `rect` move the window, and a double-click
/// maximise or restore it. Call before adding the widgets on top of it.
pub fn drag_area(ui: &Ui, rect: Rect, id: &str) {
    let r = ui.interact(rect, Id::unique(("downweave-titlebar", id)), Sense::click_and_drag());
    if r.double_clicked() {
        let max = maximized(ui.ctx());
        ui.ctx().send_viewport_cmd(ViewportCommand::Maximized(!max));
    } else if r.drag_started_by(egui::PointerButton::Primary) {
        ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
    }
}

/// Height of the title bar Downweave draws on its small windows.
pub const DIALOG_BAR_H: f32 = 30.0;

/// A small window's content under Downweave's own title bar (title, drag
/// area, close and, if wanted, minimise), the same as the main window has when
/// the system title bar is switched off. With `own_bar` false the system draws
/// the bar and `add` simply runs. Returns what `add` returned and the height
/// the bar took, which is part of the window's height.
pub fn dialog_body<R>(
    ui: &mut Ui,
    p: &Palette,
    title: &str,
    own_bar: bool,
    minimize: bool,
    add: impl FnOnce(&mut Ui) -> R,
) -> (R, f32) {
    if !own_bar || !OWN_BUTTONS {
        return (add(ui), 0.0);
    }
    let full = ui.max_rect();
    let bar = Rect::from_min_size(full.min, vec2(full.width(), DIALOG_BAR_H));
    ui.painter().rect_filled(bar, CornerRadius::ZERO, p.sidebar);
    drag_area(ui, bar, "dialog");
    // The buttons fill the corner of the bar; the title gets what is left.
    let mut buttons = vec![(Caption::Close, "Close")];
    if minimize {
        buttons.push((Caption::Minimize, "Minimise"));
    }
    let title_area = bar.with_max_x(caption_buttons(ui, bar, &buttons, p) - 8.0);
    ui.scope_builder(
        egui::UiBuilder::new().max_rect(title_area).layout(egui::Layout::left_to_right(egui::Align::Center)),
        |ui| {
            ui.add_space(12.0);
            crate::widgets::logo(ui, 16.0);
            ui.add_space(4.0);
            ui.add(egui::Label::new(crate::lang::RichText::new(title).size(12.0).color(p.text_dim)).truncate());
        },
    );
    ui.painter().hline(bar.x_range(), bar.bottom(), Stroke::new(1.0, p.border));
    let body = full.with_min_y(bar.bottom() + 1.0);
    let inner = ui.scope_builder(egui::UiBuilder::new().max_rect(body), add).inner;
    (inner, DIALOG_BAR_H + 1.0)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Caption {
    Minimize,
    Maximize,
    Restore,
    Close,
}

/// Minimise, maximise/restore and close in the top right corner of the main
/// window, as high as the header `ui` is in.
pub fn window_buttons(ui: &mut Ui, p: &Palette) {
    let max = maximized(ui.ctx());
    let size = if max { (Caption::Restore, "Restore") } else { (Caption::Maximize, "Maximise") };
    let window = ui.ctx().content_rect();
    // The header has the same margin above and below its content.
    let header = ui.max_rect();
    let bar = window.with_max_y(header.bottom() + header.top() - window.top());
    let left = caption_buttons(ui, bar, &[(Caption::Close, "Close"), size, (Caption::Minimize, "Minimise")], p);
    ui.add_space((header.right() - left).max(0.0));
}

/// Draws the buttons from the right end of `bar` and does what they say.
/// Returns where they begin.
fn caption_buttons(ui: &Ui, bar: Rect, buttons: &[(Caption, &str)], p: &Palette) -> f32 {
    let mut right = bar.right();
    for &(kind, name) in buttons {
        let rect = Rect::from_min_max(pos2(right - CAPTION_W, bar.top()), pos2(right, bar.bottom()));
        if caption_button(ui, rect, kind, name, p).clicked() {
            ui.ctx().send_viewport_cmd(match kind {
                Caption::Close => ViewportCommand::Close,
                Caption::Minimize => ViewportCommand::Minimized(true),
                Caption::Maximize => ViewportCommand::Maximized(true),
                Caption::Restore => ViewportCommand::Maximized(false),
            });
        }
        right -= CAPTION_W;
    }
    right
}

/// Width of a window button.
const CAPTION_W: f32 = 44.0;

/// One window button, filling `rect` to the window's edge like the system's own.
/// No tooltip: everyone knows the signs, and it would cover the field below.
fn caption_button(ui: &Ui, rect: Rect, kind: Caption, name: &str, p: &Palette) -> Response {
    let response = ui.interact(rect, ui.scope_id().with(("caption", name)), Sense::click());
    let painter = ui.painter();
    let hovered = response.hovered();
    let pressed = response.is_pointer_button_down_on();
    let close = kind == Caption::Close;
    if hovered {
        let fill = match (close, pressed) {
            (true, false) => p.red_fill,
            (true, true) => crate::widgets::lerp_color(p.red_fill, Color32::BLACK, 0.18),
            (false, false) => p.card_hover,
            (false, true) => p.track,
        };
        painter.rect_filled(rect, CornerRadius::ZERO, fill);
    }
    let color = if close && hovered {
        Color32::WHITE
    } else if hovered {
        p.text
    } else {
        p.text_dim
    };
    let stroke = Stroke::new(1.3, color);
    let c = rect.center();
    let s = 5.0;
    match kind {
        Caption::Minimize => {
            painter.line_segment([c + vec2(-s, 0.0), c + vec2(s, 0.0)], stroke);
        }
        Caption::Maximize => {
            painter.rect_stroke(
                Rect::from_center_size(c, vec2(2.0 * s, 2.0 * s)),
                CornerRadius::same(2),
                stroke,
                egui::StrokeKind::Middle,
            );
        }
        Caption::Restore => {
            let front = Rect::from_center_size(c + vec2(-1.5, 1.5), vec2(2.0 * s - 2.0, 2.0 * s - 2.0));
            painter.rect_stroke(front, CornerRadius::same(2), stroke, egui::StrokeKind::Middle);
            // The window behind: only its top and right edges show.
            let (tl, tr, br) = (
                pos2(front.left() + 3.0, front.top() - 3.0),
                front.right_top() + vec2(3.0, -3.0),
                pos2(front.right() + 3.0, front.bottom() - 3.0),
            );
            painter.line_segment([tl, tr], stroke);
            painter.line_segment([tr, br], stroke);
        }
        Caption::Close => {
            painter.line_segment([c + vec2(-s, -s), c + vec2(s, s)], stroke);
            painter.line_segment([c + vec2(-s, s), c + vec2(s, -s)], stroke);
        }
    }
    response.widget_info(|| crate::lang::labeled(egui::Role::Button, true, name));
    response
}

/// Invisible handles along the window's edges that start an OS resize.
pub fn resize_edges(ctx: &egui::Context) {
    if !OWN_BUTTONS || maximized(ctx) {
        return;
    }
    let screen = ctx.content_rect();
    // Small corners, so that a click in the corner still reaches the close button.
    let (m, c) = (5.0, 6.0);
    let (l, r, t, b) = (screen.left(), screen.right(), screen.top(), screen.bottom());
    let edges = [
        (Rect::from_min_max(pos2(l, t), pos2(l + c, t + c)), ResizeDirection::NorthWest),
        (Rect::from_min_max(pos2(r - c, t), pos2(r, t + c)), ResizeDirection::NorthEast),
        (Rect::from_min_max(pos2(l, b - c), pos2(l + c, b)), ResizeDirection::SouthWest),
        (Rect::from_min_max(pos2(r - c, b - c), pos2(r, b)), ResizeDirection::SouthEast),
        (Rect::from_min_max(pos2(l + c, t), pos2(r - c, t + m)), ResizeDirection::North),
        (Rect::from_min_max(pos2(l + c, b - m), pos2(r - c, b)), ResizeDirection::South),
        (Rect::from_min_max(pos2(l, t + c), pos2(l + m, b - c)), ResizeDirection::West),
        (Rect::from_min_max(pos2(r - m, t + c), pos2(r, b - c)), ResizeDirection::East),
    ];
    for (i, (rect, dir)) in edges.into_iter().enumerate() {
        // Corners are small squares, edges thin strips; all above everything else.
        egui::Area::new(Id::unique(("downweave-resize", i))).order(Order::Foreground).fixed_pos(rect.min).show(
            ctx,
            |ui| {
                let (_, r) = ui.allocate_exact_size(rect.size(), Sense::drag());
                if r.hovered() || r.dragged() {
                    ctx.set_cursor_icon(cursor(dir));
                }
                if r.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_pressed()) {
                    ctx.send_viewport_cmd(ViewportCommand::BeginResize(dir));
                }
            },
        );
    }
}

fn cursor(dir: ResizeDirection) -> egui::CursorIcon {
    use egui::CursorIcon as C;
    match dir {
        ResizeDirection::North => C::ResizeNorth,
        ResizeDirection::South => C::ResizeSouth,
        ResizeDirection::East => C::ResizeEast,
        ResizeDirection::West => C::ResizeWest,
        ResizeDirection::NorthEast => C::ResizeNorthEast,
        ResizeDirection::NorthWest => C::ResizeNorthWest,
        ResizeDirection::SouthEast => C::ResizeSouthEast,
        ResizeDirection::SouthWest => C::ResizeSouthWest,
    }
}

/// A hairline around the window where it has no system border of its own.
/// Windows keeps one (with rounded corners and a shadow) for frameless
/// windows; a second line there would not meet it at the corners.
pub fn outline(ctx: &egui::Context, p: &Palette) {
    if !OWN_BUTTONS || cfg!(windows) || maximized(ctx) {
        return;
    }
    let painter = ctx.layer_painter(egui::LayerId::new(Order::Foreground, Id::unique("downweave-outline")));
    painter.rect_stroke(
        ctx.content_rect(),
        CornerRadius::ZERO,
        Stroke::new(1.0, if p.dark { p.border } else { p.control_border }),
        egui::StrokeKind::Inside,
    );
}
