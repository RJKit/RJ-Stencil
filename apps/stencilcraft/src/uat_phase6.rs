//! Phase 6 UAT, driven through the real UI where the app can do it (06-23).
//!
//! Each test names the item in `06-UAT.md` it answers. Items that need a physical
//! cutter, or a mouse gesture the harness cannot stage, stay human; the rest either
//! run here, through the Gherkin specs, or in the CLI/MCP suites named in the UAT's
//! `Covered by:` column.

use crate::WorkspacePanel;
use crate::pickers::{Pick, Picker};
use crate::preview_panel::{GcodePreviewState, legend_rows};
use crate::ui_e2e::{
    App, boot_fresh, boot_path, click, click_menu, has_label_containing, has_row_containing,
    raw_click_row_containing,
};

/// A fresh file under the test's directory, unique per call.
fn temp_file(tag: &str) -> std::path::PathBuf {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "stencilcraft-uat-{}-{tag}-{n}.gcode",
        std::process::id()
    ))
}

/// Answer the next File › Export G-code picker with `path`.
fn script_export(h: &mut App, path: &std::path::Path) {
    h.state_mut().picker = Picker::scripted([Pick::Path(path.to_path_buf())]);
}

/// File › Export G-code for Laser… through the menu: the written text and the status.
fn export_gcode(h: &mut App) -> (String, String) {
    let out = temp_file("export");
    script_export(h, &out);
    click(h, "Machine");
    click_menu(h, "Export G-code for Laser…");
    let text = std::fs::read_to_string(&out).unwrap_or_default();
    let _ = std::fs::remove_file(&out);
    (text, h.state().status.clone())
}

/// Every `G1` move with its X, Y and S word.
fn g1_lines(text: &str) -> Vec<(f64, f64, String)> {
    text.lines()
        .filter_map(|line| {
            let rest = line.strip_prefix("G1 ")?;
            let mut x = None;
            let mut y = None;
            let mut s = String::new();
            for word in rest.split_whitespace() {
                if let Some(v) = word.strip_prefix('X').and_then(|v| v.parse().ok()) {
                    x = Some(v);
                } else if let Some(v) = word.strip_prefix('Y').and_then(|v| v.parse().ok()) {
                    y = Some(v);
                } else if let Some(v) = word.strip_prefix('S') {
                    s = v.to_string();
                }
            }
            Some((x?, y?, s))
        })
        .collect()
}

/// The moves that switch the beam on (`S` above zero).
fn burns(text: &str) -> Vec<(f64, f64, u32)> {
    g1_lines(text)
        .into_iter()
        .filter_map(|(x, y, s)| {
            let power: u32 = s.parse().ok()?;
            (power > 0).then_some((x, y, power))
        })
        .collect()
}

/// The preview after a Dry Run or an export, once the debounce has passed.
fn preview_ready(h: &App) -> &GcodePreviewState {
    h.state().gcode_preview_cache.state()
}

#[test]
fn uat02_fill_exports_scan_lines_and_the_preview_lists_them() {
    let mut h = boot_path("phase6/sweep-fill.stencilcraft");
    let (text, status) = export_gcode(&mut h);
    assert!(status.contains("exported G-code"), "status: {status}");
    let g1 = g1_lines(&text);
    assert!(g1.len() > 20, "one move per scan line, got {}", g1.len());
    assert!(
        g1.iter().any(|(_, _, s)| s == "0"),
        "overscan runs are laser-off moves"
    );
    assert!(
        burns(&text).len() > 10,
        "the fill burns scan lines, got {}",
        burns(&text).len()
    );

    h.state_mut().show_panel(WorkspacePanel::GcodePreview);
    h.run_steps(12);
    h.state_mut().gcode_preview_cache.settle();
    h.run_steps(2);
    assert!(
        has_label_containing(&h, "G-code lines"),
        "the preview lists the program's lines"
    );
}

#[test]
fn uat03_a_strategy_round_trip_keeps_both_blocks() {
    let mut h = boot_path("phase6/raster-missing-image.stencilcraft");
    click(&mut h, "Operation settings no image");
    assert!(
        has_label_containing(&h, "Strategy"),
        "the Engrave settings choose a strategy"
    );
    crate::ui_e2e::choose_option(&mut h, "Strategy", "Fill");
    crate::ui_e2e::choose_option(&mut h, "Strategy", "Raster");
    crate::ui_e2e::choose_option(&mut h, "Strategy", "Fill");
    assert!(
        !has_label_containing(&h, "Members need review"),
        "an operation with no members has nothing to review"
    );
    let op = h.state().engine.doc.operations.first().expect("operation");
    assert!(op.settings.fill.is_some(), "the Fill block survives");
    assert!(op.settings.raster.is_some(), "the Raster block survives");
    assert!(op.members.is_empty(), "no member was dropped or added");
}

