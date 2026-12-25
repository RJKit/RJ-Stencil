use crate::StencilApp;
use crate::bulk::{BulkKind, SimilarBy};
use crate::operations;
use crate::rows::{GeoKey, Highlight};
use crate::ui_e2e;
use craft_ui::contract::{Scroll, Show as _, ShowContainer as _};
use craft_ui::layout_components::{Row, Stack};
use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use stencilcraft_engine::Command;
use stencilcraft_engine::document::DocumentCommand;
use stencilcraft_ui_egui::layers::UNASSIGNED_GROUP;

pub(crate) type App = Harness<'static, StencilApp>;

/// Steps any settle may spend. `Harness::run` counts frames, not seconds — it steps as
/// fast as the CPU runs them — so a step budget alone is never a wait. [`settle`] spends
/// the first budget without sleeping, then the same budget again in real time at 50 ms a
/// step: 10 s of wall clock for a background job on a slow machine, and still a guard
/// against a job that never lands.
pub(crate) const MAX_SETTLE_STEPS: u64 = 200;

/// Settle the app after an interaction.
///
/// A deterministic settle (a click, a menu, a dialog) finishes inside the first budget
/// and costs no sleeping. When it does not, a background job is still asking for
/// repaints — a preview or an image load — and frames give it no time: `Harness::run`
/// sleeps only for pending images. `try_run_realtime` sleeps `step_dt` after every
/// unsettled frame, so the second budget is wall-clock time. `run` comes last only to
/// fail with the crate's own repaint causes.
pub(crate) fn settle<State>(h: &mut Harness<'_, State>) {
    // The full window requests a redraw on every frame, even at rest.
    if h.ctx
        .data(|data| data.get_temp::<bool>(egui::Id::unique("continuous-window")))
        .unwrap_or(false)
    {
        h.run_steps(6);
        return;
    }
    if h.run_ok().is_some() {
        return;
    }
    if h.try_run_realtime().is_err() {
        h.run();
    }
}

/// Boot the app with the layers panel (geometry + operations) mounted as the
/// only surface. Tall enough that both lists are inside the viewport.
/// A selection of exactly one key, as a click leaves it.
pub(crate) fn one_selection<K: Clone>(key: K) -> craft_behavior::Selection<K> {
    craft_behavior::Selection::new(vec![key.clone()], Some(key.clone()), Some(key))
}

pub(crate) fn boot() -> App {
    let app = StencilApp::new(None);
    let mut h = Harness::builder()
        .with_size([680.0, 800.0])
        .with_step_dt(0.05)
        .with_max_steps(MAX_SETTLE_STEPS)
        .with_context_setup(|ctx| {
            crate::framework::install_headless(ctx).expect("install runtime");
        })
        .build_ui_state(
            |ui, app: &mut StencilApp| {
                Stack::new()
                    .fill()
                    .scroll(Scroll::vertical())
                    .show(ui, |ui, _| {
                        // The split panels each fill the space they are given, so the
                        // harness caps Geometry to keep Operations reachable below it.
                        Stack::new()
                            .room_height(360.0)
                            .show(ui, |ui, _| app.geometry_panel(ui));
                        app.operations_panel(ui);
                        app.operation_overlays(ui);
                    });
            },
            app,
        );
    settle(&mut h);
    h
}

/// Boot the app with the inspector panel mounted as the only surface.
pub(crate) fn boot_inspector() -> App {
    let app = StencilApp::new(None);
    let mut h = Harness::builder()
        .with_size([680.0, 800.0])
        .with_step_dt(0.05)
        .with_max_steps(MAX_SETTLE_STEPS)
        .with_context_setup(|ctx| {
            crate::framework::install_headless(ctx).expect("install runtime");
        })
        .build_ui_state(
            |ui, app: &mut StencilApp| {
                Stack::new()
                    .fill()
                    .scroll(Scroll::vertical())
                    .show(ui, |ui, _| app.inspector_panel(ui));
            },
            app,
        );
    settle(&mut h);
    h
}

/// Boot the app with the geometry/operations list beside the inspector, so a
/// scenario can click a row on one side and assert the other.
pub(crate) fn boot_workspace() -> App {
    let app = StencilApp::new(None);
    let mut h = Harness::builder()
        .with_size([980.0, 800.0])
        .with_step_dt(0.05)
        .with_max_steps(MAX_SETTLE_STEPS)
        .with_context_setup(|ctx| {
            crate::framework::install_headless(ctx).expect("install runtime");
        })
        .build_ui_state(
            |ui, app: &mut StencilApp| {
                Row::new().fill().show(ui, |ui, _| {
                    Stack::new().fill().show(ui, |ui, _| {
                        Stack::new()
                            .room_height(360.0)
                            .scroll(Scroll::vertical())
                            .show(ui, |ui, _| app.geometry_panel(ui));
                        Stack::new()
                            .fill()
                            .scroll(Scroll::vertical())
                            .show(ui, |ui, _| app.operations_panel(ui));
                    });
                    Stack::new()
                        .fill()
                        .scroll(Scroll::vertical())
                        .show(ui, |ui, _| app.inspector_panel(ui));
                });
                app.operation_overlays(ui);
            },
            app,
        );
    settle(&mut h);
    h
}

/// Boot the app with the Profiles panel mounted as the only surface.
pub(crate) fn boot_profiles() -> App {
    let app = StencilApp::new(None);
    let mut h = Harness::builder()
        .with_size([680.0, 800.0])
        .with_step_dt(0.05)
        .with_max_steps(MAX_SETTLE_STEPS)
        .with_context_setup(|ctx| {
            crate::framework::install_headless(ctx).expect("install runtime");
        })
        .build_ui_state(
            |ui, app: &mut StencilApp| {
                Stack::new()
                    .fill()
                    .scroll(Scroll::vertical())
                    .show(ui, |ui, _| app.profiles_panel(ui));
                app.operation_overlays(ui);
            },
            app,
        );
    settle(&mut h);
    h
}

/// Boot with Operations and Profiles stacked: select an operation, then link
/// it to a profile's defaults from the Profiles panel.
pub(crate) fn boot_ops_profiles() -> App {
    let app = StencilApp::new(None);
    let mut h = Harness::builder()
        .with_size([680.0, 900.0])
        .with_step_dt(0.05)
        .with_max_steps(MAX_SETTLE_STEPS)
        .with_context_setup(|ctx| {
            crate::framework::install_headless(ctx).expect("install runtime");
        })
        .build_ui_state(
            |ui, app: &mut StencilApp| {
                Stack::new()
                    .fill()
                    .scroll(Scroll::vertical())
                    .show(ui, |ui, _| {
                        Stack::new()
                            .room_height(600.0)
                            .show(ui, |ui, _| app.operations_panel(ui));
                        app.profiles_panel(ui);
                        app.operation_overlays(ui);
                    });
            },
            app,
        );
    settle(&mut h);
    h
}

/// Boot the app with the menu bar mounted, for menu reachability scenarios.
pub(crate) fn boot_menu() -> App {
    let app = StencilApp::new(None);
    let mut h = Harness::builder()
        .with_size([980.0, 700.0])
        .with_step_dt(0.05)
        .with_max_steps(MAX_SETTLE_STEPS)
        .with_context_setup(|ctx| {
            crate::framework::install_headless(ctx).expect("install runtime");
        })
        .build_ui_state(
            |ui, app: &mut StencilApp| {
                app.top_panel(ui);
            },
            app,
        );
    settle(&mut h);
    h
}

/// Boot the real menu, Operations panel and G-code preview over the fixture at
/// `examples/<name>`: the export and dry-run UAT items drive this surface.
pub(crate) fn boot_path(name: &str) -> App {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples")
        .join(name);
    let mut app = StencilApp::new(None);
    app.open_document(&path.to_string_lossy());
    let mut h = Harness::builder()
        .with_size([1100.0, 1000.0])
        .with_step_dt(0.05)
        .with_max_steps(MAX_SETTLE_STEPS)
        .with_context_setup(|ctx| {
            crate::framework::install_headless(ctx).expect("install runtime");
        })
        .build_ui_state(
            |ui, app: &mut StencilApp| {
                // AppShell normally gives the title bar its own row. Without
                // that constraint it consumes the full harness viewport.
                Stack::new()
                    .room_height(32.0)
                    .show(ui, |ui, _| app.top_panel(ui));
                Stack::new()
                    .fill()
                    .scroll(Scroll::vertical())
                    .show(ui, |ui, _| {
                        Stack::new()
                            .room_height(320.0)
                            .show(ui, |ui, _| app.operations_panel(ui));
                        app.gcode_preview_panel(ui);
                    });
                app.operation_overlays(ui);
            },
            app,
        );
    settle(&mut h);
    h
}

