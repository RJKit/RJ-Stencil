use super::*;
use crate::Command;
use crate::text::{SINGLE_LINE_FAMILY, TextAdd, TextEdit};
use stencilcraft_doc::{FontSpec, IDENTITY_TRANSFORM, TextAlign, TextFlow};

/// The built-in single-stroke family: there whether or not the machine has fonts.
fn spec(text: &str, x: f64, y: f64) -> TextSpec {
    TextSpec {
        text: text.to_string(),
        font: FontSpec {
            family: SINGLE_LINE_FAMILY.to_string(),
            style: "Regular".to_string(),
            file: None,
        },
        size: 24.0,
        x,
        y,
        alignment: TextAlign::Left,
        letter_spacing: 0.0,
        line_spacing: 100.0,
        kerning: true,
        vertical: false,
        weld: false,
        flow: TextFlow::Straight,
        letters: Vec::new(),
        transform: IDENTITY_TRANSFORM,
        wrap_width_mm: None,
        underline: false,
    }
}

fn add_text(engine: &mut Engine, text: &str, x: f64, y: f64) -> u64 {
    match engine
        .run(Command::TextAdd(TextAdd {
            spec: spec(text, x, y),
            style: None,
        }))
        .unwrap()
    {
        Effect::ShapeAdded { id } => id,
        other => panic!("{other:?}"),
    }
}

/// A badge: a frame, a name line and a seat line. Returns the frame's id.
fn badge() -> (Engine, u64) {
    let mut engine = Engine::default();
    let Effect::ShapeAdded { id } = engine
        .run(Command::ShapeAddRect {
            x: 10.0,
            y: 10.0,
            width: 60.0,
            height: 30.0,
        })
        .unwrap()
    else {
        panic!("no frame");
    };
    add_text(&mut engine, "{name}", 14.0, 22.0);
    add_text(&mut engine, "Seat {Seat}", 14.0, 34.0);
    (engine, id)
}

fn merge(engine: &mut Engine, csv: &str, columns: Option<u32>) -> Result<MailMergeReport, String> {
    match engine.run(Command::TextMailMerge(MailMerge {
        csv: csv.to_string(),
        columns,
        gap_mm: 5.0,
    })) {
        Ok(Effect::MailMerged(report)) => Ok(report),
        Ok(other) => panic!("{other:?}"),
        Err(error) => Err(error.to_string()),
    }
}

fn texts(engine: &Engine, ids: &[u64]) -> Vec<String> {
    ids.iter()
        .filter_map(|id| engine.doc.get_shape(*id)?.text.as_deref())
        .map(|text| text.text.clone())
        .collect()
}

fn bounds_of(engine: &Engine, ids: &[u64]) -> Rect {
    let shapes: Vec<Shape> = ids
        .iter()
        .map(|id| engine.doc.get_shape(*id).unwrap().clone())
        .collect();
    bounds(&shapes).unwrap()
}

#[test]
fn each_row_gives_a_filled_copy_in_a_grid_and_one_undo_restores_the_template() {
    let (mut engine, frame) = badge();
    let template = engine.doc.clone();
    let report = merge(
        &mut engine,
        "name,seat\nAda,A1\nGrace,B2\nKatherine Johnson,C3\n",
        Some(2),
    )
    .unwrap();

    assert_eq!(report.rows, 3);
    assert_eq!(report.ids.len(), 9);
    assert_eq!(engine.doc.shape_count(), 9);
    assert!(report.unmatched_placeholders.is_empty());
    assert!(report.unused_columns.is_empty());
    let copies: Vec<&[u64]> = report.ids.chunks(3).collect();
    assert_eq!(texts(&engine, copies[0]), ["Ada", "Seat A1"]);
    assert_eq!(texts(&engine, copies[1]), ["Grace", "Seat B2"]);
    assert_eq!(texts(&engine, copies[2]), ["Katherine Johnson", "Seat C3"]);
    // The first copy is the template itself.
    assert_eq!(copies[0][0], frame);

    // Two per row: the second sits clear to the right, the third clear below the first, and
    // the longest name widened every cell.
    let (a, b, c) = (
        bounds_of(&engine, copies[0]),
        bounds_of(&engine, copies[1]),
        bounds_of(&engine, copies[2]),
    );
    assert!(b.x0 > a.x1 && (b.y0 - a.y0).abs() < 1e-6, "{a:?} {b:?}");
    assert!(c.y0 > a.y1 && (c.x0 - a.x0).abs() < 1e-6, "{a:?} {c:?}");
    assert!(b.x0 - a.x0 > c.width());

    // The frame is copied as it is; a copy's text is still live text that edits in place.
    let frame_size = |id: u64| engine.doc.get_shape(id).unwrap().bounds().unwrap().size();
    assert!(
        (frame_size(copies[2][0]) - frame_size(frame))
            .to_vec2()
            .hypot()
            < 1e-9
    );
    let name = copies[2][1];
    let before = engine.doc.get_shape(name).unwrap().bounds().unwrap();
    engine
        .run(Command::TextEdit(TextEdit {
            id: name,
            text: Some("Kay".to_string()),
            ..TextEdit::default()
        }))
        .unwrap();
    let after = engine.doc.get_shape(name).unwrap().bounds().unwrap();
    assert!(after.width() < before.width());
    assert!(
        (after.x0 - before.x0).abs() < 1.0,
        "the edited copy stayed in its cell"
    );
    engine.run(Command::Undo).unwrap();

    // One step back is the template; one step forward the merge again.
    let merged = engine.doc.clone();
    engine.run(Command::Undo).unwrap();
    assert_eq!(engine.doc, template);
    engine.run(Command::Redo).unwrap();
    assert_eq!(engine.doc, merged);
}

