//! File import into a StencilCraft document: SVG/SVGZ, DXF, HP-GL, `.cdr`/`.cmx`, PDF, EPS/PS,
//! Illustrator `.ai`, and raster images placed as an image object to trace. Detection, reader
//! selection, codecs, and vector parsing come from craft-libs; this crate maps their neutral
//! results into Stencil data.
//!
//! Vector art comes in "as is" (1:1, the source page as the board) or fitted to a
//! page, and open paths whose endpoints meet within a tolerance can be joined into
//! polylines (DXF drawings are often loose `LINE`s). Only path geometry is read: fills,
//! text and embedded images in vector files are not (`.cdr`/`.cmx` also keep fill colours).
//! SVG source tags, classes, layers and stroke colors are retained when they affect Stencil's
//! layer/style mapping.

mod cdr;
mod handlers;
mod plt;
mod render;

use std::collections::HashMap;

use kurbo::{BezPath, PathEl, Point, Shape as _};
use stencilcraft_doc::{CutStyle, Document, Layer, Operation, OperationKind, OperationSettings};

/// The production pass kind a legacy `CutStyle` maps to.
fn kind_of(style: CutStyle) -> OperationKind {
    match style {
        CutStyle::Cut => OperationKind::Cut,
        CutStyle::Engrave => OperationKind::Engrave,
    }
}

/// Finds the operation for `(name, style, color)`, or creates it.
fn ensure_operation(doc: &mut Document, name: &str, style: CutStyle, color: Option<String>) -> u64 {
    let kind = kind_of(style);
    if let Some(op) = doc
        .operations
        .iter()
        .find(|o| o.name == name && o.kind == kind && o.color == color)
    {
        return op.id;
    }
    let id = doc.next_operation_id();
    doc.operations.push(Operation {
        id,
        name: name.to_string(),
        kind,
        settings: OperationSettings::default(),
        color,
        visible: true,
        locked: false,
        members: Vec::new(),
        icon: None,
    });
    id
}

pub use handlers::{FORMAT_CAPABILITIES, FormatCapabilities, write_document};
pub use render::{RenderFormat, render, render_document};

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("{name}: {message}")]
    Bad { name: String, message: String },
}

/// Format families recognized by the shared import registry.
pub use craft_file_import::ImportFormat as Format;
pub const MAX_SHAPES: usize = craft_file_import::MAX_SHAPES;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ImportOptions {
    /// Scale vector art uniformly to fit `page_mm` (else 1:1, "as is").
    pub fit_to_page: bool,
    /// The page `fit_to_page` fills, millimetres (width, height).
    pub page_mm: (f64, f64),
    /// Join loose, ungrouped open paths whose endpoints are within `join_tolerance_mm`.
    /// Explicitly grouped artwork and compound shapes keep their source geometry.
    pub join: bool,
    pub join_tolerance_mm: f64,
    /// Raster images: fallback pixels per inch when embedded DPI is absent or ignored.
    pub dpi: f64,
    /// Raster images: prefer embedded DPI metadata (PNG pHYs, JPEG JFIF/EXIF) over `dpi`.
    pub use_embedded_dpi: bool,
}

impl Default for ImportOptions {
    fn default() -> Self {
        Self {
            fit_to_page: false,
            page_mm: (100.0, 150.0),
            join: true,
            join_tolerance_mm: 0.05,
            dpi: 96.0,
            use_embedded_dpi: true,
        }
    }
}

fn bad(name: &str, message: impl std::fmt::Display) -> ImportError {
    ImportError::Bad {
        name: name.to_string(),
        message: message.to_string(),
    }
}

/// Read a file (bounded) and import it.
pub fn import_file(path: &str, options: &ImportOptions) -> Result<Document, ImportError> {
    import_bytes(&read_bounded(path)?, path, options)
}

/// [`import_file`], also returning what was left out of a CDR, CMX or HP-GL drawing, to show
/// the user.
pub fn import_file_with_warnings(
    path: &str,
    options: &ImportOptions,
) -> Result<(Document, Vec<String>), ImportError> {
    import_bytes_with_warnings(&read_bounded(path)?, path, options)
}

fn read_bounded(path: &str) -> Result<Vec<u8>, ImportError> {
    let size = std::fs::metadata(path).map_err(|e| bad(path, e))?.len();
    if size > craft_file_import::MAX_INPUT_BYTES as u64 {
        return Err(bad(path, "the file exceeds the 64 MiB input limit"));
    }
    std::fs::read(path).map_err(|e| bad(path, e))
}

