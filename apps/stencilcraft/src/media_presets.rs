//! Page Setup › My sizes: media sizes the user saves under a name. They are listed in the
//! Media Size chooser after the built-in sizes, are kept in the preferences (not in the
//! document), and can be written to and merged from a JSON file so several computers share
//! one set.

use craft_theme::{ControlSize, TypeRole};
use craft_ui::buttons::Button;
use craft_ui::contract::{Bind, Entry, Props as _, Show as _, ShowContainer as _};
use craft_ui::display::Text;
use craft_ui::layout_components::Row;
use craft_ui::pickers::Select;
use craft_ui::text::TextField;
use eframe::egui;
use serde::{Deserialize, Serialize};

use crate::StencilApp;
use crate::i18n;
use crate::page_setup::{PAGE_HEIGHT_MM, PAGE_WIDTH_MM};

/// A media size saved under a name, millimetres.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MediaPreset {
    pub name: String,
    pub width_mm: f64,
    pub height_mm: f64,
}

/// Most saved sizes kept.
pub const MAX_MEDIA_PRESETS: usize = 100;
/// Most characters in a saved size's name.
pub const MAX_NAME_CHARS: usize = 80;
/// The largest file an import reads: far above a full list, far below anything that could
/// exhaust memory.
#[cfg(not(target_arch = "wasm32"))]
const MAX_IMPORT_BYTES: u64 = 1024 * 1024;

/// What Page Setup remembers between frames about the saved sizes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaPresetUi {
    /// The name field's text.
    pub name: String,
    /// The saved size Rename and Delete act on.
    pub selected: Option<usize>,
}

/// What the user asked the My sizes controls to do this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaPresetAction {
    Select(Option<usize>),
    Save,
    Rename,
    Delete,
    Import,
    Export,
}

/// `name` as it is stored: trimmed, or why it cannot be used.
fn clean_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(i18n::t("name the size first"));
    }
    if name.chars().count() > MAX_NAME_CHARS || name.chars().any(char::is_control) {
        return Err(i18n::fill(
            "a size name is plain text of at most {max} characters",
            &[("max", &MAX_NAME_CHARS.to_string())],
        ));
    }
    Ok(name.to_string())
}

/// Whether `width` × `height` (mm) is a page Page Setup's own fields accept.
pub fn size_in_limits(width: f64, height: f64) -> bool {
    width.is_finite()
        && height.is_finite()
        && PAGE_WIDTH_MM.contains(&width)
        && PAGE_HEIGHT_MM.contains(&height)
}

/// Whether a saved size can be listed and applied: preferences and imported files are
/// both read from disk, so neither is trusted.
pub fn is_valid(preset: &MediaPreset) -> bool {
    clean_name(&preset.name).is_ok_and(|name| name == preset.name)
        && size_in_limits(preset.width_mm, preset.height_mm)
}

/// `mm` in the display unit, without the unit.
fn shown(mm: f64) -> String {
    let unit = stencilcraft_ui_egui::length_unit();
    let text = format!("{:.*}", unit.decimals(), unit.from_mm(mm));
    if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        text
    }
}

/// How a saved size reads in a list: its name and its size in the display unit.
pub fn label(preset: &MediaPreset) -> String {
    format!(
        "{} ({} × {} {})",
        preset.name,
        shown(preset.width_mm),
        shown(preset.height_mm),
        stencilcraft_ui_egui::length_unit().symbol()
    )
}

/// The saved size whose stored dimensions match `width` × `height`.
pub fn matching(presets: &[MediaPreset], width: f64, height: f64) -> Option<usize> {
    let near = |a: f64, b: f64| (a - b).abs() < 0.01;
    presets
        .iter()
        .position(|p| is_valid(p) && near(p.width_mm, width) && near(p.height_mm, height))
}

/// Keep `width` × `height` as `name` in `list`, replacing the size of that name. Gives the
/// entry's index.
pub fn save(
    list: &mut Vec<MediaPreset>,
    name: &str,
    width: f64,
    height: f64,
) -> Result<usize, String> {
    let name = clean_name(name)?;
    if !size_in_limits(width, height) {
        return Err(i18n::t("the page size is outside what Page Setup accepts"));
    }
    let preset = MediaPreset {
        name,
        width_mm: width,
        height_mm: height,
    };
    if let Some(at) = list.iter().position(|p| p.name == preset.name) {
        if let Some(slot) = list.get_mut(at) {
            *slot = preset;
        }
        return Ok(at);
    }
    if list.len() >= MAX_MEDIA_PRESETS {
        return Err(full_message());
    }
    list.push(preset);
    Ok(list.len() - 1)
}

