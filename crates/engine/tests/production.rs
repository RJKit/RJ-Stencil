//! Production commands: Slice, Weld, Attach, Flatten, Contour, Combine, Create Sticker,
//! production settings and the layout/job/print queries, each through the JSON envelope.
#![allow(clippy::unwrap_used, clippy::panic)]

use kurbo::BezPath;
use serde_json::json;
use stencilcraft_doc::CutStyle;
use stencilcraft_engine::{Command, Effect, Engine, NestAlgorithm, ProductionEffect};
use vectorcraft_geom::{FillRule, PathData};

fn rect_path(x: f64, y: f64, w: f64, h: f64) -> BezPath {
    let mut p = BezPath::new();
    p.move_to((x, y));
    p.line_to((x + w, y));
    p.line_to((x + w, y + h));
    p.line_to((x, y + h));
    p.close_path();
    p
}

fn add(engine: &mut Engine, path: BezPath) -> u64 {
    match engine
        .run(Command::ShapeAddPath {
            path,
            style: CutStyle::Cut,
        })
        .unwrap()
    {
        Effect::ShapeAdded { id } => id,
        other => panic!("unexpected {other:?}"),
    }
}

fn run(engine: &mut Engine, json: serde_json::Value) -> Result<Effect, String> {
    let command: Command = serde_json::from_value(json).map_err(|e| e.to_string())?;
    engine.run(command).map_err(|e| e.to_string())
}

fn area(path: &BezPath) -> f64 {
    vectorcraft_pathops::area(&PathData::from_bezpath(path), FillRule::EvenOdd)
}

fn total_area(engine: &Engine) -> f64 {
    engine.doc.shapes().map(|s| area(&s.path)).sum()
}

#[test]
fn operation_create_takes_shapes_and_images_whatever_the_strategy() {
    use stencilcraft_doc::{OperationKind, OperationSettings, RasterImage, Strategy};
    use stencilcraft_engine::document::DocumentCommand;

    let mut engine = Engine::default();
    let shape = add(&mut engine, rect_path(0.0, 0.0, 10.0, 10.0));
    let image = RasterImage {
        id: 0,
        name: "source".to_string(),
        x_mm: 0.0,
        y_mm: 0.0,
        width_mm: 10.0,
        height_mm: 10.0,
        rotation_deg: 0.0,
        width_px: 1,
        height_px: 1,
        png_base64: "x".into(),
        original_png_base64: None,
    };
    let Effect::ImageAdded { id: image } = engine.run(Command::ImagePlace { image }).unwrap()
    else {
        panic!("image.place");
    };
    let create = |strategy: Strategy, members: Vec<u64>| {
        Command::Document(DocumentCommand::OperationCreate {
            name: "pass".to_string(),
            kind: OperationKind::Engrave,
            settings: OperationSettings {
                strategy: Some(strategy),
                raster: (strategy == Strategy::Raster).then(Default::default),
                fill: (strategy == Strategy::Fill).then(Default::default),
                ..OperationSettings::default()
            },
            color: None,
            icon: None,
            members,
        })
    };

    engine
        .run(create(Strategy::Raster, vec![image, shape]))
        .unwrap();
    assert_eq!(
        engine.doc.operations.last().map(|o| o.members.clone()),
        Some(vec![image, shape]),
        "a Raster operation takes an image and a shape"
    );
    engine
        .run(create(Strategy::Fill, vec![image, shape]))
        .unwrap();
    assert_eq!(
        engine.doc.operations.last().map(|o| o.members.clone()),
        Some(vec![image, shape]),
        "a Fill operation takes the same members"
    );
    assert!(
        engine.run(create(Strategy::Fill, vec![404])).is_err(),
        "an id that names no object is still refused"
    );
}