/// No catalog machine has a focus axis: the field shows the stored value, says why it is off,
/// and leaves both the value and its neighbours alone.
#[test]
fn focus_is_disabled_with_a_reason_when_the_machine_cannot_apply_it() {
    use eframe::egui::accesskit::Role;
    use egui_kittest::kittest::{NodeT as _, Queryable as _};
    for model in [crate::machine_catalog::DESIGN_ONLY, "grbl-laser"] {
        let mut h = boot_path("phase6/raster-missing-image.stencilcraft");
        h.state_mut().send.model = model;
        h.state_mut().engine.doc.operations[0].settings.focus_mm = -2.0;
        click(&mut h, "Operation settings no image");
        let focus = h.get_by_role_and_label(Role::SpinButton, "Focus");
        assert!(focus.accesskit_node().is_disabled(), "{model}");
        let power = h.get_by_role_and_label(Role::SpinButton, "Power");
        assert!(!power.accesskit_node().is_disabled(), "{model}");
        power.set_value_accesskit(40.0);
        h.run_steps(5);
        let settings = &h.state().engine.doc.operations[0].settings;
        assert_eq!(settings.power, 40.0, "{model}");
        assert_eq!(
            settings.focus_mm, -2.0,
            "{model}: the stored focus survives"
        );
        let why = crate::machine_catalog::focus_unsupported(model).expect("unsupported");
        assert!(
            h.query_all_by_label("(i)").any(|node| node
                .accesskit_node()
                .description()
                .is_some_and(|text| text.contains(&why))),
            "{model}: the marker explains the disabled field"
        );
    }
}

#[test]
fn uat04_cross_hatch_has_two_families_and_the_shallow_strip_one_line() {
    let mut cross = boot_path("phase6/sweep-crosshatch.stencilcraft");
    let (text, status) = export_gcode(&mut cross);
    assert!(status.contains("exported G-code"), "status: {status}");
    let moves = burns(&text);
    assert!(moves.len() > 10, "cross hatch has many runs");
    let (mut up, mut down) = (0, 0);
    for pair in moves.windows(2) {
        let (dx, dy) = (pair[1].0 - pair[0].0, pair[1].1 - pair[0].1);
        if dx.abs() < 0.01 || dy.abs() < 0.01 {
            continue;
        }
        if dx.signum() == dy.signum() {
            up += 1;
        } else {
            down += 1;
        }
    }
    assert!(
        up > 0 && down > 0,
        "two line families at 45 and -45 degrees: {up} up, {down} down"
    );

    let mut shallow = boot_path("phase6/sweep-shallow-edge.stencilcraft");
    let (text, _) = export_gcode(&mut shallow);
    assert_eq!(
        burns(&text).len(),
        1,
        "a strip narrower than the interval exports one middle line"
    );
}

#[test]
fn uat06_the_gradient_raster_burns_eight_rows_with_its_ramp() {
    let mut h = boot_path("phase6/raster-gradient.stencilcraft");
    let (text, status) = export_gcode(&mut h);
    assert!(status.contains("exported G-code"), "status: {status}");
    let moves = burns(&text);
    let mut rows: Vec<f64> = moves.iter().map(|(_, y, _)| *y).collect();
    rows.sort_by(f64::total_cmp);
    rows.dedup_by(|a, b| (*a - *b).abs() < 0.01);
    assert_eq!(rows.len(), 8, "eight scan lines: {rows:?}");

    // The fixture's dark side is at low X: within the first row power falls with X.
    let first = rows[0];
    let mut row: Vec<(f64, u32)> = moves
        .iter()
        .filter(|(_, y, _)| (*y - first).abs() < 0.01)
        .map(|(x, _, p)| (*x, *p))
        .collect();
    row.sort_by(|a, b| a.0.total_cmp(&b.0));
    assert!(
        row.windows(2).all(|pair| pair[0].1 >= pair[1].1),
        "power follows the gradient across the row: {row:?}"
    );
}