/// Boot the real menu, Geometry and Operations over an empty document: the
/// surface a person meets after File ▸ New…, before they import anything.
pub(crate) fn boot_fresh() -> App {
    let app = StencilApp::new(None);
    let mut h = Harness::builder()
        .with_size([1100.0, 1000.0])
        .with_step_dt(0.05)
        .with_max_steps(MAX_SETTLE_STEPS)
        .with_context_setup(|ctx| {
            crate::framework::install_headless(ctx).expect("install runtime");
        })
        .build_ui_state(
            |ui, app: &mut StencilApp| {
                // AppShell normally gives the title bar its own row. Without
                // that constraint it consumes the full harness viewport.
                Stack::new()
                    .room_height(32.0)
                    .show(ui, |ui, _| app.top_panel(ui));
                Stack::new()
                    .fill()
                    .scroll(Scroll::vertical())
                    .show(ui, |ui, _| {
                        Stack::new()
                            .room_height(360.0)
                            .show(ui, |ui, _| app.geometry_panel(ui));
                        Stack::new()
                            .room_height(320.0)
                            .show(ui, |ui, _| app.operations_panel(ui));
                        app.gcode_preview_panel(ui);
                    });
                app.operation_overlays(ui);
                app.new_document_dialog(ui);
            },
            app,
        );
    settle(&mut h);
    h
}

/// Pick `option` from the `Select` named `label`: click the closed face, then the row.
pub(crate) fn choose_option(h: &mut App, label: &str, option: &str) {
    h.get_by_role_and_label(egui::accesskit::Role::ComboBox, label)
        .click();
    settle(h);
    h.get_by_role_and_label(egui::accesskit::Role::ListBoxOption, option)
        .click();
    settle(h);
    settle(h);
}

pub(crate) fn click(h: &mut App, label: &str) {
    h.get_by_label(label).click();
    settle(h);
    settle(h);
}

/// Menu entries expose both the host `MenuItem` node and its inner button;
/// click the `MenuItem` so a label shared with a row button is unambiguous.
pub(crate) fn click_menu(h: &mut App, label: &str) {
    h.get_by_role_and_label(egui::accesskit::Role::MenuItem, label)
        .click();
    settle(h);
}

/// A raw pointer click at `pos` — list rows and toggle cells only sense real
/// pointer press/release frames, which `Node::click` does not produce.
pub(crate) fn raw_click(h: &mut App, pos: egui::Pos2) {
    h.event(egui::Event::PointerMoved(pos));
    h.event(egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    settle(h);
    h.event(egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    settle(h);
}

/// A right click on the first row containing `needle`: opens the row's context menu.
pub(crate) fn raw_context_click_row_containing(h: &mut App, needle: &str) {
    let pos = h
        .query_all_by_label_contains(needle)
        .find(|n| is_row(n, |l| l.contains(needle)))
        .map(|n| n.rect().center())
        .unwrap_or_else(|| panic!("no row containing {needle:?}"));
    secondary_click(h, pos);
    h.run();
}

fn secondary_click(h: &mut App, pos: egui::Pos2) {
    h.event(egui::Event::PointerMoved(pos));
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(3);
    }
}

/// Click a list row or toggle cell by its accessible label.
pub(crate) fn raw_click_label(h: &mut App, label: &str) {
    let pos = h.get_by_label(label).rect().center();
    raw_click(h, pos);
}

/// Click the first node with `label`; some composites (a `ColorPopover`)
/// expose the same label on the well and its wrapper group.
pub(crate) fn raw_click_first_label(h: &mut App, label: &str) {
    let pos = h
        .query_all_by_label_contains(label)
        .next()
        .map(|n| n.rect().center())
        .unwrap_or_else(|| panic!("no label containing {label:?}"));
    raw_click(h, pos);
}

pub(crate) fn has_label_containing(h: &App, needle: &str) -> bool {
    h.query_all_by_label_contains(needle).next().is_some()
}

/// Double-click the first node whose accessible name contains `needle`.
pub(crate) fn raw_double_click_label_containing(h: &mut App, needle: &str) {
    let pos = h
        .query_all_by_label_contains(needle)
        .next()
        .map(|n| n.rect().center())
        .unwrap_or_else(|| panic!("no label containing {needle:?}"));
    for _ in 0..2 {
        h.event(egui::Event::PointerMoved(pos));
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
        settle(h);
    }
}

/// Double-click the first list row (not a chip or button) whose name contains `needle`.
pub(crate) fn raw_double_click_row_containing(h: &mut App, needle: &str) {
    let pos = h
        .query_all_by_label_contains(needle)
        .find(|n| is_row(n, |l| l.contains(needle)))
        .map(|n| n.rect().center())
        .unwrap_or_else(|| panic!("no row containing {needle:?}"));
    for _ in 0..2 {
        h.event(egui::Event::PointerMoved(pos));
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
        settle(h);
    }
}

/// Click the first list row whose accessible name contains `needle`.
pub(crate) fn raw_click_row_containing(h: &mut App, needle: &str) {
    let pos = h
        .query_all_by_label_contains(needle)
        .find(|n| is_row(n, |l| l.contains(needle)))
        .map(|n| n.rect().center())
        .unwrap_or_else(|| panic!("no row containing {needle:?}"));
    raw_click(h, pos);
}

/// Drag the first row containing `from` onto the first row containing `to`
/// with real pointer events, so the source list starts its `ListDrag`
/// payload and the target panel takes it on release.
pub(crate) fn drag_row_containing(h: &mut App, from: &str, to: &str) {
    drag_row_containing_with(h, from, to, egui::Modifiers::NONE);
}

pub(crate) fn drag_row_containing_with(
    h: &mut App,
    from: &str,
    to: &str,
    modifiers: egui::Modifiers,
) {
    let center = |h: &App, needle: &str| {
        h.query_all_by_label_contains(needle)
            .find(|n| is_row(n, |l| l.contains(needle)))
            .map(|n| n.rect().center())
            .unwrap_or_else(|| panic!("no row containing {needle:?}"))
    };
    let start = center(h, from);
    let end = center(h, to);
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers,
    };
    h.event(egui::Event::ModifiersChanged(modifiers));
    h.event(egui::Event::PointerMoved(start));
    h.event(button(start, true));
    settle(h);
    h.event(egui::Event::PointerMoved(start + (end - start) * 0.5));
    settle(h);
    h.event(egui::Event::PointerMoved(end));
    settle(h);
    h.event(button(end, false));
    settle(h);
    h.event(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
    settle(h);
}

/// `query_by_label` panics on multiple matches, so presence checks go through
/// `query_all`.
pub(crate) fn has(h: &App, label: &str) -> bool {
    h.query_all_by_label(label).next().is_some()
}

/// Rows are `TreeItem` nodes whose accessible name contains the label.
fn is_row(n: &egui_kittest::Node<'_>, matches: impl Fn(&str) -> bool) -> bool {
    let node = n.accesskit_node();
    node.role() == egui::accesskit::Role::TreeItem && node.label().is_some_and(|l| matches(&l))
}

pub(crate) fn has_row_containing(h: &App, needle: &str) -> bool {
    h.query_all_by_label_contains(needle)
        .any(|n| is_row(&n, |l| l.contains(needle)))
}

/// A nested fixture through the public command surface: three rects (the
/// engine's `shape.add-rect` also ensures one Cut operation over them), an
/// "inner" group over shapes 1-2, an "outer" group over inner + shape 3.
pub(crate) fn add_nested_fixture(app: &mut StencilApp) {
    for (x, y) in [(5.0, 5.0), (20.0, 5.0), (40.0, 5.0)] {
        app.run_command(Command::ShapeAddRect {
            x,
            y,
            width: 10.0,
            height: 10.0,
        });
    }
    let inner = match app
        .engine
        .run(Command::Document(DocumentCommand::GroupCreate {
            ids: vec![1, 2],
            groups: vec![],
            name: "inner".to_string(),
        }))
        .expect("group.create inner")
    {
        stencilcraft_engine::Effect::Document(
            stencilcraft_engine::document::DocumentEffect::GroupCreated { id },
        ) => id,
        other => panic!("expected GroupCreated, got {other:?}"),
    };
    let _outer = app
        .engine
        .run(Command::Document(DocumentCommand::GroupCreate {
            ids: vec![3],
            groups: vec![inner],
            name: "outer".to_string(),
        }))
        .expect("group.create outer");
}

/// Expand every group so the nested rows are on screen.
pub(crate) fn expand_all(app: &mut StencilApp) {
    app.open_geo_groups = app
        .engine
        .doc
        .groups
        .iter()
        .map(|g| g.id)
        .chain([UNASSIGNED_GROUP])
        .collect();
}

/// The whole app, dock and all, headless: what the window runs. It repaints
/// continuously, so tests advance a fixed number of frames.
fn boot_app() -> egui_kittest::Harness<'static, StencilApp> {
    let mut h = Harness::builder()
        .with_size([1400.0, 900.0])
        .with_step_dt(0.05)
        .with_context_setup(|ctx| {
            crate::framework::install_headless(ctx).expect("install runtime");
        })
        .build_eframe(|_cc| StencilApp::new(None));
    h.ctx
        .data_mut(|data| data.insert_temp(egui::Id::unique("continuous-window"), true));
    h.run_steps(8);
    h
}