#[test]
fn slice_makes_three_pieces_whose_areas_sum_to_the_union() {
    let mut engine = Engine::default();
    let a = add(&mut engine, rect_path(0.0, 0.0, 20.0, 20.0));
    let b = add(&mut engine, rect_path(10.0, 10.0, 20.0, 20.0));
    let before = engine.doc.clone();
    let effect = run(
        &mut engine,
        serde_json::json!({"command": "shapes.slice", "params": {"a": a, "b": b}}),
    )
    .unwrap();
    let Effect::ShapesAdded { ids } = effect else {
        panic!("{effect:?}")
    };
    assert_eq!(ids.len(), 3);
    assert_eq!(engine.doc.shape_count(), 3);
    // 400 + 400 − 100 overlap.
    assert!(
        (total_area(&engine) - 700.0).abs() < 0.1,
        "{}",
        total_area(&engine)
    );
    assert!(engine.doc.get_shape(a).is_none());
    assert!(engine.undo());
    assert_eq!(engine.doc, before);

    // A bar across a square splits the square in two: four pieces.
    let mut engine = Engine::default();
    let a = add(&mut engine, rect_path(0.0, 0.0, 30.0, 30.0));
    let b = add(&mut engine, rect_path(-5.0, 10.0, 40.0, 10.0));
    let Effect::ShapesAdded { ids } = run(
        &mut engine,
        serde_json::json!({"command": "shapes.slice", "params": {"a": a, "b": b}}),
    )
    .unwrap() else {
        panic!()
    };
    assert_eq!(ids.len(), 5, "two square halves, two bar ends, the overlap");
    assert!((total_area(&engine) - (900.0 + 100.0)).abs() < 0.1);

    let mut engine = Engine::default();
    let a = add(&mut engine, rect_path(0.0, 0.0, 5.0, 5.0));
    let b = add(&mut engine, rect_path(50.0, 0.0, 5.0, 5.0));
    let err = run(
        &mut engine,
        serde_json::json!({"command": "shapes.slice", "params": {"a": a, "b": b}}),
    )
    .unwrap_err();
    assert!(err.contains("do not overlap"), "{err}");
    assert!(!engine.can_undo() || engine.doc.shape_count() == 2);
}

#[test]
fn weld_joins_and_combine_is_reversible() {
    let mut engine = Engine::default();
    let a = add(&mut engine, rect_path(0.0, 0.0, 20.0, 20.0));
    let b = add(&mut engine, rect_path(10.0, 0.0, 20.0, 20.0));
    let original = engine.doc.clone();

    run(
        &mut engine,
        serde_json::json!({"command": "shapes.weld", "params": {"ids": [a, b]}}),
    )
    .unwrap();
    assert_eq!(engine.doc.shape_count(), 1);
    assert!((total_area(&engine) - 600.0).abs() < 0.1);
    assert!(engine.undo());

    let Effect::ShapeAdded { id } = run(
        &mut engine,
        serde_json::json!({"command": "shapes.combine", "params": {"ids": [a, b], "operation": "subtract"}}),
    )
    .unwrap() else {
        panic!()
    };
    assert_eq!(engine.doc.shape_count(), 1);
    assert!((total_area(&engine) - 200.0).abs() < 0.1);
    // Change the operation in place, then move the group: members follow.
    run(
        &mut engine,
        serde_json::json!({"command": "shape.set-combine", "params": {"id": id, "operation": "intersect"}}),
    )
    .unwrap();
    assert!((total_area(&engine) - 200.0).abs() < 0.1);
    run(
        &mut engine,
        serde_json::json!({"command": "shapes.set-combine", "params": {}}),
    )
    .unwrap_err();
    engine
        .run(Command::ShapeMove {
            id,
            dx_mm: 5.0,
            dy_mm: 7.0,
        })
        .unwrap();
    let Effect::ShapesAdded { ids } = run(
        &mut engine,
        serde_json::json!({"command": "shapes.uncombine", "params": {"id": id}}),
    )
    .unwrap() else {
        panic!()
    };
    assert_eq!(ids, vec![a, b]);
    for (orig, now) in original.shapes().zip(engine.doc.shapes()) {
        let (o, n) = (orig.bounds().unwrap(), now.bounds().unwrap());
        assert!((n.x0 - o.x0 - 5.0).abs() < 1e-6 && (n.y0 - o.y0 - 7.0).abs() < 1e-6);
    }
    // Undo everything: the starting document comes back.
    while engine.can_undo() && engine.doc != original {
        engine.undo();
    }
    assert_eq!(engine.doc, original);
}

#[test]
fn contour_hide_changes_exports_only() {
    let mut engine = Engine::default();
    let mut o = rect_path(0.0, 0.0, 30.0, 30.0);
    o.extend(rect_path(10.0, 10.0, 10.0, 10.0).iter());
    let id = add(&mut engine, o);
    let path_before = engine.doc.get_shape(id).unwrap().path.clone();
    let svg_before = stencilcraft_svg::export(&engine.doc).unwrap();
    run(
        &mut engine,
        serde_json::json!({"command": "shape.contour", "params": {"id": id, "contours": [1], "hidden": true}}),
    )
    .unwrap();
    let shape = engine.doc.get_shape(id).unwrap();
    assert_eq!(shape.path, path_before, "the path keeps the contour");
    assert_eq!(shape.cut_path().elements().len(), 5);
    let svg_after = stencilcraft_svg::export(&engine.doc).unwrap();
    assert_ne!(svg_before, svg_after);
    assert_eq!(
        svg_after.matches('M').count() + 1,
        svg_before.matches('M').count()
    );
    let job = match run(
        &mut engine,
        serde_json::json!({"command": "production.job", "params": {}}),
    )
    .unwrap()
    {
        Effect::Production(ProductionEffect::Job(job)) => job,
        other => panic!("{other:?}"),
    };
    assert_eq!(job.mats[0].ops.len(), 1);
    // Showing it again restores the export.
    run(
        &mut engine,
        serde_json::json!({"command": "shape.contour", "params": {"id": id, "contours": [1], "hidden": false}}),
    )
    .unwrap();
    assert_eq!(stencilcraft_svg::export(&engine.doc).unwrap(), svg_before);
    assert!(
        run(
            &mut engine,
            serde_json::json!({"command": "shape.contour", "params": {"id": id, "contours": [7], "hidden": true}}),
        )
        .is_err()
    );
}

