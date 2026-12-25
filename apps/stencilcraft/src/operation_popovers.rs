use crate::rows::TagTarget;
use crate::{StencilApp, live_number, operations, panels};
use craft_behavior::Selection;
use craft_theme::{ControlSize, Srgba};
use craft_ui::buttons::Button;
use craft_ui::choice::Checkbox;
use craft_ui::contract::{Bind, Entry, Props as _, Show as _, ShowContainer as _, Trigger};
use craft_ui::display::{Shade, Text};
use craft_ui::layout_components::Row;
use craft_ui::menu::{Menu, MenuItem};
use craft_ui::pickers::Select;
use craft_ui::text::{DetailText, NumberField, TextField};
use eframe::egui;
use stencilcraft_engine::Command;
use stencilcraft_engine::document::DocumentCommand;

/// The 40 palette colours offered by the operation colour popup.
const OPERATION_PALETTE: [&str; 40] = [
    "#000000", "#ffffff", "#7f7f7f", "#c0c0c0", "#ff0000", "#ff8000", "#ffff00", "#80ff00",
    "#00ff00", "#00ff80", "#00ffff", "#0080ff", "#0000ff", "#8000ff", "#ff00ff", "#ff0080",
    "#800000", "#804000", "#808000", "#408000", "#008000", "#008040", "#008080", "#004080",
    "#000080", "#400080", "#800080", "#800040", "#ffcccc", "#ffd9b3", "#ffffcc", "#e6ffcc",
    "#ccffcc", "#ccffe6", "#ccffff", "#cce6ff", "#ccccff", "#e6ccff", "#ffccff", "#ffcce6",
];

/// `#rrggbb` of a colour, as the document stores it.
fn hex_of(color: egui::Color32) -> String {
    stencilcraft_doc::canvas::format_hex_color([color.r(), color.g(), color.b()])
}

/// The body both colour popups share: just the 40-colour palette, then `Clear colour`
/// (operations only) and `Close`. Free-form colour editing (HSB, hex) is not offered
/// here. Returns `(clear, close)`.
pub(crate) fn colour_picker_body(
    ui: &mut egui::Ui,
    title: &str,
    value: &mut egui::Color32,
    dirty: &mut bool,
    clearable: bool,
) -> (bool, bool) {
    let _ = Text::new(title.to_owned()).show(ui);
    let cells: Vec<(craft_ui::runtime::env::Label, Srgba)> = OPERATION_PALETTE
        .iter()
        .enumerate()
        .map(|(index, code)| {
            let color =
                stencilcraft_ui_egui::parse_hex_colour(code).unwrap_or(egui::Color32::WHITE);
            (
                craft_ui::runtime::env::Label::from(format!("Palette colour {}", index + 1)),
                Srgba::from(color),
            )
        })
        .collect();
    let current = OPERATION_PALETTE
        .iter()
        .position(|code| stencilcraft_ui_egui::parse_hex_colour(code) == Some(*value));
    let mut selection = current.map_or_else(Selection::default, |i| {
        Selection::new(vec![i], Some(i), Some(i))
    });
    let table = craft_ui::choice::SwatchTable::new("Palette", &cells)
        .tips(true)
        .per_row(8)
        .wells(true)
        .activate(craft_ui::contract::ActivateOn::Click)
        .selection(Bind::bound(&mut selection))
        .show_all(ui);
    if let Some(index) = table.selected
        && let Some(code) = OPERATION_PALETTE.get(index)
        && let Some(color) = stencilcraft_ui_egui::parse_hex_colour(code)
    {
        *value = color;
        *dirty = true;
    }

    let mut clear = false;
    Row::new().show(ui, |ui, _| {
        if clearable
            && Button::new("Clear colour")
                .size(ControlSize::Sm)
                .show(ui)
                .clicked()
        {
            clear = true;
        }
    });
    let close = Button::new("Close")
        .size(ControlSize::Sm)
        .show(ui)
        .clicked();
    (clear, close)
}

