use super::*;
use craft_objects::{bundle, fixtures};
use craft_platform::clipboard::{Clipboard, MemoryClipboard};
use kurbo::{BezPath, Shape as _};
use stencilcraft_doc::Group;

fn sample() -> StencilApp {
    let mut app = StencilApp::new(None);
    app.run_command(Command::ShapeAddRect {
        x: 10.,
        y: 5.,
        width: 25.4,
        height: 12.7,
    });
    app.set_selection([1]);
    app
}

fn handle(app: &mut StencilApp) -> ClipboardHandle {
    let ctx = eframe::egui::Context::default();
    crate::framework::install_test_clipboard(&ctx, Clipboard::new(MemoryClipboard::default()))
        .unwrap();
    app.object_clipboard = Some(ClipboardHandle::of(&ctx));
    ClipboardHandle::of(&ctx)
}

#[test]
fn menu_copy_offers_physical_size_and_svg_in_one_write() {
    let mut app = sample();
    let host = handle(&mut app);
    app.handle_menu_action(crate::TopMenuAction::Copy);
    let bytes = host.read(&[craft_objects::MIME]).unwrap().unwrap().data;
    let decoded = bundle::decode(&bytes, &limits()).unwrap();
    assert!((decoded.payload.bounds.unwrap().width() - 72.).abs() < 1e-8);
    assert!(host.read_text().unwrap().unwrap().contains("<svg"));
    assert!(host.read(&[SVG]).unwrap().is_some());
    assert!(host.own_copy::<Clip>().is_some());
    app.clipboard_paste(PasteMode::InPlace);
    assert_eq!(app.engine.doc.shape_count(), 2);
    assert!(app.engine.undo());
    assert_eq!(app.engine.doc.shape_count(), 1);
}

#[test]
fn a_foreign_copy_supersedes_our_snapshot_and_a_bad_offer_never_replays_it() {
    let mut app = sample();
    let host = handle(&mut app);
    app.clipboard_copy();
    let mut payload = fixtures::minimal();
    payload.nodes[0].transform = Some(Affine::translate((72., 36.)));
    let bytes = bundle::encode(&payload, &limits()).unwrap();
    assert_eq!(
        host.offer(&[ClipItem::custom(craft_objects::MIME, bytes)])
            .unwrap(),
        Written::Written
    );
    app.clipboard_paste(PasteMode::InPlace);
    let shape = app.engine.doc.get_shape(2).unwrap();
    let bounds = shape.path.bounding_box();
    assert!((bounds.x0 - 25.4).abs() < 1e-8);
    assert!((bounds.y0 - 12.7).abs() < 1e-8);
    assert_eq!(shape.production.fill_color.as_deref(), Some("#4080bf"));
    for item in [
        ClipItem::custom(craft_objects::MIME, vec![1u8, 2, 3]),
        ClipItem::Text("new text".into()),
    ] {
        assert_eq!(host.offer(&[item]).unwrap(), Written::Written);
        app.clipboard_paste(PasteMode::Offset);
        assert_eq!(app.engine.doc.shape_count(), 2);
    }
}

#[test]
fn nested_groups_cubic_compound_and_paint_round_trip() {
    let mut doc = Document::default();
    let mut path = BezPath::new();
    path.move_to((3., 1.));
    path.curve_to((6., 0.), (14., 6.), (17., 1.));
    path.line_to((3., 9.));
    path.close_path();
    path.move_to((4., 3.));
    path.line_to((6., 4.));
    path.line_to((4., 6.));
    path.close_path();
    for _ in 0..3 {
        doc.push_shape(0, path.clone()).unwrap();
    }
    let style = &mut doc.get_shape_mut(1).unwrap().production;
    style.line_color = Some("#00aa44".into());
    style.stroke_width_mm = Some(0.4);
    style.fill_color = Some("#330000".into());
    doc.groups = vec![
        Group {
            id: 2,
            name: "parent".into(),
            children: vec![GroupChild::Group(1), GroupChild::Shape(3)],
        },
        Group {
            id: 1,
            name: "inner".into(),
            children: vec![GroupChild::Shape(1), GroupChild::Shape(2)],
        },
    ];
    let bytes = write::encode(&Clip::artwork(doc).unwrap()).unwrap();
    let (clip, loss) = read::decode(&bytes).unwrap();
    assert!(!loss);
    assert_eq!(clip.groups().len(), 2);
    assert_eq!(clip.groups()[1].name, "parent");
    let shape = clip.shapes().next().unwrap();
    assert_eq!(shape.production.line_color.as_deref(), Some("#00aa44"));
    assert!((shape.production.stroke_width_mm.unwrap() - 0.4).abs() < 1e-8);
    assert_eq!(
        shape
            .path
            .elements()
            .iter()
            .filter(|e| matches!(e, kurbo::PathEl::ClosePath))
            .count(),
        2
    );
    assert!(
        shape
            .path
            .elements()
            .iter()
            .any(|e| matches!(e, kurbo::PathEl::CurveTo(..)))
    );
    let mut app = sample();
    app.run_command(Command::ShapeAddRect {
        x: 50.,
        y: 5.,
        width: 4.,
        height: 2.,
    });
    app.engine.doc.groups.push(Group {
        id: u64::MAX,
        name: "existing".into(),
        children: vec![GroupChild::Shape(1), GroupChild::Shape(2)],
    });
    app.engine.use_clipboard(clip);
    app.clipboard_paste(PasteMode::InPlace);
    assert_eq!(app.engine.doc.groups.len(), 3, "{}", app.status);
    assert_eq!(app.engine.doc.group_shapes(u64::MAX).len(), 2);
    assert_eq!(app.selected_shapes.len(), 3);
}

