//! The language of the interface. The code is written in English; whatever is
//! put on the screen passes through [`tr`], which looks it up in the table of
//! the chosen language (`assets/hi.tsv`). What the table lacks stays English.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};

use downweave_core::Language;
use egui::{Align2, Color32, FontId, Galley, Painter, Pos2, Rect, Response, Role, TextEdit, WidgetInfo};

static HINDI: AtomicBool = AtomicBool::new(false);

/// Remembered results before the memory is emptied and starts over.
const REMEMBERED: usize = 4000;

/// A sentence with values in it: `{} left` → `{} बाकी`.
struct Template {
    from: Vec<&'static str>,
    /// The text before the first value, then each value's place in the English
    /// sentence with the text after it.
    to: (&'static str, Vec<(usize, &'static str)>),
}

struct Table {
    exact: HashMap<&'static str, &'static str>,
    templates: Vec<Template>,
}

static TABLE: LazyLock<Table> = LazyLock::new(|| {
    let mut table = Table { exact: HashMap::new(), templates: Vec::new() };
    for (from, to) in lines() {
        if from.contains("{}") {
            table.templates.push(Template { from: from.split("{}").collect(), to: places(to) });
        } else {
            table.exact.insert(from, to);
        }
    }
    // The most specific sentence wins: the one with the most fixed letters.
    table.templates.sort_by_key(|t| std::cmp::Reverse(t.from.iter().map(|s| s.len()).sum::<usize>()));
    table
});

/// Splits `{2} में से {1}` into its values and the text around them; `{}` is the
/// next one in order.
fn places(to: &'static str) -> (&'static str, Vec<(usize, &'static str)>) {
    let mut pieces = to.split('{');
    let start = pieces.next().unwrap_or_default();
    let rest = pieces.enumerate().filter_map(|(i, piece)| {
        let (number, text) = piece.split_once('}')?;
        Some((number.parse::<usize>().map_or(i, |n| n.saturating_sub(1)), text))
    });
    (start, rest.collect())
}

fn lines() -> impl Iterator<Item = (&'static str, &'static str)> {
    include_str!("../assets/hi.tsv").lines().filter_map(|l| l.split_once('\t'))
}

pub fn set(language: Language) {
    HINDI.store(language == Language::Hindi, Ordering::Relaxed);
}

/// `text` in the chosen language.
pub fn tr(text: &str) -> Cow<'_, str> {
    if HINDI.load(Ordering::Relaxed) { hindi(text) } else { Cow::Borrowed(text) }
}

fn hindi(text: &str) -> Cow<'_, str> {
    thread_local! {
        static SEEN: RefCell<HashMap<String, Option<String>>> = RefCell::default();
    }
    if let Some(known) = TABLE.exact.get(text) {
        return Cow::Borrowed(known);
    }
    // Menu titles are indented with spaces.
    let inner = text.trim();
    if inner.len() < text.len() && !inner.is_empty() {
        let at = text.len() - text.trim_start().len();
        return Cow::Owned(format!("{}{}{}", &text[..at], hindi(inner), &text[at + inner.len()..]));
    }
    if !text.bytes().any(|b| b.is_ascii_alphabetic()) {
        return Cow::Borrowed(text);
    }
    SEEN.with_borrow_mut(|seen| {
        if !seen.contains_key(text) {
            if seen.len() >= REMEMBERED {
                seen.clear();
            }
            seen.insert(text.to_owned(), compose(text));
        }
        match seen.get(text) {
            Some(Some(known)) => Cow::Owned(known.clone()),
            _ => Cow::Borrowed(text),
        }
    })
}

/// Translates a text the table doesn't hold as a whole: parts side by side
/// ("3 active · 2 queued") one by one, and sentences with values in them.
fn compose(text: &str) -> Option<String> {
    // The table has one line per text.
    if text.contains('\n') {
        return once(&text.replace('\n', "\u{23ce}")).map(|t| t.replace('\u{23ce}', "\n"));
    }
    // "· 3 failed", the end of a longer line painted in its own colour.
    if let Some(rest) = text.strip_prefix("\u{b7} ") {
        return compose(rest).map(|t| format!("\u{b7} {t}"));
    }
    for dot in ["  \u{b7}  ", " \u{b7} "] {
        if text.contains(dot) {
            let parts: Vec<String> =
                text.split(dot).map(|part| once(part).unwrap_or_else(|| part.to_owned())).collect();
            let joined = parts.join(dot);
            return (joined != text).then_some(joined);
        }
    }
    once(text)
}

fn once(text: &str) -> Option<String> {
    if let Some(known) = TABLE.exact.get(text) {
        return Some((*known).to_owned());
    }
    TABLE.templates.iter().find_map(|t| fill(t, text))
}

