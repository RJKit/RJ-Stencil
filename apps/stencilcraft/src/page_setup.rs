//! Silhouette Studio's Page Setup panel: the page (cutting mat, media size, custom width and
//! height, portrait or landscape, view rotation) and, on its second part, the borders, grid
//! and snapping (Show Print/Cut Border, Show Grid, Snap to Grid, Smart Snapping, tolerance,
//! grid spacing and divisions). Page changes are document commands, so each is one undo step.

use craft_theme::TypeRole;
use craft_ui::choice::{Checkbox, Segmented};
use craft_ui::contract::{Bind, Entry, Props as _, Show as _, ShowContainer as _};
use craft_ui::display::Text;
use craft_ui::layout_components::Row;
use craft_ui::pickers::Select;
use craft_ui::sections::{Panel, Section};
use eframe::egui;
use stencilcraft_doc::PagePreset;
use stencilcraft_engine::Command;
use stencilcraft_engine::document::DocumentCommand;

use crate::media_presets::{self, MediaPreset};
use crate::panels::{labelled, number};
use crate::{CanvasViewCommand, StencilApp};

/// Media sizes offered, as in Silhouette's Media Size list.
pub const MEDIA_PRESETS: &[(PagePreset, &str)] = &[
    (PagePreset::Mat12x12, "12 × 12 in (305 × 305 mm)"),
    (PagePreset::Mat12x24, "12 × 24 in (305 × 610 mm)"),
    (PagePreset::Letter, "Letter, 8.5 × 11 in (216 × 279 mm)"),
    (PagePreset::A4, "A4, 210 × 297 mm (8.3 × 11.7 in)"),
    (
        PagePreset::JoyMat4_5x6_5,
        "Joy, 4.5 × 6.5 in (114 × 165 mm)",
    ),
    (PagePreset::JoyMat4_5x12, "Joy, 4.5 × 12 in (114 × 305 mm)"),
    (
        PagePreset::JoyXtraMat8_5x12,
        "Joy Xtra, 8.5 × 12 in (216 × 305 mm)",
    ),
    (PagePreset::Custom, "Custom"),
];

/// The widths Page Setup accepts, millimetres.
pub const PAGE_WIDTH_MM: std::ops::RangeInclusive<f64> = 1.0..=10_000.0;
/// The heights Page Setup accepts, millimetres: a roll is far longer than it is wide.
pub const PAGE_HEIGHT_MM: std::ops::RangeInclusive<f64> = 1.0..=100_000.0;

/// An entry of the Media Size list: a built-in size, or one the user saved (its index in
/// the preferences).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaChoice {
    BuiltIn(PagePreset),
    Saved(usize),
}

/// The Media Size list for `model`: the built-in sizes it offers except Custom, the sizes
/// the user saved, then Custom.
pub fn media_choices(model: &str, saved: &[MediaPreset]) -> Vec<(MediaChoice, String)> {
    let built_in = |custom: bool| {
        MEDIA_PRESETS
            .iter()
            .filter(move |(size, _)| (*size == PagePreset::Custom) == custom)
            .filter(|(size, _)| media_preset_available(model, *size))
            .map(|(size, label)| (MediaChoice::BuiltIn(*size), (*label).to_string()))
    };
    let saved = saved
        .iter()
        .enumerate()
        .filter(|(_, preset)| media_presets::is_valid(preset))
        .map(|(i, preset)| (MediaChoice::Saved(i), media_presets::label(preset)));
    built_in(false).chain(saved).chain(built_in(true)).collect()
}

fn media_preset_available(model: &str, preset: PagePreset) -> bool {
    media_preset_available_for(crate::machine_catalog::caps(model), preset)
}

fn media_preset_available_for(
    caps: Option<&stencilcraft_machine::Capabilities>,
    preset: PagePreset,
) -> bool {
    use stencilcraft_machine::Mat;
    let prep_group = caps.and_then(|c| c.preparation_mat_group.as_deref());
    match preset {
        PagePreset::Mat12x12 => crate::mat_supported(caps, Mat::Cameo12x12),
        PagePreset::Mat12x24 => crate::mat_supported(caps, Mat::Cameo12x24),
        PagePreset::JoyMat4_5x6_5 | PagePreset::JoyMat4_5x12 => prep_group == Some("joy"),
        PagePreset::JoyXtraMat8_5x12 => prep_group == Some("joy-xtra"),
        _ => true,
    }
}