#[test]
fn real_dock_double_click_on_operation_row_highlights() {
    let mut h = boot_app();
    add_nested_fixture(h.state_mut());
    h.state_mut().select_exact([2]);
    h.run_steps(8);
    let name = h.state().engine.doc.operations[0].name.clone();
    let pos = h
        .query_all_by_label_contains(&name)
        .find(|n| is_row(n, |l| l.starts_with(&name)))
        .map(|n| n.rect().center())
        .expect("operation row on screen");
    for _ in 0..2 {
        h.event(egui::Event::PointerMoved(pos));
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
        h.run_steps(3);
    }
    assert!(
        h.state().operation_highlight.is_some(),
        "highlight after double-click in the real dock"
    );
    assert_eq!(h.state().selected_shapes, vec![2], "selection kept");
}

#[test]
fn real_dock_double_click_on_member_row_highlights_only_that_shape() {
    let mut h = boot_app();
    add_nested_fixture(h.state_mut());
    let op_id = h.state().engine.doc.operations[0].id;
    h.state_mut().open_ops.insert(op_id);
    h.run_steps(8);
    let pos = h
        .query_all_by_label_contains("#2 ·")
        .find(|n| is_row(n, |l| l.starts_with("#2 ·")))
        .map(|n| n.rect().center())
        .expect("member row on screen");
    for _ in 0..2 {
        h.event(egui::Event::PointerMoved(pos));
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
        h.run_steps(3);
    }
    assert_eq!(
        h.state().operation_highlight,
        Some(Highlight::Member {
            op: op_id,
            shape: 2
        })
    );
    assert!(h.state().selected_shapes.is_empty());
}

#[test]
fn real_dock_exact_selection_is_not_widened_to_the_group_each_frame() {
    let mut h = boot_app();
    add_nested_fixture(h.state_mut());
    h.state_mut().select_exact([2]);
    h.run_steps(10);
    assert_eq!(h.state().selected_shapes, vec![2]);
}

#[test]
fn real_dock_select_similar_uses_the_geometry_colour_not_the_operation() {
    let mut h = boot_app();
    add_nested_fixture(h.state_mut());
    // Shape 3 sits in a different operation but has the same own colour as shape 1;
    // shape 2 has another colour. Operations play no part in "similar".
    let cut = h.state().engine.doc.operations[0].id;
    h.state_mut()
        .run_command(Command::Document(DocumentCommand::OperationRemoveMembers {
            id: cut,
            ids: vec![3],
        }));
    h.state_mut()
        .run_command(Command::Document(DocumentCommand::OperationCreate {
            name: "engrave".to_string(),
            kind: stencilcraft_doc::OperationKind::Engrave,
            settings: Default::default(),
            color: None,
            icon: None,
            members: vec![3],
        }));
    for (id, hex) in [(1, "#FF0000"), (2, "#00ff00"), (3, "#ff0000")] {
        h.state_mut().run_command(Command::Production(
            stencilcraft_engine::ProductionCommand::SetProduction {
                ids: vec![id],
                operation: None,
                line_color: Some(hex.to_string()),
                fill_color: None,
                material: None,
                send: None,
                clear: Vec::new(),
            },
        ));
    }
    h.state_mut().select_exact([1]);
    h.run_steps(8);
    h.get_by_label("Select similar").click();
    h.run_steps(5);
    h.get_by_role_and_label(egui::accesskit::Role::MenuItem, "Same stroke")
        .click();
    h.run_steps(5);
    let mut picked = h.state().selected_shapes.clone();
    picked.sort_unstable();
    assert_eq!(
        picked,
        vec![1, 3],
        "same own stroke, whatever the operation"
    );

    let before = h.state().engine.doc.operations.len();
    h.get_by_label("New operation from all selected").click();
    h.run_steps(5);
    let ops = &h.state().engine.doc.operations;
    assert_eq!(ops.len(), before + 1);
    let mut members = ops.last().expect("new operation").members.clone();
    members.sort_unstable();
    assert_eq!(members, vec![1, 3]);
}

#[test]
fn select_similar_groups_shapes_without_a_colour_together() {
    let mut app = StencilApp::new(None);
    add_nested_fixture(&mut app);
    app.select_exact([1]);
    app.select_similar(SimilarBy::Stroke);
    let mut picked = app.selected_shapes.clone();
    picked.sort_unstable();
    assert_eq!(picked, vec![1, 2, 3], "no own colour: all alike");
}

#[test]
fn a_new_operation_takes_the_colour_of_the_profile_it_links_to() {
    let mut app = StencilApp::new(None);
    add_nested_fixture(&mut app);
    let cut = app
        .prefs
        .profiles
        .iter()
        .position(|p| p.kind == stencilcraft_doc::OperationKind::Cut)
        .expect("a Cut profile");
    app.prefs.profiles[cut].color = "#ccccff".to_string();
    // No operations left, every shape selected, then a new operation.
    let ids: Vec<u64> = app.engine.doc.operations.iter().map(|op| op.id).collect();
    for id in ids {
        app.run_command(Command::Document(DocumentCommand::OperationDelete { id }));
    }
    app.select_exact([1, 2, 3]);
    app.request_bulk(BulkKind::AllSelected);
    let op = app.engine.doc.operations.last().expect("new operation");
    assert_eq!(op.color.as_deref(), Some("#ccccff"));
    assert!(operations::operation_profile(op, &app.prefs.profiles, &app.detached_ops).is_some());
}

#[test]
fn a_linked_operation_is_shown_in_its_profiles_colour() {
    let mut app = StencilApp::new(None);
    add_nested_fixture(&mut app);
    let cut = app
        .prefs
        .profiles
        .iter()
        .position(|p| p.kind == stencilcraft_doc::OperationKind::Cut)
        .expect("a Cut profile");
    app.prefs.profiles[cut].color = "#ccccff".to_string();
    let lilac = egui::Color32::from_rgb(0xcc, 0xcc, 0xff);
    let op = app.engine.doc.operations[0].clone();
    // The operation carries no colour of its own, yet it is linked to the profile.
    assert!(op.color.is_none());
    assert_eq!(app.operation_colour(&op), lilac);
    assert!(
        app.linked_operation_colours()
            .iter()
            .any(|(id, colour)| *id == op.id && *colour == lilac),
        "the canvas is told to draw it in the profile's colour"
    );
    // Unlinking returns it to its own colour.
    app.detached_ops.insert(op.id);
    assert_ne!(app.operation_colour(&op), lilac);
    assert!(app.linked_operation_colours().is_empty());
}

#[test]
fn nested_fixture_shows_groups_in_the_geometry_panel() {
    let mut h = boot();
    add_nested_fixture(h.state_mut());
    expand_all(h.state_mut());
    settle(&mut h);

    assert!(
        has_row_containing(&h, "outer"),
        "outer group row is on screen"
    );
    assert!(
        has_row_containing(&h, "inner"),
        "nested group row is on screen"
    );
    assert!(
        has_row_containing(&h, "#1"),
        "member shape row is on screen"
    );
    assert!(
        has_row_containing(&h, "Layer 0"),
        "the Layer 0 leaf is on screen"
    );
    // Groups live only in Document.groups — never as layers or operations.
    assert_eq!(h.state().engine.doc.groups.len(), 2);
}

#[test]
fn clicking_a_shape_row_deep_selects_it_on_the_canvas() {
    let mut h = boot();
    add_nested_fixture(h.state_mut());
    expand_all(h.state_mut());
    settle(&mut h);

    raw_click_label(&mut h, "#2");
    assert_eq!(
        h.state().selected_shapes,
        vec![2],
        "click selects the shape"
    );

    // Clicking a group row deep-selects every shape it holds.
    raw_click_label(&mut h, "inner, 2 shapes");
    let mut selected = h.state().selected_shapes.clone();
    selected.sort_unstable();
    assert_eq!(
        selected,
        vec![1, 2],
        "a group click deep-selects its members"
    );
}