/// Import file contents; `name` picks the format when the bytes don't, and labels errors.
pub fn import_bytes(
    bytes: &[u8],
    name: &str,
    options: &ImportOptions,
) -> Result<Document, ImportError> {
    let (document, warnings) = import_bytes_with_warnings(bytes, name, options)?;
    for warning in warnings {
        eprintln!("{name}: {warning}");
    }
    Ok(document)
}

/// [`import_bytes`], returning the warnings of [`import_file_with_warnings`].
pub fn import_bytes_with_warnings(
    bytes: &[u8],
    name: &str,
    options: &ImportOptions,
) -> Result<(Document, Vec<String>), ImportError> {
    if bytes.len() > craft_file_import::MAX_INPUT_BYTES {
        return Err(bad(name, "the file exceeds the 64 MiB input limit"));
    }
    if let Some(kind) = cdr::detect(name, bytes) {
        return cdr::import(kind, bytes, name, options);
    }
    if let Some(plot) = plt::import(bytes, name, options) {
        return plot;
    }
    let format = craft_file_import::format_for(name, bytes)
        .ok_or_else(|| bad(name, "unrecognised or unsupported import format"))?;
    read_format(format, bytes, name, options).map(|document| (document, Vec::new()))
}

pub(crate) fn read_format(
    format: Format,
    bytes: &[u8],
    name: &str,
    options: &ImportOptions,
) -> Result<Document, ImportError> {
    let detected = craft_file_import::format_for(name, bytes)
        .ok_or_else(|| bad(name, "unrecognised or unsupported import format"))?;
    if detected != format {
        return Err(bad(
            name,
            "selected import handler does not match the detected file format",
        ));
    }
    if matches!(format, Format::Svg | Format::Svgz) {
        let imported = stencilcraft_svg::import_bytes_with_warnings_policy(
            bytes,
            name,
            &stencilcraft_svg::ImportPolicy {
                legacy_style_operations: true,
            },
        )
        .map_err(|error| bad(name, error))?;
        for warning in &imported.warnings {
            eprintln!("{name}: {warning}");
        }
        return apply_vector_options(imported.document, name, options);
    }
    let imported =
        craft_file_import::import(name, bytes, Default::default()).map_err(|e| bad(name, e))?;
    imported_document(imported, name, options)
}

/// Adapt a neutral shared import result, then apply Stencil document options.
fn imported_document(
    imported: craft_file_import::Imported,
    name: &str,
    options: &ImportOptions,
) -> Result<Document, ImportError> {
    validate_options(name, options)?;
    let doc = match imported {
        craft_file_import::Imported::Raster(image) => {
            let pixels = craft_raster_codecs::common::Pixels::from_raw(
                image.width,
                image.height,
                image.rgba,
            )
            .ok_or_else(|| {
                bad(
                    name,
                    "shared raster decoder returned an invalid pixel buffer",
                )
            })?;
            let label = name.rsplit(['/', '\\']).next().unwrap_or(name);
            let (dpi_x, dpi_y) = image
                .dpi
                .filter(|_| options.use_embedded_dpi)
                .map(|(x, y)| (f64::from(x), f64::from(y)))
                .filter(|(x, y)| {
                    x.is_finite()
                        && y.is_finite()
                        && (1.0..=10_000.0).contains(x)
                        && (1.0..=10_000.0).contains(y)
                })
                .unwrap_or((options.dpi, options.dpi));
            let image = stencilcraft_raster::place_with_dpi_xy(&pixels, label, dpi_x, dpi_y)
                .map_err(|e| bad(name, e))?;
            let mut doc = Document {
                board: stencilcraft_doc::Board {
                    width_mm: image.width_mm,
                    height_mm: image.height_mm,
                },
                ..Document::default()
            };
            doc.push_image(image).map_err(|e| bad(name, e))?;
            return Ok(doc);
        }
        craft_file_import::Imported::Vector(scene) => {
            for warning in &scene.warnings {
                eprintln!("{name}: {warning}");
            }
            if scene.dropped_warnings > 0 {
                eprintln!(
                    "{name}: {} additional import warnings omitted",
                    scene.dropped_warnings
                );
            }
            vector_document(scene, name)?
        }
    };
    apply_vector_options(doc, name, options)
}