#[test]
fn copies_join_the_layers_and_operations_of_their_sources() {
    let (mut engine, _) = badge();
    let report = merge(&mut engine, "name,seat\nAda,A1\nGrace,B2\n", None).unwrap();
    let (first, second) = report.ids.split_at(3);
    for (from, copy) in first.iter().zip(second) {
        assert_eq!(
            engine.doc.layer_of_shape(*copy),
            engine.doc.layer_of_shape(*from)
        );
        for operation in &engine.doc.operations {
            assert_eq!(
                operation.members.contains(copy),
                operation.members.contains(from),
                "{}",
                operation.name
            );
        }
    }
}

#[test]
fn unmatched_placeholders_and_unused_columns_are_reported() {
    let (mut engine, _) = badge();
    add_text(&mut engine, "{ Team } {team} {name}", 14.0, 40.0);
    let report = merge(&mut engine, "Name,Seat,Notes,\nAda,A1,vip,\n", None).unwrap();
    assert_eq!(report.unmatched_placeholders, ["Team"]);
    assert_eq!(report.unused_columns, ["Notes"]);
    // The unmatched placeholder stays as written, next to the filled one.
    assert!(texts(&engine, &report.ids).contains(&"{ Team } {team} Ada".to_string()));
}

#[test]
fn quoted_fields_keep_commas_line_breaks_and_quotes() {
    let (mut engine, _) = badge();
    let report = merge(
        &mut engine,
        "name,seat\r\n\"Lovelace, Ada\",\"A\n1\"\r\n\"Grace \"\"Amazing\"\" H\",B2\r\n",
        Some(1),
    )
    .unwrap();
    assert_eq!(
        texts(&engine, &report.ids),
        [
            "Lovelace, Ada",
            "Seat A\n1",
            "Grace \"Amazing\" H",
            "Seat B2"
        ]
    );
    // A two-line seat is taller than a one-line one.
    let height = |id: u64| engine.doc.get_shape(id).unwrap().bounds().unwrap().height();
    assert!(height(report.ids[2]) > height(report.ids[5]));
}

#[test]
fn semicolon_files_blank_lines_short_rows_and_a_byte_order_mark_are_read() {
    let (mut engine, _) = badge();
    let text = csv_text("\u{feff}name;seat\n\nAda;A1\n;\nGrace;B2\n".as_bytes()).unwrap();
    let report = merge(&mut engine, &text, None).unwrap();
    assert_eq!(report.rows, 2);
    assert_eq!(texts(&engine, &report.ids)[2..], ["Grace", "Seat B2"]);
}