#[test]
fn attach_flatten_sticker_and_settings() {
    let mut engine = Engine::default();
    let a = add(&mut engine, rect_path(0.0, 0.0, 10.0, 10.0));
    let b = add(&mut engine, rect_path(40.0, 0.0, 10.0, 10.0));
    run(
        &mut engine,
        serde_json::json!({"command": "shapes.attach", "params": {"ids": [a, b]}}),
    )
    .unwrap();
    let mats = match run(
        &mut engine,
        serde_json::json!({"command": "production.mats", "params": {"copies": 2}}),
    )
    .unwrap()
    {
        Effect::Production(ProductionEffect::Mats(m)) => m,
        other => panic!("{other:?}"),
    };
    assert_eq!(
        mats.mats[0].placements.len(),
        2,
        "two copies of one attached piece"
    );
    run(
        &mut engine,
        serde_json::json!({"command": "shapes.detach", "params": {"ids": [a]}}),
    )
    .unwrap();
    assert!(engine.doc.get_shape(b).unwrap().production.attach.is_none());

    run(
        &mut engine,
        serde_json::json!({"command": "shapes.set-production", "params": {"ids": [a], "fill_color": "red", "material": "Sticker Paper"}}),
    )
    .unwrap();
    assert_eq!(
        engine
            .doc
            .get_shape(a)
            .unwrap()
            .production
            .fill_color
            .as_deref(),
        Some("#ff0000")
    );
    assert!(
        run(
            &mut engine,
            serde_json::json!({"command": "shapes.set-production", "params": {"ids": [a], "line_color": "not a colour"}}),
        )
        .is_err()
    );

    let Effect::ShapeAdded { id: sticker } = run(
        &mut engine,
        serde_json::json!({"command": "shapes.create-sticker", "params": {"ids": [a, b], "border_mm": 2.0, "cut": "die-cut"}}),
    )
    .unwrap() else {
        panic!()
    };
    let s = engine.doc.get_shape(sticker).unwrap();
    let bounds = s.bounds().unwrap();
    assert!((bounds.x0 + 2.0).abs() < 0.05 && (bounds.x1 - 52.0).abs() < 0.05);
    assert_eq!(engine.doc.shape_count(), 1);
    let sheets = match run(
        &mut engine,
        serde_json::json!({"command": "production.print-sheet", "params": {}}),
    )
    .unwrap()
    {
        Effect::Production(ProductionEffect::PrintSheets(s)) => s,
        other => panic!("{other:?}"),
    };
    assert_eq!(sheets[0].items.iter().filter(|i| !i.bleed).count(), 2);
    let Effect::ShapesAdded { ids } = run(
        &mut engine,
        serde_json::json!({"command": "shapes.unflatten", "params": {"id": sticker}}),
    )
    .unwrap() else {
        panic!()
    };
    assert_eq!(ids, vec![a, b]);

    let Effect::ShapeAdded { id: flat } = run(
        &mut engine,
        serde_json::json!({"command": "shapes.flatten", "params": {"ids": [a, b]}}),
    )
    .unwrap() else {
        panic!()
    };
    run(
        &mut engine,
        serde_json::json!({"command": "shapes.move-to-mat", "params": {"ids": [flat], "mat": 3}}),
    )
    .unwrap();
    assert_eq!(engine.doc.get_shape(flat).unwrap().production.mat, Some(3));
    engine
        .run(Command::ShapesSetLocked {
            ids: vec![flat],
            locked: true,
        })
        .unwrap();
    assert!(
        run(
            &mut engine,
            serde_json::json!({"command": "shapes.unflatten", "params": {"id": flat}}),
        )
        .unwrap_err()
        .contains("locked")
    );
    let machines = run(
        &mut engine,
        serde_json::json!({"command": "production.machines", "params": {}}),
    )
    .unwrap();
    assert!(matches!(machines, Effect::Production(ProductionEffect::Machines(m)) if m.len() > 5));
}

