//! `.cdr` drawings (and `.cdt` templates) and `.cmx` exchange files, read by `craft-cdr`.
//!
//! Art comes in at its physical size. Pages sit side by side, the first one as the board. A
//! source layer splits by colour into StencilCraft layers with one operation each, and groups
//! stay groups. What is not imported is returned as warnings.

use std::collections::HashMap;

use craft_cdr::{Limits, Warning, model};
use kurbo::{Affine, BezPath, PathEl, Point, Rect, Shape as _, Vec2};
use stencilcraft_doc::canvas::{MAX_GROUP_DEPTH, MAX_GROUPS, MAX_PAGES};
use stencilcraft_doc::{Board, CutStyle, Document, Group, GroupChild, Layer, Page, PageSetup};
use stencilcraft_geom::Unit;

use crate::{ImportError, ImportOptions, MAX_SHAPES, apply_vector_options, bad, ensure_operation};

/// Space between two pages, wider than any join tolerance.
const PAGE_GAP_MM: f64 = 20.0;
/// The handle length of a quarter ellipse drawn as a cubic, as a share of its radius.
const QUARTER_ARC: f64 = 0.552_284_749_8;

#[derive(Clone, Copy)]
pub(crate) enum Kind {
    Cdr,
    Cmx,
}

/// The reader a file goes to, or `None` when it is neither kind.
pub(crate) fn detect(name: &str, bytes: &[u8]) -> Option<Kind> {
    if craft_cdr::is_cmx(bytes) {
        return Some(Kind::Cmx);
    }
    if craft_cdr::is_cdr(bytes) {
        return Some(Kind::Cdr);
    }
    // A file named as one that doesn't look like it still goes to its reader, which says why.
    let extension = std::path::Path::new(name).extension()?.to_str()?;
    if extension.eq_ignore_ascii_case("cmx") {
        Some(Kind::Cmx)
    } else if extension.eq_ignore_ascii_case("cdr") || extension.eq_ignore_ascii_case("cdt") {
        Some(Kind::Cdr)
    } else {
        None
    }
}

pub(crate) fn import(
    kind: Kind,
    bytes: &[u8],
    name: &str,
    options: &ImportOptions,
) -> Result<(Document, Vec<String>), ImportError> {
    let limits = Limits {
        input: craft_file_import::MAX_INPUT_BYTES,
        ..Limits::default()
    };
    let drawing = match kind {
        Kind::Cdr => craft_cdr::read(bytes, limits),
        Kind::Cmx => craft_cdr::read_cmx(bytes, limits),
    }
    .map_err(|error| bad(name, error))?;
    let mut mapper = Mapper::new();
    mapper.pages(&drawing).map_err(|error| bad(name, error))?;
    let mut warnings = mapper.warnings(&drawing);
    if !options.fit_to_page && drawing.pages.len() > MAX_PAGES {
        warnings.push(format!(
            "only the first {MAX_PAGES} of {} page frames are kept; artwork from later pages is still imported",
            drawing.pages.len()
        ));
    }
    let mut doc = apply_vector_options(mapper.doc, name, options)?;
    if options.fit_to_page {
        // All the art is fitted onto one page, so the other page frames no longer match it.
        doc.pages.clear();
    }
    Ok((doc, warnings))
}

struct Mapper {
    doc: Document,
    /// `(layer name, colour)` to the document layer and its one operation.
    layers: HashMap<(String, Option<String>), (usize, u64)>,
    texts: usize,
    bitmaps: usize,
    hidden: bool,
    desktop: bool,
    clipped: bool,
    unsized_page: bool,
    /// Shapes with neither fill nor outline.
    unpainted: usize,
    /// The reader may have missed paint, so a shape without any may have had some.
    keep_unpainted: bool,
}

impl Mapper {
    fn new() -> Self {
        Self {
            doc: Document {
                layers: Vec::new(),
                ..Document::default()
            },
            layers: HashMap::new(),
            texts: 0,
            bitmaps: 0,
            hidden: false,
            desktop: false,
            clipped: false,
            unsized_page: false,
            unpainted: 0,
            keep_unpainted: false,
        }
    }