fn fill(t: &Template, text: &str) -> Option<String> {
    let mut rest = text.strip_prefix(t.from[0])?;
    let mut values = Vec::with_capacity(t.from.len() - 1);
    for (i, fixed) in t.from.iter().enumerate().skip(1) {
        let last = i + 1 == t.from.len();
        let at = if last {
            rest.len().checked_sub(fixed.len()).filter(|_| rest.ends_with(fixed))?
        } else {
            rest.find(fixed)?
        };
        if at == 0 {
            return None;
        }
        values.push(&rest[..at]);
        rest = &rest[at + fixed.len()..];
    }
    // A file called "in the end.mp4" is a name, not a sentence.
    if t.from.last() == Some(&"") && t.from[0].len() < 8 && values.last().is_some_and(|v| file_like(v)) {
        return None;
    }
    // "Best of You" is a name; "3 of 5" is not.
    let letters: usize = t.from.iter().map(|s| s.trim().len()).sum();
    let counted = values[0].starts_with(|c: char| c.is_ascii_digit()) || TABLE.exact.contains_key(values[0]);
    if t.from[0].is_empty() && letters <= 12 && !counted {
        return None;
    }
    let mut out = t.to.0.to_owned();
    for (place, fixed) in &t.to.1 {
        // A value can be words of the interface too, such as a state.
        let value = values.get(*place)?;
        match TABLE.exact.get(value) {
            Some(known) => out.push_str(known),
            None => out.push_str(value),
        }
        out.push_str(fixed);
    }
    Some(out)
}

fn file_like(text: &str) -> bool {
    text.rsplit_once('.').is_some_and(|(stem, ext)| {
        !stem.is_empty() && (2..=5).contains(&ext.len()) && ext.bytes().all(|b| b.is_ascii_alphanumeric())
    })
}

/// In place of [`egui::RichText`]: the same, in the chosen language.
pub struct RichText;

impl RichText {
    #[allow(clippy::new_ret_no_self)]
    pub fn new(text: impl Into<String>) -> egui::RichText {
        egui::RichText::new(own(text))
    }
}

/// [`tr`] for a text to keep.
pub fn own(text: impl Into<String>) -> String {
    let text = text.into();
    match tr(&text) {
        Cow::Owned(t) => t,
        Cow::Borrowed(t) if t.len() == text.len() && t.as_ptr() == text.as_ptr() => text,
        Cow::Borrowed(t) => t.to_owned(),
    }
}

/// Whether `needle` (lower case) is in `text`, in English or as it is shown.
pub fn finds(text: &str, needle: &str) -> bool {
    text.to_lowercase().contains(needle) || tr(text).to_lowercase().contains(needle)
}

/// Tooltips in the chosen language.
pub trait Tip {
    fn tip(self, text: impl Into<String>) -> Self;
}

impl Tip for Response {
    fn tip(self, text: impl Into<String>) -> Self {
        self.on_hover_text(own(text))
    }
}

/// Texts of empty fields in the chosen language.
pub trait Hint {
    fn hint(self, text: impl Into<String>) -> Self;
}

impl Hint for TextEdit<'_> {
    fn hint(self, text: impl Into<String>) -> Self {
        self.hint_text(own(text))
    }
}

/// Painting text in the chosen language.
pub trait Say {
    fn say(&self, pos: Pos2, anchor: Align2, text: impl Into<String>, font: FontId, color: Color32) -> Rect;
    fn lay(&self, text: impl Into<String>, font: FontId, color: Color32) -> std::sync::Arc<Galley>;
}

impl Say for Painter {
    fn say(&self, pos: Pos2, anchor: Align2, text: impl Into<String>, font: FontId, color: Color32) -> Rect {
        self.text(pos, anchor, own(text), font, color)
    }

    fn lay(&self, text: impl Into<String>, font: FontId, color: Color32) -> std::sync::Arc<Galley> {
        self.layout_no_wrap(own(text), font, color)
    }
}

/// What a screen reader says for a control.
pub fn labeled(role: Role, enabled: bool, text: impl ToString) -> WidgetInfo {
    WidgetInfo::labeled(role, enabled, own(text.to_string()))
}

pub fn selected(role: Role, enabled: bool, on: bool, text: impl ToString) -> WidgetInfo {
    WidgetInfo::selected(role, enabled, on, own(text.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_line_of_the_table_is_sound() {
        let mut seen = std::collections::HashSet::new();
        for line in include_str!("../assets/hi.tsv").lines() {
            let (from, to) = line.split_once('\t').unwrap_or_else(|| panic!("no tab in {line:?}"));
            assert!(!to.is_empty() && !to.contains('\t'), "{line:?}");
            let mut used: Vec<usize> = places(to).1.iter().map(|(place, _)| *place).collect();
            used.sort_unstable();
            assert_eq!(used, (0..from.matches("{}").count()).collect::<Vec<_>>(), "values differ: {line:?}");
            assert!(seen.insert(from), "twice: {from:?}");
        }
    }

    #[test]
    fn values_and_parts_are_filled_in() {
        assert_eq!(hindi("Settings"), "सेटिंग्स");
        assert_eq!(hindi("3 downloading"), "3 डाउनलोड हो रहे हैं");
        assert_eq!(hindi("2 active \u{b7} 1 queued"), "2 चालू \u{b7} 1 कतार में");
        assert_eq!(hindi("holiday.zip"), "holiday.zip");
        assert_eq!(hindi("Use the end.mp4"), "Use the end.mp4");
        assert_eq!(hindi("42.5 MB"), "42.5 MB");
        assert_eq!(hindi("\u{b7} 3 failed"), "\u{b7} 3 असफल");
        assert_eq!(hindi("2 of 5"), "5 में से 2");
        assert_eq!(hindi("Best of You"), "Best of You");
        assert_eq!(hindi("Failed (3)"), "असफल (3)");
        assert_eq!(hindi("setup (1)"), "setup (1)");
        assert_eq!(hindi("one\ntwo"), "one\ntwo");
        assert_eq!(hindi("    Move to queue"), "    कतार में ले जाएँ");
    }
}
