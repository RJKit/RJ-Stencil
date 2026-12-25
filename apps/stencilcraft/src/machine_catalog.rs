//! Desktop profile selection uses the same stable IDs and capabilities as the machine registry.
use crate::i18n;
use crate::{StencilApp, TopMenuAction};
use craft_theme::TypeRole;
use craft_ui::contract::{Bind, Entry, Props as _, Show as _, ShowContainer as _};
use craft_ui::layout_components::Row;
use craft_ui::text::NumberField;
use craft_ui::{buttons::Button, display::Text, pickers::Select};
use eframe::egui;
use stencilcraft_engine::Command;

pub const DESIGN_ONLY: &str = "design-only";
use stencilcraft_machine::{
    Capabilities, DeviceRegistry, MakeConnection, MakeExport, StockSurface,
};

pub fn caps(id: &str) -> Option<&'static Capabilities> {
    DeviceRegistry::builtin().by_id(id)
}

/// Why the selected machine cannot use an operation's focus offset, or `None` when it can.
///
/// Focus moves the head in Z, and no catalog profile declares a Z axis: an undocumented
/// capability is refused, never guessed. When `Capabilities` gains that axis, this is the one
/// place to read it.
pub fn focus_unsupported(id: &str) -> Option<String> {
    Some(if caps(id).is_some() {
        i18n::t("The current machine does not support this setting.")
    } else {
        i18n::t("No machine is selected, so this setting has no effect.")
    })
}

pub fn entries() -> Vec<Entry<&'static str>> {
    std::iter::once(Entry::new(DESIGN_ONLY, i18n::t("Design only")))
        .chain(
            DeviceRegistry::builtin()
                .machines()
                .iter()
                .map(|machine| Entry::new(machine.id.as_str(), machine.name.clone())),
        )
        .collect()
}

pub fn preparation_mats(id: &str) -> &'static [stencilcraft_layout::machines::MatSize] {
    caps(id).map_or(&[], mats_for_profile)
}

fn mats_for_profile(profile: &Capabilities) -> &'static [stencilcraft_layout::machines::MatSize] {
    profile
        .preparation_mat_group
        .as_deref()
        .map_or(&[], stencilcraft_layout::machines::mat_group)
}

/// Filter the model's direct transports to those compiled into this desktop build.
pub fn connection_supported(machine: &Capabilities, mode: MakeConnection) -> bool {
    machine.encodable()
        && machine.make_connections.contains(&mode)
        && match mode {
            MakeConnection::Usb => {
                cfg!(all(
                    feature = "usb",
                    not(any(target_arch = "wasm32", target_os = "freebsd"))
                )) && machine.usb_ids().is_some()
            }
            MakeConnection::BluetoothLe => {
                stencilcraft_engine::hardware::bluetooth_le_available()
                    && machine.firmware.is_some()
                    && machine.bluetooth == Some(true)
            }
            MakeConnection::BluetoothClassic => {
                cfg!(all(feature = "bluetooth", target_os = "linux"))
                    && machine.firmware.is_some()
                    && machine.bluetooth == Some(true)
            }
        }
}

pub fn direct(machine: &Capabilities) -> bool {
    machine
        .make_connections
        .iter()
        .any(|mode| connection_supported(machine, *mode))
}

pub fn stock_label(id: &str) -> &'static str {
    match caps(id) {
        Some(c) if c.stock_surface == StockSurface::WorkArea => "Work area (mm)",
        Some(c) if c.roll_feed => "Sheet or roll size (mm)",
        _ => "Sheet size (mm)",
    }
}

pub fn has_mats(id: &str) -> bool {
    caps(id).is_some_and(|c| c.stock_surface == StockSurface::RollerCarrier && !c.mats.is_empty())
}

pub fn compatible_mat(id: &str, mat: stencilcraft_machine::Mat) -> stencilcraft_machine::Mat {
    if crate::mat_supported(caps(id), mat) {
        mat
    } else {
        stencilcraft_machine::Mat::None
    }
}

pub fn mat_entries(id: &str) -> Vec<Entry<stencilcraft_machine::Mat>> {
    let machine = caps(id);
    crate::MAT_CHOICES
        .iter()
        .filter(|(mat, _)| crate::mat_supported(machine, *mat))
        .map(|(mat, label)| Entry::new(*mat, *label))
        .collect()
}

