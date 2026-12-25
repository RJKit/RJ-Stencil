//! Print Then Cut / Print & Cut sheets: the page a home printer prints, with registration marks
//! and bleed, as PDF or PNG.

use kurbo::{BezPath, PathEl, Point, Rect, Shape as _};
use serde::{Deserialize, Serialize};
use stencilcraft_doc::{Document, GroupKind, Shape};
use stencilcraft_kerf::{JoinStyle, OffsetOptions};

use crate::machines::{MachineProfile, MarkStyle, machine};
use crate::mats::{MatOptions, PageOptions, Placement, layout_mats};
use crate::{Result, check_range, invalid};

/// Clearance between the mark lines and the artwork.
const ART_GAP_MM: f64 = 2.0;
/// Standard top-left solid registration square size, millimetres.
pub const REGISTRATION_SQUARE_MM: f64 = 5.0;
/// Largest PNG this exporter makes.
const MAX_PIXELS: u64 = 60_000_000;

/// Side length of the solid top-left registration square: 5 mm standard, capped at
/// `mark_length_mm` when shorter arms are configured.
pub fn mark_square_mm(mark_length_mm: f64) -> f64 {
    if mark_length_mm.is_finite() && mark_length_mm > 0.0 {
        REGISTRATION_SQUARE_MM.min(mark_length_mm)
    } else {
        0.0
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PrintOptions {
    pub mats: MatOptions,
    /// Print past the cut line so a slightly-off cut shows no white edge (on by default).
    pub bleed: bool,
    /// Bleed radius in mm (0–10; default 0.05 in).
    pub bleed_mm: f64,
}

impl Default for PrintOptions {
    fn default() -> Self {
        Self {
            mats: MatOptions::default(),
            bleed: true,
            bleed_mm: 0.05 * 25.4,
        }
    }
}

/// One filled area of print colour, in page millimetres (y down).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PrintItem {
    pub shape_id: u64,
    /// `#rrggbb`.
    pub color: String,
    /// A bleed band (drawn under the artwork).
    pub bleed: bool,
    pub path: BezPath,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PrintSheet {
    /// The mat (in the layout) this page prints.
    pub mat: usize,
    pub width_mm: f64,
    pub height_mm: f64,
    pub style: MarkStyle,
    /// Filled mark rectangles `[x, y, width, height]`.
    pub marks: Vec<[f64; 4]>,
    /// The area artwork may use `[x0, y0, x1, y1]`.
    pub art_area: [f64; 4],
    pub items: Vec<PrintItem>,
}

/// The box the marks sit on: the page inset by `mark_inset_mm`. A compact page moves its
/// right and bottom edges in to `art` (the bounds of what prints), but no closer to the other
/// edges than three mark lengths, so the brackets at the two ends of an edge stay one mark
/// length apart. The top and left edges stay where the cutter starts its search.
pub fn marks_box(page: &PageOptions, art: Option<Rect>) -> Rect {
    let i = page.mark_inset_mm;
    let full = Rect::new(i, i, page.width_mm - i, page.height_mm - i);
    let Some(art) = art.filter(|_| page.compact) else {
        return full;
    };
    let clear = page.mark_thickness_mm + ART_GAP_MM;
    let shortest = 3.0 * page.mark_length_mm;
    Rect::new(
        full.x0,
        full.y0,
        (art.x1 + clear).max(full.x0 + shortest).min(full.x1),
        (art.y1 + clear).max(full.y0 + shortest).min(full.y1),
    )
}

/// The printable artwork area: inside the marks, clamped to the machine's Print Then Cut limit.
pub fn art_area(page: &PageOptions, profile: &MachineProfile) -> Rect {
    let style = page.marks.unwrap_or(profile.marks);
    let g = page.mark_thickness_mm + ART_GAP_MM;
    let top_left = if style != MarkStyle::FourCorner {
        mark_square_mm(page.mark_length_mm).max(page.mark_thickness_mm) + ART_GAP_MM
    } else {
        g
    };
    let m = marks_box(page, None);
    let b = Rect::new(m.x0 + top_left, m.y0 + top_left, m.x1 - g, m.y1 - g);
    match profile.print_max_mm {
        Some((w, h)) => Rect::new(b.x0, b.y0, b.x1.min(b.x0 + w), b.y1.min(b.y0 + h)),
        None => b,
    }
}

/// Mark rectangles `[x, y, width, height]` for a page: a solid square inside the top-left
/// corner of the marks box (Silhouette and Cricut styles) and L brackets on its corners.
/// `art` is the bounds of what prints, for a compact page ([`marks_box`]).
pub fn registration_marks(
    page: &PageOptions,
    style: MarkStyle,
    art: Option<Rect>,
) -> Vec<[f64; 4]> {
    let b = marks_box(page, art);
    let (len, t) = (page.mark_length_mm, page.mark_thickness_mm);
    let q = mark_square_mm(len);
    let mut out = Vec::new();
    let bracket = |out: &mut Vec<[f64; 4]>, cx: f64, cy: f64, dx: f64, dy: f64| {
        let hx = if dx > 0.0 { cx } else { cx - len };
        let hy = if dy > 0.0 { cy } else { cy - t };
        out.push([hx, hy, len, t]);
        let vx = if dx > 0.0 { cx } else { cx - t };
        let vy = if dy > 0.0 { cy } else { cy - len };
        out.push([vx, vy, t, len]);
    };
    if style != MarkStyle::FourCorner {
        if q > 0.0 {
            out.push([b.x0, b.y0, q, q]);
        }
    } else {
        bracket(&mut out, b.x0, b.y0, 1.0, 1.0);
    }
    bracket(&mut out, b.x1, b.y0, -1.0, 1.0);
    bracket(&mut out, b.x0, b.y1, 1.0, -1.0);
    if style != MarkStyle::Silhouette {
        bracket(&mut out, b.x1, b.y1, -1.0, -1.0);
    }
    out
}

/// The marks of one Print Then Cut mat; compact ones are fitted to its pieces.
pub(crate) fn mat_marks(
    page: &PageOptions,
    profile: &MachineProfile,
    style: MarkStyle,
    placements: &[Placement],
) -> Result<Vec<[f64; 4]>> {
    if page.compact && (profile.marks == MarkStyle::Cricut || style == MarkStyle::Cricut) {
        return invalid(
            "compact marks are not available for Cricut, whose sensor marks have a fixed layout",
        );
    }
    let art = placements
        .iter()
        .map(|p| Rect::new(p.bounds[0], p.bounds[1], p.bounds[2], p.bounds[3]))
        .reduce(|a, b| a.union(b));
    Ok(registration_marks(page, style, art))
}

fn print_color(shape: &Shape) -> String {
    shape
        .production
        .fill_color
        .clone()
        .or_else(|| shape.production.line_color.clone())
        .unwrap_or_else(|| "#000000".to_string())
}

/// Artwork of one shape: a flattened shape prints its members, anything else prints itself.
fn artwork(shape: &Shape) -> Vec<Shape> {
    match &shape.production.group {
        Some(g) if g.kind == GroupKind::Flatten => g.members_now(&shape.path),
        _ => vec![shape.clone()],
    }
}

fn segment_intersects_rect(a: Point, b: Point, r: Rect) -> bool {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let (mut t0, mut t1) = (0.0_f64, 1.0_f64);
    for (p, q) in [
        (-dx, a.x - r.x0),
        (dx, r.x1 - a.x),
        (-dy, a.y - r.y0),
        (dy, r.y1 - a.y),
    ] {
        if p == 0.0 {
            if q <= 0.0 {
                return false;
            }
        } else {
            let t = q / p;
            if p < 0.0 {
                if t > t1 {
                    return false;
                }
                if t > t0 {
                    t0 = t;
                }
            } else {
                if t < t0 {
                    return false;
                }
                if t < t1 {
                    t1 = t;
                }
            }
        }
    }
    t0 < t1 - 1e-12
}

/// Return `true` if `path` overlaps the interior of `rect` (beyond `EPS` tangency).
fn path_intersects_rect(path: &BezPath, rect: Rect) -> bool {
    const EPS: f64 = 1e-6;
    if rect.width() <= 2.0 * EPS || rect.height() <= 2.0 * EPS {
        return false;
    }
    let bb = path.bounding_box();
    if bb.x1 <= rect.x0 + EPS
        || bb.x0 >= rect.x1 - EPS
        || bb.y1 <= rect.y0 + EPS
        || bb.y0 >= rect.y1 - EPS
    {
        return false;
    }
    let inner = Rect::new(rect.x0 + EPS, rect.y0 + EPS, rect.x1 - EPS, rect.y1 - EPS);
    let probes = [
        Point::new(inner.x0, inner.y0),
        Point::new(inner.x1, inner.y0),
        Point::new(inner.x1, inner.y1),
        Point::new(inner.x0, inner.y1),
        inner.center(),
    ];
    if probes.into_iter().any(|pt| path.winding(pt) != 0) {
        return true;
    }
    let mut start: Option<Point> = None;
    let mut cur: Option<Point> = None;
    let mut hit = false;
    kurbo::flatten(path.iter(), 0.05, |el| {
        if hit {
            return;
        }
        match el {
            PathEl::MoveTo(p) => {
                if inner.contains(p) {
                    hit = true;
                }
                start = Some(p);
                cur = Some(p);
            }
            PathEl::LineTo(p) => {
                if let Some(c) = cur
                    && (inner.contains(p) || segment_intersects_rect(c, p, inner))
                {
                    hit = true;
                }
                cur = Some(p);
            }
            PathEl::ClosePath => {
                if let (Some(c), Some(s)) = (cur, start)
                    && segment_intersects_rect(c, s, inner)
                {
                    hit = true;
                }
                cur = start;
            }
            PathEl::QuadTo(..) | PathEl::CurveTo(..) => {}
        }
    });
    hit
}

/// One sheet per Print Then Cut mat of the layout.
pub fn print_sheets(doc: &Document, options: &PrintOptions) -> Result<Vec<PrintSheet>> {
    check_range(options.bleed_mm, 0.0, 10.0, "bleed_mm")?;
    let layout = layout_mats(doc, &options.mats)?;
    let Some(profile) = machine(&layout.machine) else {
        return invalid(format!("unknown machine {}", layout.machine));
    };
    let page = &options.mats.page;
    // Compact marks sit next to the art, so the bleed has to fit in the gap before them.
    if page.compact && options.bleed && options.bleed_mm > ART_GAP_MM {
        return invalid(format!(
            "compact marks leave {ART_GAP_MM} mm for bleed; lower bleed_mm or turn compact off"
        ));
    }
    let style = page.marks.unwrap_or(profile.marks);
    let area = art_area(page, profile);
    let offset = OffsetOptions {
        join: JoinStyle::Round,
        ..OffsetOptions::default()
    };
    let mut sheets = Vec::new();
    for mat in layout.mats.iter().filter(|m| m.key.print_then_cut) {
        let mut items = Vec::new();
        for placement in &mat.placements {
            let map = placement.affine();
            for id in &placement.shape_ids {
                let Some(shape) = doc.get_shape(*id) else {
                    continue;
                };
                for art in artwork(shape) {
                    let path = map * art.cut_path().into_owned();
                    let color = print_color(&art);
                    if options.bleed && options.bleed_mm > 0.0 {
                        let grown =
                            stencilcraft_kerf::offset_path(&path, options.bleed_mm, &offset)
                                .map_err(|e| crate::LayoutError::Invalid(format!("bleed: {e}")))?;
                        items.push(PrintItem {
                            shape_id: shape.id,
                            color: color.clone(),
                            bleed: true,
                            path: grown,
                        });
                    }
                    items.push(PrintItem {
                        shape_id: shape.id,
                        color,
                        bleed: false,
                        path,
                    });
                }
            }
        }
        let marks = mat_marks(page, profile, style, &mat.placements)?;
        if options.bleed && options.bleed_mm > 0.0 {
            for item in items.iter().filter(|i| i.bleed) {
                for m in &marks {
                    let mark = Rect::new(m[0], m[1], m[0] + m[2], m[1] + m[3]);
                    if path_intersects_rect(&item.path, mark) {
                        return invalid("bleed overlaps a registration mark; lower bleed_mm");
                    }
                }
            }
        }
        sheets.push(PrintSheet {
            mat: mat.index,
            width_mm: page.width_mm,
            height_mm: page.height_mm,
            style,
            marks,
            art_area: [area.x0, area.y0, area.x1, area.y1],
            items,
        });
    }
    if sheets.is_empty() {
        return invalid("nothing to print: no shape is Print Then Cut or flattened");
    }
    Ok(sheets)
}

fn rgb(color: &str) -> (u8, u8, u8) {
    let [r, g, b] = stencilcraft_doc::canvas::parse_hex_color(color).unwrap_or([0, 0, 0]);
    (r, g, b)
}

/// A multi-page PDF, one page per sheet, at actual size (print at 100%, no fit-to-page).
pub fn sheets_to_pdf(sheets: &[PrintSheet]) -> Result<Vec<u8>> {
    let pages = sheets
        .iter()
        .map(|sheet| {
            let mut paths = sheet
                .items
                .iter()
                .filter(|item| item.bleed)
                .chain(sheet.items.iter().filter(|item| !item.bleed))
                .map(|item| {
                    let (r, g, b) = rgb(&item.color);
                    craft_file_import::write::PdfPath {
                        path: item.path.clone(),
                        color_rgb: [r, g, b],
                        stroke_width_mm: None,
                    }
                })
                .collect::<Vec<_>>();
            for mark in &sheet.marks {
                let mut path = BezPath::new();
                path.move_to((mark[0], mark[1]));
                path.line_to((mark[0] + mark[2], mark[1]));
                path.line_to((mark[0] + mark[2], mark[1] + mark[3]));
                path.line_to((mark[0], mark[1] + mark[3]));
                path.close_path();
                paths.push(craft_file_import::write::PdfPath {
                    path,
                    color_rgb: [0, 0, 0],
                    stroke_width_mm: None,
                });
            }
            craft_file_import::write::PdfPage {
                width_mm: sheet.width_mm,
                height_mm: sheet.height_mm,
                view_box: [0.0, 0.0, sheet.width_mm, sheet.height_mm],
                paths,
                images: Vec::new(),
            }
        })
        .collect::<Vec<_>>();
    craft_file_import::write::write_pdf_pages(&pages)
        .map_err(|error| crate::LayoutError::Invalid(error.to_string()))
}

/// A PNG of one sheet at `dpi` (50–1200) on a white page.
pub fn sheet_to_png(sheet: &PrintSheet, dpi: f64) -> Result<Vec<u8>> {
    check_range(dpi, 50.0, 1200.0, "dpi")?;
    let scale = dpi / 25.4;
    let (w, h) = (
        (sheet.width_mm * scale).ceil(),
        (sheet.height_mm * scale).ceil(),
    );
    if w * h > MAX_PIXELS as f64 {
        return invalid(format!("a {w}×{h} pixel PNG is too large; lower the dpi"));
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let (pw, ph) = (w as u32, h as u32);
    let Some(mut pixmap) = tiny_skia::Pixmap::new(pw, ph) else {
        return invalid("could not allocate the PNG");
    };
    pixmap.fill(tiny_skia::Color::WHITE);
    let transform = tiny_skia::Transform::from_scale(scale as f32, scale as f32);
    let mut paint = tiny_skia::Paint {
        anti_alias: true,
        ..tiny_skia::Paint::default()
    };
    let draw = |pixmap: &mut tiny_skia::Pixmap,
                paint: &mut tiny_skia::Paint,
                path: &BezPath,
                color: &str| {
        let (r, g, b) = rgb(color);
        paint.set_color_rgba8(r, g, b, 255);
        let mut pb = tiny_skia::PathBuilder::new();
        for el in path.elements() {
            match *el {
                PathEl::MoveTo(p) => pb.move_to(p.x as f32, p.y as f32),
                PathEl::LineTo(p) => pb.line_to(p.x as f32, p.y as f32),
                PathEl::QuadTo(q, p) => pb.quad_to(q.x as f32, q.y as f32, p.x as f32, p.y as f32),
                PathEl::CurveTo(a, b, p) => pb.cubic_to(
                    a.x as f32, a.y as f32, b.x as f32, b.y as f32, p.x as f32, p.y as f32,
                ),
                PathEl::ClosePath => pb.close(),
            }
        }
        if let Some(path) = pb.finish() {
            pixmap.fill_path(&path, paint, tiny_skia::FillRule::Winding, transform, None);
        }
    };
    for item in sheet
        .items
        .iter()
        .filter(|i| i.bleed)
        .chain(sheet.items.iter().filter(|i| !i.bleed))
    {
        draw(&mut pixmap, &mut paint, &item.path, &item.color);
    }
    for m in &sheet.marks {
        let r = Rect::new(m[0], m[1], m[0] + m[2], m[1] + m[3]);
        let mut p = BezPath::new();
        p.move_to((r.x0, r.y0));
        p.line_to((r.x1, r.y0));
        p.line_to((r.x1, r.y1));
        p.line_to((r.x0, r.y1));
        p.close_path();
        draw(&mut pixmap, &mut paint, &p, "#000000");
    }
    let pixels = craft_raster_codecs::common::Pixels::from_raw(pw, ph, pixmap.data().to_vec())
        .ok_or_else(|| {
            crate::LayoutError::Invalid("could not build the PNG pixel buffer".into())
        })?;
    craft_raster_codecs::common::encode_png(&pixels)
        .map_err(|e| crate::LayoutError::Invalid(format!("png: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::rect;

    fn ptc_doc() -> Document {
        let mut doc = Document::default();
        doc.push_shape(0, rect(0.0, 0.0, 40.0, 30.0)).unwrap();
        doc.operations.push(stencilcraft_doc::Operation {
            id: doc.next_operation_id(),
            name: "print-then-cut".to_string(),
            kind: stencilcraft_doc::OperationKind::PrintThenCut,
            settings: Default::default(),
            color: None,
            visible: true,
            locked: false,
            members: doc.layers[0].members.clone(),
            icon: None,
        });
        let s = &mut doc
            .get_shape_mut(doc.layers[0].members[0])
            .unwrap()
            .production;
        s.fill_color = Some("#ff8800".to_string());
        doc
    }

    #[test]
    fn bleed_expands_bounds_by_its_radius() {
        let sheets = print_sheets(&ptc_doc(), &PrintOptions::default()).unwrap();
        let sheet = &sheets[0];
        let art = sheet.items.iter().find(|i| !i.bleed).unwrap();
        let bleed = sheet.items.iter().find(|i| i.bleed).unwrap();
        let a = stencilcraft_geom::bounds_of_shape(&art.path).unwrap();
        let b = stencilcraft_geom::bounds_of_shape(&bleed.path).unwrap();
        let r = PrintOptions::default().bleed_mm;
        for (outer, inner) in [
            (a.x0 - b.x0, r),
            (b.x1 - a.x1, r),
            (a.y0 - b.y0, r),
            (b.y1 - a.y1, r),
        ] {
            assert!((outer - inner).abs() < 0.02, "{outer} vs {inner}");
        }
        // Artwork sits inside the area the marks leave free.
        let area = sheet.art_area;
        assert!(
            a.x0 >= area[0] - 1e-9 && a.y0 >= area[1] - 1e-9,
            "{a:?} {area:?}"
        );
        let none = PrintOptions {
            bleed: false,
            ..PrintOptions::default()
        };
        assert!(
            print_sheets(&ptc_doc(), &none).unwrap()[0]
                .items
                .iter()
                .all(|i| !i.bleed)
        );
    }

    #[test]
    fn marks_styles_and_limits() {
        let page = PageOptions::default();
        assert_eq!(
            registration_marks(&page, MarkStyle::Silhouette, None).len(),
            5
        );
        assert_eq!(registration_marks(&page, MarkStyle::Cricut, None).len(), 7);
        assert_eq!(
            registration_marks(&page, MarkStyle::FourCorner, None).len(),
            8
        );
        for m in registration_marks(&page, MarkStyle::Cricut, None) {
            assert!(
                m[0] >= 0.0
                    && m[1] >= 0.0
                    && m[0] + m[2] <= page.width_mm
                    && m[1] + m[3] <= page.height_mm
            );
        }
        // The Joy 2 prints at most 10.62 × 3.07 in; a taller image is refused.
        let mut doc = ptc_doc();
        {
            let id = doc.layers[0].members[0];
            doc.get_shape_mut(id).unwrap().path = rect(0.0, 0.0, 40.0, 200.0);
        }
        let joy = PrintOptions {
            mats: MatOptions {
                machine: "cricut-joy".to_string(),
                ..MatOptions::default()
            },
            ..PrintOptions::default()
        };
        assert!(print_sheets(&doc, &joy).is_err());
        assert!(print_sheets(&ptc_doc(), &joy).is_ok());
        assert!(print_sheets(&Document::default(), &PrintOptions::default()).is_err());
    }

    #[test]
    fn compact_marks_close_in_on_the_art() {
        let mut options = PrintOptions::default();
        options.mats.machine = "silhouette-cameo".to_string();
        let full = print_sheets(&ptc_doc(), &options).unwrap().remove(0);
        options.mats.page.compact = true;
        let compact = print_sheets(&ptc_doc(), &options).unwrap().remove(0);
        let reach = |sheet: &PrintSheet| {
            sheet.marks.iter().fold((0.0_f64, 0.0_f64), |(x, y), m| {
                (x.max(m[0] + m[2]), y.max(m[1] + m[3]))
            })
        };
        let ((full_x, full_y), (x, y)) = (reach(&full), reach(&compact));
        assert!(x < full_x && y < full_y, "{x} {y} vs {full_x} {full_y}");
        // The square the search starts at stays put.
        assert_eq!(full.marks[0], compact.marks[0]);
        for item in &compact.items {
            let b = stencilcraft_geom::bounds_of_shape(&item.path).unwrap();
            for m in &compact.marks {
                let mark = Rect::new(m[0], m[1], m[0] + m[2], m[1] + m[3]);
                let shared = mark.intersect(b);
                assert!(
                    shared.width() <= 0.0 || shared.height() <= 0.0,
                    "{mark:?} {b:?}"
                );
            }
        }
        // Cricut's marks have a fixed layout.
        options.mats.machine = "cricut-maker".to_string();
        assert!(print_sheets(&ptc_doc(), &options).is_err());
    }

    #[test]
    fn pdf_and_png_export() {
        let sheets = print_sheets(&ptc_doc(), &PrintOptions::default()).unwrap();
        let pdf = sheets_to_pdf(&sheets).unwrap();
        assert!(pdf.starts_with(b"%PDF-"));
        assert!(pdf.trim_ascii_end().ends_with(b"%%EOF"));
        let imported = craft_file_import::import("sheet.pdf", &pdf, Default::default()).unwrap();
        let craft_file_import::Imported::Vector(page) = imported else {
            panic!("PDF sheet should import as vector paths");
        };
        assert!((page.width_mm - 215.9).abs() < 0.01, "{}", page.width_mm);
        assert!((page.height_mm - 279.4).abs() < 0.01, "{}", page.height_mm);
        let bounds = |path: &BezPath| stencilcraft_geom::bounds_of_shape(path).unwrap();
        let same_bounds = |a: Rect, b: Rect| {
            [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1]
                .iter()
                .all(|d| d.abs() < 0.02)
        };
        let actual: Vec<_> = page
            .shapes
            .iter()
            .map(|shape| bounds(&shape.path))
            .collect();
        for item in &sheets[0].items {
            let expected = bounds(&item.path);
            assert!(
                actual.iter().any(|&rect| same_bounds(rect, expected)),
                "missing artwork {expected:?}; got {actual:?}"
            );
        }
        for &[x, y, width, height] in &sheets[0].marks {
            let expected = Rect::new(x, y, x + width, y + height);
            assert!(
                actual.iter().any(|&rect| same_bounds(rect, expected)),
                "missing registration mark {expected:?}; got {actual:?}"
            );
        }
        let png = sheet_to_png(&sheets[0], 72.0).unwrap();
        assert_eq!(&png[1..4], b"PNG");
        assert!(sheet_to_png(&sheets[0], 5000.0).is_err());
    }

    #[test]
    fn top_left_square_is_5mm_inside_marks_box_and_fits_small_insets() {
        let page = PageOptions::default();
        let inset = page.mark_inset_mm;
        let marks = registration_marks(&page, MarkStyle::Silhouette, None);
        let sq = marks[0];
        assert!((sq[0] - inset).abs() < 1e-9);
        assert!((sq[1] - inset).abs() < 1e-9);
        assert!((sq[2] - REGISTRATION_SQUARE_MM).abs() < 1e-9);
        assert!((sq[3] - REGISTRATION_SQUARE_MM).abs() < 1e-9);
        // Aligns with the top-right bracket's top edge and the bottom-left bracket's left edge.
        assert!((marks[1][1] - sq[1]).abs() < 1e-9);
        assert!((marks[4][0] - sq[0]).abs() < 1e-9);

        let longer = PageOptions {
            mark_length_mm: 40.0,
            ..page.clone()
        };
        let sq_longer = registration_marks(&longer, MarkStyle::Silhouette, None)[0];
        assert!((sq_longer[2] - REGISTRATION_SQUARE_MM).abs() < 1e-9);
        assert!((sq_longer[3] - REGISTRATION_SQUARE_MM).abs() < 1e-9);

        let shorter = PageOptions {
            mark_length_mm: 3.0,
            ..page.clone()
        };
        let sq_shorter = registration_marks(&shorter, MarkStyle::Silhouette, None)[0];
        assert!((sq_shorter[2] - 3.0).abs() < 1e-9);
        assert!((sq_shorter[3] - 3.0).abs() < 1e-9);

        let small_inset = PageOptions {
            mark_inset_mm: 5.0,
            mark_length_mm: 20.0,
            ..page.clone()
        };
        assert!(small_inset.validate().is_ok());
        for m in registration_marks(&small_inset, MarkStyle::Silhouette, None) {
            assert!(
                m[0] >= 0.0
                    && m[1] >= 0.0
                    && m[0] + m[2] <= small_inset.width_mm
                    && m[1] + m[3] <= small_inset.height_mm,
                "mark outside page: {m:?}"
            );
        }

        let overlapping = PageOptions {
            width_mm: 50.0,
            height_mm: 50.0,
            mark_inset_mm: 0.0,
            mark_length_mm: 30.0,
            ..page.clone()
        };
        assert!(overlapping.validate().is_err());
        let just_fits = PageOptions {
            width_mm: 50.0,
            height_mm: 50.0,
            mark_inset_mm: 0.0,
            mark_length_mm: 25.0,
            ..page.clone()
        };
        assert!(just_fits.validate().is_ok());

        let silhouette = machine("silhouette-cameo").unwrap();
        let cricut = machine("cricut-maker").unwrap();
        let sil_area = art_area(&page, silhouette);
        assert!((sil_area.x0 - (inset + REGISTRATION_SQUARE_MM + ART_GAP_MM)).abs() < 1e-9);
        assert!((sil_area.y0 - (inset + REGISTRATION_SQUARE_MM + ART_GAP_MM)).abs() < 1e-9);
        let cri_area = art_area(&page, cricut);
        assert!((cri_area.x0 - (inset + REGISTRATION_SQUARE_MM + ART_GAP_MM)).abs() < 1e-9);
        assert!((cri_area.y0 - (inset + REGISTRATION_SQUARE_MM + ART_GAP_MM)).abs() < 1e-9);
        let four_page = PageOptions {
            marks: Some(MarkStyle::FourCorner),
            ..page
        };
        let four_area = art_area(&four_page, silhouette);
        assert!((four_area.x0 - (inset + four_page.mark_thickness_mm + ART_GAP_MM)).abs() < 1e-9);
        assert!((four_area.y0 - (inset + four_page.mark_thickness_mm + ART_GAP_MM)).abs() < 1e-9);
    }

    #[test]
    fn bleed_colliding_with_registration_mark_is_rejected() {
        let doc = ptc_doc();
        assert!(print_sheets(&doc, &PrintOptions::default()).is_ok());

        let ok_rounded = PrintOptions {
            bleed: true,
            bleed_mm: 2.5,
            ..PrintOptions::default()
        };
        assert!(
            print_sheets(&doc, &ok_rounded).is_ok(),
            "2.5 mm rounded bleed stays clear of the 5 mm square (< sqrt(8))"
        );

        let colliding = PrintOptions {
            bleed: true,
            bleed_mm: 3.2,
            ..PrintOptions::default()
        };
        assert!(
            print_sheets(&doc, &colliding).is_err(),
            "3.2 mm rounded bleed crosses into the 5 mm square (> sqrt(8))"
        );

        let disabled = PrintOptions {
            bleed: false,
            bleed_mm: 5.0,
            ..PrintOptions::default()
        };
        assert!(print_sheets(&doc, &disabled).is_ok());

        let mut four_colliding = PrintOptions {
            bleed: true,
            bleed_mm: 3.2,
            ..PrintOptions::default()
        };
        four_colliding.mats.page.marks = Some(MarkStyle::FourCorner);
        assert!(
            print_sheets(&doc, &four_colliding).is_err(),
            "3.2 mm bleed overlaps the top-left L bracket"
        );
    }
}
