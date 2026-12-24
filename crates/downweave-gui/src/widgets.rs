//! Custom-painted widgets: buttons, progress bars, the connection map and charts.

use downweave_core::util::{format_bytes, format_speed};
use downweave_core::{DayTotal, DownloadView, Status};
use egui::epaint::PathStroke;
use egui::{
    Align2, Color32, CornerRadius, FontId, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind, Ui, Vec2, pos2, vec2,
};

use crate::icons::{self, Icon};
use crate::lang::{Hint, Say, Tip};
use crate::theme::{CAPS_TRACKING, CONTROL_H, Palette, radius};

pub fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    // `Color32` holds premultiplied components: mixing them as such is also right
    // for translucent colours (a wash fading to nothing stays the same hue).
    Color32::from_rgba_premultiplied(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()), l(a.a(), b.a()))
}

/// A value that follows `target` smoothly instead of jumping to it. Moves of less
/// than `step` are taken at once: they would not be seen, and a list of slow
/// downloads must not keep the screen busy. Jumps at once with less motion.
fn glide(ui: &Ui, last: Option<f32>, target: f32, step: f32) -> f32 {
    let Some(last) = last.filter(|_| !crate::theme::reduced_motion()) else { return target };
    if (target - last).abs() <= step {
        return target;
    }
    let dt = ui.input(|i| i.stable_dt).min(0.1);
    ui.ctx().request_repaint_after(FRAME);
    last + (target - last) * (1.0 - (-dt * 10.0).exp())
}

/// Pause between the frames of a slow animation: smooth enough, at half the work.
const FRAME: std::time::Duration = std::time::Duration::from_millis(33);

/// Hover and focus fades of controls: 0 to 1 while `on`.
pub fn fade(ui: &Ui, id: egui::Id, on: bool) -> f32 {
    ui.ctx().animate_bool_with_time(id, on, if crate::theme::reduced_motion() { 0.0 } else { 0.1 })
}

/// The file-type mark of a large row: a sheet with the icon and the extension.
/// Neutral on purpose; colour in a list means state, not kind.
pub fn paint_file_tile(painter: &egui::Painter, rect: Rect, icon: Icon, ext: &str, p: &Palette) {
    painter.rect(
        rect,
        CornerRadius::same(radius::MD),
        if p.dark { p.card_hover } else { p.sidebar },
        Stroke::NONE,
        StrokeKind::Inside,
    );
    let tagged = rect.height() >= 40.0 && !ext.is_empty();
    let glyph = (rect.height() * if tagged { 0.4 } else { 0.5 }).round();
    let center = if tagged { rect.center() - vec2(0.0, rect.height() * 0.11) } else { rect.center() };
    icons::paint(painter, Rect::from_center_size(center, Vec2::splat(glyph)), icon, p.text_dim);
    if tagged {
        let text: String = ext.chars().take(4).collect::<String>().to_uppercase();
        let size = (rect.height() * 0.19).clamp(8.5, 10.5);
        let galley = painter.lay(text, FontId::new(size, crate::theme::semi()), p.text_dim);
        let at = pos2(rect.center().x - galley.size().x / 2.0, rect.bottom() - size * 0.95 - galley.size().y / 2.0);
        painter.galley(at, galley, p.text_dim);
    }
}

/// Lower-case extension of a file name ("" when it has none).
pub fn extension(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && ext.len() <= 5 => ext,
        _ => "",
    }
}

/// One figure of a [`stat_strip`]: what it is, its value and what it compares to.
pub struct Stat<'a> {
    pub label: &'a str,
    pub value: String,
    pub sub: String,
    /// Something is wrong with this figure: its caption is drawn in red.
    pub alert: bool,
    /// Tooltip; figures with one can be clicked.
    pub tip: &'a str,
}

/// Figures side by side on the page itself, divided by hairlines. Wraps to rows
/// of two when narrow. Returns the figure that was clicked.
pub fn stat_strip(ui: &mut Ui, stats: &[Stat<'_>], p: &Palette) -> Option<usize> {
    const H: f32 = 64.0;
    let width = ui.available_width();
    let per_row = if width >= stats.len() as f32 * 170.0 { stats.len() } else { 2 }.max(1);
    let rows = stats.len().div_ceil(per_row);
    let (area, _) = ui.allocate_exact_size(vec2(width, H * rows as f32), Sense::hover());
    let rule = Stroke::new(1.0, p.border);
    let mut clicked = None;
    for (i, s) in stats.iter().enumerate() {
        let (row, col) = (i / per_row, i % per_row);
        let w = width / per_row as f32;
        let cell = Rect::from_min_size(area.min + vec2(col as f32 * w, row as f32 * H), vec2(w, H));
        let clickable = !s.tip.is_empty();
        let id = ui.scope_id().with(("stat", s.label));
        let r = ui.interact(cell, id, if clickable { Sense::click() } else { Sense::hover() });
        let hot = fade(ui, id.with("hover"), clickable && r.hovered());
        let painter = ui.painter();
        if col == 0 {
            painter.hline(area.x_range(), cell.top(), rule);
        } else {
            painter.vline(cell.left(), cell.top() + 10.0..=cell.bottom() - 8.0, rule);
        }
        let x = cell.left() + if col == 0 { 0.0 } else { 18.0 };
        let room = cell.right() - 12.0 - x;
        let small = FontId::proportional(crate::theme::size::SM);
        let label = fit_text(painter, s.label, &small, room);
        painter.say(
            pos2(x, cell.top() + 16.0),
            Align2::LEFT_CENTER,
            label,
            small.clone(),
            lerp_color(p.text_dim, p.text, hot),
        );
        let font = FontId::new(crate::theme::size::XL - 1.0, crate::theme::semi());
        let value = fit_text(painter, &s.value, &font, room);
        painter.say(pos2(x, cell.top() + 34.0), Align2::LEFT_CENTER, value, font, p.text);
        let color = if s.alert { p.red } else { p.text_dim };
        let sub = fit_text(painter, &s.sub, &small, room);
        painter.say(pos2(x, cell.top() + 51.0), Align2::LEFT_CENTER, sub, small, color);
        if clickable {
            if r.has_focus() {
                focus_ring(ui, cell.shrink(4.0), radius::MD, p);
            }
            let spoken = format!("{}: {}, {}", s.label, s.value, s.sub);
            r.widget_info(|| crate::lang::labeled(egui::Role::Button, true, &spoken));
            if r.tip(s.tip).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                clicked = Some(i);
            }
        }
    }
    clicked
}

/// An outlined icon button for card rows; `primary` fills it with the accent.
pub fn row_button(ui: &mut Ui, icon: Icon, tooltip: &str, primary: bool, p: &Palette) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(CONTROL_H), Sense::click());
    let painter = ui.painter();
    let hovered = response.hovered();
    let pressed = response.is_pointer_button_down_on();
    let hot = fade(ui, response.id.with("hover"), hovered);
    let (fill, stroke) = match (primary, pressed) {
        (true, true) => (lerp_color(p.accent_fill, Color32::BLACK, 0.16), Stroke::NONE),
        (true, false) => (lerp_color(p.accent_fill, Color32::BLACK, 0.08 * hot), Stroke::NONE),
        (false, true) => (p.track, Stroke::new(1.0, p.control_border)),
        (false, false) => {
            (p.card_hover.gamma_multiply(hot), Stroke::new(1.0, lerp_color(p.border, p.control_border, hot)))
        }
    };
    painter.rect(rect, CornerRadius::same(radius::MD), fill, stroke, StrokeKind::Inside);
    if response.has_focus() {
        focus_ring(ui, rect, radius::MD, p);
    }
    let color = if primary {
        p.on_accent
    } else if hovered {
        p.text
    } else {
        p.text_dim
    };
    icons::paint(painter, Rect::from_center_size(rect.center(), Vec2::splat(15.0)), icon, color);
    response.widget_info(|| crate::lang::labeled(egui::Role::Button, true, tooltip));
    response.tip(tooltip).on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Where the pieces of a file sit: `(from, to, head)` as fractions of the whole,
/// `head` telling whether a connection is writing at `to`.
fn pieces(d: &DownloadView) -> Vec<(f32, f32, bool)> {
    let whole = |f: f32| if f > 0.0 { vec![(0.0, f.min(1.0), false)] } else { Vec::new() };
    match d.total.filter(|&t| t > 0) {
        Some(total) if !d.segments.is_empty() && d.status != Status::Completed => d
            .segments
            .iter()
            .filter(|s| s.done > 0 || s.active)
            .map(|s| {
                let at = |b: u64| (b.min(total) as f64 / total as f64) as f32;
                let head = s.start.saturating_add(s.done).min(s.end);
                (at(s.start), at(head), s.active && head < s.end && d.status == Status::Downloading)
            })
            .collect(),
        _ => whole(d.fraction().unwrap_or(0.0)),
    }
}