#[test]
fn production_metadata_survives_vectorcraft_edits_and_saves() {
    let mut engine = Engine::default();
    let a = add(&mut engine, rect_path(0.0, 0.0, 10.0, 10.0));
    run(
        &mut engine,
        serde_json::json!({"command": "shapes.set-production", "params": {"ids": [a], "operation": "score", "material": "Cardstock"}}),
    )
    .unwrap();
    engine
        .run(Command::ShapeMove {
            id: a,
            dx_mm: 1.0,
            dy_mm: 0.0,
        })
        .unwrap();
    let p = &engine.doc.get_shape(a).unwrap().production;
    assert_eq!(p.material.as_deref(), Some("Cardstock"));
    let json = engine.doc.save_json().unwrap();
    let back = stencilcraft_doc::Document::load_json(&json).unwrap();
    assert_eq!(back, engine.doc);
}

#[test]
fn layer_membership_commands_round_trip_through_dot_named_json() {
    let mut engine = Engine::default();
    let a = add(&mut engine, rect_path(0.0, 0.0, 10.0, 10.0));
    let b = add(&mut engine, rect_path(20.0, 0.0, 10.0, 10.0));
    let c = add(&mut engine, rect_path(40.0, 0.0, 10.0, 10.0));
    let orig_layer = engine.doc.layer_of_shape(b).unwrap();
    // layer.add with an operation creates a new operation layer on top.
    run(
        &mut engine,
        serde_json::json!({"command": "layer.add", "params": {"name": "cut", "operation": "cut"}}),
    )
    .unwrap();
    let cut = engine.doc.layers.len() - 1;
    let effect = run(
        &mut engine,
        serde_json::json!({"command": "layer.add-members", "params": {"layer": cut, "ids": [a, b]}}),
    )
    .unwrap();
    assert!(matches!(effect, Effect::LayerMembersChanged { layer, .. } if layer == cut));
    // Additive and idempotent: [b, c] leaves [a, b, c]; another layer keeps b.
    run(
        &mut engine,
        serde_json::json!({"command": "layer.add-members", "params": {"layer": cut, "ids": [b, c]}}),
    )
    .unwrap();
    assert_eq!(engine.doc.layers[cut].members, vec![a, b, c]);
    assert!(engine.doc.layers[orig_layer].members.contains(&b));
    // Geometry invariance: shape paths and bounds are untouched by membership.
    let before: Vec<_> = engine
        .doc
        .shapes()
        .map(|s| (s.id, s.path.clone(), s.bounds()))
        .collect();
    run(
        &mut engine,
        serde_json::json!({"command": "layer.remove-members", "params": {"layer": cut, "ids": [b]}}),
    )
    .unwrap();
    run(
        &mut engine,
        serde_json::json!({"command": "layer.remove-members", "params": {"layer": cut, "ids": [b]}}),
    )
    .unwrap();
    assert_eq!(engine.doc.layers[cut].members, vec![a, c]);
    let after: Vec<_> = engine
        .doc
        .shapes()
        .map(|s| (s.id, s.path.clone(), s.bounds()))
        .collect();
    assert_eq!(before, after);
    // layer.set-operation sets, clears, and validates.
    run(
        &mut engine,
        serde_json::json!({"command": "layer.set-operation", "params": {"index": 0, "operation": "engrave"}}),
    )
    .unwrap();
    assert!(
        engine
            .doc
            .operations
            .iter()
            .any(|o| o.kind == stencilcraft_doc::OperationKind::Engrave
                && o.members == engine.doc.layers[0].members)
    );
    run(
        &mut engine,
        serde_json::json!({"command": "layer.set-operation", "params": {"index": 0, "operation": null}}),
    )
    .unwrap();
    assert!(
        engine
            .doc
            .operations
            .iter()
            .all(|o| o.members != engine.doc.layers[0].members)
    );
    // Undo restores the previous memberships.
    let before_undo = engine.doc.clone();
    engine.run(Command::Undo).unwrap();
    assert_ne!(engine.doc, before_undo);
    while engine.can_undo() {
        engine.undo();
    }
    let fresh = Engine::default();
    let _ = add(&mut Engine::default(), rect_path(0.0, 0.0, 1.0, 1.0));
    assert_eq!(engine.doc.layers.len(), fresh.doc.layers.len());
}

#[test]
fn membership_commands_reject_locked_layers() {
    let mut engine = Engine::default();
    let a = add(&mut engine, rect_path(0.0, 0.0, 10.0, 10.0));
    run(
        &mut engine,
        serde_json::json!({"command": "layer.set-locked", "params": {"index": 0, "locked": true}}),
    )
    .unwrap();
    assert!(
        run(
            &mut engine,
            serde_json::json!({"command": "layer.add-members", "params": {"layer": 0, "ids": [a]}})
        )
        .is_err()
    );
    assert!(
        run(
            &mut engine,
            serde_json::json!({"command": "layer.remove-members", "params": {"layer": 0, "ids": [a]}})
        )
        .is_err()
    );
    assert!(
        run(
            &mut engine,
            serde_json::json!({"command": "layer.set-operation", "params": {"index": 0, "operation": "cut"}})
        )
        .is_err()
    );
}

