//! Tiling: split an oversized artboard into physical sheets.
//!
//! A grid of tiles covers the board; each tile becomes its own document holding
//! the part of every shape that lies on that sheet, translated so the tile's origin
//! is its own sheet origin. Shapes are clipped to the sheet (`clip`), so no cut path
//! runs past the material edge. Overlap (`overlap_mm`) keeps neighbouring tiles
//! sharing a strip, so a shape crossing a boundary is cut on both sheets and the
//! pieces meet on the machine. Alignment marks are still to come (`docs/gaps.md` 3).

mod clip;
mod marks;

pub use marks::{MARKS_LAYER, add_marks};

use kurbo::Rect;
use stencilcraft_doc::Document;
use stencilcraft_geom::bounds_of_shape;

#[derive(Debug, thiserror::Error)]
pub enum TilingError {
    #[error("tiling: sheet size {w}×{h} mm is not positive")]
    BadSheet { w: f64, h: f64 },
    #[error("tiling: overlap {0} mm must be ≥ 0 and smaller than the sheet")]
    BadOverlap(f64),
    #[error(
        "tiling: {count} sheets exceeds the {limit}-sheet limit (use a bigger sheet or a smaller overlap)"
    )]
    TooManyTiles { count: usize, limit: usize },
    #[error("tiling: {0}")]
    Model(String),
}

/// Hard ceiling on the sheets one tiling may produce. A tiny sheet, or an overlap
/// almost as wide as the sheet, would otherwise ask for millions of sheets and run
/// the machine out of memory before the user notices a bad flag.
pub const MAX_TILES: usize = 4096;

/// One physical sheet of a tiling.
#[derive(Debug, Clone, PartialEq)]
pub struct Tile {
    /// Tile position in columns/rows, counted from the top-left of the board.
    pub col: usize,
    pub row: usize,
    /// The tile's rectangle in board coordinates, millimetres.
    pub rect: Rect,
}

/// Compute the tiling of a `board_w` × `board_h` millimetre board onto sheets
/// `sheet_w` × `sheet_h` millimetres with `overlap_mm` shared between neighbours.
pub fn layout(
    board_w: f64,
    board_h: f64,
    sheet_w: f64,
    sheet_h: f64,
    overlap_mm: f64,
) -> Result<Vec<Tile>, TilingError> {
    if !board_w.is_finite()
        || !board_h.is_finite()
        || !sheet_w.is_finite()
        || !sheet_h.is_finite()
        || !overlap_mm.is_finite()
    {
        return Err(TilingError::Model(
            "tiling: dimensions must all be finite".to_string(),
        ));
    }
    if sheet_w <= 0.0 || sheet_h <= 0.0 {
        return Err(TilingError::BadSheet {
            w: sheet_w,
            h: sheet_h,
        });
    }
    if overlap_mm < 0.0 || overlap_mm >= sheet_w.min(sheet_h) {
        return Err(TilingError::BadOverlap(overlap_mm));
    }
    // Net advance per tile: the sheet minus the strip it shares with its left
    // (resp. upper) neighbour.
    let adv_x = sheet_w - overlap_mm;
    let adv_y = sheet_h - overlap_mm;
    let cols = axis_tiles(board_w, sheet_w, adv_x);
    let rows = axis_tiles(board_h, sheet_h, adv_y);
    // `cols`/`rows` saturate at `usize::MAX` for absurd inputs, so the product is
    // checked before anything is allocated.
    let count = cols.saturating_mul(rows);
    if count > MAX_TILES {
        return Err(TilingError::TooManyTiles {
            count,
            limit: MAX_TILES,
        });
    }
    let mut tiles = Vec::with_capacity(count);
    for row in 0..rows {
        for col in 0..cols {
            let x0 = col as f64 * adv_x;
            let y0 = row as f64 * adv_y;
            // Right/bottom tiles may be narrower than a full sheet: clamp against the
            // board so nothing past the sheet lands on the machine.
            let x1 = (x0 + sheet_w).min(board_w);
            let y1 = (y0 + sheet_h).min(board_h);
            tiles.push(Tile {
                col,
                row,
                rect: Rect::new(x0, y0, x1, y1),
            });
        }
    }
    Ok(tiles)
}

/// Sheets needed to span `span` millimetres: the last sheet must still reach the
/// far edge, so tiles that would start past the board are not emitted.
fn axis_tiles(span: f64, sheet: f64, advance: f64) -> usize {
    if span <= sheet || sheet <= 0.0 || advance <= 0.0 {
        return 1;
    }
    let extra = ((span - sheet) / advance).ceil();
    if !extra.is_finite() || extra <= 0.0 {
        return 1;
    }
    // `as` saturates, which is exactly what the caller's limit check wants.
    (extra as usize).saturating_add(1)
}