#[test]
fn bulk_over_threshold_asks_first_and_continues() {
    let mut h = boot();
    add_nested_fixture(h.state_mut());
    h.state_mut().prefs.bulk_confirm_threshold = 2;
    h.state_mut().select_exact([1, 2, 3]);
    settle(&mut h);
    let before = h.state().engine.doc.operations.len();

    click(&mut h, "More new operation actions");
    click_menu(&mut h, "New operation: each selected");

    // 3 shapes > threshold 2: the confirm gate is up, nothing created yet.
    assert!(
        has_label_containing(&h, "Create 3 operations?"),
        "the confirm dialog is on screen"
    );
    assert_eq!(
        h.state().engine.doc.operations.len(),
        before,
        "nothing created yet"
    );

    click(&mut h, "Continue");

    let ops = &h.state().engine.doc.operations;
    assert_eq!(
        ops.len(),
        before + 3,
        "each selected shape got its own operation"
    );
    assert_eq!(ops[before].members, vec![1]);
    assert_eq!(ops[before + 1].members, vec![2]);
    assert_eq!(ops[before + 2].members, vec![3]);
}

#[test]
fn bulk_under_threshold_creates_without_asking() {
    let mut h = boot();
    add_nested_fixture(h.state_mut());
    h.state_mut().select_exact([1, 2]);
    settle(&mut h);
    let before = h.state().engine.doc.operations.len();

    click(&mut h, "New operation from all selected");

    assert!(
        !has(&h, "operations?"),
        "no confirm gate under the threshold"
    );
    let ops = &h.state().engine.doc.operations;
    assert_eq!(ops.len(), before + 1);
    assert_eq!(ops.last().expect("new op").members, vec![1, 2]);
}

#[test]
fn double_clicking_a_member_row_highlights_the_shape() {
    let mut h = boot();
    add_nested_fixture(h.state_mut());
    let op_id = h.state().engine.doc.operations[0].id;
    h.state_mut().open_ops.insert(op_id);
    settle(&mut h);
    let pos = h
        .query_all_by_label_contains("#2 ·")
        .next()
        .expect("member row")
        .rect()
        .center();
    for _ in 0..2 {
        h.event(egui::Event::PointerMoved(pos));
        for pressed in [true, false] {
            h.event(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
        settle(&mut h);
    }

    assert!(
        h.state().selected_shapes.is_empty(),
        "a double-click never selects the shape"
    );
    assert_eq!(
        h.state().operation_highlight,
        Some(Highlight::Member {
            op: op_id,
            shape: 2
        }),
        "double-clicking a member row highlights that shape"
    );
}

#[test]
fn group_and_ungroup_dispatch_engine_commands() {
    let mut h = boot();
    add_nested_fixture(h.state_mut());
    h.state_mut().geo_selection = ui_e2e::one_selection(GeoKey::Group(2));
    settle(&mut h);

    click(&mut h, "Ungroup selected");

    let doc = &h.state().engine.doc;
    assert!(
        doc.groups.iter().all(|g| g.id != 2),
        "inner group was dissolved through GroupUngroup"
    );
    assert_eq!(doc.groups.len(), 1);
}

#[test]
fn tag_overflow_removes_membership() {
    let mut h = boot();
    add_nested_fixture(h.state_mut());
    expand_all(h.state_mut());
    h.state_mut().set_selection([1, 2, 3]);
    settle(&mut h);
    // Create a second operation from the plus button, not a geometry hammer.
    click(&mut h, "New operation from all selected");
    let op = h.state().engine.doc.operations.last().expect("op").clone();

    click(&mut h, &format!("{} operation on #1", op.name));
    click_menu(&mut h, &format!("Remove #1 from {}", op.name));

    let doc = &h.state().engine.doc;
    let mut members = doc.operations.last().unwrap().members.clone();
    members.sort_unstable();
    assert_eq!(
        members,
        vec![2, 3],
        "membership removed via the overflow menu"
    );
}

fn boot_starter() -> egui_kittest::Harness<'static, StencilApp> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/starter.stencilcraft"
    );
    let mut h = Harness::builder()
        .with_size([1400.0, 900.0])
        .with_step_dt(0.05)
        .with_context_setup(|ctx| {
            crate::framework::install_headless(ctx).expect("install runtime");
        })
        .build_eframe(|_cc| StencilApp::new(Some(path)));
    h.ctx
        .data_mut(|data| data.insert_temp(egui::Id::unique("continuous-window"), true));
    h.run_steps(8);
    h
}

#[test]
fn text_tool_requests_a_text_cursor_only_over_the_canvas() {
    let mut h = boot_starter();
    h.state_mut().active_tool = crate::ActiveTool::Text;
    h.event(egui::Event::PointerMoved(egui::pos2(450.0, 350.0)));
    h.run_steps(3);
    assert_eq!(
        h.output().platform_output.cursor_icon,
        egui::CursorIcon::Text
    );

    h.event(egui::Event::PointerMoved(egui::pos2(5.0, 5.0)));
    h.run_steps(3);
    assert_ne!(
        h.output().platform_output.cursor_icon,
        egui::CursorIcon::Text
    );
}

#[test]
fn real_dock_gcode_preview_shows_legend_rows_and_overlay_paths() {
    let mut h = boot_starter();
    h.state_mut()
        .show_panel(crate::WorkspacePanel::GcodePreview);
    h.run_steps(12);
    h.state_mut().gcode_preview_cache.settle();
    h.run_steps(2);
    assert!(
        h.query_all_by_label_contains("G-code Preview").count() >= 1,
        "preview panel mounted"
    );
    assert!(
        h.query_all_by_label_contains("Laser (Line)").count() >= 1,
        "legend row for the cut operation"
    );
    let doc = h.state().engine.doc.clone();
    let ctx = h.ctx.clone();
    let (overlay, _rasters) = h.state_mut().gcode_preview_overlay(&doc, &ctx);
    assert!(!overlay.is_empty(), "overlay builder yields paths");
    assert!(
        overlay.iter().any(|path| path.points.len() >= 2),
        "overlay paths have drawable points"
    );
    let painted = h
        .output()
        .shapes
        .iter()
        .filter(|clipped| matches!(clipped.shape, egui::Shape::Path(_)))
        .count();
    assert!(painted > 0, "the canvas paints path shapes");
    let scrim = h
        .output()
        .shapes
        .iter()
        .any(|clipped| match &clipped.shape {
            egui::Shape::Rect(rect) => {
                rect.fill.a() > 0 && rect.fill.a() < 255 && rect.rect.width() > 800.0
            }
            _ => false,
        });
    assert!(scrim, "an open preview dims the document with a scrim");

    let action = craft_behavior::dock::Action::close(crate::WorkspacePanel::GcodePreview);
    let _ = std::sync::Arc::make_mut(&mut h.state_mut().workspace).apply(
        action,
        false,
        crate::panel_permissions,
    );
    h.run_steps(12);
    let scrim_after = h
        .output()
        .shapes
        .iter()
        .any(|clipped| match &clipped.shape {
            egui::Shape::Rect(rect) => {
                rect.fill.a() > 0 && rect.fill.a() < 255 && rect.rect.width() > 800.0
            }
            _ => false,
        });
    assert!(!scrim_after, "closing the preview removes the dim scrim");
}

#[test]
fn a_just_imported_image_row_drags_onto_its_operation() {
    use crate::pickers::{Pick, Picker};

    let asset = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/phase6/assets/cat-photo.png");
    let mut h = boot_app();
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
    let row = h.state().engine.doc.images[0].name.clone();
    h.state_mut().sync_geometry_with_selection();
    assert!(has_row_containing(&h, &row), "the photo has a geometry row");

    click(&mut h, "New operation from all selected");
    h.run_steps(8);
    let op = h
        .state()
        .engine
        .doc
        .operations
        .first()
        .map(|operation| operation.id)
        .expect("the operation exists");
    h.state_mut()
        .run_command(stencilcraft_engine::Command::Document(
            stencilcraft_engine::document::DocumentCommand::OperationRename {
                id: op,
                name: "Raster Photo".to_string(),
            },
        ));
    h.state_mut()
        .run_command(stencilcraft_engine::Command::Document(
            stencilcraft_engine::document::DocumentCommand::OperationRemoveMembers {
                id: op,
                ids: vec![image],
            },
        ));
    h.run_steps(8);

    // No click on the row first: the person drags straight from the imported photo's row,
    // which is not in the app's selection after the operation took the image.
    drag_row_containing(&mut h, &row, "Raster Photo");
    h.run_steps(8);

    assert_eq!(
        h.state()
            .engine
            .doc
            .operations
            .iter()
            .find(|operation| operation.id == op)
            .map(|operation| operation.members.clone()),
        Some(vec![image]),
        "the image row drags onto the operation it was imported for"
    );
}