/// 02-04: the exact dot-named JSON the UI dispatches (operation popup, palette drop,
/// Send to Layer… menu) is additive, idempotent, geometry-invariant, and undoable.
#[test]
fn assignment_json_is_additive_idempotent_geometry_invariant_and_undoable() {
    let mut engine = Engine::default();
    let a = add(&mut engine, rect_path(0.0, 0.0, 10.0, 10.0));
    let b = add(&mut engine, rect_path(20.0, 0.0, 10.0, 10.0));
    let c = add(&mut engine, rect_path(40.0, 0.0, 10.0, 10.0));
    // A second, operation-less layer to assign into.
    run(
        &mut engine,
        serde_json::json!({"command": "layer.add", "params": {"name": "pass2", "operation": null}}),
    )
    .unwrap();
    let layer1 = engine.doc.layers.len() - 1;

    let geometry = |e: &Engine| {
        e.doc
            .shapes()
            .map(|s| (s.id, s.path.clone(), s.bounds()))
            .collect::<Vec<_>>()
    };

    // Additive assign: shape paths and bounds stay byte-equal and the shape's
    // original layer keeps it (D-07).
    let orig_layer = engine.doc.layer_of_shape(a).unwrap();
    let before_doc = engine.doc.clone();
    let before_geo = geometry(&engine);
    run(
        &mut engine,
        serde_json::json!({"command": "layer.add-members", "params": {"layer": layer1, "ids": [a, b]}}),
    )
    .unwrap();
    assert_eq!(geometry(&engine), before_geo);
    assert!(engine.doc.layers[orig_layer].members.contains(&a));
    assert_eq!(engine.doc.layers[layer1].members, vec![a, b]);
    // Undo restores the previous memberships.
    assert!(engine.undo());
    assert_eq!(engine.doc, before_doc);

    // Re-adding the same ids is idempotent.
    run(
        &mut engine,
        serde_json::json!({"command": "layer.add-members", "params": {"layer": layer1, "ids": [a, b]}}),
    )
    .unwrap();
    let mid = engine.doc.clone();
    run(
        &mut engine,
        serde_json::json!({"command": "layer.add-members", "params": {"layer": layer1, "ids": [a, b]}}),
    )
    .unwrap();
    assert_eq!(engine.doc, mid);
    assert!(engine.undo());
    assert_eq!(engine.doc, mid);
    assert!(engine.undo());
    assert_eq!(engine.doc, before_doc);

    // Removing an id that is not a member is a no-op success.
    run(
        &mut engine,
        serde_json::json!({"command": "layer.remove-members", "params": {"layer": layer1, "ids": [c]}}),
    )
    .unwrap();
    assert_eq!(engine.doc, before_doc);

    // set-operation with a Cut operation puts the layer into production_sequence()
    // once it has a member; null clears it again. Undo restores each state.
    run(
        &mut engine,
        serde_json::json!({"command": "layer.set-operation", "params": {"index": layer1, "operation": "cut"}}),
    )
    .unwrap();
    assert!(
        engine
            .doc
            .operations
            .iter()
            .any(|o| o.kind == stencilcraft_doc::OperationKind::Cut && o.name == "pass2")
    );
    assert!(
        engine
            .doc
            .production_sequence()
            .any(|(o, _)| o.name == "pass2"),
        "an operation named pass2 is a production pass"
    );
    run(
        &mut engine,
        serde_json::json!({"command": "layer.add-members", "params": {"layer": layer1, "ids": [a]}}),
    )
    .unwrap();
    let pass2 = engine
        .doc
        .operations
        .iter()
        .find(|o| o.name == "pass2")
        .unwrap()
        .id;
    run(
        &mut engine,
        serde_json::json!({"command": "operation.add-members", "params": {"id": pass2, "ids": [a]}}),
    )
    .unwrap();
    assert!(
        engine
            .doc
            .production_sequence()
            .any(|(o, shapes)| o.name == "pass2" && shapes.iter().any(|s| s.id == a))
    );
    assert!(engine.undo());
    assert!(engine.undo());
    assert!(engine.undo());
    assert_eq!(engine.doc, before_doc);
    run(
        &mut engine,
        serde_json::json!({"command": "layer.set-operation", "params": {"index": layer1, "operation": null}}),
    )
    .unwrap();
    assert!(engine.doc.operations.iter().all(|o| o.name != "pass2"));
    assert!(engine.undo());
    assert_eq!(engine.doc, before_doc);
}