/// The progress bar, and the mark of this app: the file as a ribbon, with every
/// piece drawn where it belongs in the file and a tick where a connection is
/// writing. Eight connections show as eight growing pieces, not as one number.
///
/// A bar that fills up turns green and, unless `keep_done`, steps out of the way:
/// a finished download needs no bar.
pub fn paint_progress(ui: &Ui, rect: Rect, d: &DownloadView, keep_done: bool, p: &Palette) {
    let done = d.status == Status::Completed;
    let id = egui::Id::unique(("downweave-bar", d.id));
    let linger = if crate::theme::reduced_motion() { 0.0 } else { 1.6 };
    let t = ui.ctx().animate_bool_with_time(id.with("done"), done, linger);
    let opacity = if done && !keep_done { 1.0 - ((t - 0.6) / 0.4).clamp(0.0, 1.0) } else { 1.0 };
    if opacity <= 0.0 {
        return;
    }
    let mut painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    painter.multiply_opacity(opacity);
    let round = CornerRadius::same(2);
    painter.rect_filled(rect, round, p.track);
    let ink = match d.status {
        // Finished and stopped bars are quieter, so the ones still moving are what the eye finds.
        Status::Completed => lerp_color(p.track, p.green, if keep_done { 0.55 + 0.45 * (1.0 - t) } else { 1.0 }),
        Status::Downloading | Status::Connecting | Status::Verifying => p.accent,
        s => lerp_color(p.track, p.status(s), 0.7),
    };
    if d.fraction().is_none() && d.status.is_active() {
        // Size unknown: a travelling slice says "working", or a still wash with less motion.
        if crate::theme::reduced_motion() {
            painter.rect_filled(rect, round, ink.gamma_multiply(0.45));
        } else {
            let w = rect.width() * 0.3;
            let x = rect.left() + (ui.input(|i| i.time) as f32 * 0.6).fract() * (rect.width() + w) - w;
            painter.rect_filled(Rect::from_min_size(pos2(x, rect.top()), vec2(w, rect.height())), round, ink);
            ui.ctx().request_repaint_after(FRAME);
        }
        return;
    }
    let pieces = pieces(d);
    // Where each piece was drawn last, found by where it starts, so its end can glide on.
    let before: Vec<(f32, f32)> = ui.data(|m| m.get_temp(id)).unwrap_or_default();
    let mut now = Vec::with_capacity(pieces.len());
    let heads = pieces.len() <= (rect.width() / 6.0) as usize;
    for &(from, to, head) in &pieces {
        let last = before.iter().find(|b| b.0 == from).map(|b| b.1);
        let end = glide(ui, last, to, 0.6 / rect.width().max(1.0));
        now.push((from, end));
        // A hairline of the track shows where one piece ends and the next begins.
        let gap = if from > 0.0 && heads { 1.0 } else { 0.0 };
        let x0 = rect.left() + rect.width() * from + gap;
        let x1 = (rect.left() + rect.width() * end).max(x0 + if to > from { 1.5 } else { 0.0 });
        let square = CornerRadius::same(if pieces.len() == 1 { 2 } else { 0 });
        painter.rect_filled(Rect::from_min_max(pos2(x0, rect.top()), pos2(x1, rect.bottom())), square, ink);
        if head && heads {
            let tick = Rect::from_min_max(pos2(x1, rect.top()), pos2(x1 + 1.5, rect.bottom()));
            painter.rect_filled(tick, CornerRadius::ZERO, p.text);
        }
    }
    if now != before {
        ui.data_mut(|m| m.insert_temp(id, now));
    }
}

/// IDM-style connection map: the file as a grid of blocks, each shaded by how
/// much of it is downloaded, with the blocks where connections are currently
/// writing highlighted.
pub fn connection_map(ui: &mut Ui, d: &DownloadView, p: &Palette, height: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let painter = ui.painter_at(rect);
    let cell = 9.0;
    let gap = 2.0;
    let cols = ((rect.width() + gap) / (cell + gap)).floor().max(1.0) as usize;
    let rows = ((rect.height() + gap) / (cell + gap)).floor().max(1.0) as usize;
    let n = cols * rows;
    let total = d.total.unwrap_or(0);
    let done_all = d.status == Status::Completed;
    let ink = p.status(d.status);

    for i in 0..n {
        let (cx, cy) = (i % cols, i / cols);
        let min = rect.min + vec2(cx as f32 * (cell + gap), cy as f32 * (cell + gap));
        let block = Rect::from_min_size(min, Vec2::splat(cell));
        let (a, b) = if total > 0 {
            ((total as f64 * i as f64 / n as f64) as u64, (total as f64 * (i + 1) as f64 / n as f64) as u64)
        } else {
            (0, 0)
        };
        let (ratio, active) = if done_all {
            (1.0, false)
        } else if total == 0 || d.segments.is_empty() {
            let f = d.fraction().unwrap_or(0.0);
            (if (i as f32) < f * n as f32 { 1.0 } else { 0.0 }, false)
        } else {
            let mut covered = 0u64;
            let mut active = false;
            for s in &d.segments {
                let head = s.start + s.done;
                let (lo, hi) = (a.max(s.start), b.min(head));
                if hi > lo {
                    covered += hi - lo;
                }
                active |= s.active && head >= a && head < b && head < s.end;
            }
            (covered as f32 / (b - a).max(1) as f32, active)
        };
        let color = if active {
            // Connection heads: brightest block in dark themes, darkest in light ones.
            p.text
        } else if ratio <= 0.0 {
            p.track
        } else {
            lerp_color(p.track, ink, 0.3 + 0.6 * ratio)
        };
        painter.rect_filled(block, CornerRadius::same(1), color);
    }
    response
}

/// What a chart remembers between frames, to move smoothly from one reading to the next.
#[derive(Clone, Default)]
struct ChartState {
    /// The newest readings, to notice when another one arrives.
    tail: Vec<f32>,
    arrived: f64,
    max: f32,
}

/// Chart of `values`, newest at the right edge, with a hover read-out. New
/// readings scroll in, and the scale eases to a new peak.
pub fn area_chart(ui: &mut Ui, values: &[f32], size: Vec2, color: Color32, p: &Palette) -> Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter_at(rect.expand2(vec2(0.0, 2.0)));
    let rule = Stroke::new(1.0, p.border.gamma_multiply(0.7));
    for i in 1..=4 {
        painter.hline(rect.x_range(), rect.top() + rect.height() * i as f32 / 4.0, rule);
    }
    if values.len() < 2 {
        painter.say(rect.center(), Align2::CENTER_CENTER, "No data yet", FontId::proportional(12.0), p.text_dim);
        return response;
    }
    let time = ui.input(|i| i.time);
    let mut state: ChartState = ui.data(|d| d.get_temp(response.id)).unwrap_or_default();
    let tail = &values[values.len().saturating_sub(6)..];
    if state.tail != tail {
        // The first reading seen is already where it belongs.
        state.arrived = if state.tail.is_empty() { f64::MIN } else { time };
        state.tail = tail.to_vec();
    }
    let interval = downweave_core::SAMPLE_INTERVAL_MS as f64 / 1000.0;
    let moving = !crate::theme::reduced_motion() && values.last().is_some_and(|&v| v > 0.0);
    // How far the newest reading still has to travel, in samples.
    let lag = if moving { 1.0 - ((time - state.arrived) / interval).clamp(0.0, 1.0) as f32 } else { 0.0 };
    if lag > 0.0 {
        ui.ctx().request_repaint_after(FRAME);
    }
    let peak = values.iter().copied().fold(1.0f32, f32::max);
    let max = glide(ui, Some(state.max).filter(|&m| m > 0.0), peak * 1.15, peak * 0.01);
    state.max = max;
    ui.data_mut(|d| d.insert_temp(response.id, state));

    let n = downweave_core::HISTORY_LEN.max(values.len());
    let offset = n - values.len();
    let point = |i: usize, v: f32| {
        pos2(
            rect.left() + rect.width() * ((i + offset) as f32 + lag) / (n - 1) as f32,
            rect.bottom() - rect.height() * (v / max).clamp(0.0, 1.0),
        )
    };
    let points: Vec<Pos2> = values.iter().enumerate().map(|(i, &v)| point(i, v)).collect();
    // One flat, light tone under the line.
    let under = color.gamma_multiply(if p.dark { 0.14 } else { 0.09 });
    let mut fill = egui::epaint::Mesh::default();
    for pt in &points {
        fill.colored_vertex(*pt, under);
        fill.colored_vertex(pos2(pt.x, rect.bottom()), under);
    }
    for i in 0..points.len() as u32 - 1 {
        fill.add_triangle(i * 2, i * 2 + 1, i * 2 + 2);
        fill.add_triangle(i * 2 + 1, i * 2 + 3, i * 2 + 2);
    }
    painter.add(Shape::mesh(fill));
    painter.add(Shape::line(points, PathStroke::new(1.5, color)));
    painter.say(
        rect.left_top() + vec2(0.0, 1.0),
        Align2::LEFT_TOP,
        if peak > 1.0 { format_speed(peak as f64) } else { String::new() },
        FontId::proportional(11.0),
        p.text_dim,
    );

    if let Some(hover) = response.hover_pos() {
        let i = (((hover.x - rect.left()) / rect.width() * (n - 1) as f32).round() as usize).saturating_sub(offset);
        if let Some(&v) = values.get(i) {
            let pt = point(i, v);
            painter.line_segment(
                [pos2(pt.x, rect.top()), pos2(pt.x, rect.bottom())],
                Stroke::new(1.0, p.text_dim.gamma_multiply(0.5)),
            );
            painter.circle_filled(pt, 3.5, color);
            let ago = (values.len() - 1 - i) as f32 * downweave_core::SAMPLE_INTERVAL_MS as f32 / 1000.0;
            let align = if pt.x > rect.center().x { Align2::RIGHT_BOTTOM } else { Align2::LEFT_BOTTOM };
            painter.say(
                pt + vec2(0.0, -8.0),
                align,
                format!("{} · {ago:.0}s ago", format_speed(v as f64)),
                FontId::proportional(12.0),
                p.text,
            );
        }
    }
    response
}