#[test]
fn rotated_image_copies_embedded_pixels_and_cuts_only_after_writing() {
    let mut app = StencilApp::new(None);
    let host = handle(&mut app);
    let pixels = stencilcraft_raster::decode(fixtures::PNG_1X1).unwrap();
    let mut image = stencilcraft_raster::place(&pixels, "proof", 72.).unwrap();
    image.width_mm = 12.;
    image.height_mm = 5.;
    image.rotation_deg = 30.;
    image.x_mm = 8.;
    image.y_mm = 3.;
    let id = app.engine.doc.push_image(image).unwrap();
    app.selected_image = Some(id);
    app.clipboard_cut();
    assert!(app.engine.doc.images.is_empty(), "{}", app.status);
    let data = host.read(&[craft_objects::MIME]).unwrap().unwrap().data;
    let (clip, _) = read::decode(&data).unwrap();
    let pasted = &clip.images()[0];
    assert!((pasted.rotation_deg - 30.).abs() < 1e-8);
    assert!((pasted.width_mm - 12.).abs() < 1e-8);
    assert!((pasted.y_mm - 3.).abs() < 1e-8);
    assert_eq!(stencilcraft_raster::image_pixels(pasted).unwrap(), pixels);
    app.clipboard_paste(PasteMode::InPlace);
    assert_eq!(app.engine.doc.images.len(), 1);
    assert!(app.engine.undo());
    assert!(app.engine.doc.images.is_empty());
}

#[test]
fn suite_fixture_pastes_paths_and_rendered_fallbacks_in_one_undo() {
    let (clip, loss) = read::decode(fixtures::VECTOR_V1_0).unwrap();
    assert!(loss);
    assert!(clip.shapes().count() > 1);
    assert!(!clip.images().is_empty());
    let mut app = StencilApp::new(None);
    app.engine.use_clipboard(clip);
    app.clipboard_paste(PasteMode::InPlace);
    assert!(app.engine.doc.shape_count() > 1, "{}", app.status);
    assert!(!app.engine.doc.images.is_empty());
    assert!(app.engine.undo());
    assert_eq!(app.engine.doc.shape_count(), 0);
    assert!(app.engine.doc.images.is_empty());
}

#[test]
fn image_paste_event_imports_the_objects_instead_of_the_bitmap_preview() {
    use eframe::egui;
    let mut app = sample();
    let ctx = egui::Context::default();
    crate::framework::install_test_clipboard(&ctx, Clipboard::new(MemoryClipboard::default()))
        .unwrap();
    let host = ClipboardHandle::of(&ctx);
    let bytes = bundle::encode(&fixtures::minimal(), &limits()).unwrap();
    let written = host
        .offer(&[
            ClipItem::custom(craft_objects::MIME, bytes),
            ClipItem::custom(PNG, fixtures::PNG_1X1),
        ])
        .unwrap();
    assert_eq!(written, Written::Written);
    app.object_clipboard = Some(host);
    let preview = egui::ColorImage::filled([1, 1], egui::Color32::BLACK);
    for events in [vec![], vec![egui::Event::PasteImage(Arc::new(preview))]] {
        let mut output = ctx.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                crate::framework::host_canvas(ui.ctx(), ui.scope_id());
                app.handle_keyboard_shortcuts(ui.ctx());
            },
        );
        output.textures_delta.clear();
    }
    assert_eq!(app.engine.doc.shape_count(), 2, "{}", app.status);
    assert!(app.engine.doc.images.is_empty());
}