#[test]
fn stroke_width_roundtrips_as_artwork_without_changing_production() {
    let mut engine = Engine::default();
    let a = add(&mut engine, rect_path(4.0, 4.0, 20.0, 20.0));
    let b = add(&mut engine, rect_path(30.0, 8.0, 8.0, 8.0));
    // Artwork can be edited and exported before assigning it to a machine operation.
    for op in &mut engine.doc.operations {
        op.members.retain(|id| *id != b);
    }
    for layer in &mut engine.doc.layers {
        layer.members.retain(|id| *id != b);
    }
    let mut guide = engine.doc.operations[0].clone();
    guide.id = engine.doc.next_operation_id();
    guide.kind = stencilcraft_doc::OperationKind::Guide;
    guide.members = vec![a];
    engine.doc.operations.push(guide);
    let before = engine.doc.clone();
    let cut_svg = stencilcraft_svg::export(&before).unwrap();
    let set = |engine: &mut Engine, ids: &[u64], width: Option<f64>| {
        run(
            engine,
            serde_json::json!({"command": "shapes.set-stroke-width",
            "params": {"ids": ids, "width_mm": width}}),
        )
    };
    assert!(set(&mut engine, &[a, b], Some(-0.5)).is_err());
    assert!(set(&mut engine, &[a, before.next_shape_id], Some(1.5)).is_err());
    assert_eq!(engine.doc, before);
    set(&mut engine, &[a, b], Some(1.5)).unwrap();
    let saved = engine.doc.save_json().unwrap();
    let opened = stencilcraft_doc::Document::load_json(&saved).unwrap();
    assert_eq!(stencilcraft_svg::export(&opened).unwrap(), cut_svg);
    let art = stencilcraft_svg::export_artwork(&opened).unwrap();
    assert_eq!(art.matches("stroke-width=\"1.5\"").count(), 2, "{art}");
    for shape in opened.shapes() {
        assert_eq!(shape.path, before.get_shape(shape.id).unwrap().path);
        assert_eq!(shape.production.stroke_width_mm, Some(1.5));
    }
    set(&mut engine, &[a, b], None).unwrap();
    assert_eq!(engine.doc, before);
    assert!(engine.undo());
    assert_eq!(engine.doc, opened);
    assert!(engine.undo());
    assert_eq!(engine.doc, before);
}

#[test]
fn production_mats_report_the_packer_and_keep_legacy_requests() {
    let mut engine = Engine::default();
    for x in [0.0, 300.0] {
        let mut l = BezPath::new();
        l.move_to((x, 0.0));
        l.line_to((x + 200.0, 0.0));
        l.line_to((x + 200.0, 60.0));
        l.line_to((x + 60.0, 60.0));
        l.line_to((x + 60.0, 200.0));
        l.line_to((x, 200.0));
        l.close_path();
        add(&mut engine, l);
    }
    let mut mats = |params: serde_json::Value| match run(
        &mut engine,
        serde_json::json!({"command": "production.mats", "params": params}),
    ) {
        Ok(Effect::Production(ProductionEffect::Mats(m))) => Ok(m),
        Ok(other) => panic!("{other:?}"),
        Err(e) => Err(e),
    };
    let voxel = mats(
        serde_json::json!({"mat": "12x12", "nest": true, "algorithm": "voxel", "voxel_mm": 1.0}),
    )
    .unwrap();
    let legacy = mats(serde_json::json!({"mat": "12x12", "nest": true})).unwrap();
    let columns = mats(serde_json::json!({"mat": "12x12"})).unwrap();
    assert!(
        voxel
            .mats
            .iter()
            .all(|m| m.algorithm == Some(NestAlgorithm::Voxel))
    );
    assert!(
        legacy
            .mats
            .iter()
            .all(|m| m.algorithm == Some(NestAlgorithm::BoundingBox))
    );
    assert!(columns.mats.iter().all(|m| m.algorithm.is_none()));
    assert!(voxel.mats.len() < legacy.mats.len(), "the Ls share a mat");
    let json = serde_json::to_value(&voxel).unwrap();
    assert_eq!(json["mats"][0]["algorithm"], "voxel");
    assert!(
        mats(serde_json::json!({"algorithm": "voxel"})).is_err(),
        "voxel needs nest"
    );
}

/// Every operation member is a shape (else the document no longer validates and nothing
/// exports), and every shape is still in an operation (else it is never cut).
fn assert_operations_sound(engine: &Engine, after: &str) {
    engine
        .doc
        .validate()
        .unwrap_or_else(|e| panic!("{after}: {e}"));
    for shape in engine.doc.shapes() {
        assert!(
            engine
                .doc
                .operations
                .iter()
                .any(|o| o.members.contains(&shape.id)),
            "{after}: shape {} is in no operation",
            shape.id
        );
    }
}

