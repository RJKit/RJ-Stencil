use crate::operation_popovers::colour_picker_body;
use crate::{StencilApp, live_number, operations, panels};
use craft_ui::choice::Checkbox;
use craft_ui::contract::{Bind, Props as _, Show as _, ShowContainer as _};
use craft_ui::dialog::Dialog;
use craft_ui::display::{Divider, Shade, Text};
use craft_ui::layout_components::{Row, Stack};
use craft_ui::sections::{DialogRole, FooterButton};
use craft_ui::text::{DetailText, NumberField};
use eframe::egui;
use stencilcraft_engine::Command;
use stencilcraft_engine::document::DocumentCommand;

impl StencilApp {
    pub(crate) fn profile_link_confirm_dialog(&mut self, ui: &mut egui::Ui) {
        let Some((index, ids)) = self.pending_profile_link.clone() else {
            return;
        };
        let Some(profile) = self.prefs.profiles.get(index) else {
            self.pending_profile_link = None;
            return;
        };
        let differing = ids
            .iter()
            .filter_map(|id| self.engine.doc.operations.iter().find(|op| op.id == *id))
            .filter(|op| operations::profile_differs(op, profile))
            .count();
        let noun = if differing == 1 {
            "operation differs"
        } else {
            "operations differ"
        };
        let body = format!("{differing} {noun}. Link anyway?");
        let mut open = self.profile_link_dialog_open;
        let shown = Dialog::new(format!("Apply Profile {}", profile.name))
            .opened(Bind::bound(&mut open))
            .buttons([
                FooterButton::new("Link anyway", DialogRole::Accept),
                FooterButton::new("Cancel", DialogRole::Cancel),
            ])
            .show(ui, |ui, _| {
                Text::new(body.clone()).shade(Shade::Muted).show(ui);
            });
        self.profile_link_dialog_open = open;
        if shown.output.picked == Some(0) {
            self.pending_profile_link = None;
            self.apply_profile_to_selection(index, &ids);
        } else if shown.output.closed.is_some() {
            self.pending_profile_link = None;
        }
    }