fn full_message() -> String {
    i18n::fill(
        "at most {max} sizes can be saved; delete one first",
        &[("max", &MAX_MEDIA_PRESETS.to_string())],
    )
}

/// Give saved size `index` the name `name`; a name another size has is refused.
pub fn rename(list: &mut [MediaPreset], index: usize, name: &str) -> Result<(), String> {
    let name = clean_name(name)?;
    if list
        .iter()
        .enumerate()
        .any(|(i, p)| i != index && p.name == name)
    {
        return Err(i18n::fill(
            "another size is already named {name}",
            &[("name", &name)],
        ));
    }
    let Some(preset) = list.get_mut(index) else {
        return Err(i18n::t("choose a saved size first"));
    };
    preset.name = name;
    Ok(())
}

/// What a merge did with the entries of a file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Merged {
    pub added: usize,
    pub replaced: usize,
    /// Entries that are not a named size within the page limits.
    pub skipped: usize,
    /// Valid entries left out because the list was full.
    pub over_limit: usize,
}

/// The entries of an exported file. Entries are kept as loose JSON so one bad entry is
/// skipped by [`merge`] instead of failing the file.
pub fn parse(text: &str) -> Result<Vec<serde_json::Value>, String> {
    serde_json::from_str::<Vec<serde_json::Value>>(text)
        .map_err(|_| i18n::t("the file is not a list of saved sizes"))
}

/// Merge `entries` into `list`: a size whose name is already there replaces it, as saving
/// under that name does.
pub fn merge(list: &mut Vec<MediaPreset>, entries: Vec<serde_json::Value>) -> Merged {
    let mut merged = Merged::default();
    for entry in entries {
        let preset = serde_json::from_value::<MediaPreset>(entry)
            .ok()
            .map(|mut preset| {
                preset.name = preset.name.trim().to_string();
                preset
            })
            .filter(is_valid);
        let Some(preset) = preset else {
            merged.skipped += 1;
            continue;
        };
        if let Some(slot) = list.iter_mut().find(|p| p.name == preset.name) {
            *slot = preset;
            merged.replaced += 1;
        } else if list.len() >= MAX_MEDIA_PRESETS {
            merged.over_limit += 1;
        } else {
            list.push(preset);
            merged.added += 1;
        }
    }
    merged
}

/// The status line for a finished import.
fn merged_message(merged: Merged) -> String {
    let mut status = i18n::fill(
        "imported {count} size(s)",
        &[("count", &(merged.added + merged.replaced).to_string())],
    );
    if merged.replaced > 0 {
        status.push_str("; ");
        status.push_str(&i18n::fill(
            "{count} replaced a size of the same name",
            &[("count", &merged.replaced.to_string())],
        ));
    }
    if merged.skipped > 0 {
        status.push_str("; ");
        status.push_str(&i18n::fill(
            "{count} skipped (not a named size within the page limits)",
            &[("count", &merged.skipped.to_string())],
        ));
    }
    if merged.over_limit > 0 {
        status.push_str("; ");
        status.push_str(&i18n::fill(
            "{count} not imported (the list is at its limit of {max})",
            &[
                ("count", &merged.over_limit.to_string()),
                ("max", &MAX_MEDIA_PRESETS.to_string()),
            ],
        ));
    }
    status
}

/// At most [`MAX_IMPORT_BYTES`] of the file at `path` as text.
#[cfg(not(target_arch = "wasm32"))]
fn read_capped(path: &std::path::Path) -> Result<String, String> {
    use std::io::Read as _;
    let unreadable = || i18n::t("could not read the saved sizes file");
    let file = std::fs::File::open(path).map_err(|_| unreadable())?;
    let mut text = String::new();
    // One byte past the cap tells a file at the cap from a longer one.
    file.take(MAX_IMPORT_BYTES + 1)
        .read_to_string(&mut text)
        .map_err(|_| unreadable())?;
    if text.len() as u64 > MAX_IMPORT_BYTES {
        return Err(i18n::t("not imported: the file is too large"));
    }
    Ok(text)
}