/// Current preparation choice. A matless choice is available only when the exact machine supports it.
pub fn prep_choice(model: &str, wanted: &str) -> Option<&'static str> {
    let mats = preparation_mats(model);
    let first = mats.first()?;
    if wanted == "matless" && caps(model).is_some_and(|c| c.roll_feed) {
        return Some("matless");
    }
    Some(
        mats.iter()
            .find(|m| m.name == wanted)
            .unwrap_or(first)
            .name
            .as_str(),
    )
}

/// Resolve `wanted` only when `model` explicitly supports that preparation surface.
pub fn compatible_prep_surface(model: &str, wanted: &str) -> Option<&'static str> {
    if wanted.is_empty() {
        return None;
    }
    prep_choice(model, wanted).filter(|&choice| choice == wanted)
}

/// A preparation mat belongs to the file workflow. Only an explicit button press changes the page.
pub fn prep_controls(
    ui: &mut egui::Ui,
    model: &str,
    saved: &mut String,
    board: (f64, f64),
) -> Option<(f64, f64)> {
    let mut choice = prep_choice(model, saved)?;
    let mats = preparation_mats(model);
    let mut choices: Vec<_> = mats
        .iter()
        .map(|m| {
            Entry::new(
                m.name.as_str(),
                format!(
                    "{} ({})",
                    crate::new_doc::size_line(
                        m.nominal_width_mm,
                        m.nominal_length_mm,
                        crate::new_doc::Units::Inches
                    ),
                    crate::new_doc::size_line(
                        m.nominal_width_mm,
                        m.nominal_length_mm,
                        crate::new_doc::Units::Millimetres
                    )
                ),
            )
        })
        .collect();
    if caps(model).is_some_and(|c| c.roll_feed) {
        choices.push(Entry::new(
            "matless",
            i18n::t("Matless compatible material"),
        ));
    }
    let _ = Text::new(i18n::t("Preparation surface")).show(ui);
    let _ = Select::new(
        i18n::t("Preparation surface"),
        Bind::bound(&mut choice),
        &choices,
    )
    .id_salt("prep-surface")
    .show(ui);
    if saved != choice {
        *saved = choice.to_owned();
    }
    let mat = mats.iter().find(|mat| mat.name == choice)?;
    let label = i18n::fill(
        "Usable cut area {width} × {height} mm",
        &[
            ("width", &format!("{:.2}", mat.width_mm)),
            ("height", &format!("{:.2}", mat.length_mm)),
        ],
    );
    let _ = Text::new(label).show(ui);
    if board.0 > mat.width_mm + 1e-8 || board.1 > mat.length_mm + 1e-8 {
        let _ = Text::new(i18n::t(
            "The page extends beyond this mat’s usable cut area.",
        ))
        .show(ui);
    }
    Button::new(i18n::t("Use cut area as page size"))
        .id_salt("prep-use-size")
        .show(ui)
        .clicked()
        .then_some((mat.width_mm, mat.length_mm))
}

/// Refuse an unavailable transport before starting any jobs in a batch.
pub fn command_supported(command: &stencilcraft_engine::HardwareCommand) -> bool {
    let stencilcraft_engine::HardwareCommand::Cut {
        model,
        location,
        bluetooth,
        send: true,
        ..
    } = command
    else {
        return true;
    };
    // The engine reports a badly written address itself.
    if location.trim().starts_with("tcp:") {
        return caps(model).is_some_and(crate::send_network::network_capable);
    }
    let mode = bluetooth.as_ref().map_or(MakeConnection::Usb, |bt| {
        if bt.ble {
            MakeConnection::BluetoothLe
        } else {
            MakeConnection::BluetoothClassic
        }
    });
    caps(model).is_some_and(|c| connection_supported(c, mode))
}

/// A copy of `doc` keeping only visible non-guide operations, matching Make's export coverage
/// count and G-code operation filter. General File › Export remains unchanged.
pub fn make_export_document(doc: &stencilcraft_doc::Document) -> stencilcraft_doc::Document {
    let mut filtered = doc.clone();
    filtered
        .operations
        .retain(|op| !op.kind.is_guide() && op.visible);
    filtered
}