fn apply_vector_options(
    mut doc: Document,
    name: &str,
    options: &ImportOptions,
) -> Result<Document, ImportError> {
    validate_options(name, options)?;
    if options.join {
        join_document(&mut doc, options.join_tolerance_mm);
    }
    if options.fit_to_page {
        fit(&mut doc, options.page_mm);
    }
    doc.validate().map_err(|e| bad(name, e))?;
    Ok(doc)
}

fn validate_options(name: &str, options: &ImportOptions) -> Result<(), ImportError> {
    let (fit_w, fit_h) = options.page_mm;
    if options.fit_to_page
        && !(fit_w.is_finite() && fit_h.is_finite() && fit_w > 0.0 && fit_h > 0.0)
    {
        return Err(bad(name, "the page to fit must be a positive size"));
    }
    if options.join
        && !(options.join_tolerance_mm.is_finite()
            && (0.0..=10.0).contains(&options.join_tolerance_mm))
    {
        return Err(bad(name, "join tolerance must be 0–10 mm"));
    }
    Ok(())
}

/// Map generic shared paths and source labels into StencilCraft's layers and cut/engrave styles.
fn vector_document(
    scene: craft_file_import::VectorScene,
    name: &str,
) -> Result<Document, ImportError> {
    if !(scene.width_mm.is_finite()
        && scene.height_mm.is_finite()
        && scene.width_mm > 0.0
        && scene.height_mm > 0.0)
    {
        return Err(bad(name, "the vector page has invalid dimensions"));
    }
    if scene.shapes.len() > MAX_SHAPES {
        return Err(bad(name, format!("more than {MAX_SHAPES} paths")));
    }
    let mut doc = Document {
        board: stencilcraft_doc::Board {
            width_mm: scene.width_mm,
            height_mm: scene.height_mm,
        },
        layers: vec![Layer::new("cut")],
        ..Document::default()
    };
    ensure_operation(&mut doc, "cut", CutStyle::Cut, None);
    let mut layers = HashMap::<(String, bool, Option<String>), (usize, u64)>::new();
    let cut_op = doc.operations[0].id;
    layers.insert(("cut".into(), false, None), (0, cut_op));
    for source in scene.shapes {
        if source.path.elements().is_empty() {
            continue;
        }
        let classes = source
            .class
            .as_deref()
            .unwrap_or("")
            .split_ascii_whitespace();
        let style = if source.tag.as_deref() == Some("engrave")
            || classes.clone().any(|class| class == "stencilcraft-engrave")
        {
            CutStyle::Engrave
        } else {
            CutStyle::Cut
        };
        let layer_name = source.layer.unwrap_or_else(|| match style {
            CutStyle::Cut => "cut".into(),
            CutStyle::Engrave => "engrave".into(),
        });
        let color = source
            .stroke_rgb
            .map(|[red, green, blue]| format!("#{red:02x}{green:02x}{blue:02x}"));
        let key = (
            layer_name.clone(),
            style == CutStyle::Engrave,
            color.clone(),
        );
        let (layer_index, op_id) = if let Some(entry) = layers.get(&key) {
            *entry
        } else {
            doc.layers.push(Layer::new(layer_name.clone()));
            let index = doc.layers.len() - 1;
            let op_id = ensure_operation(&mut doc, &layer_name, style, color.clone());
            layers.insert(key, (index, op_id));
            (index, op_id)
        };
        let shape_id = doc
            .push_shape(layer_index, source.path)
            .map_err(|e| bad(name, e))?
            .id;
        if let Some(shape) = doc.get_shape_mut(shape_id) {
            shape.production.line_color = color;
        }
        if let Some(op) = doc.operations.iter_mut().find(|o| o.id == op_id) {
            op.members.push(shape_id);
        }
    }
    doc.validate().map_err(|e| bad(name, e))?;
    Ok(doc)
}

/// Scale the art uniformly to fill the page, its corner at the page's.
#[allow(dead_code)]
fn fit(doc: &mut Document, (page_w, page_h): (f64, f64)) {
    let bounds = (0..doc.layers.len())
        .filter_map(|i| doc.layer_bounds(i))
        .reduce(|a, b| a.union(b));
    doc.board.width_mm = page_w;
    doc.board.height_mm = page_h;
    let Some(bounds) = bounds else {
        return;
    };
    let scale = [page_w / bounds.width(), page_h / bounds.height()]
        .into_iter()
        .filter(|s| s.is_finite() && *s > 0.0)
        .reduce(f64::min)
        .unwrap_or(1.0);
    let transform =
        kurbo::Affine::scale(scale) * kurbo::Affine::translate(-bounds.origin().to_vec2());
    for shape in &mut doc.shapes {
        shape.path = transform * shape.path.clone();
    }
}

