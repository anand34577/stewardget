//! Custom categories (the editor on the Categories settings page) and
//! backing up and restoring the settings.

use downweave_core::{Config, CustomCategory};

use crate::app::DownweaveApp;
use crate::icons::Icon;
use crate::lang::{Hint, Tip};
use crate::widgets::{self, ButtonKind};

/// Creates or edits a custom category in the settings draft (applied with Save).
pub struct CategoryDialog {
    /// `None` for a new category.
    id: Option<u32>,
    name: String,
    extensions: String,
    error: Option<String>,
    focus: bool,
}

impl CategoryDialog {
    pub fn create() -> Self {
        Self { id: None, name: String::new(), extensions: String::new(), error: None, focus: true }
    }

    pub fn edit(category: &CustomCategory) -> Self {
        Self {
            id: Some(category.id),
            name: category.name.clone(),
            extensions: category.extensions.join(", "),
            error: None,
            focus: false,
        }
    }

    /// Checks the input against the other categories and applies it to `draft`.
    fn apply(&self, draft: &mut Config) -> Result<(), String> {
        let name = self.name.trim();
        if name.is_empty() {
            return Err("Give the category a name.".into());
        }
        let taken = draft
            .categories()
            .into_iter()
            .filter(|c| !matches!(c, downweave_core::Category::Custom(id) if Some(*id) == self.id))
            .any(|c| draft.category_label(c).eq_ignore_ascii_case(name));
        if taken {
            return Err(format!("There is already a category called \u{201c}{name}\u{201d}."));
        }
        let extensions = CustomCategory::parse_extensions(&self.extensions);
        if extensions.is_empty() {
            return Err("List at least one file extension, e.g. iso, img.".into());
        }
        let id = self.id.unwrap_or_else(|| draft.next_category_id());
        let category = CustomCategory { id, name: name.to_owned(), extensions };
        match draft.custom_categories.iter_mut().find(|c| c.id == id) {
            Some(c) => *c = category,
            None => draft.custom_categories.push(category),
        }
        Ok(())
    }
}

/// Categories people often add, one click each.
const READY_MADE: [(&str, &str); 5] = [
    ("Disk images", "iso, img, vhd, vhdx, dmg"),
    ("Ebooks", "epub, mobi, azw3, fb2, djvu"),
    ("Fonts", "ttf, otf, woff, woff2"),
    ("Subtitles", "srt, vtt, ass, sub"),
    ("3D and CAD", "stl, step, stp, 3mf, obj, dwg, dxf"),
];