/// A placed image is an operation member like a shape, so its Geometry row carries the same
/// operation tag, and the tag's menu removes it again.
#[test]
fn an_image_row_carries_its_operation_tag_like_a_shape_row() {
    use crate::pickers::{Pick, Picker};

    let asset = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/phase6/assets/cat-photo.png");
    let mut h = boot_app();
    h.state_mut().picker = Picker::scripted([Pick::Path(asset)]);
    click(&mut h, "File");
    click_menu(&mut h, "Import");
    click_menu(&mut h, "Image…");
    let image = h.state().engine.doc.images[0].id;
    h.state_mut().sync_geometry_with_selection();
    click(&mut h, "New operation from all selected");
    h.run_steps(8);
    let op = h
        .state()
        .engine
        .doc
        .operations
        .first()
        .expect("operation")
        .clone();
    assert!(op.members.contains(&image), "the operation holds the image");

    let row = h.state().engine.doc.images[0].name.clone();
    click(&mut h, &format!("{} operation on {row}", op.name));
    click_menu(&mut h, &format!("Remove #{image} from {}", op.name));

    assert!(
        !h.state().engine.doc.operations[0].members.contains(&image),
        "the image row's tag menu removes the image from the operation"
    );
}

/// The same drop on the real docked Geometry and Operations panels a person uses.
#[test]
fn real_dock_an_image_row_drags_onto_an_operation() {
    let mut h = boot_app();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/phase6/raster-photo.stencilcraft");
    h.state_mut().open_document(&path.to_string_lossy());
    h.state_mut()
        .open_geo_groups
        .insert(stencilcraft_ui_egui::layers::UNASSIGNED_GROUP);
    h.run_steps(10);

    let image = h.state().engine.doc.images[0].id;
    let op = h.state().engine.doc.operations[0].id;
    h.state_mut()
        .run_command(stencilcraft_engine::Command::Document(
            stencilcraft_engine::document::DocumentCommand::OperationRename {
                id: op,
                name: "Raster Photo".to_string(),
            },
        ));
    h.state_mut()
        .run_command(stencilcraft_engine::Command::Document(
            stencilcraft_engine::document::DocumentCommand::OperationRemoveMembers {
                id: op,
                ids: vec![image],
            },
        ));
    h.run_steps(10);
    assert!(
        has_row_containing(&h, "cat-photo.png"),
        "image row on screen"
    );
    assert!(
        has_row_containing(&h, "Raster Photo"),
        "operation row on screen"
    );

    // The dock repaints forever (its shell requests one every frame), so drive the drag
    // with fixed steps instead of the settle-based helper.
    let center = |h: &App, needle: &str| {
        h.query_all_by_label_contains(needle)
            .find(|n| is_row(n, |l| l.contains(needle)))
            .map(|n| n.rect().center())
            .unwrap_or_else(|| panic!("no row containing {needle:?}"))
    };
    let start = center(&h, "cat-photo.png");
    let end = center(&h, "Raster Photo");
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    h.event(egui::Event::PointerMoved(start));
    h.event(button(start, true));
    h.run_steps(2);
    h.event(egui::Event::PointerMoved(start + (end - start) * 0.5));
    h.run_steps(2);
    h.event(egui::Event::PointerMoved(end));
    h.run_steps(2);
    h.event(button(end, false));
    h.run_steps(6);

    assert_eq!(
        h.state()
            .engine
            .doc
            .operations
            .iter()
            .find(|operation| operation.id == op)
            .map(|operation| operation.members.clone()),
        Some(vec![image]),
        "the docked panels take the image drop"
    );
}

/// The human gesture: click the photo's Geometry row (which selects the placed image), then
/// drag that row onto the operation. The row must be draggable *after* it is selected, not
/// only on a press that starts from an unselected row.
#[test]
fn dragging_a_selected_image_row_onto_an_operation_adds_it() {
    let mut h = boot();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/phase6/raster-photo.stencilcraft");
    h.state_mut().open_document(&path.to_string_lossy());
    h.state_mut()
        .open_geo_groups
        .insert(stencilcraft_ui_egui::layers::UNASSIGNED_GROUP);
    h.run_steps(10);

    let image = h
        .state()
        .engine
        .doc
        .images
        .first()
        .map(|image| image.id)
        .expect("the fixture holds a placed image");
    let op = h
        .state()
        .engine
        .doc
        .operations
        .first()
        .map(|operation| operation.id)
        .expect("the fixture holds an operation");
    h.state_mut()
        .run_command(stencilcraft_engine::Command::Document(
            stencilcraft_engine::document::DocumentCommand::OperationRemoveMembers {
                id: op,
                ids: vec![image],
            },
        ));
    h.run_steps(10);
    assert!(
        has_row_containing(&h, "cat-photo.png"),
        "the image row is on screen"
    );

    raw_click_row_containing(&mut h, "cat-photo.png");
    h.run_steps(10);
    assert_eq!(
        h.state().selected_image,
        Some(image),
        "clicking the image row selects the placed image"
    );

    drag_row_containing(&mut h, "cat-photo.png", "cat photo");
    h.run_steps(10);

    assert_eq!(
        h.state()
            .engine
            .doc
            .operations
            .iter()
            .find(|operation| operation.id == op)
            .map(|operation| operation.members.clone()),
        Some(vec![image]),
        "the selected image row drags onto the operation like a shape row"
    );
}

#[test]
#[ignore = "writes PNGs; run explicitly to inspect the UI"]
fn capture_e2e_screens() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/e2e-screens");
    std::fs::create_dir_all(&dir).unwrap();
    for (name, mut harness) in [
        ("shell", boot_app()),
        ("workspace", boot_workspace()),
        ("profiles", boot_profiles()),
    ] {
        let image = harness.render().expect("offscreen render");
        image
            .save(dir.join(format!("{name}.png")))
            .expect("write png");
    }
}

#[test]
fn dragging_an_imported_photo_to_an_existing_cut_keeps_the_shape() {
    use crate::pickers::{Pick, Picker};
    let asset = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/phase6/assets/cat-photo.png");
    let mut h = boot_fresh();
    h.state_mut().picker = Picker::scripted([Pick::Path(asset)]);
    click(&mut h, "File");
    click_menu(&mut h, "Import");
    click_menu(&mut h, "Image…");
    let image = h.state().engine.doc.images[0].id;
    let row = h.state().engine.doc.images[0].name.clone();
    h.state_mut().sync_geometry_with_selection();
    h.state_mut()
        .run_command(stencilcraft_engine::Command::ShapeAddRect {
            x: 10.0,
            y: 10.0,
            width: 20.0,
            height: 20.0,
        });
    let target = h
        .state()
        .engine
        .doc
        .operations
        .first()
        .map(|o| o.id)
        .expect("the rect makes a Cut operation");
    h.state_mut()
        .run_command(stencilcraft_engine::Command::Document(
            stencilcraft_engine::document::DocumentCommand::OperationRename {
                id: target,
                name: "Target".to_string(),
            },
        ));
    let shape = h.state().engine.doc.shapes().next().expect("rectangle").id;
    h.state_mut().show_panel(crate::WorkspacePanel::Operations);
    h.state_mut().show_panel(crate::WorkspacePanel::Geometry);
    h.state_mut()
        .open_geo_groups
        .insert(stencilcraft_ui_egui::layers::UNASSIGNED_GROUP);
    h.run_steps(10);
    assert!(has_row_containing(&h, &row), "image row {row:?}");
    assert!(has_row_containing(&h, "Target"), "target row");
    drag_row_containing(&mut h, &row, "Target");
    h.run_steps(10);
    let members = &h
        .state()
        .engine
        .doc
        .operations
        .iter()
        .find(|op| op.id == target)
        .expect("target operation")
        .members;
    assert!(members.contains(&shape), "the rectangle stays in the cut");
    assert!(members.contains(&image), "the imported image joins the cut");
}