/// Record an explicit Engrave strategy and seed its settings block, so a Fill or Raster
/// choice exports sweep or raster output instead of the legacy trace fallback.
fn choose_strategy(
    settings: &mut stencilcraft_doc::OperationSettings,
    strategy: stencilcraft_doc::Strategy,
) {
    settings.strategy = Some(strategy);
    if strategy == stencilcraft_doc::Strategy::Raster && settings.raster.is_none() {
        settings.raster = Some(Default::default());
    }
    if strategy == stencilcraft_doc::Strategy::Fill && settings.fill.is_none() {
        settings.fill = Some(Default::default());
    }
}

/// Switching an operation's Kind to Engrave in the popover is an explicit choice of the
/// strategy it then shows, so seed that strategy's settings: otherwise a dropdown that
/// reads "Fill" would still trace the outline until a Fill field was edited.
fn choose_kind(
    settings: &mut stencilcraft_doc::OperationSettings,
    from: stencilcraft_doc::OperationKind,
    to: stencilcraft_doc::OperationKind,
) {
    if from != to && to == stencilcraft_doc::OperationKind::Engrave {
        // Engrave opens on Fill; the strategy of the kind it came from is not one it accepts.
        choose_strategy(settings, stencilcraft_doc::Strategy::Fill);
    }
}

impl StencilApp {
    /// The operation-tag overflow menu on a geometry row: remove membership,
    /// toggle visibility, select members (D-09).
    pub(crate) fn tag_overflow_popup(&mut self, ui: &mut egui::Ui) {
        use stencilcraft_ui_egui::layers;
        let Some((shape, target, anchor)) = self.tag_popup.clone() else {
            return;
        };
        let mut open = self.tag_popup_open;
        #[derive(Clone, Copy, PartialEq)]
        enum TagAction {
            Remove(u64),
            ToggleVisible(u64),
            SelectMembers(u64),
        }
        let actions_for = |op: &stencilcraft_doc::Operation| -> Vec<(String, TagAction)> {
            let name = &op.name;
            vec![
                (
                    format!("Remove #{shape} from {name}"),
                    TagAction::Remove(op.id),
                ),
                (
                    format!("{} {name}", if op.visible { "Hide" } else { "Show" }),
                    TagAction::ToggleVisible(op.id),
                ),
                (
                    format!("Select members of {name}"),
                    TagAction::SelectMembers(op.id),
                ),
            ]
        };
        let doc = &self.engine.doc;
        let tags = layers::operation_tags(doc, shape);
        // A pill opens its own operation's actions; the overflow button lists one
        // submenu per operation after the first three.
        let groups: Vec<(String, Vec<(String, TagAction)>)> = match target {
            TagTarget::Operation(op_id) => doc
                .operations
                .iter()
                .find(|op| op.id == op_id)
                .map(|op| vec![(op.name.clone(), actions_for(op))])
                .unwrap_or_default(),
            TagTarget::Overflow => tags
                .iter()
                .filter_map(|i| doc.operations.get(*i))
                .skip(3)
                .map(|op| (op.name.clone(), actions_for(op)))
                .collect(),
        };
        let mut chosen = None;
        let _ = Menu::new("Operation tags")
            .opened_by(&anchor, Trigger::Press)
            .open(Bind::bound(&mut open))
            .show(ui, |ui, _| {
                for (name, entries) in &groups {
                    if target == TagTarget::Overflow {
                        let _ = Menu::submenu_row(ui, name.clone(), |ui, _| {
                            for (label, action) in entries {
                                if MenuItem::new(label.clone()).show(ui).ran {
                                    chosen = Some(*action);
                                }
                            }
                        });
                    } else {
                        for (label, action) in entries {
                            if MenuItem::new(label.clone()).show(ui).ran {
                                chosen = Some(*action);
                            }
                        }
                    }
                }
            });
        if let Some(action) = chosen {
            match action {
                TagAction::Remove(op_id) => {
                    self.run_command(Command::Document(DocumentCommand::OperationRemoveMembers {
                        id: op_id,
                        ids: vec![shape],
                    }));
                }
                TagAction::ToggleVisible(op_id) => {
                    let visible = self
                        .engine
                        .doc
                        .operations
                        .iter()
                        .find(|op| op.id == op_id)
                        .is_some_and(|op| !op.visible);
                    self.run_command(Command::Document(DocumentCommand::OperationSetVisible {
                        id: op_id,
                        visible,
                    }));
                }
                TagAction::SelectMembers(op_id) => {
                    self.select_operation_members(op_id);
                }
            }
            self.tag_popup = None;
        } else if open {
            self.tag_popup = Some((shape, target, anchor));
        } else {
            self.tag_popup = None;
        }
    }

