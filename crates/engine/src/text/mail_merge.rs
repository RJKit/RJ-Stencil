//! Mail merge: the document is a template, and every data row of a CSV file gives one filled
//! copy of it, laid out in a grid.
//!
//! The placeholder rule (also in `docs/mcp.md` › Mail merge):
//!
//! - A placeholder is `{`, a name, `}` inside a live text object. The name is 1 to
//!   [`MAX_NAME_CHARS`] characters, none of them `{`, `}` or a line break.
//! - A name matches the CSV column whose header is the same text once both are trimmed of
//!   surrounding white space and compared without regard to letter case.
//! - `{{` is a literal `{` and `}}` a literal `}`.
//! - A placeholder that matches no column stays as written and is reported; a brace that
//!   starts no placeholder is ordinary text.
//! - The field's text goes in as it is (line breaks included) and is not read for
//!   placeholders again.
//!
//! The CSV text is untrusted: its size, rows, columns, field length and the shapes produced
//! are all capped, and input over a cap is refused rather than cut short.

use kurbo::{Affine, Rect, Vec2};
use serde::{Deserialize, Serialize};
use stencilcraft_doc::{Shape, TextSpec};

use super::{current_spec, fold_translation, invalid, layout, prepare};
use crate::{
    Effect, Engine, EngineError, MAX_REPLICATED_SHAPES, POINTS_PER_MM, Side,
    path_element_is_finite, side_step, transform_path,
};

const NAME: &str = "text.mail-merge";

/// Most bytes of CSV text one merge reads.
pub const MAX_CSV_BYTES: usize = 4 * 1024 * 1024;
/// Most data rows (filled copies) of one merge.
pub const MAX_ROWS: usize = 1000;
/// Most columns the header row may name.
pub const MAX_COLUMNS: usize = 100;
/// Most bytes in one header or data field.
pub const MAX_FIELD_BYTES: usize = 2000;
/// Most shapes the filled copies may hold together.
pub const MAX_SHAPES: usize = MAX_REPLICATED_SHAPES;
/// Most characters in a placeholder name.
pub const MAX_NAME_CHARS: usize = 64;
/// Largest gap between copies (mm).
const MAX_GAP_MM: f64 = 100_000.0;

/// `text.mail-merge` params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MailMerge {
    /// The CSV text: a header row that names the columns, then one row per copy. Comma,
    /// semicolon and tab delimiters are detected; rows with no text are skipped.
    pub csv: String,
    /// Copies per grid row, 1 to [`MAX_ROWS`]. Left out: as many as fit across the board
    /// from the template's left edge (at least one).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub columns: Option<u32>,
    /// Space between neighbouring copies (mm), across and down. Default 5.
    #[serde(default = "default_gap_mm")]
    pub gap_mm: f64,
}

fn default_gap_mm() -> f64 {
    5.0
}

/// What a merge did (`Effect::MailMerged`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MailMergeReport {
    /// Data rows read, which is the number of filled copies.
    pub rows: usize,
    /// Copies per grid row.
    pub columns: usize,
    /// Every shape of the filled copies, copy by copy; the first copy keeps the template's ids.
    pub ids: Vec<u64>,
    /// Placeholder names in the template that match no column, as written, in reading order.
    pub unmatched_placeholders: Vec<String>,
    /// Column headers no placeholder uses, in column order.
    pub unused_columns: Vec<String>,
}

/// A CSV file's bytes as text: a byte order mark is honoured, valid UTF-8 kept, and other
/// bytes read as a legacy single-byte encoding. Refuses a file over [`MAX_CSV_BYTES`].
pub fn csv_text(bytes: &[u8]) -> Result<String, EngineError> {
    if bytes.len() > MAX_CSV_BYTES {
        return Err(too_large(bytes.len()));
    }
    Ok(craft_csv::decode_text(bytes))
}

/// Reads a CSV file bounded to [`MAX_CSV_BYTES`] (+ 1 byte to detect overflow) and decodes it
/// as text, refusing oversized files without reading them wholly into memory.
pub fn read_csv_file(path: &std::path::Path) -> Result<String, EngineError> {
    use std::io::Read as _;
    let file = std::fs::File::open(path)
        .map_err(|e| invalid(NAME, format!("could not read {}: {e}", path.display())))?;
    let mut bytes = Vec::new();
    file.take(MAX_CSV_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| invalid(NAME, format!("could not read {}: {e}", path.display())))?;
    if bytes.len() > MAX_CSV_BYTES {
        return Err(invalid(
            NAME,
            format!("the CSV is larger than the {MAX_CSV_BYTES} byte limit"),
        ));
    }
    csv_text(&bytes)
}

fn too_large(len: usize) -> EngineError {
    invalid(
        NAME,
        format!("the CSV is {len} bytes, more than the {MAX_CSV_BYTES} limit"),
    )
}