/// A background job that outlives the frame budget must still be waited for. Frames run
/// in milliseconds, so a bare `Harness::run` here panics at `MAX_SETTLE_STEPS` before the
/// worker clears its flag; only the real-time tier finishes this.
#[test]
fn settle_waits_out_a_worker_that_outlives_the_frame_budget() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;
    let busy = Arc::new(AtomicBool::new(true));
    let worker_flag = Arc::clone(&busy);
    let observed = Arc::clone(&busy);
    let worker = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(500));
        worker_flag.store(false, Ordering::SeqCst);
    });
    let mut h = Harness::builder()
        .with_step_dt(0.05)
        .with_max_steps(MAX_SETTLE_STEPS)
        .with_context_setup(|ctx| {
            crate::framework::install_headless(ctx).expect("install runtime");
        })
        .build_ui(move |ui| {
            let _ = craft_ui::display::Text::new("preview").show(ui);
            if busy.load(Ordering::SeqCst) {
                craft_ui::runtime::frame::request_repaint(ui.ctx());
            }
        });
    settle(&mut h);
    let settled = !observed.load(Ordering::SeqCst);
    assert!(worker.join().is_ok(), "the worker thread panicked");
    assert!(
        settled,
        "settle returned while preview worker was still busy"
    );
}

#[test]
fn canvas_context_menus_follow_the_tool_and_close_after_activation_or_escape() {
    use egui::accesskit::Role;
    let mut h = boot_starter();
    let at = h
        .state()
        .view
        .world_to_screen(stencilcraft_geom::Point::new(5., 5.));
    secondary_click(&mut h, at);
    h.run_steps(4);
    h.get_by_role_and_label(Role::MenuItem, "Select All")
        .click();
    h.run_steps(5);
    assert_eq!(h.state().selected_shapes.len(), 3);
    assert!(
        h.query_by_role_and_label(Role::MenuItem, "Select All")
            .is_none()
    );
    h.state_mut().select_exact([1]);
    h.state_mut().active_tool = crate::ActiveTool::DirectSelect;
    h.run_steps(5);
    secondary_click(&mut h, at);
    h.run_steps(4);
    let delete = h.get_by_role_and_label(Role::MenuItem, "Delete Point");
    assert!(delete.accesskit_node().is_disabled());
    assert!(
        h.query_by_role_and_label(Role::MenuItem, "Paste in Back")
            .is_none(),
        "the shape menu would cover the point menu"
    );
    h.key_press(egui::Key::Escape);
    h.run_steps(10);
    assert!(
        h.query_by_role_and_label(Role::MenuItem, "Delete Point")
            .is_none()
    );
}

#[test]
fn right_clicking_a_corner_can_delete_the_point() {
    use egui::accesskit::Role;
    let mut h = boot_starter();
    h.state_mut().select_exact([1]);
    h.state_mut().active_tool = crate::ActiveTool::DirectSelect;
    h.run_steps(5);
    // A menu item in the accessibility tree can still be hidden under another popup.
    // Activate the visible item with a pointer and check the resulting geometry.
    let corner = h
        .state()
        .view
        .world_to_screen(stencilcraft_geom::Point::new(10., 10.));
    secondary_click(&mut h, corner);
    h.run_steps(4);
    let delete = h.get_by_role_and_label(Role::MenuItem, "Delete Point");
    assert!(!delete.accesskit_node().is_disabled());
    delete.click();
    h.run_steps(5);
    let path = &h.state().engine.doc.get_shape(1).unwrap().path;
    assert_eq!(
        stencilcraft_ui_egui::bezpath_to_edit_subpaths(path)[0]
            .knots
            .len(),
        3
    );
}

/// Paint a single overlay without the document underneath it.
fn overlay_paths(
    mut paint: impl FnMut(
        &egui::Ui,
        &crate::framework::CanvasInput,
        &craft_ui::primitives::ContentPainterCx<'_>,
    ),
) -> Vec<egui::epaint::PathShape> {
    let ctx = egui::Context::default();
    crate::framework::install_headless(&ctx).unwrap();
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        let gesture = crate::framework::CanvasInput::new(
            &ui.response(),
            craft_ui::runtime::pointer::frame(ui.ctx()),
            None,
            false,
        );
        let env = craft_ui::runtime::env::Env::of(ui);
        let painter = craft_ui::primitives::ContentPainterCx::new(
            ui.painter().clone(),
            &env,
            craft_ui::style::Ink::OnPanel,
        );
        paint(ui, &gesture, &painter);
    });
    output.textures_delta.clear();
    output
        .shapes
        .into_iter()
        .filter_map(|shape| match shape.shape {
            egui::Shape::Path(path) => Some(path),
            _ => None,
        })
        .collect()
}

#[test]
fn pixscan_connects_picked_corners_and_closes_only_after_the_fourth() {
    use stencilcraft_geom::Point;
    let mut app = StencilApp::new(None);
    let mut screen = Vec::new();
    for point in [
        Point::new(5., 4.),
        Point::new(80., 7.),
        Point::new(78., 60.),
        Point::new(2., 58.),
    ] {
        app.pixscan.corners.push(point);
        screen.push(app.view.world_to_screen(point));
        let paths = overlay_paths(|ui, gesture, painter| {
            app.pixscan_canvas(ui, gesture, painter);
        });
        if screen.len() == 1 {
            assert!(paths.is_empty());
        } else {
            let outline = paths
                .iter()
                .find(|path| path.points == screen)
                .expect("outline through the picked corners");
            assert_eq!(outline.closed, screen.len() == 4);
        }
    }
}

#[test]
fn brush_preview_tracks_the_diameter_at_the_current_zoom() {
    use stencilcraft_geom::Point;
    let mut app = StencilApp::new(None);
    let points = vec![
        Point::new(4., 5.),
        Point::new(20., 7.),
        Point::new(22., 14.),
    ];
    app.erase_colour.picking = true;
    app.erase_colour.brush = true;
    app.erase_colour.stroke = Some((1, points.clone()));
    for zoom in [2., 5.] {
        app.view.zoom = zoom;
        let screen: Vec<_> = points
            .iter()
            .map(|&p| app.view.world_to_screen(p))
            .collect();
        let paths = overlay_paths(|ui, gesture, painter| {
            app.erase_colour_canvas(ui, gesture, painter);
        });
        let brush = paths
            .iter()
            .find(|path| path.points == screen)
            .expect("brush stroke");
        assert!(!brush.closed);
        assert_eq!(brush.stroke.width, app.erase_colour.brush_mm as f32 * zoom);
    }
}

fn press_chord(h: &mut App, mods: craft_keymap::Mods, key: craft_keymap::Key) {
    let platform = craft_keymap::egui::platform(&h.ctx);
    let (egui_key, modifiers) = craft_keymap::Chord::new(mods, key).to_egui_input(platform);
    h.event(egui::Event::Key {
        key: egui_key,
        physical_key: Some(egui_key),
        pressed: true,
        repeat: false,
        modifiers,
    });
    h.run_steps(2);
    h.event(egui::Event::Key {
        key: egui_key,
        physical_key: Some(egui_key),
        pressed: false,
        repeat: false,
        modifiers,
    });
    h.run_steps(4);
}

fn click_at(h: &mut App, pos: egui::Pos2) {
    h.event(egui::Event::PointerMoved(pos));
    h.run_steps(1);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(1);
    }
    h.run_steps(3);
}

fn options_width_field_center(h: &App) -> egui::Pos2 {
    h.query_all_by_label("W")
        .find(|node| {
            matches!(
                node.accesskit_node().role(),
                egui::accesskit::Role::TextInput | egui::accesskit::Role::SpinButton
            )
        })
        .expect("options bar W number field")
        .rect()
        .center()
}

fn selected_width(app: &StencilApp) -> f64 {
    use stencilcraft_geom::Shape as _;
    let id = app.selected_shapes[0];
    app.engine
        .doc
        .get_shape(id)
        .expect("selected shape")
        .path
        .bounding_box()
        .width()
}