    fn pages(&mut self, drawing: &model::Drawing) -> Result<(), String> {
        // File space is points from the page centre with y up; the document is millimetres
        // with y down. This is the one place that converts.
        let scale = Unit::Pt.mm_per_unit();
        let to_mm = Affine::new([scale, 0.0, 0.0, -scale, 0.0, 0.0]);
        // The reader documents style tables for versions 7 to 15. In versions 4 to 6 and from 16
        // an object may take its paint from a style that is not read; `.cmx`, `WL` and version 3
        // files have it on the object.
        let unread_styles = (400..700).contains(&drawing.version) || drawing.version >= 1600;
        self.keep_unpainted = unread_styles
            || drawing
                .warnings
                .iter()
                .any(|w| matches!(w, Warning::UnsupportedFills | Warning::Damaged));
        let mut left = 0.0;
        for (index, page) in drawing.pages.iter().enumerate() {
            let first = self.doc.shapes.len();
            // Both lists run front to back. Master layers show on every page, under its own art.
            let counted = (self.texts, self.bitmaps, self.unpainted);
            for layer in drawing.master.iter().rev() {
                self.layer(layer, to_mm)?;
            }
            // The warnings count what the file holds: master art once, not once a page.
            if index > 0 {
                (self.texts, self.bitmaps, self.unpainted) = counted;
            }
            for layer in page.layers.iter().rev() {
                self.layer(layer, to_mm)?;
            }
            let size = page
                .size
                .or(drawing.page_size)
                .filter(|(w, h)| w.is_finite() && h.is_finite() && *w > 0.0 && *h > 0.0);
            let frame = match size {
                Some((w, h)) => Rect::from_center_size(Point::ZERO, (w * scale, h * scale)),
                None => {
                    self.unsized_page = true;
                    self.doc
                        .shapes
                        .iter()
                        .skip(first)
                        .map(|shape| shape.path.bounding_box())
                        .reduce(|a, b| a.union(b))
                        .map_or_else(
                            || {
                                let board = Board::default();
                                Rect::new(0.0, 0.0, board.width_mm, board.height_mm)
                            },
                            |art| {
                                Rect::from_origin_size(
                                    art.origin(),
                                    (art.width().max(1.0), art.height().max(1.0)),
                                )
                            },
                        )
                }
            };
            let offset = Affine::translate(Vec2::new(left - frame.x0, -frame.y0));
            for shape in self.doc.shapes.iter_mut().skip(first) {
                shape.path.apply_affine(offset);
            }
            if index == 0 {
                self.doc.board = Board {
                    width_mm: frame.width(),
                    height_mm: frame.height(),
                };
            } else if self.doc.pages.len() + 1 < MAX_PAGES {
                self.doc.pages.push(Page {
                    x_mm: left,
                    y_mm: 0.0,
                    width_mm: frame.width(),
                    height_mm: frame.height(),
                    setup: PageSetup::default(),
                });
            }
            left += frame.width() + PAGE_GAP_MM;
        }
        if self.doc.layers.is_empty() {
            self.doc.layers.push(Layer::new("cut"));
        }
        Ok(())
    }

    fn layer(&mut self, layer: &model::Layer, to_mm: Affine) -> Result<(), String> {
        match layer.kind {
            model::LayerKind::Guides | model::LayerKind::Grid => return Ok(()),
            _ if layer.objects.is_empty() => return Ok(()),
            _ if layer.flags.hidden => {
                self.hidden = true;
                return Ok(());
            }
            model::LayerKind::Desktop => {
                self.desktop = true;
                return Ok(());
            }
            model::LayerKind::Drawing => {}
        }
        let name = match layer.name.trim() {
            "" => "cut",
            name => name,
        };
        let mut top = Vec::new();
        for object in layer.objects.iter().rev() {
            self.object(object, name, to_mm, 0, &mut top)?;
        }
        Ok(())
    }