/// One stretch of a template text.
#[derive(Debug, Clone, PartialEq)]
enum Piece {
    Literal(String),
    /// A placeholder: its name as written between the braces.
    Field(String),
}

/// The form a placeholder name and a column header are compared in.
fn key(name: &str) -> String {
    name.trim().to_lowercase()
}

/// The name of a placeholder whose `{` was just read, and the text after its `}`.
fn placeholder(after_open: &str) -> Option<(&str, &str)> {
    let end = after_open.find(['{', '}', '\n', '\r'])?;
    let (name, tail) = after_open.split_at(end);
    let rest = tail.strip_prefix('}')?;
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.chars().count() > MAX_NAME_CHARS {
        return None;
    }
    Some((name, rest))
}

/// Splits a template text into literal stretches and placeholders (the module's rule).
fn pieces(text: &str) -> Vec<Piece> {
    let mut out = Vec::new();
    let mut literal = String::new();
    let mut rest = text;
    while let Some(at) = rest.find(['{', '}']) {
        let (before, tail) = rest.split_at(at);
        literal.push_str(before);
        if let Some(after) = tail.strip_prefix("{{") {
            literal.push('{');
            rest = after;
        } else if let Some(after) = tail.strip_prefix("}}") {
            literal.push('}');
            rest = after;
        } else if let Some(after) = tail.strip_prefix('{') {
            if let Some((name, after_close)) = placeholder(after) {
                if !literal.is_empty() {
                    out.push(Piece::Literal(std::mem::take(&mut literal)));
                }
                out.push(Piece::Field(name.to_string()));
                rest = after_close;
            } else {
                literal.push('{');
                rest = after;
            }
        } else {
            literal.push('}');
            rest = tail.strip_prefix('}').unwrap_or_default();
        }
    }
    literal.push_str(rest);
    if !literal.is_empty() {
        out.push(Piece::Literal(literal));
    }
    out
}

/// The header row and the data rows of a CSV text, within the caps.
struct Table {
    /// Column headers, trimmed.
    headers: Vec<String>,
    /// The headers as [`key`] compares them.
    keys: Vec<String>,
    /// One vector per data row, as long as `headers` (short rows end in empty fields).
    rows: Vec<Vec<String>>,
}

impl Table {
    fn column(&self, name: &str) -> Option<usize> {
        let wanted = key(name);
        self.keys
            .iter()
            .position(|header| !header.is_empty() && *header == wanted)
    }
}

fn table(csv: &str) -> Result<Table, EngineError> {
    if csv.len() > MAX_CSV_BYTES {
        return Err(too_large(csv.len()));
    }
    let csv = csv.strip_prefix('\u{feff}').unwrap_or(csv);
    let delimiter = char::from(craft_csv::sniff_csv_delimiter(csv, '"'));
    let mut headers: Option<Vec<String>> = None;
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut failure: Option<EngineError> = None;
    craft_csv::parse_records(csv, delimiter, '"', MAX_COLUMNS + 1, |mut record| {
        if record.iter().all(|field| field.trim().is_empty()) {
            return true;
        }
        let row = rows.len() + 1;
        let Some(names) = &headers else {
            if record.len() > MAX_COLUMNS {
                failure = Some(invalid(
                    NAME,
                    format!("the CSV has more than {MAX_COLUMNS} columns"),
                ));
                return false;
            }
            if record.iter().any(|field| field.len() > MAX_FIELD_BYTES) {
                failure = Some(invalid(
                    NAME,
                    format!("a column header is longer than {MAX_FIELD_BYTES} bytes"),
                ));
                return false;
            }
            headers = Some(record.iter().map(|f| f.trim().to_string()).collect());
            return true;
        };
        if rows.len() >= MAX_ROWS {
            failure = Some(invalid(
                NAME,
                format!("the CSV has more than {MAX_ROWS} data rows"),
            ));
            return false;
        }
        // Fields past the last header have no name to be asked for by.
        record.resize(names.len(), String::new());
        if let Some(column) = record.iter().position(|f| f.len() > MAX_FIELD_BYTES) {
            failure = Some(invalid(
                NAME,
                format!(
                    "row {row}, column {}: the field is longer than {MAX_FIELD_BYTES} bytes",
                    column + 1
                ),
            ));
            return false;
        }
        rows.push(record);
        true
    });
    if let Some(error) = failure {
        return Err(error);
    }
    let headers = headers.ok_or_else(|| invalid(NAME, "the CSV has no header row"))?;
    if rows.is_empty() {
        return Err(invalid(NAME, "the CSV has a header row but no data rows"));
    }
    let keys: Vec<String> = headers.iter().map(|header| key(header)).collect();
    for (index, (header, wanted)) in headers.iter().zip(&keys).enumerate() {
        if header.is_empty() {
            continue;
        }
        let first = keys.iter().position(|other| other == wanted);
        if let Some(first) = first.filter(|first| *first != index) {
            return Err(invalid(
                NAME,
                format!(
                    "columns {} and {} are both named {header:?}",
                    first + 1,
                    index + 1
                ),
            ));
        }
    }
    Ok(Table {
        headers,
        keys,
        rows,
    })
}