    /// The rename popover: one text field. Enter or `Rename` commits; an empty
    /// name is rejected and the popover stays open.
    pub(crate) fn operation_rename_popup(&mut self, ui: &mut egui::Ui) {
        let Some((id, anchor)) = self.op_rename.clone() else {
            return;
        };
        if !self.engine.doc.operations.iter().any(|op| op.id == id) {
            self.op_rename = None;
            return;
        }
        let mut open = self.op_rename_open;
        let mut text = std::mem::take(&mut self.op_rename_text);
        let mut commit = false;
        let mut cancel = false;
        let _ = craft_ui::popover::Popover::new("Rename operation", Bind::bound(&mut open))
            .opened_by(&anchor)
            .show(ui, |ui, _| {
                let field = TextField::new("Operation name", Bind::bound(&mut text))
                    .id_salt("operation-rename-name")
                    .submits()
                    .show(ui);
                if field.submitted {
                    commit = true;
                }
                Row::new().show(ui, |ui, _| {
                    if Button::new("Rename")
                        .size(ControlSize::Sm)
                        .show(ui)
                        .clicked()
                    {
                        commit = true;
                    }
                    if Button::new("Cancel")
                        .size(ControlSize::Sm)
                        .show(ui)
                        .clicked()
                    {
                        cancel = true;
                    }
                });
            });
        if commit {
            let name = text.trim().to_string();
            if name.is_empty() {
                self.op_rename_text = text;
                self.op_rename = Some((id, anchor));
                return;
            }
            self.run_command(Command::Document(DocumentCommand::OperationRename {
                id,
                name,
            }));
            self.op_rename = None;
        } else if cancel || !open {
            self.op_rename = None;
        } else {
            self.op_rename_text = text;
            self.op_rename_open = open;
            self.op_rename = Some((id, anchor));
        }
    }

