//! Edit › History, Edit › Preferences and Select › Save/Edit Selection panels.

use craft_theme::TypeRole;
use craft_ui::choice::{Checkbox, Segmented};
use craft_ui::contract::{Bind, Entry, Props as _, Show as _, ShowContainer as _};
use craft_ui::display::{Divider, Text};
use craft_ui::layout_components::Row;
use craft_ui::patterns::panels::{HistoryEvent, HistoryKey, HistoryPanel, HistoryRow};
use craft_ui::pickers::Select;
use craft_ui::sections::Panel;
use craft_ui::text::TextField;
use eframe::egui;
use stencilcraft_ui_egui::ColorTheme;

use crate::panels::{button, hint};
use crate::{StencilApp, TopMenuAction};

/// A command's JSON name as a History line: `shape.add-rect` → "Add rect".
pub fn history_title(label: &str) -> String {
    let (group, action) = label.rsplit_once('.').unwrap_or(("", label));
    let name = match action {
        "affine" | "transform" => "transform".to_string(),
        "set-bounds" => "resize".to_string(),
        // A one-word action reads better with what it acts on: "Set kerf", "New document".
        _ if !action.contains('-') && !group.is_empty() => format!("{action} {group}"),
        _ => action.replace('-', " "),
    };
    let mut chars = name.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => "Edit".to_string(),
    }
}

/// Parameters for File › Export › Tiled SVG Sheets….
#[derive(Clone, Debug, PartialEq)]
pub struct TiledExportDraft {
    pub open: bool,
    pub sheet_w_mm: f64,
    pub sheet_h_mm: f64,
    pub overlap_mm: f64,
    pub marks: bool,
    pub scope: stencilcraft_tiling::TileScope,
}

impl Default for TiledExportDraft {
    fn default() -> Self {
        Self {
            open: false,
            sheet_w_mm: 300.0,
            sheet_h_mm: 300.0,
            overlap_mm: 10.0,
            marks: true,
            scope: stencilcraft_tiling::TileScope::Page,
        }
    }
}

/// Parameters for Type › Smart Punctuation….
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SmartPunctuationDraft {
    pub open: bool,
    pub quotes: bool,
    pub dashes: bool,
    pub ellipsis: bool,
}

impl Default for SmartPunctuationDraft {
    fn default() -> Self {
        Self {
            open: false,
            quotes: true,
            dashes: true,
            ellipsis: true,
        }
    }
}

/// Parameters for Object › Path › Split Into Grid….
#[derive(Clone, Debug, PartialEq)]
pub struct SplitGridDraft {
    pub open: bool,
    pub rows: u32,
    pub columns: u32,
    pub row_gutter_mm: f64,
    pub col_gutter_mm: f64,
}

impl Default for SplitGridDraft {
    fn default() -> Self {
        Self {
            open: false,
            rows: 2,
            columns: 2,
            row_gutter_mm: 2.0,
            col_gutter_mm: 2.0,
        }
    }
}

/// A named selection (Select › Save Selection).
#[derive(Clone, Debug, PartialEq)]
pub struct SavedSelection {
    pub name: String,
    pub ids: Vec<u64>,
}

/// A row of the colour panels' swatches bound to `value`; with `none`, a first "Default"
/// choice for no colour.
pub(crate) fn swatch_row(ui: &mut egui::Ui, id: &str, value: &mut Option<String>, none: bool) {
    use craft_ui::choice::Swatch;
    Row::new().wrap(true).show(ui, |ui, _| {
        if none && crate::panels::button(ui, "Default", value.is_some()) {
            *value = None;
        }
        for (i, colour) in crate::colour_panels::PALETTE.iter().enumerate() {
            let Some(c) = stencilcraft_ui_egui::parse_hex_colour(colour) else {
                continue;
            };
            if Swatch::new(*colour, craft_theme::Srgba::from(c))
                .id_salt(format!("{id}-{i}"))
                .size(craft_theme::ControlSize::Sm)
                .selected(value.as_deref() == Some(*colour))
                .show(ui)
                .clicked
            {
                *value = Some((*colour).to_string());
            }
        }
    });
}

impl StencilApp {
    /// Step undo/redo until `done` commands are applied.
    pub fn history_go_to(&mut self, done: usize) {
        let mut guard = 0;
        while self.engine.undo_labels().len() > done && guard < 1000 {
            if !self.engine.undo() {
                break;
            }
            guard += 1;
        }
        while self.engine.undo_labels().len() < done && guard < 1000 {
            if !self.engine.redo() {
                break;
            }
            guard += 1;
        }
        self.retain_valid_selection();
    }

    pub fn history_panel(&mut self, ui: &mut egui::Ui) {
        let undo = self.engine.undo_labels();
        let redo = self.engine.redo_labels();
        let done = undo.len();
        let start = HistoryRow::state(0, crate::i18n::t("Start"));
        let rows: Vec<_> = std::iter::once(start)
            .chain(
                undo.iter()
                    .enumerate()
                    .map(|(i, label)| HistoryRow::state((i + 1) as u64, history_title(label))),
            )
            .chain(redo.iter().enumerate().map(|(i, label)| {
                HistoryRow::state((done + i + 1) as u64, history_title(label)).redo(true)
            }))
            .collect();
        let current = Some(HistoryKey::State(done as u64));
        let mut go_to = None;
        let _ = Panel::new("History")
            .id_salt("stencilcraft-history-panel")
            .collection_body()
            .footer(|ui, _| hint(ui, "Click a step to go back (or forward) to it."))
            .show(ui, |ui, _| {
                let output = HistoryPanel::new(&rows, current)
                    .can_delete(|_| false)
                    .show(ui);
                if !ui.is_sizing_pass() {
                    for event in output.events {
                        if let HistoryEvent::Select(HistoryKey::State(state)) = event {
                            go_to = usize::try_from(state).ok().filter(|&i| i < rows.len());
                        }
                    }
                }
            });
        if let Some(done) = go_to {
            self.history_go_to(done);
        }
    }