/// Daily totals as vertical bars with hover read-outs.
pub fn day_bars(ui: &mut Ui, days: &[DayTotal], p: &Palette, height: f32) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let painter = ui.painter_at(rect.expand(4.0));
    let chart = Rect::from_min_max(rect.min + vec2(16.0, 14.0), pos2(rect.max.x - 16.0, rect.max.y - 16.0));
    let max = days.iter().map(|d| d.bytes).max().unwrap_or(0).max(1) as f32;
    let slot = chart.width() / days.len().max(1) as f32;
    let bar_w = (slot * 0.62).max(2.0);
    let hovered = response.hover_pos().map(|h| ((h.x - chart.left()) / slot).floor() as usize);
    for (i, d) in days.iter().enumerate() {
        let x = chart.left() + slot * (i as f32 + 0.5);
        let h = (d.bytes as f32 / max * chart.height()).max(if d.bytes > 0 { 3.0 } else { 1.0 });
        let bar = Rect::from_center_size(pos2(x, chart.bottom() - h / 2.0), vec2(bar_w, h));
        let color = if d.bytes == 0 {
            p.track
        } else if hovered == Some(i) {
            p.text
        } else {
            p.accent
        };
        painter.rect_filled(bar, CornerRadius { nw: 2, ne: 2, sw: 0, se: 0 }, color);
        // Counted from the newest day, so the last label never crowds the one before it.
        if (days.len() - 1 - i).is_multiple_of((days.len() / 8).max(1)) {
            painter.say(
                pos2(x, rect.bottom()),
                Align2::CENTER_BOTTOM,
                d.label(),
                FontId::proportional(10.5),
                p.text_dim,
            );
        }
        if hovered == Some(i) {
            painter.say(
                pos2(x, bar.top() - 3.0),
                Align2::CENTER_BOTTOM,
                format_bytes(d.bytes),
                FontId::proportional(12.0),
                p.text,
            );
        }
    }
}

/// Counts per hour of the day as bars; the busiest hour is highlighted.
pub fn hour_bars(ui: &mut Ui, hours: &[u32; 24], p: &Palette, height: f32) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let painter = ui.painter_at(rect.expand(4.0));
    let chart = Rect::from_min_max(rect.min + vec2(4.0, 14.0), pos2(rect.max.x - 4.0, rect.max.y - 14.0));
    let max = (*hours.iter().max().unwrap_or(&0)).max(1) as f32;
    let slot = chart.width() / 24.0;
    let hovered = response.hover_pos().map(|h| ((h.x - chart.left()) / slot).floor() as usize);
    let busiest = hours.iter().enumerate().max_by_key(|(_, n)| **n).map(|(h, _)| h);
    for (h, &n) in hours.iter().enumerate() {
        let x = chart.left() + slot * (h as f32 + 0.5);
        let bar_h = (n as f32 / max * chart.height()).max(if n > 0 { 3.0 } else { 1.0 });
        let bar = Rect::from_center_size(pos2(x, chart.bottom() - bar_h / 2.0), vec2((slot * 0.7).max(2.0), bar_h));
        let color = if hovered == Some(h) {
            p.text
        } else if busiest == Some(h) {
            p.accent
        } else {
            lerp_color(p.track, p.accent, 0.45)
        };
        painter.rect_filled(bar, CornerRadius { nw: 2, ne: 2, sw: 0, se: 0 }, if n == 0 { p.track } else { color });
        if h % 6 == 0 {
            painter.say(
                pos2(x, rect.bottom()),
                Align2::CENTER_BOTTOM,
                format!("{h:02}"),
                FontId::proportional(10.5),
                p.text_dim,
            );
        }
        if hovered == Some(h) {
            painter.say(
                pos2(x, bar.top() - 3.0),
                Align2::CENTER_BOTTOM,
                format!("{n} · {h:02}:00"),
                FontId::proportional(12.0),
                p.text,
            );
        }
    }
}

/// GitHub-style calendar: one column per week, one cell per day, shaded by
/// bytes. `days` is oldest first and should end today.
pub fn heatmap(ui: &mut Ui, days: &[DayTotal], p: &Palette) {
    const GAP: f32 = 3.0;
    // Small square cells, like a calendar; the card does not stretch them to its width.
    let weeks = days.len().div_ceil(7) + 1;
    let cell_size = ((ui.available_width() - 4.0) / weeks as f32 - GAP).clamp(9.0, 18.0);
    let size = vec2(weeks as f32 * (cell_size + GAP), 7.0 * (cell_size + GAP));
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width().max(size.x), size.y), Sense::hover());
    let painter = ui.painter_at(rect);
    let max = days.iter().map(|d| d.bytes).max().unwrap_or(0).max(1) as f32;
    // Weekday of the first day: day 0 of the epoch was a Thursday.
    let first_dow = days.first().map_or(0, |d| (d.day + 3).rem_euclid(7)) as usize;
    let hover = response.hover_pos();
    let mut tip = None;
    for (i, d) in days.iter().enumerate() {
        let slot = first_dow + i;
        let (col, row) = (slot / 7, slot % 7);
        let cell = Rect::from_min_size(
            rect.min + vec2(col as f32 * (cell_size + GAP), row as f32 * (cell_size + GAP)),
            Vec2::splat(cell_size),
        );
        let color = if d.bytes == 0 {
            lerp_color(p.card, p.track, 0.6)
        } else {
            // Four steps read better than a continuous scale.
            let step = ((d.bytes as f32 / max).sqrt() * 4.0).ceil().clamp(1.0, 4.0);
            lerp_color(p.card, p.accent, step * 0.25)
        };
        painter.rect_filled(cell, CornerRadius::same(2), color);
        if hover.is_some_and(|h| cell.expand(GAP / 2.0).contains(h)) {
            painter.rect_stroke(cell, CornerRadius::same(3), Stroke::new(1.5, p.text), StrokeKind::Outside);
            tip = Some(format!("{}  ·  {}", d.label(), format_bytes(d.bytes)));
        }
    }
    if let Some(tip) = tip {
        response.tip(tip);
    }
}

/// Horizontal share bar.
pub fn share_bar(ui: &mut Ui, fraction: f32, color: Color32, p: &Palette) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 4.0), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(2), p.track);
    let fill = Rect::from_min_size(rect.min, vec2(rect.width() * fraction.clamp(0.0, 1.0), rect.height()));
    ui.painter().rect_filled(fill, CornerRadius::same(2), color);
}

/// Paints an icon at a fixed size into the layout.
pub fn icon(ui: &mut Ui, icon: Icon, size: f32, color: Color32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    icons::paint(ui.painter(), rect, icon, color);
    response
}

/// A count at the right of a navigation entry: a plain figure, no badge.
pub fn paint_count(painter: &egui::Painter, right_center: Pos2, count: usize, color: Color32) {
    painter.say(right_center, Align2::RIGHT_CENTER, grouped(count), FontId::proportional(12.0), color);
}

/// Square, borderless icon button.
pub fn icon_button(ui: &mut Ui, icon: Icon, tooltip: &str, p: &Palette) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(CONTROL_H), Sense::click());
    let hot = fade(ui, response.id.with("hover"), response.hovered());
    if hot > 0.0 {
        let fill = if response.is_pointer_button_down_on() { p.track } else { p.card_hover.gamma_multiply(hot) };
        ui.painter().rect_filled(rect, CornerRadius::same(radius::MD), fill);
    }
    if response.has_focus() {
        focus_ring(ui, rect, radius::MD, p);
    }
    let color = lerp_color(p.text_dim, p.text, hot);
    icons::paint(ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(17.0)), icon, color);
    response.widget_info(|| crate::lang::labeled(egui::Role::Button, true, tooltip));
    response.tip(tooltip).on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Keyboard focus outline, drawn just outside `rect`. Every hand-painted control