    pub(crate) fn operation_settings_popup(&mut self, ui: &mut egui::Ui) {
        let Some((id, anchor)) = self.op_settings.clone() else {
            return;
        };
        let Some(op) = self
            .engine
            .doc
            .operations
            .iter()
            .find(|op| op.id == id)
            .cloned()
        else {
            self.op_settings = None;
            return;
        };
        let mut open = self.op_settings_open;

        if self
            .op_settings_engine
            .is_some_and(|engine| engine != self.engine.instance_id())
        {
            // A draft from the previous document must not touch a same-numbered operation.
            self.op_settings = None;
            self.op_settings_open = false;
            self.op_settings_engine = None;
            return;
        }

        let mut close = false;
        let mut kind = op.kind;
        let mut settings = op.settings.clone();
        let kind_entries: Vec<Entry<stencilcraft_doc::OperationKind>> =
            operations::OperationPreset::ALL
                .iter()
                .map(|preset| Entry::new(preset.kind(), preset.label()))
                .collect();
        let mut strategy = op.effective_strategy();
        let focus_unsupported = crate::machine_catalog::focus_unsupported(self.send.model);
        let _ = craft_ui::popover::Popover::new("Operation settings", Bind::bound(&mut open))
            .opened_by(&anchor)
            .show(ui, |ui, _| {
                let kind_before = kind;
                let _ = Select::new("Kind", Bind::bound(&mut kind), &kind_entries).show(ui);
                choose_kind(&mut settings, kind_before, kind);
                if kind == stencilcraft_doc::OperationKind::Engrave {
                    let entries = [
                        Entry::new(stencilcraft_doc::Strategy::Fill, "Fill"),
                        Entry::new(stencilcraft_doc::Strategy::Raster, "Raster"),
                    ];
                    let before = strategy;
                    let _ = Select::new("Strategy", Bind::bound(&mut strategy), &entries).show(ui);
                    if strategy != before {
                        choose_strategy(&mut settings, strategy);
                    }
                }
                strategy_parameters(ui, &mut settings, op.kind);
                let number = |ui: &mut egui::Ui,
                              label: &str,
                              value: &mut f64,
                              range: std::ops::RangeInclusive<f64>,
                              unit: &str,
                              enabled: bool|
                 -> bool {
                    let _ = Text::new(label.to_owned()).show(ui);
                    let (shown, range, unit, per) = panels::in_display(*value, range, unit);
                    let edit = NumberField::new(label.to_owned(), Bind::given(Some(shown)))
                        .id_salt(label.to_owned())
                        .range(range)
                        .max_decimals(3)
                        .unit(panels::unit_text(unit))
                        .enabled(enabled)
                        .show(ui);
                    if let Some(v) = crate::committed_number(&edit.events) {
                        *value = v / per;
                        true
                    } else {
                        false
                    }
                };
                Row::new().show(ui, |ui, _| {
                    number(ui, "Power", &mut settings.power, 0.0..=100.0, "{n}%", true)
                });
                let _ =
                    Text::new("For G-code, 0% power and 1 pass use the export defaults.").show(ui);
                Row::new().show(ui, |ui, _| {
                    number(
                        ui,
                        "Speed",
                        &mut settings.speed_mm_per_min,
                        0.0..=100_000.0,
                        "{n} mm/min",
                        true,
                    );
                });
                Row::new().show(ui, |ui, _| {
                    let _ = Text::new("Passes").show(ui);
                    let mut passes = settings.passes as f64;
                    let edit = NumberField::new("Passes", Bind::given(Some(passes)))
                        .range(1.0..=100.0)
                        .max_decimals(0)
                        .show(ui);
                    if let Some(v) = crate::committed_number(&edit.events) {
                        passes = v;
                        settings.passes = passes.round().max(1.0) as u32;
                    }
                });
                Row::new().show(ui, |ui, _| {
                    number(
                        ui,
                        "Focus",
                        &mut settings.focus_mm,
                        -100.0..=100.0,
                        "{n} mm",
                        focus_unsupported.is_none(),
                    );
                    if let Some(why) = &focus_unsupported {
                        let _ = DetailText::new("(i)", why.clone())
                            .shade(Shade::Muted)
                            .show(ui);
                    }
                });
                // Kerf offsets a contour; a Fill or Raster pass has none to offset.
                if !matches!(
                    strategy,
                    stencilcraft_doc::Strategy::Fill | stencilcraft_doc::Strategy::Raster
                ) {
                    Row::new().show(ui, |ui, _| {
                        number(
                            ui,
                            "Kerf",
                            &mut settings.kerf_mm,
                            0.0..=10.0,
                            "{n} mm",
                            true,
                        )
                    });
                }
                if Button::new("Close")
                    .size(ControlSize::Sm)
                    .show(ui)
                    .clicked()
                {
                    close = true;
                }
            });

        if kind != op.kind {
            // Follows the kind with its name while the name is still the old
            // kind's default; a custom name is kept.
            self.set_operation_kind(id, kind);
        }
        if settings != op.settings {
            // All members survive a strategy change. A rejected edit is a settings
            // error, which run_command reports in the status bar.
            self.run_command(Command::Document(DocumentCommand::OperationSetSettings {
                id,
                settings,
                drop_incompatible_members: false,
            }));
        }
        if open && !close {
            self.op_settings = Some((id, anchor));
        } else {
            self.op_settings = None;
        }
    }