#[test]
fn uat07_a_missing_image_warns_and_burns_nothing() {
    let mut h = boot_path("phase6/raster-missing-image.stencilcraft");
    let (text, status) = export_gcode(&mut h);
    assert!(
        status.contains("no image") && status.contains("raster has no image"),
        "status: {status}"
    );
    assert!(burns(&text).is_empty(), "no burn move: {text}");
    // The app is still usable: the same window opens the preview after a Dry Run.
    h.state_mut()
        .handle_menu_action(crate::TopMenuAction::DryRun);
    h.state_mut().gcode_preview_cache.settle();
    h.run_steps(4);
    assert!(
        !matches!(preview_ready(&h), GcodePreviewState::Pending),
        "the dry run settles instead of hanging"
    );
}

#[test]
fn uat05_new_file_import_photo_and_burn_it_as_a_raster() {
    let asset = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/phase6/assets/cat-photo.png");
    let mut h = boot_fresh();

    // File ▸ New… → Create: an empty board.
    click(&mut h, "File");
    click_menu(&mut h, "New…");
    click(&mut h, "Create");
    assert!(
        h.state().engine.doc.shapes.is_empty() && h.state().engine.doc.images.is_empty(),
        "the new board is empty"
    );

    // File ▸ Import ▸ Image… with the picker answered by the photo.
    h.state_mut().picker = Picker::scripted([Pick::Path(asset)]);
    click(&mut h, "File");
    click_menu(&mut h, "Import");
    click_menu(&mut h, "Image…");
    let image = h
        .state()
        .engine
        .doc
        .images
        .first()
        .map(|image| image.id)
        .expect("the import places the photo");

    // The photo is a Geometry row named by its file, and it arrives selected;
    // no shape is.
    let row = h.state().engine.doc.images[0].name.clone();
    h.state_mut().sync_geometry_with_selection();
    assert!(has_row_containing(&h, &row), "the photo has a geometry row");
    assert_eq!(h.state().selected_image, Some(image));
    raw_click_row_containing(&mut h, &row);
    assert_eq!(h.state().selected_image, Some(image));
    assert!(h.state().selected_shapes.is_empty());

    // New operation from all selected: an operation over the photo, whatever the kind
    // of geometry selected. Creating it does not pick the strategy from the object.
    click(&mut h, "New operation from all selected");
    let op = h
        .state()
        .engine
        .doc
        .operations
        .first()
        .expect("the operation exists")
        .clone();
    assert_eq!(op.members, vec![image]);
    assert_eq!(
        op.effective_strategy(),
        stencilcraft_doc::OperationKind::Cut.strategy(),
        "creation keeps the operation's own strategy"
    );

    // The person makes it a Raster operation: Operation settings ▸ Kind ▸ Engrave,
    // Strategy ▸ Raster. The photo stays a member through both changes.
    click(&mut h, "Operation settings Operation 1");
    crate::ui_e2e::choose_option(&mut h, "Kind", "Engrave");
    if !has_label_containing(&h, "Strategy") {
        click(&mut h, "Operation settings Operation 1");
    }
    crate::ui_e2e::choose_option(&mut h, "Strategy", "Raster");
    let op = h.state().engine.doc.operations.first().expect("operation");
    assert_eq!(op.members, vec![image], "the photo stays a member");
    assert_eq!(
        op.effective_strategy(),
        stencilcraft_doc::Strategy::Raster,
        "the photo operation rasters"
    );

    // Machine ▸ Dry Run: the preview lists the burn moves the operation makes.
    click(&mut h, "Machine");
    click_menu(&mut h, "Dry Run (G-code)");
    h.state_mut().gcode_preview_cache.settle();
    h.run_steps(2);
    let GcodePreviewState::Ready { report, .. } = preview_ready(&h) else {
        panic!("the dry run settles into a preview");
    };
    let lines = g1_lines(&report.text);
    assert!(
        lines.len() > 20,
        "the preview lists the scan lines, got {}",
        lines.len()
    );
}