    pub fn preferences_panel(&mut self, ui: &mut egui::Ui) {
        let numbers = self.locale_numbers.clone();
        let mut restore = false;
        let mut prefs = self.prefs.clone();
        let mut theme = self.theme;
        let theme_entries = [
            Entry::new(ColorTheme::Dark, crate::i18n::t("Dark")),
            Entry::new(ColorTheme::Light, crate::i18n::t("Light")),
        ];
        let mut language_entries = vec![Entry::new(
            crate::i18n::SYSTEM.to_string(),
            crate::i18n::t("Auto (Match System)"),
        )];
        for lang in crate::i18n::languages() {
            language_entries.push(Entry::new(lang.code.to_string(), lang.name));
        }
        let unit_entries: Vec<Entry<stencilcraft_ui_egui::LengthUnit>> =
            stencilcraft_ui_egui::LengthUnit::ALL
                .into_iter()
                .map(|u| Entry::new(u, u.symbol()))
                .collect();
        let _ = Panel::new(crate::i18n::t("Preferences"))
            .id_salt("stencilcraft-preferences-panel")
            .show(ui, |ui, _| {
                let _ = Text::new(crate::i18n::t("Appearance"))
                    .role(TypeRole::Label)
                    .show(ui);
                let _ = Segmented::new(
                    crate::i18n::t("Theme"),
                    Bind::bound(&mut theme),
                    &theme_entries,
                )
                .id_salt("pref-theme")
                .show(ui);
                let _ = Select::new(
                    crate::i18n::t("Language"),
                    Bind::bound(&mut prefs.language),
                    &language_entries,
                )
                .id_salt("pref-language")
                .show(ui);
                Divider::horizontal().show(ui);
                let _ = Text::new(crate::i18n::t("Canvas"))
                    .role(TypeRole::Label)
                    .show(ui);
                for (label, value) in [
                    ("Show rulers", &mut prefs.show_rulers),
                    ("Show grid", &mut prefs.show_grid),
                    ("Show guides", &mut prefs.show_guides),
                    ("Smart guides", &mut prefs.smart_guides),
                    ("Show dimensions", &mut prefs.show_dimensions),
                    ("Show cut border", &mut prefs.show_cut_border),
                    ("Show print border", &mut prefs.show_print_border),
                    ("Mat preview", &mut prefs.mat_preview),
                    ("Outline view", &mut prefs.outline_view),
                ] {
                    let _ = Checkbox::new(Bind::bound(value))
                        .label(crate::i18n::t(label))
                        .show(ui);
                }
                Divider::horizontal().show(ui);
                let _ = Text::new(crate::i18n::t("Units"))
                    .role(TypeRole::Label)
                    .show(ui);
                let _ = Segmented::new(
                    crate::i18n::t("Units"),
                    Bind::bound(&mut prefs.length_unit),
                    &unit_entries,
                )
                .id_salt("pref-units")
                .show(ui);
                Divider::horizontal().show(ui);
                let _ = Text::new(crate::i18n::t("Defaults: new shapes"))
                    .role(TypeRole::Label)
                    .show(ui);
                let mut solid = prefs.default_fill.is_some();
                let _ = Segmented::new(
                    crate::i18n::t("Default fill style"),
                    Bind::bound(&mut solid),
                    &[
                        Entry::new(false, crate::i18n::t("Outline only")),
                        Entry::new(true, crate::i18n::t("Solid fill")),
                    ],
                )
                .id_salt("pref-default-fill")
                .show(ui);
                if solid != prefs.default_fill.is_some() {
                    prefs.default_fill = solid.then(|| "#000000".to_string());
                }
                if solid {
                    hint(ui, &crate::i18n::t("Fill"));
                    swatch_row(ui, "pref-fill", &mut prefs.default_fill, false);
                }
                hint(ui, &crate::i18n::t("Line"));
                swatch_row(ui, "pref-line", &mut prefs.default_line, true);
                let _ = Checkbox::new(Bind::bound(&mut prefs.cut_to_page_edge))
                    .label(crate::i18n::t("Cut to edge of page"))
                    .show(ui);
                hint(ui, &crate::i18n::t("Panel mode"));
                let _ = Segmented::new(
                    crate::i18n::t("Panel mode"),
                    Bind::bound(&mut prefs.panel_mode),
                    &[
                        Entry::new(crate::PanelMode::Flexible, crate::i18n::t("Flexible")),
                        Entry::new(crate::PanelMode::Single, crate::i18n::t("Single")),
                        Entry::new(crate::PanelMode::Multiple, crate::i18n::t("Multiple")),
                    ],
                )
                .id_salt("pref-panel-mode")
                .show(ui);
                Divider::horizontal().show(ui);
                let _ = Text::new(crate::i18n::t("Print"))
                    .role(TypeRole::Label)
                    .show(ui);
                let _ = Checkbox::new(Bind::bound(&mut prefs.show_print_preview))
                    .label(crate::i18n::t("Show print preview"))
                    .show(ui);
                hint(ui, &crate::i18n::t("Print resolution"));
                let custom_id = ui.make_persistent_id("pref-print-dpi-custom-mode");
                let matching_preset = [300.0, 600.0, 1200.0]
                    .into_iter()
                    .find(|d| (prefs.print_dpi - d).abs() < 1e-9)
                    .map(|d| d as u32);
                let mut custom_mode = ui.ctx().data(|d| d.get_temp::<bool>(custom_id)).unwrap_or(
                    matching_preset.is_none(),
                );
                let mut preset = if custom_mode {
                    0
                } else {
                    matching_preset.unwrap_or(0)
                };
                let _ = Segmented::new(
                    crate::i18n::t("Print resolution"),
                    Bind::bound(&mut preset),
                    &[
                        Entry::new(300, crate::i18n::t("300 dpi")),
                        Entry::new(600, crate::i18n::t("600 dpi")),
                        Entry::new(1200, crate::i18n::t("1200 dpi")),
                        Entry::new(0, crate::i18n::t("Custom")),
                    ],
                )
                .id_salt("pref-print-dpi")
                .show(ui);
                if preset != 0 {
                    custom_mode = false;
                    prefs.print_dpi = f64::from(preset);
                } else {
                    custom_mode = true;
                    crate::panels::number(
                        ui,
                        "pref-print-dpi-custom",
                        &crate::i18n::t("Custom print resolution"),
                        &mut prefs.print_dpi,
                        72.0..=2400.0,
                        "{n} dpi",
                        &numbers,
                    );
                }
                ui.ctx().data_mut(|d| d.insert_temp(custom_id, custom_mode));
                Divider::horizontal().show(ui);
                let _ = Text::new(crate::i18n::t("Import"))
                    .role(TypeRole::Label)
                    .show(ui);
                hint(ui, &crate::i18n::t("DXF files open:"));
                let _ = Segmented::new(
                    crate::i18n::t("DXF: Open"),
                    Bind::bound(&mut prefs.dxf_fit_to_page),
                    &[
                        Entry::new(true, crate::i18n::t("Fit to Page")),
                        Entry::new(false, crate::i18n::t("As-is")),
                    ],
                )
                .id_salt("pref-dxf-open")
                .show(ui);
                let _ = Checkbox::new(Bind::bound(&mut prefs.import_join_lines))
                    .label(crate::i18n::t("Join lines into polylines"))
                    .show(ui);
                let _ = Checkbox::new(Bind::bound(&mut prefs.png_autotrace))
                    .label(crate::i18n::t("PNG: Autotrace (cut round transparency)"))
                    .show(ui);
                Divider::horizontal().show(ui);
                let _ = Text::new(crate::i18n::t("Tools: action after tool use"))
                    .role(TypeRole::Label)
                    .show(ui);
                for (label, id, value, keep) in [
                    (
                        "After creating a shape",
                        "pref-after-shape",
                        &mut prefs.select_after_drawing,
                        "Continue drawing",
                    ),
                    (
                        "After drawing freehand",
                        "pref-after-freehand",
                        &mut prefs.select_after_freehand,
                        "Continue drawing",
                    ),
                    (
                        "After using the Eraser",
                        "pref-after-eraser",
                        &mut prefs.select_after_eraser,
                        "Continue erasing",
                    ),
                    (
                        "After using the Knife",
                        "pref-after-knife",
                        &mut prefs.select_after_knife,
                        "Continue cutting",
                    ),
                    (
                        "After using Zoom",
                        "pref-after-zoom",
                        &mut prefs.select_after_zoom,
                        "Continue zooming",
                    ),
                ] {
                    let t_label = crate::i18n::t(label);
                    hint(ui, &t_label);
                    let _ = Segmented::new(
                        t_label,
                        Bind::bound(value),
                        &[
                            Entry::new(false, crate::i18n::t(keep)),
                            Entry::new(true, crate::i18n::t("Choose Select")),
                        ],
                    )
                    .id_salt(id)
                    .show(ui);
                }
                hint(ui, &crate::i18n::t("When drag selecting"));
                let _ = Segmented::new(
                    crate::i18n::t("When drag selecting"),
                    Bind::bound(&mut prefs.drag_select_inside),
                    &[
                        Entry::new(false, crate::i18n::t("Shapes touching the box")),
                        Entry::new(true, crate::i18n::t("Shapes fully inside")),
                    ],
                )
                .id_salt("pref-drag-select")
                .show(ui);
                Divider::horizontal().show(ui);
                let _ = Text::new(crate::i18n::t("Sending"))
                    .role(TypeRole::Label)
                    .show(ui);
                let mut auto = prefs.packet_bytes.is_none();
                let _ = Segmented::new(
                    crate::i18n::t("Packet size"),
                    Bind::bound(&mut auto),
                    &[
                        Entry::new(true, crate::i18n::t("Auto (1000)")),
                        Entry::new(false, crate::i18n::t("Custom")),
                    ],
                )
                .id_salt("pref-packet-size")
                .show(ui);
                if auto {
                    prefs.packet_bytes = None;
                } else {
                    let mut bytes = prefs
                        .packet_bytes
                        .unwrap_or(stencilcraft_machine::AUTO_PACKET_BYTES)
                        as f64;
                    crate::panels::number(
                        ui,
                        "pref-packet-bytes",
                        &crate::i18n::t("Packet size"),
                        &mut bytes,
                        64.0..=65_536.0,
                        "{n} bytes",
                        &numbers,
                    );
                    prefs.packet_bytes = Some(bytes.round().clamp(64.0, 65_536.0) as usize);
                }
                hint(
                    ui,
                    &crate::i18n::t(
                        "Bytes sent to the cutter per write; lower it if a machine stops mid-job.",
                    ),
                );
                Divider::horizontal().show(ui);
                let _ = Text::new(crate::i18n::t("Maintenance"))
                    .role(TypeRole::Label)
                    .show(ui);
                if button(ui, &crate::i18n::t("Restore Factory Defaults…"), true) {
                    restore = true;
                }
                hint(
                    ui,
                    &crate::i18n::t(
                        "Designs are always stored in millimetres; Units sets what you read and type. \
                 Designs are snapshotted every 30 s while unsaved.",
                    ),
                );
            });
        if theme != self.theme {
            self.handle_menu_action(TopMenuAction::SetTheme(theme));
        }
        if prefs != self.prefs {
            self.prefs = prefs;
            self.save_prefs();
        }
        if restore {
            self.confirm_restore_defaults = true;
        }
    }