/// draws it, so Tab always shows where it is.
pub fn focus_ring(ui: &Ui, rect: Rect, r: u8, p: &Palette) {
    ui.painter().rect_stroke(
        rect.expand(2.5),
        CornerRadius::same(r + 3),
        Stroke::new(2.0, p.accent.gamma_multiply(0.85)),
        StrokeKind::Middle,
    );
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonKind {
    Primary,
    Ghost,
    Danger,
    /// Flat toolbar button: no background until hovered.
    Tool,
}

/// A fully painted button with an optional leading icon. Every kind has the
/// same height as text fields ([`CONTROL_H`]).
pub fn button(ui: &mut Ui, kind: ButtonKind, icon: Option<Icon>, text: &str, enabled: bool, p: &Palette) -> Response {
    let (fill, hover, fg, stroke) = match kind {
        ButtonKind::Primary => {
            (p.accent_fill, lerp_color(p.accent_fill, Color32::BLACK, 0.1), p.on_accent, Stroke::NONE)
        }
        ButtonKind::Danger => (p.red_fill, lerp_color(p.red_fill, Color32::BLACK, 0.1), p.on_accent, Stroke::NONE),
        ButtonKind::Ghost => (p.card, p.card_hover, p.text, Stroke::new(1.0, p.control_border)),
        ButtonKind::Tool => (p.card_hover.gamma_multiply(0.0), p.card_hover, p.text, Stroke::NONE),
    };
    let solid = matches!(kind, ButtonKind::Primary | ButtonKind::Danger);
    // Disabled buttons use neutral colours in every theme so the label stays readable.
    let (fill, hover, fg, stroke) = if enabled {
        (fill, hover, fg, stroke)
    } else {
        let muted = lerp_color(p.text_dim, p.bg, 0.35);
        match kind {
            ButtonKind::Primary | ButtonKind::Danger => (p.track, p.track, muted, Stroke::NONE),
            ButtonKind::Ghost => (p.card, p.card, muted, Stroke::new(1.0, p.border)),
            ButtonKind::Tool => (Color32::TRANSPARENT, Color32::TRANSPARENT, muted, Stroke::NONE),
        }
    };
    let family = if solid { crate::theme::semi() } else { egui::FontFamily::Proportional };
    let galley = ui.painter().lay(text.to_owned(), FontId::new(13.0, family), fg);
    let icon_w = match icon {
        Some(_) if text.is_empty() => 16.0,
        Some(_) => 22.0,
        None => 0.0,
    };
    let pad = if text.is_empty() { 6.0 } else { 12.0 };
    let size = vec2((galley.size().x + icon_w + pad * 2.0).max(CONTROL_H), CONTROL_H);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(size, sense);
    // Icon-only buttons would otherwise have no name for a screen reader.
    let accessible_name = match icon {
        Some(icon) if text.is_empty() => format!("{icon:?}"),
        _ => text.to_owned(),
    };
    response.widget_info(|| crate::lang::labeled(egui::Role::Button, enabled, accessible_name.clone()));
    let painter = ui.painter();
    let pressed = enabled && response.is_pointer_button_down_on();
    let hot = fade(ui, response.id.with("hover"), enabled && response.hovered());
    let fill = match (pressed, solid) {
        (true, true) => lerp_color(fill, Color32::BLACK, 0.18),
        (true, false) => p.track,
        (false, _) => lerp_color(fill, hover, hot),
    };
    let stroke = if kind == ButtonKind::Ghost && enabled {
        Stroke::new(1.0, lerp_color(p.control_border, p.text_dim, 0.4 * hot))
    } else {
        stroke
    };
    painter.rect(rect, CornerRadius::same(radius::MD), fill, stroke, StrokeKind::Inside);
    if enabled && response.has_focus() {
        focus_ring(ui, rect, radius::MD, p);
    }
    let painter = ui.painter();
    let content_w = galley.size().x + icon_w;
    let mut x = rect.center().x - content_w / 2.0;
    if let Some(icon) = icon {
        let color = if kind == ButtonKind::Tool && enabled { lerp_color(p.text_dim, fg, hot) } else { fg };
        icons::paint(painter, Rect::from_min_size(pos2(x, rect.center().y - 8.0), Vec2::splat(16.0)), icon, color);
        x += icon_w;
    }
    painter.galley(pos2(x, rect.center().y - galley.size().y / 2.0), galley, fg);
    if enabled { response.on_hover_cursor(egui::CursorIcon::PointingHand) } else { response }
}

/// Width [`button`] will take for `text`, to centre a row of buttons.
pub fn button_width(ui: &Ui, icon: bool, text: &str, solid: bool) -> f32 {
    let family = if solid { crate::theme::semi() } else { egui::FontFamily::Proportional };
    let text_w = ui.painter().lay(text.to_owned(), FontId::new(13.0, family), Color32::WHITE).size().x;
    let icon_w = match (icon, text.is_empty()) {
        (true, true) => 16.0,
        (true, false) => 24.0,
        (false, _) => 0.0,
    };
    let pad = if text.is_empty() { 6.0 } else { 12.0 };
    (text_w + icon_w + pad * 2.0).max(CONTROL_H)
}

/// Single-line text field with the standard height, padding and outline.
pub fn input(text: &mut String) -> egui::TextEdit<'_> {
    egui::TextEdit::singleline(text)
        .margin(egui::Margin::symmetric(9, 5))
        .min_size(vec2(0.0, CONTROL_H))
        .align(egui::Align2::LEFT_CENTER)
}

thread_local! {
    /// What the setting or form row being drawn is called. Switches and sliders
    /// have no text of their own, and screen readers need a name for them.
    static NAME: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

/// Runs `add` with `name` as the name of the switches and sliders in it.
pub fn named<R>(name: &str, add: impl FnOnce() -> R) -> R {
    let before = NAME.replace(name.to_owned());
    let result = add();
    NAME.replace(before);
    result
}

fn current_name() -> String {
    NAME.with_borrow(Clone::clone)
}

/// What an amount field holds while it is on screen.
#[derive(Clone, Default)]
struct Amount {
    text: String,
    unit: usize,
    /// The value it stands for; another one means it was changed elsewhere.
    value: u64,
}

const AMOUNT_UNITS: [(&str, u64); 4] = [("KB", 1 << 10), ("MB", 1 << 20), ("GB", 1 << 30), ("TB", 1 << 40)];

/// A number without needless zeros: 1.5, 2, 0.25.
fn short_number(v: f64) -> String {
    let text = format!("{v:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// Works out bytes from what was typed: a bare number counts in `unit`, and
/// "500k" or "2 MB" say their own. `None`: not an amount.
fn amount_of(text: &str, unit: u64) -> Option<u64> {
    let text = text.trim();
    if text.is_empty() {
        return Some(0);
    }
    match text.replace(',', ".").parse::<f64>() {
        Ok(n) if n.is_finite() && n >= 0.0 => Some((n * unit as f64).round() as u64),
        Ok(_) => None,
        Err(_) => downweave_core::util::parse_size(text),
    }
}

/// A number and its unit; empty means no limit. `per` follows the unit ("/s").
fn amount_input(
    ui: &mut Ui,
    id: &str,
    value: &mut u64,
    width: f32,
    units: std::ops::RangeInclusive<usize>,
    per: &str,
    low: (u64, &str),
) -> Response {
    let id = egui::Id::unique(("downweave-amount", id));
    let derive = |v: u64| {
        if v == 0 {
            // MB/s for a speed, GB for a month's data.
            return Amount { unit: *units.start() + 1, ..Amount::default() };
        }
        let unit = units.clone().rev().find(|&u| v >= AMOUNT_UNITS[u].1).unwrap_or(*units.start());
        Amount { text: short_number(v as f64 / AMOUNT_UNITS[unit].1 as f64), unit, value: v }
    };
    let mut state =
        ui.data(|d| d.get_temp::<Amount>(id)).filter(|s| s.value == *value).unwrap_or_else(|| derive(*value));
    ui.spacing_mut().item_spacing.x = 4.0;
    let hint = if per.is_empty() { "no limit" } else { "unlimited" };
    let unit_w = 66.0;
    let mut r = ui.add(input(&mut state.text).hint(hint).desired_width((width - unit_w - 4.0).max(64.0)));
    let before = state.unit;
    egui::ComboBox::from_id_salt(id.with("unit"))
        .icon(|ui, rect, _visuals, open| {
            let icon = if open { Icon::CaretUp } else { Icon::CaretDown };
            let color = ui.visuals().weak_text_color();
            icons::paint(ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(13.0)), icon, color);
        })
        .width(unit_w)
        .selected_text(format!("{}{per}", AMOUNT_UNITS[state.unit].0))
        .show_ui(ui, |ui| {
            for u in units.clone() {
                ui.selectable_value(&mut state.unit, u, format!("{}{per}", AMOUNT_UNITS[u].0));
            }
        });
    let parsed = amount_of(&state.text, AMOUNT_UNITS[state.unit].1);
    if (r.changed() || state.unit != before)
        && let Some(v) = parsed
    {
        if v != *value {
            r.mark_changed();
        }
        *value = v;
        state.value = v;
    }
    let warn = ui.visuals().warn_fg_color;
    if parsed.is_none() {
        ui.label(crate::lang::RichText::new("Type a number, such as 2").size(12.0).color(warn));
    } else if *value > 0 && *value < low.0 && !r.has_focus() {
        ui.label(crate::lang::RichText::new(low.1).size(12.0).color(warn));
    }
    ui.data_mut(|d| d.insert_temp(id, state));
    r
}

/// A speed limit bound to bytes per second: a number and KB/s, MB/s or GB/s;
/// empty = unlimited. "500k" or "2M" can be typed too.
pub fn speed_input(ui: &mut Ui, id: &str, value: &mut u64, width: f32) -> Response {
    amount_input(ui, id, value, width, 0..=2, "/s", (32 << 10, "Very slow"))
}

/// An amount of data in MB, GB or TB; empty = no limit.
pub fn data_input(ui: &mut Ui, id: &str, value: &mut u64, width: f32) -> Response {
    amount_input(ui, id, value, width, 1..=3, "", (100 << 20, "Used up very quickly"))
}

/// Multi-line text field with the standard padding and outline.
pub fn input_multiline(text: &mut String) -> egui::TextEdit<'_> {
    egui::TextEdit::multiline(text).margin(egui::Margin::symmetric(9, 6))
}

/// Text field plus a trailing button; together they fill the row.
pub fn input_with_button(
    ui: &mut Ui,
    text: &mut String,
    hint: &str,
    icon: Icon,
    label: &str,
    p: &Palette,
) -> (Response, bool) {
    ui.horizontal(|ui| {
        let label_w = ui.painter().lay(label.to_owned(), FontId::proportional(13.0), p.text).size().x;
        let button_w = if label.is_empty() { CONTROL_H } else { label_w + 46.0 };
        let field_w = (ui.available_width() - button_w - ui.spacing().item_spacing.x).max(80.0);
        let field = ui.add(input(text).hint(hint).desired_width(field_w));
        let clicked = button(ui, ButtonKind::Ghost, Some(icon), label, true, p).clicked();
        (field, clicked)
    })
    .inner
}

/// Folder text field with Browse and a menu of recently used folders.
/// Returns whether the user changed the folder.
pub fn folder_field(ui: &mut Ui, dir: &mut String, recent: &[std::path::PathBuf], p: &Palette) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        let extra = if recent.is_empty() { 0.0 } else { CONTROL_H + ui.spacing().item_spacing.x };
        let label_w = ui.painter().lay("Browse".to_owned(), FontId::proportional(13.0), p.text).size().x;
        let field_w = (ui.available_width() - label_w - 46.0 - extra - ui.spacing().item_spacing.x).max(80.0);
        changed |= ending_input(ui, dir, "", field_w, p).changed();
        if button(ui, ButtonKind::Ghost, Some(Icon::FolderOpen), "Browse", true, p).clicked() {
            let start = std::path::Path::new(dir.trim());
            let picker =
                if start.is_dir() { rfd::FileDialog::new().set_directory(start) } else { rfd::FileDialog::new() };
            if let Some(folder) = picker.pick_folder() {
                *dir = folder.display().to_string();
                changed = true;
            }
        }
        if !recent.is_empty() {
            let r = button(ui, ButtonKind::Ghost, Some(Icon::History), "", true, p).tip("Recent folders");
            egui::Popup::menu(&r).show(|ui| {
                ui.set_min_width(300.0);
                ui.label(crate::lang::RichText::new("Recent folders").size(12.0).color(p.text_dim));
                for folder in recent {
                    let text = folder.display().to_string();
                    if ui.selectable_label(*dir == text, &text).clicked() {
                        *dir = text;
                        changed = true;
                        ui.close();
                    }
                }
            });
        }
    });
    changed
}