#[test]
fn braces_escape_and_only_well_formed_names_are_placeholders() {
    let field = |name: &str| Piece::Field(name.to_string());
    let literal = |text: &str| Piece::Literal(text.to_string());
    assert_eq!(pieces("{{name}}"), [literal("{name}")]);
    assert_eq!(
        pieces("{{{name}}}"),
        [literal("{"), field("name"), literal("}")]
    );
    assert_eq!(
        pieces("a { b {c} } {} {\n} }"),
        [literal("a { b "), field("c"), literal(" } {} {\n} }")]
    );
    assert_eq!(
        pieces("{first name}é{x"),
        [field("first name"), literal("é{x")]
    );
    let long = format!("{{{}}}", "n".repeat(MAX_NAME_CHARS + 1));
    assert_eq!(pieces(&long), [literal(&long)]);

    // Escapes are applied in the merge, and a field's own braces are not read again.
    let (mut engine, _) = badge();
    add_text(&mut engine, "{{name}} is {NAME}", 14.0, 40.0);
    let report = merge(&mut engine, "name,seat\n{seat},A1\n", None).unwrap();
    assert_eq!(
        texts(&engine, &report.ids),
        ["{seat}", "Seat A1", "{name} is {seat}"]
    );
}

#[test]
fn hidden_shapes_stay_out_and_locked_text_is_refused() {
    let (mut engine, frame) = badge();
    engine
        .run(Command::ShapesSetHidden {
            ids: vec![frame],
            hidden: true,
        })
        .unwrap();
    let report = merge(&mut engine, "name,seat\nAda,A1\nGrace,B2\n", None).unwrap();
    assert_eq!(report.ids.len(), 4);
    assert!(!report.ids.contains(&frame));

    let (mut engine, frame) = badge();
    let name = frame + 1;
    engine
        .run(Command::ShapesSetLocked {
            ids: vec![name],
            locked: true,
        })
        .unwrap();
    let before = engine.doc.clone();
    let error = merge(&mut engine, "name,seat\nAda,A1\n", None).unwrap_err();
    assert!(error.contains("locked"), "{error}");
    assert_eq!(engine.doc, before);
}

/// Inputs a merge refuses; each leaves the document and its history as they were.
fn refused() -> Vec<(&'static str, String, Option<u32>)> {
    let wide_header = (0..=MAX_COLUMNS)
        .map(|n| format!("c{n}"))
        .collect::<Vec<_>>()
        .join(",");
    vec![
        ("empty", String::new(), None),
        ("blank lines only", "\n\r\n  \n".to_string(), None),
        ("header only", "name,seat\n".to_string(), None),
        (
            "no matching column",
            "first,last\nAda,L\n".to_string(),
            None,
        ),
        ("repeated header", "name,Name \nAda,L\n".to_string(), None),
        (
            "too many rows",
            format!("name\n{}", "Ada\n".repeat(MAX_ROWS + 1)),
            None,
        ),
        (
            "too many columns",
            format!("name,{wide_header}\nAda\n"),
            None,
        ),
        (
            "thousands of columns",
            format!("name{}\nAda\n", ",".repeat(50_000)),
            None,
        ),
        (
            "field too long",
            format!("name\n{}\n", "x".repeat(MAX_FIELD_BYTES + 1)),
            None,
        ),
        (
            "header too long",
            format!("name,{}\nAda,1\n", "h".repeat(MAX_FIELD_BYTES + 1)),
            None,
        ),
        (
            "unterminated quote swallowing the rows",
            format!("name\n\"{}", "Ada\n".repeat(2000)),
            None,
        ),
        (
            "over the size cap",
            format!("name\n{}", "Ada\n".repeat(MAX_CSV_BYTES / 4 + 1)),
            None,
        ),
        (
            "a row that empties a text",
            "name,seat\nAda,A1\n ,B2\n".to_string(),
            None,
        ),
        ("zero columns", "name\nAda\n".to_string(), Some(0)),
        (
            "too many grid columns",
            "name\nAda\n".to_string(),
            Some(u32::MAX),
        ),
        ("control bytes", "name\n\0\u{1}\u{7f}\n".to_string(), None),
    ]
}

#[test]
fn refused_and_hostile_input_never_panics_and_leaves_the_document_unchanged() {
    let (mut engine, _) = badge();
    let before = engine.doc.clone();
    let revision = engine.revision();
    for (what, csv, columns) in refused() {
        let result = merge(&mut engine, &csv, columns);
        if what == "control bytes" {
            // Odd but harmless text may merge; it must not crash. Put the template back.
            if result.is_ok() {
                engine.run(Command::Undo).unwrap();
            }
            assert_eq!(engine.doc, before, "{what}");
            continue;
        }
        let error = result.expect_err(what);
        assert!(error.starts_with("text.mail-merge"), "{what}: {error}");
        assert_eq!(engine.doc, before, "{what}");
        assert_eq!(engine.revision(), revision, "{what}");
    }

    // Bytes that are not UTF-8 still decode to some text, and a file over the cap is refused.
    let text = csv_text(b"name\n\xff\xfe\xc3\x28 Ren\xe9e\n").unwrap();
    assert!(text.starts_with("name\n"));
    assert!(csv_text(&vec![b'a'; MAX_CSV_BYTES + 1]).is_err());
    for gap_mm in [f64::NAN, f64::INFINITY, -1.0, 1.0e9] {
        let result = engine.run(Command::TextMailMerge(MailMerge {
            csv: "name\nAda\n".to_string(),
            columns: None,
            gap_mm,
        }));
        assert!(result.is_err(), "{gap_mm}");
    }
    assert_eq!(engine.doc, before);
}