    pub(crate) fn profile_settings_popup(&mut self, ui: &mut egui::Ui) {
        let Some((index, anchor)) = self.profile_edit.clone() else {
            return;
        };
        let Some(profile) = self.prefs.profiles.get(index).cloned() else {
            self.profile_edit = None;
            return;
        };
        let key = egui::Id::unique(("profile-settings-draft", index));
        let remembered = self.prefs.suppress_profile_apply_confirm;
        let mut draft: (stencilcraft_doc::OperationSettings, bool) = ui
            .data(|data| data.get_temp(key))
            .unwrap_or_else(|| (profile.settings.clone(), false));
        let linked = operations::linked_operation_ids(
            &profile,
            &self.engine.doc.operations,
            &self.detached_ops,
        );
        let focus_unsupported = crate::machine_catalog::focus_unsupported(self.send.model);
        let mut open = self.profile_edit_open || self.profile_edit.is_some();
        let shown = Dialog::new(format!("Profile: {}", profile.name))
            .id_salt(("profile-settings", index))
            .opened(Bind::bound(&mut open))
            .buttons([
                FooterButton::new("Apply", DialogRole::Accept),
                FooterButton::new("Cancel", DialogRole::Cancel),
            ])
            .footer(|ui, _| {
                // The question's own switch, in the same bar as Cancel and Apply.
                if !remembered {
                    let _ = Checkbox::new(Bind::bound(&mut draft.1))
                        .label("Don't ask again")
                        .id_salt("profile-dont-ask-again")
                        .show(ui);
                    ui.add_space(8.0);
                }
            })
            .show(ui, |ui, _| {
                ui.set_min_width(460.0);
                Row::new().show(ui, |ui, _| {
                    let _ = Text::new(crate::i18n::t("Runs as")).show(ui);
                    let _ = DetailText::new(
                        "(i)",
                        crate::i18n::t("The tool and strategy this profile applies to operations."),
                    )
                    .shade(Shade::Muted)
                    .show(ui);
                    let _ = Text::new(operations::profile_pair_label(&profile)).show(ui);
                });
                ui.add_space(8.0);
                let number = |ui: &mut egui::Ui,
                              label: &str,
                              help: &str,
                              value: &mut f64,
                              range: std::ops::RangeInclusive<f64>,
                              unit: &str,
                              unsupported: Option<&str>| {
                    // The tooltip leads with why the field is off, then says what it is.
                    let details = match unsupported {
                        Some(why) => format!("{why} {}", crate::i18n::t(help)),
                        None => crate::i18n::t(help),
                    };
                    Row::new().show(ui, |ui, _| {
                        Stack::new()
                            .width(craft_ui::contract::LeastWidth::SideMenu)
                            .show(ui, |ui, _| {
                                Row::new().show(ui, |ui, _| {
                                    let _ = Text::new(label.to_owned()).show(ui);
                                    let _ = DetailText::new("(i)", details.clone())
                                        .shade(Shade::Muted)
                                        .show(ui);
                                });
                            });
                        let (shown, range, unit, per) =
                            panels::in_display(*value, range.clone(), unit);
                        let edit = NumberField::new(label.to_owned(), Bind::given(Some(shown)))
                            .id_salt(("profile", label))
                            .range(range)
                            .max_decimals(3)
                            .unit(panels::unit_text(unit))
                            .enabled(unsupported.is_none())
                            .show(ui);
                        if let Some(v) = live_number(&edit.events) {
                            *value = v / per;
                        }
                    });
                };
                number(
                    ui,
                    "Power",
                    "Laser power as a percentage of the machine maximum.",
                    &mut draft.0.power,
                    0.0..=100.0,
                    "{n}%",
                    None,
                );
                number(
                    ui,
                    "Speed",
                    "Feed rate in mm/min. Lower speeds deposit more energy.",
                    &mut draft.0.speed_mm_per_min,
                    0.0..=100_000.0,
                    "{n} mm/min",
                    None,
                );
                Row::new().show(ui, |ui, _| {
                    Stack::new()
                        .width(craft_ui::contract::LeastWidth::SideMenu)
                        .show(ui, |ui, _| {
                            Row::new().show(ui, |ui, _| {
                                let _ = Text::new("Passes").show(ui);
                                let _ = DetailText::new(
                                    "(i)",
                                    crate::i18n::t("How many times the operation runs."),
                                )
                                .shade(Shade::Muted)
                                .show(ui);
                            });
                        });
                    let edit = NumberField::new("Passes", Bind::given(Some(draft.0.passes as f64)))
                        .id_salt(("profile", "Passes"))
                        .range(1.0..=100.0)
                        .max_decimals(0)
                        .show(ui);
                    if let Some(v) = live_number(&edit.events) {
                        draft.0.passes = v.round().max(1.0) as u32;
                    }
                });
                let _ = Text::new("For G-code, 0% power and 1 pass use the export defaults.")
                    .shade(Shade::Muted)
                    .show(ui);
                number(
                    ui,
                    "Focus",
                    "Focus offset in mm. Negative moves the lens closer to the work.",
                    &mut draft.0.focus_mm,
                    -100.0..=100.0,
                    "{n} mm",
                    focus_unsupported.as_deref(),
                );
                // Kerf compensates a contour; a swept area or a raster has no contour to
                // compensate.
                let swept = matches!(
                    draft.0.strategy.unwrap_or_else(|| profile.kind.strategy()),
                    stencilcraft_doc::Strategy::Fill | stencilcraft_doc::Strategy::Raster
                );
                if !swept {
                    number(
                        ui,
                        "Kerf",
                        "Material width removed by the cut, used for kerf compensation.",
                        &mut draft.0.kerf_mm,
                        0.0..=10.0,
                        "{n} mm",
                        None,
                    );
                }
                // The strategy's own parameters, exactly as the operation popover shows them:
                // strictly after the scalar fields, which share their editable names.
                ui.add_space(4.0);
                Divider::horizontal().show(ui);
                ui.add_space(4.0);
                let _ =
                    crate::operation_popovers::strategy_parameters(ui, &mut draft.0, profile.kind);
                ui.add_space(4.0);
                let linked_text = if linked.len() == 1 {
                    "Affects 1 linked operation.".to_string()
                } else {
                    format!("Affects {} linked operations.", linked.len())
                };
                let _ = Text::new(linked_text).shade(Shade::Muted).show(ui);
            });
        let apply = shown.output.picked == Some(0);
        let cancel = shown.output.picked == Some(1) || shown.output.closed.is_some() || !open;
        if apply {
            let remember = draft.1;
            self.request_profile_apply(index, draft.0.clone(), remember);
            ui.data_mut(|data| data.remove::<(stencilcraft_doc::OperationSettings, bool)>(key));
            self.profile_edit = None;
            self.profile_edit_open = false;
        } else if cancel {
            ui.data_mut(|data| data.remove::<(stencilcraft_doc::OperationSettings, bool)>(key));
            self.profile_edit = None;
            self.profile_edit_open = false;
        } else {
            ui.data_mut(|data| data.insert_temp(key, draft));
            self.profile_edit = Some((index, anchor));
        }
    }