/// A text field for a path or file name. While nobody types in it, a text that
/// is too long loses its middle, so the folder or the file type at the end shows.
pub fn ending_input(ui: &mut Ui, text: &mut String, hint: &str, width: f32, p: &Palette) -> Response {
    let r = ui.add(input(text).hint(hint).desired_width(width));
    if r.has_focus() || text.is_empty() {
        return r;
    }
    let font = egui::TextStyle::Body.resolve(ui.style());
    let inside = r.rect.shrink2(vec2(9.0, 2.0));
    let short = elide_middle(ui.painter(), text, &font, inside.width());
    if short == *text {
        return r;
    }
    let shown = r.rect.shrink(2.0);
    ui.painter().rect_filled(shown, CornerRadius::same(radius::SM), ui.visuals().text_edit_bg_color());
    ui.painter().say(inside.left_center(), egui::Align2::LEFT_CENTER, short, font, p.text);
    r.tip(text.as_str())
}

/// Segmented control: one choice out of a few, shown side by side.
pub fn segmented<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, &str)], p: &Palette) -> Response {
    let font = FontId::proportional(13.0);
    let widths: Vec<f32> = options
        .iter()
        .map(|(_, label)| ui.painter().lay((*label).to_owned(), font.clone(), p.text).size().x + 26.0)
        .collect();
    let total = widths.iter().sum::<f32>() + 6.0;
    let (rect, mut response) = ui.allocate_exact_size(vec2(total, CONTROL_H), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(radius::MD), p.track);
    // The thumb slides to the chosen option.
    if let Some(i) = options.iter().position(|(o, _)| *o == *value) {
        let time = if crate::theme::reduced_motion() { 0.0 } else { 0.14 };
        let left = widths[..i].iter().sum::<f32>();
        let left = ui.ctx().animate_value_with_time(response.id.with("thumb-x"), left, time);
        let width = ui.ctx().animate_value_with_time(response.id.with("thumb-w"), widths[i], time);
        let thumb =
            Rect::from_min_size(pos2(rect.left() + 3.0 + left, rect.top() + 3.0), vec2(width, rect.height() - 6.0));
        let fill = if p.dark { lerp_color(p.track, p.text, 0.14) } else { p.card };
        ui.painter().rect_filled(thumb, CornerRadius::same(radius::SM), fill);
    }
    let mut x = rect.left() + 3.0;
    for ((option, label), w) in options.iter().zip(widths) {
        let cell = Rect::from_min_size(pos2(x, rect.top() + 3.0), vec2(w, rect.height() - 6.0));
        let r = ui.interact(cell, response.id.with(label), Sense::click());
        let selected = *value == *option;
        let color = if selected || r.hovered() { p.text } else { p.text_dim };
        let family = if selected { crate::theme::semi() } else { egui::FontFamily::Proportional };
        ui.painter().say(cell.center(), Align2::CENTER_CENTER, *label, FontId::new(13.0, family), color);
        if r.has_focus() {
            focus_ring(ui, cell, radius::SM, p);
        }
        r.widget_info(|| crate::lang::selected(egui::Role::RadioButton, true, selected, *label));
        if r.clicked() && !selected {
            *value = *option;
            response.mark_changed();
        }
        r.on_hover_cursor(egui::CursorIcon::PointingHand);
        x += w;
    }
    response
}

/// A compact `[−] 8 [+]` number control. Returns whether the value changed.
/// The minus and plus are drawn, not typed, so they look the same in every font.
pub fn stepper(
    ui: &mut Ui,
    value: &mut usize,
    range: std::ops::RangeInclusive<usize>,
    tooltip: &str,
    p: &Palette,
) -> bool {
    let before = *value;
    let h = 24.0;
    let step = |ui: &mut Ui, plus: bool, enabled: bool| {
        let (rect, r) = ui.allocate_exact_size(vec2(h, h), if enabled { Sense::click() } else { Sense::hover() });
        let hovered = enabled && r.hovered();
        let fill = if hovered { p.card_hover } else { p.card };
        ui.painter().rect(
            rect,
            CornerRadius::same(radius::SM),
            fill,
            Stroke::new(1.0, p.control_border),
            StrokeKind::Inside,
        );
        let color = if !enabled {
            p.text_dim.gamma_multiply(0.5)
        } else if hovered {
            p.text
        } else {
            p.text_dim
        };
        let c = rect.center();
        let stroke = Stroke::new(1.6, color);
        ui.painter().line_segment([c - vec2(5.0, 0.0), c + vec2(5.0, 0.0)], stroke);
        if plus {
            ui.painter().line_segment([c - vec2(0.0, 5.0), c + vec2(0.0, 5.0)], stroke);
        }
        let r = r.tip(tooltip);
        if enabled { r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() } else { false }
    };
    ui.spacing_mut().item_spacing.x = 4.0;
    if step(ui, false, *value > *range.start()) {
        *value -= 1;
    }
    let (rect, _) = ui.allocate_exact_size(vec2(26.0, h), Sense::hover());
    ui.painter().say(rect.center(), Align2::CENTER_CENTER, value.to_string(), FontId::proportional(13.0), p.text);
    if step(ui, true, *value < *range.end()) {
        *value += 1;
    }
    *value != before
}

/// A switch.
pub fn toggle(ui: &mut Ui, on: &mut bool, p: &Palette) -> Response {
    let (rect, mut response) = ui.allocate_exact_size(vec2(36.0, 20.0), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let t = ui.ctx().animate_bool_responsive(response.id, *on);
    // Off is darker than a border, so it reads as a switch and not as a disabled one.
    let track = lerp_color(lerp_color(p.control_border, p.text_dim, 0.35), p.accent_fill, t);
    ui.painter().rect_filled(rect, CornerRadius::same(10), track);
    let x = egui::lerp((rect.left() + 10.0)..=(rect.right() - 10.0), t);
    let knob = pos2(x, rect.center().y);
    ui.painter().circle_filled(knob, 7.0, Color32::WHITE);
    if response.has_focus() {
        focus_ring(ui, rect, 10, p);
    }
    let state = *on;
    response.widget_info(|| crate::lang::selected(egui::Role::Switch, true, state, current_name()));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// One of several choices, over the full width: a dot, what it is, and a detail
/// such as its size at the right edge.
pub fn choice_row(ui: &mut Ui, on: bool, enabled: bool, label: &str, detail: &str, p: &Palette) -> Response {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), sense);
    let t = ui.ctx().animate_bool_responsive(response.id, on);
    let painter = ui.painter();
    if on {
        painter.rect_filled(rect, CornerRadius::same(radius::MD), p.selected_fill());
    } else if enabled && response.hovered() {
        painter.rect_filled(rect, CornerRadius::same(radius::MD), p.card_hover);
    }
    let dot = pos2(rect.left() + 18.0, rect.center().y);
    let ring = lerp_color(lerp_color(p.control_border, p.text_dim, 0.35), p.accent_fill, t);
    painter.circle(dot, 7.5, lerp_color(p.input_bg, p.accent_fill, t), Stroke::new(1.5, ring));
    painter.circle_filled(dot, 3.0 * t, Color32::WHITE);
    let ink = if enabled { p.text } else { lerp_color(p.text_dim, p.bg, 0.35) };
    let right = rect.right_center() - vec2(12.0, 0.0);
    let detail = painter.say(right, Align2::RIGHT_CENTER, detail, FontId::proportional(12.0), p.text_dim);
    let font = FontId::proportional(13.0);
    let text = fit_text(painter, label, &font, detail.left() - rect.left() - 48.0);
    painter.say(pos2(rect.left() + 36.0, rect.center().y), Align2::LEFT_CENTER, text, font, ink);
    if response.has_focus() {
        focus_ring(ui, rect, radius::MD, p);
    }
    response.widget_info(|| crate::lang::selected(egui::Role::RadioButton, enabled, on, label));
    response
}