impl DownweaveApp {
    pub fn category_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.category_dialog.take() else { return };
        let p = self.palette;
        let mut close = false;
        let mut save = false;
        let title = if d.id.is_some() { "Edit category" } else { "New category" };
        let (id, width) = ("downweave-category", crate::dialogs::FORM_W);
        let modal = crate::dialogs::dialog(ctx, &p, id, width, Icon::Layers, title, |ui| {
            widgets::form_row(ui, "Name", &p, |ui| {
                let r = ui.add(
                    widgets::input(&mut d.name).hint("e.g. Disk images, Fonts, Ebooks").desired_width(f32::INFINITY),
                );
                if std::mem::take(&mut d.focus) {
                    r.request_focus();
                }
            });
            widgets::form_row(ui, "Extensions", &p, |ui| {
                ui.add(widgets::input(&mut d.extensions).hint("iso, img, vhdx").desired_width(f32::INFINITY));
            });
            let mut list = CustomCategory::parse_extensions(&d.extensions);
            if !list.is_empty() {
                let mut remove = None;
                widgets::form_area(ui, "", &p, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                        for (i, ext) in list.iter().enumerate() {
                            let tag = widgets::button(ui, ButtonKind::Ghost, Some(Icon::Close), ext, true, &p);
                            if tag.tip(format!("Remove .{ext}")).clicked() {
                                remove = Some(i);
                            }
                        }
                    });
                });
                if let Some(i) = remove {
                    list.remove(i);
                    d.extensions = list.join(", ");
                }
            } else if d.id.is_none() {
                widgets::form_area(ui, "Ready-made", &p, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                        for (name, extensions) in READY_MADE {
                            if widgets::button(ui, ButtonKind::Ghost, None, name, true, &p).clicked() {
                                d.extensions = extensions.into();
                                if d.name.trim().is_empty() {
                                    d.name = name.into();
                                }
                            }
                        }
                    });
                });
            }
            crate::dialogs::hint(
                ui,
                "Separate them with commas or spaces. These files join this category instead of a built-in one, with a folder and a sidebar entry of its own.",
                p.text_dim,
            );
            if let Some(e) = &d.error {
                crate::dialogs::problem(ui, &p, e);
            }
            crate::dialogs::footer(ui, |ui| {
                let label = if d.id.is_some() { "Done" } else { "Add category" };
                if widgets::button(ui, ButtonKind::Primary, Some(Icon::Check), label, true, &p).clicked()
                    || crate::dialogs::enter(ui)
                {
                    save = true;
                }
                if widgets::button(ui, ButtonKind::Ghost, None, "Cancel", true, &p).clicked() {
                    close = true;
                }
            });
        });
        close |= crate::dialogs::form_closed(&modal);
        if save {
            let mut draft = self.settings_draft.take().unwrap_or_else(|| self.engine.config());
            match d.apply(&mut draft) {
                Ok(()) => close = true,
                Err(e) => d.error = Some(e),
            }
            self.settings_draft = Some(draft);
        }
        if !close {
            self.category_dialog = Some(d);
        }
    }

    /// Saves the settings to a file the user picks.
    pub fn export_settings(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("Downweave settings", &["json"])
            .set_file_name("downweave-settings.json")
            .save_file()
        else {
            return;
        };
        let result = downweave_core::shareable_settings(&self.engine.config())
            .map_err(|e| e.to_string())
            .and_then(|json| std::fs::write(&path, json).map_err(|e| e.to_string()));
        match result {
            Ok(()) => {
                let green = self.palette.green;
                self.toast("Settings backed up. Passwords and access keys are left out.", green);
            }
            Err(e) => {
                let red = self.palette.red;
                self.toast(format!("Could not write the backup: {e}"), red);
            }
        }
    }

    /// Loads and applies settings from a backup file; returns them for the
    /// settings page's draft.
    pub fn import_settings(&mut self, ctx: &egui::Context) -> Option<Config> {
        let path = rfd::FileDialog::new().add_filter("Downweave backup", &["json", "zip"]).pick_file()?;
        let result = self.engine.import_settings(&path).map_err(|e| e.to_string());
        match result {
            Ok(()) => {
                self.apply_appearance(ctx);
                let green = self.palette.green;
                self.toast("Settings restored", green);
                Some(self.engine.config())
            }
            Err(e) => {
                let red = self.palette.red;
                self.toast(format!("Could not restore: {e}"), red);
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn categories_need_a_unique_name_and_extensions() {
        let mut draft = Config::default();
        let mut d = CategoryDialog::create();
        d.name = "Music".into();
        d.extensions = "mid".into();
        assert!(d.apply(&mut draft).unwrap_err().contains("already"), "built-in names are taken");
        d.name = "Disk images".into();
        d.extensions = " , ".into();
        assert!(d.apply(&mut draft).is_err());
        d.extensions = "ISO, .img".into();
        d.apply(&mut draft).unwrap();
        assert_eq!(draft.custom_categories[0].extensions, ["iso", "img"]);
        // Editing keeps the id and may keep the name.
        let mut e = CategoryDialog::edit(&draft.custom_categories[0]);
        e.extensions.push_str(", vhdx");
        e.apply(&mut draft).unwrap();
        assert_eq!(draft.custom_categories.len(), 1);
        assert_eq!(draft.custom_categories[0].extensions.len(), 3);
    }
}