    /// Adds `object` and records in `out` what it added. `depth` counts the groups around it.
    fn object(
        &mut self,
        object: &model::Object,
        layer: &str,
        to_mm: Affine,
        depth: usize,
        out: &mut Vec<GroupChild>,
    ) -> Result<(), String> {
        match object {
            model::Object::Shape(shape) => self.shape(shape, layer, to_mm, out)?,
            model::Object::Group { flags, .. } if flags.hidden => self.hidden = true,
            model::Object::Group { objects, .. } => {
                self.group(None, objects, layer, to_mm, depth, out)?;
            }
            model::Object::Clip { container, .. } if container.flags.hidden => self.hidden = true,
            model::Object::Clip { container, objects } => {
                self.clipped = true;
                self.group(Some(container), objects, layer, to_mm, depth, out)?;
            }
            model::Object::Text(text) if text.flags.hidden => self.hidden = true,
            model::Object::Text(_) => self.texts += 1,
            model::Object::Image(image) if image.flags.hidden => self.hidden = true,
            model::Object::Image(_) => self.bitmaps += 1,
        }
        Ok(())
    }

    /// A group of `objects` (front to back) over `under`. Past the depth or count a document
    /// holds, the members join the group around.
    fn group(
        &mut self,
        under: Option<&model::Shape>,
        objects: &[model::Object],
        layer: &str,
        to_mm: Affine,
        depth: usize,
        out: &mut Vec<GroupChild>,
    ) -> Result<(), String> {
        let mut children = Vec::new();
        if let Some(shape) = under {
            self.shape(shape, layer, to_mm, &mut children)?;
        }
        for object in objects.iter().rev() {
            self.object(object, layer, to_mm, depth + 1, &mut children)?;
        }
        if children.is_empty() {
            return Ok(());
        }
        if depth < MAX_GROUP_DEPTH && self.doc.groups.len() < MAX_GROUPS {
            let id = self.doc.groups.len() as u64 + 1;
            self.doc.groups.push(Group {
                id,
                name: format!("group-{id}"),
                children,
            });
            out.push(GroupChild::Group(id));
        } else {
            out.append(&mut children);
        }
        Ok(())
    }

    fn shape(
        &mut self,
        shape: &model::Shape,
        layer: &str,
        to_mm: Affine,
        out: &mut Vec<GroupChild>,
    ) -> Result<(), String> {
        if shape.flags.hidden {
            self.hidden = true;
            return Ok(());
        }
        let path = to_mm * Affine::new(shape.matrix.0) * outline_of(&shape.geometry);
        if path.elements().is_empty() || !path.is_finite() {
            return Ok(());
        }
        // Frames and spacers that show nothing must not be cut, as with other vector imports.
        if shape.fill.is_none() && shape.outline.is_none() {
            self.unpainted += 1;
            if !self.keep_unpainted {
                return Ok(());
            }
        }
        if self.doc.shapes.len() >= MAX_SHAPES {
            return Err(format!("more than {MAX_SHAPES} paths"));
        }
        let line = shape.outline.as_ref().map(|outline| hex(&outline.color));
        let fill = shape.fill.as_ref().map(hex);
        // The outline colour picks the operation, as in other vector imports; a shape with a
        // fill alone goes by its fill.
        let colour = line.clone().or_else(|| fill.clone());
        let (index, operation) = match self.layers.get(&(layer.to_string(), colour.clone())) {
            Some(found) => *found,
            None => {
                self.doc.layers.push(Layer::new(layer));
                let index = self.doc.layers.len() - 1;
                let operation =
                    ensure_operation(&mut self.doc, layer, CutStyle::Cut, colour.clone());
                self.layers
                    .insert((layer.to_string(), colour), (index, operation));
                (index, operation)
            }
        };
        let id = self
            .doc
            .push_shape(index, path)
            .map_err(|error| error.to_string())?
            .id;
        if let Some(added) = self.doc.shapes.last_mut() {
            added.production.line_color = line;
            added.production.fill_color = fill;
        }
        if let Some(op) = self.doc.operations.iter_mut().find(|o| o.id == operation) {
            op.members.push(id);
        }
        out.push(GroupChild::Shape(id));
        Ok(())
    }