/// The preset a `width` × `height` page matches in either orientation, else Custom.
pub fn preset_for(width: f64, height: f64) -> PagePreset {
    let near = |a: f64, b: f64| (a - b).abs() < 0.01;
    MEDIA_PRESETS
        .iter()
        .filter_map(|(preset, _)| preset.size_mm().map(|size| (*preset, size)))
        .find(|(_, (w, h))| {
            (near(*w, width) && near(*h, height)) || (near(*w, height) && near(*h, width))
        })
        .map_or(PagePreset::Custom, |(preset, _)| preset)
}

impl StencilApp {
    pub(crate) fn set_board(&mut self, width: f64, height: f64) {
        if !(width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0) {
            return;
        }
        self.run_command(Command::DocumentSetBoard {
            width_mm: width,
            height_mm: height,
        });
    }

    pub fn page_setup_panel(&mut self, ui: &mut egui::Ui) {
        let numbers = self.locale_numbers.clone();
        let (width, height) = (
            self.engine.doc.board.width_mm,
            self.engine.doc.board.height_mm,
        );
        let mut preset = MediaChoice::BuiltIn(preset_for(width, height));
        // The preset the chooser shows before any edit: Custom when the machine does not offer
        // the page's size and no saved size matches it.
        let mut shown_preset = preset;
        let mut my_sizes = self.media_presets.clone();
        let mut my_sizes_action = None;
        let (mut w, mut h) = (width, height);
        let mut landscape = width > height;
        let mut turns = self.view.quarter_turns % 4;
        let mut mat = self.mat;
        let mat_before = self.mat;
        let model_before = self.send.model;
        let mut model = model_before;
        let model_entries = crate::machine_catalog::entries();
        let mut prefs = self.prefs.clone();
        let snap = self.engine.doc.snap.clone();
        let (mut snap_grid, mut smart, mut tolerance) =
            (snap.grid, snap.objects, snap.tolerance_mm);
        let grid = self.engine.doc.grid.clone();
        let mut spacing = grid.spacing_mm;
        let mut divisions = f64::from(grid.subdivisions.max(1));
        let orientation_entries = [Entry::new(false, "Portrait"), Entry::new(true, "Landscape")];
        let turn_entries = [
            Entry::new(0, "0°"),
            Entry::new(1, "90°"),
            Entry::new(2, "180°"),
            Entry::new(3, "270°"),
        ];
        let _ = Panel::new("Page Setup")
            .id_salt("stencilcraft-page-setup-panel")
            .show(ui, |ui, _| {
                let _ = Section::new("Page")
                    .id_salt("page-setup-page")
                    .show(ui, |ui, _| {
                        labelled(ui, "Machine", |ui| {
                            let _ = Select::new("Machine", Bind::bound(&mut model), &model_entries)
                                .id_salt("page-machine")
                                .show(ui);
                        });
                        if model != model_before {
                            prefs.preparation_surface.clear();
                        }
                        if let Some((pw, ph)) = crate::machine_catalog::prep_controls(
                            ui,
                            model,
                            &mut prefs.preparation_surface,
                            (w, h),
                        ) {
                            w = pw;
                            h = ph;
                        }
                        mat = crate::machine_catalog::compatible_mat(model, mat);
                        if crate::machine_catalog::has_mats(model) {
                            let mat_entries = crate::machine_catalog::mat_entries(model);
                            labelled(ui, "Cutting Mat", |ui| {
                                let _ =
                                    Select::new("Cutting mat", Bind::bound(&mut mat), &mat_entries)
                                        .id_salt("page-mat")
                                        .show(ui);
                            });
                            let _ = Checkbox::new(Bind::bound(&mut prefs.constrain_media))
                                .label("Constrain Media to Cutting Mat")
                                .show(ui);
                        }
                        let choices = media_choices(model, &prefs.media_presets);
                        let offered = choices.iter().any(|(choice, _)| *choice == preset);
                        let media_entries: Vec<_> = choices
                            .into_iter()
                            .map(|(choice, label)| Entry::new(choice, label))
                            .collect();
                        if !offered || preset == MediaChoice::BuiltIn(PagePreset::Custom) {
                            preset = media_presets::matching(&prefs.media_presets, width, height)
                                .map_or(
                                    MediaChoice::BuiltIn(PagePreset::Custom),
                                    MediaChoice::Saved,
                                );
                        }
                        shown_preset = preset;
                        labelled(ui, "Media Size", |ui| {
                            let _ =
                                Select::new("Media size", Bind::bound(&mut preset), &media_entries)
                                    .id_salt("page-media")
                                    .show(ui);
                        });
                        labelled(ui, "Width", |ui| {
                            number(
                                ui,
                                "page-width",
                                "Page width",
                                &mut w,
                                PAGE_WIDTH_MM,
                                "{n} mm",
                                &numbers,
                            );
                        });
                        labelled(ui, "Height", |ui| {
                            number(
                                ui,
                                "page-height",
                                "Page height",
                                &mut h,
                                PAGE_HEIGHT_MM,
                                "{n} mm",
                                &numbers,
                            );
                        });
                        my_sizes_action =
                            media_presets::controls(ui, &prefs.media_presets, &mut my_sizes);
                        let _ = Segmented::new(
                            "Orientation",
                            Bind::bound(&mut landscape),
                            &orientation_entries,
                        )
                        .id_salt("page-orientation")
                        .show(ui);
                        let _ = Text::new("Page colour").role(TypeRole::Label).show(ui);
                        Row::new().wrap(true).show(ui, |ui, _| {
                            use craft_ui::choice::Swatch;
                            for (i, colour) in crate::colour_panels::PALETTE.iter().enumerate() {
                                let Some(c) = stencilcraft_ui_egui::parse_hex_colour(colour) else {
                                    continue;
                                };
                                let picked = prefs.page_colour.as_deref() == Some(*colour)
                                    || (prefs.page_colour.is_none() && *colour == "#ffffff");
                                if Swatch::new(*colour, craft_theme::Srgba::from(c))
                                    .id_salt(format!("page-colour-{i}"))
                                    .size(craft_theme::ControlSize::Sm)
                                    .selected(picked)
                                    .show(ui)
                                    .clicked
                                {
                                    prefs.page_colour =
                                        (*colour != "#ffffff").then(|| (*colour).to_string());
                                }
                            }
                        });
                        labelled(ui, "Transparency", |ui| {
                            number(
                                ui,
                                "page-transparency",
                                "Page transparency",
                                &mut prefs.page_transparency,
                                0.0..=100.0,
                                "{n} %",
                                &numbers,
                            );
                        });
                        labelled(ui, "Rotate View", |ui| {
                            let _ = Segmented::new(
                                "Rotate view",
                                Bind::bound(&mut turns),
                                &turn_entries,
                            )
                            .id_salt("page-rotate-view")
                            .show(ui);
                        });
                    });
                let _ = Section::new("Borders and Grid")
                    .id_salt("page-setup-grid")
                    .show(ui, |ui, _| {
                        let check = |ui: &mut egui::Ui, label: &'static str, value: &mut bool| {
                            let _ = Checkbox::new(Bind::bound(value)).label(label).show(ui);
                        };
                        check(ui, "Show Print Border", &mut prefs.show_print_border);
                        check(ui, "Show Cut Border", &mut prefs.show_cut_border);
                        Row::new().show(ui, |ui, _| {
                            check(ui, "Show Grid", &mut prefs.show_grid);
                            check(ui, "Snap to Grid", &mut snap_grid);
                        });
                        check(ui, "Enable Smart Snapping", &mut smart);
                        check(
                            ui,
                            "Smart Snap only within media",
                            &mut prefs.snap_within_media,
                        );
                        labelled(ui, "Tolerance", |ui| {
                            number(
                                ui,
                                "page-snap-tolerance",
                                "Snap tolerance",
                                &mut tolerance,
                                0.1..=50.0,
                                "{n} mm",
                                &numbers,
                            );
                        });
                        labelled(ui, "Spacing", |ui| {
                            number(
                                ui,
                                "page-grid-spacing",
                                "Grid spacing",
                                &mut spacing,
                                0.5..=1000.0,
                                "{n} mm",
                                &numbers,
                            );
                        });
                        labelled(ui, "Divisions", |ui| {
                            number(
                                ui,
                                "page-grid-divisions",
                                "Grid divisions",
                                &mut divisions,
                                1.0..=64.0,
                                "{n}",
                                &numbers,
                            );
                        });
                        // Silhouette's Primary Lines and Secondary Lines colours.
                        let _ = Text::new("Primary lines").role(TypeRole::Label).show(ui);
                        crate::misc_panels::swatch_row(
                            ui,
                            "page-grid-primary",
                            &mut prefs.grid_primary,
                            true,
                        );
                        let _ = Text::new("Secondary lines").role(TypeRole::Label).show(ui);
                        crate::misc_panels::swatch_row(
                            ui,
                            "page-grid-secondary",
                            &mut prefs.grid_secondary,
                            true,
                        );
                    });
            });