/// Do the two rectangles share area, or does a degenerate zero-width/zero-height line lie on
/// the tile boundary? A 2D shape requires strict interior overlap so it does not bleed onto an
/// adjacent tile, while horizontal/vertical lines along a sheet edge are still kept.
fn rects_touch(a: kurbo::Rect, b: kurbo::Rect) -> bool {
    let x_touch = if a.width() == 0.0 {
        a.x0 >= b.x0 && a.x0 <= b.x1
    } else {
        a.x0 < b.x1 && b.x0 < a.x1
    };
    let y_touch = if a.height() == 0.0 {
        a.y0 >= b.y0 && a.y0 <= b.y1
    } else {
        a.y0 < b.y1 && b.y0 < a.y1
    };
    x_touch && y_touch
}

/// Apply an affine transform to a path element-wise: the element grammar stays
/// explicit, and this is the one place a future transform special-case belongs.
fn transform_path(path: &kurbo::BezPath, affine: kurbo::Affine) -> kurbo::BezPath {
    let mut out = kurbo::BezPath::new();
    for elem in path.elements() {
        match *elem {
            kurbo::PathEl::MoveTo(p) => out.move_to(affine * p),
            kurbo::PathEl::LineTo(p) => out.line_to(affine * p),
            kurbo::PathEl::QuadTo(c, p) => out.quad_to(affine * c, affine * p),
            kurbo::PathEl::CurveTo(c1, c2, p) => out.curve_to(affine * c1, affine * c2, affine * p),
            kurbo::PathEl::ClosePath => out.close_path(),
        }
    }
    out
}

/// Which rectangle a tiling covers: the document page (`Page`, default) or the union bounding
/// box of all visible output shapes (`Artwork`), so geometry extending past the page is still
/// cut without resizing the document.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TileScope {
    #[default]
    Page,
    Artwork,
}

impl TileScope {
    /// Parse a CLI / automation string (`"page"` or `"artwork"`).
    pub fn parse(value: &str) -> Result<Self, TilingError> {
        match value.trim().to_ascii_lowercase().as_str() {
            "page" => Ok(Self::Page),
            "artwork" => Ok(Self::Artwork),
            other => Err(TilingError::Model(format!(
                "tiling: unknown bounds '{other}' (expected 'page' or 'artwork')"
            ))),
        }
    }
}

/// Union bounding box of all visible output shapes in `doc`, in millimetres.
pub fn artwork_bounds(doc: &Document) -> Option<Rect> {
    let mut union: Option<Rect> = None;
    for op in doc.operations.iter().filter(|op| op.is_output()) {
        for id in &op.members {
            let Some(shape) = doc.get_shape(*id).filter(|shape| !shape.hidden) else {
                continue;
            };
            let Some(b) = bounds_of_shape(&shape.cut_path()) else {
                continue;
            };
            union = Some(match union {
                Some(acc) => acc.union(b),
                None => b,
            });
        }
    }
    union
}

/// A tiling request: sheet size, shared overlap, whether each sheet should carry
/// registration marks, and whether tiling covers the page or the artwork's bounds.
#[derive(Debug, Clone, PartialEq)]
pub struct SheetOptions {
    pub sheet_w: f64,
    pub sheet_h: f64,
    pub overlap_mm: f64,
    /// Stamp the three corner brackets and the neighbour-edge guide ticks on every
    /// sheet (`marks`).
    pub marks: bool,
    /// Area to tile: the page (`Page`, default) or the visible output artwork's bounds (`Artwork`).
    pub scope: TileScope,
}

/// Tile a whole document: one output document per physical sheet. Each output
/// keeps the source kerf settings and contains the visible geometry that lies on
/// the tile, clipped to the tile rectangle and translated so the tile origin is the
/// sheet origin. Hidden layers are skipped, and sheets that end up with nothing to
/// cut are not emitted. Output order is row-major, matching `layout`.
pub fn tile_document(
    doc: &Document,
    sheet_w: f64,
    sheet_h: f64,
    overlap_mm: f64,
) -> Result<Vec<Document>, TilingError> {
    tile_document_with(
        doc,
        &SheetOptions {
            sheet_w,
            sheet_h,
            overlap_mm,
            marks: false,
            scope: TileScope::Page,
        },
    )
}