    /// Applies a profile after its Apply button: when the Don't ask again box is unticked and
    /// the linked operations carry shapes, the change waits behind the shape-count question
    /// and this returns `false` (the confirmation dialog keeps the pending apply).
    pub(crate) fn request_profile_apply(
        &mut self,
        index: usize,
        settings: stencilcraft_doc::OperationSettings,
        remember: bool,
    ) -> bool {
        let Some(profile) = self.prefs.profiles.get(index).cloned() else {
            return false;
        };
        if remember {
            self.prefs.suppress_profile_apply_confirm = true;
            self.save_prefs();
        }
        let linked = operations::linked_operation_ids(
            &profile,
            &self.engine.doc.operations,
            &self.detached_ops,
        );
        let shape_count = self.linked_shape_count(&linked);
        let silenced = remember || self.prefs.suppress_profile_apply_confirm;
        if silenced || shape_count == 0 {
            self.commit_profile_settings(index, settings, true);
            return true;
        }
        self.pending_profile_apply = Some(crate::PendingProfileApply {
            index,
            settings,
            shape_count,
            remember,
        });
        self.profile_apply_dialog_open = true;
        false
    }

    /// Distinct shapes the given operations carry ("will affect N shapes").
    fn linked_shape_count(&self, ids: &[u64]) -> usize {
        let mut shapes = std::collections::BTreeSet::new();
        for id in ids {
            if let Some(op) = self.engine.doc.operations.iter().find(|op| op.id == *id) {
                shapes.extend(op.members.iter().copied());
            }
        }
        shapes.len()
    }

    /// The shape-count question a pending profile Apply raised.
    pub(crate) fn profile_apply_confirm_dialog(&mut self, ui: &mut egui::Ui) {
        let Some(pending) = self.pending_profile_apply.clone() else {
            return;
        };
        let shape_word = if pending.shape_count == 1 {
            "shape"
        } else {
            "shapes"
        };
        let body = format!(
            "This operation change will affect {} {shape_word}. Continue?",
            pending.shape_count
        );
        let mut open = self.profile_apply_dialog_open;
        let shown = Dialog::new("Apply profile?")
            .opened(Bind::bound(&mut open))
            .buttons([
                FooterButton::new("Continue", DialogRole::Accept),
                FooterButton::new("Cancel", DialogRole::Cancel),
            ])
            .show(ui, |ui, _| {
                let _ = Text::new(body.clone()).show(ui);
            });
        self.profile_apply_dialog_open = open;
        if shown.output.picked == Some(0) {
            self.pending_profile_apply = None;
            self.profile_apply_dialog_open = false;
            self.commit_profile_settings(pending.index, pending.settings, true);
        } else if shown.output.picked == Some(1) || shown.output.closed.is_some() || !open {
            // Cancel changes nothing, the profile included.
            self.pending_profile_apply = None;
            self.profile_apply_dialog_open = false;
        }
    }

    /// Commit a profile's settings, optionally pushing them to every operation still linked
    /// to that profile. Returns how many operations were updated.
    pub(crate) fn commit_profile_settings(
        &mut self,
        index: usize,
        settings: stencilcraft_doc::OperationSettings,
        apply_linked: bool,
    ) -> usize {
        let Some(profile) = self.prefs.profiles.get(index).cloned() else {
            return 0;
        };
        let linked = operations::linked_operation_ids(
            &profile,
            &self.engine.doc.operations,
            &self.detached_ops,
        );
        if let Some(profile) = self.prefs.profiles.get_mut(index) {
            profile.settings = settings.clone();
        }
        self.save_prefs();
        if apply_linked {
            for id in &linked {
                self.run_command(Command::Document(DocumentCommand::OperationSetSettings {
                    id: *id,
                    settings: settings.clone(),
                    drop_incompatible_members: false,
                }));
            }
            if !linked.is_empty() {
                self.status = format!(
                    "Profile {} updated {} linked operation(s)",
                    profile.name,
                    linked.len()
                );
            }
        }
        linked.len()
    }