#[test]
fn more_shapes_than_the_cap_are_refused_before_any_copy_is_made() {
    let mut engine = Engine::default();
    add_text(&mut engine, "{n}", 5.0, 10.0);
    for k in 0..10 {
        engine
            .run(Command::ShapeAddRect {
                x: f64::from(k) * 2.0,
                y: 0.0,
                width: 1.0,
                height: 1.0,
            })
            .unwrap();
    }
    let before = engine.doc.clone();
    let rows = MAX_SHAPES / 11 + 1;
    assert!(rows <= MAX_ROWS);
    let error = merge(&mut engine, &format!("n\n{}", "7\n".repeat(rows)), None).unwrap_err();
    assert!(error.contains("shapes"), "{error}");
    assert_eq!(engine.doc, before);
}

#[test]
fn the_command_and_its_report_have_the_documented_json_form() {
    let command: Command = serde_json::from_value(serde_json::json!({
        "command": "text.mail-merge",
        "params": {"csv": "name,seat\nAda,A1\n"},
    }))
    .unwrap();
    let (mut engine, _) = badge();
    let effect = serde_json::to_value(engine.run(command).unwrap()).unwrap();
    let report = &effect["MailMerged"];
    assert_eq!(report["rows"], 1);
    assert_eq!(report["ids"].as_array().map(Vec::len), Some(3));
    assert!(report["unmatched_placeholders"].is_array());
    assert!(report["unused_columns"].is_array());
}

#[test]
fn read_csv_file_enforces_size_limit_without_full_read() {
    let dir = std::env::temp_dir().join(format!("sc-mail-merge-cap-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let ok_path = dir.join("small.csv");
    std::fs::write(&ok_path, "name\nAda\n").unwrap();
    assert_eq!(read_csv_file(&ok_path).unwrap(), "name\nAda\n");

    let big_path = dir.join("huge.csv");
    std::fs::write(&big_path, vec![b'a'; MAX_CSV_BYTES + 16]).unwrap();
    let err = read_csv_file(&big_path).unwrap_err().to_string();
    assert!(err.contains("larger than"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn locked_text_is_refused_only_when_some_row_changes_its_text() {
    let (mut engine, _) = badge();
    let tag = add_text(&mut engine, "{tag}", 14.0, 44.0);
    engine
        .run(Command::ShapesSetLocked {
            ids: vec![tag],
            locked: true,
        })
        .unwrap();

    // Every row preserves "{tag}" literally: locked text does not change, so merge succeeds.
    let report = merge(
        &mut engine,
        "name,seat,tag\nAda,A1,{tag}\nGrace,B2,{tag}\n",
        None,
    )
    .unwrap();
    assert_eq!(report.rows, 2);
    assert!(texts(&engine, &report.ids).contains(&"{tag}".to_string()));

    // Undo and try again where row 2 changes the locked text: refused atomically.
    engine.run(Command::Undo).unwrap();
    let before = engine.doc.clone();
    let err = merge(
        &mut engine,
        "name,seat,tag\nAda,A1,{tag}\nGrace,B2,VIP\n",
        None,
    )
    .unwrap_err();
    assert!(err.contains("locked"), "{err}");
    assert_eq!(engine.doc, before);
}

#[test]
fn unnamed_fields_are_checked_before_being_discarded() {
    let csv = "name,seat\nAda,A1,";
    assert!(table(&format!("{csv}{}", "x".repeat(MAX_FIELD_BYTES + 1))).is_err());
    assert!(table(&format!("{csv}{}", "x,".repeat(MAX_COLUMNS))).is_err());
    assert_eq!(
        table(&format!("{csv}extra")).unwrap().rows[0],
        ["Ada", "A1"]
    );
}