/// `tile_document` with explicit options: the same tiling, optionally with
/// registration marks on each sheet so the assembled sheets can be lined up.
pub fn tile_document_with(
    doc: &Document,
    options: &SheetOptions,
) -> Result<Vec<Document>, TilingError> {
    if doc.shape_count() == 0 {
        return Err(TilingError::Model(
            "tiling: nothing to tile, document has no shapes".to_string(),
        ));
    }
    let sheet_w = options.sheet_w;
    let sheet_h = options.sheet_h;
    let overlap_mm = options.overlap_mm;
    let (origin_x, origin_y, span_w, span_h) = match options.scope {
        TileScope::Page => (0.0, 0.0, doc.board.width_mm, doc.board.height_mm),
        TileScope::Artwork => {
            let bounds = artwork_bounds(doc).ok_or_else(|| {
                TilingError::Model(
                    "tiling: nothing to tile, document has no visible output geometry".to_string(),
                )
            })?;
            (bounds.x0, bounds.y0, bounds.width(), bounds.height())
        }
    };
    let tiles: Vec<Tile> = layout(span_w, span_h, sheet_w, sheet_h, overlap_mm)?
        .into_iter()
        .map(|tile| Tile {
            col: tile.col,
            row: tile.row,
            rect: Rect::new(
                tile.rect.x0 + origin_x,
                tile.rect.y0 + origin_y,
                tile.rect.x1 + origin_x,
                tile.rect.y1 + origin_y,
            ),
        })
        .collect();
    let mut out = Vec::with_capacity(tiles.len());
    for tile in tiles {
        let mut piece = Document {
            board: stencilcraft_doc::Board {
                width_mm: tile.rect.width(),
                height_mm: tile.rect.height(),
            },
            kerf: doc.kerf.clone(),
            layers: Vec::new(),
            next_shape_id: doc.next_shape_id,
            ..Document::default()
        };
        for op in &doc.operations {
            if !op.is_output() {
                continue;
            }
            let layer_index = piece.layers.len();
            piece
                .layers
                .push(stencilcraft_doc::Layer::new(op.name.clone()));
            let op_id = piece.next_operation_id();
            piece.operations.push(stencilcraft_doc::Operation {
                id: op_id,
                name: op.name.clone(),
                kind: op.kind,
                settings: op.settings.clone(),
                color: op.color.clone(),
                visible: op.visible,
                locked: op.locked,
                members: Vec::new(),
                icon: op.icon.clone(),
            });
            for id in &op.members {
                let Some(shape) = doc.get_shape(*id).filter(|shape| !shape.hidden) else {
                    continue;
                };
                let cut = shape.cut_path();
                let Some(b) = bounds_of_shape(&cut) else {
                    continue;
                };
                if !rects_touch(b, tile.rect) {
                    continue;
                }
                // Only geometry that crosses the sheet edge needs clipping; a shape
                // wholly on the sheet keeps its curves instead of being flattened.
                let on_sheet = b.x0 >= tile.rect.x0 - 1e-9
                    && b.y0 >= tile.rect.y0 - 1e-9
                    && b.x1 <= tile.rect.x1 + 1e-9
                    && b.y1 <= tile.rect.y1 + 1e-9;
                let clipped;
                let source = if on_sheet {
                    &*cut
                } else {
                    clipped = clip::clip_path_to_rect(&cut, tile.rect);
                    &clipped
                };
                if source.elements().is_empty() {
                    continue;
                }
                let mut translated = shape.clone();
                translated.production.hidden_contours.clear();
                translated.path = transform_path(
                    source,
                    kurbo::Affine::translate((-tile.rect.x0, -tile.rect.y0)),
                );
                translated.id = piece.next_shape_id;
                piece.next_shape_id += 1;
                piece.layers[layer_index].members.push(translated.id);
                if let Some(op) = piece.operations.iter_mut().find(|o| o.id == op_id) {
                    op.members.push(translated.id);
                }
                piece.shapes.push(translated);
            }
            if piece.layers[layer_index].members.is_empty() {
                piece.layers.pop();
                piece.operations.retain(|o| o.id != op_id);
            }
        }
        // A tile the artwork never reaches needs no material: skip the sheet rather
        // than sending an empty cut job to the machine.
        if piece.layers.is_empty() {
            continue;
        }
        if options.marks {
            marks::add_marks(&mut piece, &tile, overlap_mm)?;
        }
        out.push(piece);
    }
    Ok(out)
}

/// How many visible output shapes have cut geometry past the board. Tiling covers
/// the board, not the artwork, so those parts are on no sheet: callers report the
/// count instead of presenting the clipped sheets as the whole job.
pub fn shapes_past_board(doc: &Document) -> usize {
    let board = Rect::new(0.0, 0.0, doc.board.width_mm, doc.board.height_mm);
    let mut past = std::collections::BTreeSet::new();
    for op in doc.operations.iter().filter(|op| op.is_output()) {
        for id in &op.members {
            let Some(shape) = doc.get_shape(*id).filter(|shape| !shape.hidden) else {
                continue;
            };
            let Some(b) = bounds_of_shape(&shape.cut_path()) else {
                continue;
            };
            let inside = b.x0 >= board.x0 - PAST_BOARD_TOLERANCE_MM
                && b.y0 >= board.y0 - PAST_BOARD_TOLERANCE_MM
                && b.x1 <= board.x1 + PAST_BOARD_TOLERANCE_MM
                && b.y1 <= board.y1 + PAST_BOARD_TOLERANCE_MM;
            if !inside {
                past.insert(*id);
            }
        }
    }
    past.len()
}