    /// The question before Restore Factory Defaults.
    pub fn restore_defaults_dialog(&mut self, ui: &mut egui::Ui) {
        use craft_ui::dialog::Dialog;
        use craft_ui::sections::{DialogRole, FooterButton};
        if !self.confirm_restore_defaults {
            return;
        }
        let mut open = true;
        let shown = Dialog::new("Restore factory defaults?")
            .id_salt("restore-factory-defaults")
            .opened(Bind::bound(&mut open))
            .buttons([
                FooterButton::new("Restore", DialogRole::Accept),
                FooterButton::new("Cancel", DialogRole::Cancel),
            ])
            .show(ui, |ui, _| {
                let _ = craft_ui::display::Text::new(
                    "Every preference returns to its default and the panels are reset. Your \
                     designs, recent files, presets, styles and actions are kept.",
                )
                .show(ui);
            });
        if shown.output.picked == Some(0) {
            self.confirm_restore_defaults = false;
            self.restore_factory_defaults();
        } else if !open || shown.output.closed.is_some() {
            self.confirm_restore_defaults = false;
        }
    }

    /// A file could not be imported as an image: the reason, once, in the middle of the
    /// window. The status bar keeps it too, but nobody finds a one-line strip at the bottom.
    pub fn import_error_dialog(&mut self, ui: &mut egui::Ui) {
        use craft_ui::dialog::Dialog;
        use craft_ui::sections::{DialogRole, FooterButton};
        let Some(reason) = self.import_error.clone() else {
            return;
        };
        let mut open = true;
        let shown = Dialog::new(crate::i18n::t("Image import failed"))
            .id_salt("image-import-failed")
            .opened(Bind::bound(&mut open))
            .buttons([FooterButton::new(
                crate::i18n::t("Close"),
                DialogRole::Cancel,
            )])
            .show(ui, |ui, _| {
                let limit = stencilcraft_raster::MAX_PIXELS / 1_000_000;
                let _ = Text::new(crate::i18n::fill(
                    "The image was not added to the document. Images up to {limit} megapixels are supported.",
                    &[("limit", &limit.to_string())],
                ))
                .show(ui);
                let _ = Text::new(reason.clone()).show(ui);
            });
        if !open || shown.output.closed.is_some() || shown.output.picked.is_some() {
            self.import_error = None;
        }
    }