#[test]
fn uat13_an_open_path_warns_and_the_legend_says_empty() {
    let mut h = boot_path("phase6/fill-open-path.stencilcraft");
    let (text, status) = export_gcode(&mut h);
    assert!(
        status.contains("Fill skipped 1 path(s) with no closed region"),
        "status: {status}"
    );
    assert!(burns(&text).is_empty(), "no burn move: {text}");

    h.state_mut().show_panel(WorkspacePanel::GcodePreview);
    h.run_steps(12);
    h.state_mut().gcode_preview_cache.settle();
    h.run_steps(2);
    let GcodePreviewState::Ready { preview, .. } = preview_ready(&h) else {
        panic!("the preview is ready");
    };
    let rows = legend_rows(&h.state().engine.doc, preview, |_| {
        eframe::egui::Color32::WHITE
    });
    assert!(
        rows.iter().any(|row| row.status.contains("empty")),
        "the legend reports the skipped operation: {rows:?}"
    );

    // A closed region with explicit Fill settings still fills without a warning.
    let mut closed = boot_path("phase6/sweep-fill.stencilcraft");
    let (text, status) = export_gcode(&mut closed);
    assert!(status.contains("exported G-code"), "status: {status}");
    assert!(!burns(&text).is_empty(), "the closed region fills");
    assert!(!status.contains("skipped"), "no path is skipped: {status}");
}

#[test]
fn uat16_the_imported_photo_matches_its_golden() {
    let mut h = boot_path("phase6/raster-photo.stencilcraft");
    let (text, status) = export_gcode(&mut h);
    assert!(status.contains("exported G-code"), "status: {status}");
    let golden = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/phase6/expected/raster-photo.gcode");
    let expected = std::fs::read_to_string(golden).expect("read golden");
    assert_eq!(text, expected, "the photo export matches its golden");
}

/// The reported journey: one Line operation holding a shape and a placed image, then a
/// click on the "Laser · Raster" profile. The operation turns Raster, keeps both members,
/// and the export burns the image's scan lines with no "not burned" warning.
#[test]
fn uat21_a_raster_profile_click_turns_a_line_operation_raster() {
    use stencilcraft_engine::Command;
    use stencilcraft_engine::document::DocumentCommand;

    let mut h = boot_path("phase6/raster-photo.stencilcraft");
    // A Line operation over a shape and the photo, as "Add selection to the operation"
    // leaves it.
    let state = h.state_mut();
    let op = state.engine.doc.operations[0].id;
    let image = state.engine.doc.images[0].id;
    state
        .run_command_result(Command::Document(DocumentCommand::OperationSetKind {
            id: op,
            kind: stencilcraft_doc::OperationKind::Cut,
        }))
        .expect("operation.set-kind");
    state
        .run_command_result(Command::Document(DocumentCommand::OperationAddMembers {
            id: op,
            ids: vec![image],
        }))
        .expect("operation.add-members");
    let first = state.engine.doc.shapes().map(|shape| shape.id).next();
    let shape = match first {
        Some(id) => id,
        None => {
            state.run_command(Command::ShapeAddRect {
                x: 0.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            });
            state
                .engine
                .doc
                .shapes()
                .map(|shape| shape.id)
                .next()
                .expect("a shape")
        }
    };
    state
        .run_command_result(Command::Document(DocumentCommand::OperationAddMembers {
            id: op,
            ids: vec![shape],
        }))
        .expect("operation.add-members");
    // The profile the person clicks: Laser · Raster (Engrave, Raster settings).
    let mut profile = crate::operations::Profile::new(
        5,
        0,
        "Laser · Raster",
        stencilcraft_doc::OperationKind::Engrave,
        "#4fb58a",
    );
    profile.settings = stencilcraft_doc::OperationSettings {
        strategy: Some(stencilcraft_doc::Strategy::Raster),
        raster: Some(stencilcraft_doc::RasterSettings::default()),
        ..Default::default()
    };
    state.prefs.profiles.push(profile);
    let index = state.prefs.profiles.len() - 1;
    state.apply_profile_to_selection(index, &[op]);

    let state = h.state();
    let op = state
        .engine
        .doc
        .operations
        .iter()
        .find(|candidate| candidate.id == op)
        .expect("the operation");
    assert_eq!(
        op.effective_strategy(),
        stencilcraft_doc::Strategy::Raster,
        "the click applies the profile's Raster strategy; status: {}",
        state.status
    );
    let mut members = op.members.clone();
    members.sort_unstable();
    let mut expected = vec![shape, image];
    expected.sort_unstable();
    assert_eq!(members, expected, "the members stay");

    let (text, status) = export_gcode(&mut h);
    assert!(status.contains("exported G-code"), "status: {status}");
    assert!(!status.contains("not burned"), "the image burns: {status}");
    assert!(
        burns(&text).len() > 100,
        "the photo's scan lines are burned: {} moves",
        burns(&text).len()
    );
}