#[test]
fn cmd_z_and_cmd_shift_z_work_after_committing_a_number_field() {
    use craft_keymap::{Key, Mods};
    let mut h = boot_app();
    h.state_mut().run_command(Command::ShapeAddRect {
        x: 10.0,
        y: 10.0,
        width: 40.0,
        height: 30.0,
    });
    h.state_mut().select_latest_shape();
    h.run_steps(6);
    assert_eq!(h.state().engine.undo_labels().len(), 1);
    assert!((selected_width(h.state()) - 40.0).abs() < 1e-3);

    let field_pos = options_width_field_center(&h);
    click_at(&mut h, field_pos);
    press_chord(&mut h, Mods::CMD, Key::A);
    h.event(egui::Event::Text("80".to_string()));
    h.run_steps(2);
    press_chord(&mut h, Mods::NONE, Key::Enter);
    assert!((selected_width(h.state()) - 80.0).abs() < 1e-3);
    assert_eq!(h.state().engine.undo_labels().len(), 2);
    assert!(
        crate::framework::editing_text(&h.ctx),
        "field keeps focus after Enter"
    );

    press_chord(&mut h, Mods::CMD, Key::Z);
    assert!(
        (selected_width(h.state()) - 40.0).abs() < 1e-3,
        "Cmd+Z reverts width after Enter"
    );
    assert_eq!(h.state().engine.undo_labels().len(), 1);
    assert_eq!(h.state().engine.redo_labels().len(), 1);

    let cmd_shift = Mods {
        shift: true,
        ..Mods::CMD
    };
    press_chord(&mut h, cmd_shift, Key::Z);
    assert!(
        (selected_width(h.state()) - 80.0).abs() < 1e-3,
        "Cmd+Shift+Z restores width"
    );
    assert_eq!(h.state().engine.undo_labels().len(), 2);
    assert!(h.state().engine.redo_labels().is_empty());

    // Stepping with Up arrow commits a change while keeping focus.
    press_chord(&mut h, Mods::NONE, Key::Up);
    let stepped = selected_width(h.state());
    assert!(stepped > 80.0, "Up arrow steps width: {stepped}");
    assert_eq!(h.state().engine.undo_labels().len(), 3);

    press_chord(&mut h, Mods::CMD, Key::Z);
    assert!((selected_width(h.state()) - 80.0).abs() < 1e-3);
    assert_eq!(h.state().engine.undo_labels().len(), 2);
    assert_eq!(h.state().engine.redo_labels().len(), 1);

    press_chord(&mut h, cmd_shift, Key::Z);
    assert!((selected_width(h.state()) - stepped).abs() < 1e-3);
    assert_eq!(h.state().engine.undo_labels().len(), 3);
    assert!(h.state().engine.redo_labels().is_empty());
}

#[test]
fn cmd_z_and_cmd_shift_z_work_with_a_floating_panel_open() {
    use craft_behavior::dock::Action;
    use craft_keymap::{Key, Mods};
    let mut h = boot_app();
    for x in [10.0, 60.0] {
        h.state_mut().run_command(Command::ShapeAddRect {
            x,
            y: 10.0,
            width: 30.0,
            height: 20.0,
        });
    }
    h.state_mut()
        .handle_menu_action(crate::TopMenuAction::ShowPanel(
            crate::WorkspacePanel::History,
        ));
    std::sync::Arc::make_mut(&mut h.state_mut().workspace)
        .apply(
            Action::float(
                crate::WorkspacePanel::History,
                egui::Rect::from_min_size(egui::pos2(420.0, 140.0), egui::vec2(280.0, 320.0)),
            ),
            false,
            crate::panel_permissions,
        )
        .expect("float History panel");
    h.run_steps(8);
    assert!(
        craft_ui::runtime::overlay::any_open(&h.ctx, craft_ui::runtime::overlay::OpenFilter::Keys),
        "floating panel registers as a key-taking overlay"
    );

    press_chord(&mut h, Mods::CMD, Key::Z);
    assert_eq!(h.state().engine.doc.shape_count(), 1);
    assert_eq!(h.state().engine.undo_labels().len(), 1);
    assert_eq!(h.state().engine.redo_labels().len(), 1);

    let cmd_shift = Mods {
        shift: true,
        ..Mods::CMD
    };
    press_chord(&mut h, cmd_shift, Key::Z);
    assert_eq!(h.state().engine.doc.shape_count(), 2);
    assert_eq!(h.state().engine.undo_labels().len(), 2);
    assert!(h.state().engine.redo_labels().is_empty());
}

#[test]
fn cmd_z_and_cmd_shift_z_on_macos_native_menu_step_once_and_work_from_fields() {
    use craft_keymap::{Chord, Key, Mods};
    use std::sync::{Arc, Mutex};

    struct MockMacMenu {
        events: Arc<Mutex<Vec<craft_menu::Event>>>,
        synced: Arc<Mutex<Option<craft_menu::MenuBar>>>,
    }

    impl craft_menu::Backend for MockMacMenu {
        fn sync(&mut self, bar: &craft_menu::MenuBar) {
            *self.synced.lock().unwrap() = Some(bar.clone());
        }

        fn drain(&mut self) -> Vec<craft_menu::Event> {
            std::mem::take(&mut *self.events.lock().unwrap())
        }

        fn attach(&mut self, _dispatch: craft_menu::Dispatch) {}
    }

    let events = Arc::new(Mutex::new(Vec::new()));
    let synced = Arc::new(Mutex::new(None));
    let mut h = boot_app();
    h.ctx.set_os(egui::os::OperatingSystem::Mac);
    let state = crate::menus::native::State::with_backend(
        h.state(),
        &h.ctx,
        Box::new(MockMacMenu {
            events: Arc::clone(&events),
            synced: Arc::clone(&synced),
        }),
    );
    h.state_mut().set_native_menu_for_test(state);

    for x in [10.0, 60.0] {
        h.state_mut().run_command(Command::ShapeAddRect {
            x,
            y: 10.0,
            width: 40.0,
            height: 30.0,
        });
    }
    h.state_mut().select_latest_shape();
    h.run_steps(6);

    let cmd_z = Chord::new(Mods::CMD, Key::Z);
    let cmd_shift_z = Chord::new(
        Mods {
            shift: true,
            ..Mods::CMD
        },
        Key::Z,
    );

    let item_enabled = |label: &str| {
        synced
            .lock()
            .unwrap()
            .as_ref()
            .expect("native menu synced")
            .items()
            .into_iter()
            .find(|item| item.label == label)
            .map(|item| item.enabled)
    };
    assert_eq!(item_enabled("Undo"), Some(true));
    assert_eq!(item_enabled("Redo"), Some(false));

    // Unfocused: AppKit key equivalent steps once (never double-undoes).
    events.lock().unwrap().push(craft_menu::Event::Key(cmd_z));
    h.run_steps(6);
    assert_eq!(h.state().engine.doc.shape_count(), 1);
    assert_eq!(h.state().engine.undo_labels().len(), 1);
    assert_eq!(h.state().engine.redo_labels().len(), 1);
    assert_eq!(item_enabled("Undo"), Some(true));
    assert_eq!(item_enabled("Redo"), Some(true));

    events
        .lock()
        .unwrap()
        .push(craft_menu::Event::Key(cmd_shift_z));
    h.run_steps(6);
    assert_eq!(h.state().engine.doc.shape_count(), 2);
    assert_eq!(h.state().engine.undo_labels().len(), 2);
    assert!(h.state().engine.redo_labels().is_empty());

    // Focused NumberField after Enter: key equivalents and menu clicks (Event::Tap) both work.
    h.state_mut().select_latest_shape();
    h.run_steps(4);
    let field_pos = options_width_field_center(&h);
    click_at(&mut h, field_pos);
    press_chord(&mut h, Mods::CMD, Key::A);
    h.event(egui::Event::Text("80".to_string()));
    h.run_steps(2);
    press_chord(&mut h, Mods::NONE, Key::Enter);
    assert!((selected_width(h.state()) - 80.0).abs() < 1e-3);
    assert_eq!(h.state().engine.undo_labels().len(), 3);

    events.lock().unwrap().push(craft_menu::Event::Key(cmd_z));
    h.run_steps(6);
    assert!((selected_width(h.state()) - 40.0).abs() < 1e-3);
    assert_eq!(h.state().engine.undo_labels().len(), 2);
    assert_eq!(h.state().engine.redo_labels().len(), 1);

    events
        .lock()
        .unwrap()
        .push(craft_menu::Event::Key(cmd_shift_z));
    h.run_steps(6);
    assert!((selected_width(h.state()) - 80.0).abs() < 1e-3);
    assert_eq!(h.state().engine.undo_labels().len(), 3);
    assert!(h.state().engine.redo_labels().is_empty());

    events.lock().unwrap().push(craft_menu::Event::Tap(cmd_z));
    h.run_steps(6);
    assert!((selected_width(h.state()) - 40.0).abs() < 1e-3);
    assert_eq!(h.state().engine.undo_labels().len(), 2);

    events
        .lock()
        .unwrap()
        .push(craft_menu::Event::Tap(cmd_shift_z));
    h.run_steps(6);
    assert!((selected_width(h.state()) - 80.0).abs() < 1e-3);
    assert_eq!(h.state().engine.undo_labels().len(), 3);
}