    /// File › File Info…: read-only summary of the active document's metadata and geometry counts.
    pub fn file_info_dialog(&mut self, ui: &mut egui::Ui) {
        use craft_ui::patterns::form_dialogs::{
            DialogFields, PropertiesDialog, PropertiesTab, PropertyRow,
        };
        use kurbo::PathEl;
        if !self.file_info_open {
            return;
        }
        let doc = &self.engine.doc;
        let unit = self.prefs.length_unit;
        let mut shape_count = 0usize;
        let mut text_count = 0usize;
        let mut contour_count = 0usize;
        let mut anchor_count = 0usize;
        for shape in doc.shapes() {
            shape_count += 1;
            if shape.text.is_some() {
                text_count += 1;
            }
            for el in shape.path.elements() {
                match el {
                    PathEl::MoveTo(_) => {
                        contour_count += 1;
                        anchor_count += 1;
                    }
                    PathEl::LineTo(_) | PathEl::QuadTo(_, _) | PathEl::CurveTo(_, _, _) => {
                        anchor_count += 1;
                    }
                    PathEl::ClosePath => {}
                }
            }
        }
        let location = self
            .open_path
            .clone()
            .unwrap_or_else(|| crate::i18n::t("Unsaved"));
        let state = if self.is_modified() {
            crate::i18n::t("Modified")
        } else {
            crate::i18n::t("Saved")
        };
        let board_size = format!(
            "{} × {}",
            unit.format(doc.board.width_mm, 0),
            unit.format(doc.board.height_mm, 0)
        );
        let kerf = unit.format(doc.kerf.width_mm, 2);
        let shapes_text = if text_count > 0 {
            crate::i18n::fill(
                "{count} ({text} live text)",
                &[
                    ("count", &shape_count.to_string()),
                    ("text", &text_count.to_string()),
                ],
            )
        } else {
            shape_count.to_string()
        };
        let rows = vec![
            PropertyRow::heading(crate::i18n::t("Document")),
            PropertyRow::value(crate::i18n::t("Title"), self.doc_title.clone()),
            PropertyRow::value(crate::i18n::t("Location"), location),
            PropertyRow::value(crate::i18n::t("State"), state),
            PropertyRow::value(crate::i18n::t("Page Size"), board_size),
            PropertyRow::value(crate::i18n::t("Kerf"), kerf),
            PropertyRow::space(),
            PropertyRow::heading(crate::i18n::t("Contents")),
            PropertyRow::value(crate::i18n::t("Layers"), doc.layers.len().to_string()),
            PropertyRow::value(
                crate::i18n::t("Operations"),
                doc.operations.len().to_string(),
            ),
            PropertyRow::value(crate::i18n::t("Shapes"), shapes_text),
            PropertyRow::value(crate::i18n::t("Contours"), contour_count.to_string()),
            PropertyRow::value(crate::i18n::t("Anchor Points"), anchor_count.to_string()),
            PropertyRow::value(crate::i18n::t("Groups"), doc.groups.len().to_string()),
            PropertyRow::value(
                crate::i18n::t("Placed Images"),
                doc.images.len().to_string(),
            ),
        ];
        let tabs = [PropertiesTab::new(crate::i18n::t("General"), rows).key("general")];
        let mut fields = DialogFields::new();
        let mut open = true;
        let shown = PropertiesDialog::new(
            "file.info",
            crate::i18n::t("File Info"),
            &tabs[..],
            Bind::bound(&mut fields),
        )
        .read_only(true)
        .opened(Bind::bound(&mut open))
        .show(ui);
        if !open || shown.closed.is_some() {
            self.file_info_open = false;
        }
    }

    /// Edit › Keyboard Shortcuts…: searchable reference of all active menu shortcuts.
    pub fn keyboard_shortcuts_dialog(&mut self, ui: &mut egui::Ui) {
        use craft_ui::contract::Scroll;
        use craft_ui::dialog::Dialog;
        use craft_ui::layout_components::Stack;
        use craft_ui::sections::{DialogRole, FooterButton};
        if !self.keyboard_shortcuts_open {
            return;
        }
        let platform = craft_keymap::egui::platform(ui.ctx());
        let shortcuts = crate::menus::collect_shortcuts(self, platform);
        let mut filter = self.keyboard_shortcuts_filter.clone();
        let needle = filter.trim().to_lowercase();
        let filtered: Vec<(String, String)> = shortcuts
            .into_iter()
            .filter(|(action, key)| {
                needle.is_empty()
                    || action.to_lowercase().contains(&needle)
                    || key.to_lowercase().contains(&needle)
            })
            .collect();
        let mut open = true;
        let shown = Dialog::new(crate::i18n::t("Keyboard Shortcuts"))
            .id_salt("keyboard-shortcuts-dialog")
            .opened(Bind::bound(&mut open))
            .buttons([FooterButton::new(
                crate::i18n::t("Close"),
                DialogRole::Cancel,
            )])
            .show(ui, |ui, _| {
                let _ =
                    TextField::new(crate::i18n::t("Filter shortcuts"), Bind::bound(&mut filter))
                        .id_salt("keyboard-shortcuts-filter")
                        .show(ui);
                if filter.chars().count() > 80 {
                    filter = filter.chars().take(80).collect();
                }
                let env = craft_ui::runtime::env::Env::of(ui);
                let height = craft_ui::style::StyleCx::of_env(ui.ctx(), &env).button_height();
                Stack::new()
                    .scroll(Scroll::vertical())
                    .room_height(height * 12.0)
                    .show(ui, |ui, _| {
                        if filtered.is_empty() {
                            hint(ui, &crate::i18n::t("No matching shortcuts."));
                        }
                        for (action, key) in &filtered {
                            Row::new().show(ui, |ui, _| {
                                let _ = Text::new(action.clone()).show(ui);
                                let _ = Text::new(key.clone()).role(TypeRole::Label).show(ui);
                            });
                        }
                    });
            });
        self.keyboard_shortcuts_filter = filter;
        if !open || shown.output.closed.is_some() || shown.output.picked.is_some() {
            self.keyboard_shortcuts_open = false;
        }
    }

    /// Object › Path › Split Into Grid…: split selected shapes into a grid of cut rectangles.
    pub fn split_grid_dialog(&mut self, ui: &mut egui::Ui) {
        use craft_ui::dialog::Dialog;
        use craft_ui::sections::{DialogRole, FooterButton};
        if !self.split_grid.open {
            return;
        }
        let numbers = self.locale_numbers.clone();
        let unit = self.prefs.length_unit;
        let mut rows = f64::from(self.split_grid.rows);
        let mut columns = f64::from(self.split_grid.columns);
        let mut row_gutter_display = unit.from_mm(self.split_grid.row_gutter_mm);
        let mut col_gutter_display = unit.from_mm(self.split_grid.col_gutter_mm);
        let can_apply =
            !self.selected_shapes.is_empty() && (rows.round() as u32 * columns.round() as u32) >= 2;
        let mut open = true;
        let shown = Dialog::new(crate::i18n::t("Split Into Grid"))
            .id_salt("split-into-grid-dialog")
            .opened(Bind::bound(&mut open))
            .buttons([
                FooterButton::new(crate::i18n::t("Apply"), DialogRole::Accept).enabled(can_apply),
                FooterButton::new(crate::i18n::t("Cancel"), DialogRole::Cancel),
            ])
            .show(ui, |ui, _| {
                crate::panels::number(
                    ui,
                    "split-grid-rows",
                    &crate::i18n::t("Rows"),
                    &mut rows,
                    1.0..=100.0,
                    "{n}",
                    &numbers,
                );
                crate::panels::number(
                    ui,
                    "split-grid-cols",
                    &crate::i18n::t("Columns"),
                    &mut columns,
                    1.0..=100.0,
                    "{n}",
                    &numbers,
                );
                crate::panels::number(
                    ui,
                    "split-grid-row-gutter",
                    &crate::i18n::t("Row Gutter"),
                    &mut row_gutter_display,
                    0.0..=unit.from_mm(500.0),
                    unit.template(),
                    &numbers,
                );
                crate::panels::number(
                    ui,
                    "split-grid-col-gutter",
                    &crate::i18n::t("Column Gutter"),
                    &mut col_gutter_display,
                    0.0..=unit.from_mm(500.0),
                    unit.template(),
                    &numbers,
                );
                hint(
                    ui,
                    &crate::i18n::t(
                        "Replaces each selected shape's bounding box with an evenly spaced grid of cut rectangles.",
                    ),
                );
            });
        self.split_grid.rows = (rows.round() as u32).clamp(1, 100);
        self.split_grid.columns = (columns.round() as u32).clamp(1, 100);
        self.split_grid.row_gutter_mm = unit.to_mm(row_gutter_display.max(0.0));
        self.split_grid.col_gutter_mm = unit.to_mm(col_gutter_display.max(0.0));
        if shown.output.picked == Some(0) {
            self.split_grid.open = false;
            self.apply_split_into_grid();
        } else if !open || shown.output.closed.is_some() || shown.output.picked == Some(1) {
            self.split_grid.open = false;
        }
    }