/// `(included, total)` visible paths for Make's export summary.
pub fn make_export_counts(doc: &stencilcraft_doc::Document) -> (usize, usize) {
    let assigned: std::collections::BTreeSet<_> = doc
        .operations
        .iter()
        .filter(|op| !op.kind.is_guide() && op.visible)
        .flat_map(|op| op.members.iter().copied())
        .collect();
    let total = doc.shapes().filter(|s| !s.hidden).count();
    let included = doc
        .shapes()
        .filter(|s| !s.hidden && assigned.contains(&s.id) && !s.cut_path().elements().is_empty())
        .count();
    (included, total)
}

/// Visible layer paths that `hardware::plot_data` encodes, matching Send's visible-layer scope.
#[cfg(not(target_arch = "wasm32"))]
pub fn make_plot_data_count(doc: &stencilcraft_doc::Document) -> usize {
    doc.layers
        .iter()
        .filter(|layer| layer.visible)
        .flat_map(|layer| layer.members.iter())
        .filter_map(|id| doc.get_shape(*id))
        .filter(|shape| {
            !shape.hidden
                && stencilcraft_geom::path_to_polylines(
                    &shape.path,
                    stencilcraft_geom::DEFAULT_FLATTEN_STEPS,
                )
                .iter()
                .any(|line| line.points.len() >= 2)
        })
        .count()
}

/// Count placed images assigned to visible non-guide Raster operations (which G-code burns).
pub fn make_export_raster_image_count(doc: &stencilcraft_doc::Document) -> usize {
    let assigned: std::collections::BTreeSet<_> = doc
        .operations
        .iter()
        .filter(|op| {
            !op.kind.is_guide()
                && op.visible
                && op.effective_strategy() == stencilcraft_doc::Strategy::Raster
        })
        .flat_map(|op| op.members.iter().copied())
        .collect();
    doc.images
        .iter()
        .filter(|img| assigned.contains(&img.id))
        .count()
}