/// A tick box with its label, in the accent colour when ticked.
pub fn checkbox(ui: &mut Ui, on: &mut bool, label: &str, p: &Palette) -> Response {
    let galley = ui.painter().lay(label.to_owned(), FontId::proportional(13.0), p.text);
    let text_w = if label.is_empty() { 0.0 } else { galley.size().x + 8.0 };
    let (rect, mut response) = ui.allocate_exact_size(vec2(18.0 + text_w, 24.0), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let t = ui.ctx().animate_bool_responsive(response.id, *on);
    let tick = Rect::from_center_size(pos2(rect.left() + 9.0, rect.center().y), Vec2::splat(17.0));
    let edge = lerp_color(lerp_color(p.control_border, p.text_dim, 0.35), p.accent_fill, t);
    let painter = ui.painter();
    let corner = CornerRadius::same(radius::SM);
    painter.rect(tick, corner, lerp_color(p.input_bg, p.accent_fill, t), Stroke::new(1.5, edge), StrokeKind::Inside);
    if t > 0.0 {
        icons::paint(painter, tick.shrink(3.0), Icon::Check, Color32::WHITE.gamma_multiply(t));
    }
    painter.galley(pos2(tick.right() + 8.0, rect.center().y - galley.size().y / 2.0), galley, p.text);
    if response.has_focus() {
        focus_ring(ui, tick, radius::SM, p);
    }
    let state = *on;
    response.widget_info(|| crate::lang::selected(egui::Role::CheckBox, true, state, label));
    response
}

/// Shows or hides more fields: an arrow and a label, without a button's
/// padding, so that it lines up with the fields around it.
pub fn disclosure(ui: &mut Ui, label: &str, open: bool, p: &Palette) -> Response {
    let galley = ui.painter().lay(label.to_owned(), FontId::proportional(13.0), p.text);
    let (rect, response) = ui.allocate_exact_size(vec2(galley.size().x + 20.0, CONTROL_H), Sense::click());
    let hot = fade(ui, response.id.with("hover"), response.hovered());
    let arrow = Rect::from_center_size(pos2(rect.left() + 7.0, rect.center().y), Vec2::splat(14.0));
    let icon = if open { Icon::CaretUp } else { Icon::CaretDown };
    icons::paint(ui.painter(), arrow, icon, lerp_color(p.text_dim, p.text, hot));
    ui.painter().galley(pos2(rect.left() + 20.0, rect.center().y - galley.size().y / 2.0), galley, p.text);
    if response.has_focus() {
        focus_ring(ui, rect, radius::SM, p);
    }
    response.widget_info(|| crate::lang::selected(egui::Role::Button, true, open, label));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A label + control row inside forms; labels share one column width.
pub fn form_row<R>(ui: &mut Ui, label: &str, p: &Palette, add: impl FnOnce(&mut Ui) -> R) -> R {
    form_row_w(ui, FORM_LABEL_W, label, p, add)
}

/// A [`form_row`] with its own label column width, for small windows with short labels.
pub fn form_row_w<R>(ui: &mut Ui, label_w: f32, label: &str, p: &Palette, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.horizontal(|ui| {
        form_label(ui, label_w, label, p);
        named(label, || add(ui))
    })
    .inner
}

/// A [`form_row`] for a field several lines high: the label stays by its first line.
pub fn form_area<R>(ui: &mut Ui, label: &str, p: &Palette, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.horizontal_top(|ui| {
        form_label(ui, FORM_LABEL_W, label, p);
        named(label, || add(ui))
    })
    .inner
}

/// Request headers as two boxes per line, a name and a value. `text` keeps one
/// `Name: value` per line, and an empty row waits below the last one.
pub fn header_rows(ui: &mut Ui, text: &mut String, p: &Palette) {
    let mut rows: Vec<(String, String)> = text
        .lines()
        .map(|l| {
            let (k, v) = l.split_once(':').unwrap_or((l, ""));
            (k.to_owned(), v.strip_prefix(' ').unwrap_or(v).to_owned())
        })
        .filter(|(k, v)| !k.is_empty() || !v.is_empty())
        .collect();
    rows.push(Default::default());
    let (last, mut changed, mut remove) = (rows.len() - 1, false, None);
    ui.vertical(|ui| {
        for (i, (name, value)) in rows.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                let width = ui.available_width();
                let id = ui.scope_id().with(("header", i));
                let (a, b) = if i == 0 { ("e.g. Cookie", "value") } else { ("another one", "value") };
                let r = ui.add(input(name).id(id.with("name")).hint(a).desired_width(width * 0.34 - 20.0));
                r.widget_info(|| crate::lang::labeled(egui::Role::TextInput, true, "Header name"));
                changed |= r.changed();
                let r = ui.add(input(value).id(id.with("value")).hint(b).desired_width(if i < last {
                    width * 0.66 - 50.0
                } else {
                    f32::INFINITY
                }));
                r.widget_info(|| crate::lang::labeled(egui::Role::TextInput, true, "Header value"));
                changed |= r.changed();
                if i < last && icon_button(ui, Icon::Close, "Remove this header", p).clicked() {
                    remove = Some(i);
                }
            });
        }
    });
    if let Some(i) = remove {
        rows.remove(i);
        changed = true;
    }
    if changed {
        *text = rows
            .iter()
            .filter(|(k, v)| !k.is_empty() || !v.is_empty())
            .map(|(k, v)| format!("{}: {v}", k.replace(':', "")))
            .collect::<Vec<_>>()
            .join("\n");
    }
}

/// Width of the label column, the same in every form.
pub const FORM_LABEL_W: f32 = 82.0;

fn form_label(ui: &mut Ui, width: f32, label: &str, p: &Palette) {
    let (rect, _) = ui.allocate_exact_size(vec2(width, CONTROL_H), Sense::hover());
    ui.painter().say(rect.left_center(), Align2::LEFT_CENTER, label, FontId::proportional(13.0), p.text_dim);
}

/// The Downweave logo, drawn as shapes so it is sharp at any size and zoom
/// (the same outline as in `tools/gen_icons.py`, on a 1024 canvas without the margin).
pub fn logo(ui: &mut Ui, size: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let k = size / 944.0;
    let at = |x: f32, y: f32| rect.min + vec2(x - 40.0, y - 40.0) * k;
    let painter = ui.painter();
    painter.rect_filled(rect, 230.0 * k, Color32::from_rgb(29, 95, 214));
    let strips: [&[(f32, f32)]; 3] = [
        &[(212.0, 420.0), (388.0, 420.0), (388.0, 724.4), (212.0, 566.0)],
        &[(424.0, 212.0), (600.0, 212.0), (600.0, 756.8), (512.0, 836.0), (424.0, 756.8)],
        &[(636.0, 420.0), (812.0, 420.0), (812.0, 566.0), (636.0, 724.4)],
    ];
    for strip in strips {
        let points = strip.iter().map(|&(x, y)| at(x, y)).collect();
        painter.add(egui::Shape::convex_polygon(points, Color32::WHITE, Stroke::NONE));
    }
    response
}

/// A part of a page: a hairline above it and room to breathe, no box around it.
pub fn part<R>(ui: &mut Ui, p: &Palette, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.painter().hline(ui.available_rect_before_wrap().x_range(), ui.cursor().top(), Stroke::new(1.0, p.border));
    ui.add_space(14.0);
    let r = ui
        .vertical(|ui| {
            ui.set_min_width(ui.available_width());
            add(ui)
        })
        .inner;
    ui.add_space(18.0);
    r
}

/// Upper-case text in the caption style, for painting.
pub fn caps_galley(ui: &Ui, text: &str, size: f32, color: Color32) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::default();
    job.append(
        &crate::lang::tr(text),
        0.0,
        egui::TextFormat {
            font_id: FontId::proportional(size),
            extra_letter_spacing: CAPS_TRACKING,
            color,
            ..Default::default()
        },
    );
    ui.painter().layout_job(job)
}