#[test]
fn fenced_cut_keeps_the_selection_and_the_document() {
    let mut app = sample();
    let ctx = eframe::egui::Context::default();
    let mut clipboard = Clipboard::new(MemoryClipboard::default());
    clipboard.set_synthetic(true);
    crate::framework::install_test_clipboard(&ctx, clipboard).unwrap();
    app.object_clipboard = Some(ClipboardHandle::of(&ctx));
    app.clipboard_cut();
    assert_eq!(app.selected_shapes, [1]);
    assert_eq!(app.engine.doc.shape_count(), 1);
    assert!(app.status.contains("clipboard"));
}

#[test]
fn portable_copy_omits_hidden_contours_but_native_copy_keeps_them_editable() {
    let mut app = sample();
    let host = handle(&mut app);
    let shape = app.engine.doc.get_shape_mut(1).unwrap();
    shape.path.move_to((300., 300.));
    shape.path.line_to((305., 300.));
    shape.production.hidden_contours.push(1);
    app.clipboard_copy();
    let data = host.read(&[craft_objects::MIME]).unwrap().unwrap().data;
    let (portable, _) = read::decode(&data).unwrap();
    assert!(portable.shapes().next().unwrap().path.bounding_box().x1 < 40.);
    let native = host.own_copy::<Clip>().unwrap();
    let original = native.shapes().next().unwrap();
    assert!(original.path.bounding_box().x1 > 300.);
    assert_eq!(original.production.hidden_contours, [1]);
}

#[test]
fn desktop_clipboard_events_reach_the_canvas_in_the_full_shell() {
    use eframe::egui::Event;
    let mut h = egui_kittest::Harness::builder()
        .with_size([1400., 900.])
        .with_context_setup(|ctx| {
            crate::framework::install_test_clipboard(
                ctx,
                Clipboard::new(MemoryClipboard::default()),
            )
            .unwrap();
        })
        .build_eframe(|cc| {
            let mut app = sample();
            app.object_clipboard = Some(ClipboardHandle::of(&cc.egui_ctx));
            app
        });
    h.run_steps(8);
    h.event(Event::Copy);
    h.run_steps(3);
    let host = h.state().object_clipboard.as_ref().unwrap();
    assert!(host.read(&[craft_objects::MIME]).unwrap().is_some());
    h.event(Event::Paste(String::new()));
    h.run_steps(3);
    assert_eq!(h.state().engine.doc.shape_count(), 2);
    h.event(Event::Cut);
    h.run_steps(3);
    assert_eq!(h.state().engine.doc.shape_count(), 1);
    assert!(h.state_mut().engine.undo());
    assert_eq!(h.state().engine.doc.shape_count(), 2);
}

#[test]
fn text_and_modal_clipboard_commands_never_replay_on_the_canvas() {
    use eframe::{App as _, egui};
    let ctx = egui::Context::default();
    crate::framework::install_test_clipboard(&ctx, Clipboard::new(MemoryClipboard::default()))
        .unwrap();
    let mut app = sample();
    app.object_clipboard = Some(ClipboardHandle::of(&ctx));
    app.clipboard_copy();
    let leave_for_editor = |app: &mut StencilApp| {
        let mut input = egui::RawInput {
            events: vec![egui::Event::Paste("letters".into()), egui::Event::Cut],
            ..Default::default()
        };
        app.raw_input_hook(&ctx, &mut input);
        assert!(
            matches!(input.events.as_slice(), [egui::Event::Paste(text), egui::Event::Cut] if text == "letters")
        );
    };
    app.new_doc.open = true;
    leave_for_editor(&mut app);
    app.new_doc.open = false;
    app.begin_text_at(stencilcraft_geom::Point::new(5., 5.));
    leave_for_editor(&mut app);
    app.end_text_session();
    app.handle_keyboard_shortcuts(&ctx);
    assert_eq!(app.engine.doc.shape_count(), 1);
}

#[test]
fn svg_contains_each_selected_shape_once_even_without_an_operation() {
    let mut app = sample();
    let host = handle(&mut app);
    app.engine.doc.operations.clear();
    app.clipboard_copy();
    let svg = host.read_text().unwrap().unwrap();
    assert_eq!(svg.matches("<path").count(), 1, "{svg}");
    assert!(app.engine.doc.operations.is_empty());
}