    /// What the reader and this mapping left out or changed, for the user.
    fn warnings(&self, drawing: &model::Drawing) -> Vec<String> {
        let mut out: Vec<String> = drawing
            .warnings
            .iter()
            .map(|warning| describe(*warning).to_string())
            .collect();
        let left_out = drawing.left_out;
        for (count, what) in [
            (
                left_out.text + self.texts,
                "text object(s) left out: convert text to curves in the source file",
            ),
            (left_out.bitmaps + self.bitmaps, "bitmap(s) left out"),
            (
                self.unpainted,
                if self.keep_unpainted {
                    "shape(s) without fill or outline kept: their paint may not have been read"
                } else {
                    "shape(s) without fill or outline left out"
                },
            ),
            (
                left_out.linked_groups,
                "blend, contour or brush group(s) left out",
            ),
            (left_out.other, "object(s) of unsupported kinds left out"),
            (
                left_out.emptied_clips,
                "clipping container(s) missing what they clip",
            ),
        ] {
            if count > 0 {
                out.push(format!("{count} {what}"));
            }
        }
        for (found, what) in [
            (self.hidden, "hidden layers and objects are not imported"),
            (self.desktop, "objects beside the pages are not imported"),
            (
                self.clipped,
                "clipping is not applied: clipped objects are imported whole",
            ),
            (
                self.unsized_page,
                "the file gives no page size: the page is sized to the art",
            ),
        ] {
            if found {
                out.push(what.to_string());
            }
        }
        out
    }
}

fn describe(warning: Warning) -> &'static str {
    match warning {
        Warning::UnsupportedObjects => "some objects or text formatting are not supported",
        Warning::UnsupportedFills => "fountain, pattern, texture and PostScript fills are not read",
        Warning::UnknownColors => "colours of unsupported colour models come in black",
        Warning::SpotLooks => "spot colours without a stored look come in black",
        Warning::Arrowheads => "outline arrowheads are not imported",
        Warning::Envelopes => "envelopes are not applied: shapes keep their own outlines",
        Warning::Lenses => "lenses and some transparency are not applied",
        Warning::TooDeep => "content past the reader's limits was left out or shortened",
        Warning::Damaged => "damaged records: parts of the drawing may be missing",
    }
}

/// A shape's geometry in its own space, before its matrix.
fn outline_of(geometry: &model::Geometry) -> BezPath {
    match geometry {
        model::Geometry::Path(path) => curves(path),
        model::Geometry::Rect { w, h, radii } => {
            let most = w.abs().min(h.abs()) / 2.0;
            let radius = |r: f64| if r > 0.0 { r.min(most) } else { 0.0 };
            rounded_box(*w, *h, radii.map(|r| (radius(r), radius(r))))
        }
        model::Geometry::Ellipse { w, h } => {
            rounded_box(*w, *h, [(w.abs() / 2.0, h.abs() / 2.0); 4])
        }
    }
}

fn curves(path: &model::Path) -> BezPath {
    let at = |p: model::Pt| Point::new(p.x, p.y);
    let mut out = BezPath::new();
    for sub in path.subpaths.iter().filter(|s| !s.segments.is_empty()) {
        out.move_to(at(sub.start));
        for segment in &sub.segments {
            match *segment {
                model::Segment::Line(end) => out.line_to(at(end)),
                model::Segment::Cubic(a, b, end) => out.curve_to(at(a), at(b), at(end)),
            }
        }
        if sub.closed {
            out.close_path();
        }
    }
    out
}

/// The box from the origin to (`w`, `h`) with a quarter ellipse of `radii` at each corner,
/// in the order (`w`, 0), (`w`, `h`), (0, `h`), (0, 0). Radii of half the sides make an ellipse.
fn rounded_box(w: f64, h: f64, radii: [(f64, f64); 4]) -> BezPath {
    let corners = [
        Point::new(w, 0.0),
        Point::new(w, h),
        Point::new(0.0, h),
        Point::ZERO,
    ];
    let before = corners.iter().cycle().skip(3);
    let after = corners.iter().cycle().skip(1);
    let mut path = BezPath::new();
    for (((&corner, &before), &after), (rx, ry)) in corners.iter().zip(before).zip(after).zip(radii)
    {
        // The corner's edges are axis parallel: step along one, at most its radius.
        let step = |delta: f64, radius: f64| delta.abs().min(radius).copysign(delta);
        let toward = |to: Point| {
            Point::new(
                corner.x + step(to.x - corner.x, rx),
                corner.y + step(to.y - corner.y, ry),
            )
        };
        let (start, end) = (toward(before), toward(after));
        if path.elements().is_empty() {
            path.move_to(start);
        } else if path.elements().last().and_then(PathEl::end_point) != Some(start) {
            path.line_to(start);
        }
        if start != end {
            path.curve_to(
                start.lerp(corner, QUARTER_ARC),
                end.lerp(corner, QUARTER_ARC),
                end,
            );
        }
    }
    path.close_path();
    path
}