        self.select_machine(model);
        self.mat = mat;
        let constrain = prefs.constrain_media;
        let mut target = None;
        let mut picked_saved = None;
        if preset != shown_preset {
            match preset {
                MediaChoice::BuiltIn(built_in) => {
                    if let Some((pw, ph)) = built_in.size_mm() {
                        // Keep the page's current orientation.
                        target = Some(if landscape { (ph, pw) } else { (pw, ph) });
                    }
                }
                // A saved size is applied as it was saved, once the preferences are settled.
                MediaChoice::Saved(index) => picked_saved = Some(index),
            }
        } else if (w - width).abs() > 1e-9 || (h - height).abs() > 1e-9 {
            target = Some((w, h));
        } else if landscape != (width > height) && (width - height).abs() > 1e-9 {
            target = Some((height, width));
        } else if constrain && (!self.prefs.constrain_media || mat != mat_before) {
            // The constraint or the mat changed: fit the page as it is.
            target = Some((width, height));
        }
        if let Some((pw, ph)) = target {
            let (pw, ph) = if constrain {
                constrain_to_mat(pw, ph, mat)
            } else {
                (pw, ph)
            };
            if (pw - width).abs() > 1e-9 || (ph - height).abs() > 1e-9 {
                self.set_board(pw, ph);
            }
        }
        if turns != self.view.quarter_turns % 4 {
            self.pending_view_command = Some(CanvasViewCommand::Rotate(turns));
        }
        // Silhouette turns Snap to Grid on with Show Grid.
        if prefs.show_grid && !self.prefs.show_grid {
            snap_grid = true;
        }
        if prefs != self.prefs {
            self.prefs = prefs;
            self.save_prefs();
        }
        if model != model_before || mat != mat_before {
            self.remember_machine_prefs();
        }
        self.media_presets = my_sizes;
        if let Some(index) = picked_saved {
            self.apply_media_preset(index);
        } else if let Some(action) = my_sizes_action {
            self.run_media_preset_action(action);
        }
        let tolerance_changed =
            tolerance.is_finite() && (tolerance - snap.tolerance_mm).abs() > 1e-9;
        if snap_grid != snap.grid || smart != snap.objects || tolerance_changed {
            self.run_command(Command::Document(DocumentCommand::SnapSet {
                grid: (snap_grid != snap.grid).then_some(snap_grid),
                guides: None,
                objects: (smart != snap.objects).then_some(smart),
                spacing: (smart != snap.objects).then_some(smart),
                points: None,
                tolerance_mm: tolerance_changed.then_some(tolerance),
            }));
        }
        let divisions_now = if divisions.is_finite() {
            // In 1..=64 after the clamp, so the cast is exact.
            divisions.round().clamp(1.0, 64.0) as u32
        } else {
            grid.subdivisions
        };
        if (spacing.is_finite() && (spacing - grid.spacing_mm).abs() > 1e-9)
            || divisions_now != grid.subdivisions
        {
            self.run_command(Command::Document(DocumentCommand::GridSet {
                spacing_mm: if spacing.is_finite() {
                    spacing
                } else {
                    grid.spacing_mm
                },
                subdivisions: divisions_now,
                visible: None,
            }));
        }
    }
}