/// Geometry this close to the board edge still counts as on the board, so a shape
/// drawn exactly to the edge raises no warning over float noise.
const PAST_BOARD_TOLERANCE_MM: f64 = 1e-6;

/// The warning for a tiling of `doc` that leaves geometry out, or `None` when every
/// shape is on the board. English; the desktop app words its own translated copy.
pub fn past_board_warning(doc: &Document) -> Option<String> {
    let count = shapes_past_board(doc);
    (count > 0).then(|| {
        format!(
            "{count} shape(s) extend past the {} × {} mm page; tiling covers only the page, so the parts outside it are on no sheet (move them onto the page or enlarge it)",
            doc.board.width_mm, doc.board.height_mm
        )
    })
}

/// Convenience: shape count of each exported sheet, in the same order
/// `tile_document` returns them.
pub fn tile_shape_counts(
    doc: &Document,
    sheet_w: f64,
    sheet_h: f64,
    overlap_mm: f64,
) -> Result<Vec<usize>, TilingError> {
    Ok(tile_document(doc, sheet_w, sheet_h, overlap_mm)?
        .iter()
        .map(Document::shape_count)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use stencilcraft_doc::{Board, Layer};

    /// The `i`-th member shape of `layer` in `doc`.
    fn member(doc: &Document, layer: usize, i: usize) -> &stencilcraft_doc::Shape {
        doc.get_shape(doc.layers[layer].members[i]).unwrap()
    }
    use stencilcraft_geom::Point;

    /// A cut operation over the layer's members, as the operations-first model stores it.
    fn cut_operation() -> stencilcraft_doc::Operation {
        stencilcraft_doc::Operation {
            id: 1,
            name: "cut".to_string(),
            kind: stencilcraft_doc::OperationKind::Cut,
            settings: Default::default(),
            color: None,
            visible: true,
            locked: false,
            members: Vec::new(),
            icon: None,
        }
    }

    fn cross_doc(board_w: f64, board_h: f64) -> Document {
        let mut doc = Document {
            board: Board {
                width_mm: board_w,
                height_mm: board_h,
            },
            kerf: stencilcraft_doc::KerfSettings::default(),
            layers: vec![Layer::new("cut")],
            operations: vec![cut_operation()],
            next_shape_id: 1,
            ..Document::default()
        };
        // A plus-shaped set of lines along the diagonals of the board: these
        // intersect every corner tile of the grid.
        let mut p = kurbo::BezPath::new();
        p.move_to(Point::new(1.0, 1.0));
        p.line_to(Point::new(board_w - 1.0, board_h - 1.0));
        let shape = doc.push_shape(0, p).unwrap();
        doc.operations[0].members.push(shape.id);
        doc
    }

    #[test]
    fn layout_counts_tiles() {
        let tiles = layout(500.0, 400.0, 300.0, 300.0, 10.0).unwrap();
        let cols = tiles.iter().map(|t| t.col).max().unwrap() + 1;
        let rows = tiles.iter().map(|t| t.row).max().unwrap() + 1;
        assert_eq!(tiles.len(), cols * rows);
        assert_eq!(cols, 2, "500 mm on 290 mm advances needs 2 columns");
        assert_eq!(rows, 2, "400 mm on 290 mm advances needs 2 rows");
    }

    #[test]
    fn grid_coverage_has_no_gaps_and_overlap_is_bounded() {
        let board_w = 511.0;
        let board_h = 397.0;
        let sheet_w = 230.0;
        let sheet_h = 180.0;
        let overlap = 12.0;
        let tiles = layout(board_w, board_h, sheet_w, sheet_h, overlap).unwrap();
        // Sample the entire board at a 1 mm pitch. Every point must belong to
        // at least one tile; adjacent tile interiors overlap by no more than
        // the requested overlap in either axis.
        for yi in 0..=board_h as usize {
            for xi in 0..=board_w as usize {
                let x = xi as f64;
                let y = yi as f64;
                assert!(
                    tiles.iter().any(|tile| {
                        x >= tile.rect.x0
                            && x <= tile.rect.x1
                            && y >= tile.rect.y0
                            && y <= tile.rect.y1
                    }),
                    "uncovered point ({x}, {y})"
                );
            }
        }
        for a in &tiles {
            for b in &tiles {
                if a.row == b.row && a.col + 1 == b.col {
                    let shared = a.rect.x1.min(b.rect.x1) - a.rect.x0.max(b.rect.x0);
                    assert!(shared >= overlap - 1e-9, "horizontal gap: {shared}");
                    assert!(shared <= overlap + 1e-9, "horizontal overlap: {shared}");
                }
                if a.col == b.col && a.row + 1 == b.row {
                    let shared = a.rect.y1.min(b.rect.y1) - a.rect.y0.max(b.rect.y0);
                    assert!(shared >= overlap - 1e-9, "vertical gap: {shared}");
                    assert!(shared <= overlap + 1e-9, "vertical overlap: {shared}");
                }
            }
        }
    }

    #[test]
    fn no_overlap_when_sheet_covers_board() {
        let tiles = layout(200.0, 200.0, 300.0, 300.0, 5.0).unwrap();
        assert_eq!(tiles.len(), 1);
        assert_eq!(tiles[0].rect, Rect::new(0.0, 0.0, 200.0, 200.0));
    }

    #[test]
    fn last_tile_clamps_to_board() {
        let tiles = layout(500.0, 400.0, 300.0, 300.0, 10.0).unwrap();
        let max_x = tiles.iter().map(|t| t.rect.x1).fold(0.0_f64, f64::max);
        let max_y = tiles.iter().map(|t| t.rect.y1).fold(0.0_f64, f64::max);
        assert_eq!(max_x, 500.0);
        assert_eq!(max_y, 400.0);
    }

    #[test]
    fn bad_sheet_rejected() {
        assert!(matches!(
            layout(100.0, 100.0, 0.0, 300.0, 1.0),
            Err(TilingError::BadSheet { .. })
        ));
        assert!(matches!(
            layout(100.0, 100.0, 300.0, 300.0, 500.0),
            Err(TilingError::BadOverlap(_))
        ));
    }

    #[test]
    fn every_sheet_gets_only_its_part_of_the_traversing_shape() {
        let doc = cross_doc(500.0, 400.0);
        let counts = tile_shape_counts(&doc, 300.0, 300.0, 10.0).unwrap();
        // The diagonal never reaches the top-left sheet, which is therefore not
        // exported at all; the other three sheets each carry one piece of it.
        assert_eq!(counts, vec![1, 1, 1], "counts per sheet");
        let pieces = tile_document(&doc, 300.0, 300.0, 10.0).unwrap();
        assert_eq!(pieces.len(), 3);
        for piece in &pieces {
            assert_eq!(piece.shape_count(), 1);
            assert!(
                piece
                    .operations
                    .iter()
                    .any(|op| op.kind == stencilcraft_doc::OperationKind::Cut
                        && !op.members.is_empty()),
                "each sheet carries its cut operation"
            );
            // Kerf settings travel with each sheet.
            assert_eq!(piece.kerf, doc.kerf);
        }
    }

    #[test]
    fn clipped_cut_paths_stay_on_their_sheet() {
        // A rectangle far larger than one sheet: every sheet must receive the
        // intersection, never the whole rectangle.
        let mut doc = Document {
            board: Board {
                width_mm: 600.0,
                height_mm: 600.0,
            },
            kerf: stencilcraft_doc::KerfSettings::default(),
            layers: vec![Layer::new("cut")],
            operations: vec![cut_operation()],
            next_shape_id: 1,
            ..Document::default()
        };
        let mut p = kurbo::BezPath::new();
        p.move_to(Point::new(5.0, 5.0));
        p.line_to(Point::new(595.0, 5.0));
        p.line_to(Point::new(595.0, 595.0));
        p.line_to(Point::new(5.0, 595.0));
        p.close_path();
        let shape = doc.push_shape(0, p).unwrap();
        doc.operations[0].members.push(shape.id);

        // 3 × 3 sheets cover the board, but the middle one holds nothing of the
        // outline and must not be exported.
        assert_eq!(layout(600.0, 600.0, 300.0, 300.0, 10.0).unwrap().len(), 9);
        let pieces = tile_document(&doc, 300.0, 300.0, 10.0).unwrap();
        assert_eq!(pieces.len(), 8, "the middle sheet is empty and skipped");
        for piece in &pieces {
            assert_eq!(piece.shape_count(), 1);
            let b = bounds_of_shape(&member(piece, 0, 0).path).unwrap();
            assert!(b.x0 >= -1e-6 && b.y0 >= -1e-6, "off the sheet: {b:?}");
            assert!(
                b.x1 <= piece.board.width_mm + 1e-6 && b.y1 <= piece.board.height_mm + 1e-6,
                "off the sheet: {b:?} on {}×{}",
                piece.board.width_mm,
                piece.board.height_mm
            );
        }
    }

    /// Is every sampled point of the board inside at least one sheet?
    fn board_is_covered(tiles: &[Tile], board_w: f64, board_h: f64) -> bool {
        for yi in 0..=8 {
            for xi in 0..=8 {
                let x = board_w * xi as f64 / 8.0;
                let y = board_h * yi as f64 / 8.0;
                let hit = tiles.iter().any(|tile| {
                    x >= tile.rect.x0 - 1e-9
                        && x <= tile.rect.x1 + 1e-9
                        && y >= tile.rect.y0 - 1e-9
                        && y <= tile.rect.y1 + 1e-9
                });
                if !hit {
                    return false;
                }
            }
        }
        true
    }

    /// Small deterministic generator: the crate has no rand dependency, and a fixed
    /// seed keeps a failure reproducible.
    struct Lcg(u64);

    impl Lcg {
        fn next_in(&mut self, low: f64, high: f64) -> f64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let unit = (self.0 >> 11) as f64 / (1u64 << 53) as f64;
            low + unit * (high - low)
        }
    }

    #[test]
    fn every_tiling_covers_the_board_and_stays_inside_it() {
        let mut rng = Lcg(0x5EED_1234_ABCD_0001);
        let boards = [
            (100.0, 100.0),
            (300.0, 200.0),
            (511.0, 397.0),
            (1000.0, 50.0),
        ];
        let sheets: [(f64, f64); 3] = [(100.0, 100.0), (150.0, 90.0), (300.0, 300.0)];
        let mut checked = 0;
        for (board_w, board_h) in boards {
            for (sheet_w, sheet_h) in sheets {
                for overlap in [0.0, 5.0, 12.0] {
                    if overlap >= sheet_w.min(sheet_h) {
                        continue;
                    }
                    checked += check_tiling(board_w, board_h, sheet_w, sheet_h, overlap);
                }
            }
        }
        // Plus awkward, random-but-seeded sizes, including overlaps close to the sheet.
        for _ in 0..24 {
            let sheet_w = rng.next_in(40.0, 320.0);
            let sheet_h = rng.next_in(40.0, 320.0);
            let overlap = rng.next_in(0.0, sheet_w.min(sheet_h) * 0.95);
            let board_w = rng.next_in(1.0, 1400.0);
            let board_h = rng.next_in(1.0, 1400.0);
            checked += check_tiling(board_w, board_h, sheet_w, sheet_h, overlap);
        }
        assert!(checked > 30, "the sweep actually ran: {checked}");
    }

    /// Asserts one tiling's invariants and returns how many valid tilings it saw
    /// (0 for the intentionally refused ones, so the caller can count coverage).
    fn check_tiling(board_w: f64, board_h: f64, sheet_w: f64, sheet_h: f64, overlap: f64) -> usize {
        let tiles = match layout(board_w, board_h, sheet_w, sheet_h, overlap) {
            Ok(tiles) => tiles,
            Err(TilingError::TooManyTiles { .. }) => return 0,
            Err(e) => panic!(
                "unexpected tiling error for {board_w}×{board_h} on {sheet_w}×{sheet_h}+{overlap}: {e}"
            ),
        };
        assert!(!tiles.is_empty(), "a tiling always has at least one sheet");
        for tile in &tiles {
            let r = tile.rect;
            assert!(r.width() > 0.0 && r.height() > 0.0, "empty sheet: {r:?}");
            assert!(r.x0 >= -1e-9 && r.y0 >= -1e-9, "sheet off the board: {r:?}");
            assert!(
                r.x1 <= board_w + 1e-9 && r.y1 <= board_h + 1e-9,
                "sheet runs past the board: {r:?} on {board_w}×{board_h}"
            );
            assert!(
                r.width() <= sheet_w + 1e-9 && r.height() <= sheet_h + 1e-9,
                "sheet bigger than the material: {r:?} on {sheet_w}×{sheet_h}"
            );
        }
        assert!(
            board_is_covered(&tiles, board_w, board_h),
            "uncovered board point: {board_w}×{board_h} on {sheet_w}×{sheet_h}+{overlap}"
        );
        1
    }

    #[test]
    fn tiled_geometry_never_leaves_its_sheet() {
        use stencilcraft_doc::Layer as DocLayer;
        let mut doc = Document {
            board: Board {
                width_mm: 420.0,
                height_mm: 310.0,
            },
            kerf: stencilcraft_doc::KerfSettings::default(),
            layers: vec![DocLayer::new("cut")],
            operations: vec![cut_operation()],
            next_shape_id: 1,
            ..Document::default()
        };
        // A rectangle around the whole board, a diagonal and a curve: all three cross
        // sheet edges at some point in this sweep.
        let mut border = kurbo::BezPath::new();
        border.move_to(Point::new(3.0, 3.0));
        border.line_to(Point::new(417.0, 3.0));
        border.line_to(Point::new(417.0, 307.0));
        border.line_to(Point::new(3.0, 307.0));
        border.close_path();
        let shape = doc.push_shape(0, border).unwrap();
        doc.operations[0].members.push(shape.id);
        let mut diagonal = kurbo::BezPath::new();
        diagonal.move_to(Point::new(0.0, 0.0));
        diagonal.line_to(Point::new(420.0, 310.0));
        let shape = doc.push_shape(0, diagonal).unwrap();
        doc.operations[0].members.push(shape.id);
        let mut curve = kurbo::BezPath::new();
        curve.move_to(Point::new(30.0, 300.0));
        curve.curve_to(
            Point::new(150.0, 20.0),
            Point::new(280.0, 330.0),
            Point::new(400.0, 40.0),
        );
        let shape = doc.push_shape(0, curve).unwrap();
        doc.operations[0].members.push(shape.id);

        for (sheet_w, sheet_h, overlap) in [
            (300.0, 300.0, 0.0),
            (200.0, 150.0, 10.0),
            (90.0, 120.0, 30.0),
        ] {
            let pieces = tile_document(&doc, sheet_w, sheet_h, overlap).unwrap();
            assert!(!pieces.is_empty());
            for piece in &pieces {
                let (w, h) = (piece.board.width_mm, piece.board.height_mm);
                for shape in piece.shapes() {
                    let b = shape.bounds().unwrap();
                    assert!(
                        b.x0 >= -1e-6 && b.y0 >= -1e-6 && b.x1 <= w + 1e-6 && b.y1 <= h + 1e-6,
                        "geometry {b:?} escapes its {w}×{h} sheet"
                    );
                }
            }
        }
    }

    #[test]
    fn marks_option_stamps_every_sheet() {
        let doc = cross_doc(500.0, 400.0);
        let options = SheetOptions {
            sheet_w: 300.0,
            sheet_h: 300.0,
            overlap_mm: 10.0,
            marks: true,
            scope: TileScope::Page,
        };
        let pieces = tile_document_with(&doc, &options).unwrap();
        assert_eq!(pieces.len(), 3);
        for piece in &pieces {
            let marks = piece
                .layers
                .iter()
                .find(|l| l.name == MARKS_LAYER)
                .expect("marks layer on every sheet");
            assert!(
                piece
                    .operations
                    .iter()
                    .any(|op| op.kind == stencilcraft_doc::OperationKind::Engrave
                        && !op.members.is_empty()),
                "each sheet carries its engrave marks operation"
            );
            assert!(!marks.members.is_empty());
            for id in &marks.members {
                let shape = piece.get_shape(*id).unwrap();
                let b = shape.bounds().unwrap();
                assert!(b.x0 >= -1e-9 && b.y0 >= -1e-9, "mark off the sheet: {b:?}");
                assert!(
                    b.x1 <= piece.board.width_mm + 1e-9 && b.y1 <= piece.board.height_mm + 1e-9,
                    "mark off the sheet: {b:?}"
                );
            }
        }
        // Marks are opt-in: the default tiling leaves the sheets bare.
        let plain = tile_document(&doc, 300.0, 300.0, 10.0).unwrap();
        assert!(
            !plain
                .iter()
                .any(|p| p.layers.iter().any(|l| l.name == MARKS_LAYER))
        );
    }

    #[test]
    fn overlap_almost_as_wide_as_the_sheet_still_needs_one_sheet() {
        // 299 mm of overlap on a 300 mm sheet advances 1 mm per tile: counting
        // advances instead of sheets would ask for 90 000 sheets.
        let tiles = layout(300.0, 300.0, 300.0, 300.0, 299.0).unwrap();
        assert_eq!(tiles.len(), 1);
    }

    #[test]
    fn absurd_tilings_are_refused() {
        // A 100 mm sheet with a 99.9 mm overlap advances 0.1 mm: this would want
        // ~100 000 sheets per axis.
        assert!(matches!(
            layout(10_000.0, 10_000.0, 100.0, 100.0, 99.9),
            Err(TilingError::TooManyTiles { .. })
        ));
    }

    #[test]
    fn empty_document_is_an_error() {
        let doc = Document::default();
        assert!(matches!(
            tile_document(&doc, 300.0, 300.0, 5.0),
            Err(TilingError::Model(_))
        ));
    }

    #[test]
    fn tile_origin_translates_shapes_to_sheet_space() {
        let doc = cross_doc(500.0, 400.0);
        let pieces = tile_document(&doc, 300.0, 300.0, 10.0).unwrap();
        // The bottom-right sheet starts at (290, 290) and holds the diagonal from
        // (363, 290) to (499, 399), i.e. roughly (73, 0) to (209, 109) in sheet space.
        let bottom_right = pieces.last().expect("sheets are never empty");
        assert_eq!(bottom_right.board.width_mm, 210.0);
        let b = bounds_of_shape(&member(bottom_right, 0, 0).path).unwrap();
        assert!((b.x0 - 72.6).abs() < 1.0, "shape origin: {b:?}");
        assert!(
            b.y0.abs() < 1.0,
            "shape touches the sheet's top edge: {b:?}"
        );
        assert!(b.x1 <= 210.0 + 1e-6 && b.y1 <= 110.0 + 1e-6, "{b:?}");
    }

    #[test]
    fn shapes_past_the_board_are_reported_and_edge_aligned_ones_are_not() {
        // The diagonal of `cross_doc` stays on the board; a board-filling line reaches
        // exactly to its edges.
        let mut doc = cross_doc(210.0, 297.0);
        let mut edge = kurbo::BezPath::new();
        edge.move_to(Point::new(0.0, 0.0));
        edge.line_to(Point::new(210.0, 297.0));
        let edge_id = doc.push_shape(0, edge).unwrap().id;
        doc.operations[0].members.push(edge_id);
        assert_eq!(shapes_past_board(&doc), 0);
        assert!(past_board_warning(&doc).is_none());

        // A line running off the right edge is clipped by tiling, so it must be reported.
        let mut wide = kurbo::BezPath::new();
        wide.move_to(Point::new(30.0, 36.0));
        wide.line_to(Point::new(380.0, 36.0));
        let wide_id = doc.push_shape(0, wide).unwrap().id;
        doc.operations[0].members.push(wide_id);
        assert_eq!(shapes_past_board(&doc), 1);
        assert!(past_board_warning(&doc).is_some());

        // Hidden shapes are not exported, so they are not reported either.
        let hidden = doc.shapes.iter_mut().find(|s| s.id == wide_id).unwrap();
        hidden.hidden = true;
        assert_eq!(shapes_past_board(&doc), 0);
    }

    #[test]
    fn edge_aligned_line_is_kept_on_its_sheet() {
        let mut doc = Document::default();
        doc.board.width_mm = 100.0;
        doc.board.height_mm = 100.0;
        let mut top_edge = kurbo::BezPath::new();
        top_edge.move_to((10.0, 0.0));
        top_edge.line_to((90.0, 0.0));
        let id = doc.push_shape(0, top_edge).unwrap().id;
        doc.operations = vec![stencilcraft_doc::Operation {
            id: 1,
            name: "cut".into(),
            kind: stencilcraft_doc::OperationKind::Cut,
            settings: Default::default(),
            color: None,
            visible: true,
            locked: false,
            members: vec![id],
            icon: None,
        }];
        let pieces = tile_document(&doc, 100.0, 100.0, 0.0).unwrap();
        assert_eq!(pieces.len(), 1);
        assert_eq!(
            pieces[0].shape_count(),
            1,
            "zero-height line along sheet edge must not be dropped"
        );
    }

    #[test]
    fn artwork_scope_tiles_geometry_extending_past_the_page() {
        let mut doc = Document::default();
        doc.board.width_mm = 100.0;
        doc.board.height_mm = 100.0;
        // Rectangle placed from (-50, 20) to (350, 120): spans 400×100 mm, well past the page.
        let mut rect = kurbo::BezPath::new();
        rect.move_to((-50.0, 20.0));
        rect.line_to((350.0, 20.0));
        rect.line_to((350.0, 120.0));
        rect.line_to((-50.0, 120.0));
        rect.close_path();
        let id = doc.push_shape(0, rect).unwrap().id;
        doc.operations = vec![stencilcraft_doc::Operation {
            id: 1,
            name: "cut".into(),
            kind: stencilcraft_doc::OperationKind::Cut,
            settings: Default::default(),
            color: None,
            visible: true,
            locked: false,
            members: vec![id],
            icon: None,
        }];
        assert_eq!(shapes_past_board(&doc), 1);

        let pieces = tile_document_with(
            &doc,
            &SheetOptions {
                sheet_w: 250.0,
                sheet_h: 200.0,
                overlap_mm: 10.0,
                marks: true,
                scope: TileScope::Artwork,
            },
        )
        .unwrap();
        // 400 mm span on 250 mm sheets with 10 mm overlap -> 2 sheets (250 mm + 160 mm wide).
        assert_eq!(pieces.len(), 2);
        assert!((pieces[0].board.width_mm - 250.0).abs() < 1e-6);
        assert!((pieces[1].board.width_mm - 160.0).abs() < 1e-6);
        for piece in &pieces {
            assert!(piece.shape_count() > 0);
            for shape in piece.shapes() {
                let b = shape.bounds().unwrap();
                assert!(b.x0 >= -1e-6 && b.y0 >= -1e-6);
                assert!(b.x1 <= piece.board.width_mm + 1e-6);
                assert!(b.y1 <= piece.board.height_mm + 1e-6);
            }
        }
    }
}