#[test]
fn replacing_shapes_keeps_operation_members_valid() {
    let commands = [
        (
            "combine",
            serde_json::json!({"command": "shapes.combine", "params": {"ids": [1, 2], "operation": "unite"}}),
        ),
        (
            "weld",
            serde_json::json!({"command": "shapes.weld", "params": {"ids": [1, 2]}}),
        ),
        (
            "sticker",
            serde_json::json!({"command": "shapes.create-sticker", "params": {"ids": [1, 2], "border_mm": 2.0}}),
        ),
        (
            "flatten",
            serde_json::json!({"command": "shapes.flatten", "params": {"ids": [1, 2]}}),
        ),
        (
            "slice",
            serde_json::json!({"command": "shapes.slice", "params": {"a": 1, "b": 2}}),
        ),
    ];
    for (name, command) in commands {
        let mut engine = Engine::default();
        let a = add(&mut engine, rect_path(0.0, 0.0, 20.0, 20.0));
        let b = add(&mut engine, rect_path(10.0, 0.0, 20.0, 20.0));
        assert_eq!((a, b), (1, 2));
        run(&mut engine, command).unwrap();
        assert_operations_sound(&engine, name);
        assert!(engine.undo());
        assert_operations_sound(&engine, &format!("{name}, undone"));
    }

    // Uncombine gives the members back the combined shape's operation.
    let mut engine = Engine::default();
    let a = add(&mut engine, rect_path(0.0, 0.0, 20.0, 20.0));
    let b = add(&mut engine, rect_path(10.0, 0.0, 20.0, 20.0));
    let Effect::ShapeAdded { id } = run(
        &mut engine,
        serde_json::json!({"command": "shapes.combine", "params": {"ids": [a, b], "operation": "subtract"}}),
    )
    .unwrap() else {
        panic!()
    };
    run(
        &mut engine,
        serde_json::json!({"command": "shapes.uncombine", "params": {"id": id}}),
    )
    .unwrap();
    assert_operations_sound(&engine, "uncombine");
}

/// Artwork is printed and cut the way up it has on the page, flattened or not.
#[test]
fn artwork_is_printed_and_cut_the_right_way_up() {
    use kurbo::Shape as _;

    // An L with its arms along the top and the left edge, so the bottom right is empty.
    let mut l = BezPath::new();
    l.move_to((20.0, 20.0));
    for point in [
        (50.0, 20.0),
        (50.0, 25.0),
        (25.0, 25.0),
        (25.0, 50.0),
        (20.0, 50.0),
    ] {
        l.line_to(point);
    }
    l.close_path();
    let upright = |path: &BezPath, what: &str| {
        let b = path.bounding_box();
        let near = |x: f64, y: f64| path.contains(kurbo::Point::new(x, y));
        assert!(near(b.x1 - 1.0, b.y0 + 1.0), "{what}: arm at the top");
        assert!(near(b.x0 + 1.0, b.y1 - 1.0), "{what}: arm at the left");
        assert!(
            !near(b.x1 - 1.0, b.y1 - 1.0),
            "{what}: gap at the bottom right"
        );
    };

    let mut engine = Engine::default();
    add(&mut engine, l.clone());
    let job = stencilcraft_layout::build_job(&engine.doc, &Default::default()).unwrap();
    upright(&job.mats[0].ops[0].path, "cut");

    for flatten in [false, true] {
        let mut engine = Engine::default();
        let label = add(&mut engine, rect_path(10.0, 10.0, 60.0, 60.0));
        let letter = add(&mut engine, l.clone());
        for (id, color) in [(label, "#ffffff"), (letter, "#000000")] {
            run(
                &mut engine,
                serde_json::json!({"command": "shapes.set-production", "params": {"ids": [id], "operation": "print-then-cut", "fill_color": color}}),
            )
            .unwrap();
        }
        if flatten {
            run(
                &mut engine,
                serde_json::json!({"command": "shapes.flatten", "params": {"ids": [label, letter]}}),
            )
            .unwrap();
        }
        let options = stencilcraft_layout::PrintOptions {
            bleed: false,
            ..Default::default()
        };
        let sheets = stencilcraft_layout::print_sheets(&engine.doc, &options).unwrap();
        let printed: Vec<_> = sheets
            .iter()
            .flat_map(|sheet| &sheet.items)
            .filter(|item| item.color == "#000000")
            .collect();
        assert_eq!(printed.len(), 1);
        upright(&printed[0].path, &format!("print, flattened: {flatten}"));
    }
}