/// The title at the top of a page: one size and row height, so the content
/// starts at the same place on every page.
pub fn page_title(ui: &mut Ui, text: &str, p: &Palette) {
    let font = FontId::new(crate::theme::size::XL + 2.0, crate::theme::semi());
    let galley = ui.painter().lay(text.to_owned(), font, p.text);
    let (rect, response) = ui.allocate_exact_size(vec2(galley.size().x, CONTROL_H), Sense::hover());
    ui.painter().galley(pos2(rect.left(), rect.center().y - galley.size().y / 2.0), galley, p.text);
    response.widget_info(|| crate::lang::labeled(egui::Role::Label, true, text));
}

/// A card or section title, in sentence case.
pub fn caption(ui: &mut Ui, text: &str, p: &Palette) {
    ui.label(crate::lang::RichText::new(text).size(14.0).family(crate::theme::semi()).color(p.text));
}

/// A card title row: caption on the left and an optional action link on the
/// right. Returns whether the link was clicked.
pub fn card_header(ui: &mut Ui, title: &str, link: Option<&str>, p: &Palette) -> bool {
    let mut clicked = false;
    ui.horizontal(|ui| {
        caption(ui, title, p);
        if let Some(link) = link {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let galley = ui.painter().lay(link.to_owned(), FontId::proportional(12.0), p.accent);
                let (rect, r) = ui.allocate_exact_size(galley.size() + vec2(18.0, 4.0), Sense::click());
                let color = if r.hovered() { p.text } else { p.text_dim };
                ui.painter().say(rect.left_center(), Align2::LEFT_CENTER, link, FontId::proportional(12.0), color);
                icons::paint(
                    ui.painter(),
                    Rect::from_center_size(rect.right_center() - vec2(6.0, 0.0), Vec2::splat(12.0)),
                    Icon::External,
                    color,
                );
                clicked = r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked();
            });
        }
    });
    ui.add_space(6.0);
    clicked
}

/// A sidebar section title that folds its section away when clicked.
/// Returns whether the section is open; the choice is remembered.
pub fn section(ui: &mut Ui, text: &str, p: &Palette) -> bool {
    let id = egui::Id::unique(("downweave-section", text));
    let open = ui.ctx().data_mut(|d| *d.get_persisted_mut_or(id, true));
    let width = ui.available_width().min(150.0);
    let (rect, r) = ui.allocate_exact_size(vec2(width, 20.0), Sense::click());
    let color = if r.hovered() { p.text } else { p.text_dim.gamma_multiply(0.85) };
    let mut job = egui::text::LayoutJob::default();
    job.append(
        &crate::lang::tr(text),
        0.0,
        egui::TextFormat { font_id: FontId::new(11.5, crate::theme::semi()), color, ..Default::default() },
    );
    let galley = ui.painter().layout_job(job);
    let text_w = galley.size().x;
    let x = rect.left() + 10.0;
    ui.painter().galley(pos2(x, rect.center().y - galley.size().y / 2.0), galley, color);
    // Folded sections always show their caret, so it is clear something is hidden.
    if r.hovered() || !open {
        // A drawn chevron: down when open, right when folded.
        let c = pos2(x + text_w + 10.0, rect.center().y);
        let pts = if open {
            vec![c + vec2(-3.5, -1.75), c + vec2(0.0, 1.75), c + vec2(3.5, -1.75)]
        } else {
            vec![c + vec2(-1.75, -3.5), c + vec2(1.75, 0.0), c + vec2(-1.75, 3.5)]
        };
        ui.painter().add(Shape::line(pts, PathStroke::new(1.4, color)));
    }
    if r.tip(if open { "Fold away" } else { "Show" }).clicked() {
        ui.ctx().data_mut(|d| d.insert_persisted(id, !open));
        return !open;
    }
    open
}

/// Coloured status dot.
pub fn dot(painter: &egui::Painter, center: Pos2, color: Color32) {
    painter.circle_filled(center, 3.5, color);
}

/// Paints a status: a mark in its colour and the words beside it. Only problems
/// colour their words too; a finished download has a check mark instead of a dot,
/// so no state is told apart by hue alone. Returns the rect used.
pub fn paint_status(
    painter: &egui::Painter,
    left_center: Pos2,
    text: &str,
    color: Color32,
    max_w: f32,
    p: &Palette,
) -> Rect {
    let fg = if color == p.red || color == p.yellow {
        color
    } else if color == p.accent {
        p.text
    } else {
        p.text_dim
    };
    let font = FontId::proportional(12.0);
    let text = fit_text(painter, text, &font, (max_w - STATUS_MARK).max(0.0));
    let galley = painter.lay(text, font, fg);
    let rect = Rect::from_min_size(
        pos2(left_center.x, left_center.y - 11.0),
        vec2((galley.size().x + STATUS_MARK).min(max_w.max(0.0)), 22.0),
    );
    let mark = rect.left_center() + vec2(5.0, 0.0);
    if color == p.green {
        icons::paint(painter, Rect::from_center_size(mark, Vec2::splat(13.0)), Icon::Check, color);
    } else {
        dot(painter, mark, color);
    }
    painter.galley(pos2(rect.left() + STATUS_MARK, rect.center().y - galley.size().y / 2.0), galley, fg);
    rect
}

/// Room for the mark in front of a status.
const STATUS_MARK: f32 = 16.0;

/// Width [`paint_status`] takes for `text`.
pub fn status_width(painter: &egui::Painter, text: &str) -> f32 {
    painter.lay(text.to_owned(), FontId::proportional(12.0), Color32::WHITE).size().x + STATUS_MARK
}

/// [`paint_status`] placed in the layout.
pub fn status(ui: &mut Ui, text: &str, color: Color32, p: &Palette) -> Response {
    let w = status_width(ui.painter(), text);
    let (rect, response) = ui.allocate_exact_size(vec2(w, 22.0), Sense::hover());
    paint_status(ui.painter(), rect.left_center(), text, color, w, p);
    response
}

/// A small toggle chip: tinted with the accent when on.
pub fn chip(ui: &mut Ui, label: &str, on: bool, p: &Palette) -> Response {
    let family = if on { crate::theme::semi() } else { egui::FontFamily::Proportional };
    let font = FontId::new(12.0, family);
    let galley = ui.painter().lay(label.to_owned(), font.clone(), p.text);
    let (rect, response) = ui.allocate_exact_size(galley.size() + vec2(20.0, 10.0), Sense::click());
    let (fill, fg, stroke) = if on {
        (p.selected_fill(), p.accent, Stroke::new(1.0, p.accent.gamma_multiply(0.55)))
    } else if response.hovered() {
        (p.card_hover, p.text, Stroke::new(1.0, p.control_border))
    } else {
        (p.card, p.text_dim, Stroke::new(1.0, p.border))
    };
    ui.painter().rect(rect, CornerRadius::same(radius::MD), fill, stroke, egui::StrokeKind::Inside);
    ui.painter().say(rect.center(), egui::Align2::CENTER_CENTER, label, font, fg);
    if response.has_focus() {
        focus_ring(ui, rect, radius::MD, p);
    }
    response.widget_info(|| crate::lang::selected(egui::Role::Button, true, on, label));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A drop-down styled like the text fields: a field-coloured box with a
/// chevron, and an open list with roomy rows and the accent tint on the
/// chosen one. Use it in place of `egui::ComboBox::from_id_salt`.
pub fn dropdown(p: &Palette, id_salt: impl std::hash::Hash + std::fmt::Debug) -> egui::ComboBox<'static> {
    let p = *p;
    egui::ComboBox::from_id_salt(id_salt)
        .icon(move |ui, rect, _visuals, open| {
            let (icon, color) = if open { (Icon::CaretUp, p.accent) } else { (Icon::CaretDown, p.text_dim) };
            icons::paint(ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(13.0)), icon, color);
        })
        .popup_style(egui::style::StyleModifier::new(move |style| {
            style.spacing.button_padding = vec2(10.0, 6.0);
            style.spacing.item_spacing.y = 2.0;
            style.spacing.interact_size.y = 30.0;
            let v = &mut style.visuals;
            v.selection.bg_fill = p.selected_fill();
            v.selection.stroke = Stroke::new(1.0, p.text);
            v.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
            v.widgets.inactive.bg_stroke = Stroke::NONE;
            v.widgets.hovered.weak_bg_fill = p.card_hover;
            v.widgets.hovered.bg_stroke = Stroke::NONE;
            v.widgets.active.weak_bg_fill = p.track;
            v.widgets.active.bg_stroke = Stroke::NONE;
            for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active] {
                w.corner_radius = CornerRadius::same(radius::SM);
            }
        }))
}