/// Join open subpaths, per layer, into chains; a chain that comes back to its start
/// within the tolerance is closed. Closed subpaths are left alone.
fn join_document(doc: &mut Document, tolerance: f64) {
    let mut next_id = doc.next_shape_id;
    let grouped = doc.group_parent_map();
    for li in 0..doc.layers.len() {
        let mut open: Vec<BezPath> = Vec::new();
        let mut kept: Vec<stencilcraft_doc::Shape> = Vec::new();
        let old_members = std::mem::take(&mut doc.layers[li].members);
        let op_id = doc
            .operations
            .iter()
            .find(|o| o.members.iter().any(|m| old_members.contains(m)))
            .map(|o| o.id);
        let line_color = op_id
            .and_then(|id| doc.operations.iter().find(|o| o.id == id))
            .and_then(|o| o.color.clone());
        for op in &mut doc.operations {
            op.members.retain(|m| !old_members.contains(m));
        }
        for id in old_members {
            let Some(pos) = doc.shapes.iter().position(|s| s.id == id) else {
                continue;
            };
            let mut shape = doc.shapes.remove(pos);
            let contours = subpaths(&shape.path);
            if grouped.contains_key(&stencilcraft_doc::GroupChild::Shape(id)) || contours.len() > 1
            {
                // Joining loose endpoints must not split a compound path or detach it from
                // the source group. Keep identity, order and artwork attributes.
                kept.push(shape);
                continue;
            }
            let mut closed = BezPath::new();
            for sub in contours {
                if matches!(sub.elements().last(), Some(PathEl::ClosePath)) {
                    closed.extend(sub.elements().iter().copied());
                } else if sub.elements().len() > 1 {
                    open.push(sub);
                }
            }
            if !closed.elements().is_empty() {
                shape.path = closed;
                kept.push(shape);
            }
        }
        // A layer carries one operation, so all its open subpaths join together.
        for path in join(open, tolerance) {
            kept.push(stencilcraft_doc::Shape {
                id: next_id,
                path,
                hidden: false,
                locked: false,
                text: None,
                production: stencilcraft_doc::ShapeProduction {
                    line_color: line_color.clone(),
                    ..Default::default()
                },
            });
            next_id = next_id.saturating_add(1);
        }
        for shape in &kept {
            doc.layers[li].members.push(shape.id);
        }
        if let Some(op_id) = op_id
            && let Some(op) = doc.operations.iter_mut().find(|o| o.id == op_id)
        {
            op.members.extend(kept.iter().map(|s| s.id));
        }
        doc.shapes.extend(kept);
    }
    doc.next_shape_id = next_id;
}

fn subpaths(path: &BezPath) -> Vec<BezPath> {
    let mut out: Vec<BezPath> = Vec::new();
    for element in path.elements() {
        match (element, out.last_mut()) {
            (PathEl::MoveTo(_), _) | (_, None) => out.push(BezPath::from_vec(vec![*element])),
            (_, Some(current)) => current.push(*element),
        }
    }
    out.retain(|p| matches!(p.elements().first(), Some(PathEl::MoveTo(_))));
    out
}

fn ends(path: &BezPath) -> Option<(Point, Point)> {
    let start = match path.elements().first() {
        Some(PathEl::MoveTo(p)) => *p,
        _ => return None,
    };
    Some((
        start,
        path.elements()
            .last()
            .and_then(PathEl::end_point)
            .unwrap_or(start),
    ))
}