/// The page `width` × `height` (mm) brought within `mat`'s usable area; any size without a
/// mat.
pub fn constrain_to_mat(width: f64, height: f64, mat: stencilcraft_machine::Mat) -> (f64, f64) {
    let (down, right) = mat.extent_mm();
    if down <= 0.0 || right <= 0.0 {
        return (width, height);
    }
    (width.min(right), height.min(down))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_is_constrained_to_the_mat() {
        use stencilcraft_machine::Mat;
        let (w, h) = constrain_to_mat(400.0, 500.0, Mat::Cameo12x12);
        assert!((w - 304.8).abs() < 1e-9 && (h - 304.8).abs() < 1e-9);
        let (w, h) = constrain_to_mat(400.0, 500.0, Mat::Cameo12x24);
        assert!(
            (w - 304.8).abs() < 1e-9 && (h - 500.0).abs() < 1e-9,
            "24 in down"
        );
        assert_eq!(constrain_to_mat(400.0, 500.0, Mat::None), (400.0, 500.0));
        assert_eq!(
            constrain_to_mat(100.0, 150.0, Mat::Cameo12x12),
            (100.0, 150.0)
        );
    }

    #[test]
    fn presets_match_either_orientation() {
        assert_eq!(preset_for(304.8, 304.8), PagePreset::Mat12x12);
        assert_eq!(preset_for(279.4, 215.9), PagePreset::Letter);
        assert_eq!(preset_for(100.0, 150.0), PagePreset::Custom);
        assert_eq!(preset_for(f64::NAN, 1.0), PagePreset::Custom);
    }

    #[test]
    fn media_presets_follow_preparation_mat_group_for_custom_models() {
        let catalog = stencilcraft_machine::DeviceRegistry::from_toml(
            r#"
            [[machine]]
            id = "custom-joy"
            name = "Custom Joy"
            protocol = "export-only"
            support = "export-only"
            preparation_mat_group = "joy"

            [[machine]]
            id = "custom-joy-xtra"
            name = "Custom Joy Xtra"
            protocol = "export-only"
            support = "export-only"
            preparation_mat_group = "joy-xtra"
        "#,
        )
        .expect("custom catalog");
        let joy = catalog.by_id("custom-joy");
        let xtra = catalog.by_id("custom-joy-xtra");
        assert!(media_preset_available_for(joy, PagePreset::JoyMat4_5x6_5));
        assert!(media_preset_available_for(joy, PagePreset::JoyMat4_5x12));
        assert!(!media_preset_available_for(
            joy,
            PagePreset::JoyXtraMat8_5x12
        ));
        assert!(media_preset_available_for(
            xtra,
            PagePreset::JoyXtraMat8_5x12
        ));
        assert!(!media_preset_available_for(xtra, PagePreset::JoyMat4_5x6_5));
    }

    #[test]
    fn page_setup_applies_edits_when_machine_omits_matching_media_preset() {
        use egui_kittest::{Harness, kittest::Queryable as _};

        // Design only omits 12x24; clicking Landscape must still swap the board.
        let mut app = StencilApp::new(None);
        app.select_machine(crate::machine_catalog::DESIGN_ONLY);
        app.run_command(Command::DocumentSetBoard {
            width_mm: 304.8,
            height_mm: 609.6,
        });
        let mut h = Harness::builder()
            .with_size([520.0, 900.0])
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx).expect("install runtime");
            })
            .build_ui_state(|ui, app: &mut StencilApp| app.page_setup_panel(ui), app);
        h.run();
        h.get_by_label("Landscape").click();
        h.run();
        assert!(
            (h.state().engine.doc.board.width_mm - 609.6).abs() < 1e-6
                && (h.state().engine.doc.board.height_mm - 304.8).abs() < 1e-6,
            "board was {:?}",
            h.state().engine.doc.board
        );

        // Cricut Maker omits 12x12 media preset; "Use cut area as page size" must still apply.
        let mut app = StencilApp::new(None);
        app.select_machine("cricut-maker");
        app.run_command(Command::DocumentSetBoard {
            width_mm: 304.8,
            height_mm: 304.8,
        });
        let mut h = Harness::builder()
            .with_size([520.0, 900.0])
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx).expect("install runtime");
            })
            .build_ui_state(|ui, app: &mut StencilApp| app.page_setup_panel(ui), app);
        h.run();
        h.get_by_label("Use cut area as page size").click();
        h.run();
        let mat = &crate::machine_catalog::preparation_mats("cricut-maker")[0];
        assert!(
            (h.state().engine.doc.board.width_mm - mat.width_mm).abs() < 1e-6
                && (h.state().engine.doc.board.height_mm - mat.length_mm).abs() < 1e-6,
            "board was {:?}",
            h.state().engine.doc.board
        );
    }
}