    /// Execute `path.split-into-grid` using the current `split_grid` parameters.
    pub fn apply_split_into_grid(&mut self) {
        if self.selected_shapes.is_empty() {
            return;
        }
        match self
            .engine
            .run(stencilcraft_engine::Command::PathSplitIntoGrid {
                ids: self.selected_shapes.clone(),
                rows: self.split_grid.rows,
                columns: self.split_grid.columns,
                row_gutter_mm: self.split_grid.row_gutter_mm,
                col_gutter_mm: self.split_grid.col_gutter_mm,
            }) {
            Ok(stencilcraft_engine::Effect::ShapesAdded { ids }) => {
                self.set_selection(ids);
            }
            Ok(_) => {}
            Err(err) => {
                self.status = err.to_string();
            }
        }
    }

    /// Object › Create Trim Marks: add corner crop marks around the selection and select them.
    pub fn create_trim_marks(&mut self) {
        match self
            .engine
            .run(stencilcraft_engine::Command::ShapesCreateTrimMarks {
                ids: self.selected_shapes.clone(),
                length_mm: 6.0,
                offset_mm: 2.0,
            }) {
            Ok(stencilcraft_engine::Effect::ShapeAdded { id }) => {
                self.set_selection(vec![id]);
            }
            Ok(_) => {}
            Err(err) => {
                self.status = err.to_string();
            }
        }
    }

    /// Type › Smart Punctuation…: convert straight quotes, dashes and ellipses on live text.
    pub fn smart_punctuation_dialog(&mut self, ui: &mut egui::Ui) {
        use craft_ui::dialog::Dialog;
        use craft_ui::sections::{DialogRole, FooterButton};
        if !self.smart_punctuation.open {
            return;
        }
        let mut quotes = self.smart_punctuation.quotes;
        let mut dashes = self.smart_punctuation.dashes;
        let mut ellipsis = self.smart_punctuation.ellipsis;
        let can_apply = quotes || dashes || ellipsis;
        let mut open = true;
        let shown = Dialog::new(crate::i18n::t("Smart Punctuation"))
            .id_salt("smart-punctuation-dialog")
            .opened(Bind::bound(&mut open))
            .buttons([
                FooterButton::new(crate::i18n::t("Apply"), DialogRole::Accept).enabled(can_apply),
                FooterButton::new(crate::i18n::t("Cancel"), DialogRole::Cancel),
            ])
            .show(ui, |ui, _| {
                let _ = Checkbox::new(Bind::bound(&mut quotes))
                    .label(crate::i18n::t("Smart quotes (“ ” ‘ ’)"))
                    .show(ui);
                let _ = Checkbox::new(Bind::bound(&mut dashes))
                    .label(crate::i18n::t("En and em dashes (– —)"))
                    .show(ui);
                let _ = Checkbox::new(Bind::bound(&mut ellipsis))
                    .label(crate::i18n::t("Ellipses (…)"))
                    .show(ui);
                let scope = if self.selected_text_ids().next().is_some() {
                    "Applies to the selected live text objects."
                } else {
                    "Applies to all unlocked live text objects in the document."
                };
                hint(ui, &crate::i18n::t(scope));
            });
        self.smart_punctuation.quotes = quotes;
        self.smart_punctuation.dashes = dashes;
        self.smart_punctuation.ellipsis = ellipsis;
        if shown.output.picked == Some(0) {
            self.smart_punctuation.open = false;
            self.apply_smart_punctuation();
        } else if !open || shown.output.closed.is_some() || shown.output.picked == Some(1) {
            self.smart_punctuation.open = false;
        }
    }

    /// Execute `text.smart-punctuation` on selected live text (or all unlocked live text when none is selected).
    pub fn apply_smart_punctuation(&mut self) {
        let ids: Vec<u64> = self.selected_text_ids().collect();
        match self
            .engine
            .run(stencilcraft_engine::Command::TextSmartPunctuation(
                stencilcraft_engine::text::TextSmartPunctuation {
                    ids,
                    quotes: self.smart_punctuation.quotes,
                    dashes: self.smart_punctuation.dashes,
                    ellipsis: self.smart_punctuation.ellipsis,
                },
            )) {
            Ok(stencilcraft_engine::Effect::ShapesEdited { ids }) => {
                self.status = if ids.is_empty() {
                    crate::i18n::t("No straight punctuation found.")
                } else {
                    crate::i18n::fill(
                        "Updated punctuation in {count} text object(s).",
                        &[("count", &ids.len().to_string())],
                    )
                };
            }
            Ok(_) => {}
            Err(err) => {
                self.status = err.to_string();
            }
        }
    }