/// A slim slider: a thin rail filled with the accent up to a small round
/// handle, and the value beside it in an editable box. Drag or click the rail,
/// or focus it and use the arrow keys. `format` replaces the number in the box
/// with words (for example "Global limit" for 0).
pub fn slider<T: egui::emath::Numeric>(
    ui: &mut Ui,
    value: &mut T,
    range: std::ops::RangeInclusive<T>,
    suffix: &str,
    format: Option<fn(f64) -> String>,
    p: &Palette,
) -> Response {
    ui.horizontal(|ui| {
        let (lo, hi) = (range.start().to_f64(), range.end().to_f64());
        let width = ui.spacing().slider_width;
        let (rect, mut response) = ui.allocate_exact_size(vec2(width, CONTROL_H), Sense::click_and_drag());
        let r = 7.0;
        let (x0, x1) = (rect.left() + r, rect.right() - r);
        let set = |v: f64, value: &mut T, response: &mut Response| {
            let v = if T::INTEGRAL { v.round() } else { v }.clamp(lo, hi);
            let new = T::from_f64(v);
            if new != *value {
                *value = new;
                response.mark_changed();
            }
        };
        if let Some(pos) = response.interact_pointer_pos() {
            let t = ((pos.x - x0) / (x1 - x0)).clamp(0.0, 1.0) as f64;
            set(lo + (hi - lo) * t, value, &mut response);
        }
        if response.has_focus() {
            let step = if T::INTEGRAL { 1.0 } else { (hi - lo) / 100.0 };
            let (left, right) =
                ui.input(|i| (i.key_pressed(egui::Key::ArrowLeft) as i32, i.key_pressed(egui::Key::ArrowRight) as i32));
            if left + right > 0 {
                set(value.to_f64() + step * (right - left) as f64, value, &mut response);
            }
        }
        let t = if hi > lo { ((value.to_f64() - lo) / (hi - lo)).clamp(0.0, 1.0) as f32 } else { 0.0 };
        let cx = x0 + (x1 - x0) * t;
        let cy = rect.center().y;
        let painter = ui.painter();
        let rail = Rect::from_min_max(pos2(x0, cy - 2.0), pos2(x1, cy + 2.0));
        painter.rect_filled(rail, CornerRadius::same(2), p.track);
        if cx > x0 {
            painter.rect_filled(Rect::from_min_max(rail.min, pos2(cx, rail.max.y)), CornerRadius::same(2), p.accent);
        }
        if response.has_focus() {
            painter.circle_stroke(pos2(cx, cy), r + 3.0, Stroke::new(2.0, p.accent.gamma_multiply(0.85)));
        }
        let hot = fade(ui, response.id.with("hover"), response.hovered() || response.dragged());
        painter.circle_filled(pos2(cx, cy), r - 1.0 + hot, if p.dark { p.text } else { p.accent });
        let shown = value.to_f64();
        response.widget_info(|| egui::WidgetInfo::slider(true, shown, current_name()));
        let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);

        let mut drag =
            egui::DragValue::new(value).range(range).clamp_existing_to_range(false).suffix(crate::lang::own(suffix));
        if let Some(f) = format {
            drag = drag.custom_formatter(move |v, _| crate::lang::own(f(v)));
        }
        // One width for every value box, so sliders in stacked rows line up.
        ui.spacing_mut().interact_size.x = ui.spacing().interact_size.x.max(68.0);
        let dv = ui.add(drag);
        response.union(dv)
    })
    .inner
}

/// `text` shortened with a trailing ellipsis so it fits `max_w` in `font`.
pub fn fit_text(painter: &egui::Painter, text: &str, font: &FontId, max_w: f32) -> String {
    let text = &*crate::lang::tr(text);
    let width = |s: &str| painter.lay(s.to_owned(), font.clone(), Color32::WHITE).size().x;
    if max_w <= 0.0 {
        return String::new();
    }
    if width(text) <= max_w {
        return text.to_owned();
    }
    let chars: Vec<char> = text.chars().collect();
    // The longest prefix that fits together with the ellipsis.
    let (mut lo, mut hi) = (0, chars.len());
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let candidate: String = chars[..mid].iter().collect::<String>().trim_end().to_owned() + "\u{2026}";
        if width(&candidate) <= max_w { lo = mid } else { hi = mid - 1 }
    }
    chars[..lo].iter().collect::<String>().trim_end().to_owned() + "\u{2026}"
}

/// A count with a comma between thousands: 10,007.
pub fn grouped(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// A file name shortened before its end, so that the extension and a number
/// in front of it ("part 12.zip") stay readable.
pub fn fit_name(painter: &egui::Painter, name: &str, font: &FontId, max_w: f32) -> String {
    let width = |s: &str| painter.lay(s.to_owned(), font.clone(), Color32::WHITE).size().x;
    if max_w <= 0.0 || width(name) <= max_w {
        return if max_w <= 0.0 { String::new() } else { name.to_owned() };
    }
    let chars: Vec<char> = name.chars().collect();
    let tail: String = chars[chars.len().saturating_sub(10)..].iter().collect();
    let rest = max_w - width(&format!("\u{2026}{tail}"));
    // Too narrow for both ends: the beginning says more.
    if chars.len() <= 10 || rest < max_w * 0.35 {
        return fit_text(painter, name, font, max_w);
    }
    let head: String = chars[..chars.len() - 10].iter().collect();
    let (mut lo, mut hi) = (0, chars.len() - 10);
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if width(&head.chars().take(mid).collect::<String>()) <= rest { lo = mid } else { hi = mid - 1 }
    }
    format!("{}\u{2026}{tail}", head.chars().take(lo).collect::<String>().trim_end())
}

/// A file name for a message, where there is no room to measure it.
pub fn brief_name(name: &str) -> String {
    let n = name.chars().count();
    if n <= 60 {
        return name.to_owned();
    }
    let head: String = name.chars().take(46).collect();
    format!("{}\u{2026}{}", head.trim_end(), name.chars().skip(n - 13).collect::<String>())
}

/// `text` shortened in the middle ("C:\Users\…\Downloads\file.iso") so both
/// ends stay readable: the drive and the file name of a path.
pub fn elide_middle(painter: &egui::Painter, text: &str, font: &FontId, max_w: f32) -> String {
    let width = |s: &str| painter.lay(s.to_owned(), font.clone(), Color32::WHITE).size().x;
    if width(text) <= max_w {
        return text.to_owned();
    }
    let chars: Vec<char> = text.chars().collect();
    let build = |keep: usize| {
        // Two thirds of what is kept goes to the end, where the file name is.
        let tail = (keep * 2).div_ceil(3).min(chars.len());
        let head = keep - tail;
        chars[..head].iter().collect::<String>() + "\u{2026}" + &chars[chars.len() - tail..].iter().collect::<String>()
    };
    let (mut lo, mut hi) = (0, chars.len());
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if width(&build(mid)) <= max_w { lo = mid } else { hi = mid - 1 }
    }
    build(lo)
}

/// A row whose right part (laid out right to left: buttons, sizes) is placed
/// first, so the left part, usually a truncated label, gets exactly the room
/// that is left instead of pushing the right part out of view.
pub fn split_row<R>(ui: &mut Ui, left: impl FnOnce(&mut Ui), right: impl FnOnce(&mut Ui) -> R) -> R {
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let r = right(ui);
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), left);
            r
        })
        .inner
    })
    .inner
}

/// A file in a result list: its name, then its folder dimmed and shortened in
/// the middle, with `trailing` (sizes, buttons) right-aligned. The full path
/// shows on hover.
pub fn file_row(ui: &mut Ui, path: &std::path::Path, p: &Palette, trailing: impl FnOnce(&mut Ui)) {
    split_row(
        ui,
        |ui| {
            let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
            let painter = ui.painter();
            let name_font = FontId::proportional(13.0);
            let dir_font = FontId::proportional(12.0);
            let name =
                path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
            let name = fit_text(painter, &name, &name_font, rect.width() * 0.62);
            let g = painter.say(rect.left_center(), Align2::LEFT_CENTER, name, name_font, p.text);
            if let Some(dir) = path.parent().map(|d| d.display().to_string()) {
                let room = rect.right() - g.right() - 12.0;
                if room > 40.0 {
                    let dir = elide_middle(painter, &dir, &dir_font, room);
                    painter.say(
                        pos2(g.right() + 12.0, rect.center().y),
                        Align2::LEFT_CENTER,
                        dir,
                        dir_font,
                        p.text_dim,
                    );
                }
            }
            response.tip(path.display().to_string());
        },
        trailing,
    );
}

/// A path as one line of text, shortened in the middle so the file name stays
/// visible; the full path shows on hover.
pub fn path_label(ui: &mut Ui, path: &str, size: f32, color: Color32) -> Response {
    let font = FontId::proportional(size);
    let width = ui.available_width().max(40.0);
    let text = elide_middle(ui.painter(), path, &font, width);
    let galley = ui.painter().lay(text, font, color);
    let (rect, response) = ui.allocate_exact_size(vec2(galley.size().x, galley.size().y), Sense::hover());
    ui.painter().galley(rect.min, galley, color);
    response.tip(path)
}

/// A name fit for a list: the server gave none ("download"), so say where it came from.
pub fn display_name(file_name: &str, url: &str) -> String {
    if file_name.is_empty() || file_name == "download" {
        let host = crate::capture::host_of(url);
        if host.is_empty() { "Unnamed file".to_owned() } else { format!("Unnamed file from {host}") }
    } else {
        file_name.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amounts_take_the_unit_beside_them() {
        assert_eq!(amount_of("2", 1 << 20), Some(2 << 20));
        assert_eq!(amount_of("1,5", 1 << 20), Some(3 << 19));
        assert_eq!(amount_of("500k", 1 << 20), Some(500 << 10));
        assert_eq!(amount_of("", 1 << 20), Some(0));
        assert_eq!(amount_of("fast", 1 << 20), None);
        assert_eq!(amount_of("-1", 1 << 20), None);
        assert_eq!(short_number(1.50), "1.5");
        assert_eq!(short_number(20.0), "20");
    }
}