    /// The colour-picker popup for an operation row (UI-05); the picked colour
    /// is canonicalised and dispatched as OperationSetColor when it closes.
    pub(crate) fn operation_color_popup(&mut self, ui: &mut egui::Ui) {
        let Some((id, anchor)) = self.color_popup.clone() else {
            return;
        };
        if self
            .color_popup_engine
            .is_some_and(|engine| engine != self.engine.instance_id())
        {
            // The document the draft was opened on is gone: discard it rather than
            // recolour a same-numbered operation in the replacement document.
            self.color_popup = None;
            self.color_popup_open = false;
            self.color_popup_dirty = false;
            self.color_popup_engine = None;
            return;
        }
        let Some(name) = self
            .engine
            .doc
            .operations
            .iter()
            .find(|op| op.id == id)
            .map(|op| op.name.clone())
        else {
            self.color_popup = None;
            return;
        };
        let mut open = self.color_popup_open;
        let mut value = self.color_popup_value;
        let mut dirty = self.color_popup_dirty;
        let mut clear = false;
        let mut close = false;
        let _ = craft_ui::popover::Popover::new("Operation colour", Bind::bound(&mut open))
            .opened_by(&anchor)
            .show(ui, |ui, _| {
                (clear, close) = colour_picker_body(
                    ui,
                    &format!("Colour of {name}"),
                    &mut value,
                    &mut dirty,
                    true,
                );
            });
        self.color_popup_value = value;
        self.color_popup_dirty = dirty;
        self.color_popup_open = open;
        if clear {
            // Choosing a colour of its own ends the link, which would otherwise show the
            // profile's colour instead.
            self.detached_ops.insert(id);
            self.run_command(Command::Document(DocumentCommand::OperationSetColor {
                id,
                color: None,
            }));
            self.color_popup = None;
            self.color_popup_engine = None;
        } else if open && !close {
            self.color_popup = Some((id, anchor));
        } else {
            if self.color_popup_dirty {
                self.commit_operation_colour(id);
            }
            self.color_popup = None;
        }
    }

    /// Write the working colour into operation `id`. A colour of its own ends the link,
    /// which would otherwise show the profile's colour instead.
    pub(crate) fn commit_operation_colour(&mut self, id: u64) {
        if self
            .color_popup_engine
            .is_some_and(|engine| engine != self.engine.instance_id())
        {
            // The draft belongs to a document that is gone: discard it, never commit it
            // onto the replacement document's same-numbered operation.
            self.color_popup_dirty = false;
            self.color_popup_engine = None;
            return;
        }
        self.detached_ops.insert(id);
        let hex = hex_of(self.color_popup_value);
        self.run_command(Command::Document(DocumentCommand::OperationSetColor {
            id,
            color: Some(hex),
        }));
        self.color_popup_dirty = false;
        self.color_popup_engine = None;
    }
}

