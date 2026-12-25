//! Keeps the remembered size and place of the main window sane.
//!
//! eframe saves both every few minutes and on exit, also while the window is
//! minimised. Windows then reports a stand-in of about 160×28 at
//! (-32000, -32000), and the next start opened a window of that size in a
//! corner of the screen.

use std::path::Path;

use eframe::Storage;

/// Where eframe keeps the window's place among the saved values.
const KEY: &str = "window";
/// Smaller than the window can be made by hand at any zoom, larger than the stand-in.
const MIN_W: f32 = 300.0;
const MIN_H: f32 = 200.0;
/// Minimised windows are parked at -32000; no real screen is out here.
const FAR_OUT: f32 = -30000.0;

/// The `(x:…,y:…)` that follows `field` in eframe's saved text.
fn point(state: &str, field: &str) -> Option<(f32, f32)> {
    let rest = &state[state.find(field)? + field.len()..];
    let rest = &rest[rest.find("x:")? + 2..];
    let (x, rest) = rest.split_once(",y:")?;
    let y = &rest[..rest.find(')')?];
    Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
}

/// Whether a saved window is one a person could have left. Text that can't be
/// read is left to eframe, which then uses the default size.
fn usable(state: &str) -> bool {
    let size_ok = point(state, "inner_size_points:").is_none_or(|(w, h)| w >= MIN_W && h >= MIN_H);
    let place_ok = point(state, "outer_position_pixels:Some(").is_none_or(|(x, y)| x > FAR_OUT && y > FAR_OUT);
    size_ok && place_ok
}

/// Forgets a stand-in saved by an earlier version, so the window opens at its
/// default size. Call before the window is created.
pub fn repair(path: &Path) {
    let Ok(text) = std::fs::read_to_string(path) else { return };
    if let Some(repaired) = without_stand_in(&text) {
        let _ = std::fs::write(path, repaired);
    }
}

/// The saved values without an unusable window, or `None` when nothing is wrong.
/// eframe writes one value per line.
fn without_stand_in(text: &str) -> Option<String> {
    let bad = |line: &str| line.trim_start().starts_with("\"window\": \"(normal_geometry:") && !usable(line);
    text.lines().any(bad).then(|| text.lines().filter(|l| !bad(l)).flat_map(|l| [l, "\n"]).collect())
}

/// The last usable size and place, put back when eframe saves a stand-in.
#[derive(Default)]
pub struct WindowState {
    last: Option<String>,
}

impl WindowState {
    pub fn new(storage: Option<&dyn Storage>) -> Self {
        Self { last: storage.and_then(|s| s.get_string(KEY)).filter(|s| usable(s)) }
    }

    /// Call from `App::save`, which runs after eframe stored the window and before it writes the file.
    pub fn save(&mut self, storage: &mut dyn Storage) {
        let Some(state) = storage.get_string(KEY) else { return };
        if usable(&state) {
            self.last = Some(state);
            return;
        }
        match &self.last {
            // eframe keeps the stand-in as the size to restore to, so it also
            // comes along with a maximised window.
            Some(last) if state.contains("maximized:true") => {
                storage.set_string(KEY, last.replace("maximized:false", "maximized:true"));
            }
            Some(last) => storage.set_string(KEY, last.clone()),
            None => storage.remove_string(KEY),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = "(normal_geometry:(outer_position_pixels:Some((x:-1200.0,y:40.0)),scale_factor:1.25,inner_size_points:(x:1280.0,y:800.0)),fullscreen:false,maximized:false)";
    const MINIMISED: &str = "(normal_geometry:(outer_position_pixels:Some((x:-32000.0,y:-32000.0)),scale_factor:1.25,inner_size_points:(x:159.2,y:27.2)),fullscreen:false,maximized:false)";

    #[derive(Default)]
    struct Memory(std::collections::HashMap<String, String>);

    impl Storage for Memory {
        fn get_string(&self, key: &str) -> Option<String> {
            self.0.get(key).cloned()
        }
        fn set_string(&mut self, key: &str, value: String) {
            self.0.insert(key.to_owned(), value);
        }
        fn remove_string(&mut self, key: &str) {
            self.0.remove(key);
        }
        fn flush(&mut self) {}
    }

    #[test]
    fn tells_a_minimised_window_from_a_real_one() {
        assert!(usable(GOOD), "also on a screen to the left");
        assert!(!usable(MINIMISED));
        // Opened tiny by an earlier version and saved again from there.
        assert!(!usable(&GOOD.replace("x:1280.0,y:800.0", "x:160.0,y:64.0")));
        assert!(usable("something else"));
    }

    #[test]
    fn minimised_window_keeps_its_last_place() {
        let mut storage = Memory::default();
        let mut state = WindowState::new(None);
        storage.set_string(KEY, MINIMISED.into());
        state.save(&mut storage);
        assert_eq!(storage.get_string(KEY), None, "nothing better is known");

        storage.set_string(KEY, GOOD.into());
        state.save(&mut storage);
        storage.set_string(KEY, MINIMISED.into());
        state.save(&mut storage);
        assert_eq!(storage.get_string(KEY).as_deref(), Some(GOOD));

        storage.set_string(KEY, MINIMISED.replace("maximized:false", "maximized:true"));
        state.save(&mut storage);
        assert_eq!(storage.get_string(KEY), Some(GOOD.replace("maximized:false", "maximized:true")));
    }

    #[test]
    fn repairs_a_file_with_a_stand_in() {
        let file = |window: &str| format!("{{\n    \"egui\": \"(options:())\",\n    \"window\": \"{window}\",\n}}");
        assert_eq!(without_stand_in(&file(GOOD)), None);
        assert_eq!(without_stand_in(&file(MINIMISED)).as_deref(), Some("{\n    \"egui\": \"(options:())\",\n}\n"));
    }
}