/// A template shape, and for live text that a row changes, how to fill it.
struct Source {
    shape: Shape,
    /// The text's spec with the moves since its layout folded in, and its pieces.
    fill: Option<(TextSpec, Vec<Piece>)>,
    /// The layers and operations the shape is a member of (indices).
    layers: Vec<usize>,
    operations: Vec<usize>,
}

fn filled(pieces: &[Piece], table: &Table, row: &[String]) -> String {
    let mut out = String::new();
    for piece in pieces {
        match piece {
            Piece::Literal(text) => out.push_str(text),
            Piece::Field(name) => match table.column(name).and_then(|column| row.get(column)) {
                Some(value) => out.push_str(value),
                None => {
                    out.push('{');
                    out.push_str(name);
                    out.push('}');
                }
            },
        }
    }
    out
}

/// A source's shape for one row, moved by `offset`: live text is laid out again from its
/// filled spec, exactly as `text.edit` lays out an edited one.
fn copy(
    engine: &Engine,
    source: &Source,
    table: &Table,
    row: &[String],
    row_number: usize,
    offset: Vec2,
) -> Result<Shape, EngineError> {
    let mut shape = source.shape.clone();
    let Some((spec, pieces)) = &source.fill else {
        // Live text no row changes rides along like any moved shape.
        shape.path = transform_path(&shape.path, Affine::translate(offset));
        return Ok(shape);
    };
    let mut spec = spec.clone();
    spec.text = filled(pieces, table, row);
    if spec.text.trim().is_empty() {
        return Err(invalid(
            NAME,
            format!(
                "row {row_number} leaves the text of shape {} empty",
                shape.id
            ),
        ));
    }
    spec.transform = (Affine::translate(offset) * Affine::new(spec.transform)).as_coeffs();
    fold_translation(&mut spec);
    let command = format!("{NAME}: row {row_number}, shape {}", shape.id);
    let spec = prepare(engine, spec, &command)?;
    shape.path = layout(&spec, &command)?;
    shape.text = Some(Box::new(spec));
    Ok(shape)
}

fn bounds(shapes: &[Shape]) -> Option<Rect> {
    shapes
        .iter()
        .filter_map(|shape| stencilcraft_geom::bounds_of_shape(&shape.path))
        .reduce(|a, b| a.union(b))
}