#[test]
fn empty_contours_are_pruned_only_from_the_portable_selection() {
    let mut app = sample();
    let host = handle(&mut app);
    app.run_command(Command::ShapeAddRect {
        x: 70.,
        y: 5.,
        width: 8.,
        height: 4.,
    });
    app.engine
        .doc
        .get_shape_mut(2)
        .unwrap()
        .production
        .hidden_contours
        .push(0);
    app.set_selection([2]);
    app.clipboard_cut();
    assert_eq!(app.engine.doc.shape_count(), 2);
    assert!(host.own_copy::<Clip>().is_none());
    app.set_selection([1, 2]);
    app.group_selection();
    app.clipboard_copy();
    let data = host.read(&[craft_objects::MIME]).unwrap().unwrap().data;
    let (portable, _) = read::decode(&data).unwrap();
    assert_eq!(portable.shapes().count(), 1);
    assert_eq!(
        host.read_text().unwrap().unwrap().matches("<path").count(),
        1
    );
    let native = host.own_copy::<Clip>().unwrap();
    assert_eq!(native.shapes().count(), 2);
    assert_eq!(native.groups().len(), 1);
}

#[test]
fn mixed_shape_and_multi_image_copy_cut_paste_round_trips_in_one_undo() {
    let mut app = sample();
    let host = handle(&mut app);
    let pixels = stencilcraft_raster::decode(fixtures::PNG_1X1).unwrap();
    let mut img1 = stencilcraft_raster::place(&pixels, "a.png", 72.).unwrap();
    img1.x_mm = 2.;
    let mut img2 = stencilcraft_raster::place(&pixels, "b.png", 72.).unwrap();
    img2.x_mm = 20.;
    let id1 = app.engine.doc.push_image(img1).unwrap();
    let id2 = app.engine.doc.push_image(img2).unwrap();
    app.selected_shapes = vec![1];
    app.selected_images = vec![id1, id2];
    app.selected_image = Some(id2);

    app.clipboard_cut();
    assert_eq!(app.engine.doc.shape_count(), 0, "{}", app.status);
    assert!(app.engine.doc.images.is_empty());
    assert!(app.selected_shapes.is_empty());
    assert!(app.selected_images.is_empty());
    assert!(app.selected_image.is_none());

    // Single undo restores both shape and both images.
    assert!(app.engine.undo());
    assert_eq!(app.engine.doc.shape_count(), 1);
    assert_eq!(app.engine.doc.images.len(), 2);

    // Portable bundle carries the shape and both images.
    let data = host.read(&[craft_objects::MIME]).unwrap().unwrap().data;
    let (portable, _) = read::decode(&data).unwrap();
    assert_eq!(portable.shapes().count(), 1);
    assert_eq!(portable.images().len(), 2);

    // Paste adds and selects both the shape and both images.
    app.clipboard_paste(PasteMode::InPlace);
    assert_eq!(app.engine.doc.shape_count(), 2);
    assert_eq!(app.engine.doc.images.len(), 4);
    assert_eq!(app.selected_shapes.len(), 1);
    assert_eq!(app.selected_images.len(), 2);
    assert_eq!(app.selected_image, app.selected_images.last().copied());
}

#[test]
fn paste_falls_back_to_svg_and_png_when_craft_objects_is_absent_or_invalid() {
    let mut app = StencilApp::new(None);
    let host = handle(&mut app);

    // SVG-only clipboard (with an invalid Craft Objects flavor beside it):
    // separate nearly-touching open paths stay distinct (no DXF endpoint joining).
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="40mm" height="20mm" viewBox="0 0 40 20"><path d="M0 1L10 1"/><path d="M10.02 1L20 1"/></svg>"#;
    assert_eq!(
        host.offer(&[
            ClipItem::custom(craft_objects::MIME, vec![1u8, 2, 3]),
            ClipItem::custom(SVG, svg.as_slice()),
        ])
        .unwrap(),
        Written::Written
    );
    app.clipboard_paste(PasteMode::InPlace);
    assert_eq!(app.engine.doc.shape_count(), 2, "{}", app.status);

    // SVG with unsupported elements propagates the lossy notice.
    let lossy_svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="40mm" height="20mm" viewBox="0 0 40 20"><text x="2" y="10">Hi</text><rect x="2" y="3" width="10" height="8"/></svg>"#;
    assert_eq!(
        host.offer(&[ClipItem::custom(SVG, lossy_svg.as_slice())])
            .unwrap(),
        Written::Written
    );
    app.clipboard_paste(PasteMode::InPlace);
    assert_eq!(app.engine.doc.shape_count(), 3, "{}", app.status);
    assert!(
        app.status.contains("simplified or omitted"),
        "expected lossy notice, got: {}",
        app.status
    );

    // PNG-only clipboard.
    assert_eq!(
        host.offer(&[ClipItem::custom(PNG, fixtures::PNG_1X1)])
            .unwrap(),
        Written::Written
    );
    app.clipboard_paste(PasteMode::InPlace);
    assert_eq!(app.engine.doc.images.len(), 1, "{}", app.status);
    assert_eq!(app.selected_images.len(), 1);
}