/// Commands for which it matters which shape is at the back go by the order Arrange sets, not by
/// the order the shapes were drawn in.
#[test]
fn the_order_set_with_arrange_decides_which_shape_is_at_the_back() {
    let restacked = || {
        let mut engine = Engine::default();
        let small = add(&mut engine, rect_path(30.0, 30.0, 20.0, 20.0));
        let big = add(&mut engine, rect_path(10.0, 10.0, 60.0, 60.0));
        for (id, color) in [(small, "#111111"), (big, "#222222")] {
            run(
                &mut engine,
                json!({"command": "shapes.set-production", "params": {"ids": [id], "fill_color": color}}),
            )
            .unwrap();
        }
        run(
            &mut engine,
            json!({"command": "shapes.arrange", "params": {"ids": [big], "order": "back"}}),
        )
        .unwrap();
        (engine, small, big)
    };
    let (_, small, big) = restacked();
    let ids = json!([small, big]);
    // The small square is cut out of the big one.
    let (mut engine, ..) = restacked();
    run(
        &mut engine,
        json!({"command": "shapes.combine", "params": {"ids": ids, "operation": "subtract"}}),
    )
    .unwrap();
    assert!((total_area(&engine) - 3200.0).abs() < 0.1);

    // A combined shape takes the operation of the one at the back.
    let (mut engine, ..) = restacked();
    run(
        &mut engine,
        json!({"command": "shapes.set-production", "params": {"ids": [big], "operation": "score"}}),
    )
    .unwrap();
    let Effect::ShapeAdded { id } = run(
        &mut engine,
        json!({"command": "shapes.combine", "params": {"ids": ids, "operation": "subtract"}}),
    )
    .unwrap() else {
        panic!("combine adds one shape");
    };
    assert_eq!(
        engine.doc.operation_of_shape(id).map(|o| o.kind),
        Some(stencilcraft_doc::OperationKind::Score)
    );

    // One shape is left: the one at the back keeps its id.
    for command in ["shapes.weld", "shapes.make-compound"] {
        let (mut engine, ..) = restacked();
        run(
            &mut engine,
            json!({"command": command, "params": {"ids": ids}}),
        )
        .unwrap();
        assert!(engine.doc.get_shape(big).is_some(), "{command}");
        assert!(engine.doc.get_shape(small).is_none(), "{command}");
    }

    // A flattened image paints the small square over the big one.
    let (mut engine, ..) = restacked();
    let Effect::ShapeAdded { id } = run(
        &mut engine,
        json!({"command": "shapes.flatten", "params": {"ids": ids}}),
    )
    .unwrap() else {
        panic!("flatten adds one shape");
    };
    let group = engine.doc.get_shape(id).unwrap().production.group.clone();
    let painted: Vec<u64> = group.unwrap().members.iter().map(|m| m.id).collect();
    assert_eq!(painted, [big, small]);

    // Where the two overlap, a slice takes the colour of the one in front.
    let (mut engine, ..) = restacked();
    run(
        &mut engine,
        json!({"command": "shapes.slice", "params": {"a": small, "b": big}}),
    )
    .unwrap();
    let overlap = engine
        .doc
        .shapes()
        .find(|s| (area(&s.path) - 400.0).abs() < 0.1)
        .unwrap();
    assert_eq!(overlap.production.fill_color.as_deref(), Some("#111111"));

    // Copies are stacked like the originals.
    for commands in [
        vec![json!({"command": "shapes.duplicate", "params": {"ids": ids}})],
        vec![
            json!({"command": "clipboard.copy", "params": {"ids": ids}}),
            json!({"command": "clipboard.paste", "params": {}}),
        ],
    ] {
        let (mut engine, ..) = restacked();
        for command in &commands {
            run(&mut engine, command.clone()).unwrap();
        }
        let members = &engine.doc.layers[0].members;
        let areas: Vec<f64> = members
            .iter()
            .filter(|id| ![small, big].contains(id))
            .map(|id| area(&engine.doc.get_shape(*id).unwrap().path).round())
            .collect();
        assert_eq!(areas, [3600.0, 400.0], "{commands:?}");
    }
}

/// `shape.boolean` and Pathfinder with two shapes that overlap at a corner, the first one drawn
/// brought to the front.
#[test]
fn boolean_and_pathfinder_go_by_the_order_set_with_arrange() {
    use stencilcraft_doc::OperationKind;

    for command in [
        json!({"command": "shape.boolean", "params": {"a": 2, "b": 1, "operation": "difference"}}),
        json!({"command": "shape.pathfinder", "params": {"ids": [1, 2], "operation": "difference"}}),
    ] {
        let mut engine = Engine::default();
        let front = add(&mut engine, rect_path(0.0, 0.0, 20.0, 20.0));
        let back = add(&mut engine, rect_path(10.0, 10.0, 60.0, 60.0));
        assert_eq!([front, back], [1, 2]);
        for step in [
            json!({"command": "shapes.set-production", "params": {"ids": [back], "operation": "engrave"}}),
            json!({"command": "shapes.arrange", "params": {"ids": [front], "order": "front"}}),
        ] {
            run(&mut engine, step).unwrap();
        }
        let Effect::ShapesAdded { ids } = run(&mut engine, command.clone()).unwrap() else {
            panic!("{command} adds shapes");
        };
        assert_eq!(ids.len(), 1, "{command}");
        assert!((total_area(&engine) - 3500.0).abs() < 0.1, "{command}");
        let kind = engine.doc.operation_of_shape(ids[0]).map(|o| o.kind);
        assert_eq!(kind, Some(OperationKind::Engrave), "{command}");
    }
}