#[test]
fn wheel_away_from_the_options_bar_leaves_a_focused_width_field_alone() {
    use craft_keymap::{Key, Mods};
    let wheel = || egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: egui::vec2(0.0, -1.0),
        modifiers: egui::Modifiers::NONE,
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
    };
    let mut h = boot_app();
    h.state_mut().run_command(Command::ShapeAddRect {
        x: 10.0,
        y: 10.0,
        width: 40.0,
        height: 30.0,
    });
    h.state_mut().select_latest_shape();
    h.run_steps(6);
    let field_pos = options_width_field_center(&h);

    // Over the canvas, then over the docked panels, without clicking there.
    for away in [egui::pos2(600.0, 500.0), egui::pos2(1250.0, 600.0)] {
        click_at(&mut h, field_pos);
        press_chord(&mut h, Mods::CMD, Key::A);
        h.event(egui::Event::Text("80".to_string()));
        h.run_steps(2);
        press_chord(&mut h, Mods::NONE, Key::Enter);
        assert!((selected_width(h.state()) - 80.0).abs() < 1e-3);

        h.event(egui::Event::PointerMoved(away));
        h.run_steps(3);
        h.event(wheel());
        h.run_steps(10);
        let width = selected_width(h.state());
        assert!(
            (width - 80.0).abs() < 1e-3,
            "wheel at {away:?} edited the width: {width}"
        );
    }

    // Over the bar itself, the focused field still steps by the wheel.
    h.event(egui::Event::PointerMoved(field_pos));
    h.run_steps(3);
    h.event(wheel());
    h.run_steps(10);
    assert!((selected_width(h.state()) - 80.0).abs() > 1e-3);
}

#[test]
fn cmd_z_and_cmd_shift_z_keep_local_field_undo_and_modal_isolation() {
    use craft_keymap::{Key, Mods};
    let mut h = boot_app();
    h.state_mut().run_command(Command::ShapeAddRect {
        x: 10.0,
        y: 10.0,
        width: 40.0,
        height: 30.0,
    });
    h.state_mut().select_latest_shape();
    h.run_steps(6);
    assert_eq!(h.state().engine.undo_labels().len(), 1);

    // Uncommitted typing in a field undoes locally without altering document history.
    let field_pos = options_width_field_center(&h);
    click_at(&mut h, field_pos);
    press_chord(&mut h, Mods::CMD, Key::A);
    h.event(egui::Event::Text("99".to_string()));
    h.run_steps(2);
    press_chord(&mut h, Mods::CMD, Key::Z);
    assert_eq!(h.state().engine.doc.shape_count(), 1);
    assert_eq!(h.state().engine.undo_labels().len(), 1);
    assert!(h.state().engine.redo_labels().is_empty());

    // Open a modal dialog: Cmd+Z must not undo the document behind the modal.
    press_chord(&mut h, Mods::NONE, Key::Escape);
    h.state_mut().new_doc.open = true;
    h.run_steps(6);
    let before_modal = h.state().engine.undo_labels().len();
    press_chord(&mut h, Mods::CMD, Key::Z);
    assert_eq!(h.state().engine.doc.shape_count(), 1);
    assert_eq!(h.state().engine.undo_labels().len(), before_modal);
    assert!(h.state().engine.redo_labels().is_empty());
}

#[test]
fn cmd_z_and_cmd_shift_z_work_after_clicking_history_panel_row() {
    use craft_keymap::{Key, Mods};
    let mut h = boot_app();
    for x in [10.0, 60.0] {
        h.state_mut().run_command(Command::ShapeAddRect {
            x,
            y: 10.0,
            width: 30.0,
            height: 20.0,
        });
    }
    h.state_mut()
        .handle_menu_action(crate::TopMenuAction::ShowPanel(
            crate::WorkspacePanel::History,
        ));
    h.run_steps(8);
    let step_row = h
        .query_all_by_label_contains("Add rect")
        .next()
        .expect("history step row")
        .rect()
        .center();
    click_at(&mut h, step_row);
    assert_eq!(h.state().engine.undo_labels().len(), 1);
    assert_eq!(h.state().engine.redo_labels().len(), 1);

    press_chord(&mut h, Mods::CMD, Key::Z);
    assert_eq!(h.state().engine.undo_labels().len(), 0);
    assert_eq!(h.state().engine.redo_labels().len(), 2);

    let cmd_shift = Mods {
        shift: true,
        ..Mods::CMD
    };
    press_chord(&mut h, cmd_shift, Key::Z);
    assert_eq!(h.state().engine.undo_labels().len(), 1);
    assert_eq!(h.state().engine.redo_labels().len(), 1);
}

#[test]
fn clipboard_events_and_shortcuts_work_on_canvas_and_with_floating_panel() {
    use craft_keymap::{Key, Mods};
    let mut h = boot_app();
    h.state_mut().run_command(Command::ShapeAddRect {
        x: 10.0,
        y: 10.0,
        width: 30.0,
        height: 20.0,
    });
    h.state_mut().select_latest_shape();
    h.run_steps(6);
    assert_eq!(h.state().engine.doc.shape_count(), 1);

    // Copy & Paste via desktop clipboard events (the path winit/eframe sends).
    h.event(egui::Event::Copy);
    h.run_steps(4);
    h.event(egui::Event::Paste(String::new()));
    h.run_steps(4);
    assert_eq!(
        h.state().engine.doc.shape_count(),
        2,
        "Copy + Paste via egui clipboard events must duplicate shape"
    );

    // Cut removes the selected shape; Paste restores it.
    h.event(egui::Event::Cut);
    h.run_steps(4);
    assert_eq!(h.state().engine.doc.shape_count(), 1);
    h.event(egui::Event::Paste(String::new()));
    h.run_steps(4);
    assert_eq!(h.state().engine.doc.shape_count(), 2);

    // Floating a dock panel must NOT kill Delete, tool shortcuts, or zoom shortcuts.
    h.state_mut()
        .handle_menu_action(crate::TopMenuAction::ShowPanel(
            crate::WorkspacePanel::History,
        ));
    h.run_steps(6);
    let mut workspace = std::sync::Arc::clone(&h.state().workspace);
    let result = std::sync::Arc::make_mut(&mut workspace).apply(
        craft_behavior::dock::Action::float(
            crate::WorkspacePanel::History,
            egui::Rect::from_min_size(egui::pos2(420.0, 140.0), egui::vec2(280.0, 320.0)),
        ),
        false,
        crate::panel_permissions,
    );
    assert!(result.is_ok(), "float History panel: {result:?}");
    h.state_mut().workspace = workspace;
    h.run_steps(6);

    press_chord(&mut h, Mods::NONE, Key::I);
    assert_eq!(h.state().active_tool, crate::ActiveTool::TraceImage);
    press_chord(&mut h, Mods::NONE, Key::Delete);
    assert_eq!(
        h.state().engine.doc.shape_count(),
        1,
        "Delete must still remove selected shape while a panel is floating"
    );

    // Advertised Zoom & New shortcuts dispatch on canvas.
    let zoom_before = h.state().view.zoom;
    press_chord(&mut h, Mods::CMD, Key::Plus);
    h.run_steps(4);
    assert!(
        h.state().view.zoom > zoom_before,
        "Cmd++ must zoom in ({} -> {})",
        zoom_before,
        h.state().view.zoom
    );

    // Home screen blocks canvas-mutating shortcuts (Delete/Select All).
    h.state_mut().home.shown = true;
    h.run_steps(4);
    press_chord(&mut h, Mods::CMD, Key::A);
    press_chord(&mut h, Mods::NONE, Key::Delete);
    assert_eq!(
        h.state().engine.doc.shape_count(),
        1,
        "canvas shortcuts must not mutate hidden doc behind Home screen"
    );
}

#[test]
fn locked_operation_reports_locked_state_in_row_source() {
    use craft_behavior::ItemSource as _;
    let mut h = boot_app();
    h.state_mut().run_command(Command::ShapeAddRect {
        x: 10.0,
        y: 10.0,
        width: 20.0,
        height: 20.0,
    });
    let op_id = h.state().engine.doc.operations[0].id;
    h.state_mut().run_command(Command::Document(
        stencilcraft_engine::document::DocumentCommand::OperationSetLocked {
            id: op_id,
            locked: true,
        },
    ));
    let rows = vec![crate::rows::OpRowInfo {
        key: crate::rows::OpKey::Op(op_id),
        depth: 0,
        has_children: true,
        open: false,
        linked: false,
    }];
    let source = crate::rows::OpSource {
        rows: &rows,
        doc: &h.state().engine.doc,
    };
    assert!(
        source.toggled(0, &crate::rows::LOCK_COLUMN),
        "locked operation must report toggled=true so the UI toggle can unlock it"
    );
}