    pub(crate) fn profile_color_popup(&mut self, ui: &mut egui::Ui) {
        let Some((index, anchor)) = self.profile_color_popup.clone() else {
            return;
        };
        let Some(profile) = self.prefs.profiles.get(index) else {
            self.profile_color_popup = None;
            return;
        };
        let name = profile.name.clone();
        let mut open = self.profile_color_open;
        let mut value = self.color_popup_value;
        let mut dirty = self.color_popup_dirty;
        let mut close = false;
        let _ = craft_ui::popover::Popover::new("Profile colour", Bind::bound(&mut open))
            .opened_by(&anchor)
            .show(ui, |ui, _| {
                (_, close) = colour_picker_body(
                    ui,
                    &format!("Colour of Profile {name}"),
                    &mut value,
                    &mut dirty,
                    false,
                );
            });
        self.color_popup_value = value;
        self.color_popup_dirty = dirty;
        self.profile_color_open = open;
        if open && !close {
            self.profile_color_popup = Some((index, anchor));
        } else {
            if self.color_popup_dirty {
                self.commit_profile_color(index);
            }
            self.profile_color_popup = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app_with_linked_operation() -> (StencilApp, u64) {
        let mut app = StencilApp::new(None);
        app.run_command(Command::ShapeAddRect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        });
        let id = app.engine.doc.operations.last().expect("one operation").id;
        app.apply_profile_to_selection(0, &[id]);
        (app, id)
    }

    #[test]
    fn apply_asks_before_it_changes_linked_shapes() {
        let (mut app, id) = app_with_linked_operation();
        let before = app.engine.doc.operations[0].settings.power;
        let mut settings = app.prefs.profiles[0].settings.clone();
        settings.power = 37.0;

        let applied = app.request_profile_apply(0, settings.clone(), false);

        assert!(!applied, "an unticked question holds the change");
        let pending = app.pending_profile_apply.clone().expect("a pending apply");
        assert!(pending.shape_count >= 1, "the question names the shapes");
        assert_eq!(app.engine.doc.operations[0].settings.power, before);
        assert_eq!(
            app.prefs.profiles[0].settings.power, before,
            "the profile itself waits too"
        );

        app.commit_profile_settings(pending.index, pending.settings, true);
        app.pending_profile_apply = None;
        let op = app
            .engine
            .doc
            .operations
            .iter()
            .find(|op| op.id == id)
            .unwrap();
        assert_eq!(op.settings.power, 37.0, "continuing applies the change");
    }

    #[test]
    fn dont_ask_again_applies_at_once_and_is_remembered() {
        let (mut app, _id) = app_with_linked_operation();
        let mut settings = app.prefs.profiles[0].settings.clone();
        settings.power = 41.0;

        assert!(app.request_profile_apply(0, settings.clone(), true));
        assert!(app.pending_profile_apply.is_none());
        assert!(app.prefs.suppress_profile_apply_confirm);
        assert_eq!(app.engine.doc.operations[0].settings.power, 41.0);

        let mut again = settings;
        again.power = 43.0;
        assert!(
            app.request_profile_apply(0, again, false),
            "the remembered answer skips the question"
        );
        assert!(app.pending_profile_apply.is_none());
        assert_eq!(app.engine.doc.operations[0].settings.power, 43.0);
    }

    #[test]
    fn applying_profile_settings_updates_linked_operations() {
        let (mut app, id) = app_with_linked_operation();
        let mut settings = app.prefs.profiles[0].settings.clone();
        settings.power = 37.0;

        let updated = app.commit_profile_settings(0, settings, true);

        assert_eq!(updated, 1);
        let op = app
            .engine
            .doc
            .operations
            .iter()
            .find(|op| op.id == id)
            .unwrap();
        assert_eq!(op.settings.power, 37.0);
    }

    #[test]
    fn applying_without_linked_scope_leaves_operations_alone() {
        let (mut app, id) = app_with_linked_operation();
        let before = app.prefs.profiles[0].settings.clone();
        let mut settings = before.clone();
        settings.power = 37.0;

        app.commit_profile_settings(0, settings.clone(), false);

        assert_eq!(app.prefs.profiles[0].settings.power, 37.0);
        let op = app
            .engine
            .doc
            .operations
            .iter()
            .find(|op| op.id == id)
            .unwrap();
        assert_eq!(op.settings, before);
    }
}