    /// File › Export › Tiled SVG Sheets…: configure sheet size, overlap, marks and tile area.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn tiled_export_dialog(&mut self, ui: &mut egui::Ui) {
        use craft_ui::dialog::Dialog;
        use craft_ui::sections::{DialogRole, FooterButton};
        use stencilcraft_tiling::TileScope;
        if !self.tiled_export.open {
            return;
        }
        let numbers = self.locale_numbers.clone();
        let unit = self.prefs.length_unit;
        let mut sheet_w_display = unit.from_mm(self.tiled_export.sheet_w_mm);
        let mut sheet_h_display = unit.from_mm(self.tiled_export.sheet_h_mm);
        let mut overlap_display = unit.from_mm(self.tiled_export.overlap_mm);
        let mut marks = self.tiled_export.marks;
        let mut scope = self.tiled_export.scope;
        let max_sheet = unit.from_mm(5000.0);
        let min_sheet = unit.from_mm(20.0);
        let max_overlap = unit.from_mm(
            (self
                .tiled_export
                .sheet_w_mm
                .min(self.tiled_export.sheet_h_mm)
                - 1.0)
                .max(0.0),
        );
        let mut open = true;
        let shown = Dialog::new(crate::i18n::t("Export Tiled SVG Sheets"))
            .id_salt("export-tiled-svg-dialog")
            .opened(Bind::bound(&mut open))
            .buttons([
                FooterButton::new(crate::i18n::t("Export…"), DialogRole::Accept)
                    .enabled(self.engine.doc.shape_count() > 0),
                FooterButton::new(crate::i18n::t("Cancel"), DialogRole::Cancel),
            ])
            .show(ui, |ui, _| {
                Row::new().wrap(true).show(ui, |ui, _| {
                    for (label, w, h) in [
                        ("300 × 300 mm", 300.0, 300.0),
                        ("A4", 210.0, 297.0),
                        ("Letter", 215.9, 279.4),
                        ("12 × 12 in", 304.8, 304.8),
                    ] {
                        if button(ui, label, true) {
                            sheet_w_display = unit.from_mm(w);
                            sheet_h_display = unit.from_mm(h);
                        }
                    }
                });
                crate::panels::number(
                    ui,
                    "tiled-sheet-width",
                    &crate::i18n::t("Sheet Width"),
                    &mut sheet_w_display,
                    min_sheet..=max_sheet,
                    unit.template(),
                    &numbers,
                );
                crate::panels::number(
                    ui,
                    "tiled-sheet-height",
                    &crate::i18n::t("Sheet Height"),
                    &mut sheet_h_display,
                    min_sheet..=max_sheet,
                    unit.template(),
                    &numbers,
                );
                crate::panels::number(
                    ui,
                    "tiled-sheet-overlap",
                    &crate::i18n::t("Overlap"),
                    &mut overlap_display,
                    0.0..=max_overlap,
                    unit.template(),
                    &numbers,
                );
                let _ = Segmented::new(
                    crate::i18n::t("Tile Area"),
                    Bind::bound(&mut scope),
                    &[
                        Entry::new(TileScope::Page, crate::i18n::t("Page")),
                        Entry::new(TileScope::Artwork, crate::i18n::t("Artwork")),
                    ],
                )
                .id_salt("tiled-sheet-scope")
                .show(ui);
                let _ = Checkbox::new(Bind::bound(&mut marks))
                    .label(crate::i18n::t("Include registration marks"))
                    .show(ui);
                if scope == TileScope::Page {
                    let past = stencilcraft_tiling::shapes_past_board(&self.engine.doc);
                    if past > 0 {
                        hint(
                            ui,
                            &crate::i18n::fill(
                                "{count} shape(s) extend past the page. Switch Tile Area to Artwork to include them.",
                                &[("count", &past.to_string())],
                            ),
                        );
                    }
                }
            });
        let sheet_w_mm = unit.to_mm(sheet_w_display).clamp(20.0, 5000.0);
        let sheet_h_mm = unit.to_mm(sheet_h_display).clamp(20.0, 5000.0);
        let max_ov = (sheet_w_mm.min(sheet_h_mm) - 1.0).max(0.0);
        self.tiled_export.sheet_w_mm = sheet_w_mm;
        self.tiled_export.sheet_h_mm = sheet_h_mm;
        self.tiled_export.overlap_mm = unit.to_mm(overlap_display).clamp(0.0, max_ov);
        self.tiled_export.marks = marks;
        self.tiled_export.scope = scope;
        if shown.output.picked == Some(0) {
            self.tiled_export.open = false;
            if let Some(dir) = self.picker.folder() {
                self.export_tiled_svg_to_dir(&dir);
            }
        } else if !open || shown.output.closed.is_some() || shown.output.picked == Some(1) {
            self.tiled_export.open = false;
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn export_tiled_svg_to_dir(&mut self, dir: &std::path::Path) {
        let options = stencilcraft_tiling::SheetOptions {
            sheet_w: self.tiled_export.sheet_w_mm,
            sheet_h: self.tiled_export.sheet_h_mm,
            overlap_mm: self.tiled_export.overlap_mm,
            marks: self.tiled_export.marks,
            scope: self.tiled_export.scope,
        };
        let tiled = stencilcraft_kerf::apply_for_export(&self.engine.doc, &Default::default())
            .map_err(|e| e.to_string())
            .and_then(|working| {
                let past = if options.scope == stencilcraft_tiling::TileScope::Page {
                    stencilcraft_tiling::shapes_past_board(&working)
                } else {
                    0
                };
                stencilcraft_tiling::tile_document_with(&working, &options)
                    .map(|sheets| (sheets, past))
                    .map_err(|e| e.to_string())
            });
        match tiled {
            Ok((sheets, past)) => {
                let mut saved = 0usize;
                let mut failed = 0usize;
                let mut first_error: Option<String> = None;
                for (i, sheet_doc) in sheets.iter().enumerate() {
                    let out_file = dir.join(format!("sheet_{:02}.svg", i + 1));
                    let write_res = stencilcraft_import::write_document(sheet_doc, "svg", 300.0)
                        .map_err(|e| e.to_string())
                        .and_then(|svg| {
                            std::fs::write(&out_file, svg)
                                .map_err(|e| format!("{}: {e}", out_file.display()))
                        });
                    match write_res {
                        Ok(()) => saved += 1,
                        Err(err) => {
                            failed += 1;
                            if first_error.is_none() {
                                first_error = Some(err);
                            }
                        }
                    }
                }
                let preview_path = dir.join("preview.svg");
                let preview = stencilcraft_svg::export_tile_preview(
                    &sheets,
                    &stencilcraft_svg::TilePreviewOptions::default(),
                )
                .and_then(|svg| {
                    std::fs::write(&preview_path, svg).map_err(|e| {
                        stencilcraft_svg::SvgError::Write(format!(
                            "{}: {e}",
                            preview_path.display()
                        ))
                    })
                });
                self.status = match (failed, first_error, preview) {
                    (0, _, Ok(())) => format!(
                        "exported {saved} tiled sheets and preview.svg to {}",
                        dir.display()
                    ),
                    (0, _, Err(e)) => format!(
                        "exported {saved} tiled sheets to {} (preview failed: {e})",
                        dir.display()
                    ),
                    (n, err, Ok(())) => format!(
                        "exported {saved} tiled sheets ({n} failed: {}) and preview.svg to {}",
                        err.as_deref().unwrap_or("write error"),
                        dir.display()
                    ),
                    (n, err, Err(e)) => format!(
                        "exported {saved} tiled sheets ({n} failed: {}) to {} (preview failed: {e})",
                        err.as_deref().unwrap_or("write error"),
                        dir.display()
                    ),
                };
                if let Some(warning) = crate::tiling_past_page_warning(past) {
                    self.status = format!("{}. {warning}", self.status);
                }
            }
            Err(e) => self.status = format!("tiling error: {e}"),
        }
    }

    /// Select › Update Selection: replace the active saved selection's shapes with the current selection.
    pub fn update_active_saved_selection(&mut self) {
        if self.selected_shapes.is_empty() {
            return;
        }
        let Some(index) = self.active_saved_selection else {
            return;
        };
        let Some(saved) = self.saved_selections.get_mut(index) else {
            self.active_saved_selection = None;
            return;
        };
        saved.ids = self.selected_shapes.clone();
        let name = saved.name.clone();
        let count = saved.ids.len();
        self.status = crate::i18n::fill(
            "Updated selection “{name}” ({count})",
            &[("name", &name), ("count", &count.to_string())],
        );
    }

    pub fn selections_panel(&mut self, ui: &mut egui::Ui) {
        let any = !self.selected_shapes.is_empty();
        let mut name = self.selection_name_draft.clone();
        let mut save = false;
        let mut pick = None;
        let mut update = None;
        let mut remove = None;
        let saved = self.saved_selections.clone();
        let _ = Panel::new("Selections")
            .id_salt("stencilcraft-selections-panel")
            .show(ui, |ui, _| {
                let _ = TextField::new("Selection name", Bind::bound(&mut name))
                    .id_salt("selection-name")
                    .show(ui);
                // A saved selection's name is at most 80 characters.
                if name.chars().count() > 80 {
                    name = name.chars().take(80).collect();
                }
                save = button(ui, "Save Current Selection", any && !name.trim().is_empty());
                for (i, s) in saved.iter().enumerate() {
                    Row::new().show(ui, |ui, _| {
                        let _ = Text::new(format!("{} ({})", s.name, s.ids.len())).show(ui);
                        if button(ui, "Select", true) {
                            pick = Some(i);
                        }
                        if button(ui, "Update", any) {
                            update = Some(i);
                        }
                        if button(ui, "Delete", true) {
                            remove = Some(i);
                        }
                    });
                }
                if saved.is_empty() {
                    hint(ui, "Save a selection to pick the same shapes again later.");
                }
            });
        self.selection_name_draft = name.clone();
        if save {
            let name = name.trim().to_string();
            if let Some(existing) = self
                .saved_selections
                .iter_mut()
                .position(|s| s.name == name)
            {
                self.saved_selections[existing].ids = self.selected_shapes.clone();
                self.active_saved_selection = Some(existing);
            } else {
                self.saved_selections.push(SavedSelection {
                    name,
                    ids: self.selected_shapes.clone(),
                });
                self.active_saved_selection = Some(self.saved_selections.len() - 1);
            }
        }
        if let Some(i) = pick
            && let Some(s) = self.saved_selections.get(i)
        {
            let ids = s.ids.clone();
            self.active_saved_selection = Some(i);
            self.set_selection(ids);
        }
        if let Some(i) = update
            && i < self.saved_selections.len()
        {
            self.active_saved_selection = Some(i);
            self.update_active_saved_selection();
        }
        if let Some(i) = remove
            && i < self.saved_selections.len()
        {
            self.saved_selections.remove(i);
            self.active_saved_selection = match self.active_saved_selection {
                Some(active) if active == i => None,
                Some(active) if active > i => Some(active - 1),
                other => other,
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stencilcraft_engine::Command;

    #[test]
    fn a_failed_import_dialog_names_the_reason_and_closes() {
        use crate::ui_e2e::settle;
        use egui_kittest::Harness;
        use egui_kittest::kittest::Queryable as _;

        let mut app = StencilApp::new(None);
        app.import_error = Some(
            "/tmp/oversize.png: image: limit exceeded: 20000000 pixels exceed max 16000000"
                .to_string(),
        );
        let mut h = Harness::builder()
            .with_step_dt(0.05)
            .with_max_steps(crate::ui_e2e::MAX_SETTLE_STEPS)
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx).expect("install runtime");
            })
            .build_ui_state(|ui, app: &mut StencilApp| app.import_error_dialog(ui), app);
        settle(&mut h);
        let dialog = h.get_by_role_and_label(egui::accesskit::Role::Dialog, "Image import failed");
        assert!(dialog.rect().width() > 0.0);
        let close = dialog
            .get_all_by_label("Close")
            .last()
            .expect("Close button");
        close.click();
        settle(&mut h);
        assert!(h.state().import_error.is_none(), "the dialog closes");
    }

    #[test]
    fn history_titles_and_going_back() {
        assert_eq!(history_title("shape.add-rect"), "Add rect");
        assert_eq!(history_title("shapes.affine"), "Transform");
        assert_eq!(history_title(""), "Edit");
        assert_eq!(history_title("kerf.set"), "Set kerf");
        assert_eq!(history_title("document.new"), "New document");
        let mut app = StencilApp::new(None);
        for x in [0.0, 10.0, 20.0] {
            app.run_command(Command::ShapeAddRect {
                x,
                y: 0.0,
                width: 5.0,
                height: 5.0,
            });
        }
        app.history_go_to(1);
        assert_eq!(app.engine.doc.shapes().count(), 1);
        assert_eq!(app.engine.redo_labels().len(), 2);
        app.history_go_to(3);
        assert_eq!(app.engine.doc.shapes().count(), 3);
        app.history_go_to(0);
        assert_eq!(app.engine.doc.shapes().count(), 0);
    }

    #[test]
    fn file_info_dialog_shows_document_summary_and_closes() {
        use crate::ui_e2e::settle;
        use egui_kittest::Harness;
        use egui_kittest::kittest::Queryable as _;

        let mut app = StencilApp::new(None);
        app.doc_title = "Badge".to_string();
        app.run_command(Command::ShapeAddRect {
            x: 10.0,
            y: 10.0,
            width: 40.0,
            height: 20.0,
        });
        app.handle_menu_action(TopMenuAction::FileInfo);
        assert!(app.file_info_open);
        assert!(app.modal_open());

        let mut h = Harness::builder()
            .with_step_dt(0.05)
            .with_max_steps(crate::ui_e2e::MAX_SETTLE_STEPS)
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx).expect("install runtime");
            })
            .build_ui_state(|ui, app: &mut StencilApp| app.file_info_dialog(ui), app);
        settle(&mut h);
        let dialog = h.get_by_role_and_label(egui::accesskit::Role::Dialog, "File Info");
        assert!(dialog.rect().width() > 0.0);
        let close = dialog
            .get_all_by_label("Close")
            .last()
            .expect("Close button");
        close.click();
        settle(&mut h);
        assert!(!h.state().file_info_open);
    }

    #[test]
    fn keyboard_shortcuts_dialog_lists_live_menu_chords_and_closes() {
        use crate::ui_e2e::settle;
        use egui_kittest::Harness;
        use egui_kittest::kittest::Queryable as _;

        let mut app = StencilApp::new(None);
        let shortcuts = crate::menus::collect_shortcuts(&app, craft_keymap::Platform::Mac);
        assert!(
            shortcuts.iter().any(|(path, _)| path.ends_with("Undo")),
            "live menu shortcuts include Undo"
        );
        app.handle_menu_action(TopMenuAction::KeyboardShortcuts);
        assert!(app.keyboard_shortcuts_open);
        assert!(app.modal_open());

        let mut h = Harness::builder()
            .with_step_dt(0.05)
            .with_max_steps(crate::ui_e2e::MAX_SETTLE_STEPS)
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx).expect("install runtime");
            })
            .build_ui_state(
                |ui, app: &mut StencilApp| app.keyboard_shortcuts_dialog(ui),
                app,
            );
        settle(&mut h);
        let dialog = h.get_by_role_and_label(egui::accesskit::Role::Dialog, "Keyboard Shortcuts");
        assert!(dialog.rect().width() > 0.0);
        let close = dialog
            .get_all_by_label("Close")
            .last()
            .expect("Close button");
        close.click();
        settle(&mut h);
        assert!(!h.state().keyboard_shortcuts_open);
    }

    #[test]
    fn trim_marks_and_split_grid_dialog_execute_engine_commands() {
        use crate::ui_e2e::settle;
        use egui_kittest::Harness;
        use egui_kittest::kittest::Queryable as _;

        let mut app = StencilApp::new(None);
        app.run_command(Command::ShapeAddRect {
            x: 10.0,
            y: 10.0,
            width: 40.0,
            height: 20.0,
        });
        let id = app.engine.doc.shapes().next().expect("rect").id;
        app.set_selection(vec![id]);
        app.handle_menu_action(TopMenuAction::CreateTrimMarks);
        assert_eq!(app.engine.doc.shapes().count(), 2);
        assert_ne!(app.selected_shapes, vec![id]);

        app.set_selection(vec![id]);
        app.handle_menu_action(TopMenuAction::OpenSplitIntoGrid);
        assert!(app.split_grid.open);
        assert!(app.modal_open());

        let mut h = Harness::builder()
            .with_step_dt(0.05)
            .with_max_steps(crate::ui_e2e::MAX_SETTLE_STEPS)
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx).expect("install runtime");
            })
            .build_ui_state(|ui, app: &mut StencilApp| app.split_grid_dialog(ui), app);
        settle(&mut h);
        let dialog = h.get_by_role_and_label(egui::accesskit::Role::Dialog, "Split Into Grid");
        assert!(dialog.rect().width() > 0.0);
        let apply = dialog
            .get_all_by_label("Apply")
            .last()
            .expect("Apply button");
        apply.click();
        settle(&mut h);
        assert!(!h.state().split_grid.open);
        // 1 trim-marks shape + 4 grid cells = 5 shapes, with the 4 grid cells selected.
        assert_eq!(h.state().engine.doc.shapes().count(), 5);
        assert_eq!(h.state().selected_shapes.len(), 4);
    }

    #[test]
    fn smart_punctuation_dialog_applies_typographic_punctuation() {
        use crate::ui_e2e::settle;
        use egui_kittest::Harness;
        use egui_kittest::kittest::Queryable as _;
        use stencilcraft_engine::text::{SINGLE_LINE_FAMILY, TextAdd};
        use stencilcraft_geom::Point;

        let mut app = StencilApp::new(None);
        let mut spec =
            app.new_text_spec(r#""Hello" -- world..."#.to_string(), Point::new(10.0, 10.0));
        spec.font.family = SINGLE_LINE_FAMILY.to_string();
        spec.font.file = None;
        app.run_command(Command::TextAdd(TextAdd { spec, style: None }));
        let id = app.engine.doc.shapes().next().expect("text").id;
        app.set_selection(vec![id]);

        app.handle_menu_action(TopMenuAction::OpenSmartPunctuation);
        assert!(app.smart_punctuation.open);
        assert!(app.modal_open());

        let mut h = Harness::builder()
            .with_step_dt(0.05)
            .with_max_steps(crate::ui_e2e::MAX_SETTLE_STEPS)
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx).expect("install runtime");
            })
            .build_ui_state(
                |ui, app: &mut StencilApp| app.smart_punctuation_dialog(ui),
                app,
            );
        settle(&mut h);
        let dialog = h.get_by_role_and_label(egui::accesskit::Role::Dialog, "Smart Punctuation");
        assert!(dialog.rect().width() > 0.0);
        let apply = dialog
            .get_all_by_label("Apply")
            .last()
            .expect("Apply button");
        apply.click();
        settle(&mut h);
        assert!(!h.state().smart_punctuation.open);
        assert_eq!(
            h.state().text_spec_of(id).expect("text").text,
            "\u{201C}Hello\u{201D} \u{2013} world\u{2026}"
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn tiled_export_dialog_and_artwork_scope_write_sheets() {
        use crate::ui_e2e::settle;
        use egui_kittest::Harness;
        use egui_kittest::kittest::Queryable as _;

        let mut app = StencilApp::new(None);
        app.run_command(Command::ShapeAddRect {
            x: -20.0,
            y: 10.0,
            width: 400.0,
            height: 80.0,
        });
        app.handle_menu_action(TopMenuAction::ExportTiledSvg);
        assert!(app.tiled_export.open);
        assert!(app.modal_open());

        let mut h = Harness::builder()
            .with_step_dt(0.05)
            .with_max_steps(crate::ui_e2e::MAX_SETTLE_STEPS)
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx).expect("install runtime");
            })
            .build_ui_state(|ui, app: &mut StencilApp| app.tiled_export_dialog(ui), app);
        settle(&mut h);
        let dialog =
            h.get_by_role_and_label(egui::accesskit::Role::Dialog, "Export Tiled SVG Sheets");
        assert!(dialog.rect().width() > 0.0);
        let cancel = dialog
            .get_all_by_label("Cancel")
            .last()
            .expect("Cancel button");
        cancel.click();
        settle(&mut h);
        assert!(!h.state().tiled_export.open);

        let dir = std::env::temp_dir().join(format!("sc-tiled-dialog-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let app = h.state_mut();
        app.tiled_export.sheet_w_mm = 210.0;
        app.tiled_export.sheet_h_mm = 297.0;
        app.tiled_export.overlap_mm = 10.0;
        app.tiled_export.scope = stencilcraft_tiling::TileScope::Artwork;
        app.export_tiled_svg_to_dir(&dir);
        assert!(dir.join("sheet_01.svg").exists());
        assert!(dir.join("sheet_02.svg").exists());
        assert!(dir.join("preview.svg").exists());
        assert!(!app.status.contains("extend past"), "{}", app.status);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn update_selection_replaces_active_saved_selection_ids() {
        let mut app = StencilApp::new(None);
        app.run_command(Command::ShapeAddRect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        });
        app.run_command(Command::ShapeAddRect {
            x: 20.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        });
        let ids: Vec<u64> = app.engine.doc.shapes().map(|s| s.id).collect();
        app.saved_selections.push(SavedSelection {
            name: "Stars".to_string(),
            ids: vec![ids[0]],
        });
        app.active_saved_selection = Some(0);
        app.set_selection(ids.clone());
        app.handle_menu_action(TopMenuAction::UpdateSelection);
        assert_eq!(app.saved_selections[0].ids, ids);

        app.handle_menu_action(TopMenuAction::SetScreenMode(true));
        assert!(app.fullscreen);
        assert_eq!(app.pending_fullscreen, Some(true));
        app.handle_menu_action(TopMenuAction::SetScreenMode(false));
        assert!(!app.fullscreen);
        assert_eq!(app.pending_fullscreen, Some(false));

        assert!(!app.presentation_mode);
        app.handle_menu_action(TopMenuAction::TogglePresentationMode);
        assert!(app.presentation_mode);
        app.handle_menu_action(TopMenuAction::TogglePresentationMode);
        assert!(!app.presentation_mode);
    }
}

#[cfg(test)]
mod starter_tests {
    use crate::{StencilApp, TopMenuAction, WorkspacePanel};

    #[test]
    fn starter_mode_shows_the_everyday_panels() {
        let mut app = StencilApp::new(None);
        app.prefs.starter_mode = false;
        app.handle_menu_action(TopMenuAction::ToggleStarterMode);
        assert!(app.prefs.starter_mode);
        assert!(app.workspace.layout().contains(&WorkspacePanel::TextStyle));
        assert!(!app.workspace.layout().contains(&WorkspacePanel::Glyphs));
        app.handle_menu_action(TopMenuAction::ToggleStarterMode);
        assert_eq!(app.workspace, crate::default_workspace());
    }
}