/// Greedy endpoint chaining through a grid hash of cell size `tolerance`.
pub fn join(paths: Vec<BezPath>, tolerance: f64) -> Vec<BezPath> {
    let cell = tolerance.max(1e-9);
    let key = |p: Point| ((p.x / cell).floor() as i64, (p.y / cell).floor() as i64);
    let mut grid: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
    let ends: Vec<Option<(Point, Point)>> = paths.iter().map(ends).collect();
    for (i, e) in ends.iter().enumerate() {
        if let Some((a, b)) = e {
            grid.entry(key(*a)).or_default().push(i);
            if key(*a) != key(*b) {
                grid.entry(key(*b)).or_default().push(i);
            }
        }
    }
    let mut used = vec![false; paths.len()];
    // The nearest unused path with an endpoint near `p`, and whether that is its end.
    let find = |p: Point, used: &[bool]| -> Option<(usize, bool)> {
        let (kx, ky) = key(p);
        let mut best: Option<(f64, usize, bool)> = None;
        for dx in -1..=1 {
            for dy in -1..=1 {
                let cell = (kx.saturating_add(dx), ky.saturating_add(dy));
                for &j in grid.get(&cell).into_iter().flatten() {
                    if used.get(j).copied().unwrap_or(true) {
                        continue;
                    }
                    let Some(Some((a, b))) = ends.get(j) else {
                        continue;
                    };
                    for (q, is_end) in [(*a, false), (*b, true)] {
                        let d = q.distance(p);
                        if d <= tolerance && best.is_none_or(|(bd, ..)| d < bd) {
                            best = Some((d, j, is_end));
                        }
                    }
                }
            }
        }
        best.map(|(_, j, is_end)| (j, is_end))
    };
    let mut out = Vec::new();
    for i in 0..paths.len() {
        if used[i] {
            continue;
        }
        used[i] = true;
        let mut chain = paths[i].clone();
        for _pass in 0..2 {
            while let Some((_, end)) = self::ends(&chain) {
                let Some((j, is_end)) = find(end, &used) else {
                    break;
                };
                used[j] = true;
                let mut next = paths[j].clone();
                if is_end {
                    next = next.reverse_subpaths();
                }
                chain.extend(next.elements().iter().skip(1).copied());
            }
            chain = chain.reverse_subpaths();
        }
        if let Some((start, end)) = self::ends(&chain)
            && chain.elements().len() > 2
            && start.distance(end) <= tolerance
        {
            chain.close_path();
        }
        out.push(chain);
    }
    out
}

/// Bounds of a whole document's art, for callers placing an import.
pub fn art_bounds(doc: &Document) -> Option<kurbo::Rect> {
    doc.shapes
        .iter()
        .filter_map(|s| s.path.bounding_box().as_rect())
        .reduce(|a, b| a.union(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(a: (f64, f64), b: (f64, f64)) -> BezPath {
        let mut p = BezPath::new();
        p.move_to(a);
        p.line_to(b);
        p
    }

    #[test]
    fn join_chains_loose_lines_into_a_closed_polyline() {
        // A square drawn as four lines, two of them backwards, with a small gap.
        let lines = vec![
            line((0.0, 0.0), (10.0, 0.0)),
            line((10.0, 10.0), (10.0, 0.01)),
            line((10.0, 10.0), (0.0, 10.0)),
            line((0.0, 0.0), (0.0, 10.0)),
            line((50.0, 50.0), (60.0, 50.0)),
        ];
        let joined = join(lines, 0.05);
        assert_eq!(joined.len(), 2);
        let square = joined.iter().find(|p| p.elements().len() > 3).unwrap();
        assert!(matches!(square.elements().last(), Some(PathEl::ClosePath)));
        assert!(
            (square.area().abs() - 100.0).abs() < 0.2,
            "{}",
            square.area()
        );
        assert_eq!(
            join(
                vec![line((0.0, 0.0), (1.0, 0.0)), line((1.1, 0.0), (2.0, 0.0))],
                0.05
            )
            .len(),
            2
        );
    }

    #[test]
    fn detects_formats() {
        assert_eq!(
            craft_file_import::format_for("x.bin", b"%PDF-1.7"),
            Some(Format::Pdf)
        );
        assert_eq!(
            craft_file_import::format_for("x.ai", b"%PDF-1.5"),
            Some(Format::Pdf)
        );
        assert_eq!(
            craft_file_import::format_for("x.ai", b"%!PS-Adobe-3.0"),
            Some(Format::Eps)
        );
        assert_eq!(
            craft_file_import::format_for("X.DXF", b"0\nSECTION"),
            Some(Format::Dxf)
        );
        assert_eq!(
            craft_file_import::format_for("drawing", b"0\nSECTION\n2\nHEADER"),
            Some(Format::Dxf)
        );
        assert_eq!(
            craft_file_import::format_for("a.webp", b""),
            Some(Format::Raster)
        );
        assert_eq!(craft_file_import::format_for("noext", b"\x00\x01"), None);
    }
}