impl StencilApp {
    #[cfg(target_arch = "wasm32")]
    fn export_make_vector(&mut self, _extension: &str) {
        self.web_unavailable();
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn export_make_vector(&mut self, extension: &str) {
        let label = extension.to_ascii_uppercase();
        let suggested = format!("export.{extension}");
        if let Some(path) = self.picker.save(&[(&label, &[extension])], &suggested) {
            let filtered = make_export_document(&self.engine.doc);
            let export_res = stencilcraft_kerf::apply_for_export(&filtered, &Default::default())
                .map_err(|e| e.to_string())
                .and_then(|working| {
                    stencilcraft_import::write_document(&working, extension, 300.0)
                        .map_err(|e| e.to_string())
                });
            match export_res {
                Ok(bytes) => {
                    if let Err(e) = std::fs::write(&path, bytes) {
                        self.status = format!("export failed: {e}");
                    } else {
                        self.status = format!("exported {label} to {}", path.display());
                    }
                }
                Err(e) => self.status = format!("{label} export error: {e}"),
            }
        }
    }

    pub(crate) fn preparation_surface_ui(&mut self, ui: &mut egui::Ui) {
        let board = (
            self.engine.doc.board.width_mm,
            self.engine.doc.board.height_mm,
        );
        let before = self.prefs.preparation_surface.clone();
        if let Some((width_mm, height_mm)) = prep_controls(
            ui,
            self.send.model,
            &mut self.prefs.preparation_surface,
            board,
        ) {
            self.run_command(Command::DocumentSetBoard {
                width_mm,
                height_mm,
            });
        }
        if self.prefs.preparation_surface != before {
            self.save_prefs();
        }
    }

    pub(crate) fn stock_size_ui(&mut self, ui: &mut egui::Ui) {
        let _ = Text::new(i18n::t(stock_label(self.send.model))).show(ui);
        let (mut width, mut height) = (
            self.engine.doc.board.width_mm,
            self.engine.doc.board.height_mm,
        );
        Row::new().show(ui, |ui, _| {
            let width_label = i18n::t("Width");
            let _ = Text::new(width_label.clone())
                .role(TypeRole::Label)
                .show(ui);
            let (shown_w, range_w, unit_w, per_w) =
                crate::panels::in_display(width, 1.0..=100000.0, "{n} mm");
            let edit_w = NumberField::new(width_label, Bind::given(Some(shown_w)))
                .id_salt("send-matless-width")
                .range(range_w)
                .max_decimals(2)
                .unit(crate::panels::unit_text(unit_w))
                .show(ui);
            let mut changed_w = false;
            if let Some(v) = crate::committed_number(&edit_w.events) {
                width = (v / per_w).clamp(1.0, 100000.0);
                changed_w = true;
            }
            let length_label = i18n::t("Length");
            let _ = Text::new(length_label.clone())
                .role(TypeRole::Label)
                .show(ui);
            let (shown_h, range_h, unit_h, per_h) =
                crate::panels::in_display(height, 1.0..=100000.0, "{n} mm");
            let edit_h = NumberField::new(length_label, Bind::given(Some(shown_h)))
                .id_salt("send-matless-height")
                .range(range_h)
                .max_decimals(2)
                .unit(crate::panels::unit_text(unit_h))
                .show(ui);
            let mut changed_h = false;
            if let Some(v) = crate::committed_number(&edit_h.events) {
                height = (v / per_h).clamp(1.0, 100000.0);
                changed_h = true;
            }
            if changed_w || changed_h {
                self.run_command(Command::DocumentSetBoard {
                    width_mm: width,
                    height_mm: height,
                });
            }
        });
    }

    pub(crate) fn offline_make_ui(&mut self, ui: &mut egui::Ui, profile: Option<&Capabilities>) {
        let gcode = profile.is_some_and(|c| c.make_export == MakeExport::Gcode);
        let message = if self.send.model == DESIGN_ONLY {
            "Design only. Choose a machine for its preparation settings."
        } else if gcode {
            "File export only in Make. Export G-code for your machine controller."
        } else if profile.is_some_and(crate::send_network::network_capable) {
            "No USB or Bluetooth connection here. Export SVG or DXF, or send over the network below."
        } else {
            "File export only in Make. Export SVG or DXF for your machine software."
        };
        let _ = Text::new(i18n::t(message)).show(ui);
        self.preparation_surface_ui(ui);
        self.stock_size_ui(ui);
        let (included, total) = make_export_counts(&self.engine.doc);
        let raster_images = make_export_raster_image_count(&self.engine.doc);
        let _ = Text::new(i18n::fill(
            "Export includes {included} of {total} visible paths.",
            &[
                ("included", &included.to_string()),
                ("total", &total.to_string()),
            ],
        ))
        .show(ui);
        if included < total {
            let _ = Text::new(i18n::t(
                "Assign the paths you want to export to a visible cutting or engraving operation.",
            ))
            .show(ui);
        }
        if !self.engine.doc.images.is_empty() {
            if gcode && raster_images > 0 {
                let _ = Text::new(i18n::fill(
                    "Export includes {count} raster image(s).",
                    &[("count", &raster_images.to_string())],
                ))
                .show(ui);
            } else if !gcode {
                let _ = Text::new(i18n::t("These exports include vector paths only.")).show(ui);
            }
        }
        if gcode {
            if Button::new(i18n::t("Export G-code…"))
                .enabled(included > 0 || raster_images > 0)
                .id_salt(("make-export", "Export G-code…"))
                .show(ui)
                .clicked()
            {
                self.handle_menu_action(TopMenuAction::ExportGcode);
            }
        } else {
            for (label, ext) in [("Export SVG…", "svg"), ("Export DXF…", "dxf")] {
                if Button::new(i18n::t(label))
                    .enabled(included > 0)
                    .id_salt(("make-export", label))
                    .show(ui)
                    .clicked()
                {
                    self.export_make_vector(ext);
                }
            }
            // A machine with an encoder but no direct connection here is the one that
            // most needs the stream as a file.
            #[cfg(not(target_arch = "wasm32"))]
            if profile.is_some_and(Capabilities::encodable) {
                let plot_paths = make_plot_data_count(&self.engine.doc);
                let _ = Text::new(i18n::fill(
                    "Plot data includes {count} path(s) on visible layers.",
                    &[("count", &plot_paths.to_string())],
                ))
                .show(ui);
                if Button::new(i18n::t("Save plot data…"))
                    .enabled(plot_paths > 0)
                    .id_salt(("make-export", "plot-data"))
                    .show(ui)
                    .clicked()
                {
                    self.save_plot_data();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable as _};
    use stencilcraft_machine::Mat;

    #[test]
    fn a_new_model_can_reuse_mats_without_inheriting_a_direct_transport() {
        let catalog = DeviceRegistry::from_toml(
            r#"
            [[machine]]
            id = "custom-device"
            name = "Custom machine"
            protocol = "gpgl"
            usb = "1234:5678"
            preparation_mat_group = "joy-xtra"
            make_export = "gcode"
            stock_surface = "work-area"
        "#,
        )
        .expect("valid machine profile");
        let profile = catalog.by_id("custom-device").unwrap();
        assert_eq!(
            mats_for_profile(profile),
            preparation_mats("cricut-joy-xtra")
        );
        assert!(!mats_for_profile(profile).is_empty());
        assert!(profile.encodable());
        assert!(!direct(profile));
        assert_eq!(profile.make_export, MakeExport::Gcode);
        assert_eq!(profile.stock_surface, StockSurface::WorkArea);
    }

    #[test]
    fn every_declared_preparation_group_has_usable_carriers() {
        for profile in DeviceRegistry::builtin().machines() {
            if profile.preparation_mat_group.is_some() {
                let mats = mats_for_profile(profile);
                assert!(!mats.is_empty(), "{}", profile.id);
                for mat in mats {
                    assert!(mat.width_mm > 0.0 && mat.width_mm <= mat.nominal_width_mm);
                    assert!(mat.length_mm > 0.0 && mat.length_mm <= mat.nominal_length_mm);
                }
            }
        }
    }

    #[test]
    fn file_preparation_uses_the_exact_model_and_never_enables_a_cutter_command() {
        let mut app = StencilApp::new(None);
        app.restore_machine_prefs();
        assert_eq!(app.send.model, DESIGN_ONLY);
        let board = app.engine.doc.board.clone();
        for model in [
            "cricut-joy",
            "cricut-joy-xtra",
            "cricut-maker",
            "cricut-explore-air-2",
            "cricut-maker-3",
            "cricut-explore-3",
            "cricut-venture",
            "grbl-laser",
            "graphtec-ce7000-60",
        ] {
            app.select_machine(model);
            app.send.device = "previous device".into();
            app.send.bluetooth_address = "previous address".into();
            for mode in [
                MakeConnection::Usb,
                MakeConnection::BluetoothLe,
                MakeConnection::BluetoothClassic,
            ] {
                app.send.connection_mode = mode;
                assert!(!app.cutter_chosen(), "{model}");
                assert!(!command_supported(&app.cut_command(true)), "{model}");
            }
            assert_eq!(compatible_mat(model, Mat::Cameo12x12), Mat::None);
            assert_eq!(app.engine.doc.board, board);
            app.remember_machine_prefs();
            let mut restored = StencilApp::new(None);
            restored.prefs = app.prefs.clone();
            restored.restore_machine_prefs();
            assert_eq!(restored.send.model, model);
            assert_eq!(restored.mat, Mat::None);
        }
    }

    #[test]
    fn cricut_new_document_cards_use_cut_area_and_model_specific_load_types() {
        let mut app = StencilApp::new(None);
        for model in [
            "cricut-joy",
            "cricut-joy-xtra",
            "cricut-maker",
            "cricut-explore-air-2",
            "cricut-maker-3",
            "cricut-explore-3",
            "cricut-venture",
        ] {
            app.select_machine(model);
            app.open_new_document(1);
            let cards = app.new_doc.cards(&[]);
            let mats = preparation_mats(model);
            assert_eq!(cards.len(), mats.len());
            for (i, (card, mat)) in cards.iter().zip(mats).enumerate() {
                app.new_doc.pick(i, card);
                let choice = &app.new_doc.choice;
                assert_eq!(choice.preparation_surface, mat.name);
                assert_eq!(choice.mat, Mat::None);
                assert_eq!(
                    (choice.width_mm, choice.height_mm),
                    (mat.width_mm, mat.length_mm)
                );
                assert!(
                    choice.width_mm < mat.nominal_width_mm
                        && choice.height_mm < mat.nominal_length_mm
                );
            }
            assert_eq!(
                prep_choice(model, "matless") == Some("matless"),
                !matches!(model, "cricut-maker" | "cricut-explore-air-2")
            );
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn new_document_remembers_the_machine_on_disk_before_create_or_close() {
        use crate::UserPrefs;
        use craft_settings::{Location, SettingsStore};
        use egui::accesskit::Role;
        let dir = std::env::temp_dir().join(format!(
            "stencilcraft-machine-choice-{}",
            std::process::id()
        ));
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        let _cleanup = Cleanup(dir.clone());
        let open_store = || SettingsStore::<UserPrefs>::open(Location::Dir(dir.clone())).0;
        let mut app = StencilApp::new(None);
        app.settings_store = Some(open_store());
        app.open_new_document(0);
        let original = app.engine.doc.clone();
        let mut h = Harness::builder()
            .with_size([1200.0, 1000.0])
            .with_context_setup(|ctx| crate::framework::install_headless(ctx).unwrap())
            .build_ui_state(|ui, app| app.new_document_dialog(ui), app);
        h.run();
        h.get_by_role_and_label(Role::ComboBox, "Machine").click();
        h.run();
        h.key_press(egui::Key::End);
        h.run();
        h.key_press(egui::Key::Enter);
        h.run();
        let selected = h.state().new_doc.choice.model;
        assert_eq!(h.state().send.model, selected);
        assert_ne!(selected, stencilcraft_machine::Model::Cameo4Pro.id());
        assert!(h.state().new_doc.open);
        assert_eq!(open_store().get().machine_model.as_deref(), Some(selected));
        h.key_press(egui::Key::Escape);
        h.run();
        assert!(!h.state().new_doc.open);
        assert_eq!(h.state().engine.doc, original);
        drop(h);
        let mut next = StencilApp::new(None);
        next.prefs = open_store().get().clone();
        next.restore_machine_prefs();
        next.open_new_document(0);
        assert_eq!(next.send.model, selected);
        assert_eq!(next.new_doc.choice.model, selected);
    }

    #[cfg(all(feature = "bluetooth", target_os = "linux"))]
    #[test]
    fn make_identifies_even_a_single_classic_device_and_clears_it_on_switch() {
        use egui::accesskit::Role;
        let mut app = StencilApp::new(None);
        app.select_machine("cameo-4");
        app.send.connection_mode = MakeConnection::BluetoothClassic;
        app.send
            .devices
            .push(("unit-a".into(), "cameo-4".into(), "CAMEO 4".into()));
        let mut h = Harness::builder()
            .with_size([720.0, 1400.0])
            .with_context_setup(|ctx| crate::framework::install_headless(ctx).expect("runtime"))
            .build_ui_state(|ui, app: &mut StencilApp| app.send_tab(ui), app);
        h.run();
        h.get_by_label("Paired cutter").click();
        h.run();
        h.get_by_role_and_label(Role::ListBoxOption, "CAMEO 4 (unit-a)")
            .click();
        h.run();
        assert!(h.state().cutter_chosen());
        h.get_by_role_and_label(Role::CheckBox, "Enter address manually")
            .click();
        h.run();
        assert!(!h.state().cutter_chosen());
        assert!(h.query_by_label("Paired cutter").is_none());
        h.get_by_label("Connection").click();
        h.run();
        h.get_by_role_and_label(Role::ListBoxOption, "Bluetooth LE")
            .click();
        h.run();
        assert!(!h.state().cutter_chosen());
        assert!(h.state().send.devices.is_empty());
        assert!(!h.state().send.manual_classic);
    }

    #[test]
    fn a_machine_with_an_encoder_but_no_connection_saves_plot_data_from_make() {
        let dir =
            std::env::temp_dir().join(format!("stencilcraft-make-plot-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("job.plt");
        let mut app = StencilApp::new(None);
        app.select_machine("generic-hpgl");
        app.mat = Mat::None;
        app.run_command(Command::ShapeAddRect {
            x: 10.0,
            y: 10.0,
            width: 30.0,
            height: 20.0,
        });
        app.picker = crate::pickers::Picker::scripted([crate::pickers::Pick::Path(path.clone())]);
        let mut h = Harness::builder()
            .with_size([720.0, 1400.0])
            .with_context_setup(|ctx| crate::framework::install_headless(ctx).unwrap())
            .build_ui_state(|ui, app: &mut StencilApp| app.send_tab(ui), app);
        h.run();
        h.get_by_label("Save plot data…").click();
        h.run();
        let written = std::fs::read(&path);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(written.is_ok_and(|bytes| !bytes.is_empty()));
    }

    #[test]
    fn offline_plot_data_button_follows_visible_layers_not_operation_visibility() {
        let dir = std::env::temp_dir().join(format!(
            "stencilcraft-make-plot-hidden-op-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("job.plt");
        let mut app = StencilApp::new(None);
        app.select_machine("generic-hpgl");
        app.mat = Mat::None;
        app.run_command(Command::ShapeAddRect {
            x: 10.0,
            y: 10.0,
            width: 30.0,
            height: 20.0,
        });
        for op in &mut app.engine.doc.operations {
            op.visible = false;
        }
        assert_eq!(make_export_counts(&app.engine.doc).0, 0);
        assert_eq!(make_plot_data_count(&app.engine.doc), 1);
        app.picker = crate::pickers::Picker::scripted([crate::pickers::Pick::Path(path.clone())]);
        let mut h = Harness::builder()
            .with_size([720.0, 1400.0])
            .with_context_setup(|ctx| crate::framework::install_headless(ctx).unwrap())
            .build_ui_state(|ui, app: &mut StencilApp| app.send_tab(ui), app);
        h.run();
        h.get_by_label("Save plot data…").click();
        h.run();
        let written = std::fs::read(&path);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(written.is_ok_and(|bytes| !bytes.is_empty()));
    }

    #[test]
    fn make_offers_svg_and_applies_a_cricut_cut_area_only_on_request() {
        let mut app = StencilApp::new(None);
        app.select_machine("cricut-joy-xtra");
        app.run_command(Command::ShapeAddRect {
            x: 1.0,
            y: 1.0,
            width: 5.0,
            height: 5.0,
        });
        let original = app.engine.doc.clone();
        let mut h = Harness::builder()
            .with_size([720.0, 850.0])
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx).expect("runtime");
            })
            .build_ui_state(|ui, app: &mut StencilApp| app.send_tab(ui), app);
        h.run();
        assert_eq!(h.state().engine.doc, original);
        assert!(h.query_by_label("Find USB cutters").is_none());
        assert!(h.query_by_label("Set AutoBlade depth").is_none());
        assert!(h.query_by_label("Export SVG…").is_some());
        h.get_by_label("Use cut area as page size").click();
        h.run();
        let mat = &preparation_mats("cricut-joy-xtra")[0];
        let doc = &h.state().engine.doc;
        assert_eq!(
            (doc.board.width_mm, doc.board.height_mm),
            (mat.width_mm, mat.length_mm)
        );
        assert_eq!(doc.shapes, original.shapes);
    }

    #[test]
    fn make_vector_export_and_count_omit_hidden_operations_without_changing_document_export() {
        let mut app = StencilApp::new(None);
        app.run_command(Command::ShapeAddRect {
            x: 10.0,
            y: 10.0,
            width: 20.0,
            height: 20.0,
        });
        app.run_command(Command::ShapeAddRect {
            x: 50.0,
            y: 10.0,
            width: 20.0,
            height: 20.0,
        });
        let ids: Vec<_> = app.engine.doc.shapes().map(|s| s.id).collect();
        assert_eq!(ids.len(), 2);
        let mut doc = app.engine.doc.clone();
        doc.operations = vec![
            stencilcraft_doc::Operation {
                id: 1,
                name: "VisibleCut".into(),
                kind: stencilcraft_doc::OperationKind::Cut,
                settings: Default::default(),
                color: None,
                visible: true,
                locked: false,
                members: vec![ids[0]],
                icon: None,
            },
            stencilcraft_doc::Operation {
                id: 2,
                name: "HiddenCut".into(),
                kind: stencilcraft_doc::OperationKind::Cut,
                settings: Default::default(),
                color: None,
                visible: false,
                locked: false,
                members: vec![ids[1]],
                icon: None,
            },
        ];

        assert_eq!(make_export_counts(&doc), (1, 2));

        let make_doc = make_export_document(&doc);
        let make_svg = String::from_utf8(
            stencilcraft_import::write_document(&make_doc, "svg", 300.0).expect("make svg"),
        )
        .expect("utf8 svg");
        assert!(make_svg.contains("VisibleCut"));
        assert!(!make_svg.contains("HiddenCut"));

        let make_dxf = String::from_utf8(
            stencilcraft_import::write_document(&make_doc, "dxf", 300.0).expect("make dxf"),
        )
        .expect("utf8 dxf");
        assert!(make_dxf.contains("STENCILCRAFT-VISIBLECUT"));
        assert!(!make_dxf.contains("STENCILCRAFT-HIDDENCUT"));

        // General document export still retains the hidden operation layer.
        let full_svg = String::from_utf8(
            stencilcraft_import::write_document(&doc, "svg", 300.0).expect("full svg"),
        )
        .expect("utf8 full svg");
        assert!(full_svg.contains("VisibleCut"));
        assert!(full_svg.contains("HiddenCut"));
    }
}