impl StencilApp {
    /// Save the page's size as `name`, replacing the saved size of that name.
    pub fn save_media_preset(&mut self, name: &str) {
        let board = &self.engine.doc.board;
        let (width, height) = (board.width_mm, board.height_mm);
        match save(&mut self.prefs.media_presets, name, width, height) {
            Ok(index) => {
                self.media_presets.selected = Some(index);
                self.save_prefs();
                self.status = i18n::fill("saved size {name}", &[("name", name.trim())]);
            }
            Err(error) => self.status = error,
        }
    }

    /// Set the page to saved size `index`, kept on the cutting mat when Page Setup
    /// constrains media to it.
    pub fn apply_media_preset(&mut self, index: usize) {
        let Some(preset) = self.prefs.media_presets.get(index).cloned() else {
            return;
        };
        if !is_valid(&preset) {
            self.status = i18n::t("that saved size is outside what Page Setup accepts");
            return;
        }
        let (width, height) = if self.prefs.constrain_media {
            crate::page_setup::constrain_to_mat(preset.width_mm, preset.height_mm, self.mat)
        } else {
            (preset.width_mm, preset.height_mm)
        };
        let board = &self.engine.doc.board;
        if (board.width_mm - width).abs() > 1e-9 || (board.height_mm - height).abs() > 1e-9 {
            self.set_board(width, height);
        }
        self.media_presets.selected = Some(index);
        self.media_presets.name = preset.name.clone();
        let fitted =
            (width - preset.width_mm).abs() > 1e-9 || (height - preset.height_mm).abs() > 1e-9;
        self.status = if fitted {
            i18n::fill(
                "page set to {name}, reduced to fit the cutting mat",
                &[("name", &preset.name)],
            )
        } else {
            i18n::fill("page set to {name}", &[("name", &preset.name)])
        };
    }

    /// Give the selected saved size the name `name`.
    pub fn rename_media_preset(&mut self, name: &str) {
        let Some(index) = self.media_presets.selected else {
            self.status = i18n::t("choose a saved size first");
            return;
        };
        match rename(&mut self.prefs.media_presets, index, name) {
            Ok(()) => {
                self.save_prefs();
                self.status = i18n::fill("renamed the size to {name}", &[("name", name.trim())]);
            }
            Err(error) => self.status = error,
        }
    }

    /// Forget the selected saved size. The page keeps its size.
    pub fn delete_media_preset(&mut self) {
        let Some(index) = self
            .media_presets
            .selected
            .take()
            .filter(|index| *index < self.prefs.media_presets.len())
        else {
            self.status = i18n::t("choose a saved size first");
            return;
        };
        let removed = self.prefs.media_presets.remove(index);
        self.save_prefs();
        self.status = i18n::fill("deleted size {name}", &[("name", &removed.name)]);
    }

    /// Write the saved sizes to a JSON file the user picks.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn export_media_presets(&mut self) {
        let sizes: Vec<&MediaPreset> = self
            .prefs
            .media_presets
            .iter()
            .filter(|p| is_valid(p))
            .collect();
        if sizes.is_empty() {
            self.status = i18n::t("there are no saved sizes to export");
            return;
        }
        let Some(path) = self.picker.save(&[], "media-sizes.json") else {
            return;
        };
        let written = serde_json::to_string_pretty(&sizes)
            .ok()
            .and_then(|json| std::fs::write(&path, json).ok());
        self.status = match written {
            Some(()) => i18n::fill(
                "exported {count} size(s) to {path}",
                &[
                    ("count", &sizes.len().to_string()),
                    ("path", &path.display().to_string()),
                ],
            ),
            None => i18n::t("could not export the saved sizes"),
        };
    }

    /// Merge the saved sizes of a JSON file the user picks into the list.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn import_media_presets(&mut self) {
        let Some(path) = self.picker.open(&[("Media sizes", &["json"])]) else {
            return;
        };
        let entries = read_capped(&path).and_then(|text| parse(&text));
        self.status = match entries {
            Ok(entries) => {
                let merged = merge(&mut self.prefs.media_presets, entries);
                if merged.added + merged.replaced > 0 {
                    self.save_prefs();
                }
                merged_message(merged)
            }
            Err(error) => error,
        };
    }

    #[cfg(target_arch = "wasm32")]
    pub fn import_media_presets(&mut self) {
        self.status = i18n::t("importing saved sizes needs the desktop app");
    }

    #[cfg(target_arch = "wasm32")]
    pub fn export_media_presets(&mut self) {
        self.status = i18n::t("exporting saved sizes needs the desktop app");
    }

    /// Carry out what the My sizes controls asked for.
    pub fn run_media_preset_action(&mut self, action: MediaPresetAction) {
        let name = self.media_presets.name.clone();
        match action {
            MediaPresetAction::Select(selected) => {
                self.media_presets.selected = selected;
                if let Some(preset) = selected.and_then(|i| self.prefs.media_presets.get(i)) {
                    self.media_presets.name = preset.name.clone();
                }
            }
            MediaPresetAction::Save => self.save_media_preset(&name),
            MediaPresetAction::Rename => self.rename_media_preset(&name),
            MediaPresetAction::Delete => self.delete_media_preset(),
            MediaPresetAction::Import => self.import_media_presets(),
            MediaPresetAction::Export => self.export_media_presets(),
        }
    }
}