/// The strategy's own parameters for `settings`, drawn the same way in the operation popover
/// and the profile modal. Returns whether a field changed. Fill and Raster are the only
/// strategies a kind carries as an override, so the kind decides when they show.
pub(crate) fn strategy_parameters(
    ui: &mut egui::Ui,
    settings: &mut stencilcraft_doc::OperationSettings,
    kind: stencilcraft_doc::OperationKind,
) -> bool {
    let strategy = settings.strategy.unwrap_or_else(|| kind.strategy());
    let mut changed = false;
    let number = |ui: &mut egui::Ui,
                  label: &str,
                  value: &mut f64,
                  range: std::ops::RangeInclusive<f64>,
                  unit: &str|
     -> bool {
        let _ = Text::new(label.to_owned()).show(ui);
        let (shown, range, unit, per) = panels::in_display(*value, range, unit);
        let edit = NumberField::new(label.to_owned(), Bind::given(Some(shown)))
            .id_salt(label.to_owned())
            .range(range)
            .max_decimals(3)
            .unit(panels::unit_text(unit))
            .show(ui);
        if let Some(v) = live_number(&edit.events) {
            *value = v / per;
            true
        } else {
            false
        }
    };
    let mut fill = settings.fill.clone().unwrap_or_default();
    let mut fill_touched = false;
    if strategy == stencilcraft_doc::Strategy::Fill
        && kind == stencilcraft_doc::OperationKind::Engrave
    {
        fill_touched |= Row::new()
            .show(ui, |ui, _| {
                number(
                    ui,
                    "Line interval",
                    &mut fill.line_interval_mm,
                    0.01..=10.0,
                    "{n} mm",
                )
            })
            .inner
            .unwrap_or(false);
        fill_touched |= Row::new()
            .show(ui, |ui, _| {
                number(ui, "Angle", &mut fill.angle_deg, -360.0..=360.0, "{n}°")
            })
            .inner
            .unwrap_or(false);
        fill_touched |= Row::new()
            .show(ui, |ui, _| {
                number(ui, "Overscan", &mut fill.overscan_mm, 0.0..=50.0, "{n} mm")
            })
            .inner
            .unwrap_or(false);
        fill_touched |= Row::new()
            .show(ui, |ui, _| {
                number(
                    ui,
                    "Flatten tolerance",
                    &mut fill.flatten_tolerance_mm,
                    0.001..=1.0,
                    "{n} mm",
                )
            })
            .inner
            .unwrap_or(false);
        let serpentine = fill.bidirectional;
        let _ = Checkbox::new(Bind::bound(&mut fill.bidirectional))
            .label("Serpentine")
            .id_salt("fill-serpentine")
            .show(ui);
        fill_touched |= fill.bidirectional != serpentine;
        let cross = fill.cross_hatch;
        let _ = Checkbox::new(Bind::bound(&mut fill.cross_hatch))
            .label("Cross hatch")
            .id_salt("fill-cross-hatch")
            .show(ui);
        fill_touched |= fill.cross_hatch != cross;
    }
    if fill_touched {
        settings.fill = Some(fill);
        changed = true;
    }
    let mut raster = settings.raster.clone().unwrap_or_default();
    let mut raster_touched = false;
    if strategy == stencilcraft_doc::Strategy::Raster
        && kind == stencilcraft_doc::OperationKind::Engrave
    {
        raster_touched |= Row::new()
            .show(ui, |ui, _| {
                number(
                    ui,
                    "Line interval",
                    &mut raster.line_interval_mm,
                    0.01..=10.0,
                    "{n} mm",
                )
            })
            .inner
            .unwrap_or(false);
        raster_touched |= Row::new()
            .show(ui, |ui, _| {
                number(
                    ui,
                    "Overscan",
                    &mut raster.overscan_mm,
                    0.0..=50.0,
                    "{n} mm",
                )
            })
            .inner
            .unwrap_or(false);
    }
    if raster_touched {
        settings.raster = Some(raster);
        changed = true;
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::{choose_kind, choose_strategy};
    use stencilcraft_doc::{OperationKind, OperationSettings, Strategy};

    #[test]
    fn switching_to_engrave_seeds_the_strategy_it_shows() {
        let mut settings = OperationSettings::default();
        choose_kind(&mut settings, OperationKind::Cut, OperationKind::Engrave);
        assert!(settings.fill.is_some(), "a shown Fill must not trace");
    }

    #[test]
    fn keeping_the_kind_leaves_a_saved_trace_alone() {
        let mut settings = OperationSettings::default();
        choose_kind(
            &mut settings,
            OperationKind::Engrave,
            OperationKind::Engrave,
        );
        assert!(settings.fill.is_none());
    }

    #[test]
    fn choosing_fill_seeds_the_sweep_settings() {
        let mut settings = OperationSettings::default();
        assert!(settings.fill.is_none());
        choose_strategy(&mut settings, Strategy::Fill);
        assert_eq!(settings.strategy, Some(Strategy::Fill));
        assert!(settings.fill.is_some(), "Fill must not fall back to trace");
    }

    #[test]
    fn choosing_fill_keeps_the_sweep_settings_already_set() {
        let mut settings = OperationSettings::default();
        let fill = stencilcraft_doc::SweepSettings {
            angle_deg: 45.0,
            ..Default::default()
        };
        settings.fill = Some(fill);
        choose_strategy(&mut settings, Strategy::Fill);
        assert_eq!(settings.fill.map(|f| f.angle_deg), Some(45.0));
    }

    #[test]
    fn choosing_raster_seeds_the_raster_settings() {
        let mut settings = OperationSettings::default();
        choose_strategy(&mut settings, Strategy::Raster);
        assert!(settings.raster.is_some());
    }
}