pub(super) fn run(engine: &mut Engine, merge: MailMerge) -> Result<Effect, EngineError> {
    let MailMerge {
        csv,
        columns,
        gap_mm,
    } = merge;
    if !(gap_mm.is_finite() && (0.0..=MAX_GAP_MM).contains(&gap_mm)) {
        return Err(invalid(
            NAME,
            format!("gap {gap_mm} mm must be a number from 0 to {MAX_GAP_MM}"),
        ));
    }
    if columns.is_some_and(|n| n == 0 || n as usize > MAX_ROWS) {
        return Err(invalid(
            NAME,
            format!("columns must be from 1 to {MAX_ROWS}"),
        ));
    }
    let table = table(&csv)?;

    // The template: every shape that is not hidden.
    let mut sources = Vec::new();
    let mut used = vec![false; table.headers.len()];
    let mut unmatched: Vec<String> = Vec::new();
    for shape in engine.doc.shapes().filter(|shape| !shape.hidden) {
        let mut fill = None;
        if let Some(text) = shape.text.as_deref() {
            let pieces = pieces(&text.text);
            for piece in &pieces {
                let Piece::Field(name) = piece else { continue };
                match table.column(name) {
                    Some(column) => {
                        if let Some(flag) = used.get_mut(column) {
                            *flag = true;
                        }
                    }
                    None => {
                        let name = name.trim();
                        if !unmatched.iter().any(|seen| key(seen) == key(name)) {
                            unmatched.push(name.to_string());
                        }
                    }
                }
            }
            // Check whether any row actually changes the text (from a matched placeholder or
            // escaped braces) before rejecting a locked shape or re-laying out unchanged text.
            let changes = table
                .rows
                .iter()
                .any(|row| filled(&pieces, &table, row) != text.text);
            if changes {
                if engine.doc.shape_locked(shape.id) {
                    return Err(invalid(
                        NAME,
                        format!(
                            "shape {} is locked and its text would change; unlock it first",
                            shape.id
                        ),
                    ));
                }
                fill = Some((current_spec(engine, shape.id, NAME)?, pieces));
            }
        }
        let members = |lists: &mut dyn Iterator<Item = &Vec<u64>>| {
            lists
                .enumerate()
                .filter(|(_, members)| members.contains(&shape.id))
                .map(|(index, _)| index)
                .collect::<Vec<usize>>()
        };
        sources.push(Source {
            shape: shape.clone(),
            fill,
            layers: members(&mut engine.doc.layers.iter().map(|l| &l.members)),
            operations: members(&mut engine.doc.operations.iter().map(|o| &o.members)),
        });
    }
    if sources.is_empty() {
        return Err(invalid(
            NAME,
            "the document has no shapes to use as a template",
        ));
    }
    if !used.iter().any(|flag| *flag) {
        return Err(invalid(
            NAME,
            "no placeholder in the document's live text matches a column; \
             write one as {column name}",
        ));
    }
    let total = sources.len().saturating_mul(table.rows.len());
    if total > MAX_SHAPES {
        return Err(invalid(
            NAME,
            format!("would make {total} shapes, more than the {MAX_SHAPES} limit"),
        ));
    }

    // Every copy filled in the template's place: the grid cell holds the largest of them, so
    // a long name does not run into its neighbour.
    let mut cell: Option<Rect> = None;
    for (index, row) in table.rows.iter().enumerate() {
        let mut shapes = Vec::with_capacity(sources.len());
        for source in &sources {
            shapes.push(copy(engine, source, &table, row, index + 1, Vec2::ZERO)?);
        }
        cell = match (cell, bounds(&shapes)) {
            (Some(a), Some(b)) => Some(a.union(b)),
            (a, b) => a.or(b),
        };
    }
    let cell = cell
        .filter(|cell| cell.width().is_finite() && cell.height().is_finite())
        .ok_or_else(|| invalid(NAME, "the template has no bounds"))?;
    // The document is y down, so the step of `Side::Above` (towards larger y) is the next
    // grid row down the page.
    let across = side_step(cell, Side::Right, gap_mm);
    let down = side_step(cell, Side::Above, gap_mm);
    let per_row = match columns {
        Some(n) => n as usize,
        None => {
            let room = engine.doc.board.width_mm - cell.x0 + gap_mm;
            let fit = if across.x > 0.0 && room.is_finite() {
                (room / across.x + 1e-9).floor()
            } else {
                1.0
            };
            // Clamped to the row count, so the cast is small.
            fit.clamp(1.0, table.rows.len() as f64) as usize
        }
    };
    if (per_row > 1 && across.x <= 0.0) || (table.rows.len() > per_row && down.y <= 0.0) {
        return Err(invalid(
            NAME,
            "a template with no width or height needs a positive gap",
        ));
    }

    let mut next_id = engine.doc.next_shape_id;
    let mut ids = Vec::with_capacity(total);
    let mut added: Vec<(&Source, Shape)> = Vec::new();
    for (index, row) in table.rows.iter().enumerate() {
        let offset = across * (index % per_row) as f64 + down * (index / per_row) as f64;
        for source in &sources {
            let mut shape = copy(engine, source, &table, row, index + 1, offset)?;
            // The session stores points; a copy must stay finite in both units.
            let finite = transform_path(&shape.path, Affine::scale(POINTS_PER_MM))
                .elements()
                .iter()
                .chain(shape.path.elements())
                .all(path_element_is_finite);
            if !finite {
                return Err(invalid(
                    NAME,
                    format!(
                        "row {} lands outside the finite coordinate range",
                        index + 1
                    ),
                ));
            }
            if index == 0 {
                ids.push(shape.id);
                if let Some(slot) = engine.doc.get_shape_mut(shape.id) {
                    *slot = shape;
                }
            } else {
                shape.id = next_id;
                next_id = next_id
                    .checked_add(1)
                    .ok_or_else(|| EngineError::Internal("shape ids exhausted".to_string()))?;
                ids.push(shape.id);
                added.push((source, shape));
            }
        }
    }
    // A copy joins the layers and operations of the shape it was made from.
    for (source, shape) in added {
        for layer in &source.layers {
            if let Some(layer) = engine.doc.layers.get_mut(*layer) {
                layer.members.push(shape.id);
            }
        }
        for operation in &source.operations {
            if let Some(operation) = engine.doc.operations.get_mut(*operation) {
                operation.members.push(shape.id);
            }
        }
        engine.doc.shapes.push(shape);
    }
    engine.doc.next_shape_id = next_id;

    let unused_columns = table
        .headers
        .iter()
        .zip(&used)
        .filter(|(header, used)| !**used && !header.is_empty())
        .map(|(header, _)| header.clone())
        .collect();
    Ok(Effect::MailMerged(MailMergeReport {
        rows: table.rows.len(),
        columns: per_row,
        ids,
        unmatched_placeholders: unmatched,
        unused_columns,
    }))
}

#[cfg(test)]
mod tests;