/// Page Setup › My sizes: choose a saved size to rename or delete, save the page's size
/// under a name, and import or export the list. Reports what was asked; the caller runs it
/// once the panel is drawn.
pub fn controls(
    ui: &mut egui::Ui,
    presets: &[MediaPreset],
    state: &mut MediaPresetUi,
) -> Option<MediaPresetAction> {
    let mut action = None;
    let _ = Text::new(i18n::t("My sizes"))
        .role(TypeRole::Label)
        .show(ui);
    let mut entries: Vec<Entry<Option<usize>>> = vec![Entry::new(None, i18n::t("Choose…"))];
    entries.extend(
        presets
            .iter()
            .enumerate()
            .map(|(i, preset)| Entry::new(Some(i), label(preset))),
    );
    let mut selected = state.selected.filter(|i| *i < presets.len());
    let has_selection = selected.is_some();
    Row::new().wrap(true).show(ui, |ui, _| {
        let edit = Select::new(i18n::t("My sizes"), Bind::bound(&mut selected), &entries)
            .id_salt("page-my-size")
            .show(ui);
        if let Some(picked) = edit.events.committed() {
            action = Some(MediaPresetAction::Select(*picked));
        }
        if Button::new(i18n::t("Delete"))
            .size(ControlSize::Sm)
            .id_salt("page-my-size-delete")
            .enabled(has_selection)
            .show(ui)
            .clicked()
        {
            action = Some(MediaPresetAction::Delete);
        }
    });
    Row::new().wrap(true).show(ui, |ui, _| {
        let _ = TextField::new(i18n::t("Size name"), Bind::bound(&mut state.name))
            .placeholder(i18n::t("Size name"))
            .limit(MAX_NAME_CHARS)
            .id_salt("page-my-size-name")
            .show(ui);
        if Button::new(i18n::t("Save page size"))
            .size(ControlSize::Sm)
            .id_salt("page-my-size-save")
            .show(ui)
            .clicked()
        {
            action = Some(MediaPresetAction::Save);
        }
        if Button::new(i18n::t("Rename"))
            .size(ControlSize::Sm)
            .id_salt("page-my-size-rename")
            .enabled(has_selection)
            .show(ui)
            .clicked()
        {
            action = Some(MediaPresetAction::Rename);
        }
    });
    Row::new().wrap(true).show(ui, |ui, _| {
        if Button::new(i18n::t("Import sizes…"))
            .size(ControlSize::Sm)
            .id_salt("page-my-size-import")
            .show(ui)
            .clicked()
        {
            action = Some(MediaPresetAction::Import);
        }
        if Button::new(i18n::t("Export sizes…"))
            .size(ControlSize::Sm)
            .id_salt("page-my-size-export")
            .enabled(!presets.is_empty())
            .show(ui)
            .clicked()
        {
            action = Some(MediaPresetAction::Export);
        }
    });
    action
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::page_setup::{MediaChoice, media_choices};
    use crate::pickers::{Pick, Picker};

    fn temp_file(tag: &str) -> std::path::PathBuf {
        use std::sync::atomic::{AtomicU32, Ordering};
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "stencilcraft-media-sizes-{}-{tag}-{n}.json",
            std::process::id()
        ))
    }

    fn app_with_page(width: f64, height: f64) -> StencilApp {
        let mut app = StencilApp::new(None);
        app.prefs.constrain_media = false;
        app.set_board(width, height);
        app
    }

    fn import_text(app: &mut StencilApp, tag: &str, text: &[u8]) {
        let path = temp_file(tag);
        std::fs::write(&path, text).expect("write the import file");
        app.picker = Picker::scripted([Pick::Path(path.clone())]);
        app.import_media_presets();
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_saved_size_is_listed_and_applying_it_sets_the_page() {
        let mut app = app_with_page(123.0, 456.0);
        app.save_media_preset("  Offcut  ");
        let model = app.send.model;
        let listed = media_choices(model, &app.prefs.media_presets);
        let (index, label) = listed
            .iter()
            .find_map(|(choice, label)| match choice {
                MediaChoice::Saved(index) => Some((*index, label)),
                MediaChoice::BuiltIn(_) => None,
            })
            .expect("the saved size is in the Media Size list");
        assert!(label.starts_with("Offcut"), "{label}");

        app.set_board(200.0, 200.0);
        app.apply_media_preset(index);
        let board = &app.engine.doc.board;
        assert_eq!((board.width_mm, board.height_mm), (123.0, 456.0));
        // One undo step, like any other page change.
        app.run_command(stencilcraft_engine::Command::Undo);
        assert_eq!(app.engine.doc.board.width_mm, 200.0);
    }

    #[test]
    fn saving_under_an_existing_name_replaces_it() {
        let mut app = app_with_page(100.0, 150.0);
        app.save_media_preset("Scrap");
        app.set_board(210.0, 90.0);
        app.save_media_preset("Scrap");
        assert_eq!(app.prefs.media_presets.len(), 1);
        assert_eq!(app.prefs.media_presets[0].width_mm, 210.0);

        app.save_media_preset("   ");
        let too_long = "x".repeat(MAX_NAME_CHARS + 1);
        app.save_media_preset(&too_long);
        assert_eq!(
            app.prefs.media_presets.len(),
            1,
            "unusable names are refused"
        );
        assert!(!app.status.starts_with("saved"), "{}", app.status);
    }

    #[test]
    fn rename_and_delete_act_on_the_selected_size() {
        let mut app = app_with_page(100.0, 150.0);
        app.save_media_preset("First");
        app.set_board(50.0, 60.0);
        app.save_media_preset("Second");

        app.run_media_preset_action(MediaPresetAction::Select(Some(0)));
        app.rename_media_preset("Second");
        assert_eq!(
            app.prefs.media_presets[0].name, "First",
            "a taken name is refused"
        );
        app.rename_media_preset("Card stock");
        assert_eq!(app.prefs.media_presets[0].name, "Card stock");
        assert_eq!(app.prefs.media_presets[0].width_mm, 100.0);

        let page = app.engine.doc.board.clone();
        app.delete_media_preset();
        let names: Vec<_> = app.prefs.media_presets.iter().map(|p| &p.name).collect();
        assert_eq!(names, ["Second"]);
        assert_eq!(app.engine.doc.board, page, "deleting leaves the page alone");
        app.delete_media_preset();
        assert_eq!(app.prefs.media_presets.len(), 1, "nothing is selected now");
    }

    #[test]
    fn exported_sizes_import_into_fresh_preferences() {
        let mut app = app_with_page(100.0, 150.0);
        app.save_media_preset("Offcut A");
        app.set_board(333.5, 90.25);
        app.save_media_preset("Offcut B");
        let path = temp_file("round-trip");
        app.picker = Picker::scripted([Pick::Path(path.clone())]);
        app.export_media_presets();

        let mut other = StencilApp::new(None);
        other.prefs.media_presets.clear();
        other.picker = Picker::scripted([Pick::Path(path.clone())]);
        other.import_media_presets();
        let _ = std::fs::remove_file(path);
        assert_eq!(other.prefs.media_presets, app.prefs.media_presets);

        // The preferences file carries them too, and one written before this feature loads.
        let json = serde_json::to_string(&other.prefs).expect("serialise");
        let back: crate::UserPrefs = serde_json::from_str(&json).expect("parse");
        assert_eq!(back.media_presets, app.prefs.media_presets);
        let old: crate::UserPrefs = serde_json::from_str("{}").expect("old preferences");
        assert!(old.media_presets.is_empty());
    }

    #[test]
    fn import_replaces_a_size_of_the_same_name_and_keeps_the_rest() {
        let mut app = app_with_page(100.0, 150.0);
        app.save_media_preset("Shared");
        app.set_board(70.0, 80.0);
        app.save_media_preset("Mine");
        import_text(
            &mut app,
            "merge",
            br#"[{"name":"Shared","width_mm":250,"height_mm":350},
                {"name":"Theirs","width_mm":40,"height_mm":50}]"#,
        );
        let sizes: Vec<_> = app
            .prefs
            .media_presets
            .iter()
            .map(|p| (p.name.as_str(), p.width_mm))
            .collect();
        assert_eq!(sizes, [("Shared", 250.0), ("Mine", 70.0), ("Theirs", 40.0)]);
    }

    #[test]
    fn hostile_imports_are_refused_or_skipped_with_a_message() {
        let mut app = app_with_page(100.0, 150.0);
        app.save_media_preset("Kept");
        let before = app.prefs.media_presets.clone();

        // Entries that are not a named size within the page limits are skipped, each for a
        // different reason; the one good entry after them still arrives.
        let long = "n".repeat(MAX_NAME_CHARS + 1);
        let entries = format!(
            r#"[
                {{"name":"negative","width_mm":-5,"height_mm":10}},
                {{"name":"zero","width_mm":0,"height_mm":10}},
                {{"name":"huge","width_mm":1e300,"height_mm":10}},
                {{"name":"null size","width_mm":null,"height_mm":10}},
                {{"name":"text size","width_mm":"wide","height_mm":10}},
                {{"name":"","width_mm":10,"height_mm":10}},
                {{"name":"   ","width_mm":10,"height_mm":10}},
                {{"name":"{long}","width_mm":10,"height_mm":10}},
                {{"name":"line\nbreak","width_mm":10,"height_mm":10}},
                {{"width_mm":10,"height_mm":10}},
                42, null, "size", [], {{}},
                {{"name":"Good","width_mm":10,"height_mm":20}}
            ]"#
        );
        import_text(&mut app, "bad-entries", entries.as_bytes());
        let names: Vec<_> = app.prefs.media_presets.iter().map(|p| &p.name).collect();
        assert_eq!(names, ["Kept", "Good"]);
        assert!(app.status.contains("skipped"), "{}", app.status);
        assert!(app.prefs.media_presets.iter().all(is_valid));

        // Files that are not a list of sizes change nothing and say so.
        app.prefs.media_presets = before.clone();
        for (tag, text) in [
            ("empty", &b""[..]),
            ("object", br#"{"name":"x"}"#),
            ("truncated", br#"[{"name":"x","width_mm":1"#),
            (
                "overflow",
                br#"[{"name":"x","width_mm":1e999,"height_mm":1}]"#,
            ),
            ("nan", br#"[{"name":"x","width_mm":NaN,"height_mm":1}]"#),
            ("not-utf8", &[0xff, 0xfe, 0x00, 0x5b][..]),
            ("deep", "[".repeat(100_000).as_bytes()),
        ] {
            app.status.clear();
            import_text(&mut app, tag, text);
            assert_eq!(app.prefs.media_presets, before, "{tag}");
            assert!(!app.status.is_empty(), "{tag}");
        }

        // A file past the size cap is refused whole, though its entries are valid.
        let entry = r#"{"name":"Big","width_mm":10,"height_mm":20},"#;
        let count = MAX_IMPORT_BYTES as usize / entry.len() + 2;
        let big = format!("[{}{}]", entry.repeat(count), entry.trim_end_matches(','));
        app.status.clear();
        import_text(&mut app, "oversized", big.as_bytes());
        assert_eq!(app.prefs.media_presets, before);
        assert!(app.status.contains("too large"), "{}", app.status);

        // A missing file is reported, not a crash.
        app.status.clear();
        app.picker = Picker::scripted([Pick::Path(temp_file("missing"))]);
        app.import_media_presets();
        assert_eq!(app.prefs.media_presets, before);
        assert!(!app.status.is_empty());
    }

    #[test]
    fn the_list_never_grows_past_its_cap() {
        let mut app = app_with_page(100.0, 150.0);
        let entries: Vec<_> = (0..MAX_MEDIA_PRESETS + 25)
            .map(|i| format!(r#"{{"name":"Size {i}","width_mm":10,"height_mm":20}}"#))
            .collect();
        import_text(
            &mut app,
            "many",
            format!("[{}]", entries.join(",")).as_bytes(),
        );
        assert_eq!(app.prefs.media_presets.len(), MAX_MEDIA_PRESETS);
        assert!(app.status.contains("not imported"), "{}", app.status);

        app.save_media_preset("One more");
        assert_eq!(app.prefs.media_presets.len(), MAX_MEDIA_PRESETS);
        assert!(app.prefs.media_presets.iter().all(|p| p.name != "One more"));
        // A name already in the full list can still be saved again.
        app.save_media_preset("Size 3");
        assert_eq!(app.prefs.media_presets[3].width_mm, 100.0);
    }

    #[test]
    fn a_size_larger_than_the_mat_is_fitted_when_media_is_constrained() {
        use stencilcraft_machine::Mat;
        let mut app = app_with_page(900.0, 1200.0);
        app.save_media_preset("Banner");
        app.set_board(100.0, 100.0);
        app.mat = Mat::Cameo12x12;
        app.prefs.constrain_media = true;
        app.apply_media_preset(0);
        let (down, right) = Mat::Cameo12x12.extent_mm();
        let board = &app.engine.doc.board;
        assert!(board.width_mm <= right && board.height_mm <= down);
        assert!(board.width_mm > 100.0, "the size was applied");
        assert!(app.status.contains("fit"), "{}", app.status);
    }

    #[test]
    fn my_sizes_controls_save_the_page_size_from_the_panel() {
        use egui_kittest::{Harness, kittest::Queryable as _};

        let mut app = app_with_page(140.0, 260.0);
        app.prefs.media_presets.clear();
        app.media_presets.name = "Panel size".to_string();
        let mut h = Harness::builder()
            .with_size([520.0, 1100.0])
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx).expect("install runtime");
            })
            .build_ui_state(|ui, app: &mut StencilApp| app.page_setup_panel(ui), app);
        h.run();
        h.get_by_label("Save page size").click();
        h.run();
        let saved = &h.state().prefs.media_presets;
        assert_eq!(saved.len(), 1);
        assert_eq!(
            (
                saved[0].name.as_str(),
                saved[0].width_mm,
                saved[0].height_mm
            ),
            ("Panel size", 140.0, 260.0)
        );
        // The new size is the one Rename and Delete act on, by keyboard too.
        h.get_by_label("Delete").focus();
        h.key_press(egui::Key::Enter);
        h.run();
        assert!(h.state().prefs.media_presets.is_empty());
    }

    #[test]
    fn restore_factory_defaults_keeps_saved_media_presets() {
        let mut app = app_with_page(150.0, 220.0);
        app.save_media_preset("Keep me");
        app.restore_factory_defaults();
        assert_eq!(app.prefs.media_presets.len(), 1);
        assert_eq!(app.prefs.media_presets[0].name, "Keep me");
    }

    #[test]
    fn apply_updates_name_field_and_matching_respects_orientation() {
        let mut app = app_with_page(300.0, 100.0);
        app.save_media_preset("Wide banner");
        app.set_board(100.0, 300.0);
        app.save_media_preset("Tall strip");

        assert_eq!(matching(&app.prefs.media_presets, 300.0, 100.0), Some(0));
        assert_eq!(matching(&app.prefs.media_presets, 100.0, 300.0), Some(1));
        assert_eq!(
            matching(&app.prefs.media_presets[..1], 100.0, 300.0),
            None,
            "opposite orientation must not claim the saved preset is already active"
        );

        app.media_presets.name = "Tall strip".to_string();
        app.apply_media_preset(0);
        assert_eq!(app.media_presets.selected, Some(0));
        assert_eq!(app.media_presets.name, "Wide banner");
    }
}