fn hex(color: &model::Color) -> String {
    let rgb = match color {
        model::Color::Rgb(rgb) => *rgb,
        model::Color::Cmyk([c, m, y, k]) => [*c, *m, *y].map(|ink| (1.0 - ink) * (1.0 - *k)),
        model::Color::Gray(ink) => [1.0 - *ink; 3],
        model::Color::Registration => [0.0; 3],
        model::Color::Spot { tint, look, .. } => {
            look.map_or([0.0; 3], |look| look.map(|v| 1.0 - *tint * (1.0 - v)))
        }
    };
    let [r, g, b] = rgb.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
    format!("#{r:02x}{g:02x}{b:02x}")
}

#[cfg(test)]
mod tests {
    use craft_cdr::model;
    use kurbo::Shape as _;

    fn sample_drawing() -> model::Drawing {
        // A 720 × 360 pt page with a 72 pt square up and right of its centre, a hidden one and
        // one that shows nothing.
        let square = |fill, hidden| {
            let mut shape = model::Shape::new(
                model::Geometry::Rect {
                    w: 72.0,
                    h: 72.0,
                    radii: [0.0; 4],
                },
                model::Matrix([1.0, 0.0, 0.0, 1.0, 72.0, 36.0]),
                fill,
                None,
            );
            shape.flags.hidden = hidden;
            model::Object::Shape(Box::new(shape))
        };
        let red = Some(model::Color::Rgb([1.0, 0.0, 0.0]));
        model::Drawing {
            version: 0,
            page_size: Some((720.0, 360.0)),
            pages: vec![model::Page {
                size: None,
                layers: vec![model::Layer {
                    name: "Art".into(),
                    kind: model::LayerKind::Drawing,
                    flags: model::Flags::default(),
                    objects: vec![
                        square(red.clone(), false),
                        square(red, true),
                        square(None, false),
                    ],
                    guides: Vec::new(),
                }],
            }],
            master: Vec::new(),
            guides: Vec::new(),
            warnings: Vec::new(),
            left_out: Default::default(),
        }
    }

    #[test]
    fn excess_pages_keep_their_art_and_report_missing_frames() {
        let mut drawing = sample_drawing();
        let limit = super::MAX_PAGES;
        drawing.pages.resize(limit + 1, drawing.pages[0].clone());
        let bytes = craft_cdr::write(&drawing, craft_cdr::Limits::default()).unwrap();
        let (doc, warnings) =
            crate::import_bytes_with_warnings(&bytes, "pages.cdr", &Default::default()).unwrap();
        assert_eq!(doc.pages.len() + 1, limit);
        assert_eq!(doc.shape_count(), limit + 1);
        assert!(warnings.iter().any(|w| w.contains("page frames")));
        let fit = crate::ImportOptions {
            fit_to_page: true,
            ..Default::default()
        };
        let (fitted, warnings) =
            crate::import_bytes_with_warnings(&bytes, "pages.cdr", &fit).unwrap();
        assert!(fitted.pages.is_empty());
        assert!(!warnings.iter().any(|w| w.contains("page frames")));
    }

    #[test]
    fn a_written_drawing_comes_in_at_physical_size_and_says_what_it_leaves_out() {
        let drawing = sample_drawing();
        let bytes = craft_cdr::write(&drawing, craft_cdr::Limits::default()).unwrap();

        let (doc, warnings) =
            crate::import_bytes_with_warnings(&bytes, "art.cdr", &Default::default()).unwrap();

        let mm = 25.4 / 72.0;
        assert!((doc.board.width_mm - 720.0 * mm).abs() < 0.01);
        assert_eq!(doc.shape_count(), 1);
        let bounds = doc.shapes[0].path.bounding_box();
        assert!((bounds.width() - 72.0 * mm).abs() < 0.01);
        assert!(bounds.x0 > doc.board.width_mm / 2.0 && bounds.y1 < doc.board.height_mm / 2.0);
        assert_eq!(doc.operations[0].color.as_deref(), Some("#ff0000"));
        assert!(warnings.iter().any(|w| w.contains("hidden")));
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("without fill or outline"))
        );
    }
}
