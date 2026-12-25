//! The command model: every user-visible behaviour is a `Command` variant, run
//! through [`Engine::run`], reached from the UI, the CLI and the control/MCP
//! surface alike. Commands are serde-tagged so a JSON message can name one
//! (`"command": "shape.add-rect", "params": {...}`), matching the CLI's `mcp`.
//!
//! Undo/redo snapshots whole documents for now (documents are small;
//! structural sharing is on the roadmap — `docs/gaps.md` 6) — but the history
//! API is already the one the actors use, so swapping in a shared-structure
//! stack later must not touch any caller.

pub mod hardware;
pub use hardware::HardwareCommand;
pub mod barcode;
pub mod cut_tools;
pub mod document;
pub mod generate;
mod path_edit;
mod production;
pub mod text;
pub use production::{ProductionCommand, ProductionEffect, ProductionField, StickerCut};
pub use stencilcraft_layout::NestAlgorithm;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

pub use path_edit::{
    NodeAxis, NodeCount, NodeRef, NodeType, PathEnd, SegmentType, StrokeCap, StrokeJoin,
};
use vectorcraft_geom::PathData as AnchorPath;

use kurbo::BezPath;
use serde::{Deserialize, Serialize};
use serde_json::json;
use stencilcraft_doc::{CutStyle, Document};
use stencilcraft_kerf::JoinStyle;
use vectorcraft_engine::Session as VectorCraftSession;
use vectorcraft_engine::doc::color::{Color, Paint};
use vectorcraft_engine::doc::geom::PathData;
use vectorcraft_engine::doc::{Appearance, AppearanceItem, FillLayer, Node, NodeId, NodeKind};

const POINTS_PER_MM: f64 = 72.0 / 25.4;

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    Internal(String),
}

impl From<stencilcraft_doc::DocError> for EngineError {
    fn from(e: stencilcraft_doc::DocError) -> Self {
        EngineError::Internal(e.to_string())
    }
}

/// The command set. Every variant must carry enough data to execute AND to make
/// sense in a control-channel message: only plain, serde-serializable params.
/// Names use the dot convention the control protocol documents
/// (`"command": "shape.add-rect"`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "command", content = "params")]
pub enum Command {
    /// Add a rectangle cut shape on the topmost cut layer.
    #[serde(rename = "shape.add-rect")]
    ShapeAddRect {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    },
    /// Add a VectorCraft ellipse inside the given bounds, in millimetres.
    #[serde(rename = "shape.add-ellipse")]
    ShapeAddEllipse {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    },
    /// Add a VectorCraft rounded rectangle, with a uniform corner radius in millimetres.
    #[serde(rename = "shape.add-rounded-rect")]
    ShapeAddRoundedRect {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        radius: f64,
    },
    /// Add a regular VectorCraft polygon centred at the given point, in millimetres.
    #[serde(rename = "shape.add-polygon")]
    ShapeAddPolygon {
        cx: f64,
        cy: f64,
        radius: f64,
        sides: u32,
        rotation: f64,
    },
    /// Add a VectorCraft star centred at the given point, in millimetres.
    #[serde(rename = "shape.add-star")]
    ShapeAddStar {
        cx: f64,
        cy: f64,
        radius: f64,
        inner_radius: f64,
        points: u32,
        rotation: f64,
    },
    /// Undo the latest command through VectorCraft's journal and restore StencilCraft metadata.
    #[serde(rename = "edit.undo")]
    Undo,
    /// Redo the latest undone command through VectorCraft's journal and restore StencilCraft metadata.
    #[serde(rename = "edit.redo")]
    Redo,
    /// Remove a shape by id.
    #[serde(rename = "shape.remove")]
    ShapeRemove { id: u64 },
    /// Remove multiple shapes as one undoable document edit.
    #[serde(rename = "shapes.remove")]
    ShapesRemove { ids: Vec<u64> },
    /// Remove shapes and placed images together as one undoable document edit: what Delete
    /// does with a mixed selection.
    #[serde(rename = "objects.remove")]
    ObjectsRemove {
        #[serde(default)]
        shape_ids: Vec<u64>,
        #[serde(default)]
        image_ids: Vec<u64>,
    },
    /// Duplicate one or more shapes as one undoable edit, moved by `dx_mm`/`dy_mm` (default 0:
    /// at their exact positions).
    #[serde(rename = "shapes.duplicate")]
    ShapesDuplicate {
        ids: Vec<u64>,
        #[serde(default)]
        dx_mm: f64,
        #[serde(default)]
        dy_mm: f64,
    },
    /// Translate a shape by a finite millimetre offset.
    #[serde(rename = "shape.move")]
    ShapeMove { id: u64, dx_mm: f64, dy_mm: f64 },
    /// Rotate a shape counter-clockwise around its centre, in degrees.
    #[serde(rename = "shape.rotate")]
    ShapeRotate { id: u64, degrees: f64 },
    /// Scale a shape around its centre. Factors must be positive and finite.
    #[serde(rename = "shape.scale")]
    ShapeScale { id: u64, scale_x: f64, scale_y: f64 },
    /// Set a shape's axis-aligned bounds in millimetres.
    #[serde(rename = "shape.set-bounds")]
    ShapeSetBounds {
        id: u64,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    },
    /// Add an imported vector path to the matching production layer.
    #[serde(rename = "shape.add-path")]
    ShapeAddPath { path: BezPath, style: CutStyle },
    /// Replace a shape's vector path in-place (e.g. from interactive node editing).
    #[serde(rename = "shape.set-path")]
    ShapeSetPath { id: u64, path: BezPath },
    /// Change the production style (Cut / Engrave) of one or more shapes.
    #[serde(rename = "shapes.set-style")]
    ShapesSetStyle { ids: Vec<u64>, style: CutStyle },
    /// Add imported vector paths together as one undoable document edit.
    #[serde(rename = "shape.add-paths")]
    ShapeAddPaths { shapes: Vec<(BezPath, CutStyle)> },
    /// Merge imported vector artwork, preserving groups and explicit visual colours.
    #[serde(rename = "shape.import-artwork")]
    ShapeImportArtwork { source: Box<Document> },
    /// Apply a curve-preserving Pathfinder operation to two filled shapes.
    #[serde(rename = "shape.boolean")]
    ShapeBoolean {
        a: u64,
        b: u64,
        operation: BooleanOperation,
    },
    /// Apply a VectorCraft Pathfinder operation to selected shapes, from back to front.
    #[serde(rename = "shape.pathfinder")]
    ShapePathfinder {
        ids: Vec<u64>,
        operation: BooleanOperation,
    },
    /// Transform multiple shapes together about their combined bounds center.
    #[serde(rename = "shapes.transform")]
    ShapesTransform {
        ids: Vec<u64>,
        dx_mm: f64,
        dy_mm: f64,
        scale_x: f64,
        scale_y: f64,
        degrees: f64,
    },
    /// Apply an affine map `[a, b, c, d, e, f]` (x' = a·x + c·y + e, y' = b·x + d·y + f) to the
    /// shapes as one edit: what an on-canvas transform box produces (scale, stretch, rotate,
    /// mirror). Degenerate (flattening) maps are refused.
    #[serde(rename = "shapes.affine")]
    ShapesAffine { ids: Vec<u64>, matrix: [f64; 6] },
    /// Align multiple shapes by their overall bounds or to the board edge/center.
    #[serde(rename = "shapes.align")]
    ShapesAlign {
        ids: Vec<u64>,
        alignment: Alignment,
        to_board: bool,
    },
    /// Evenly distribute the selected shapes along one axis.
    #[serde(rename = "shapes.distribute")]
    ShapesDistribute {
        ids: Vec<u64>,
        axis: DistributionAxis,
    },
    /// Evenly distribute a specific edge or center of each selected shape.
    #[serde(rename = "shapes.distribute-anchors")]
    ShapesDistributeAnchors {
        ids: Vec<u64>,
        anchor: DistributionAnchor,
    },
    /// Copy the selection once beside itself: the copy's bounds touch the
    /// selection's bounds on `side`, `gap_mm` (finite, ≥ 0) apart.
    #[serde(rename = "shapes.replicate-side")]
    ShapesReplicateSide {
        ids: Vec<u64>,
        side: Side,
        gap_mm: f64,
    },
    /// A row (`horizontal`, growing right) or column (`vertical`, growing up) of
    /// `count` items in total, the selection being the first; `gap_mm` between items.
    #[serde(rename = "shapes.replicate-array")]
    ShapesReplicateArray {
        ids: Vec<u64>,
        axis: DistributionAxis,
        count: u32,
        gap_mm: f64,
    },
    /// Fill the board with as many copies as fit on the selection's grid (pitch =
    /// selection size + `gap_mm`), keeping the selection as one cell of it.
    #[serde(rename = "shapes.replicate-fill")]
    ShapesReplicateFill { ids: Vec<u64>, gap_mm: f64 },
    /// A mirrored copy placed on `side`: left/right copies flip horizontally,
    /// above/below copies flip vertically.
    #[serde(rename = "shapes.mirror-copy")]
    ShapesMirrorCopy {
        ids: Vec<u64>,
        side: Side,
        gap_mm: f64,
    },
    /// A radial array: `count` items in total, the selection being the first, rotated
    /// in equal steps of 360°/count about the selection's bounds centre. With `half_turn`
    /// the steps are 180°/count (Silhouette's Rotate One/Two/Three/Five Copies: the copies
    /// fan over half a turn).
    #[serde(rename = "shapes.rotate-copies")]
    ShapesRotateCopies {
        ids: Vec<u64>,
        count: u32,
        #[serde(default)]
        half_turn: bool,
    },
    /// Add an offset outline of each selected shape (the originals stay): positive
    /// `distance_mm` grows the solid, negative is an internal offset. `join` is
    /// `miter` (default), `round` or `bevel`; `miter_limit` (≥ 1, default 4) is the
    /// corner limit as a multiple of the distance.
    #[serde(rename = "shapes.offset")]
    ShapesOffset {
        ids: Vec<u64>,
        distance_mm: f64,
        #[serde(default)]
        join: JoinStyle,
        #[serde(default = "default_miter_limit")]
        miter_limit: f64,
        /// Unite overlapping offsets (of the same cut style) into one outline.
        #[serde(default)]
        weld: bool,
    },
    /// Add a layer with a name and an optional operation (a plain add is operation-less).
    #[serde(rename = "layer.add")]
    LayerAdd {
        name: String,
        #[serde(default)]
        operation: Option<stencilcraft_doc::OperationKind>,
    },
    /// Set visibility of a layer by index.
    #[serde(rename = "layer.set-visible")]
    LayerSetVisible { index: usize, visible: bool },
    /// Remove a layer by index (at least one layer must remain).
    #[serde(rename = "layer.remove")]
    LayerRemove { index: usize },
    /// Set the kerf width (millimetres; exports compensate when asked).
    #[serde(rename = "kerf.set")]
    KerfSet { width_mm: f64 },
    /// Resize the document board without clearing existing layers or shapes.
    #[serde(rename = "document.set-board")]
    DocumentSetBoard { width_mm: f64, height_mm: f64 },
    /// Clear the document to a fresh board.
    #[serde(rename = "document.new")]
    DocumentNew { width_mm: f64, height_mm: f64 },

    /// Place a raster image (pixels as base64 PNG; `id` is assigned). Hosts build it
    /// with `stencilcraft_raster::place` from a decoded file.
    #[serde(rename = "image.place")]
    ImagePlace {
        image: stencilcraft_doc::RasterImage,
    },

    #[serde(rename = "image.remove")]
    ImageRemove { id: u64 },

    /// Centre a placed image on the main board at the largest size that fits its pixel aspect ratio.
    #[serde(rename = "image.fit-board")]
    ImageFitBoard { id: u64 },

    /// Move/resize a placed image, millimetres. `rotation_deg` (when given) turns it clockwise
    /// about its centre, in degrees; omitted keeps the current turn.
    #[serde(rename = "image.set-bounds")]
    ImageSetBounds {
        id: u64,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        #[serde(default)]
        rotation_deg: Option<f64>,
    },

    /// Trace a placed image into closed paths (`options` as
    /// `stencilcraft_raster::TraceOptions`; every field optional). Detach mode also
    /// clears the traced pixels from the image. `area` (millimetres: x, y, width, height)
    /// traces only that part of the image, as Silhouette's trace area does; `compound`
    /// makes the result one compound path instead of a shape per contour.
    /// Trace by Colour: each of `colours` (`#rrggbb`, 1–16, e.g. from
    /// `stencilcraft_raster::palette`) traces the pixels nearest it into its own layer, as one
    /// compound path filled and lined with that colour. `options` supplies despeckle,
    /// smoothing, corners and outer-edge mode; `area` limits it as for `image.trace`.
    /// `ignore` colours (the background, colours left out) still claim their pixels but make
    /// no shapes.
    #[serde(rename = "image.trace-colours")]
    ImageTraceColours {
        id: u64,
        colours: Vec<String>,
        #[serde(default)]
        ignore: Vec<String>,
        #[serde(default)]
        options: stencilcraft_raster::TraceOptions,
        #[serde(default)]
        area: Option<[f64; 4]>,
    },
    #[serde(rename = "image.trace")]
    ImageTrace {
        id: u64,
        #[serde(default)]
        options: stencilcraft_raster::TraceOptions,
        #[serde(default = "cut_style")]
        style: CutStyle,
        #[serde(default)]
        area: Option<[f64; 4]>,
        #[serde(default)]
        compound: bool,
    },

    /// Make the image's border-connected background transparent (`tolerance` 0–100 %).
    /// PixScan by hand: straighten the photo of a page whose corners are at `corners` (image
    /// pixels: top-left, top-right, bottom-right, bottom-left) into a `width_mm` × `height_mm`
    /// image placed at the page's origin, so the design lines up with the real page.
    #[serde(rename = "image.rectify")]
    ImageRectify {
        id: u64,
        corners: [[f64; 2]; 4],
        width_mm: f64,
        height_mm: f64,
    },
    #[serde(rename = "image.adjust")]
    ImageAdjust {
        id: u64,
        #[serde(flatten)]
        adjust: stencilcraft_raster::Adjust,
    },
    #[serde(rename = "image.remove-background")]
    ImageRemoveBackground { id: u64, tolerance: f64 },
    /// Upload cleanup's Select: the pixels like the one at document point (`x_mm`, `y_mm`)
    /// become transparent (`tolerance` 0–100 %), the connected region only when `contiguous`.
    /// Upload cleanup's Erase brush: the pixels within `radius_mm` of the stroke through
    /// `points_mm` (document millimetres) become transparent, one undo step a stroke.
    /// Upload cleanup's Reduce Colours: every pixel of the image snapped to its `colours`
    /// (1–16) main colours.
    #[serde(rename = "image.reduce-colours")]
    ImageReduceColours { id: u64, colours: u32 },
    /// Upload cleanup's Despeckle: opaque islands under `area_px` pixels become transparent.
    #[serde(rename = "image.despeckle")]
    ImageDespeckle { id: u64, area_px: u32 },
    /// Upload cleanup's Smooth: a median filter of `radius_px` (1–10) pixels.
    #[serde(rename = "image.smooth")]
    ImageSmooth { id: u64, radius_px: u32 },
    #[serde(rename = "image.erase-brush")]
    ImageEraseBrush {
        id: u64,
        points_mm: Vec<[f64; 2]>,
        radius_mm: f64,
    },
    #[serde(rename = "image.erase-colour")]
    ImageEraseColour {
        id: u64,
        x_mm: f64,
        y_mm: f64,
        tolerance: f64,
        #[serde(default = "default_true")]
        contiguous: bool,
    },
    /// Break a shape's path at one node: a closed contour opens there, an open one splits in
    /// two (both pieces stay in the shape; `shapes.release-compound` separates them).
    #[serde(rename = "path.break")]
    PathBreak {
        id: u64,
        contour: usize,
        node: usize,
    },
    /// Join two open contours end to end. `b` may be another shape (it is consumed) or another
    /// contour of `a`. Ends default to the nearest pair; coincident ends merge into one node,
    /// otherwise a straight segment joins them.
    #[serde(rename = "path.join")]
    PathJoin {
        a: u64,
        #[serde(default)]
        a_contour: usize,
        b: u64,
        #[serde(default)]
        b_contour: usize,
        #[serde(default)]
        a_end: Option<PathEnd>,
        #[serde(default)]
        b_end: Option<PathEnd>,
    },
    /// Average the endpoints of two open contours (or both ends of one open contour) to their
    /// midpoint and fuse them into a single node (`Object › Path › Average & Join`).
    #[serde(rename = "path.average-and-join")]
    PathAverageAndJoin {
        a: u64,
        #[serde(default)]
        a_contour: usize,
        b: u64,
        #[serde(default)]
        b_contour: usize,
        #[serde(default)]
        a_end: Option<PathEnd>,
        #[serde(default)]
        b_end: Option<PathEnd>,
    },
    /// Remove stray points (isolated move points with no drawing segments) and empty contours
    /// from the document, or from `ids` when non-empty (`Object › Path › Clean Up`).
    #[serde(rename = "path.clean-up")]
    PathCleanUp {
        #[serde(default)]
        ids: Vec<u64>,
    },
    /// Split each target shape's bounding box into a `rows × columns` grid of cut rectangles
    /// (`Object › Path › Split Into Grid…`).
    #[serde(rename = "path.split-into-grid")]
    PathSplitIntoGrid {
        ids: Vec<u64>,
        rows: u32,
        columns: u32,
        #[serde(default)]
        row_gutter_mm: f64,
        #[serde(default)]
        col_gutter_mm: f64,
    },
    /// Add corner crop/trim marks around the union bounding box of `ids` (or all visible shapes
    /// when `ids` is empty) (`Object › Create Trim Marks`).
    #[serde(rename = "shapes.create-trim-marks")]
    ShapesCreateTrimMarks {
        #[serde(default)]
        ids: Vec<u64>,
        #[serde(default = "default_trim_mark_length_mm")]
        length_mm: f64,
        #[serde(default = "default_trim_mark_offset_mm")]
        offset_mm: f64,
    },
    /// Close an open contour (coincident ends merge, otherwise a closing line is added).
    #[serde(rename = "path.close")]
    PathClose {
        id: u64,
        #[serde(default)]
        contour: usize,
    },
    /// Move nodes to their average position along `axis`.
    #[serde(rename = "path.average-nodes")]
    PathAverageNodes {
        id: u64,
        nodes: Vec<NodeRef>,
        axis: NodeAxis,
    },
    /// Move nodes to their centroid and fuse neighbouring ones on a contour into one node.
    #[serde(rename = "path.merge-nodes")]
    PathMergeNodes { id: u64, nodes: Vec<NodeRef> },
    /// Delete nodes, refitting the neighbouring segments; contours left with fewer than two
    /// nodes disappear. Deleting every node is an error (remove the shape instead).
    #[serde(rename = "path.delete-nodes")]
    PathDeleteNodes { id: u64, nodes: Vec<NodeRef> },
    /// Convert nodes to corner (handles retracted) or smooth (collinear handles).
    #[serde(rename = "path.set-node-type")]
    PathSetNodeType {
        id: u64,
        nodes: Vec<NodeRef>,
        kind: NodeType,
    },
    /// Make one segment (from node `segment` to the next) straight or curved.
    #[serde(rename = "path.set-segment")]
    PathSetSegment {
        id: u64,
        contour: usize,
        segment: usize,
        kind: SegmentType,
    },
    /// Refit paths with fewer nodes, staying within `tolerance_mm` of the original.
    #[serde(rename = "path.simplify")]
    PathSimplify { ids: Vec<u64>, tolerance_mm: f64 },
    /// Reverse the direction (winding / cutting order) of every contour in the shapes.
    #[serde(rename = "path.reverse")]
    PathReverse { ids: Vec<u64> },
    /// Insert a midpoint anchor on every segment of every contour in the shapes.
    #[serde(rename = "path.add-anchor-points")]
    PathAddAnchorPoints { ids: Vec<u64> },
    /// Replace each stroked path with the filled contour of a stroke `width_mm` wide.
    #[serde(rename = "path.outline-stroke")]
    PathOutlineStroke {
        ids: Vec<u64>,
        width_mm: f64,
        #[serde(default)]
        join: StrokeJoin,
        #[serde(default)]
        cap: StrokeCap,
        /// Miter limit as a multiple of the stroke width (default 4, between 1 and 100).
        #[serde(default)]
        miter_limit: Option<f64>,
    },
    /// Convert live shapes (rectangle, ellipse, polygon, star primitives) to plain paths.
    #[serde(rename = "shapes.to-path")]
    ShapesToPath { ids: Vec<u64> },
    /// Combine shapes into one compound path, kept in the bottom-most shape's id and style.
    #[serde(rename = "shapes.make-compound")]
    ShapesMakeCompound { ids: Vec<u64> },
    /// Release Compound Path / Detach: split each shape into one shape per contour (the first
    /// contour keeps the id).
    #[serde(rename = "shapes.release-compound")]
    ShapesReleaseCompound { ids: Vec<u64> },
    /// Object › Modify › Detach Lines (Silhouette): a filled shape's line becomes its own shape
    /// right above it, the stroke `width_mm` wide outlined into a closed contour and filled
    /// with the old line colour; the original keeps its fill and loses its line colour. Shapes
    /// without a fill are left as they are.
    #[serde(rename = "shapes.detach-lines")]
    ShapesDetachLines { ids: Vec<u64>, width_mm: f64 },
    /// Nesting (Silhouette's Nesting panel): pack the selected shapes and placed images onto
    /// the page as tightly as they go, `spacing_mm` apart, turning them in
    /// `rotation_step_deg` steps (0 keeps them upright). `algorithm` is `bounding-box`
    /// (default) or `voxel`; voxel packs rasterised shapes and an image's alpha silhouette on a
    /// `voxel_mm` cell (0.1–10) so concave pieces and transparent margins can share a gap, and
    /// falls back to bounding boxes when it cannot place every piece. One undo step; an error
    /// when they do not fit on the page.
    #[serde(rename = "shapes.nest")]
    ShapesNest {
        ids: Vec<u64>,
        #[serde(default)]
        spacing_mm: f64,
        #[serde(default)]
        rotation_step_deg: f64,
        #[serde(default)]
        algorithm: NestAlgorithm,
        #[serde(default = "default_voxel_mm")]
        voxel_mm: f64,
    },
    /// Cut the shapes along the straight line `from` → `to` (Silhouette's Knife). `solid`
    /// separates closed shapes into closed pieces with `gap_mm` between them; `outline` splits
    /// every shape's lines into open pieces where the line crosses (and removes `gap_mm` of line
    /// there when it is above zero). Shapes the line misses are unchanged.
    #[serde(rename = "shapes.knife")]
    ShapesKnife {
        ids: Vec<u64>,
        from: [f64; 2],
        to: [f64; 2],
        mode: cut_tools::CutMode,
        #[serde(default)]
        gap_mm: f64,
    },
    /// Stencil bridges: each island of the shapes (a hole that would fall out of the stencil)
    /// keeps `width_mm` strips of material joining it to the sheet, through its centre.
    #[serde(rename = "shapes.bridge")]
    ShapesBridge {
        ids: Vec<u64>,
        #[serde(default = "bridge_width")]
        width_mm: f64,
        #[serde(default)]
        direction: cut_tools::BridgeDirection,
    },
    /// Erase along a brush stroke through `points` (Silhouette's Eraser). `solid` removes the
    /// swept area from closed shapes and keeps each piece left; `outline` removes the lines the
    /// brush covers. Shapes erased completely are removed.
    #[serde(rename = "shapes.erase")]
    ShapesErase {
        ids: Vec<u64>,
        points: Vec<[f64; 2]>,
        size_mm: f64,
        brush: cut_tools::BrushShape,
        mode: cut_tools::CutMode,
    },
    /// Lock or unlock shapes. Locked shapes reject edits and are left out of selections.
    #[serde(rename = "shapes.set-locked")]
    ShapesSetLocked { ids: Vec<u64>, locked: bool },
    /// Hide or show shapes. Hidden shapes are not exported or selected.
    #[serde(rename = "shapes.set-hidden")]
    ShapesSetHidden { ids: Vec<u64>, hidden: bool },
    /// Query: shape, contour and node counts (all shapes when `ids` is empty). Not undoable.
    #[serde(rename = "query.node-count")]
    QueryNodeCount {
        #[serde(default)]
        ids: Vec<u64>,
    },
    /// Query: selectable shapes with the same fill as `id` (explicit colour, or the default operation colour and contour kind).
    #[serde(rename = "select.same-fill")]
    SelectSameFill { id: u64 },
    /// Query: selectable shapes with the same stroke as `id` (explicit colour, or the default operation colour).
    #[serde(rename = "select.same-stroke")]
    SelectSameStroke { id: u64 },
    /// Query: every selectable shape not in `ids`.
    #[serde(rename = "select.inverse")]
    SelectInverse {
        #[serde(default)]
        ids: Vec<u64>,
    },
    // Generators and effects: params and behaviour in `generate.rs` and `docs/mcp.md`.
    /// Add one filled compound path, preserving the quiet margin inside the requested box.
    #[serde(rename = "generate.barcode")]
    GenerateBarcode(barcode::Barcode),
    #[serde(rename = "generate.shape")]
    GenerateShape(generate::ShapeArgs),
    #[serde(rename = "generate.score-line")]
    GenerateScoreLine(generate::ScoreLineArgs),
    #[serde(rename = "generate.fill")]
    GenerateFill(generate::FillArgs),
    #[serde(rename = "generate.tool-lines")]
    GenerateToolLines(generate::ToolLinesArgs),
    #[serde(rename = "generate.rhinestone")]
    GenerateRhinestone(generate::RhinestoneArgs),
    #[serde(rename = "generate.punch")]
    GeneratePunch(generate::PunchArgs),
    #[serde(rename = "generate.popup")]
    GeneratePopup(stencilcraft_generate::popup::PopupParams),
    #[serde(rename = "generate.puzzle")]
    GeneratePuzzle(generate::PuzzleArgs),
    #[serde(rename = "generate.weed")]
    GenerateWeed(generate::WeedArgs),
    #[serde(rename = "generate.registration")]
    GenerateRegistration(generate::RegistrationArgs),
    #[serde(rename = "generate.warp")]
    GenerateWarp(generate::WarpArgs),
    /// Lattice: turn closed shapes into a grid of holes inside a border.
    #[serde(rename = "generate.lattice")]
    GenerateLattice(generate::LatticeArgs),
    /// Free Distort / Lattice: move the corners of a grid over the shapes.
    #[serde(rename = "shapes.distort")]
    GenerateDistort(generate::DistortArgs),
    #[serde(rename = "generate.perforate")]
    GeneratePerforate(generate::PerforateArgs),
    #[serde(rename = "generate.wavy")]
    GenerateWavy(generate::WavyArgs),
    #[serde(rename = "generate.object-on-path")]
    GenerateObjectOnPath(generate::ObjectOnPathArgs),
    #[serde(rename = "generate.replicate")]
    GenerateReplicate(generate::ReplicateArgs),
    #[serde(rename = "generate.release")]
    GenerateRelease(generate::IdsArgs),
    /// Live text (`text.rs`; params in `docs/mcp.md` › Text). Add an editable text object.
    #[serde(rename = "text.add")]
    TextAdd(text::TextAdd),
    /// Change some of a text object's parameters and lay it out again.
    #[serde(rename = "text.edit")]
    TextEdit(text::TextEdit),
    /// Convert the letter case of one or more live text objects in place.
    #[serde(rename = "text.change-case")]
    TextChangeCase { ids: Vec<u64>, case: text::TextCase },
    /// Find and replace text across live text objects in place.
    #[serde(rename = "text.replace-all")]
    TextReplaceAll(text::TextReplaceAll),
    /// Convert straight quotes, double/triple hyphens and ellipses into typographic punctuation.
    #[serde(rename = "text.smart-punctuation")]
    TextSmartPunctuation(text::TextSmartPunctuation),
    /// Keep the outlines as plain cut paths; the text is no longer editable.
    #[serde(rename = "text.to-outlines")]
    TextToOutlines { ids: Vec<u64> },
    /// Split a text object into one text object per line or per letter, in place.
    #[serde(rename = "text.ungroup")]
    TextUngroup { id: u64, to: text::UngroupTo },
    /// Query: font families (built-in single-line, installed, loaded files). Not undoable.
    #[serde(rename = "text.fonts")]
    TextFonts {
        #[serde(default)]
        query: String,
    },
    /// Initials centred in one of the built-in frames (text and frame shapes).
    #[serde(rename = "text.monogram")]
    TextMonogram(text::TextMonogram),
    /// Mail merge (`text/mail_merge.rs`; params and the placeholder rule in `docs/mcp.md` ›
    /// Mail merge). The document is the template: each data row of `csv` gives one copy with
    /// the `{column}` placeholders of its live text filled, laid out in a grid of `columns`
    /// copies per row, `gap_mm` apart. One undo step.
    #[serde(rename = "text.mail-merge")]
    TextMailMerge(text::mail_merge::MailMerge),
    /// Document and canvas commands (groups, arrange, layers, pages, guides, snapping,
    /// measuring, selection, clipboard, repeat transforms, metadata): see `document.rs`.
    /// Untagged, so they keep the same `{"command", "params"}` shape as the rest.
    #[serde(untagged)]
    Document(document::DocumentCommand),
    /// Cut-production commands and queries (`production.rs`, `docs/mcp.md` › Production); they
    /// use the same `command`/`params` envelope.
    #[serde(untagged)]
    Production(ProductionCommand),
    /// USB discovery and explicit validated hardware submission.
    #[serde(untagged)]
    Hardware(HardwareCommand),
}

/// VectorCraft Pathfinder operations supported for StencilCraft's filled cut paths.
fn default_true() -> bool {
    true
}

fn default_voxel_mm() -> f64 {
    1.0
}

fn cut_style() -> CutStyle {
    CutStyle::Cut
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BooleanOperation {
    Union,
    Difference,
    Intersect,
    Xor,
    Divide,
    Trim,
    Merge,
    Crop,
    Outline,
    MinusBack,
    /// Subtract every other shape from the bottom-most one.
    SubtractAll,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Alignment {
    Left,
    HorizontalCenter,
    Right,
    Top,
    VerticalCenter,
    Bottom,
    /// Align both axes in one operation.
    Center,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DistributionAnchor {
    Left,
    HorizontalCenter,
    Right,
    Top,
    VerticalCenter,
    Bottom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DistributionAxis {
    Horizontal,
    Vertical,
}

/// Where a replicated copy goes, relative to the selection. Documents are y-up, so
/// `above` is towards larger y.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Side {
    Left,
    Right,
    Above,
    Below,
}

fn default_miter_limit() -> f64 {
    stencilcraft_kerf::DEFAULT_MITER_LIMIT
}

fn default_trim_mark_length_mm() -> f64 {
    6.0
}

fn default_trim_mark_offset_mm() -> f64 {
    2.0
}

/// Largest `count` a replicate command accepts, and most shapes one may add.
const MAX_REPLICATE_COUNT: u32 = 1000;
const MAX_REPLICATED_SHAPES: usize = 10_000;

/// The result of a command: what changed.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub enum Effect {
    ShapeAdded {
        id: u64,
    },
    ShapesAdded {
        ids: Vec<u64>,
    },
    ShapeRemoved {
        id: u64,
    },
    ShapesRemoved {
        ids: Vec<u64>,
    },
    ObjectsRemoved {
        shape_ids: Vec<u64>,
        image_ids: Vec<u64>,
    },
    ShapeTransformed {
        id: u64,
    },
    ShapesStyled {
        ids: Vec<u64>,
    },
    HistoryChanged,
    LayerAdded,
    LayerVisibilityChanged {
        index: usize,
        visible: bool,
    },
    LayerRemoved {
        index: usize,
    },
    /// A layer's membership changed (additive add or removal of member ids).
    LayerMembersChanged {
        layer: usize,
        ids: Vec<u64>,
    },
    /// A layer's operation was set or cleared.
    LayerOperationChanged {
        index: usize,
    },
    KerfSet {
        width_mm: f64,
    },
    BoardChanged {
        width_mm: f64,
        height_mm: f64,
    },
    DocumentReset,
    ImageAdded {
        id: u64,
    },
    ImageRemoved {
        id: u64,
    },
    ImageChanged {
        id: u64,
    },
    /// Shapes whose paths or flags changed in place.
    ShapesEdited {
        ids: Vec<u64>,
    },
    /// Shapes were nested; `algorithm` is the packer that actually placed them (voxel can
    /// fall back to bounding boxes).
    ShapesNested {
        ids: Vec<u64>,
        algorithm: NestAlgorithm,
    },
    /// A query's matching shape ids, in document order.
    Selection {
        ids: Vec<u64>,
    },
    NodeCount(NodeCount),
    /// `text.fonts`: the font families to choose from.
    Fonts {
        families: Vec<text::FontFamily>,
    },
    /// `text.mail-merge`: the copies made, and what did not match.
    MailMerged(text::mail_merge::MailMergeReport),
    Document(document::DocumentEffect),
    /// A production query's result: machines, mat layout, cut job or print sheets.
    Production(ProductionEffect),
    Hardware(serde_json::Value),
}

/// Undo/redo snapshots StencilCraft's production document; VectorCraft still owns the reusable
/// editing operations and its own copy-on-write history for each adapted operation.
#[derive(Debug)]
struct History {
    undo: Vec<HistoryEntry>,
    redo: Vec<HistoryEntry>,
    limit: usize,
    /// Changes on every edit, undo and redo. A caller that captured it can tell that
    /// history moved on, e.g. that an undone shape id may now be reused.
    revision: u64,
}

#[derive(Debug, Clone)]
struct MappingSnapshot {
    /// Restore the namespace of the shape and layer IDs on undo, redo or rollback.
    instance_id: u64,
    shape_nodes: BTreeMap<u64, u64>,
    node_shapes: BTreeMap<u64, u64>,
    node_layers: BTreeMap<u64, usize>,
    layer_nodes: Vec<NodeId>,
}

#[derive(Debug, Clone)]
struct HistoryEntry {
    snapshot: Document,
    mappings: MappingSnapshot,
    vectorcraft: bool,
    rebuild_session: bool,
    /// The command that made this step (its JSON name, e.g. `shape.add-rect`).
    label: String,
}

impl History {
    fn new(limit: usize) -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            limit,
            revision: 0,
        }
    }

    fn push_snapshot(&mut self, entry: HistoryEntry) {
        self.undo.push(entry);
        if self.undo.len() > self.limit {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.revision = self.revision.wrapping_add(1);
    }

    fn peek_undo(&self) -> Option<&HistoryEntry> {
        self.undo.last()
    }

    fn peek_redo(&self) -> Option<&HistoryEntry> {
        self.redo.last()
    }

    fn undo(&mut self, current: HistoryEntry) -> Option<HistoryEntry> {
        let previous = self.undo.pop()?;
        self.redo.push(HistoryEntry {
            vectorcraft: previous.vectorcraft,
            rebuild_session: previous.rebuild_session,
            label: previous.label.clone(),
            ..current
        });
        self.revision = self.revision.wrapping_add(1);
        Some(previous)
    }

    fn redo(&mut self, current: HistoryEntry) -> Option<HistoryEntry> {
        let next = self.redo.pop()?;
        self.undo.push(HistoryEntry {
            vectorcraft: next.vectorcraft,
            rebuild_session: next.rebuild_session,
            label: next.label.clone(),
            ..current
        });
        self.revision = self.revision.wrapping_add(1);
        Some(next)
    }

    fn rebase_to_snapshots(&mut self) {
        for entry in self.undo.iter_mut().chain(&mut self.redo) {
            entry.vectorcraft = false;
            entry.rebuild_session = true;
        }
    }
}

/// The colours a drawn shape starts with: `#rrggbb`, or `None` for none (outline only).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NewShapeStyle {
    pub fill_color: Option<String>,
    pub line_color: Option<String>,
}

/// VectorCraft supplies the actual editing session and reusable geometry commands. StencilCraft
/// keeps its production document as the stable public model and adapts operations at this boundary.
pub struct Engine {
    /// Identifies the current document, including when a command replaces it in this engine.
    instance_id: u64,
    pub doc: Document,
    history: History,
    /// The fill and line colours drawn shapes start with (Silhouette's Preferences › Defaults ›
    /// Default Fill Style). Applied in the same undo step as the shape.
    pub new_shape_style: NewShapeStyle,
    /// While set, every successful undoable command is recorded here as JSON (an action
    /// being recorded for replay).
    pub recorder: Option<Vec<serde_json::Value>>,
    session: VectorCraftSession,
    shape_nodes: BTreeMap<u64, u64>,
    node_shapes: BTreeMap<u64, u64>,
    node_layers: BTreeMap<u64, usize>,
    layer_nodes: Vec<NodeId>,
    document_state: document::EditorState,
}

impl Default for Engine {
    fn default() -> Self {
        Self::new(Document::default())
    }
}

/// The next [`Engine::instance_id`].
static NEXT_ENGINE_INSTANCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

impl Engine {
    /// Stable across edits to the same document. Replacing the document allocates a new
    /// identity, and undo or redo restores the identity of the document it brings back.
    pub fn instance_id(&self) -> u64 {
        self.instance_id
    }

    /// A counter that changes whenever the document history changes: an edit, an undo or
    /// a redo. A caller that captured it can tell that history moved on, e.g. that an
    /// undone shape id may now be reused.
    pub fn revision(&self) -> u64 {
        self.history.revision
    }

    fn replace_document(&mut self, doc: Document) {
        self.instance_id = NEXT_ENGINE_INSTANCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.doc = doc;
    }

    pub fn new(doc: Document) -> Self {
        let mut engine = Self {
            instance_id: NEXT_ENGINE_INSTANCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            doc,
            history: History::new(100),
            new_shape_style: NewShapeStyle::default(),
            recorder: None,
            session: VectorCraftSession::new(),
            shape_nodes: BTreeMap::new(),
            node_shapes: BTreeMap::new(),
            node_layers: BTreeMap::new(),
            layer_nodes: Vec::new(),
            document_state: document::EditorState::default(),
        };
        engine.sync_session_from_doc();
        engine
    }

    /// Runs a StencilCraft command through the VectorCraft session where its document semantics
    /// fit. StencilCraft-specific metadata stays in `doc`, while VectorCraft owns IDs for its
    /// richer transient tree and records all editable-tree operations in its undo journal.
    pub fn run(&mut self, command: Command) -> Result<Effect, EngineError> {
        match command {
            Command::Undo => {
                self.undo();
                return Ok(Effect::HistoryChanged);
            }
            Command::Redo => {
                self.redo();
                return Ok(Effect::HistoryChanged);
            }
            Command::QueryNodeCount { .. }
            | Command::SelectSameFill { .. }
            | Command::SelectSameStroke { .. }
            | Command::SelectInverse { .. } => return self.query(&command),
            Command::Hardware(ref c) => return hardware::run(&self.doc, c),
            Command::TextFonts { .. } => return text::run(self, command),
            Command::Document(command) => return document::run(self, command),
            Command::Production(ref c) if c.is_query() => return production::query(&self.doc, c),
            _ => {}
        }
        if let Some(id) = edit_targets(&command)
            .into_iter()
            .find(|id| self.doc.shape_locked(*id))
        {
            return Err(EngineError::Invalid(format!(
                "shape {id} is locked; unlock it first"
            )));
        }

        let label = command_label(&command);
        let recorded = self
            .recorder
            .is_some()
            .then(|| serde_json::to_value(&command).ok())
            .flatten();
        let rebuild_session = matches!(
            command,
            Command::DocumentNew { .. }
                | Command::DocumentSetBoard { .. }
                | Command::ShapeSetPath { .. }
                // A result with holes is one shape here, but a compound path in the session.
                | Command::ShapeBoolean { .. }
                | Command::ShapePathfinder { .. }
                | Command::ShapeImportArtwork { .. }
                | Command::ShapesDuplicate { .. }
                | Command::ShapesReplicateSide { .. }
                | Command::ShapesReplicateArray { .. }
                | Command::ShapesReplicateFill { .. }
                | Command::ShapesMirrorCopy { .. }
                | Command::ShapesRotateCopies { .. }
                | Command::GenerateObjectOnPath(_)
                | Command::GenerateReplicate(_)
                | Command::ShapesSetStyle { .. }
                | Command::LayerSetVisible { .. }
                | Command::LayerRemove { .. }
                | Command::ImagePlace { .. }
                | Command::ImageRemove { .. }
                | Command::ObjectsRemove { .. }
                | Command::ImageFitBoard { .. }
                | Command::ImageSetBounds { .. }
                | Command::ImageTrace { .. }
                | Command::ImageTraceColours { .. }
                | Command::ImageRemoveBackground { .. }
                | Command::ImageEraseColour { .. }
                | Command::ImageEraseBrush { .. }
                | Command::ImageReduceColours { .. }
                | Command::ImageDespeckle { .. }
                | Command::ImageSmooth { .. }
                | Command::ImageAdjust { .. }
                | Command::ImageRectify { .. }
                | Command::PathBreak { .. }
                | Command::PathJoin { .. }
                | Command::PathAverageAndJoin { .. }
                | Command::PathCleanUp { .. }
                | Command::PathSplitIntoGrid { .. }
                | Command::ShapesCreateTrimMarks { .. }
                | Command::PathClose { .. }
                | Command::PathAverageNodes { .. }
                | Command::PathMergeNodes { .. }
                | Command::PathDeleteNodes { .. }
                | Command::PathSetNodeType { .. }
                | Command::PathSetSegment { .. }
                | Command::PathSimplify { .. }
                | Command::PathReverse { .. }
                | Command::PathAddAnchorPoints { .. }
                | Command::PathOutlineStroke { .. }
                | Command::ShapesMakeCompound { .. }
                | Command::ShapesReleaseCompound { .. }
                | Command::ShapesDetachLines { .. }
                | Command::ShapesNest { .. }
                | Command::ShapesKnife { .. }
                | Command::ShapesErase { .. }
                | Command::ShapesBridge { .. }
                | Command::ShapesSetLocked { .. }
                | Command::ShapesSetHidden { .. }
                | Command::TextAdd(_)
                | Command::TextEdit(_)
                | Command::TextChangeCase { .. }
                | Command::TextReplaceAll(_)
                | Command::TextSmartPunctuation(_)
                | Command::TextToOutlines { .. }
                | Command::TextUngroup { .. }
                | Command::TextMonogram(_)
                | Command::TextMailMerge(_)
                | Command::Production(_)
        );
        let drawn = matches!(
            command,
            Command::ShapeAddRect { .. }
                | Command::ShapeAddEllipse { .. }
                | Command::ShapeAddRoundedRect { .. }
                | Command::ShapeAddPolygon { .. }
                | Command::ShapeAddStar { .. }
                | Command::ShapeAddPath { .. }
        );
        let before = self.capture_history_entry(false, false);
        let document_before = self.session.active().map(|state| Arc::clone(&state.doc));
        if !rebuild_session {
            self.session
                .execute(
                    "edit.undoGroup.begin",
                    &json!({"label": "StencilCraft command"}),
                )
                .map_err(|error| {
                    EngineError::Internal(format!("VectorCraft undo group: {error}"))
                })?;
        }
        match self.execute(command) {
            Ok(effect) => {
                if drawn && let Effect::ShapeAdded { id } = effect {
                    let style = self.new_shape_style.clone();
                    if let Some(shape) = self.doc.get_shape_mut(id) {
                        if style.fill_color.is_some() {
                            shape.production.fill_color = style.fill_color;
                        }
                        if style.line_color.is_some() {
                            shape.production.line_color = style.line_color;
                        }
                    }
                }
                if !rebuild_session {
                    self.session
                        .execute("edit.undoGroup.end", &json!({}))
                        .map_err(|error| {
                            EngineError::Internal(format!("VectorCraft undo group: {error}"))
                        })?;
                }
                if rebuild_session {
                    // These commands edit the document directly. A shape they used up must not stay
                    // in a layer or an operation: `validate` rejects that, so every export would
                    // fail. Groups keep it, because Uncombine and Unflatten bring it back.
                    self.doc.prune_members();
                    self.sync_session_from_doc();
                    self.history.rebase_to_snapshots();
                }
                let vectorcraft = !rebuild_session
                    && document_before.as_ref().is_some_and(|before| {
                        self.session
                            .active()
                            .is_some_and(|state| !Arc::ptr_eq(before, &state.doc))
                    });
                self.history.push_snapshot(HistoryEntry {
                    vectorcraft,
                    rebuild_session,
                    label,
                    ..before
                });
                if let (Some(recorder), Some(value)) = (self.recorder.as_mut(), recorded) {
                    recorder.push(value);
                }
                Ok(effect)
            }
            Err(error) => {
                if !rebuild_session {
                    let canceled = self
                        .session
                        .execute("edit.undoGroup.end", &json!({"cancel": true}))
                        .is_ok();
                    if !canceled {
                        self.doc = before.snapshot.clone();
                        self.restore_mappings(before.mappings);
                        self.sync_session_from_doc();
                        self.history.rebase_to_snapshots();
                        return Err(EngineError::Internal(format!(
                            "{error}; VectorCraft could not cancel the failed command"
                        )));
                    }
                }
                self.doc = before.snapshot;
                self.restore_mappings(before.mappings);
                if rebuild_session {
                    self.sync_session_from_doc();
                    self.history.rebase_to_snapshots();
                }
                Err(error)
            }
        }
    }

    /// Runs a command without touching history (internal use: history is pushed
    /// before the workspace copy is mutated).
    fn execute(&mut self, command: Command) -> Result<Effect, EngineError> {
        match command {
            Command::ShapeAddRect {
                x,
                y,
                width,
                height,
            } => {
                if !(width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0) {
                    return Err(EngineError::Invalid(format!(
                        "shape.add-rect: {width}×{height} is not a positive finite size"
                    )));
                }
                if !(x.is_finite() && y.is_finite()) {
                    return Err(EngineError::Invalid(
                        "shape.add-rect: position must be finite".to_string(),
                    ));
                }
                let path = rect_path(x, y, width, height);
                let ids = self.vector_add_paths(vec![(path, CutStyle::Cut)], "shape.add-rect")?;
                Ok(Effect::ShapeAdded { id: ids[0] })
            }
            Command::ShapeAddEllipse {
                x,
                y,
                width,
                height,
            } => {
                validate_shape_bounds(x, y, width, height, "shape.add-ellipse")?;
                let params = json!({"x": x * POINTS_PER_MM, "y": y * POINTS_PER_MM, "width": width * POINTS_PER_MM, "height": height * POINTS_PER_MM});
                self.vector_add_primitive(
                    "shape.ellipse",
                    &params,
                    CutStyle::Cut,
                    "shape.add-ellipse",
                )
            }
            Command::ShapeAddRoundedRect {
                x,
                y,
                width,
                height,
                radius,
            } => {
                validate_shape_bounds(x, y, width, height, "shape.add-rounded-rect")?;
                if !(radius.is_finite() && radius >= 0.0) {
                    return Err(EngineError::Invalid(
                        "shape.add-rounded-rect: radius must be non-negative and finite"
                            .to_string(),
                    ));
                }
                let params = json!({"x": x * POINTS_PER_MM, "y": y * POINTS_PER_MM, "width": width * POINTS_PER_MM, "height": height * POINTS_PER_MM, "radius": radius * POINTS_PER_MM});
                self.vector_add_primitive(
                    "shape.rectangle",
                    &params,
                    CutStyle::Cut,
                    "shape.add-rounded-rect",
                )
            }
            Command::ShapeAddPolygon {
                cx,
                cy,
                radius,
                sides,
                rotation,
            } => {
                validate_radial_primitive(cx, cy, radius, rotation, sides, 3, "shape.add-polygon")?;
                let params = json!({"cx": cx * POINTS_PER_MM, "cy": cy * POINTS_PER_MM, "radius": radius * POINTS_PER_MM, "sides": sides, "rotation": rotation});
                self.vector_add_primitive(
                    "shape.polygon",
                    &params,
                    CutStyle::Cut,
                    "shape.add-polygon",
                )
            }
            Command::ShapeAddStar {
                cx,
                cy,
                radius,
                inner_radius,
                points,
                rotation,
            } => {
                validate_radial_primitive(cx, cy, radius, rotation, points, 2, "shape.add-star")?;
                if !(inner_radius.is_finite() && inner_radius >= 0.0 && inner_radius <= radius) {
                    return Err(EngineError::Invalid("shape.add-star: inner radius must be finite and between zero and the outer radius".to_string()));
                }
                let outer = radius * POINTS_PER_MM;
                let inner = inner_radius * POINTS_PER_MM;
                let params = json!({"cx": cx * POINTS_PER_MM, "cy": cy * POINTS_PER_MM, "radius1": outer, "radius2": inner, "points": points, "rotation": rotation});
                self.vector_add_primitive("shape.star", &params, CutStyle::Cut, "shape.add-star")
            }
            Command::Undo => {
                self.undo();
                Ok(Effect::HistoryChanged)
            }
            Command::Redo => {
                self.redo();
                Ok(Effect::HistoryChanged)
            }
            Command::Hardware(c) => hardware::run(&self.doc, &c),
            Command::Production(c) => production::execute(&mut self.doc, c),
            Command::ShapeRemove { id } => self.remove_shapes(&[id], "shape.remove"),
            Command::ShapesRemove { ids } => self.remove_shapes(&ids, "shapes.remove"),
            Command::ObjectsRemove {
                shape_ids,
                image_ids,
            } => {
                let unique = |ids: &[u64]| {
                    std::collections::BTreeSet::from_iter(ids.iter().copied()).len() == ids.len()
                };
                if (shape_ids.is_empty() && image_ids.is_empty())
                    || !unique(&shape_ids)
                    || !unique(&image_ids)
                {
                    return Err(EngineError::Invalid(
                        "objects.remove: expected unique shape and image ids, at least one"
                            .to_string(),
                    ));
                }
                // Check every image first, so a bad id leaves the shapes alone too.
                for id in &image_ids {
                    if self.doc.get_image(*id).is_none() {
                        return Err(no_image("objects.remove", *id));
                    }
                }
                if !shape_ids.is_empty() {
                    self.remove_shapes(&shape_ids, "objects.remove")?;
                }
                self.doc
                    .images
                    .retain(|image| !image_ids.contains(&image.id));
                for operation in &mut self.doc.operations {
                    operation
                        .members
                        .retain(|member| !image_ids.contains(member));
                }
                Ok(Effect::ObjectsRemoved {
                    shape_ids,
                    image_ids,
                })
            }
            Command::ShapesAffine { ids, matrix } => {
                const NAME: &str = "shapes.affine";
                let [a, b, c, d, _, _] = matrix;
                let det = a * d - b * c;
                if !matrix.iter().all(|v| v.abs() <= 1e6) || !det.is_finite() || det.abs() <= 1e-9 {
                    return Err(EngineError::Invalid(format!(
                        "{NAME}: the matrix must be finite, at most 1e6 in each entry and not flatten shapes"
                    )));
                }
                if ids.is_empty() {
                    return Err(EngineError::Invalid(format!("{NAME}: no shapes given")));
                }
                self.vector_transform(&ids, kurbo::Affine::new(matrix), NAME)
            }
            Command::ShapesDuplicate { ids, dx_mm, dy_mm } => {
                self.duplicate_shapes(&ids, dx_mm, dy_mm)
            }
            Command::ShapeMove { id, dx_mm, dy_mm } => {
                if !(dx_mm.is_finite() && dy_mm.is_finite()) {
                    return Err(EngineError::Invalid(
                        "shape.move: offsets must be finite millimetres".to_string(),
                    ));
                }
                let transform = kurbo::Affine::translate((dx_mm, dy_mm));
                self.vector_transform(&[id], transform, "shape.move")
            }
            Command::ShapeRotate { id, degrees } => {
                if !degrees.is_finite() {
                    return Err(EngineError::Invalid(
                        "shape.rotate: degrees must be finite".to_string(),
                    ));
                }
                let bounds = self.shape_bounds(id, "shape.rotate")?;
                let center = bounds.center();
                let angle = degrees.to_radians();
                let transform = kurbo::Affine::translate((center.x, center.y))
                    * kurbo::Affine::rotate(angle)
                    * kurbo::Affine::translate((-center.x, -center.y));
                self.vector_transform(&[id], transform, "shape.rotate")
            }
            Command::ShapeScale {
                id,
                scale_x,
                scale_y,
            } => {
                if !(scale_x.is_finite() && scale_y.is_finite() && scale_x > 0.0 && scale_y > 0.0) {
                    return Err(EngineError::Invalid(
                        "shape.scale: scale factors must be positive and finite".to_string(),
                    ));
                }
                let bounds = self.shape_bounds(id, "shape.scale")?;
                let center = bounds.center();
                let transform = kurbo::Affine::translate((center.x, center.y))
                    * kurbo::Affine::scale_non_uniform(scale_x, scale_y)
                    * kurbo::Affine::translate((-center.x, -center.y));
                self.vector_transform(&[id], transform, "shape.scale")
            }
            Command::ShapeSetBounds {
                id,
                x,
                y,
                width,
                height,
            } => {
                if !(x.is_finite()
                    && y.is_finite()
                    && width.is_finite()
                    && height.is_finite()
                    && width > 0.0
                    && height > 0.0
                    && (x + width).is_finite()
                    && (y + height).is_finite())
                {
                    return Err(EngineError::Invalid(
                        "shape.set-bounds: position must be finite and size positive and finite"
                            .to_string(),
                    ));
                }
                let bounds = self.shape_bounds(id, "shape.set-bounds")?;
                if bounds.width() <= 0.0 || bounds.height() <= 0.0 {
                    return Err(EngineError::Invalid(
                        "shape.set-bounds: cannot resize geometry with a zero-size bound"
                            .to_string(),
                    ));
                }
                let transform = kurbo::Affine::translate((x, y))
                    * kurbo::Affine::scale_non_uniform(
                        width / bounds.width(),
                        height / bounds.height(),
                    )
                    * kurbo::Affine::translate((-bounds.x0, -bounds.y0));
                self.vector_transform(&[id], transform, "shape.set-bounds")
            }
            Command::ShapeAddPath { path, style } => {
                if path.elements().is_empty() || !path.elements().iter().all(path_element_is_finite)
                {
                    return Err(EngineError::Invalid(
                        "shape.add-path: path must contain finite geometry".to_string(),
                    ));
                }
                let ids = self.vector_add_paths(vec![(path, style)], "shape.add-path")?;
                Ok(Effect::ShapeAdded { id: ids[0] })
            }
            Command::ShapeSetPath { id, path } => {
                if path.elements().is_empty() || !path.elements().iter().all(path_element_is_finite)
                {
                    return Err(EngineError::Invalid(
                        "shape.set-path: path must contain finite geometry".to_string(),
                    ));
                }
                let Some(shape) = self.doc.get_shape_mut(id) else {
                    return Err(EngineError::Invalid(format!(
                        "shape.set-path: no shape has id {id}"
                    )));
                };
                shape.path = path;
                Ok(Effect::ShapeTransformed { id })
            }
            Command::ShapesSetStyle { ids, style } => {
                if ids.is_empty()
                    || std::collections::BTreeSet::from_iter(ids.iter().copied()).len() != ids.len()
                {
                    return Err(EngineError::Invalid(
                        "shapes.set-style: expected one or more unique shape ids".to_string(),
                    ));
                }
                for id in &ids {
                    if self.doc.get_shape(*id).is_none() {
                        return Err(EngineError::Invalid(format!(
                            "shapes.set-style: no shape has id {id}"
                        )));
                    }
                }
                // Legacy CutStyle input mapped to the owning layer's operation (D-16):
                // the shapes leave every operation layer and join the target one.
                let operation = document::op_of_style(style).ok_or_else(|| {
                    EngineError::Invalid("shapes.set-style: unknown style".to_string())
                })?;
                for op in self.doc.operations.iter_mut() {
                    op.members.retain(|m| !ids.contains(m));
                }
                let target =
                    document::ensure_operation(&mut self.doc, operation, Default::default());
                document::op_add_members(&mut self.doc, target, &ids);
                // Old set-style semantics moved the shape's layer membership too.
                let layer = self
                    .doc
                    .layers
                    .iter()
                    .rposition(|l| l.takes_new_shapes())
                    .unwrap_or(0);
                for l in &mut self.doc.layers {
                    l.members.retain(|m| !ids.contains(m));
                }
                document::add_members(&mut self.doc, layer, &ids);
                Ok(Effect::ShapesStyled { ids })
            }
            Command::ShapeAddPaths { shapes } => {
                if shapes.is_empty()
                    || shapes.iter().any(|(path, _)| {
                        path.elements().is_empty()
                            || !path.elements().iter().all(path_element_is_finite)
                    })
                {
                    return Err(EngineError::Invalid(
                        "shape.add-paths: expected non-empty paths with finite geometry"
                            .to_string(),
                    ));
                }
                let ids = self.vector_add_paths(shapes, "shape.add-paths")?;
                Ok(Effect::ShapesAdded { ids })
            }
            Command::ShapeImportArtwork { source } => self.import_artwork(*source),
            Command::ShapeBoolean { a, b, operation } => {
                if !matches!(
                    operation,
                    BooleanOperation::Union
                        | BooleanOperation::Difference
                        | BooleanOperation::Intersect
                        | BooleanOperation::Xor
                ) {
                    return Err(EngineError::Invalid(
                        "shape.boolean: operation must be union, difference, intersect, or xor"
                            .to_string(),
                    ));
                }
                if a == b {
                    return Err(EngineError::Invalid(
                        "shape.boolean: select two different shapes".to_string(),
                    ));
                }
                self.apply_pathfinder(&[a, b], operation, "shape.boolean")
            }
            Command::ShapePathfinder { ids, operation } => {
                let requested: std::collections::BTreeSet<u64> = ids.iter().copied().collect();
                if requested.len() != ids.len() {
                    return Err(EngineError::Invalid(
                        "shape.pathfinder: shape ids must be unique".to_string(),
                    ));
                }
                let ordered_ids = document::back_to_front(&self.doc, requested);
                if ordered_ids.len() != ids.len() {
                    let missing = ids
                        .iter()
                        .find(|id| self.doc.get_shape(**id).is_none())
                        .copied()
                        .unwrap_or_default();
                    return Err(EngineError::Invalid(format!(
                        "shape.pathfinder: no shape has id {missing}"
                    )));
                }
                self.apply_pathfinder(&ordered_ids, operation, "shape.pathfinder")
            }
            Command::ShapesTransform {
                ids,
                dx_mm,
                dy_mm,
                scale_x,
                scale_y,
                degrees,
            } => {
                if ids.is_empty()
                    || std::collections::BTreeSet::from_iter(ids.iter().copied()).len() != ids.len()
                    || !dx_mm.is_finite()
                    || !dy_mm.is_finite()
                    || !scale_x.is_finite()
                    || !scale_y.is_finite()
                    || scale_x <= 0.0
                    || scale_y <= 0.0
                    || !degrees.is_finite()
                {
                    return Err(EngineError::Invalid("shapes.transform: parameters must be finite, with positive scales and at least one id".to_string()));
                }
                let bounds = ids
                    .iter()
                    .try_fold(None, |acc, id| {
                        let bounds = self.shape_bounds(*id, "shapes.transform")?;
                        Ok::<_, EngineError>(Some(
                            acc.map_or(bounds, |previous: kurbo::Rect| previous.union(bounds)),
                        ))
                    })?
                    .ok_or_else(|| {
                        EngineError::Invalid("shapes.transform: no shapes selected".to_string())
                    })?;
                let center = bounds.center();
                let transform = kurbo::Affine::translate((center.x + dx_mm, center.y + dy_mm))
                    * kurbo::Affine::rotate(degrees.to_radians())
                    * kurbo::Affine::scale_non_uniform(scale_x, scale_y)
                    * kurbo::Affine::translate((-center.x, -center.y));
                self.vector_transform(&ids, transform, "shapes.transform")
            }
            Command::ShapesAlign {
                ids,
                alignment,
                to_board,
            } => {
                if ids.len() < 2
                    || std::collections::BTreeSet::from_iter(ids.iter().copied()).len() != ids.len()
                {
                    return Err(EngineError::Invalid(
                        "shapes.align: select at least two unique shapes".to_string(),
                    ));
                }
                self.vector_align(&ids, alignment, to_board)
            }
            Command::ShapesDistribute { ids, axis } => {
                if ids.len() < 3
                    || std::collections::BTreeSet::from_iter(ids.iter().copied()).len() != ids.len()
                {
                    return Err(EngineError::Invalid(
                        "shapes.distribute: select at least three unique shapes".to_string(),
                    ));
                }
                self.vector_distribute(&ids, axis)
            }
            Command::ShapesDistributeAnchors { ids, anchor } => {
                if ids.len() < 3 || BTreeSet::from_iter(ids.iter().copied()).len() != ids.len() {
                    return Err(EngineError::Invalid(
                        "shapes.distribute-anchors: select at least three unique shapes"
                            .to_string(),
                    ));
                }
                self.vector_distribute_anchors(&ids, anchor)
            }
            Command::ShapesReplicateSide { ids, side, gap_mm } => {
                const C: &str = "shapes.replicate-side";
                let (source_ids, bounds) = self.replication_source(&ids, gap_mm, C)?;
                let step = side_step(bounds, side, gap_mm);
                self.add_shape_replicas(
                    &source_ids,
                    &[kurbo::Affine::translate(step)],
                    MAX_REPLICATED_SHAPES,
                    C,
                )
            }
            Command::ShapesReplicateArray {
                ids,
                axis,
                count,
                gap_mm,
            } => {
                const C: &str = "shapes.replicate-array";
                let (source_ids, bounds) = self.replication_source(&ids, gap_mm, C)?;
                validate_count(count, C)?;
                let side = match axis {
                    DistributionAxis::Horizontal => Side::Right,
                    DistributionAxis::Vertical => Side::Above,
                };
                let step = side_step(bounds, side, gap_mm);
                let transforms = (1..count)
                    .map(|k| kurbo::Affine::translate(step * f64::from(k)))
                    .collect::<Vec<_>>();
                self.add_shape_replicas(&source_ids, &transforms, MAX_REPLICATED_SHAPES, C)
            }
            Command::ShapesReplicateFill { ids, gap_mm } => {
                const C: &str = "shapes.replicate-fill";
                let (source_ids, bounds) = self.replication_source(&ids, gap_mm, C)?;
                let transforms =
                    fill_offsets(bounds, gap_mm, &self.doc.board, source_ids.len(), C)?;
                self.add_shape_replicas(&source_ids, &transforms, MAX_REPLICATED_SHAPES, C)
            }
            Command::ShapesMirrorCopy { ids, side, gap_mm } => {
                const C: &str = "shapes.mirror-copy";
                let (source_ids, bounds) = self.replication_source(&ids, gap_mm, C)?;
                let center = bounds.center().to_vec2();
                let flip = match side {
                    Side::Left | Side::Right => kurbo::Affine::FLIP_X,
                    Side::Above | Side::Below => kurbo::Affine::FLIP_Y,
                };
                let mirror = kurbo::Affine::translate(center + side_step(bounds, side, gap_mm))
                    * flip
                    * kurbo::Affine::translate(-center);
                self.add_shape_replicas(&source_ids, &[mirror], MAX_REPLICATED_SHAPES, C)
            }
            Command::ShapesRotateCopies {
                ids,
                count,
                half_turn,
            } => {
                const C: &str = "shapes.rotate-copies";
                let (source_ids, bounds) = self.replication_source(&ids, 0.0, C)?;
                validate_count(count, C)?;
                let center = bounds.center().to_vec2();
                let transforms = (1..count)
                    .map(|k| {
                        let turn = if half_turn {
                            std::f64::consts::PI
                        } else {
                            std::f64::consts::TAU
                        };
                        let angle = turn * f64::from(k) / f64::from(count);
                        kurbo::Affine::translate(center)
                            * kurbo::Affine::rotate(angle)
                            * kurbo::Affine::translate(-center)
                    })
                    .collect::<Vec<_>>();
                self.add_shape_replicas(&source_ids, &transforms, MAX_REPLICATED_SHAPES, C)
            }
            Command::ShapesOffset {
                ids,
                distance_mm,
                join,
                miter_limit,
                weld,
            } => {
                const C: &str = "shapes.offset";
                let shapes = self.selected_shapes(&ids, C)?;
                let options = stencilcraft_kerf::OffsetOptions { join, miter_limit };
                let outlines = shapes
                    .into_iter()
                    .map(|(path, style)| {
                        stencilcraft_kerf::offset_path(&path, distance_mm, &options)
                            .map(|path| (path, style))
                            .map_err(|error| EngineError::Invalid(format!("{C}: {error}")))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let outlines = if weld {
                    weld_by_style(outlines)
                        .map_err(|e| EngineError::Invalid(format!("{C}: {e}")))?
                } else {
                    outlines
                };
                self.add_replicas(&outlines, &[kurbo::Affine::IDENTITY], C)
            }
            Command::LayerAdd { name, operation } => {
                if name.trim().is_empty() {
                    return Err(EngineError::Invalid(
                        "layer.add: name cannot be empty".to_string(),
                    ));
                }
                self.add_vector_layer(&name, operation, "layer.add")?;
                Ok(Effect::LayerAdded)
            }
            Command::LayerSetVisible { index, visible } => {
                let Some(layer) = self.doc.layers.get_mut(index) else {
                    return Err(EngineError::Invalid(format!(
                        "layer.set-visible: no layer at index {index}"
                    )));
                };
                layer.visible = visible;
                Ok(Effect::LayerVisibilityChanged { index, visible })
            }
            Command::LayerRemove { index } => {
                if index >= self.doc.layers.len() {
                    return Err(EngineError::Invalid(format!(
                        "layer.remove: no layer at index {index}"
                    )));
                }
                if self.doc.layers.len() <= 1 {
                    return Err(EngineError::Invalid(
                        "layer.remove: document must keep at least one layer".to_string(),
                    ));
                }
                self.doc.layers.remove(index);
                Ok(Effect::LayerRemoved { index })
            }
            Command::KerfSet { width_mm } => {
                if !(width_mm.is_finite() && width_mm >= 0.0) {
                    return Err(EngineError::Invalid(format!(
                        "kerf.set: {width_mm} mm is not a non-negative finite width"
                    )));
                }
                self.doc.kerf.width_mm = width_mm;
                self.doc.kerf.apply_to_exports = width_mm > 0.0;
                Ok(Effect::KerfSet { width_mm })
            }
            Command::DocumentSetBoard {
                width_mm,
                height_mm,
            } => {
                if !(width_mm.is_finite()
                    && height_mm.is_finite()
                    && width_mm > 0.0
                    && height_mm > 0.0)
                {
                    return Err(EngineError::Invalid(format!(
                        "document.set-board: {width_mm}×{height_mm} is not a positive finite board"
                    )));
                }
                self.doc.board.width_mm = width_mm;
                self.doc.board.height_mm = height_mm;
                Ok(Effect::BoardChanged {
                    width_mm,
                    height_mm,
                })
            }
            Command::DocumentNew {
                width_mm,
                height_mm,
            } => {
                if !(width_mm.is_finite()
                    && height_mm.is_finite()
                    && width_mm > 0.0
                    && height_mm > 0.0)
                {
                    return Err(EngineError::Invalid(format!(
                        "document.new: {width_mm}×{height_mm} is not a positive finite board"
                    )));
                }
                self.replace_document(Document {
                    board: stencilcraft_doc::Board {
                        width_mm,
                        height_mm,
                    },
                    kerf: self.doc.kerf.clone(),
                    layers: vec![stencilcraft_doc::Layer::new("base")],
                    next_shape_id: 1,
                    ..Document::default()
                });
                Ok(Effect::DocumentReset)
            }
            Command::ImagePlace { image } => Ok(Effect::ImageAdded {
                id: self.doc.push_image(image).map_err(invalid("image.place"))?,
            }),
            Command::ImageRemove { id } => {
                let before = self.doc.images.len();
                self.doc.images.retain(|image| image.id != id);
                if self.doc.images.len() == before {
                    return Err(no_image("image.remove", id));
                }
                for operation in &mut self.doc.operations {
                    operation.members.retain(|member| *member != id);
                }
                Ok(Effect::ImageRemoved { id })
            }
            Command::ImageFitBoard { id } => {
                let board = &self.doc.board;
                let image = self
                    .doc
                    .images
                    .iter_mut()
                    .find(|image| image.id == id)
                    .ok_or_else(|| no_image("image.fit-board", id))?;
                let w = f64::from(image.width_px);
                let h = f64::from(image.height_px);
                let scale = (board.width_mm / w).min(board.height_mm / h);
                image.width_mm = w * scale;
                image.height_mm = h * scale;
                image.x_mm = (board.width_mm - image.width_mm) / 2.0;
                image.y_mm = (board.height_mm - image.height_mm) / 2.0;
                self.doc.validate().map_err(invalid("image.fit-board"))?;
                Ok(Effect::ImageChanged { id })
            }
            Command::ImageSetBounds {
                id,
                x,
                y,
                width,
                height,
                rotation_deg,
            } => {
                if rotation_deg.is_some_and(|deg| !deg.is_finite()) {
                    return Err(EngineError::Invalid(
                        "image.set-bounds: the rotation must be a finite angle".to_string(),
                    ));
                }
                let image = self
                    .doc
                    .images
                    .iter_mut()
                    .find(|image| image.id == id)
                    .ok_or_else(|| no_image("image.set-bounds", id))?;
                image.x_mm = x;
                image.y_mm = y;
                image.width_mm = width;
                image.height_mm = height;
                if let Some(deg) = rotation_deg {
                    image.rotation_deg = normalized_deg(deg);
                }
                self.doc.validate().map_err(invalid("image.set-bounds"))?;
                Ok(Effect::ImageChanged { id })
            }
            Command::ImageTrace {
                id,
                options,
                style,
                area,
                compound,
            } => self.trace_image(id, &options, style, area, compound),
            Command::ImageTraceColours {
                id,
                colours,
                ignore,
                options,
                area,
            } => self.trace_colours(id, &colours, &ignore, &options, area),
            Command::ImageRectify {
                id,
                corners,
                width_mm,
                height_mm,
            } => {
                const NAME: &str = "image.rectify";
                if !(width_mm.is_finite()
                    && height_mm.is_finite()
                    && width_mm > 0.0
                    && height_mm > 0.0
                    && width_mm <= 10_000.0
                    && height_mm <= 10_000.0)
                {
                    return Err(EngineError::Invalid(format!(
                        "{NAME}: the page size must be finite and positive"
                    )));
                }
                let image = self.doc.get_image(id).ok_or_else(|| no_image(NAME, id))?;
                // 300 dpi, scaled down to stay within the pixel limit.
                let per_mm = 300.0 / 25.4;
                let budget = (16_000_000.0 / (width_mm * height_mm * per_mm * per_mm))
                    .sqrt()
                    .min(1.0);
                let (w, h) = (
                    (width_mm * per_mm * budget).round().max(1.0),
                    (height_mm * per_mm * budget).round().max(1.0),
                );
                // Positive and bounded by the 16 MP budget, so the casts are exact.
                let (w, h) = (w as u32, h as u32);
                let straight = stencilcraft_raster::image_pixels(image)
                    .and_then(|pixels| stencilcraft_raster::rectify(&pixels, corners, w, h))
                    .and_then(|pixels| stencilcraft_raster::with_pixels(image, &pixels))
                    .map_err(invalid(NAME))?;
                if let Some(slot) = self.doc.images.iter_mut().find(|image| image.id == id) {
                    *slot = stencilcraft_doc::RasterImage {
                        x_mm: 0.0,
                        y_mm: 0.0,
                        width_mm,
                        height_mm,
                        rotation_deg: 0.0,
                        ..straight
                    };
                }
                Ok(Effect::ImageChanged { id })
            }
            Command::ImageAdjust { id, adjust } => {
                let image = self
                    .doc
                    .get_image(id)
                    .ok_or_else(|| no_image("image.adjust", id))?;
                let adjusted = stencilcraft_raster::image_pixels(image)
                    .and_then(|pixels| stencilcraft_raster::adjust(&pixels, &adjust))
                    .and_then(|pixels| stencilcraft_raster::with_pixels(image, &pixels))
                    .map_err(invalid("image.adjust"))?;
                if let Some(slot) = self.doc.images.iter_mut().find(|image| image.id == id) {
                    *slot = adjusted;
                }
                Ok(Effect::ImageChanged { id })
            }
            Command::ImageRemoveBackground { id, tolerance } => {
                let image = self
                    .doc
                    .get_image(id)
                    .ok_or_else(|| no_image("image.remove-background", id))?;
                let pixels = stencilcraft_raster::image_pixels(image)
                    .and_then(|pixels| stencilcraft_raster::remove_background(&pixels, tolerance))
                    .and_then(|pixels| stencilcraft_raster::with_pixels(image, &pixels))
                    .map_err(invalid("image.remove-background"))?;
                if let Some(slot) = self.doc.images.iter_mut().find(|image| image.id == id) {
                    *slot = pixels;
                }
                Ok(Effect::ImageChanged { id })
            }
            Command::ImageDespeckle { id, area_px } => {
                self.edit_image_pixels(id, "image.despeckle", |pixels| {
                    stencilcraft_raster::despeckle(pixels, area_px)
                })
            }
            Command::ImageSmooth { id, radius_px } => {
                self.edit_image_pixels(id, "image.smooth", |pixels| {
                    stencilcraft_raster::smooth(pixels, radius_px)
                })
            }
            Command::ImageReduceColours { id, colours } => {
                const NAME: &str = "image.reduce-colours";
                let image = self.doc.get_image(id).ok_or_else(|| no_image(NAME, id))?;
                let count = usize::try_from(colours).unwrap_or(usize::MAX);
                let pixels = stencilcraft_raster::image_pixels(image)
                    .and_then(|pixels| stencilcraft_raster::reduce_colours(&pixels, count))
                    .and_then(|pixels| stencilcraft_raster::with_pixels(image, &pixels))
                    .map_err(invalid(NAME))?;
                if let Some(slot) = self.doc.images.iter_mut().find(|image| image.id == id) {
                    *slot = pixels;
                }
                Ok(Effect::ImageChanged { id })
            }
            Command::ImageEraseBrush {
                id,
                points_mm,
                radius_mm,
            } => {
                const NAME: &str = "image.erase-brush";
                let image = self.doc.get_image(id).ok_or_else(|| no_image(NAME, id))?;
                if !(image.width_mm > 0.0 && image.height_mm > 0.0) {
                    return Err(EngineError::Invalid(format!(
                        "{NAME}: the image has no size"
                    )));
                }
                let (sx, sy) = (
                    f64::from(image.width_px) / image.width_mm,
                    f64::from(image.height_px) / image.height_mm,
                );
                let points: Vec<[f64; 2]> = points_mm
                    .iter()
                    .map(|p| {
                        let local = image.to_local(kurbo::Point::new(p[0], p[1]));
                        [local.x * sx, local.y * sy]
                    })
                    .collect();
                let pixels = stencilcraft_raster::image_pixels(image)
                    .and_then(|pixels| {
                        stencilcraft_raster::erase_brush(&pixels, &points, radius_mm * sx.max(sy))
                    })
                    .and_then(|pixels| stencilcraft_raster::with_pixels(image, &pixels))
                    .map_err(invalid(NAME))?;
                if let Some(slot) = self.doc.images.iter_mut().find(|image| image.id == id) {
                    *slot = pixels;
                }
                Ok(Effect::ImageChanged { id })
            }
            Command::ImageEraseColour {
                id,
                x_mm,
                y_mm,
                tolerance,
                contiguous,
            } => {
                const NAME: &str = "image.erase-colour";
                let image = self.doc.get_image(id).ok_or_else(|| no_image(NAME, id))?;
                if !(x_mm.is_finite()
                    && y_mm.is_finite()
                    && image.width_mm > 0.0
                    && image.height_mm > 0.0)
                {
                    return Err(EngineError::Invalid(format!(
                        "{NAME}: the point and the image must be finite"
                    )));
                }
                // The pixel under the point; one off the image changes nothing.
                let local = image.to_local(kurbo::Point::new(x_mm, y_mm));
                let u = local.x / image.width_mm * f64::from(image.width_px);
                let v = local.y / image.height_mm * f64::from(image.height_px);
                if !(u >= 0.0
                    && v >= 0.0
                    && u < f64::from(image.width_px)
                    && v < f64::from(image.height_px))
                {
                    return Err(EngineError::Invalid(format!(
                        "{NAME}: the point is not on the image"
                    )));
                }
                // Inside the image's pixel size, so the casts are exact.
                let (px, py) = (u.floor() as u32, v.floor() as u32);
                let pixels = stencilcraft_raster::image_pixels(image)
                    .and_then(|pixels| {
                        stencilcraft_raster::erase_colour(&pixels, px, py, tolerance, contiguous)
                    })
                    .and_then(|pixels| stencilcraft_raster::with_pixels(image, &pixels))
                    .map_err(invalid(NAME))?;
                if let Some(slot) = self.doc.images.iter_mut().find(|image| image.id == id) {
                    *slot = pixels;
                }
                Ok(Effect::ImageChanged { id })
            }
            Command::PathBreak { id, contour, node } => self.edit_anchors(id, "path.break", |p| {
                path_edit::break_at(p, NodeRef { contour, node })
            }),
            Command::PathJoin {
                a,
                a_contour,
                b,
                b_contour,
                a_end,
                b_end,
            } => self.join_paths((a, a_contour, a_end), (b, b_contour, b_end)),
            Command::PathAverageAndJoin {
                a,
                a_contour,
                b,
                b_contour,
                a_end,
                b_end,
            } => self.average_and_join_paths((a, a_contour, a_end), (b, b_contour, b_end)),
            Command::PathCleanUp { ids } => self.clean_up_paths(&ids),
            Command::PathSplitIntoGrid {
                ids,
                rows,
                columns,
                row_gutter_mm,
                col_gutter_mm,
            } => self.split_into_grid(&ids, rows, columns, row_gutter_mm, col_gutter_mm),
            Command::ShapesCreateTrimMarks {
                ids,
                length_mm,
                offset_mm,
            } => self.create_trim_marks(&ids, length_mm, offset_mm),
            Command::PathClose { id, contour } => {
                self.edit_anchors(id, "path.close", |p| path_edit::close(p, contour))
            }
            Command::PathAverageNodes { id, nodes, axis } => {
                self.edit_anchors(id, "path.average-nodes", |p| {
                    path_edit::average(p, &nodes, axis)
                })
            }
            Command::PathMergeNodes { id, nodes } => {
                self.edit_anchors(id, "path.merge-nodes", |p| path_edit::merge(p, &nodes))
            }
            Command::PathDeleteNodes { id, nodes } => {
                self.edit_anchors(id, "path.delete-nodes", |p| {
                    path_edit::delete_nodes(p, &nodes)
                })
            }
            Command::PathSetNodeType { id, nodes, kind } => {
                self.edit_anchors(id, "path.set-node-type", |p| {
                    path_edit::set_node_type(p, &nodes, kind)
                })
            }
            Command::PathSetSegment {
                id,
                contour,
                segment,
                kind,
            } => self.edit_anchors(id, "path.set-segment", |p| {
                path_edit::set_segment(p, contour, segment, kind)
            }),
            Command::PathSimplify { ids, tolerance_mm } => {
                if !(tolerance_mm.is_finite() && tolerance_mm > 0.0 && tolerance_mm <= 1000.0) {
                    return Err(EngineError::Invalid(
                        "path.simplify: tolerance_mm must be finite, positive and at most 1000"
                            .to_string(),
                    ));
                }
                self.edit_each(&ids, "path.simplify", |p| {
                    *p = vectorcraft_pathops::simplify(p, tolerance_mm);
                    Ok(())
                })
            }
            Command::PathReverse { ids } => {
                self.edit_each(&ids, "path.reverse", path_edit::reverse)
            }
            Command::PathAddAnchorPoints { ids } => {
                self.edit_each(&ids, "path.add-anchor-points", path_edit::add_anchor_points)
            }
            Command::PathOutlineStroke {
                ids,
                width_mm,
                join,
                cap,
                miter_limit,
            } => {
                let miter_limit = miter_limit.unwrap_or(4.0);
                // Range checks reject NaN and infinities too.
                if !((f64::MIN_POSITIVE..=1000.0).contains(&width_mm)
                    && (1.0..=100.0).contains(&miter_limit))
                {
                    return Err(EngineError::Invalid("path.outline-stroke: width_mm must be finite, positive and at most 1000; miter_limit between 1 and 100".to_string()));
                }
                self.edit_each(&ids, "path.outline-stroke", |p| {
                    *p = path_edit::outline_stroke(p, width_mm, join, cap, miter_limit);
                    if p.is_empty() {
                        return Err("the stroke outline is empty".to_string());
                    }
                    Ok(())
                })
            }
            Command::ShapesToPath { ids } => self.shapes_to_path(&ids),
            Command::ShapesMakeCompound { ids } => self.make_compound(&ids),
            Command::ShapesKnife {
                ids,
                from,
                to,
                mode,
                gap_mm,
            } => self.knife(&ids, from, to, mode, gap_mm),
            Command::ShapesBridge {
                ids,
                width_mm,
                direction,
            } => {
                const NAME: &str = "shapes.bridge";
                if !(width_mm.is_finite() && (0.1..=100.0).contains(&width_mm)) {
                    return Err(EngineError::Invalid(format!(
                        "{NAME}: width_mm must be 0.1 to 100"
                    )));
                }
                let islands: usize = ids
                    .iter()
                    .filter_map(|id| self.doc.get_shape(*id))
                    .map(|shape| cut_tools::island_count(&shape.path))
                    .sum();
                if islands == 0 {
                    return Err(EngineError::Invalid(format!(
                        "{NAME}: the shapes have no islands to bridge"
                    )));
                }
                self.cut_each(&ids, NAME, |path| {
                    cut_tools::bridge_islands(path, width_mm, direction)
                })
            }
            Command::ShapesErase {
                ids,
                points,
                size_mm,
                brush,
                mode,
            } => self.erase(&ids, &points, size_mm, brush, mode),
            Command::ShapesReleaseCompound { ids } => self.release_compound(&ids),
            Command::ShapesDetachLines { ids, width_mm } => self.detach_lines(&ids, width_mm),
            Command::ShapesNest {
                ids,
                spacing_mm,
                rotation_step_deg,
                algorithm,
                voxel_mm,
            } => {
                const NAME: &str = "shapes.nest";
                let ids = unique_ids(&ids, NAME)?;
                let page =
                    kurbo::Rect::new(0.0, 0.0, self.doc.board.width_mm, self.doc.board.height_mm);
                let outcome = stencilcraft_layout::nest_on_page(
                    &self.doc,
                    &ids,
                    page,
                    spacing_mm,
                    rotation_step_deg,
                    algorithm,
                    voxel_mm,
                )
                .map_err(|e| EngineError::Invalid(format!("{NAME}: {e}")))?;
                let algorithm = outcome.algorithm;
                let mut moved = Vec::new();
                for (shape_ids, map) in outcome.moves {
                    self.vector_transform(&shape_ids, map, NAME)?;
                    moved.extend(shape_ids);
                }
                // A placed image has no vector node: its placement is the move.
                for image_move in outcome.images {
                    let image = self
                        .doc
                        .images
                        .iter_mut()
                        .find(|image| image.id == image_move.id)
                        .ok_or_else(|| no_image(NAME, image_move.id))?;
                    image.x_mm = image_move.x_mm;
                    image.y_mm = image_move.y_mm;
                    image.rotation_deg = normalized_deg(image_move.rotation_deg);
                    moved.push(image_move.id);
                }
                self.doc.validate().map_err(invalid(NAME))?;
                Ok(Effect::ShapesNested {
                    ids: moved,
                    algorithm,
                })
            }
            Command::ShapesSetLocked { ids, locked } => {
                self.set_flags(&ids, "shapes.set-locked", |shape| shape.locked = locked)
            }
            Command::ShapesSetHidden { ids, hidden } => {
                self.set_flags(&ids, "shapes.set-hidden", |shape| shape.hidden = hidden)
            }
            Command::QueryNodeCount { .. }
            | Command::SelectSameFill { .. }
            | Command::SelectSameStroke { .. }
            | Command::SelectInverse { .. } => self.query(&command),
            Command::GenerateBarcode(args) => self.add_barcode(args),
            Command::GenerateShape(_)
            | Command::GenerateScoreLine(_)
            | Command::GenerateFill(_)
            | Command::GenerateToolLines(_)
            | Command::GenerateRhinestone(_)
            | Command::GeneratePunch(_)
            | Command::GeneratePopup(_)
            | Command::GeneratePuzzle(_)
            | Command::GenerateWeed(_)
            | Command::GenerateRegistration(_)
            | Command::GenerateWarp(_)
            | Command::GenerateDistort(_)
            | Command::GenerateLattice(_)
            | Command::GeneratePerforate(_)
            | Command::GenerateWavy(_)
            | Command::GenerateObjectOnPath(_)
            | Command::GenerateReplicate(_)
            | Command::GenerateRelease(_) => self.generate(command),
            command @ (Command::TextAdd(_)
            | Command::TextEdit(_)
            | Command::TextChangeCase { .. }
            | Command::TextReplaceAll(_)
            | Command::TextSmartPunctuation(_)
            | Command::TextToOutlines { .. }
            | Command::TextUngroup { .. }
            | Command::TextFonts { .. }
            | Command::TextMonogram(_)
            | Command::TextMailMerge(_)) => text::run(self, command),
            Command::Document(_) => Err(EngineError::Internal(
                "document commands run through document::run".to_string(),
            )),
        }
    }

    /// Read-only commands: answered without touching the document or history.
    fn query(&self, command: &Command) -> Result<Effect, EngineError> {
        match command {
            Command::QueryNodeCount { ids } => {
                let mut total = NodeCount::default();
                if ids.is_empty() {
                    for shape in self.doc.shapes() {
                        path_edit::count(&AnchorPath::from_bezpath(&shape.path), &mut total);
                    }
                } else {
                    for id in unique_ids(ids, "query.node-count")? {
                        let shape = self.doc.get_shape(id).ok_or_else(|| {
                            EngineError::Invalid(format!("query.node-count: no shape has id {id}"))
                        })?;
                        path_edit::count(&AnchorPath::from_bezpath(&shape.path), &mut total);
                    }
                }
                Ok(Effect::NodeCount(total))
            }
            Command::SelectSameFill { id } | Command::SelectSameStroke { id } => {
                let fill = matches!(command, Command::SelectSameFill { .. });
                let name = if fill {
                    "select.same-fill"
                } else {
                    "select.same-stroke"
                };
                let reference = self
                    .doc
                    .get_shape(*id)
                    .ok_or_else(|| EngineError::Invalid(format!("{name}: no shape has id {id}")))?;
                // Closed contours are filled regions; open paths only carry a stroke.
                let filled = |path: &BezPath| {
                    path.elements()
                        .iter()
                        .any(|el| matches!(el, kurbo::PathEl::ClosePath))
                };
                let ids = self
                    .selectable_shapes()
                    .filter(|shape| {
                        let (colour, reference_colour) = if fill {
                            (
                                &shape.production.fill_color,
                                &reference.production.fill_color,
                            )
                        } else {
                            (
                                &shape.production.line_color,
                                &reference.production.line_color,
                            )
                        };
                        let same_colour = match (colour, reference_colour) {
                            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
                            (None, None) => {
                                document::style_of_shape(&self.doc, shape.id)
                                    == document::style_of_shape(&self.doc, reference.id)
                            }
                            _ => false,
                        };
                        same_colour && (!fill || filled(&shape.path) == filled(&reference.path))
                    })
                    .map(|shape| shape.id)
                    .collect();
                Ok(Effect::Selection { ids })
            }
            Command::SelectInverse { ids } => {
                if let Some(id) = ids.iter().find(|id| self.doc.get_shape(**id).is_none()) {
                    return Err(EngineError::Invalid(format!(
                        "select.inverse: no shape has id {id}"
                    )));
                }
                let ids = self
                    .selectable_shapes()
                    .filter(|shape| !ids.contains(&shape.id))
                    .map(|shape| shape.id)
                    .collect();
                Ok(Effect::Selection { ids })
            }
            _ => Err(EngineError::Internal("not a query command".to_string())),
        }
    }

    /// Shapes a selection may contain: not hidden, not locked, on a visible layer.
    fn selectable_shapes(&self) -> impl Iterator<Item = &stencilcraft_doc::Shape> {
        self.doc
            .layers
            .iter()
            .filter(|layer| layer.visible && !layer.locked)
            .flat_map(|layer| layer.members.iter())
            .filter_map(|id| self.doc.get_shape(*id))
            .filter(|shape| !shape.hidden && !shape.locked)
    }

    /// Edits one shape's path as anchors; the result must stay finite and non-empty.
    fn edit_anchors(
        &mut self,
        id: u64,
        command: &str,
        edit: impl FnOnce(&mut AnchorPath) -> Result<(), String>,
    ) -> Result<Effect, EngineError> {
        let shape = self
            .doc
            .get_shape_mut(id)
            .ok_or_else(|| EngineError::Invalid(format!("{command}: no shape has id {id}")))?;
        let mut path = AnchorPath::from_bezpath(&shape.path);
        edit(&mut path).map_err(|e| EngineError::Invalid(format!("{command}: {e}")))?;
        let bez = path.to_bezpath();
        if bez.elements().is_empty() || !bez.elements().iter().all(path_element_is_finite) {
            return Err(EngineError::Invalid(format!(
                "{command}: the result has no finite geometry"
            )));
        }
        shape.path = bez;
        Ok(Effect::ShapesEdited { ids: vec![id] })
    }

    fn edit_each(
        &mut self,
        ids: &[u64],
        command: &str,
        edit: impl Fn(&mut AnchorPath) -> Result<(), String>,
    ) -> Result<Effect, EngineError> {
        let ids = unique_ids(ids, command)?;
        for id in &ids {
            self.edit_anchors(*id, command, &edit)?;
        }
        Ok(Effect::ShapesEdited { ids })
    }

    fn set_flags(
        &mut self,
        ids: &[u64],
        command: &str,
        set: impl Fn(&mut stencilcraft_doc::Shape),
    ) -> Result<Effect, EngineError> {
        let ids = unique_ids(ids, command)?;
        for id in &ids {
            let shape = self
                .doc
                .get_shape_mut(*id)
                .ok_or_else(|| EngineError::Invalid(format!("{command}: no shape has id {id}")))?;
            set(shape);
        }
        Ok(Effect::ShapesEdited { ids })
    }

    /// `path.join`: each side is (shape id, contour index, end).
    fn join_paths(
        &mut self,
        (a, a_contour, a_end): (u64, usize, Option<PathEnd>),
        (b, b_contour, b_end): (u64, usize, Option<PathEnd>),
    ) -> Result<Effect, EngineError> {
        const NAME: &str = "path.join";
        let anchors = |engine: &Self, id: u64| {
            engine
                .doc
                .get_shape(id)
                .map(|shape| AnchorPath::from_bezpath(&shape.path))
                .ok_or_else(|| EngineError::Invalid(format!("{NAME}: no shape has id {id}")))
        };
        let contour = |path: &AnchorPath, id: u64, c: usize| {
            path.subpaths.get(c).cloned().ok_or_else(|| {
                EngineError::Invalid(format!("{NAME}: shape {id} has no contour {c}"))
            })
        };
        if a == b && a_contour == b_contour {
            return Err(EngineError::Invalid(format!(
                "{NAME}: pick two different contours (use path.close to close one)"
            )));
        }
        let path_a = anchors(self, a)?;
        let path_b = anchors(self, b)?;
        let joined = path_edit::join(
            contour(&path_a, a, a_contour)?,
            a_end,
            contour(&path_b, b, b_contour)?,
            b_end,
        )
        .map_err(|e| EngineError::Invalid(format!("{NAME}: {e}")))?;
        self.edit_anchors(a, NAME, |p| {
            if let Some(slot) = p.subpaths.get_mut(a_contour) {
                *slot = joined;
            }
            if a == b {
                p.subpaths.remove(b_contour);
            }
            Ok(())
        })?;
        if a != b {
            let mut rest = path_b;
            rest.subpaths.remove(b_contour);
            if rest.subpaths.is_empty() {
                for layer in &mut self.doc.layers {
                    layer.members.retain(|m| *m != b);
                }
                for op in &mut self.doc.operations {
                    op.members.retain(|m| *m != b);
                }
                self.doc.shapes.retain(|s| s.id != b);
            } else if let Some(shape) = self.doc.get_shape_mut(b) {
                shape.path = rest.to_bezpath();
            }
        }
        Ok(Effect::ShapesEdited { ids: vec![a] })
    }

    /// `path.average-and-join`: average two open ends to their midpoint and fuse them.
    fn average_and_join_paths(
        &mut self,
        (a, a_contour, a_end): (u64, usize, Option<PathEnd>),
        (b, b_contour, b_end): (u64, usize, Option<PathEnd>),
    ) -> Result<Effect, EngineError> {
        const NAME: &str = "path.average-and-join";
        let anchors = |engine: &Self, id: u64| {
            engine
                .doc
                .get_shape(id)
                .map(|shape| AnchorPath::from_bezpath(&shape.path))
                .ok_or_else(|| EngineError::Invalid(format!("{NAME}: no shape has id {id}")))
        };
        let contour = |path: &AnchorPath, id: u64, c: usize| {
            path.subpaths.get(c).cloned().ok_or_else(|| {
                EngineError::Invalid(format!("{NAME}: shape {id} has no contour {c}"))
            })
        };
        let path_a = anchors(self, a)?;
        if a == b && a_contour == b_contour {
            let closed = path_edit::average_and_close(contour(&path_a, a, a_contour)?)
                .map_err(|e| EngineError::Invalid(format!("{NAME}: {e}")))?;
            return self.edit_anchors(a, NAME, |p| {
                if let Some(slot) = p.subpaths.get_mut(a_contour) {
                    *slot = closed;
                }
                Ok(())
            });
        }
        let path_b = anchors(self, b)?;
        let joined = path_edit::average_and_join(
            contour(&path_a, a, a_contour)?,
            a_end,
            contour(&path_b, b, b_contour)?,
            b_end,
        )
        .map_err(|e| EngineError::Invalid(format!("{NAME}: {e}")))?;
        self.edit_anchors(a, NAME, |p| {
            if let Some(slot) = p.subpaths.get_mut(a_contour) {
                *slot = joined;
            }
            if a == b {
                p.subpaths.remove(b_contour);
            }
            Ok(())
        })?;
        if a != b {
            let mut rest = path_b;
            rest.subpaths.remove(b_contour);
            if rest.subpaths.is_empty() {
                self.remove_shape_references(b);
            } else if let Some(shape) = self.doc.get_shape_mut(b) {
                shape.path = rest.to_bezpath();
            }
        }
        Ok(Effect::ShapesEdited { ids: vec![a] })
    }

    fn remove_shape_references(&mut self, id: u64) {
        for layer in &mut self.doc.layers {
            layer.members.retain(|m| *m != id);
        }
        for op in &mut self.doc.operations {
            op.members.retain(|m| *m != id);
        }
        for group in &mut self.doc.groups {
            group
                .children
                .retain(|c| !matches!(c, stencilcraft_doc::GroupChild::Shape(s) if *s == id));
        }
        self.doc.groups.retain(|g| !g.children.is_empty());
        self.doc.shapes.retain(|s| s.id != id);
    }

    /// `path.clean-up`: drop stray move points and empty contours from the document or `ids`.
    fn clean_up_paths(&mut self, ids: &[u64]) -> Result<Effect, EngineError> {
        const NAME: &str = "path.clean-up";
        let targets: Vec<u64> = if ids.is_empty() {
            self.doc
                .shapes()
                .filter(|s| !s.locked && s.text.is_none())
                .map(|s| s.id)
                .collect()
        } else {
            let unique = unique_ids(ids, NAME)?;
            for id in &unique {
                if self.doc.get_shape(*id).is_none() {
                    return Err(EngineError::Invalid(format!(
                        "{NAME}: no shape has id {id}"
                    )));
                }
            }
            unique
        };
        let mut removed = Vec::new();
        let mut edited = Vec::new();
        for id in targets {
            let Some(shape) = self.doc.get_shape(id) else {
                continue;
            };
            if shape.text.is_some() {
                continue;
            }
            let (cleaned, dropped) = path_edit::clean_up_bezpath(&shape.path);
            if cleaned.elements().is_empty() {
                removed.push(id);
            } else if dropped > 0 {
                if let Some(shape) = self.doc.get_shape_mut(id) {
                    shape.path = cleaned;
                }
                edited.push(id);
            }
        }
        if removed.is_empty() && edited.is_empty() {
            return Err(EngineError::Invalid(format!(
                "{NAME}: no stray points or empty contours found"
            )));
        }
        for id in &removed {
            self.remove_shape_references(*id);
        }
        if !removed.is_empty() {
            Ok(Effect::ShapesRemoved { ids: removed })
        } else {
            Ok(Effect::ShapesEdited { ids: edited })
        }
    }

    /// `path.split-into-grid`: replace each selected shape's bounding box with a `rows × columns`
    /// grid of rectangle cut shapes.
    fn split_into_grid(
        &mut self,
        ids: &[u64],
        rows: u32,
        columns: u32,
        row_gutter_mm: f64,
        col_gutter_mm: f64,
    ) -> Result<Effect, EngineError> {
        const NAME: &str = "path.split-into-grid";
        const MAX_DIM: u32 = 100;
        const MAX_TOTAL_CELLS: usize = 2_000;
        let ids = unique_ids(ids, NAME)?;
        if !(1..=MAX_DIM).contains(&rows) || !(1..=MAX_DIM).contains(&columns) {
            return Err(EngineError::Invalid(format!(
                "{NAME}: rows and columns must be between 1 and {MAX_DIM}"
            )));
        }
        let cells_per_shape = (rows as usize).saturating_mul(columns as usize);
        if cells_per_shape < 2 {
            return Err(EngineError::Invalid(format!(
                "{NAME}: grid must have at least 2 cells"
            )));
        }
        if ids.len().saturating_mul(cells_per_shape) > MAX_TOTAL_CELLS {
            return Err(EngineError::Invalid(format!(
                "{NAME}: grid would create more than {MAX_TOTAL_CELLS} shapes"
            )));
        }
        if !row_gutter_mm.is_finite()
            || !col_gutter_mm.is_finite()
            || row_gutter_mm < 0.0
            || col_gutter_mm < 0.0
        {
            return Err(EngineError::Invalid(format!(
                "{NAME}: gutters must be finite and non-negative"
            )));
        }
        let mut plans = Vec::with_capacity(ids.len());
        for id in &ids {
            let shape = self
                .doc
                .get_shape(*id)
                .ok_or_else(|| EngineError::Invalid(format!("{NAME}: no shape has id {id}")))?;
            let bounds = kurbo::Shape::bounding_box(&shape.path);
            if bounds.width() <= 1e-4 || bounds.height() <= 1e-4 {
                return Err(EngineError::Invalid(format!(
                    "{NAME}: shape {id} has zero width or height"
                )));
            }
            let total_col_gutter = col_gutter_mm * f64::from(columns - 1);
            let total_row_gutter = row_gutter_mm * f64::from(rows - 1);
            let cell_w = (bounds.width() - total_col_gutter) / f64::from(columns);
            let cell_h = (bounds.height() - total_row_gutter) / f64::from(rows);
            if !cell_w.is_finite() || !cell_h.is_finite() || cell_w <= 1e-4 || cell_h <= 1e-4 {
                return Err(EngineError::Invalid(format!(
                    "{NAME}: gutters exceed the bounds of shape {id}"
                )));
            }
            let layer_index = self
                .doc
                .layers
                .iter()
                .position(|l| l.members.contains(id))
                .unwrap_or(0);
            let op_ids: Vec<u64> = self
                .doc
                .operations
                .iter()
                .filter(|op| op.members.contains(id))
                .map(|op| op.id)
                .collect();
            let production = shape.production.clone();
            plans.push((*id, bounds, cell_w, cell_h, layer_index, op_ids, production));
        }
        let mut added = Vec::with_capacity(ids.len() * cells_per_shape);
        for (old_id, bounds, cell_w, cell_h, layer_index, op_ids, production) in plans {
            let mut created_for_shape = Vec::with_capacity(cells_per_shape);
            for r in 0..rows {
                for c in 0..columns {
                    let x0 = bounds.x0 + f64::from(c) * (cell_w + col_gutter_mm);
                    let y0 = bounds.y0 + f64::from(r) * (cell_h + row_gutter_mm);
                    let mut path = BezPath::new();
                    path.move_to((x0, y0));
                    path.line_to((x0 + cell_w, y0));
                    path.line_to((x0 + cell_w, y0 + cell_h));
                    path.line_to((x0, y0 + cell_h));
                    path.close_path();
                    let new_id = self.doc.push_shape(layer_index, path)?.id;
                    if let Some(shape) = self.doc.get_shape_mut(new_id) {
                        shape.production = production.clone();
                    }
                    created_for_shape.push(new_id);
                }
            }
            for op_id in op_ids {
                document::op_add_members(&mut self.doc, op_id, &created_for_shape);
            }
            self.remove_shape_references(old_id);
            added.extend(created_for_shape);
        }
        Ok(Effect::ShapesAdded { ids: added })
    }

    /// `shapes.create-trim-marks`: add eight corner crop lines around the union bounds of `ids`
    /// (or all visible shapes when `ids` is empty).
    fn create_trim_marks(
        &mut self,
        ids: &[u64],
        length_mm: f64,
        offset_mm: f64,
    ) -> Result<Effect, EngineError> {
        const NAME: &str = "shapes.create-trim-marks";
        if !length_mm.is_finite() || !(0.5..=100.0).contains(&length_mm) {
            return Err(EngineError::Invalid(format!(
                "{NAME}: length_mm must be between 0.5 and 100.0"
            )));
        }
        if !offset_mm.is_finite() || !(0.0..=50.0).contains(&offset_mm) {
            return Err(EngineError::Invalid(format!(
                "{NAME}: offset_mm must be between 0.0 and 50.0"
            )));
        }
        let target_ids: Vec<u64> = if ids.is_empty() {
            self.doc
                .shapes()
                .filter(|s| !s.hidden)
                .map(|s| s.id)
                .collect()
        } else {
            unique_ids(ids, NAME)?
        };
        let mut union: Option<kurbo::Rect> = None;
        for id in &target_ids {
            let shape = self
                .doc
                .get_shape(*id)
                .ok_or_else(|| EngineError::Invalid(format!("{NAME}: no shape has id {id}")))?;
            let b = kurbo::Shape::bounding_box(&shape.path);
            if b.width() <= 0.0 && b.height() <= 0.0 {
                continue;
            }
            union = Some(match union {
                Some(acc) => acc.union(b),
                None => b,
            });
        }
        let Some(b) = union else {
            return Err(EngineError::Invalid(format!(
                "{NAME}: no shapes with bounds to mark"
            )));
        };
        let mut path = BezPath::new();
        let corners = [
            (b.x0, b.y0, -1.0, -1.0),
            (b.x1, b.y0, 1.0, -1.0),
            (b.x0, b.y1, -1.0, 1.0),
            (b.x1, b.y1, 1.0, 1.0),
        ];
        for (cx, cy, dx, dy) in corners {
            path.move_to((cx + dx * offset_mm, cy));
            path.line_to((cx + dx * (offset_mm + length_mm), cy));
            path.move_to((cx, cy + dy * offset_mm));
            path.line_to((cx, cy + dy * (offset_mm + length_mm)));
        }
        let layer = self
            .doc
            .layers
            .iter()
            .rposition(|l| l.takes_new_shapes())
            .unwrap_or(0);
        let id = self.doc.push_shape(layer, path)?.id;
        let op_id = document::ensure_operation(
            &mut self.doc,
            stencilcraft_doc::OperationKind::Cut,
            stencilcraft_doc::OperationSettings::default(),
        );
        document::op_add_members(&mut self.doc, op_id, &[id]);
        Ok(Effect::ShapeAdded { id })
    }

    fn make_compound(&mut self, ids: &[u64]) -> Result<Effect, EngineError> {
        const NAME: &str = "shapes.make-compound";
        let requested: BTreeSet<u64> = unique_ids(ids, NAME)?.into_iter().collect();
        if requested.len() < 2 {
            return Err(EngineError::Invalid(format!(
                "{NAME}: select at least two shapes"
            )));
        }
        if let Some(id) = requested
            .iter()
            .find(|id| self.doc.get_shape(**id).is_none())
        {
            return Err(EngineError::Invalid(format!(
                "{NAME}: no shape has id {id}"
            )));
        }
        let ordered: Vec<(u64, BezPath)> =
            document::back_to_front(&self.doc, requested.iter().copied())
                .into_iter()
                .filter_map(|id| Some((id, self.doc.get_shape(id)?.path.clone())))
                .collect();
        let Some(&(base, _)) = ordered.first() else {
            return Err(EngineError::Invalid(format!("{NAME}: nothing selected")));
        };
        let mut combined = BezPath::new();
        for (_, path) in &ordered {
            combined.extend(path.elements().iter().copied());
        }
        for layer in &mut self.doc.layers {
            layer
                .members
                .retain(|m| *m == base || !requested.contains(m));
        }
        self.doc
            .shapes
            .retain(|s| s.id == base || !requested.contains(&s.id));
        if let Some(shape) = self.doc.get_shape_mut(base) {
            shape.path = combined;
        }
        Ok(Effect::ShapesEdited { ids: vec![base] })
    }

    fn knife(
        &mut self,
        ids: &[u64],
        from: [f64; 2],
        to: [f64; 2],
        mode: cut_tools::CutMode,
        gap_mm: f64,
    ) -> Result<Effect, EngineError> {
        const NAME: &str = "shapes.knife";
        let (from, to) = (
            kurbo::Point::new(from[0], from[1]),
            kurbo::Point::new(to[0], to[1]),
        );
        if ![from.x, from.y, to.x, to.y].iter().all(|v| v.is_finite())
            || !(0.0..=100.0).contains(&gap_mm)
            || (to - from).hypot() == 0.0
        {
            return Err(EngineError::Invalid(format!(
                "{NAME}: from and to must be two different finite points; gap_mm 0 to 100"
            )));
        }
        let strip = cut_tools::knife_strip(from, to, gap_mm);
        self.cut_each(ids, NAME, |path| match mode {
            cut_tools::CutMode::Solid if cut_tools::is_closed_area(path) => {
                cut_tools::solid_cut(path, &strip)
            }
            _ if gap_mm > 0.0 => Ok(cut_tools::outline_cut(path, &strip)),
            _ => Ok(cut_tools::knife_split(path, from, to)),
        })
    }

    fn erase(
        &mut self,
        ids: &[u64],
        points: &[[f64; 2]],
        size_mm: f64,
        brush: cut_tools::BrushShape,
        mode: cut_tools::CutMode,
    ) -> Result<Effect, EngineError> {
        const NAME: &str = "shapes.erase";
        if points.is_empty()
            || points.len() > 20_000
            || !points.iter().flatten().all(|v| v.is_finite())
            || !(0.01..=500.0).contains(&size_mm)
        {
            return Err(EngineError::Invalid(format!(
                "{NAME}: 1 to 20000 finite points and size_mm 0.01 to 500"
            )));
        }
        let points: Vec<kurbo::Point> = points
            .iter()
            .map(|p| kurbo::Point::new(p[0], p[1]))
            .collect();
        let region = cut_tools::brush_region(&points, size_mm, brush);
        self.cut_each(ids, NAME, |path| match mode {
            cut_tools::CutMode::Solid if cut_tools::is_closed_area(path) => {
                cut_tools::solid_cut(path, &region)
            }
            _ => Ok(cut_tools::outline_cut(path, &region)),
        })
    }

    /// Replaces each shape with the pieces `cut` makes of its path: unchanged shapes stay as they
    /// are, cut ones become their pieces (same style), fully removed ones are deleted. One undo
    /// step; an error when nothing was cut.
    fn cut_each(
        &mut self,
        ids: &[u64],
        name: &str,
        cut: impl Fn(&BezPath) -> Result<Vec<BezPath>, String>,
    ) -> Result<Effect, EngineError> {
        let ids = unique_ids(ids, name)?;
        let mut plans = Vec::new();
        for id in &ids {
            let shape = self
                .doc
                .get_shape(*id)
                .ok_or_else(|| EngineError::Invalid(format!("{name}: no shape has id {id}")))?;
            let pieces =
                cut(&shape.path).map_err(|e| EngineError::Invalid(format!("{name}: {e}")))?;
            let unchanged = pieces.len() == 1
                && pieces
                    .first()
                    .is_some_and(|p| p.elements() == shape.path.elements());
            if !unchanged {
                plans.push((*id, pieces));
            }
        }
        if plans.is_empty() {
            return Err(EngineError::Invalid(format!(
                "{name}: the cut does not touch the selected shapes"
            )));
        }
        let mut results = Vec::new();
        for (id, pieces) in plans {
            if pieces.is_empty() {
                for op in &mut self.doc.operations {
                    op.members.retain(|m| *m != id);
                }
                self.doc.shapes.retain(|shape| shape.id != id);
            } else {
                results.extend(self.replace_shape_with(id, pieces)?);
            }
        }
        Ok(Effect::ShapesAdded { ids: results })
    }

    fn release_compound(&mut self, ids: &[u64]) -> Result<Effect, EngineError> {
        const NAME: &str = "shapes.release-compound";
        let ids = unique_ids(ids, NAME)?;
        let mut released = Vec::new();
        for id in ids {
            let shape = self
                .doc
                .get_shape(id)
                .ok_or_else(|| EngineError::Invalid(format!("{NAME}: no shape has id {id}")))?;
            let contours = AnchorPath::from_bezpath(&shape.path).subpaths;
            if contours.len() < 2 {
                continue;
            }
            let paths = contours
                .into_iter()
                .map(|sp| AnchorPath::single(sp).to_bezpath())
                .collect();
            released.extend(self.replace_shape_with(id, paths)?);
        }
        if released.is_empty() {
            return Err(EngineError::Invalid(format!(
                "{NAME}: no selected shape has more than one contour"
            )));
        }
        Ok(Effect::ShapesAdded { ids: released })
    }

    fn detach_lines(&mut self, ids: &[u64], width_mm: f64) -> Result<Effect, EngineError> {
        const NAME: &str = "shapes.detach-lines";
        // Range checks reject NaN and infinities too.
        if !(f64::MIN_POSITIVE..=1000.0).contains(&width_mm) {
            return Err(EngineError::Invalid(format!(
                "{NAME}: width_mm must be finite, positive and at most 1000"
            )));
        }
        let ids = unique_ids(ids, NAME)?;
        // Check every shape before changing any, so a bad id changes nothing.
        let mut work = Vec::new();
        for id in ids {
            let shape = self
                .doc
                .get_shape(id)
                .ok_or_else(|| EngineError::Invalid(format!("{NAME}: no shape has id {id}")))?;
            if shape.production.fill_color.is_none() {
                continue;
            }
            let ring = path_edit::outline_stroke(
                &AnchorPath::from_bezpath(&shape.path),
                width_mm,
                StrokeJoin::Round,
                StrokeCap::Round,
                4.0,
            );
            if ring.is_empty() {
                continue;
            }
            let ring = ring.to_bezpath();
            work.push((
                id,
                shape.path.clone(),
                ring,
                shape.production.line_color.clone(),
            ));
        }
        if work.is_empty() {
            return Err(EngineError::Invalid(format!(
                "{NAME}: no selected shape has a fill to detach its line from"
            )));
        }
        let mut detached = Vec::new();
        for (id, path, ring, line) in work {
            let pieces = self.replace_shape_with(id, vec![path, ring])?;
            if let Some(shape) = self.doc.get_shape_mut(id) {
                shape.production.line_color = None;
            }
            if let Some(&ring_id) = pieces.get(1)
                && let Some(shape) = self.doc.get_shape_mut(ring_id)
            {
                shape.production.fill_color = line;
                shape.production.line_color = None;
            }
            detached.extend(pieces);
        }
        Ok(Effect::ShapesAdded { ids: detached })
    }

    /// Replaces shape `id` in place with `paths`: the first keeps the id, the rest get new ids
    /// right above it with the same style and flags. Returns every resulting id.
    fn replace_shape_with(
        &mut self,
        id: u64,
        paths: Vec<BezPath>,
    ) -> Result<Vec<u64>, EngineError> {
        let mut next_id = self.doc.next_shape_id;
        let (layer, si) = self
            .doc
            .layers
            .iter()
            .enumerate()
            .find_map(|(li, l)| {
                let si = l.members.iter().position(|m| *m == id)?;
                Some((li, si))
            })
            .ok_or_else(|| EngineError::Invalid(format!("no shape has id {id}")))?;
        let shape_index = self
            .doc
            .shapes
            .iter()
            .position(|s| s.id == id)
            .ok_or_else(|| EngineError::Invalid(format!("no shape has id {id}")))?;
        let mut paths = paths.into_iter();
        let Some(first) = paths.next() else {
            return Err(EngineError::Internal(format!(
                "shape {id}: nothing to replace it with"
            )));
        };
        let template = self.doc.shapes[shape_index].clone();
        self.doc.shapes[shape_index].path = first;
        // The pieces are no longer the laid-out text.
        self.doc.shapes[shape_index].text = None;
        let mut ids = vec![id];
        let mut extra = Vec::new();
        let mut extra_members = Vec::new();
        for path in paths {
            ids.push(next_id);
            extra_members.push(next_id);
            extra.push(stencilcraft_doc::Shape {
                id: next_id,
                path,
                ..template.clone()
            });
            next_id = next_id
                .checked_add(1)
                .ok_or_else(|| EngineError::Internal("shape ids exhausted".to_string()))?;
        }
        self.doc
            .shapes
            .splice(shape_index + 1..shape_index + 1, extra);
        if let Some(layer) = self.doc.layers.get_mut(layer) {
            layer.members.splice(si + 1..si + 1, extra_members);
        }
        document::share_operations(&mut self.doc, id, ids.get(1..).unwrap_or_default());
        self.doc.next_shape_id = next_id;
        Ok(ids)
    }

    fn shapes_to_path(&mut self, ids: &[u64]) -> Result<Effect, EngineError> {
        const NAME: &str = "shapes.to-path";
        let ids = unique_ids(ids, NAME)?;
        let nodes = ids
            .iter()
            .map(|id| self.node_for_shape(*id, NAME))
            .collect::<Result<Vec<_>, _>>()?;
        self.select_nodes(&nodes)?;
        self.session
            .execute("object.expandShape", &json!({}))
            .map_err(|error| EngineError::Invalid(format!("{NAME}: {error}")))?;
        self.sync_doc_from_session()?;
        Ok(Effect::ShapesEdited { ids })
    }

    /// Trace in pixel space, map onto the image's placement, add the paths to the top
    /// layer of `style`; detach replaces the image's pixels.
    fn trace_image(
        &mut self,
        id: u64,
        options: &stencilcraft_raster::TraceOptions,
        style: CutStyle,
        area: Option<[f64; 4]>,
        compound: bool,
    ) -> Result<Effect, EngineError> {
        let image = self
            .doc
            .get_image(id)
            .ok_or_else(|| no_image("image.trace", id))?
            .clone();
        let pixels = stencilcraft_raster::image_pixels(&image).map_err(invalid("image.trace"))?;
        let (source, ox, oy) = match area {
            Some(area) => {
                stencilcraft_raster::crop_to_area(&image, &pixels, area).ok_or_else(|| {
                    EngineError::Invalid("image.trace: the trace area misses the image".to_string())
                })?
            }
            None => (pixels.clone(), 0, 0),
        };
        let traced =
            stencilcraft_raster::trace(&source, options).map_err(invalid("image.trace"))?;
        let (sx, sy) = (
            image.width_mm / f64::from(image.width_px),
            image.height_mm / f64::from(image.height_px),
        );
        let (fx, fy) = (f64::from(ox), f64::from(oy));
        let turn = kurbo::Affine::rotate_about(image.rotation_deg.to_radians(), image.centre());
        let map = |p: kurbo::Point| {
            turn * kurbo::Point::new(image.x_mm + (p.x + fx) * sx, image.y_mm + (p.y + fy) * sy)
        };
        let kind = document::op_of_style(style)
            .ok_or_else(|| EngineError::Invalid("image.trace: unknown style".to_string()))?;
        // Traced shapes land on the top unlocked geometry layer and join the matching
        // operation (created if missing).
        let layer = self
            .doc
            .layers
            .iter()
            .rposition(|layer| layer.takes_new_shapes())
            .unwrap_or(0);
        let mut ids = Vec::with_capacity(traced.contours.len());
        let mut traced_paths = Vec::new();
        if compound {
            let mut path = kurbo::BezPath::new();
            for contour in &traced.contours {
                path.extend(stencilcraft_raster::contour_path(
                    contour,
                    options.corner_threshold,
                    map,
                ));
            }
            if !path.elements().is_empty() {
                traced_paths.push(path);
            }
        } else {
            for contour in &traced.contours {
                traced_paths.push(stencilcraft_raster::contour_path(
                    contour,
                    options.corner_threshold,
                    map,
                ));
            }
        }
        for path in traced_paths {
            let id = self.doc.push_shape(layer, path)?.id;
            let op_id = document::ensure_operation(&mut self.doc, kind, Default::default());
            document::op_add_members(&mut self.doc, op_id, &[id]);
            ids.push(id);
        }
        if let Some(detached) = traced.detached {
            // Paste the cleared crop back into the whole image.
            let mut whole = pixels;
            for (x, y, pixel) in detached.enumerate_pixels() {
                if let Some(slot) =
                    whole.get_pixel_mut_checked(x.saturating_add(ox), y.saturating_add(oy))
                {
                    *slot = *pixel;
                }
            }
            let replaced =
                stencilcraft_raster::with_pixels(&image, &whole).map_err(invalid("image.trace"))?;
            if let Some(slot) = self.doc.images.iter_mut().find(|image| image.id == id) {
                *slot = replaced;
            }
        }
        Ok(Effect::ShapesAdded { ids })
    }

    /// Replace image `id`'s pixels with `edit` of them (one undo step, like every command).
    fn edit_image_pixels(
        &mut self,
        id: u64,
        name: &'static str,
        edit: impl FnOnce(
            &stencilcraft_raster::RgbaImage,
        )
            -> Result<stencilcraft_raster::RgbaImage, stencilcraft_raster::RasterError>,
    ) -> Result<Effect, EngineError> {
        let image = self.doc.get_image(id).ok_or_else(|| no_image(name, id))?;
        let pixels = stencilcraft_raster::image_pixels(image)
            .and_then(|pixels| edit(&pixels))
            .and_then(|pixels| stencilcraft_raster::with_pixels(image, &pixels))
            .map_err(invalid(name))?;
        if let Some(slot) = self.doc.images.iter_mut().find(|image| image.id == id) {
            *slot = pixels;
        }
        Ok(Effect::ImageChanged { id })
    }

    fn trace_colours(
        &mut self,
        id: u64,
        colours: &[String],
        ignore: &[String],
        options: &stencilcraft_raster::TraceOptions,
        area: Option<[f64; 4]>,
    ) -> Result<Effect, EngineError> {
        const NAME: &str = "image.trace-colours";
        let parse = |list: &[String]| -> Result<Vec<[u8; 3]>, EngineError> {
            list.iter()
                .map(|c| {
                    stencilcraft_doc::canvas::parse_hex_color(c).ok_or_else(|| {
                        EngineError::Invalid(format!("{NAME}: {c:?} is not a #rrggbb colour"))
                    })
                })
                .collect()
        };
        let rgb = parse(colours)?;
        let mut all = rgb.clone();
        all.extend(parse(ignore)?);
        if rgb.is_empty() || all.len() > stencilcraft_raster::MAX_COLOURS {
            return Err(EngineError::Invalid(format!(
                "{NAME}: 1 to {} colours",
                stencilcraft_raster::MAX_COLOURS
            )));
        }
        let image = self
            .doc
            .get_image(id)
            .ok_or_else(|| no_image(NAME, id))?
            .clone();
        let pixels = stencilcraft_raster::image_pixels(&image).map_err(invalid(NAME))?;
        let (source, ox, oy) = match area {
            Some(area) => {
                stencilcraft_raster::crop_to_area(&image, &pixels, area).ok_or_else(|| {
                    EngineError::Invalid(format!("{NAME}: the trace area misses the image"))
                })?
            }
            None => (pixels, 0, 0),
        };
        let masks = stencilcraft_raster::colour_masks(&source, &all).map_err(invalid(NAME))?;
        // The masks are black on white: a brightness trace at 50 % takes exactly them.
        let options = stencilcraft_raster::TraceOptions {
            threshold: 50.0,
            colour_range: None,
            low_pass: 0.0,
            high_pass: 0.0,
            mode: match options.mode {
                stencilcraft_raster::TraceMode::OuterEdge => {
                    stencilcraft_raster::TraceMode::OuterEdge
                }
                _ => stencilcraft_raster::TraceMode::AllEdges,
            },
            ..*options
        };
        let (sx, sy) = (
            image.width_mm / f64::from(image.width_px.max(1)),
            image.height_mm / f64::from(image.height_px.max(1)),
        );
        let (fx, fy) = (f64::from(ox), f64::from(oy));
        let turn = kurbo::Affine::rotate_about(image.rotation_deg.to_radians(), image.centre());
        let map = |p: kurbo::Point| {
            turn * kurbo::Point::new(image.x_mm + (p.x + fx) * sx, image.y_mm + (p.y + fy) * sy)
        };
        let mut ids = Vec::new();
        for (colour, mask) in rgb.iter().zip(&masks) {
            let traced = stencilcraft_raster::trace(mask, &options).map_err(invalid(NAME))?;
            let mut path = kurbo::BezPath::new();
            for contour in &traced.contours {
                path.extend(stencilcraft_raster::contour_path(
                    contour,
                    options.corner_threshold,
                    map,
                ));
            }
            if path.elements().is_empty() {
                continue;
            }
            let hex = stencilcraft_raster::hex(*colour);
            self.doc
                .layers
                .push(stencilcraft_doc::Layer::new(hex.clone()));
            let layer = self.doc.layers.len() - 1;
            let shape_id = self.doc.push_shape(layer, path)?.id;
            let op_id = document::ensure_operation(
                &mut self.doc,
                stencilcraft_doc::OperationKind::Cut,
                Default::default(),
            );
            document::op_add_members(&mut self.doc, op_id, &[shape_id]);
            if let Some(shape) = self.doc.get_shape_mut(shape_id) {
                shape.production.fill_color = Some(hex.clone());
                shape.production.line_color = Some(hex);
            }
            ids.push(shape_id);
        }
        if ids.is_empty() {
            return Err(EngineError::Invalid(format!(
                "{NAME}: none of the colours traced to a shape"
            )));
        }
        Ok(Effect::ShapesAdded { ids })
    }

    fn apply_pathfinder(
        &mut self,
        ids: &[u64],
        operation: BooleanOperation,
        command: &str,
    ) -> Result<Effect, EngineError> {
        if ids.len() < 2 {
            return Err(EngineError::Invalid(format!(
                "{command}: select at least two shapes"
            )));
        }
        let unique_ids: std::collections::BTreeSet<u64> = ids.iter().copied().collect();
        if unique_ids.len() != ids.len() {
            return Err(EngineError::Invalid(format!(
                "{command}: shape ids must be unique"
            )));
        }
        // `ids` is a back-to-front stack. `shape.pathfinder` normalizes to
        // paint order; the two-object `shape.boolean` API preserves explicit a/b order.
        let inputs: Vec<_> = ids
            .iter()
            .filter_map(|id| self.doc.get_shape(*id).cloned())
            .collect();
        if inputs.len() != ids.len() {
            let missing = ids
                .iter()
                .find(|id| self.doc.get_shape(**id).is_none())
                .copied()
                .unwrap_or_default();
            return Err(EngineError::Invalid(format!(
                "{command}: no shape has id {missing}"
            )));
        }

        for shape in &inputs {
            if shape.path.elements().is_empty()
                || !shape.path.elements().iter().all(path_element_is_finite)
            {
                return Err(EngineError::Invalid(format!(
                    "{command}: selected paths must contain finite geometry"
                )));
            }
        }
        let vc_ids = ids
            .iter()
            .map(|id| self.node_for_shape(*id, command))
            .collect::<Result<Vec<_>, _>>()?;
        let command_id = match operation {
            BooleanOperation::Union => "object.pathfinder.unite",
            BooleanOperation::Difference if command == "shape.boolean" => {
                let front = document::back_to_front(&self.doc, ids.iter().copied()).pop();
                if front == ids.first().copied() {
                    "object.pathfinder.minusBack"
                } else {
                    "object.pathfinder.minusFront"
                }
            }
            BooleanOperation::Difference => "object.pathfinder.minusFront",
            BooleanOperation::Intersect => "object.pathfinder.intersect",
            BooleanOperation::Xor => "object.pathfinder.exclude",
            BooleanOperation::Divide => "object.pathfinder.divide",
            BooleanOperation::Trim => "object.pathfinder.trim",
            BooleanOperation::Merge => "object.pathfinder.merge",
            BooleanOperation::Crop => "object.pathfinder.crop",
            BooleanOperation::Outline => "object.pathfinder.outline",
            BooleanOperation::MinusBack => "object.pathfinder.minusBack",
            BooleanOperation::SubtractAll => "object.pathfinder.minusFront",
        };
        self.select_nodes(&vc_ids)?;
        let first_new_shape_id = self.doc.next_shape_id;
        if let Err(error) = self.session.execute(command_id, &json!({"ids": vc_ids})) {
            // VectorCraft treats a mathematically empty boolean result as an error. For a cut
            // document, the corresponding result is simply no output shapes, so remove the inputs
            // in the same session rather than leaving the source shapes behind.
            if error.to_string().contains("produced an empty result") {
                let node_ids = vc_ids.iter().map(|id| id.0).collect::<Vec<_>>();
                self.session
                    .execute("edit.clear", &json!({"ids": node_ids}))
                    .map_err(|clear_error| {
                        EngineError::Invalid(format!("{command}: {clear_error}"))
                    })?;
            } else {
                return Err(EngineError::Invalid(format!("{command}: {error}")));
            }
        }
        // The result keeps the backmost input's operation (the first id of the
        // back-to-front stack; `shape.pathfinder` normalizes to paint order first).
        // Read the style before the session edit: the inputs are gone afterwards.
        let backmost_kind = ids
            .first()
            .copied()
            .and_then(|id| document::op_of_style(document::style_of_shape(&self.doc, id)));
        self.sync_doc_from_session()?;
        let result_ids: Vec<u64> = self
            .doc
            .shapes()
            .filter_map(|shape| {
                (shape.id >= first_new_shape_id && !unique_ids.contains(&shape.id))
                    .then_some(shape.id)
            })
            .collect();
        // The contours are new ones, so the numbers of hidden contours mean nothing any more.
        for id in &result_ids {
            if let Some(shape) = self.doc.get_shape_mut(*id) {
                shape.production.hidden_contours.clear();
            }
        }
        if let Some(kind) = backmost_kind {
            for op in self.doc.operations.iter_mut() {
                op.members.retain(|m| !result_ids.contains(m));
            }
            let op_id = document::ensure_operation(&mut self.doc, kind, Default::default());
            document::op_add_members(&mut self.doc, op_id, &result_ids);
        }
        Ok(Effect::ShapesAdded { ids: result_ids })
    }

    fn duplicate_shapes(
        &mut self,
        ids: &[u64],
        dx_mm: f64,
        dy_mm: f64,
    ) -> Result<Effect, EngineError> {
        const NAME: &str = "shapes.duplicate";
        if !(dx_mm.abs() <= 100_000.0 && dy_mm.abs() <= 100_000.0) {
            return Err(EngineError::Invalid(format!(
                "{NAME}: dx_mm and dy_mm must be finite and within ±100000"
            )));
        }
        let source_ids = self.selected_shape_ids(ids, NAME)?;
        let shift = if dx_mm == 0.0 && dy_mm == 0.0 {
            kurbo::Affine::IDENTITY
        } else {
            kurbo::Affine::translate((dx_mm, dy_mm))
        };
        self.add_shape_replicas(&source_ids, &[shift], MAX_REPLICATED_SHAPES, NAME)
    }

    /// The selection for a replicate command (back-to-front shape ids), with its combined bounds.
    fn replication_source(
        &self,
        ids: &[u64],
        gap_mm: f64,
        command: &str,
    ) -> Result<(Vec<u64>, kurbo::Rect), EngineError> {
        if !(gap_mm.is_finite() && gap_mm >= 0.0) {
            return Err(EngineError::Invalid(format!(
                "{command}: gap {gap_mm} mm is not a finite non-negative distance"
            )));
        }
        let source_ids = self.selected_shape_ids(ids, command)?;
        let bounds = source_ids
            .iter()
            .filter_map(|id| self.doc.get_shape(*id))
            .filter_map(|shape| stencilcraft_geom::bounds_of_shape(&shape.path))
            .reduce(|a, b| a.union(b))
            .ok_or_else(|| EngineError::Invalid(format!("{command}: selection has no bounds")))?;
        Ok((source_ids, bounds))
    }

    /// Clones every source shape under every transform as one atomic edit, preserving
    /// production metadata, live text, source layer, and unlocked operation memberships.
    /// Attached pairs copied together receive a fresh attach group per replica; a single
    /// member copied out of an attach group is detached from the original.
    pub(crate) fn add_shape_replicas(
        &mut self,
        source_ids: &[u64],
        transforms: &[kurbo::Affine],
        max_copies: usize,
        command: &str,
    ) -> Result<Effect, EngineError> {
        let total = source_ids.len().saturating_mul(transforms.len());
        if total > max_copies {
            return Err(EngineError::Invalid(format!(
                "{command}: would add {total} shapes, more than the {max_copies} limit"
            )));
        }
        if total == 0 {
            return Ok(Effect::ShapesAdded { ids: Vec::new() });
        }
        let next_after = self
            .doc
            .next_shape_id
            .checked_add(total as u64)
            .ok_or_else(|| EngineError::Internal("shape ids exhausted".to_string()))?;

        struct SourceCopy {
            shape: stencilcraft_doc::Shape,
            layer: Option<usize>,
            op_ids: Vec<u64>,
        }

        let mut sources = Vec::with_capacity(source_ids.len());
        let mut attach_counts: BTreeMap<u64, usize> = BTreeMap::new();
        for &id in source_ids {
            let mut shape = self
                .doc
                .get_shape(id)
                .ok_or_else(|| EngineError::Invalid(format!("{command}: no shape has id {id}")))?
                .clone();
            // Normalize once per source. If a font is unavailable, keep the
            // stored spec and outlines so copying still works offline.
            if shape.text.is_some()
                && let Ok(spec) = text::current_spec(self, id, command)
            {
                shape.text = Some(Box::new(spec));
            }
            if let Some(attach) = shape.production.attach {
                *attach_counts.entry(attach).or_insert(0) += 1;
            }
            let layer = self.doc.layer_of_shape(id);
            let op_ids = self
                .doc
                .operations
                .iter()
                .filter(|op| op.members.contains(&id))
                .map(|op| op.id)
                .collect();
            sources.push(SourceCopy {
                shape,
                layer,
                op_ids,
            });
        }

        // Precompute and validate all transformed geometry before mutating the document.
        let mut transformed_paths = Vec::with_capacity(total);
        for &transform in transforms {
            for source in &sources {
                let path = transform_path(&source.shape.path, transform);
                // VectorCraft stores points; the copy must stay finite in both units.
                let finite = transform_path(&path, kurbo::Affine::scale(POINTS_PER_MM))
                    .elements()
                    .iter()
                    .chain(path.elements())
                    .all(path_element_is_finite);
                if !finite {
                    return Err(EngineError::Invalid(format!(
                        "{command}: a copy lands outside the finite coordinate range"
                    )));
                }
                transformed_paths.push(path);
            }
        }

        // Allocate fresh attach group ids for attached pairs/groups replicated together.
        let mut free_attach_ids = production::free_attach_ids(&self.doc);
        let shared_attaches: Vec<u64> = attach_counts
            .iter()
            .filter_map(|(&group, &count)| (count >= 2).then_some(group))
            .collect();
        let mut replica_attaches: Vec<BTreeMap<u64, u64>> = Vec::with_capacity(transforms.len());
        for _ in transforms {
            let mut remap = BTreeMap::new();
            for &group in &shared_attaches {
                let next_attach = free_attach_ids
                    .next()
                    .ok_or_else(|| EngineError::Internal("attach group ids exhausted".into()))?;
                remap.insert(group, next_attach);
            }
            replica_attaches.push(remap);
        }

        // Resolve destination operations: unlocked source operations keep their copies;
        // locked source operations route copies to an unlocked fallback (never mutating
        // a locked operation, matching `clipboard.paste`).
        let source_op_ids: BTreeSet<u64> = sources
            .iter()
            .flat_map(|s| s.op_ids.iter().copied())
            .collect();
        let referenced_ops: Vec<stencilcraft_doc::Operation> = self
            .doc
            .operations
            .iter()
            .filter(|op| source_op_ids.contains(&op.id))
            .cloned()
            .collect();
        let mut taken: BTreeSet<u64> = referenced_ops
            .iter()
            .filter(|op| !op.locked)
            .map(|op| op.id)
            .collect();
        let mut op_map: BTreeMap<u64, u64> = BTreeMap::new();
        for op in &referenced_ops {
            if !op.locked {
                op_map.insert(op.id, op.id);
            } else {
                let target = document::fallback_operation_for_paste(&mut self.doc, op, &taken);
                taken.insert(target);
                op_map.insert(op.id, target);
            }
        }

        // Resolve destination layers (source layer if writable, else top writable layer).
        let fallback_layer = self
            .doc
            .layers
            .iter()
            .rposition(|layer| layer.visible && layer.takes_new_shapes())
            .or_else(|| {
                self.doc
                    .layers
                    .iter()
                    .rposition(|layer| layer.takes_new_shapes())
            });
        let needs_new_layer = sources.iter().any(|s| {
            !s.layer
                .and_then(|idx| self.doc.layers.get(idx))
                .is_some_and(|layer| layer.takes_new_shapes())
                && fallback_layer.is_none()
        });
        let fallback_layer = if needs_new_layer {
            let idx = self.doc.layers.len();
            self.doc
                .layers
                .push(stencilcraft_doc::Layer::new("Layer".to_string()));
            idx
        } else {
            fallback_layer.unwrap_or(0)
        };

        let mut next_id = self.doc.next_shape_id;
        let mut new_ids = Vec::with_capacity(total);
        let mut paths = transformed_paths.into_iter();
        for (attach_remap, &transform) in replica_attaches.iter().zip(transforms) {
            for source in &sources {
                let path = paths
                    .next()
                    .ok_or_else(|| EngineError::Internal(format!("{command}: missing path")))?;
                let id = next_id;
                next_id += 1;
                let mut copy = source.shape.clone();
                copy.id = id;
                copy.path = path;
                if let Some(spec) = copy.text.as_deref_mut() {
                    text::transform_spec(spec, transform);
                }
                copy.locked = false;
                copy.production.attach = source
                    .shape
                    .production
                    .attach
                    .and_then(|group| attach_remap.get(&group).copied());
                let target_layer = source
                    .layer
                    .filter(|&idx| {
                        self.doc
                            .layers
                            .get(idx)
                            .is_some_and(|layer| layer.takes_new_shapes())
                    })
                    .unwrap_or(fallback_layer);
                self.doc.shapes.push(copy);
                if let Some(layer) = self.doc.layers.get_mut(target_layer) {
                    layer.members.push(id);
                }
                for src_op_id in &source.op_ids {
                    if let Some(&target_op_id) = op_map.get(src_op_id) {
                        document::op_add_members(&mut self.doc, target_op_id, &[id]);
                    }
                }
                new_ids.push(id);
            }
        }
        self.doc.next_shape_id = next_after;
        Ok(Effect::ShapesAdded { ids: new_ids })
    }

    /// Adds derived `(path, style)` outlines under every transform (used by `shapes.offset`).
    fn add_replicas(
        &mut self,
        shapes: &[(BezPath, CutStyle)],
        transforms: &[kurbo::Affine],
        command: &str,
    ) -> Result<Effect, EngineError> {
        let total = shapes.len().saturating_mul(transforms.len());
        if total > MAX_REPLICATED_SHAPES {
            return Err(EngineError::Invalid(format!(
                "{command}: would add {total} shapes, more than the {MAX_REPLICATED_SHAPES} limit"
            )));
        }
        let mut copies = Vec::with_capacity(total);
        for transform in transforms {
            for (path, style) in shapes {
                let copy = transform_path(path, *transform);
                // VectorCraft stores points; the copy must stay finite in both units.
                let finite = transform_path(&copy, kurbo::Affine::scale(POINTS_PER_MM))
                    .elements()
                    .iter()
                    .chain(copy.elements())
                    .all(path_element_is_finite);
                if !finite {
                    return Err(EngineError::Invalid(format!(
                        "{command}: a copy lands outside the finite coordinate range"
                    )));
                }
                copies.push((copy, *style));
            }
        }
        let ids = self.vector_add_paths(copies, command)?;
        Ok(Effect::ShapesAdded { ids })
    }

    /// Unique, existing shape ids from back to front.
    fn selected_shape_ids(&self, ids: &[u64], command: &str) -> Result<Vec<u64>, EngineError> {
        if ids.is_empty()
            || std::collections::BTreeSet::from_iter(ids.iter().copied()).len() != ids.len()
        {
            return Err(EngineError::Invalid(format!(
                "{command}: expected one or more unique shape ids"
            )));
        }
        let ordered = document::back_to_front(&self.doc, ids.iter().copied());
        if ordered.len() != ids.len() {
            let missing = ids
                .iter()
                .find(|id| self.doc.get_shape(**id).is_none())
                .copied()
                .unwrap_or_default();
            return Err(EngineError::Invalid(format!(
                "{command}: no shape has id {missing}"
            )));
        }
        Ok(ordered)
    }

    /// Unique, existing shapes from back to front.
    fn selected_shapes(
        &self,
        ids: &[u64],
        command: &str,
    ) -> Result<Vec<(BezPath, CutStyle)>, EngineError> {
        let ordered = self.selected_shape_ids(ids, command)?;
        Ok(ordered
            .into_iter()
            .filter_map(|id| self.doc.get_shape(id))
            .map(|shape| {
                (
                    shape.path.clone(),
                    document::style_of_shape(&self.doc, shape.id),
                )
            })
            .collect())
    }

    fn remove_shapes(&mut self, ids: &[u64], command: &str) -> Result<Effect, EngineError> {
        if ids.is_empty()
            || std::collections::BTreeSet::from_iter(ids.iter().copied()).len() != ids.len()
        {
            return Err(EngineError::Invalid(format!(
                "{command}: expected one or more unique shape ids"
            )));
        }
        for id in ids {
            if self.doc.get_shape(*id).is_none() {
                return Err(EngineError::Invalid(format!(
                    "{command}: no shape has id {id}"
                )));
            }
        }
        let ids: std::collections::BTreeSet<u64> = ids.iter().copied().collect();
        let ordered_ids = self
            .doc
            .shapes()
            .filter_map(|shape| ids.contains(&shape.id).then_some(shape.id))
            .collect::<Vec<_>>();
        let node_ids = ordered_ids
            .iter()
            .map(|id| self.node_for_shape(*id, command))
            .collect::<Result<Vec<_>, _>>()?;
        self.select_nodes(&node_ids)?;
        let value = node_ids.iter().map(|id| id.0).collect::<Vec<_>>();
        self.session
            .execute("edit.clear", &json!({"ids": value}))
            .map_err(|error| EngineError::Invalid(format!("{command}: {error}")))?;
        self.sync_doc_from_session()?;
        if ordered_ids.len() == 1 {
            Ok(Effect::ShapeRemoved { id: ordered_ids[0] })
        } else {
            Ok(Effect::ShapesRemoved { ids: ordered_ids })
        }
    }

    fn shape_bounds(&self, id: u64, command: &str) -> Result<kurbo::Rect, EngineError> {
        self.doc
            .get_shape(id)
            .and_then(stencilcraft_doc::Shape::bounds)
            .ok_or_else(|| EngineError::Invalid(format!("{command}: shape {id} has no bounds")))
    }

    fn vector_transform(
        &mut self,
        ids: &[u64],
        transform: kurbo::Affine,
        command: &str,
    ) -> Result<Effect, EngineError> {
        let nodes = ids
            .iter()
            .map(|id| self.node_for_shape(*id, command))
            .collect::<Result<Vec<_>, _>>()?;
        if ids.is_empty() {
            return Err(EngineError::Invalid(format!(
                "{command}: select at least one shape"
            )));
        }
        // Point-space coordinates use the same affine as millimetres because the unit scaling
        // cancels around every point; scale only the translation terms.
        let [a, b, c, d, e, f] = transform.as_coeffs();
        // Linear terms remain dimensionless; translation and stored geometry are converted
        // between StencilCraft millimetres and VectorCraft points.
        let params = json!({"ids": nodes.iter().map(|id| id.0).collect::<Vec<_>>(), "matrix": [a, b, c, d, e * POINTS_PER_MM, f * POINTS_PER_MM]});
        self.session
            .execute("object.transform", &params)
            .map_err(|error| EngineError::Invalid(format!("{command}: {error}")))?;
        self.sync_doc_from_session()?;
        Ok(Effect::ShapeTransformed {
            id: ids.first().copied().unwrap_or_default(),
        })
    }

    fn vector_align(
        &mut self,
        ids: &[u64],
        alignment: Alignment,
        to_board: bool,
    ) -> Result<Effect, EngineError> {
        let nodes = ids
            .iter()
            .map(|id| self.node_for_shape(*id, "shapes.align"))
            .collect::<Result<Vec<_>, _>>()?;
        let direction = match alignment {
            Alignment::Left => (Some("left"), None),
            Alignment::HorizontalCenter => (Some("center"), None),
            Alignment::Right => (Some("right"), None),
            Alignment::Top => (None, Some("top")),
            Alignment::VerticalCenter => (None, Some("center")),
            Alignment::Bottom => (None, Some("bottom")),
            Alignment::Center => (Some("center"), Some("center")),
        };
        self.select_nodes(&nodes)?;
        let mut params =
            json!({"to": if to_board {"artboard"} else {"selection"}, "bounds": "geometric"});
        if let Some(horizontal) = direction.0 {
            params["horizontal"] = json!(horizontal);
        }
        if let Some(vertical) = direction.1 {
            params["vertical"] = json!(vertical);
        }
        self.session
            .execute("object.align", &params)
            .map_err(|error| EngineError::Invalid(format!("shapes.align: {error}")))?;
        self.sync_doc_from_session()?;
        Ok(Effect::ShapeTransformed {
            id: ids.first().copied().unwrap_or_default(),
        })
    }

    fn vector_distribute(
        &mut self,
        ids: &[u64],
        axis: DistributionAxis,
    ) -> Result<Effect, EngineError> {
        let nodes = ids
            .iter()
            .map(|id| self.node_for_shape(*id, "shapes.distribute"))
            .collect::<Result<Vec<_>, _>>()?;
        self.select_nodes(&nodes)?;
        let axis_name = match axis {
            DistributionAxis::Horizontal => "horizontal",
            DistributionAxis::Vertical => "vertical",
        };
        let params = json!({"axis": axis_name, "bounds": "geometric"});
        self.session
            .execute("object.distributeSpacing", &params)
            .map_err(|error| EngineError::Invalid(format!("shapes.distribute: {error}")))?;
        self.sync_doc_from_session()?;
        Ok(Effect::ShapeTransformed {
            id: ids.first().copied().unwrap_or_default(),
        })
    }

    fn vector_distribute_anchors(
        &mut self,
        ids: &[u64],
        anchor: DistributionAnchor,
    ) -> Result<Effect, EngineError> {
        const NAME: &str = "shapes.distribute-anchors";
        let nodes = ids
            .iter()
            .map(|id| self.node_for_shape(*id, NAME))
            .collect::<Result<Vec<_>, _>>()?;
        let (axis, position) = match anchor {
            DistributionAnchor::Left => ("horizontal", "left"),
            DistributionAnchor::HorizontalCenter => ("horizontal", "center"),
            DistributionAnchor::Right => ("horizontal", "right"),
            DistributionAnchor::Top => ("vertical", "top"),
            DistributionAnchor::VerticalCenter => ("vertical", "center"),
            DistributionAnchor::Bottom => ("vertical", "bottom"),
        };
        self.select_nodes(&nodes)?;
        let mut params = json!({"to": "selection", "bounds": "geometric"});
        params[axis] = json!(position);
        self.session
            .execute("object.distribute", &params)
            .map_err(invalid(NAME))?;
        self.sync_doc_from_session()?;
        Ok(Effect::ShapeTransformed {
            id: ids.first().copied().unwrap_or_default(),
        })
    }

    fn vector_add_primitive(
        &mut self,
        primitive: &str,
        params: &serde_json::Value,
        style: CutStyle,
        command: &str,
    ) -> Result<Effect, EngineError> {
        let layer_index = self.top_layer_for_style(style, command)?;
        let layer_id = self.layer_nodes.get(layer_index).copied().ok_or_else(|| {
            EngineError::Internal(format!("{command}: missing VectorCraft layer mapping"))
        })?;
        self.session
            .execute("layer.setCurrent", &json!({"id": layer_id.0}))
            .map_err(|error| EngineError::Invalid(format!("{command}: {error}")))?;
        let created = self
            .session
            .execute(primitive, params)
            .map_err(|error| EngineError::Invalid(format!("{command}: {error}")))?;
        let node_id = created["id"].as_u64().ok_or_else(|| {
            EngineError::Internal(format!("{command}: VectorCraft returned no node id"))
        })?;
        let color = match style {
            CutStyle::Cut => "#000000",
            CutStyle::Engrave => "#c02020",
        };
        self.session
            .execute("paint.setFill", &json!({"ids": [node_id], "color": color}))
            .map_err(|error| EngineError::Invalid(format!("{command}: {error}")))?;
        self.sync_doc_from_session()?;
        let id = self.node_shapes.get(&node_id).copied().ok_or_else(|| {
            EngineError::Internal(format!("{command}: created shape was not synchronized"))
        })?;
        Ok(Effect::ShapeAdded { id })
    }

    fn add_vector_layer(
        &mut self,
        name: &str,
        operation: Option<stencilcraft_doc::OperationKind>,
        command: &str,
    ) -> Result<(), EngineError> {
        let created = self
            .session
            .execute("layer.new", &json!({"name": name}))
            .map_err(|error| EngineError::Invalid(format!("{command}: {error}")))?;
        let node_id = created["id"].as_u64().ok_or_else(|| {
            EngineError::Internal(format!("{command}: VectorCraft returned no layer id"))
        })?;
        let position = self
            .session
            .active()
            .and_then(|state| {
                state
                    .doc
                    .layers
                    .iter()
                    .position(|layer| layer.id.0 == node_id)
            })
            .ok_or_else(|| EngineError::Internal(format!("{command}: new layer is missing")))?;
        if position > self.doc.layers.len() || position > self.layer_nodes.len() {
            return Err(EngineError::Internal(format!(
                "{command}: VectorCraft layer order is inconsistent"
            )));
        }
        self.doc
            .layers
            .insert(position, stencilcraft_doc::Layer::new(name));
        if let Some(kind) = operation {
            let id = self.doc.next_operation_id();
            self.doc.operations.push(stencilcraft_doc::Operation {
                id,
                name: name.to_string(),
                kind,
                settings: Default::default(),
                color: None,
                visible: true,
                locked: false,
                members: Vec::new(),
                icon: None,
            });
        }
        self.layer_nodes.insert(position, NodeId(node_id));
        for layer_index in self.node_layers.values_mut() {
            if *layer_index >= position {
                *layer_index += 1;
            }
        }
        Ok(())
    }

    fn import_artwork(&mut self, source: Document) -> Result<Effect, EngineError> {
        use stencilcraft_doc::{Group, GroupChild};
        const NAME: &str = "shape.import-artwork";
        source.validate().map_err(invalid(NAME))?;
        if source.shapes.is_empty() {
            return Err(EngineError::Invalid(format!("{NAME}: no vector artwork")));
        }
        let next_group = self
            .doc
            .groups
            .iter()
            .map(|g| g.id)
            .max()
            .unwrap_or(0)
            .checked_add(1)
            .ok_or_else(|| EngineError::Invalid(format!("{NAME}: group ids exhausted")))?;
        let group_ids: BTreeMap<u64, u64> = source
            .groups
            .iter()
            .enumerate()
            .map(|(index, group)| {
                next_group
                    .checked_add(index as u64)
                    .map(|id| (group.id, id))
                    .ok_or_else(|| EngineError::Invalid(format!("{NAME}: group ids exhausted")))
            })
            .collect::<Result<_, _>>()?;
        let paths: Vec<_> = source
            .shapes
            .iter()
            .map(|shape| {
                (
                    shape.path.clone(),
                    document::style_of_shape(&source, shape.id),
                )
            })
            .collect();
        let ids = self.vector_add_paths(paths, NAME)?;
        let shape_ids: BTreeMap<u64, u64> = source
            .shapes
            .iter()
            .zip(&ids)
            .map(|(shape, &id)| (shape.id, id))
            .collect();
        for (shape, &id) in source.shapes.iter().zip(&ids) {
            if let Some(copy) = self.doc.get_shape_mut(id) {
                // Preserve artwork paint, not arbitrary source device settings.
                copy.production.stroke_width_mm = shape.production.stroke_width_mm;
                copy.production.line_color = shape.production.line_color.clone();
                copy.production.fill_color = shape.production.fill_color.clone();
            }
        }
        for group in source.groups {
            let children = group
                .children
                .into_iter()
                .filter_map(|child| match child {
                    GroupChild::Shape(id) => shape_ids.get(&id).copied().map(GroupChild::Shape),
                    GroupChild::Group(id) => group_ids.get(&id).copied().map(GroupChild::Group),
                })
                .collect();
            self.doc.groups.push(Group {
                id: group_ids[&group.id],
                name: group.name,
                children,
            });
        }
        self.doc.validate().map_err(invalid(NAME))?;
        Ok(Effect::ShapesAdded { ids })
    }

    fn vector_add_paths(
        &mut self,
        shapes: Vec<(BezPath, CutStyle)>,
        command: &str,
    ) -> Result<Vec<u64>, EngineError> {
        for (_, style) in &shapes {
            self.top_layer_for_style(*style, command)?;
        }

        let first_shape_id = self.doc.next_shape_id;
        let mut node_ids = Vec::with_capacity(shapes.len());
        for (path, style) in shapes.iter() {
            let _kind = document::op_of_style(*style)
                .ok_or_else(|| EngineError::Internal(format!("{command}: unknown style")))?;
            let layer_index = self
                .doc
                .layers
                .iter()
                .rposition(|layer| layer.takes_new_shapes())
                .ok_or_else(|| EngineError::Internal(format!("{command}: no unlocked layer")))?;
            let layer_id = self.layer_nodes.get(layer_index).copied().ok_or_else(|| {
                EngineError::Internal(format!("{command}: missing VectorCraft layer mapping"))
            })?;
            self.session
                .execute("layer.setCurrent", &json!({"id": layer_id.0}))
                .map_err(|error| EngineError::Invalid(format!("{command}: {error}")))?;
            let path_points = transform_path(path, kurbo::Affine::scale(POINTS_PER_MM));
            let path_data = craft_svg::write::path_data(&path_points);
            let created = self
                .session
                .execute("path.create", &json!({"d": path_data, "closed": false}))
                .map_err(|error| EngineError::Invalid(format!("{command}: {error}")))?;
            let node_id = created["id"].as_u64().ok_or_else(|| {
                EngineError::Internal(format!("{command}: VectorCraft returned no node id"))
            })?;
            let color = match style {
                CutStyle::Cut => "#000000",
                CutStyle::Engrave => "#c02020",
            };
            self.session
                .execute("paint.setFill", &json!({"ids": [node_id], "color": color}))
                .map_err(|error| EngineError::Invalid(format!("{command}: {error}")))?;
            node_ids.push(NodeId(node_id));
        }
        self.sync_doc_from_session()?;
        let mut remapped_shapes = self.shape_nodes.clone();
        for node_id in &node_ids {
            if let Some(old_id) = self.node_shapes.get(&node_id.0) {
                remapped_shapes.remove(old_id);
            }
        }
        // Rename old ids to first_shape_id + offset in two phases so overlapping
        // old/new id ranges cannot collide mid-rename.
        const PHASE: u64 = 1 << 62;
        let renames: Vec<(u64, u64, &BezPath)> = node_ids
            .iter()
            .zip(shapes.iter())
            .enumerate()
            .map(|(offset, (node_id, (path, _)))| {
                let old_id = self.node_shapes.get(&node_id.0).copied().ok_or_else(|| {
                    EngineError::Internal(format!("{command}: created path was not synchronized"))
                })?;
                Ok((old_id, first_shape_id + offset as u64, path))
            })
            .collect::<Result<Vec<_>, EngineError>>()?;
        for (old_id, new_id, path) in &renames {
            let shape = self
                .doc
                .shapes
                .iter_mut()
                .find(|shape| shape.id == *old_id)
                .ok_or_else(|| {
                    EngineError::Internal(format!(
                        "{command}: synchronized shape {old_id} is missing"
                    ))
                })?;
            shape.id = PHASE + new_id;
            shape.path = (*path).clone();
        }
        for (old_id, new_id, _) in &renames {
            for layer in &mut self.doc.layers {
                for m in &mut layer.members {
                    if *m == *old_id {
                        *m = PHASE + new_id;
                    }
                }
            }
            for op in &mut self.doc.operations {
                for m in &mut op.members {
                    if *m == *old_id {
                        *m = PHASE + new_id;
                    }
                }
            }
        }
        for shape in &mut self.doc.shapes {
            if shape.id >= PHASE {
                shape.id -= PHASE;
            }
        }
        for layer in &mut self.doc.layers {
            for m in &mut layer.members {
                if *m >= PHASE {
                    *m -= PHASE;
                }
            }
        }
        for op in &mut self.doc.operations {
            for m in &mut op.members {
                if *m >= PHASE {
                    *m -= PHASE;
                }
            }
        }
        for (offset, (node_id, _)) in node_ids.iter().zip(shapes.iter()).enumerate() {
            remapped_shapes.insert(first_shape_id + offset as u64, node_id.0);
        }
        self.shape_nodes = remapped_shapes.clone();
        self.node_shapes = remapped_shapes
            .into_iter()
            .map(|(shape_id, node_id)| (node_id, shape_id))
            .collect();
        // New shapes are appended in input (id) order; existing shapes keep their
        // document order.
        let mut existing: Vec<_> = self
            .doc
            .shapes
            .iter()
            .filter(|s| s.id < first_shape_id)
            .cloned()
            .collect();
        let mut added: Vec<_> = self
            .doc
            .shapes
            .iter()
            .filter(|s| s.id >= first_shape_id)
            .cloned()
            .collect();
        added.sort_by_key(|s| s.id);
        existing.extend(added);
        self.doc.shapes = existing;
        let order: std::collections::BTreeMap<u64, usize> = self
            .doc
            .shapes
            .iter()
            .enumerate()
            .map(|(i, s)| (s.id, i))
            .collect();
        for layer in &mut self.doc.layers {
            layer
                .members
                .sort_by_key(|id| order.get(id).copied().unwrap_or(usize::MAX));
        }
        node_ids
            .into_iter()
            .map(|node_id| {
                self.node_shapes.get(&node_id.0).copied().ok_or_else(|| {
                    EngineError::Internal(format!("{command}: created path was not synchronized"))
                })
            })
            .collect()
    }

    fn node_for_shape(&self, id: u64, command: &str) -> Result<NodeId, EngineError> {
        self.shape_nodes
            .get(&id)
            .copied()
            .map(NodeId)
            .ok_or_else(|| EngineError::Invalid(format!("{command}: no shape has id {id}")))
    }

    fn select_nodes(&mut self, ids: &[NodeId]) -> Result<(), EngineError> {
        let ids = ids.iter().map(|id| id.0).collect::<Vec<_>>();
        self.session
            .execute("select.set", &json!({"ids": ids}))
            .map(|_| ())
            .map_err(|error| EngineError::Internal(error.to_string()))
    }

    fn sync_session_from_doc(&mut self) {
        let mut vdoc = vectorcraft_engine::doc::Document::new(
            self.doc.board.width_mm * POINTS_PER_MM,
            self.doc.board.height_mm * POINTS_PER_MM,
        );
        vdoc.layers.clear();
        self.shape_nodes.clear();
        self.node_shapes.clear();
        self.node_layers.clear();
        self.layer_nodes.clear();
        for (layer_index, layer) in self.doc.layers.iter().enumerate() {
            let layer_id = vdoc.add_layer(Some(&layer.name));
            self.layer_nodes.push(layer_id);
            let mut layer_children = Vec::with_capacity(layer.members.len());
            for member in &layer.members {
                let Some(shape) = self.doc.get_shape(*member) else {
                    continue;
                };
                let node_id = vdoc.alloc_id();
                let engrave = self
                    .doc
                    .operation_of_shape(*member)
                    .is_some_and(|o| o.kind == stencilcraft_doc::OperationKind::Engrave);
                let fill = FillLayer::new(Paint::solid(if engrave {
                    Color::rgb8(0xc0, 0x20, 0x20)
                } else {
                    Color::BLACK
                }));
                let path = transform_path(&shape.path, kurbo::Affine::scale(POINTS_PER_MM));
                let mut node = Node::path(
                    node_id,
                    PathData::from_bezpath(&path),
                    Appearance {
                        items: vec![AppearanceItem::Fill(fill)],
                        ..Appearance::default()
                    },
                );
                node.name = Some(format!("shape-{}", shape.id));
                self.shape_nodes.insert(shape.id, node_id.0);
                self.node_shapes.insert(node_id.0, shape.id);
                self.node_layers.insert(node_id.0, layer_index);
                layer_children.push(Arc::new(node));
            }
            if let Some(layer_node) = vdoc.node_mut(layer_id) {
                layer_node.visible = layer.visible;
                if let NodeKind::Layer { children, .. } = &mut layer_node.kind {
                    *children = layer_children;
                }
            }
        }
        vdoc.fix_next_id();
        let mut session = VectorCraftSession::new();
        session.add_document(vdoc, None);
        self.session = session;
    }

    fn sync_doc_from_session(&mut self) -> Result<(), EngineError> {
        let state = self.session.active().ok_or_else(|| {
            EngineError::Internal("VectorCraft session lost its active document".to_string())
        })?;
        let vector_doc = &state.doc;
        let mut paths = Vec::new();
        for (layer_index, layer) in vector_doc.layers.iter().enumerate() {
            collect_vector_paths(layer, layer_index, &mut paths);
        }

        let old_shapes: BTreeMap<u64, stencilcraft_doc::Shape> = self
            .doc
            .shapes()
            .map(|shape| (shape.id, shape.clone()))
            .collect();
        let mut updated = self.doc.clone();
        for layer in &mut updated.layers {
            layer.members.clear();
        }
        updated.shapes.clear();
        let mut active_nodes = BTreeMap::new();
        let mut new_shapes = Vec::with_capacity(paths.len());
        for (node_id, path, layer_index, inferred_style, source_name) in paths {
            let existing_shape_id = self.node_shapes.get(&node_id.0).copied();
            let source_shape = source_name
                .as_deref()
                .and_then(|name| name.strip_prefix("shape-"))
                .and_then(|id| id.parse::<u64>().ok())
                .and_then(|id| old_shapes.get(&id))
                .or_else(|| existing_shape_id.and_then(|id| old_shapes.get(&id)));
            let flags = source_shape.map_or((false, false), |shape| (shape.hidden, shape.locked));
            let production = source_shape
                .map(|shape| shape.production.clone())
                .unwrap_or_default();
            let known_id = existing_shape_id.filter(|id| old_shapes.contains_key(id));
            // A shape the document knows stays in the operations the user put it in, whatever
            // their kind and number. Only a new one needs an operation.
            let operation = if known_id.is_some() {
                None
            } else {
                let style = source_shape
                    .map(|shape| document::style_of_shape(&self.doc, shape.id))
                    .unwrap_or(inferred_style);
                document::op_of_style(style)
            };
            let shape_id = if let Some(id) = known_id {
                id
            } else {
                let id = updated.next_shape_id;
                updated.next_shape_id = updated
                    .next_shape_id
                    .checked_add(1)
                    .ok_or_else(|| EngineError::Internal("shape ids exhausted".to_string()))?;
                id
            };
            // Geometry lands on the VectorCraft layer it was drawn on.
            let target_layer = layer_index.min(updated.layers.len().saturating_sub(1));
            new_shapes.push((
                target_layer,
                operation,
                stencilcraft_doc::Shape {
                    hidden: flags.0,
                    locked: flags.1,
                    production,
                    id: shape_id,
                    path: snap_mm_path(&transform_path(
                        &path,
                        kurbo::Affine::scale(1.0 / POINTS_PER_MM),
                    )),
                    // Live text rides along; `text.edit` works out the edit made since.
                    text: source_shape.and_then(|shape| shape.text.clone()),
                },
            ));
            active_nodes.insert(shape_id, node_id.0);
            self.node_shapes.insert(node_id.0, shape_id);
        }
        for (layer_index, kind, shape) in new_shapes {
            let id = shape.id;
            document::add_members(&mut updated, layer_index, &[id]);
            if let Some(kind) = kind {
                let op_id = document::ensure_operation(&mut updated, kind, Default::default());
                document::op_add_members(&mut updated, op_id, &[id]);
            }
            updated.shapes.push(shape);
        }
        // Any geometry the session removed is gone from the operations too. Without this
        // the document keeps dangling members, which `validate` rejects, so the next
        // document command (deleting the operation itself included) fails.
        updated.prune_members();
        updated.groups = updated.pruned_groups();
        self.shape_nodes = active_nodes
            .iter()
            .map(|(shape_id, node_id)| (*shape_id, *node_id))
            .collect();
        self.node_shapes = active_nodes
            .iter()
            .map(|(shape_id, node_id)| (*node_id, *shape_id))
            .collect();
        self.node_layers.clear();
        for (layer_index, layer) in updated.layers.iter().enumerate() {
            for member in &layer.members {
                if let Some(node_id) = self.shape_nodes.get(member) {
                    self.node_layers.insert(*node_id, layer_index);
                }
            }
        }
        self.doc = updated;
        Ok(())
    }

    fn top_layer_for_style(
        &mut self,
        style: CutStyle,
        command: &str,
    ) -> Result<usize, EngineError> {
        let kind = document::op_of_style(style)
            .ok_or_else(|| EngineError::Internal(format!("{command}: unknown style")))?;
        // Ensure the matching operation exists; the geometry layer is the top unlocked
        // one (creating a named layer for it keeps the canvas structure readable).
        document::ensure_operation(&mut self.doc, kind, Default::default());
        if let Some(index) = self
            .doc
            .layers
            .iter()
            .rposition(|layer| layer.takes_new_shapes())
        {
            return Ok(index);
        }
        self.add_vector_layer(kind.kind_name(), None, command)?;
        self.doc
            .layers
            .iter()
            .rposition(|layer| layer.takes_new_shapes())
            .ok_or_else(|| EngineError::Internal(format!("{command}: missing new style layer")))
    }

    fn capture_history_entry(&self, vectorcraft: bool, rebuild_session: bool) -> HistoryEntry {
        HistoryEntry {
            snapshot: self.doc.clone(),
            mappings: MappingSnapshot {
                instance_id: self.instance_id,
                shape_nodes: self.shape_nodes.clone(),
                node_shapes: self.node_shapes.clone(),
                node_layers: self.node_layers.clone(),
                layer_nodes: self.layer_nodes.clone(),
            },
            vectorcraft,
            rebuild_session,
            label: String::new(),
        }
    }

    fn restore_mappings(&mut self, mappings: MappingSnapshot) {
        self.instance_id = mappings.instance_id;
        self.shape_nodes = mappings.shape_nodes;
        self.node_shapes = mappings.node_shapes;
        self.node_layers = mappings.node_layers;
        self.layer_nodes = mappings.layer_nodes;
    }

    fn restore_history_entry(&mut self, entry: &HistoryEntry) {
        self.doc = entry.snapshot.clone();
        self.restore_mappings(entry.mappings.clone());
        if entry.rebuild_session {
            self.sync_session_from_doc();
            self.history.rebase_to_snapshots();
        }
    }

    pub fn can_undo(&self) -> bool {
        self.history.peek_undo().is_some()
    }

    pub fn can_redo(&self) -> bool {
        self.history.peek_redo().is_some()
    }

    /// The commands that can be undone, oldest first (their JSON names).
    pub fn undo_labels(&self) -> Vec<String> {
        self.history.undo.iter().map(|e| e.label.clone()).collect()
    }

    /// The commands that can be redone, the next one first.
    pub fn redo_labels(&self) -> Vec<String> {
        self.history
            .redo
            .iter()
            .rev()
            .map(|e| e.label.clone())
            .collect()
    }

    /// Undo the last StencilCraft command through VectorCraft's journal when the command edited
    /// its document; snapshot-only metadata changes restore directly. Returns false when empty.
    pub fn undo(&mut self) -> bool {
        let Some(entry) = self.history.peek_undo().cloned() else {
            return false;
        };
        if entry.vectorcraft && self.session.execute("edit.undo", &json!({})).is_err() {
            return false;
        }
        let current = self.capture_history_entry(entry.vectorcraft, entry.rebuild_session);
        let Some(previous) = self.history.undo(current) else {
            return false;
        };
        self.restore_history_entry(&previous);
        true
    }

    /// Redo the last StencilCraft command through VectorCraft's journal when applicable.
    pub fn redo(&mut self) -> bool {
        let Some(entry) = self.history.peek_redo().cloned() else {
            return false;
        };
        if entry.vectorcraft && self.session.execute("edit.redo", &json!({})).is_err() {
            return false;
        }
        let current = self.capture_history_entry(entry.vectorcraft, entry.rebuild_session);
        let Some(next) = self.history.redo(current) else {
            return false;
        };
        self.restore_history_entry(&next);
        true
    }
}

/// `paths` with those of each cut style united into one outline (Offset's weld option).
pub fn weld_by_style(paths: Vec<(BezPath, CutStyle)>) -> Result<Vec<(BezPath, CutStyle)>, String> {
    let mut out: Vec<(BezPath, CutStyle)> = Vec::new();
    for (path, style) in paths {
        match out.iter_mut().find(|(_, s)| *s == style) {
            Some((united, _)) => {
                *united = vectorcraft_pathops::try_boolean(
                    &vectorcraft_geom::PathData::from_bezpath(united),
                    vectorcraft_geom::FillRule::NonZero,
                    &vectorcraft_geom::PathData::from_bezpath(&path),
                    vectorcraft_geom::FillRule::NonZero,
                    vectorcraft_pathops::BoolOp::Union,
                    0.001,
                )
                .map_err(|e| e.to_string())?
                .to_bezpath();
            }
            None => out.push((path, style)),
        }
    }
    Ok(out)
}

fn bridge_width() -> f64 {
    1.5
}

/// A command's JSON name (`shape.add-rect`), for the History list.
fn command_label(command: &Command) -> String {
    serde_json::to_value(command)
        .ok()
        .and_then(|value| {
            let name = value.get("command")?;
            name.as_str().map(str::to_string).or_else(|| {
                value
                    .get("params")?
                    .get("command")?
                    .as_str()
                    .map(str::to_string)
            })
        })
        .unwrap_or_else(|| "edit".to_string())
}

fn invalid<E: std::fmt::Display>(command: &'static str) -> impl Fn(E) -> EngineError {
    move |error| EngineError::Invalid(format!("{command}: {error}"))
}

fn no_image(command: &str, id: u64) -> EngineError {
    EngineError::Invalid(format!("{command}: no image with id {id}"))
}

/// A clockwise angle in degrees folded into (-180, 180], so a turned image keeps one value.
fn normalized_deg(deg: f64) -> f64 {
    let deg = deg.rem_euclid(360.0);
    if deg > 180.0 { deg - 360.0 } else { deg }
}

/// Non-empty, duplicate-free shape ids, in the order given.
fn unique_ids(ids: &[u64], command: &str) -> Result<Vec<u64>, EngineError> {
    if ids.is_empty() || BTreeSet::from_iter(ids.iter().copied()).len() != ids.len() {
        return Err(EngineError::Invalid(format!(
            "{command}: expected one or more unique shape ids"
        )));
    }
    Ok(ids.to_vec())
}

/// The shapes a command would change; a locked one makes the command fail.
fn edit_targets(command: &Command) -> Vec<u64> {
    match command {
        Command::ShapeRemove { id }
        | Command::ShapeMove { id, .. }
        | Command::ShapeRotate { id, .. }
        | Command::ShapeScale { id, .. }
        | Command::ShapeSetBounds { id, .. }
        | Command::ShapeSetPath { id, .. }
        | Command::PathBreak { id, .. }
        | Command::PathClose { id, .. }
        | Command::PathAverageNodes { id, .. }
        | Command::PathMergeNodes { id, .. }
        | Command::PathDeleteNodes { id, .. }
        | Command::PathSetNodeType { id, .. }
        | Command::PathSetSegment { id, .. }
        | Command::TextUngroup { id, .. } => vec![*id],
        Command::TextEdit(edit) => vec![edit.id],
        Command::ShapeBoolean { a, b, .. }
        | Command::PathJoin { a, b, .. }
        | Command::PathAverageAndJoin { a, b, .. } => vec![*a, *b],
        Command::ObjectsRemove { shape_ids, .. } => shape_ids.clone(),
        Command::ShapesRemove { ids }
        | Command::ShapesSetStyle { ids, .. }
        | Command::ShapePathfinder { ids, .. }
        | Command::ShapesTransform { ids, .. }
        | Command::ShapesAffine { ids, .. }
        | Command::ShapesAlign { ids, .. }
        | Command::ShapesDistribute { ids, .. }
        | Command::ShapesDistributeAnchors { ids, .. }
        | Command::PathSimplify { ids, .. }
        | Command::PathReverse { ids }
        | Command::PathAddAnchorPoints { ids }
        | Command::PathCleanUp { ids }
        | Command::PathSplitIntoGrid { ids, .. }
        | Command::PathOutlineStroke { ids, .. }
        | Command::ShapesToPath { ids }
        | Command::ShapesMakeCompound { ids }
        | Command::ShapesReleaseCompound { ids }
        | Command::ShapesDetachLines { ids, .. }
        | Command::ShapesNest { ids, .. }
        | Command::ShapesKnife { ids, .. }
        | Command::ShapesErase { ids, .. }
        | Command::ShapesSetHidden { ids, .. }
        | Command::TextChangeCase { ids, .. }
        | Command::TextToOutlines { ids } => ids.clone(),
        Command::TextReplaceAll(params) => params.ids.clone(),
        Command::TextSmartPunctuation(params) => params.ids.clone(),
        Command::Production(c) => c.targets(),
        _ => Vec::new(),
    }
}

fn transform_path(path: &BezPath, transform: kurbo::Affine) -> BezPath {
    let mut transformed = BezPath::new();
    for element in path.elements() {
        match *element {
            kurbo::PathEl::MoveTo(point) => transformed.move_to(transform * point),
            kurbo::PathEl::LineTo(point) => transformed.line_to(transform * point),
            kurbo::PathEl::QuadTo(control, point) => {
                transformed.quad_to(transform * control, transform * point)
            }
            kurbo::PathEl::CurveTo(control1, control2, point) => transformed.curve_to(
                transform * control1,
                transform * control2,
                transform * point,
            ),
            kurbo::PathEl::ClosePath => transformed.close_path(),
        }
    }
    transformed
}
fn snap_mm_path(path: &BezPath) -> BezPath {
    const GRID: f64 = 1_000_000_000_000.0;
    let snap = |value: f64| {
        let rounded = (value * GRID).round() / GRID;
        if rounded.is_finite()
            && (rounded - value).abs() <= value.abs().max(1.0) * f64::EPSILON * 8.0
        {
            rounded
        } else {
            value
        }
    };
    let point = |point: kurbo::Point| kurbo::Point::new(snap(point.x), snap(point.y));
    let mut snapped = BezPath::new();
    for element in path.elements() {
        match *element {
            kurbo::PathEl::MoveTo(p) => snapped.move_to(point(p)),
            kurbo::PathEl::LineTo(p) => snapped.line_to(point(p)),
            kurbo::PathEl::QuadTo(control, p) => snapped.quad_to(point(control), point(p)),
            kurbo::PathEl::CurveTo(a, b, p) => snapped.curve_to(point(a), point(b), point(p)),
            kurbo::PathEl::ClosePath => snapped.close_path(),
        }
    }
    snapped
}

fn collect_vector_paths(
    node: &Node,
    layer_index: usize,
    out: &mut Vec<(NodeId, BezPath, usize, CutStyle, Option<String>)>,
) {
    // A compound path is one shape, with its holes: the path its members make together.
    if let Some(path) = node.stroke_path() {
        out.push((
            node.id,
            path,
            layer_index,
            style_from_node(node),
            node.name.clone(),
        ));
    } else if let Some(children) = node.children() {
        for child in children {
            collect_vector_paths(child, layer_index, out);
        }
    }
}

fn style_from_node(node: &Node) -> CutStyle {
    match node.appearance.fill_paint().color() {
        Some(color) if color == Color::rgb8(0xc0, 0x20, 0x20) => CutStyle::Engrave,
        _ => CutStyle::Cut,
    }
}

fn validate_shape_bounds(
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    command: &str,
) -> Result<(), EngineError> {
    if !(x.is_finite()
        && y.is_finite()
        && width.is_finite()
        && height.is_finite()
        && width > 0.0
        && height > 0.0
        && (x + width).is_finite()
        && (y + height).is_finite()
        && (x * POINTS_PER_MM).is_finite()
        && (y * POINTS_PER_MM).is_finite()
        && (width * POINTS_PER_MM).is_finite()
        && (height * POINTS_PER_MM).is_finite())
    {
        return Err(EngineError::Invalid(format!(
            "{command}: position must be finite and size positive and finite"
        )));
    }
    Ok(())
}

fn validate_radial_primitive(
    cx: f64,
    cy: f64,
    radius: f64,
    rotation: f64,
    count: u32,
    min_count: u32,
    command: &str,
) -> Result<(), EngineError> {
    if !(cx.is_finite()
        && cy.is_finite()
        && radius.is_finite()
        && radius > 0.0
        && rotation.is_finite()
        && (min_count..=1000).contains(&count)
        && (cx - radius).is_finite()
        && (cx + radius).is_finite()
        && (cy - radius).is_finite()
        && (cy + radius).is_finite()
        && (cx * POINTS_PER_MM).is_finite()
        && (cy * POINTS_PER_MM).is_finite()
        && (radius * POINTS_PER_MM).is_finite())
    {
        return Err(EngineError::Invalid(format!(
            "{command}: center and rotation must be finite, radius positive, and count between {min_count} and 1000"
        )));
    }
    Ok(())
}

/// The translation that puts a copy edge to edge with `bounds` on `side`.
fn side_step(bounds: kurbo::Rect, side: Side, gap_mm: f64) -> kurbo::Vec2 {
    let (w, h) = (bounds.width() + gap_mm, bounds.height() + gap_mm);
    match side {
        Side::Left => kurbo::Vec2::new(-w, 0.0),
        Side::Right => kurbo::Vec2::new(w, 0.0),
        Side::Above => kurbo::Vec2::new(0.0, h),
        Side::Below => kurbo::Vec2::new(0.0, -h),
    }
}

fn validate_count(count: u32, command: &str) -> Result<(), EngineError> {
    if !(2..=MAX_REPLICATE_COUNT).contains(&count) {
        return Err(EngineError::Invalid(format!(
            "{command}: count {count} must be between 2 and {MAX_REPLICATE_COUNT} (the selection counts as one)"
        )));
    }
    Ok(())
}

/// Translations for every cell of the selection's grid that lies wholly on the
/// board, except the selection's own cell.
fn fill_offsets(
    bounds: kurbo::Rect,
    gap_mm: f64,
    board: &stencilcraft_doc::Board,
    shapes_per_copy: usize,
    command: &str,
) -> Result<Vec<kurbo::Affine>, EngineError> {
    const EPS: f64 = 1e-9;
    let (px, py) = (bounds.width() + gap_mm, bounds.height() + gap_mm);
    if !(px > 0.0 && py > 0.0 && px.is_finite() && py.is_finite()) {
        return Err(EngineError::Invalid(format!(
            "{command}: a selection with no width or height needs a positive gap"
        )));
    }
    // Cell i spans [x0 + i·px, x1 + i·px]; keep the cells inside [0, board].
    let i_min = ((-bounds.x0) / px - EPS).ceil();
    let i_max = ((board.width_mm - bounds.x1) / px + EPS).floor();
    let j_min = ((-bounds.y0) / py - EPS).ceil();
    let j_max = ((board.height_mm - bounds.y1) / py + EPS).floor();
    let cells = (i_max - i_min + 1.0).max(0.0) * (j_max - j_min + 1.0).max(0.0);
    if !cells.is_finite() || cells * shapes_per_copy as f64 > (MAX_REPLICATED_SHAPES + 1) as f64 {
        return Err(EngineError::Invalid(format!(
            "{command}: filling the board needs more than {MAX_REPLICATED_SHAPES} shapes; raise the gap"
        )));
    }
    let mut offsets = Vec::new();
    // Bounded by the cell check above, so these casts and loops are small.
    for j in (j_min as i64)..=(j_max as i64) {
        for i in (i_min as i64)..=(i_max as i64) {
            if i != 0 || j != 0 {
                offsets.push(kurbo::Affine::translate((i as f64 * px, j as f64 * py)));
            }
        }
    }
    if offsets.is_empty() {
        return Err(EngineError::Invalid(format!(
            "{command}: no copy fits on the board"
        )));
    }
    Ok(offsets)
}

fn path_element_is_finite(element: &kurbo::PathEl) -> bool {
    let point_is_finite = |point: kurbo::Point| point.x.is_finite() && point.y.is_finite();
    match *element {
        kurbo::PathEl::MoveTo(point) | kurbo::PathEl::LineTo(point) => point_is_finite(point),
        kurbo::PathEl::QuadTo(control, point) => point_is_finite(control) && point_is_finite(point),
        kurbo::PathEl::CurveTo(control1, control2, point) => {
            point_is_finite(control1) && point_is_finite(control2) && point_is_finite(point)
        }
        kurbo::PathEl::ClosePath => true,
    }
}

fn rect_path(x: f64, y: f64, w: f64, h: f64) -> BezPath {
    use stencilcraft_geom::Point;
    let mut p = BezPath::new();
    p.move_to(Point::new(x, y));
    p.line_to(Point::new(x + w, y));
    p.line_to(Point::new(x + w, y + h));
    p.line_to(Point::new(x, y + h));
    p.close_path();
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detach_lines_splits_a_filled_shape_into_fill_and_line() {
        let mut engine = Engine::default();
        for x in [0.0, 50.0] {
            engine
                .run(Command::ShapeAddRect {
                    x,
                    y: 0.0,
                    width: 20.0,
                    height: 10.0,
                })
                .unwrap();
        }
        // Shape 1 is filled with a blue line; shape 2 has no fill.
        if let Some(s) = engine.doc.get_shape_mut(1) {
            s.production.fill_color = Some("#ffff00".into());
            s.production.line_color = Some("#0000ff".into());
        }
        let err = engine
            .run(Command::ShapesDetachLines {
                ids: vec![2],
                width_mm: 2.0,
            })
            .unwrap_err();
        assert!(err.to_string().contains("no selected shape has a fill"));
        for width_mm in [0.0, f64::NAN, 1e9] {
            assert!(
                engine
                    .run(Command::ShapesDetachLines {
                        ids: vec![1],
                        width_mm
                    })
                    .is_err()
            );
        }
        assert!(
            engine
                .run(Command::ShapesDetachLines {
                    ids: vec![1, 99],
                    width_mm: 2.0
                })
                .is_err(),
            "a missing id changes nothing"
        );
        assert_eq!(engine.doc.shape_count(), 2);
        let effect = engine
            .run(Command::ShapesDetachLines {
                ids: vec![1, 2],
                width_mm: 2.0,
            })
            .unwrap();
        let Effect::ShapesAdded { ids } = effect else {
            panic!("{effect:?}")
        };
        assert_eq!(ids.len(), 2, "the unfilled shape is left alone");
        assert_eq!(engine.doc.shape_count(), 3);
        let fill = engine.doc.get_shape(1).unwrap();
        assert_eq!(fill.production.fill_color.as_deref(), Some("#ffff00"));
        assert_eq!(fill.production.line_color, None);
        let line = engine.doc.get_shape(ids[1]).unwrap();
        assert_eq!(line.production.fill_color.as_deref(), Some("#0000ff"));
        assert_eq!(line.production.line_color, None);
        // The ring reaches half the width outside the rectangle.
        let b = kurbo::Shape::bounding_box(&line.path);
        assert!(
            (b.width() - 22.0).abs() < 1e-6 && (b.height() - 12.0).abs() < 1e-6,
            "{b:?}"
        );
        assert!(engine.undo());
        assert_eq!(engine.doc.shape_count(), 2);
    }

    #[test]
    fn an_engine_keeps_its_instance_id_while_editing_and_a_new_one_differs() {
        let mut engine = Engine::default();
        let id = engine.instance_id();
        let _ = engine.run(Command::ShapeAddRect {
            x: 0.0,
            y: 0.0,
            width: 5.0,
            height: 5.0,
        });
        assert_eq!(engine.instance_id(), id);
        assert_ne!(Engine::new(engine.doc.clone()).instance_id(), id);
    }

    #[test]
    fn drawn_shapes_take_the_default_style_in_their_own_undo_step() {
        let mut engine = Engine {
            new_shape_style: NewShapeStyle {
                fill_color: Some("#000000".into()),
                line_color: Some("#ff0000".into()),
            },
            ..Engine::default()
        };
        let Ok(Effect::ShapeAdded { id }) = engine.run(Command::ShapeAddRect {
            x: 0.0,
            y: 0.0,
            width: 5.0,
            height: 5.0,
        }) else {
            panic!("added")
        };
        let p = &engine.doc.get_shape(id).unwrap().production;
        assert_eq!(p.fill_color.as_deref(), Some("#000000"));
        assert_eq!(p.line_color.as_deref(), Some("#ff0000"));
        assert!(engine.undo());
        assert_eq!(
            engine.doc.shape_count(),
            0,
            "one undo removes shape and style"
        );
        // Imports keep their own look.
        let mut path = BezPath::new();
        path.move_to((0.0, 0.0));
        path.line_to((5.0, 5.0));
        engine
            .run(Command::ShapeAddPaths {
                shapes: vec![(path, CutStyle::Cut)],
            })
            .unwrap();
        let imported = engine
            .doc
            .shapes()
            .next()
            .map(|s| s.production.clone())
            .unwrap();
        assert_eq!(imported.fill_color, None);
    }

    #[test]
    fn nesting_packs_the_selection_onto_the_page_in_one_step() {
        let mut engine = Engine::default();
        for x in [0.0, 500.0, 1000.0] {
            engine
                .run(Command::ShapeAddRect {
                    x,
                    y: 400.0,
                    width: 30.0,
                    height: 30.0,
                })
                .unwrap();
        }
        let ids: Vec<u64> = engine.doc.shapes().map(|s| s.id).collect();
        engine
            .run(Command::ShapesNest {
                ids: ids.clone(),
                spacing_mm: 2.0,
                rotation_step_deg: 0.0,
                algorithm: NestAlgorithm::Voxel,
                voxel_mm: 1.0,
            })
            .unwrap();
        let (w, h) = (engine.doc.board.width_mm, engine.doc.board.height_mm);
        for id in &ids {
            let b = kurbo::Shape::bounding_box(&engine.doc.get_shape(*id).unwrap().path);
            assert!(
                b.x0 >= -1e-6 && b.y0 >= -1e-6 && b.x1 <= w + 1e-6 && b.y1 <= h + 1e-6,
                "{b:?}"
            );
        }
        assert!(engine.undo());
        let b = kurbo::Shape::bounding_box(&engine.doc.get_shape(ids[2]).unwrap().path);
        assert!(
            (b.x0 - 1000.0).abs() < 1e-6,
            "one undo puts them back: {b:?}"
        );
    }

    #[test]
    fn nesting_moves_placed_images_and_undo_restores_them() {
        let mut engine = Engine::default();
        let mut rgba = Vec::new();
        for _ in 0..16 {
            rgba.extend_from_slice(&[0, 0, 0, 255]);
        }
        let pixels = stencilcraft_raster::RgbaImage::from_raw(4, 4, rgba).unwrap();
        let png = stencilcraft_raster::encode_png_base64(&pixels).unwrap();
        let mut ids = Vec::new();
        for i in 0..2 {
            let effect = engine
                .run(Command::ImagePlace {
                    image: stencilcraft_doc::RasterImage {
                        id: 0,
                        name: format!("block-{i}.png"),
                        x_mm: 0.0,
                        y_mm: 0.0,
                        width_mm: 40.0,
                        height_mm: 40.0,
                        rotation_deg: 0.0,
                        width_px: 4,
                        height_px: 4,
                        png_base64: png.clone().into(),
                        original_png_base64: None,
                    },
                })
                .unwrap();
            let Effect::ImageAdded { id } = effect else {
                panic!("expected ImageAdded, got {effect:?}");
            };
            ids.push(id);
        }
        let effect = engine
            .run(Command::ShapesNest {
                ids: ids.clone(),
                spacing_mm: 2.0,
                rotation_step_deg: 0.0,
                algorithm: NestAlgorithm::Voxel,
                voxel_mm: 1.0,
            })
            .unwrap();
        let Effect::ShapesNested {
            ids: moved,
            algorithm,
        } = effect
        else {
            panic!("expected ShapesNested");
        };
        assert_eq!(algorithm, NestAlgorithm::Voxel);
        assert_eq!(moved.len(), 2);
        let placed: Vec<&stencilcraft_doc::RasterImage> = ids
            .iter()
            .map(|id| engine.doc.get_image(*id).unwrap())
            .collect();
        let apart = placed[0].x_mm + placed[0].width_mm <= placed[1].x_mm + 1e-6
            || placed[1].x_mm + placed[1].width_mm <= placed[0].x_mm + 1e-6
            || placed[0].y_mm + placed[0].height_mm <= placed[1].y_mm + 1e-6
            || placed[1].y_mm + placed[1].height_mm <= placed[0].y_mm + 1e-6;
        assert!(apart, "the two images still overlap: {placed:?}");
        assert!(engine.undo());
        for id in &ids {
            let image = engine.doc.get_image(*id).unwrap();
            assert_eq!((image.x_mm, image.y_mm), (0.0, 0.0), "undo puts it back");
        }
    }

    #[test]
    fn add_remove_roundtrip() {
        let mut engine = Engine::default();
        let effect = engine
            .run(Command::ShapeAddRect {
                x: 5.0,
                y: 5.0,
                width: 10.0,
                height: 10.0,
            })
            .unwrap();
        assert_eq!(effect, Effect::ShapeAdded { id: 1 });
        assert_eq!(engine.doc.shape_count(), 1);

        engine.run(Command::ShapeRemove { id: 1 }).unwrap();
        assert_eq!(engine.doc.shape_count(), 0);
    }

    #[test]
    fn duplicate_shapes_preserves_exact_geometry_style_order_and_history() {
        let first = rect_path(1.0, 2.0, 3.0, 4.0);
        let second = rect_path(10.0, 20.0, 30.0, 40.0);
        let mut engine = Engine::default();
        engine
            .run(Command::ShapeAddPaths {
                shapes: vec![
                    (first.clone(), CutStyle::Cut),
                    (second.clone(), CutStyle::Engrave),
                ],
            })
            .unwrap();

        let effect = engine
            .run(Command::ShapesDuplicate {
                ids: vec![2, 1],
                dx_mm: 0.0,
                dy_mm: 0.0,
            })
            .unwrap();
        assert_eq!(effect, Effect::ShapesAdded { ids: vec![3, 4] });
        assert_eq!(engine.doc.shape_count(), 4);
        assert_eq!(engine.doc.get_shape(3).unwrap().path, first);
        assert_eq!(engine.doc.get_shape(4).unwrap().path, second);
        assert_eq!(
            super::document::style_of_shape(&engine.doc, 3),
            CutStyle::Cut
        );
        assert_eq!(
            super::document::style_of_shape(&engine.doc, 4),
            CutStyle::Engrave
        );
        assert!(engine.undo());
        assert_eq!(engine.doc.shape_count(), 2);
        assert!(engine.redo());
        assert_eq!(engine.doc.shape_count(), 4);
    }

    #[test]
    fn duplicate_and_replicate_preserve_production_live_text_layer_and_operations() {
        let mut engine = Engine::default();
        // Put a score shape on a second layer with rich production metadata.
        engine
            .run(Command::LayerAdd {
                name: "Score Layer".to_string(),
                operation: Some(stencilcraft_doc::OperationKind::Cut),
            })
            .unwrap();
        let Effect::ShapeAdded { id: score_id } = engine
            .run(Command::ShapeAddRect {
                x: 5.0,
                y: 5.0,
                width: 20.0,
                height: 10.0,
            })
            .unwrap()
        else {
            panic!("expected shape");
        };
        engine
            .run(
                serde_json::from_value(json!({
                    "command": "shapes.set-production",
                    "params": {
                        "ids": [score_id],
                        "operation": "score",
                        "fill_color": "#112233",
                        "line_color": "#445566",
                        "material": "Cardstock"
                    }
                }))
                .unwrap(),
            )
            .unwrap();
        engine
            .run(
                serde_json::from_value(json!({
                    "command": "shapes.set-stroke-width",
                    "params": {"ids": [score_id], "width_mm": 0.75}
                }))
                .unwrap(),
            )
            .unwrap();

        // Add live text on the same layer.
        let Effect::ShapeAdded { id: text_id } = engine
            .run(
                serde_json::from_value(json!({
                    "command": "text.add",
                    "params": {
                        "text": "HELLO",
                        "font": {"family": "StencilCraft Single Line"},
                        "size": 18.0,
                        "x": 5.0,
                        "y": 30.0
                    }
                }))
                .unwrap(),
            )
            .unwrap()
        else {
            panic!("expected live text");
        };
        engine
            .run(
                serde_json::from_value(json!({
                    "command": "shapes.attach",
                    "params": {"ids": [score_id, text_id]}
                }))
                .unwrap(),
            )
            .unwrap();
        let orig_attach = engine.doc.get_shape(score_id).unwrap().production.attach;
        assert!(orig_attach.is_some());
        let orig_layer = engine.doc.layer_of_shape(score_id);

        // Duplicate both together with offset: preserves metadata, live text, layer, Score op
        // (without adding a stray Cut op), and allocates an independent attach group.
        let Effect::ShapesAdded { ids: dup_ids } = engine
            .run(Command::ShapesDuplicate {
                ids: vec![score_id, text_id],
                dx_mm: 30.0,
                dy_mm: 10.0,
            })
            .unwrap()
        else {
            panic!("expected duplicate ids");
        };
        assert_eq!(dup_ids.len(), 2);
        let (dup_score, dup_text) = (dup_ids[0], dup_ids[1]);
        let copied = engine.doc.get_shape(dup_score).unwrap();
        assert_eq!(copied.production.fill_color.as_deref(), Some("#112233"));
        assert_eq!(copied.production.line_color.as_deref(), Some("#445566"));
        assert_eq!(copied.production.material.as_deref(), Some("Cardstock"));
        assert_eq!(copied.production.stroke_width_mm, Some(0.75));
        assert_eq!(engine.doc.layer_of_shape(dup_score), orig_layer);
        let score_ops: Vec<stencilcraft_doc::OperationKind> = engine
            .doc
            .operations
            .iter()
            .filter(|op| op.members.contains(&dup_score))
            .map(|op| op.kind)
            .collect();
        assert_eq!(score_ops, vec![stencilcraft_doc::OperationKind::Score]);

        let dup_attach_a = engine.doc.get_shape(dup_score).unwrap().production.attach;
        let dup_attach_b = engine.doc.get_shape(dup_text).unwrap().production.attach;
        assert!(dup_attach_a.is_some());
        assert_eq!(dup_attach_a, dup_attach_b);
        assert_ne!(dup_attach_a, orig_attach);

        // Duplicated live text stays editable via `text.edit`.
        let copy_spec = engine
            .doc
            .get_shape(dup_text)
            .unwrap()
            .text
            .as_deref()
            .unwrap();
        let source_spec = engine
            .doc
            .get_shape(text_id)
            .unwrap()
            .text
            .as_deref()
            .unwrap();
        assert_eq!(
            (copy_spec.x, copy_spec.y),
            (source_spec.x + 30.0, source_spec.y + 10.0)
        );
        engine
            .run(
                serde_json::from_value(json!({
                    "command": "text.edit",
                    "params": {"id": dup_text, "text": "WORLD"}
                }))
                .unwrap(),
            )
            .unwrap();
        assert_eq!(
            engine
                .doc
                .get_shape(dup_text)
                .unwrap()
                .text
                .as_deref()
                .map(|t| t.text.as_str()),
            Some("WORLD")
        );

        // Duplicating a single shape from an attached pair detaches the copy from the original.
        let Effect::ShapesAdded { ids: solo_ids } = engine
            .run(Command::ShapesReplicateSide {
                ids: vec![score_id],
                side: Side::Right,
                gap_mm: 5.0,
            })
            .unwrap()
        else {
            panic!("expected replicate side");
        };
        let solo = engine.doc.get_shape(solo_ids[0]).unwrap();
        assert_eq!(solo.production.attach, None);
        assert_eq!(solo.production.fill_color.as_deref(), Some("#112233"));

        // Reattaching the second original must not claim the copies' group.
        engine
            .run(
                serde_json::from_value(json!({
                    "command": "shapes.attach", "params": {"ids": [text_id, solo_ids[0]]}
                }))
                .unwrap(),
            )
            .unwrap();
        assert_ne!(
            engine.doc.get_shape(text_id).unwrap().production.attach,
            dup_attach_a
        );

        // Duplicating a shape in a locked operation must never mutate the locked operation.
        let score_op_id = engine
            .doc
            .operations
            .iter()
            .find(|op| op.members.contains(&score_id))
            .unwrap()
            .id;
        engine
            .doc
            .operations
            .iter_mut()
            .find(|op| op.id == score_op_id)
            .unwrap()
            .locked = true;
        let before_members = engine
            .doc
            .operations
            .iter()
            .find(|op| op.id == score_op_id)
            .unwrap()
            .members
            .clone();
        let Effect::ShapesAdded { ids: unlocked_dup } = engine
            .run(Command::ShapesDuplicate {
                ids: vec![score_id],
                dx_mm: 5.0,
                dy_mm: 5.0,
            })
            .unwrap()
        else {
            panic!("expected unlocked dup");
        };
        let locked_op = engine
            .doc
            .operations
            .iter()
            .find(|op| op.id == score_op_id)
            .unwrap();
        assert_eq!(locked_op.members, before_members);
        let fallback_op = engine
            .doc
            .operations
            .iter()
            .find(|op| op.members.contains(&unlocked_dup[0]))
            .expect("copy routed to unlocked fallback operation");
        assert!(!fallback_op.locked);
        assert_eq!(fallback_op.kind, stencilcraft_doc::OperationKind::Score);
    }

    #[test]
    fn duplicate_shapes_rejects_empty_duplicate_or_missing_ids_atomically() {
        let mut engine = Engine::default();
        engine
            .run(Command::ShapeAddRect {
                x: 0.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            })
            .unwrap();
        let before = engine.doc.clone();
        for ids in [vec![], vec![1, 1], vec![1, 99]] {
            assert!(
                engine
                    .run(Command::ShapesDuplicate {
                        ids,
                        dx_mm: 0.0,
                        dy_mm: 0.0,
                    })
                    .is_err()
            );
            assert_eq!(engine.doc, before);
        }
    }

    #[test]
    fn move_rotate_scale_preserve_path_geometry_and_undo() {
        let mut engine = Engine::default();
        engine
            .run(Command::ShapeAddRect {
                x: 0.0,
                y: 0.0,
                width: 10.0,
                height: 20.0,
            })
            .unwrap();
        engine
            .run(Command::ShapeMove {
                id: 1,
                dx_mm: 5.0,
                dy_mm: -3.0,
            })
            .unwrap();
        let moved = engine.doc.get_shape(1).unwrap().bounds().unwrap();
        assert_eq!(moved, kurbo::Rect::new(5.0, -3.0, 15.0, 17.0));

        engine
            .run(Command::ShapeRotate {
                id: 1,
                degrees: 90.0,
            })
            .unwrap();
        let rotated = engine.doc.get_shape(1).unwrap().bounds().unwrap();
        assert!((rotated.width() - 20.0).abs() < 1e-9);
        assert!((rotated.height() - 10.0).abs() < 1e-9);
        assert!((rotated.center().x - moved.center().x).abs() < 1e-9);
        assert!((rotated.center().y - moved.center().y).abs() < 1e-9);

        engine
            .run(Command::ShapeScale {
                id: 1,
                scale_x: 2.0,
                scale_y: 0.5,
            })
            .unwrap();
        let scaled = engine.doc.get_shape(1).unwrap().bounds().unwrap();
        assert!((scaled.width() - 40.0).abs() < 1e-9);
        assert!((scaled.height() - 5.0).abs() < 1e-9);
        assert!((scaled.center().x - rotated.center().x).abs() < 1e-9);
        assert!((scaled.center().y - rotated.center().y).abs() < 1e-9);
        assert!(engine.undo());
        assert_eq!(engine.doc.get_shape(1).unwrap().bounds(), Some(rotated));
    }

    #[test]
    fn set_bounds_edits_position_and_size_in_one_undoable_command() {
        let mut engine = Engine::default();
        engine
            .run(Command::ShapeAddRect {
                x: 5.0,
                y: 7.0,
                width: 10.0,
                height: 20.0,
            })
            .unwrap();
        engine
            .run(Command::ShapeSetBounds {
                id: 1,
                x: 12.0,
                y: 15.0,
                width: 40.0,
                height: 5.0,
            })
            .unwrap();
        assert_eq!(
            engine.doc.get_shape(1).unwrap().bounds(),
            Some(kurbo::Rect::new(12.0, 15.0, 52.0, 20.0))
        );
        assert!(engine.undo());
        assert_eq!(
            engine.doc.get_shape(1).unwrap().bounds(),
            Some(kurbo::Rect::new(5.0, 7.0, 15.0, 27.0))
        );
    }

    #[test]
    fn imported_paths_are_added_to_the_matching_layer_and_undoable() {
        let mut engine = Engine::default();
        let mut path = BezPath::new();
        path.move_to(kurbo::Point::new(1.0, 2.0));
        path.line_to(kurbo::Point::new(3.0, 4.0));
        engine
            .run(Command::ShapeAddPath {
                path,
                style: CutStyle::Engrave,
            })
            .unwrap();
        assert_eq!(
            super::document::style_of_shape(&engine.doc, 1),
            CutStyle::Engrave
        );
        assert!(
            engine
                .doc
                .operations
                .iter()
                .any(|o| o.kind == stencilcraft_doc::OperationKind::Engrave)
        );
        assert_eq!(
            engine.doc.operation_of_shape(1).map(|o| o.kind),
            super::document::op_of_style(CutStyle::Engrave)
        );
        assert!(engine.undo());
        assert_eq!(engine.doc.shape_count(), 0);
    }

    #[test]
    fn vectorcraft_path_creation_preserves_shape_order_style_and_geometry() {
        let first = rect_path(1.0, 2.0, 3.0, 4.0);
        let second = rect_path(10.0, 20.0, 30.0, 40.0);
        let mut engine = Engine::default();
        engine
            .run(Command::ShapeAddPaths {
                shapes: vec![
                    (first.clone(), CutStyle::Cut),
                    (second.clone(), CutStyle::Engrave),
                ],
            })
            .unwrap();

        assert_eq!(engine.doc.get_shape(1).unwrap().path, first);
        assert_eq!(engine.doc.get_shape(2).unwrap().path, second);
        assert_eq!(
            super::document::style_of_shape(&engine.doc, 1),
            CutStyle::Cut
        );
        assert_eq!(
            super::document::style_of_shape(&engine.doc, 2),
            CutStyle::Engrave
        );
        assert_eq!(
            engine
                .doc
                .shapes()
                .map(|shape| shape.id)
                .collect::<Vec<_>>(),
            vec![1, 2]
        );
    }

    #[test]
    fn imported_style_layers_keep_existing_shapes_and_history_editable() {
        let mut engine = Engine::default();
        engine
            .run(Command::ShapeAddRect {
                x: 0.0,
                y: 0.0,
                width: 5.0,
                height: 5.0,
            })
            .unwrap();
        engine
            .run(Command::ShapeAddPath {
                path: rect_path(10.0, 10.0, 5.0, 5.0),
                style: CutStyle::Engrave,
            })
            .unwrap();
        assert_eq!(engine.doc.shape_count(), 2);
        assert!(engine.undo());
        assert_eq!(engine.doc.shape_count(), 1);
        assert_eq!(
            engine.doc.operations.len(),
            1,
            "undo also restores the operation snapshot"
        );
        assert!(engine.redo());
        assert_eq!(engine.doc.operations.len(), 2, "one operation per style");
        assert_eq!(engine.doc.shape_count(), 2);
        engine
            .run(Command::ShapeMove {
                id: 1,
                dx_mm: 2.0,
                dy_mm: 0.0,
            })
            .unwrap();
        assert_eq!(engine.doc.get_shape(1).unwrap().bounds().unwrap().x0, 2.0);
        assert!(engine.undo());
        assert_eq!(engine.doc.get_shape(1).unwrap().bounds().unwrap().x0, 0.0);
        assert!(engine.undo());
        assert_eq!(engine.doc.shape_count(), 1);
        assert!(engine.undo());
        assert_eq!(engine.doc.shape_count(), 0);
    }

    #[test]
    fn imported_paths_are_one_undoable_edit() {
        let mut first = BezPath::new();
        first.move_to(kurbo::Point::new(1.0, 2.0));
        first.line_to(kurbo::Point::new(3.0, 4.0));
        let mut second = BezPath::new();
        second.move_to(kurbo::Point::new(5.0, 6.0));
        second.line_to(kurbo::Point::new(7.0, 8.0));
        let mut engine = Engine::default();
        engine
            .run(Command::ShapeAddPaths {
                shapes: vec![(first, CutStyle::Cut), (second, CutStyle::Engrave)],
            })
            .unwrap();
        assert_eq!(engine.doc.shape_count(), 2);
        assert!(engine.undo());
        assert_eq!(engine.doc.shape_count(), 0);
    }

    #[test]
    fn knife_and_eraser_cut_shapes_into_pieces_in_one_undo_step() {
        use cut_tools::{BrushShape, CutMode};
        let mut engine = Engine::default();
        engine
            .run(Command::ShapeAddRect {
                x: 0.0,
                y: 0.0,
                width: 20.0,
                height: 10.0,
            })
            .unwrap();
        let effect = engine
            .run(Command::ShapesKnife {
                ids: vec![1],
                from: [10.0, -5.0],
                to: [10.0, 15.0],
                mode: CutMode::Solid,
                gap_mm: 1.0,
            })
            .unwrap();
        let Effect::ShapesAdded { ids } = effect else {
            panic!("the knife returns the pieces");
        };
        assert_eq!(ids.len(), 2, "two closed halves");
        assert_eq!(engine.doc.shape_count(), 2);
        assert!(engine.undo());
        assert_eq!(
            engine.doc.shape_count(),
            1,
            "one undo restores the rectangle"
        );

        // Outline eraser: a dab on the top edge opens the rectangle into one line.
        engine
            .run(Command::ShapesErase {
                ids: vec![1],
                points: vec![[5.0, 0.0]],
                size_mm: 2.0,
                brush: BrushShape::Round,
                mode: CutMode::Outline,
            })
            .unwrap();
        assert_eq!(engine.doc.shape_count(), 1);
        let path = &engine.doc.get_shape(1).unwrap().path;
        assert!(!cut_tools::is_closed_area(path));

        // A cut that touches nothing, and hostile input, are refused.
        assert!(
            engine
                .run(Command::ShapesKnife {
                    ids: vec![1],
                    from: [100.0, 100.0],
                    to: [120.0, 100.0],
                    mode: CutMode::Outline,
                    gap_mm: 0.0,
                })
                .is_err()
        );
        for (points, size_mm) in [
            (vec![[f64::NAN, 0.0]], 2.0),
            (vec![], 2.0),
            (vec![[0.0, 0.0]], 0.0),
            (vec![[0.0, 0.0]], f64::INFINITY),
        ] {
            assert!(
                engine
                    .run(Command::ShapesErase {
                        ids: vec![1],
                        points,
                        size_mm,
                        brush: BrushShape::Square,
                        mode: CutMode::Solid,
                    })
                    .is_err()
            );
        }
        // Erasing a whole shape removes it.
        engine
            .run(Command::ShapesErase {
                ids: vec![1],
                points: vec![[10.0, 5.0]],
                size_mm: 100.0,
                brush: BrushShape::Square,
                mode: CutMode::Outline,
            })
            .unwrap();
        assert_eq!(engine.doc.shape_count(), 0);
    }

    #[test]
    fn affine_scales_and_rotates_shapes_in_one_step_and_refuses_flattening() {
        use kurbo::Shape as _;
        let mut engine = Engine::default();
        engine
            .run(Command::ShapeAddRect {
                x: 0.0,
                y: 0.0,
                width: 10.0,
                height: 5.0,
            })
            .unwrap();
        // Scale ×2 about the origin, then rotate a quarter turn.
        let m = (kurbo::Affine::rotate(std::f64::consts::FRAC_PI_2) * kurbo::Affine::scale(2.0))
            .as_coeffs();
        engine
            .run(Command::ShapesAffine {
                ids: vec![1],
                matrix: m,
            })
            .unwrap();
        let b = engine.doc.get_shape(1).unwrap().path.bounding_box();
        assert!(
            (b.width() - 10.0).abs() < 1e-6 && (b.height() - 20.0).abs() < 1e-6,
            "{b:?}"
        );
        assert!(engine.undo());
        let b = engine.doc.get_shape(1).unwrap().path.bounding_box();
        assert!((b.width() - 10.0).abs() < 1e-6 && (b.height() - 5.0).abs() < 1e-6);
        for bad in [
            [1.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            [f64::NAN, 0.0, 0.0, 1.0, 0.0, 0.0],
            [1e9, 0.0, 0.0, 1.0, 0.0, 0.0],
        ] {
            assert!(
                engine
                    .run(Command::ShapesAffine {
                        ids: vec![1],
                        matrix: bad,
                    })
                    .is_err()
            );
        }
    }

    #[test]
    fn pathfinder_unite_preserves_curves_and_is_one_undoable_edit() {
        use kurbo::Shape as _;

        let mut first = kurbo::Circle::new((20.0, 20.0), 10.0).to_path(0.01);
        let second = kurbo::Circle::new((32.0, 20.0), 10.0).to_path(0.01);
        let original = [first.clone(), second.clone()];
        let mut engine = Engine::default();
        engine
            .run(Command::ShapeAddPaths {
                shapes: vec![
                    (std::mem::take(&mut first), CutStyle::Cut),
                    (second, CutStyle::Cut),
                ],
            })
            .unwrap();

        let effect = engine
            .run(Command::ShapePathfinder {
                ids: vec![2, 1],
                operation: BooleanOperation::Union,
            })
            .unwrap();
        let Effect::ShapesAdded { ids } = effect else {
            panic!("Pathfinder should return result shape ids");
        };
        assert_eq!(ids.len(), 1);
        assert_eq!(engine.doc.shape_count(), 1);
        let result = &engine.doc.get_shape(ids[0]).unwrap().path;
        assert!(
            result
                .elements()
                .iter()
                .any(|element| matches!(element, kurbo::PathEl::CurveTo(..)))
        );

        assert!(engine.undo());
        assert_eq!(engine.doc.shape_count(), 2);
        assert_eq!(engine.doc.get_shape(1).unwrap().path, original[0]);
        assert_eq!(engine.doc.get_shape(2).unwrap().path, original[1]);

        let mut reversed = Engine::default();
        reversed
            .run(Command::ShapeAddPaths {
                shapes: vec![
                    (rect_path(0.0, 0.0, 20.0, 20.0), CutStyle::Cut),
                    (rect_path(10.0, 0.0, 20.0, 20.0), CutStyle::Engrave),
                ],
            })
            .unwrap();
        reversed
            .run(Command::ShapeBoolean {
                a: 2,
                b: 1,
                operation: BooleanOperation::Difference,
            })
            .unwrap();
        assert_eq!(reversed.doc.shape_count(), 1);
        assert_eq!(
            super::document::style_of_shape(&reversed.doc, 3),
            CutStyle::Engrave
        );
        assert_eq!(
            reversed.doc.get_shape(3).unwrap().bounds(),
            Some(kurbo::Rect::new(20.0, 0.0, 30.0, 20.0))
        );
    }

    #[test]
    fn pathfinder_keeps_the_hole_of_a_ring() {
        use kurbo::Shape as _;
        let commands = [
            Command::ShapePathfinder {
                ids: vec![1, 2],
                operation: BooleanOperation::Difference,
            },
            Command::ShapePathfinder {
                ids: vec![1, 2],
                operation: BooleanOperation::Xor,
            },
            Command::ShapeBoolean {
                a: 1,
                b: 2,
                operation: BooleanOperation::Difference,
            },
        ];
        for command in commands {
            let mut engine = Engine::default();
            engine
                .run(Command::ShapeAddPaths {
                    shapes: vec![
                        (rect_path(10.0, 10.0, 60.0, 60.0), CutStyle::Engrave),
                        (rect_path(30.0, 30.0, 20.0, 20.0), CutStyle::Cut),
                    ],
                })
                .unwrap();
            // Hiding the only contour of an input says nothing about the result.
            let hide = json!({"command": "shape.contour",
                "params": {"id": 1, "contours": [0], "hidden": true}});
            engine.run(serde_json::from_value(hide).unwrap()).unwrap();
            let big = engine.doc.get_shape(1).unwrap();
            assert_eq!(big.production.hidden_contours, [0]);
            assert_eq!(
                engine.run(command.clone()).unwrap(),
                Effect::ShapesAdded { ids: vec![3] },
                "{command:?}"
            );
            let ring = engine.doc.get_shape(3).unwrap().clone();
            let filled = |x: f64, y: f64| ring.path.winding(kurbo::Point::new(x, y)) % 2 != 0;
            assert!(filled(20.0, 20.0) && !filled(40.0, 40.0), "{command:?}");
            assert_eq!(
                super::document::style_of_shape(&engine.doc, 3),
                CutStyle::Engrave
            );
            assert!(ring.production.hidden_contours.is_empty(), "{command:?}");
            // Generators edit the ring in place, also right after the command.
            engine
                .run(Command::GenerateWavy(crate::generate::WavyArgs {
                    ids: vec![3],
                    amplitude_mm: 1.0,
                    wavelength_mm: 5.0,
                }))
                .unwrap();
            assert_ne!(engine.doc.get_shape(3).unwrap().path, ring.path);
            assert!(engine.undo());
            assert_eq!(engine.doc.get_shape(3), Some(&ring));
            // The next edit keeps it one shape, and the next Pathfinder command sees the hole.
            engine
                .run(Command::ShapeAddRect {
                    x: 35.0,
                    y: 35.0,
                    width: 10.0,
                    height: 10.0,
                })
                .unwrap();
            assert_eq!(engine.doc.shape_count(), 2);
            engine
                .run(Command::ShapePathfinder {
                    ids: vec![3, 4],
                    operation: BooleanOperation::Intersect,
                })
                .unwrap();
            assert_eq!(engine.doc.shape_count(), 0, "{command:?}");
        }
    }

    #[test]
    fn pathfinder_minus_front_keeps_backmost_style_and_empty_results_are_allowed() {
        let mut engine = Engine::default();
        engine
            .run(Command::ShapeAddPaths {
                shapes: vec![
                    (rect_path(0.0, 0.0, 20.0, 20.0), CutStyle::Cut),
                    (rect_path(10.0, 0.0, 20.0, 20.0), CutStyle::Engrave),
                ],
            })
            .unwrap();
        engine
            .run(Command::ShapePathfinder {
                ids: vec![2, 1],
                operation: BooleanOperation::Difference,
            })
            .unwrap();
        assert_eq!(engine.doc.shape_count(), 1);
        let result = engine.doc.get_shape(3).unwrap();
        assert_eq!(
            super::document::style_of_shape(&engine.doc, result.id),
            CutStyle::Cut
        );
        assert_eq!(
            result.bounds(),
            Some(kurbo::Rect::new(0.0, 0.0, 10.0, 20.0))
        );

        let mut disjoint = Engine::default();
        disjoint
            .run(Command::ShapeAddPaths {
                shapes: vec![
                    (rect_path(0.0, 0.0, 10.0, 10.0), CutStyle::Cut),
                    (rect_path(20.0, 0.0, 10.0, 10.0), CutStyle::Cut),
                ],
            })
            .unwrap();
        disjoint
            .run(Command::ShapePathfinder {
                ids: vec![1, 2],
                operation: BooleanOperation::Intersect,
            })
            .unwrap();
        assert_eq!(disjoint.doc.shape_count(), 0);
        assert!(disjoint.undo());
        assert_eq!(disjoint.doc.shape_count(), 2);
        assert!(
            disjoint
                .run(Command::ShapePathfinder {
                    ids: vec![1, 2, 99],
                    operation: BooleanOperation::Union,
                })
                .is_err()
        );
        assert_eq!(disjoint.doc.shape_count(), 2);
    }

    #[test]
    fn imported_artwork_remaps_nested_groups_and_visual_colours_atomically() {
        use stencilcraft_doc::{Group, GroupChild};
        let mut engine = Engine::default();
        engine
            .run(Command::ShapeAddRect {
                x: 0.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            })
            .unwrap();
        engine.doc.groups.push(Group {
            id: 1,
            name: "Existing".into(),
            children: vec![GroupChild::Shape(1)],
        });
        let before = engine.doc.clone();
        let svg = r##"<svg width="50mm" height="40mm" viewBox="0 0 50 40">
            <g id="outer"><g id="inner" stroke="#aa00cc">
                <rect x="5" y="4" width="12" height="10"/>
                <rect x="25" y="14" width="7" height="8"/>
            </g></g>
        </svg>"##;
        let source = stencilcraft_svg::import_with_warnings_policy(
            svg,
            "decor.svg",
            &stencilcraft_svg::ImportPolicy {
                legacy_style_operations: true,
            },
        )
        .unwrap()
        .document;
        let Effect::ShapesAdded { ids } = engine
            .run(Command::ShapeImportArtwork {
                source: Box::new(source),
            })
            .unwrap()
        else {
            panic!("expected imported shapes")
        };
        assert_eq!(ids, vec![2, 3]);
        assert_eq!(engine.doc.board, before.board);
        let outer = engine
            .doc
            .groups
            .iter()
            .find(|g| g.name == "outer")
            .unwrap();
        let inner = engine
            .doc
            .groups
            .iter()
            .find(|g| g.name == "inner")
            .unwrap();
        assert_ne!(outer.id, 1);
        assert_eq!(outer.children, vec![GroupChild::Group(inner.id)]);
        assert_eq!(
            inner.children,
            vec![GroupChild::Shape(2), GroupChild::Shape(3)]
        );
        for id in ids {
            assert_eq!(
                engine
                    .doc
                    .get_shape(id)
                    .unwrap()
                    .production
                    .line_color
                    .as_deref(),
                Some("#aa00cc")
            );
        }
        engine.doc.validate().unwrap();
        assert!(engine.undo());
        assert_eq!(engine.doc, before);
    }

    #[test]
    fn multi_shape_align_distribute_move_together_and_undo_atomically() {
        let mut engine = Engine::default();
        engine
            .run(Command::ShapeAddPaths {
                shapes: vec![
                    (rect_path(0.0, 0.0, 10.0, 10.0), CutStyle::Cut),
                    (rect_path(30.0, 20.0, 20.0, 10.0), CutStyle::Cut),
                    (rect_path(100.0, 40.0, 10.0, 10.0), CutStyle::Cut),
                ],
            })
            .unwrap();
        engine
            .run(Command::ShapesAlign {
                ids: vec![1, 2],
                alignment: Alignment::Left,
                to_board: false,
            })
            .unwrap();
        assert_eq!(engine.doc.get_shape(1).unwrap().bounds().unwrap().x0, 0.0);
        assert_eq!(engine.doc.get_shape(2).unwrap().bounds().unwrap().x0, 0.0);
        assert_eq!(engine.doc.get_shape(2).unwrap().bounds().unwrap().y0, 20.0);
        assert!(engine.undo());
        assert_eq!(engine.doc.get_shape(2).unwrap().bounds().unwrap().x0, 30.0);

        engine
            .run(Command::ShapesDistribute {
                ids: vec![1, 2, 3],
                axis: DistributionAxis::Horizontal,
            })
            .unwrap();
        let a = engine.doc.get_shape(1).unwrap().bounds().unwrap();
        let b = engine.doc.get_shape(2).unwrap().bounds().unwrap();
        let c = engine.doc.get_shape(3).unwrap().bounds().unwrap();
        assert!((b.x0 - a.x1 - (c.x0 - b.x1)).abs() < 1e-9);
        assert!(engine.undo());
        assert_eq!(engine.doc.get_shape(2).unwrap().bounds().unwrap().x0, 30.0);
    }

    #[test]
    fn align_both_centers_and_distribute_each_anchor_in_one_edit() {
        let mut engine = Engine::default();
        engine
            .run(Command::ShapeAddPaths {
                shapes: vec![
                    (rect_path(0.0, 0.0, 10.0, 20.0), CutStyle::Cut),
                    (rect_path(25.0, 30.0, 30.0, 15.0), CutStyle::Cut),
                    (rect_path(100.0, 90.0, 20.0, 35.0), CutStyle::Cut),
                ],
            })
            .unwrap();
        let before = engine.doc.clone();
        let bounds = |e: &Engine, id| e.doc.get_shape(id).unwrap().bounds().unwrap();
        let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-8, "{a} != {b}");
        engine
            .run(Command::ShapesAlign {
                ids: vec![1, 2, 3],
                alignment: Alignment::Center,
                to_board: false,
            })
            .unwrap();
        for id in [1, 2, 3] {
            near(bounds(&engine, id).center().x, 60.0);
            near(bounds(&engine, id).center().y, 62.5);
        }
        assert!(engine.undo());
        assert_eq!(engine.doc, before);

        for anchor in [
            DistributionAnchor::Left,
            DistributionAnchor::HorizontalCenter,
            DistributionAnchor::Right,
            DistributionAnchor::Top,
            DistributionAnchor::VerticalCenter,
            DistributionAnchor::Bottom,
        ] {
            let position = |r: kurbo::Rect| match anchor {
                DistributionAnchor::Left => r.x0,
                DistributionAnchor::HorizontalCenter => r.center().x,
                DistributionAnchor::Right => r.x1,
                DistributionAnchor::Top => r.y0,
                DistributionAnchor::VerticalCenter => r.center().y,
                DistributionAnchor::Bottom => r.y1,
            };
            let first = position(bounds(&engine, 1));
            let last = position(bounds(&engine, 3));
            let middle_before = bounds(&engine, 2);
            engine
                .run(Command::ShapesDistributeAnchors {
                    ids: vec![1, 2, 3],
                    anchor,
                })
                .unwrap();
            near(position(bounds(&engine, 1)), first);
            near(position(bounds(&engine, 2)), (first + last) / 2.0);
            near(position(bounds(&engine, 3)), last);
            let middle = bounds(&engine, 2);
            near(middle.width(), middle_before.width());
            near(middle.height(), middle_before.height());
            match anchor {
                DistributionAnchor::Left
                | DistributionAnchor::HorizontalCenter
                | DistributionAnchor::Right => near(middle.y0, middle_before.y0),
                _ => near(middle.x0, middle_before.x0),
            }
            assert!(engine.undo());
            assert_eq!(engine.doc, before);
        }

        // Reject invalid targets without changing any shape.
        assert!(
            engine
                .run(Command::ShapesDistributeAnchors {
                    ids: vec![1, 2, 99],
                    anchor: DistributionAnchor::Left,
                })
                .is_err()
        );
        assert_eq!(engine.doc, before);
    }

    #[test]
    fn multi_shape_commands_reject_duplicate_or_missing_ids_without_partial_edits() {
        let mut engine = Engine::default();
        engine
            .run(Command::ShapeAddRect {
                x: 0.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            })
            .unwrap();
        engine
            .run(Command::ShapeAddRect {
                x: 20.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            })
            .unwrap();
        let before = engine.doc.clone();
        assert!(
            engine
                .run(Command::ShapesAlign {
                    ids: vec![1, 1],
                    alignment: Alignment::Left,
                    to_board: false,
                })
                .is_err()
        );
        assert!(
            engine
                .run(Command::ShapesTransform {
                    ids: vec![1, 99],
                    dx_mm: 5.0,
                    dy_mm: 0.0,
                    scale_x: 1.0,
                    scale_y: 1.0,
                    degrees: 0.0,
                })
                .is_err()
        );
        assert_eq!(engine.doc, before);
    }

    #[test]
    fn shape_transforms_reject_invalid_parameters_without_changing_geometry() {
        let mut engine = Engine::default();
        engine
            .run(Command::ShapeAddRect {
                x: 0.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            })
            .unwrap();
        let original = engine.doc.get_shape(1).unwrap().path.clone();
        for command in [
            Command::ShapeMove {
                id: 1,
                dx_mm: f64::INFINITY,
                dy_mm: 0.0,
            },
            Command::ShapeRotate {
                id: 1,
                degrees: f64::NAN,
            },
            Command::ShapeScale {
                id: 1,
                scale_x: 0.0,
                scale_y: 1.0,
            },
        ] {
            assert!(engine.run(command).is_err());
            assert_eq!(engine.doc.get_shape(1).unwrap().path, original);
        }
        assert!(
            engine
                .run(Command::ShapeMove {
                    id: 99,
                    dx_mm: 1.0,
                    dy_mm: 1.0,
                })
                .is_err()
        );
    }

    #[test]
    fn metadata_snapshots_and_vectorcraft_history_stay_in_lockstep() {
        let mut engine = Engine::default();
        engine.run(Command::KerfSet { width_mm: 0.25 }).unwrap();
        engine
            .run(Command::ShapeAddRect {
                x: 0.0,
                y: 0.0,
                width: 5.0,
                height: 5.0,
            })
            .unwrap();
        engine.run(Command::KerfSet { width_mm: 0.5 }).unwrap();
        assert!(engine.undo());
        assert_eq!(engine.doc.kerf.width_mm, 0.25);
        assert_eq!(engine.doc.shape_count(), 1);
        assert!(engine.undo());
        assert_eq!(engine.doc.shape_count(), 0);
        assert_eq!(engine.doc.kerf.width_mm, 0.25);
        assert!(engine.redo());
        assert_eq!(engine.doc.shape_count(), 1);
        assert!(engine.redo());
        assert_eq!(engine.doc.kerf.width_mm, 0.5);
    }

    #[test]
    fn vectorcraft_history_limit_preserves_oldest_retained_state() {
        let mut engine = Engine::default();
        engine
            .run(Command::ShapeAddRect {
                x: 0.0,
                y: 0.0,
                width: 5.0,
                height: 5.0,
            })
            .unwrap();
        for _ in 0..101 {
            engine
                .run(Command::ShapeMove {
                    id: 1,
                    dx_mm: 1.0,
                    dy_mm: 0.0,
                })
                .unwrap();
        }
        assert_eq!(engine.doc.get_shape(1).unwrap().bounds().unwrap().x0, 101.0);
        for x in (1..=100).rev() {
            assert!(engine.undo(), "undo to x={x}");
            assert_eq!(
                engine.doc.get_shape(1).unwrap().bounds().unwrap().x0,
                f64::from(x)
            );
        }
        assert!(!engine.undo());
        for x in 2..=101 {
            assert!(engine.redo(), "redo to x={x}");
            assert_eq!(
                engine.doc.get_shape(1).unwrap().bounds().unwrap().x0,
                f64::from(x)
            );
        }
        assert!(!engine.redo());
    }

    #[test]
    fn vectorcraft_branch_discards_redo_and_keeps_metadata_in_sync() {
        let mut engine = Engine::default();
        engine
            .run(Command::ShapeAddRect {
                x: 0.0,
                y: 0.0,
                width: 5.0,
                height: 5.0,
            })
            .unwrap();
        engine.run(Command::KerfSet { width_mm: 0.25 }).unwrap();
        engine
            .run(Command::ShapeMove {
                id: 1,
                dx_mm: 10.0,
                dy_mm: 0.0,
            })
            .unwrap();
        assert!(engine.undo());
        assert!(engine.undo());
        engine
            .run(Command::ShapeMove {
                id: 1,
                dx_mm: 3.0,
                dy_mm: 0.0,
            })
            .unwrap();
        assert!(!engine.redo());
        assert_eq!(engine.doc.get_shape(1).unwrap().bounds().unwrap().x0, 3.0);
        assert_eq!(engine.doc.kerf.width_mm, 0.0);
        assert!(engine.undo());
        assert_eq!(engine.doc.get_shape(1).unwrap().bounds().unwrap().x0, 0.0);
        assert!(engine.redo());
        assert_eq!(engine.doc.get_shape(1).unwrap().bounds().unwrap().x0, 3.0);
        engine
            .run(Command::ShapeMove {
                id: 1,
                dx_mm: 2.0,
                dy_mm: 0.0,
            })
            .unwrap();
        assert_eq!(engine.doc.get_shape(1).unwrap().bounds().unwrap().x0, 5.0);
    }

    #[test]
    fn document_new_rebases_both_history_stacks_to_snapshots() {
        let mut engine = Engine::default();
        engine.run(Command::KerfSet { width_mm: 0.25 }).unwrap();
        engine
            .run(Command::ShapeAddRect {
                x: 0.0,
                y: 0.0,
                width: 5.0,
                height: 5.0,
            })
            .unwrap();
        engine
            .run(Command::DocumentNew {
                width_mm: 80.0,
                height_mm: 90.0,
            })
            .unwrap();
        assert_eq!(engine.doc.shape_count(), 0);
        assert_eq!(engine.doc.board.width_mm, 80.0);
        assert_eq!(engine.doc.kerf.width_mm, 0.25);
        assert!(engine.undo());
        assert_eq!(engine.doc.shape_count(), 1);
        assert_eq!(engine.doc.board.width_mm, 100.0);
        assert!(engine.undo());
        assert_eq!(engine.doc.shape_count(), 0);
        assert_eq!(engine.doc.kerf.width_mm, 0.25);
        assert!(engine.redo());
        assert_eq!(engine.doc.shape_count(), 1);
        assert!(engine.redo());
        assert_eq!(engine.doc.board.width_mm, 80.0);
        assert_eq!(engine.doc.shape_count(), 0);
    }

    #[test]
    fn branching_after_undoing_reset_discards_reset_and_keeps_restored_shapes_editable() {
        let mut engine = Engine::default();
        engine.run(Command::KerfSet { width_mm: 0.25 }).unwrap();
        engine
            .run(Command::ShapeAddRect {
                x: 2.0,
                y: 3.0,
                width: 5.0,
                height: 5.0,
            })
            .unwrap();
        let original = engine.doc.clone();
        engine
            .run(Command::DocumentNew {
                width_mm: 80.0,
                height_mm: 90.0,
            })
            .unwrap();
        engine
            .run(Command::ShapeAddRect {
                x: 20.0,
                y: 20.0,
                width: 4.0,
                height: 4.0,
            })
            .unwrap();
        assert!(engine.undo());
        assert!(engine.undo());
        assert_eq!(engine.doc, original);

        engine
            .run(Command::ShapeMove {
                id: 1,
                dx_mm: 7.0,
                dy_mm: 0.0,
            })
            .unwrap();
        let branch = engine.doc.clone();
        assert_eq!(branch.get_shape(1).unwrap().bounds().unwrap().x0, 9.0);
        assert_eq!(branch.kerf.width_mm, 0.25);
        assert!(!engine.redo());
        assert!(engine.undo());
        assert_eq!(engine.doc, original);
        assert!(engine.redo());
        assert_eq!(engine.doc, branch);
        assert!(!engine.redo());
        engine
            .run(Command::ShapeMove {
                id: 1,
                dx_mm: 1.0,
                dy_mm: 0.0,
            })
            .unwrap();
        assert_eq!(engine.doc.get_shape(1).unwrap().bounds().unwrap().x0, 10.0);
    }

    #[test]
    fn reset_after_undo_discards_old_redo_and_new_branch_roundtrips() {
        let mut engine = Engine::default();
        engine.run(Command::KerfSet { width_mm: 0.25 }).unwrap();
        engine
            .run(Command::ShapeAddRect {
                x: 2.0,
                y: 3.0,
                width: 5.0,
                height: 5.0,
            })
            .unwrap();
        let original = engine.doc.clone();
        engine
            .run(Command::ShapeMove {
                id: 1,
                dx_mm: 10.0,
                dy_mm: 0.0,
            })
            .unwrap();
        assert!(engine.undo());
        assert_eq!(engine.doc, original);
        engine
            .run(Command::DocumentNew {
                width_mm: 80.0,
                height_mm: 90.0,
            })
            .unwrap();
        let reset = engine.doc.clone();
        assert!(!engine.redo());
        assert_eq!(reset.shape_count(), 0);
        assert_eq!((reset.board.width_mm, reset.board.height_mm), (80.0, 90.0));
        assert_eq!(reset.kerf.width_mm, 0.25);
        engine
            .run(Command::ShapeAddRect {
                x: 6.0,
                y: 7.0,
                width: 4.0,
                height: 4.0,
            })
            .unwrap();
        let branch = engine.doc.clone();
        assert!(engine.undo());
        assert_eq!(engine.doc, reset);
        assert!(engine.undo());
        assert_eq!(engine.doc, original);
        assert!(engine.redo());
        assert_eq!(engine.doc, reset);
        assert!(engine.redo());
        assert_eq!(engine.doc, branch);
        assert!(!engine.redo());
        let id = branch.shapes().next().unwrap().id;
        engine
            .run(Command::ShapeMove {
                id,
                dx_mm: 2.0,
                dy_mm: 0.0,
            })
            .unwrap();
        assert_eq!(engine.doc.get_shape(id).unwrap().bounds().unwrap().x0, 8.0);
    }

    #[test]
    fn failed_commands_after_reset_do_not_add_history_or_damage_mappings() {
        let mut engine = Engine::default();
        engine.run(Command::KerfSet { width_mm: 0.25 }).unwrap();
        engine
            .run(Command::ShapeAddRect {
                x: 2.0,
                y: 3.0,
                width: 5.0,
                height: 5.0,
            })
            .unwrap();
        let original = engine.doc.clone();
        engine
            .run(Command::DocumentNew {
                width_mm: 80.0,
                height_mm: 90.0,
            })
            .unwrap();
        let reset = engine.doc.clone();
        for command in [
            Command::ShapeMove {
                id: 99,
                dx_mm: 1.0,
                dy_mm: 0.0,
            },
            Command::KerfSet { width_mm: -1.0 },
            Command::DocumentNew {
                width_mm: 0.0,
                height_mm: 90.0,
            },
        ] {
            assert!(engine.run(command).is_err());
            assert_eq!(engine.doc, reset);
        }
        assert!(engine.undo());
        assert_eq!(engine.doc, original);
        assert!(engine.redo());
        assert_eq!(engine.doc, reset);
        assert!(!engine.redo());
        engine
            .run(Command::ShapeAddRect {
                x: 6.0,
                y: 7.0,
                width: 4.0,
                height: 4.0,
            })
            .unwrap();
        engine
            .run(Command::ShapeMove {
                id: 1,
                dx_mm: 2.0,
                dy_mm: 0.0,
            })
            .unwrap();
        assert_eq!(engine.doc.get_shape(1).unwrap().bounds().unwrap().x0, 8.0);
        assert!(engine.undo());
        assert_eq!(engine.doc.get_shape(1).unwrap().bounds().unwrap().x0, 6.0);
    }

    #[test]
    fn failed_commands_after_undoing_reset_preserve_both_redo_steps() {
        let mut engine = Engine::default();
        engine
            .run(Command::ShapeAddRect {
                x: 2.0,
                y: 3.0,
                width: 5.0,
                height: 5.0,
            })
            .unwrap();
        let original = engine.doc.clone();
        engine
            .run(Command::DocumentNew {
                width_mm: 80.0,
                height_mm: 90.0,
            })
            .unwrap();
        let reset = engine.doc.clone();
        engine
            .run(Command::ShapeAddRect {
                x: 6.0,
                y: 7.0,
                width: 4.0,
                height: 4.0,
            })
            .unwrap();
        let edited = engine.doc.clone();
        assert!(engine.undo());
        assert!(engine.undo());
        assert_eq!(engine.doc, original);
        for command in [
            Command::ShapeMove {
                id: 99,
                dx_mm: 1.0,
                dy_mm: 0.0,
            },
            Command::DocumentNew {
                width_mm: 0.0,
                height_mm: 90.0,
            },
        ] {
            assert!(engine.run(command).is_err());
            assert_eq!(engine.doc, original);
        }
        assert!(engine.redo());
        assert_eq!(engine.doc, reset);
        assert!(engine.redo());
        assert_eq!(engine.doc, edited);
        assert!(!engine.redo());
        engine
            .run(Command::ShapeMove {
                id: 1,
                dx_mm: 2.0,
                dy_mm: 0.0,
            })
            .unwrap();
        assert_eq!(engine.doc.get_shape(1).unwrap().bounds().unwrap().x0, 8.0);
        assert!(engine.undo());
        assert_eq!(engine.doc, edited);
    }

    #[test]
    fn invalid_multi_shape_commands_after_reset_preserve_history_and_editability() {
        let mut engine = Engine::default();
        engine.run(Command::KerfSet { width_mm: 0.25 }).unwrap();
        let original = engine.doc.clone();
        engine
            .run(Command::DocumentNew {
                width_mm: 80.0,
                height_mm: 90.0,
            })
            .unwrap();
        let reset = engine.doc.clone();
        engine
            .run(Command::ShapeAddPaths {
                shapes: vec![
                    (rect_path(1.0, 2.0, 5.0, 5.0), CutStyle::Cut),
                    (rect_path(20.0, 2.0, 5.0, 5.0), CutStyle::Engrave),
                ],
            })
            .unwrap();
        let shapes = engine.doc.clone();
        engine
            .run(Command::ShapesTransform {
                ids: vec![1, 2],
                dx_mm: 3.0,
                dy_mm: 0.0,
                scale_x: 1.0,
                scale_y: 1.0,
                degrees: 0.0,
            })
            .unwrap();
        let moved = engine.doc.clone();
        assert!(engine.undo());
        assert_eq!(engine.doc, shapes);
        for command in [
            Command::ShapesTransform {
                ids: vec![1, 99],
                dx_mm: 5.0,
                dy_mm: 0.0,
                scale_x: 1.0,
                scale_y: 1.0,
                degrees: 0.0,
            },
            Command::ShapesAlign {
                ids: vec![1, 1],
                alignment: Alignment::Left,
                to_board: false,
            },
            Command::ShapePathfinder {
                ids: vec![1, 99],
                operation: BooleanOperation::Union,
            },
        ] {
            assert!(engine.run(command).is_err());
            assert_eq!(engine.doc, shapes);
        }
        assert!(engine.redo());
        assert_eq!(engine.doc, moved);
        assert!(!engine.redo());
        assert!(engine.undo());
        assert_eq!(engine.doc, shapes);
        assert!(engine.undo());
        assert_eq!(engine.doc, reset);
        assert!(engine.undo());
        assert_eq!(engine.doc, original);
        assert!(engine.redo());
        assert_eq!(engine.doc, reset);
        assert!(engine.redo());
        assert_eq!(engine.doc, shapes);
        assert!(engine.redo());
        assert_eq!(engine.doc, moved);
        engine
            .run(Command::ShapesTransform {
                ids: vec![1, 2],
                dx_mm: 2.0,
                dy_mm: 0.0,
                scale_x: 1.0,
                scale_y: 1.0,
                degrees: 0.0,
            })
            .unwrap();
        assert_eq!(engine.doc.get_shape(1).unwrap().bounds().unwrap().x0, 6.0);
        assert_eq!(engine.doc.get_shape(2).unwrap().bounds().unwrap().x0, 25.0);
        assert!(engine.undo());
        assert_eq!(engine.doc, moved);
    }

    #[test]
    fn undo_redo() {
        let mut engine = Engine::default();
        engine
            .run(Command::ShapeAddRect {
                x: 5.0,
                y: 5.0,
                width: 10.0,
                height: 10.0,
            })
            .unwrap();
        assert!(engine.undo());
        assert_eq!(engine.doc.shape_count(), 0);
        assert!(engine.redo());
        assert_eq!(engine.doc.shape_count(), 1);
        assert!(engine.undo());
        assert_eq!(engine.doc.shape_count(), 0);
        assert!(!engine.undo(), "nothing more to undo");
    }

    #[test]
    fn revision_changes_on_edit_undo_and_redo() {
        let mut engine = Engine::default();
        let start = engine.revision();
        engine
            .run(Command::ShapeAddRect {
                x: 0.0,
                y: 0.0,
                width: 5.0,
                height: 5.0,
            })
            .unwrap();
        let edited = engine.revision();
        assert_ne!(edited, start, "an edit bumps the revision");
        assert!(engine.undo());
        let undone = engine.revision();
        assert_ne!(undone, edited, "undo bumps the revision");
        assert!(engine.redo());
        assert_ne!(engine.revision(), undone, "redo bumps the revision");
    }

    #[test]
    fn vectorcraft_shape_primitives_add_cut_shapes_and_roundtrip_through_history() {
        let mut engine = Engine::default();
        for command in [
            Command::ShapeAddEllipse {
                x: 5.0,
                y: 8.0,
                width: 12.0,
                height: 6.0,
            },
            Command::ShapeAddPolygon {
                cx: 30.0,
                cy: 20.0,
                radius: 8.0,
                sides: 6,
                rotation: 15.0,
            },
            Command::ShapeAddStar {
                cx: 50.0,
                cy: 20.0,
                radius: 10.0,
                inner_radius: 4.0,
                points: 5,
                rotation: 0.0,
            },
        ] {
            assert!(matches!(
                engine.run(command).unwrap(),
                Effect::ShapeAdded { .. }
            ));
        }
        assert_eq!(engine.doc.shape_count(), 3);
        assert_eq!(
            super::document::style_of_shape(&engine.doc, 1),
            CutStyle::Cut
        );
        assert_eq!(
            engine.doc.get_shape(1).unwrap().bounds(),
            Some(kurbo::Rect::new(5.0, 8.0, 17.0, 14.0))
        );
        assert_eq!(
            engine.doc.get_shape(2).unwrap().bounds().unwrap().center(),
            kurbo::Point::new(30.0, 20.0)
        );
        let star_bounds = engine.doc.get_shape(3).unwrap().bounds().unwrap();
        assert!(star_bounds.width() > 15.0);
        assert!(star_bounds.height() > 15.0);
        assert!(engine.undo());
        assert_eq!(engine.doc.shape_count(), 2);
        assert!(engine.redo());
        assert_eq!(engine.doc.shape_count(), 3);
    }

    #[test]
    fn vectorcraft_shape_primitives_reject_out_of_range_geometry() {
        let mut engine = Engine::default();
        for command in [
            Command::ShapeAddEllipse {
                x: 0.0,
                y: 0.0,
                width: f64::INFINITY,
                height: 1.0,
            },
            Command::ShapeAddPolygon {
                cx: 0.0,
                cy: 0.0,
                radius: 1.0,
                sides: 2,
                rotation: 0.0,
            },
            Command::ShapeAddStar {
                cx: 0.0,
                cy: 0.0,
                radius: 5.0,
                inner_radius: 6.0,
                points: 5,
                rotation: 0.0,
            },
            Command::ShapeAddRoundedRect {
                x: 0.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
                radius: -1.0,
            },
        ] {
            assert!(engine.run(command).is_err());
            assert_eq!(engine.doc.shape_count(), 0);
        }
    }

    #[test]
    fn bad_params_are_errors_not_panics() {
        let mut engine = Engine::default();
        assert!(
            engine
                .run(Command::ShapeAddRect {
                    x: 0.0,
                    y: 0.0,
                    width: -3.0,
                    height: 2.0
                })
                .is_err()
        );
        assert!(
            engine
                .run(Command::ShapeAddRect {
                    x: f64::NAN,
                    y: 0.0,
                    width: 1.0,
                    height: 1.0
                })
                .is_err()
        );
        assert!(engine.run(Command::ShapeRemove { id: 42 }).is_err());
        assert!(engine.run(Command::KerfSet { width_mm: -1.0 }).is_err());
        assert!(
            engine
                .run(Command::DocumentNew {
                    width_mm: 0.0,
                    height_mm: 100.0
                })
                .is_err()
        );
        assert!(matches!(
            engine.run(Command::LayerAdd {
                name: "  ".to_string(),
                operation: None
            }),
            Err(EngineError::Invalid(_))
        ));
    }

    #[test]
    fn commands_roundtrip_json() {
        let command = Command::ShapeAddRect {
            x: 1.0,
            y: 2.0,
            width: 3.0,
            height: 4.0,
        };
        let json = serde_json::to_string(&command).unwrap();
        let back: Command = serde_json::from_str(&json).unwrap();
        assert_eq!(command, back);
        assert!(json.contains("\"command\""), "tagged: {json}");
    }

    #[test]
    fn kerf_set_flows_into_doc() {
        let mut engine = Engine::default();
        engine.run(Command::KerfSet { width_mm: 0.25 }).unwrap();
        assert_eq!(engine.doc.kerf.width_mm, 0.25);
        assert!(engine.doc.kerf.apply_to_exports);
    }

    #[test]
    fn board_path_style_and_layer_commands_roundtrip_undo_redo() {
        let mut engine = Engine::default();
        assert!(!engine.can_undo());
        engine
            .run(Command::DocumentSetBoard {
                width_mm: 304.8,
                height_mm: 609.6,
            })
            .unwrap();
        assert_eq!(engine.doc.board.width_mm, 304.8);
        assert_eq!(engine.doc.board.height_mm, 609.6);
        assert!(engine.can_undo());

        engine
            .run(Command::ShapeAddRect {
                x: 10.0,
                y: 10.0,
                width: 20.0,
                height: 20.0,
            })
            .unwrap();
        let mut updated_path = BezPath::new();
        updated_path.move_to(kurbo::Point::new(5.0, 5.0));
        updated_path.line_to(kurbo::Point::new(35.0, 5.0));
        updated_path.line_to(kurbo::Point::new(20.0, 35.0));
        updated_path.close_path();
        engine
            .run(Command::ShapeSetPath {
                id: 1,
                path: updated_path.clone(),
            })
            .unwrap();
        assert_eq!(engine.doc.get_shape(1).unwrap().path, updated_path);

        engine
            .run(Command::ShapesSetStyle {
                ids: vec![1],
                style: CutStyle::Engrave,
            })
            .unwrap();
        assert_eq!(
            super::document::style_of_shape(&engine.doc, 1),
            CutStyle::Engrave
        );
        assert!(
            engine
                .doc
                .operations
                .iter()
                .any(|o| o.kind == stencilcraft_doc::OperationKind::Engrave)
        );

        // Operations carry visibility now; the single geometry layer stays.
        let op_id = engine
            .doc
            .operations
            .iter()
            .find(|o| o.kind == stencilcraft_doc::OperationKind::Engrave)
            .unwrap()
            .id;
        engine
            .run(Command::Document(
                super::document::DocumentCommand::OperationSetVisible {
                    id: op_id,
                    visible: false,
                },
            ))
            .unwrap();
        assert!(
            !engine
                .doc
                .operations
                .iter()
                .find(|o| o.id == op_id)
                .unwrap()
                .visible
        );

        engine.run(Command::LayerRemove { index: 0 }).unwrap_err();
        assert_eq!(engine.doc.layers.len(), 1);
        // The base layer cannot be removed.
        assert!(engine.run(Command::LayerRemove { index: 0 }).is_err());

        assert!(engine.undo());
        assert!(engine.can_redo());
    }

    #[test]
    fn bridges_hold_islands_and_leave_plain_shapes() {
        // A square ring: its middle is an island that would fall out.
        let mut ring = kurbo::BezPath::new();
        for (a, b) in [(0.0, 40.0), (10.0, 30.0)] {
            ring.move_to((a, a));
            ring.line_to((b, a));
            ring.line_to((b, b));
            ring.line_to((a, b));
            ring.close_path();
        }
        let mut engine = Engine::default();
        let Effect::ShapesAdded { ids } = engine
            .run(Command::ShapeAddPaths {
                shapes: vec![(ring, CutStyle::Cut)],
            })
            .unwrap()
        else {
            panic!("added");
        };
        let effect = engine
            .run(
                serde_json::from_value(serde_json::json!({
                    "command": "shapes.bridge", "params": {"ids": ids, "width_mm": 2.0}
                }))
                .unwrap(),
            )
            .unwrap();
        // Two vertical bridges split the ring into a left and a right piece.
        assert_eq!(engine.doc.shape_count(), 2, "{effect:?}");
        for shape in engine.doc.shapes() {
            let b = kurbo::Shape::bounding_box(&shape.path);
            assert!(
                b.x1 <= 19.0 + 1e-6 || b.x0 >= 21.0 - 1e-6,
                "a 2 mm gap at x = 20: {b:?}"
            );
        }
        assert!(engine.undo());
        assert_eq!(engine.doc.shape_count(), 1);
        // A plain square has no island and is left alone.
        engine
            .run(Command::ShapeAddRect {
                x: 100.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            })
            .unwrap();
        let square = engine.doc.shapes().last().map(|s| s.id).unwrap();
        let error = engine
            .run(Command::ShapesBridge {
                ids: vec![square],
                width_mm: 2.0,
                direction: cut_tools::BridgeDirection::Both,
            })
            .unwrap_err();
        assert!(error.to_string().contains("no islands"), "{error}");
        assert_eq!(engine.doc.shape_count(), 2);
        assert!(
            engine
                .run(Command::ShapesBridge {
                    ids: vec![square],
                    width_mm: f64::NAN,
                    direction: cut_tools::BridgeDirection::Both,
                })
                .is_err()
        );
    }

    #[test]
    fn trace_by_colour_makes_a_filled_layer_per_colour() {
        use craft_raster_codecs::common::{Pixel, Pixels};
        // Red left half, blue right half, white margin.
        let pixels = Pixels::from_fn(60, 30, |x, y| {
            if !(5..55).contains(&x) || !(5..25).contains(&y) {
                Pixel([255, 255, 255, 255])
            } else if x < 30 {
                Pixel([220, 30, 30, 255])
            } else {
                Pixel([30, 30, 220, 255])
            }
        });
        let placed = stencilcraft_raster::place(&pixels, "two", 100.0).unwrap();
        let mut engine = Engine::default();
        let Effect::ImageAdded { id } = engine.run(Command::ImagePlace { image: placed }).unwrap()
        else {
            panic!("image");
        };
        let layers_before = engine.doc.layers.len();
        let Effect::ShapesAdded { ids } = engine
            .run(Command::ImageTraceColours {
                id,
                colours: vec!["#dc1e1e".into(), "#1e1edc".into()],
                ignore: vec!["#ffffff".into()],
                options: Default::default(),
                area: None,
            })
            .unwrap()
        else {
            panic!("shapes");
        };
        assert_eq!(ids.len(), 2);
        assert_eq!(engine.doc.layers.len(), layers_before + 2);
        let red = engine.doc.get_shape(ids[0]).unwrap();
        assert_eq!(red.production.fill_color.as_deref(), Some("#dc1e1e"));
        let (rb, bb) = (
            kurbo::Shape::bounding_box(&red.path),
            kurbo::Shape::bounding_box(&engine.doc.get_shape(ids[1]).unwrap().path),
        );
        assert!(rb.x1 <= bb.x0 + 1.0, "red is left of blue: {rb:?} {bb:?}");
        assert!(engine.undo());
        assert_eq!(engine.doc.layers.len(), layers_before);
        for bad in [vec![], vec!["red".to_string()]] {
            assert!(
                engine
                    .run(Command::ImageTraceColours {
                        id,
                        colours: bad,
                        ignore: Vec::new(),
                        options: Default::default(),
                        area: None,
                    })
                    .is_err()
            );
        }
    }

    #[test]
    fn despeckle_and_smooth_edit_the_image_in_one_step_each() {
        use craft_raster_codecs::common::{Pixel, Pixels};
        let pixels = Pixels::from_fn(20, 20, |x, y| match (x, y) {
            (3, 3) => Pixel([0, 0, 0, 255]),
            _ if x >= 10 => Pixel([0, 0, 0, 255]),
            _ => Pixel([0, 0, 0, 0]),
        });
        let placed = stencilcraft_raster::place(&pixels, "specks", 100.0).unwrap();
        let mut engine = Engine::default();
        let Effect::ImageAdded { id } = engine.run(Command::ImagePlace { image: placed }).unwrap()
        else {
            panic!("image");
        };
        engine
            .run(Command::ImageDespeckle { id, area_px: 4 })
            .unwrap();
        let after = stencilcraft_raster::image_pixels(engine.doc.get_image(id).unwrap()).unwrap();
        assert_eq!(after.get_pixel(3, 3).0[3], 0, "the speck is gone");
        assert_eq!(after.get_pixel(15, 5).0[3], 255, "the block stays");
        engine
            .run(Command::ImageSmooth { id, radius_px: 1 })
            .unwrap();
        assert!(engine.undo() && engine.undo(), "one undo step each");
        assert!(
            engine
                .run(Command::ImageSmooth { id, radius_px: 0 })
                .is_err()
        );
    }

    #[test]
    fn reduce_colours_snaps_an_image_to_its_main_colours_in_one_step() {
        use craft_raster_codecs::common::{Pixel, Pixels};
        let pixels = Pixels::from_fn(30, 10, |x, _| match x / 10 {
            0 => Pixel([200, 10, 10, 255]),
            1 => Pixel([205, 15, 12, 255]),
            _ => Pixel([10, 10, 200, 255]),
        });
        let placed = stencilcraft_raster::place(&pixels, "three", 100.0).unwrap();
        let mut engine = Engine::default();
        let Effect::ImageAdded { id } = engine.run(Command::ImagePlace { image: placed }).unwrap()
        else {
            panic!("image");
        };
        engine
            .run(Command::ImageReduceColours { id, colours: 2 })
            .unwrap();
        let after = stencilcraft_raster::image_pixels(engine.doc.get_image(id).unwrap()).unwrap();
        assert_eq!(
            after.get_pixel(2, 2),
            after.get_pixel(12, 2),
            "the two reds become one"
        );
        assert_ne!(after.get_pixel(2, 2), after.get_pixel(25, 2));
        assert!(engine.undo());
        assert!(
            engine
                .run(Command::ImageReduceColours { id, colours: 0 })
                .is_err()
        );
    }

    #[test]
    fn erase_brush_clears_along_a_stroke_in_one_step() {
        use craft_raster_codecs::common::{Pixel, Pixels};
        let pixels = Pixels::from_pixel(40, 20, Pixel([10, 10, 10, 255]));
        // 254 dpi: 10 px a millimetre.
        let placed = stencilcraft_raster::place(&pixels, "dark", 254.0).unwrap();
        let mut engine = Engine::default();
        let Effect::ImageAdded { id } = engine.run(Command::ImagePlace { image: placed }).unwrap()
        else {
            panic!("image");
        };
        engine
            .run(Command::ImageEraseBrush {
                id,
                points_mm: vec![[0.5, 1.0], [3.5, 1.0]],
                radius_mm: 0.3,
            })
            .unwrap();
        let after = stencilcraft_raster::image_pixels(engine.doc.get_image(id).unwrap()).unwrap();
        assert_eq!(after.get_pixel(20, 10).0[3], 0, "under the stroke");
        assert_eq!(after.get_pixel(20, 2).0[3], 255, "beside it");
        assert!(engine.undo());
        let back = stencilcraft_raster::image_pixels(engine.doc.get_image(id).unwrap()).unwrap();
        assert_eq!(back.get_pixel(20, 10).0[3], 255, "one undo step");
        assert!(
            engine
                .run(Command::ImageEraseBrush {
                    id,
                    points_mm: vec![],
                    radius_mm: 1.0
                })
                .is_err()
        );
    }

    #[test]
    fn erase_colour_clears_the_picked_region_in_one_step() {
        use craft_raster_codecs::common::{Pixel, Pixels};
        let pixels = Pixels::from_fn(20, 10, |x, _| {
            if x < 10 {
                Pixel([200, 10, 10, 255])
            } else {
                Pixel([255, 255, 255, 255])
            }
        });
        // 100 dpi: 20 px is 5.08 mm.
        let placed = stencilcraft_raster::place(&pixels, "two", 100.0).unwrap();
        let mut engine = Engine::default();
        let Effect::ImageAdded { id } = engine.run(Command::ImagePlace { image: placed }).unwrap()
        else {
            panic!("image");
        };
        let erase = |x_mm: f64| Command::ImageEraseColour {
            id,
            x_mm,
            y_mm: 1.0,
            tolerance: 10.0,
            contiguous: true,
        };
        engine.run(erase(1.0)).unwrap();
        let after = stencilcraft_raster::image_pixels(engine.doc.get_image(id).unwrap()).unwrap();
        assert_eq!(after.get_pixel(3, 5).0[3], 0, "the red half is cleared");
        assert_eq!(after.get_pixel(15, 5).0[3], 255, "the white half stays");
        assert!(engine.undo());
        let back = stencilcraft_raster::image_pixels(engine.doc.get_image(id).unwrap()).unwrap();
        assert_eq!(back.get_pixel(3, 5).0[3], 255, "one undo step");
        assert!(engine.run(erase(50.0)).is_err(), "off the image");
        assert!(engine.run(erase(f64::NAN)).is_err());
    }

    #[test]
    fn rectify_fits_a_photographed_page_to_the_page() {
        let pixels = craft_raster_codecs::common::Pixels::from_pixel(
            50,
            40,
            craft_raster_codecs::common::Pixel([200, 200, 200, 255]),
        );
        let placed = stencilcraft_raster::place(&pixels, "photo", 100.0).unwrap();
        let mut engine = Engine::default();
        let Effect::ImageAdded { id } = engine.run(Command::ImagePlace { image: placed }).unwrap()
        else {
            panic!("image");
        };
        engine
            .run(Command::ImageRectify {
                id,
                corners: [[5.0, 4.0], [45.0, 6.0], [44.0, 36.0], [6.0, 35.0]],
                width_mm: 100.0,
                height_mm: 80.0,
            })
            .unwrap();
        let image = engine.doc.get_image(id).unwrap();
        assert_eq!(
            (image.x_mm, image.y_mm, image.width_mm, image.height_mm),
            (0.0, 0.0, 100.0, 80.0)
        );
        assert_eq!(image.width_px, 1181, "300 dpi");
        assert!(engine.undo());
        assert_eq!(engine.doc.get_image(id).unwrap().width_px, 50);
        assert!(
            engine
                .run(Command::ImageRectify {
                    id,
                    corners: [[0.0, 0.0]; 4],
                    width_mm: 100.0,
                    height_mm: 80.0,
                })
                .is_err()
        );
    }

    #[test]
    fn history_lists_commands_through_undo_and_redo() {
        let mut engine = Engine::default();
        engine
            .run(Command::ShapeAddRect {
                x: 0.0,
                y: 0.0,
                width: 5.0,
                height: 5.0,
            })
            .unwrap();
        engine
            .run(Command::Document(
                crate::document::DocumentCommand::GridSet {
                    spacing_mm: 5.0,
                    subdivisions: 2,
                    visible: None,
                },
            ))
            .unwrap();
        let labels = engine.undo_labels();
        assert_eq!(labels.len(), 2, "{labels:?}");
        assert_eq!(labels[0], "shape.add-rect");
        assert_ne!(labels[1], "edit", "nested commands are named too");
        assert!(engine.undo());
        assert_eq!(engine.undo_labels(), vec!["shape.add-rect".to_string()]);
        assert_eq!(engine.redo_labels(), vec![labels[1].clone()]);
        assert!(engine.redo());
        assert_eq!(engine.undo_labels(), labels);
    }

    #[test]
    fn fit_image_to_board_centres_without_distortion_and_undo_restores_placement() {
        let mut engine = Engine::default();
        for (w, h) in [(20, 2), (2, 20)] {
            let pixels = craft_raster_codecs::common::Pixels::new(w, h);
            let image = stencilcraft_raster::place(&pixels, "photo", 300.0).unwrap();
            let Effect::ImageAdded { id } = engine.run(Command::ImagePlace { image }).unwrap()
            else {
                panic!("expected ImageAdded");
            };
            let original = engine.doc.images.clone();
            engine.run(Command::ImageFitBoard { id }).unwrap();
            let fitted = engine.doc.images.last().unwrap();
            let board = &engine.doc.board;
            assert!(
                (fitted.width_mm / fitted.height_mm - f64::from(w) / f64::from(h)).abs() < 1e-9
            );
            assert!((2.0 * fitted.x_mm + fitted.width_mm - board.width_mm).abs() < 1e-9);
            assert!((2.0 * fitted.y_mm + fitted.height_mm - board.height_mm).abs() < 1e-9);
            assert!(fitted.x_mm >= -1e-9 && fitted.y_mm >= -1e-9);
            assert!(fitted.x_mm.abs().min(fitted.y_mm.abs()) < 1e-9);
            assert!(engine.undo());
            assert_eq!(engine.doc.images, original);
        }
    }

    #[test]
    fn removing_shapes_and_images_together_is_one_undo_step() {
        let pixels = craft_raster_codecs::common::Pixels::from_fn(8, 8, |_, _| {
            craft_raster_codecs::common::Pixel([0, 0, 0, 255])
        });
        let mut engine = Engine::default();
        let mut ids = Vec::new();
        for x in [0.0, 20.0] {
            let mut image = stencilcraft_raster::place(&pixels, "p", 254.0).unwrap();
            image.x_mm = x;
            let Effect::ImageAdded { id } = engine.run(Command::ImagePlace { image }).unwrap()
            else {
                panic!("expected ImageAdded");
            };
            ids.push(id);
        }
        let Effect::ShapeAdded { id: shape } = engine
            .run(Command::ShapeAddRect {
                x: 50.0,
                y: 5.0,
                width: 10.0,
                height: 10.0,
            })
            .unwrap()
        else {
            panic!("expected ShapeAdded");
        };
        engine
            .run(Command::ObjectsRemove {
                shape_ids: vec![shape],
                image_ids: ids.clone(),
            })
            .unwrap();
        assert!(engine.doc.images.is_empty());
        assert_eq!(engine.doc.shape_count(), 0);
        assert!(engine.undo());
        assert_eq!(
            engine.doc.images.len(),
            2,
            "one undo brings both images back"
        );
        assert_eq!(engine.doc.shape_count(), 1, "and the shape");
        assert!(
            engine
                .run(Command::ObjectsRemove {
                    shape_ids: vec![],
                    image_ids: vec![9999],
                })
                .is_err()
        );
        assert_eq!(engine.doc.images.len(), 2, "a bad id removes nothing");
    }

    #[test]
    fn image_place_trace_detach_and_undo() {
        // A 20×20 px image at 10 px/mm with a dark 10 px square in the middle.
        let pixels = craft_raster_codecs::common::Pixels::from_fn(20, 20, |x, y| {
            if (5..15).contains(&x) && (5..15).contains(&y) {
                craft_raster_codecs::common::Pixel([0, 0, 0, 255])
            } else {
                craft_raster_codecs::common::Pixel([255, 255, 255, 255])
            }
        });
        let mut placed = stencilcraft_raster::place(&pixels, "sq", 254.0).unwrap();
        placed.x_mm = 5.0;
        let mut engine = Engine::default();
        let Effect::ImageAdded { id } = engine.run(Command::ImagePlace { image: placed }).unwrap()
        else {
            panic!("expected ImageAdded");
        };
        let json = serde_json::json!({"command": "image.trace", "params": {"id": id, "options": {"mode": "detach"}}});
        let command: Command = serde_json::from_value(json).unwrap();
        let Effect::ShapesAdded { ids } = engine.run(command).unwrap() else {
            panic!("expected ShapesAdded");
        };
        assert_eq!(ids.len(), 1);
        let bounds = engine.doc.get_shape(ids[0]).unwrap().bounds().unwrap();
        assert!(
            (bounds.x0 - 5.5).abs() < 1e-6 && (bounds.y0 - 0.5).abs() < 1e-6,
            "{bounds:?}"
        );
        assert!((bounds.width() - 1.0).abs() < 1e-6, "{bounds:?}");
        let detached = stencilcraft_raster::image_pixels(&engine.doc.images[0]).unwrap();
        assert_eq!(detached.get_pixel(10, 10)[3], 0);
        assert!(engine.undo());
        assert_eq!(engine.doc.shape_count(), 0);
        let restored = stencilcraft_raster::image_pixels(&engine.doc.images[0]).unwrap();
        assert_eq!(restored.get_pixel(10, 10)[3], 255);
        engine
            .run(Command::ImageRemoveBackground {
                id,
                tolerance: 10.0,
            })
            .unwrap();
        assert!(
            engine
                .run(Command::ImageTrace {
                    id: 999,
                    options: Default::default(),
                    style: CutStyle::Cut,
                    area: None,
                    compound: false,
                })
                .is_err()
        );
        assert!(
            engine
                .run(Command::ImageSetBounds {
                    id,
                    x: 0.0,
                    y: 0.0,
                    width: -1.0,
                    height: 1.0,
                    rotation_deg: None
                })
                .is_err()
        );
        engine
            .run(Command::Document(
                crate::document::DocumentCommand::OperationCreate {
                    name: "Photo".to_string(),
                    kind: stencilcraft_doc::OperationKind::Engrave,
                    settings: stencilcraft_doc::OperationSettings {
                        strategy: Some(stencilcraft_doc::Strategy::Raster),
                        ..Default::default()
                    },
                    color: None,
                    icon: None,
                    members: vec![id],
                },
            ))
            .unwrap();
        engine.run(Command::ImageRemove { id }).unwrap();
        assert!(engine.doc.images.is_empty());
        assert!(
            engine
                .doc
                .operations
                .iter()
                .all(|op| op.members.iter().all(|member| *member != id)),
            "removing the image drops it from the raster operation"
        );
        engine.doc.validate().expect("the document stays valid");
    }

    #[test]
    fn image_trace_area_is_one_compound_path_and_detaches_only_inside() {
        // 40×20 px at 10 px/mm: dark squares at x 5..15 and 25..35 (two shapes).
        let pixels = craft_raster_codecs::common::Pixels::from_fn(40, 20, |x, y| {
            let dark = (5..15).contains(&y) && ((5..15).contains(&x) || (25..35).contains(&x));
            craft_raster_codecs::common::Pixel(if dark {
                [0, 0, 0, 255]
            } else {
                [255, 255, 255, 255]
            })
        });
        let placed = stencilcraft_raster::place(&pixels, "two", 254.0).unwrap();
        let mut engine = Engine::default();
        let Effect::ImageAdded { id } = engine.run(Command::ImagePlace { image: placed }).unwrap()
        else {
            panic!("expected ImageAdded");
        };
        let trace = |area, compound, mode| Command::ImageTrace {
            id,
            options: stencilcraft_raster::TraceOptions {
                mode,
                ..Default::default()
            },
            style: CutStyle::Cut,
            area,
            compound,
        };
        let all = added(
            engine
                .run(trace(None, true, stencilcraft_raster::TraceMode::AllEdges))
                .unwrap(),
        );
        assert_eq!(all.len(), 1, "both squares in one compound path");
        assert!(engine.undo());
        // Only the right square's area, in detach mode.
        let right = added(
            engine
                .run(trace(
                    Some([2.0, 0.0, 2.0, 2.0]),
                    true,
                    stencilcraft_raster::TraceMode::Detach,
                ))
                .unwrap(),
        );
        assert_eq!(right.len(), 1);
        let bounds = engine.doc.get_shape(right[0]).unwrap().bounds().unwrap();
        assert!(
            (bounds.x0 - 2.5).abs() < 1e-6 && (bounds.width() - 1.0).abs() < 1e-6,
            "{bounds:?}"
        );
        let image = stencilcraft_raster::image_pixels(&engine.doc.images[0]).unwrap();
        assert_eq!(image.get_pixel(30, 10)[3], 0, "traced pixels cleared");
        assert_eq!(image.get_pixel(10, 10)[3], 255, "outside the area kept");
        assert!(
            engine
                .run(trace(
                    Some([100.0, 100.0, 5.0, 5.0]),
                    true,
                    stencilcraft_raster::TraceMode::AllEdges
                ))
                .is_err(),
            "an area off the image"
        );
        assert!(
            engine
                .run(trace(
                    Some([f64::NAN, 0.0, 1.0, 1.0]),
                    true,
                    stencilcraft_raster::TraceMode::AllEdges
                ))
                .is_err()
        );
    }

    /// An engine holding one 10 × 5 mm rectangle (id 1) at (10, 20) on a 200 × 100 board.
    fn one_rect() -> Engine {
        let mut engine = Engine::default();
        engine
            .run(Command::DocumentSetBoard {
                width_mm: 200.0,
                height_mm: 100.0,
            })
            .unwrap();
        engine
            .run(Command::ShapeAddRect {
                x: 10.0,
                y: 20.0,
                width: 10.0,
                height: 5.0,
            })
            .unwrap();
        engine
    }

    fn added(effect: Effect) -> Vec<u64> {
        match effect {
            Effect::ShapesAdded { ids } => ids,
            other => panic!("expected ShapesAdded, got {other:?}"),
        }
    }

    fn bounds_of(engine: &Engine, id: u64) -> kurbo::Rect {
        engine.doc.get_shape(id).unwrap().bounds().unwrap()
    }

    fn assert_rect(actual: kurbo::Rect, expected: (f64, f64, f64, f64)) {
        let (x0, y0, x1, y1) = expected;
        for (a, e) in [
            (actual.x0, x0),
            (actual.y0, y0),
            (actual.x1, x1),
            (actual.y1, y1),
        ] {
            assert!((a - e).abs() < 1e-9, "{actual:?} vs {expected:?}");
        }
    }

    /// Runs `command`, checks one undo restores the document and redo replays it.
    fn run_undoable(engine: &mut Engine, command: Command) -> Vec<u64> {
        let before = engine.doc.clone();
        let ids = added(engine.run(command).unwrap());
        let after = engine.doc.clone();
        assert!(engine.undo());
        assert_eq!(engine.doc, before, "undo restores the document");
        assert!(engine.redo());
        assert_eq!(engine.doc, after, "redo replays the command");
        ids
    }

    #[test]
    fn replicate_side_places_one_copy_edge_to_edge() {
        for (side, expected) in [
            (Side::Right, (22.0, 20.0, 32.0, 25.0)),
            (Side::Left, (-2.0, 20.0, 8.0, 25.0)),
            (Side::Above, (10.0, 27.0, 20.0, 32.0)),
            (Side::Below, (10.0, 13.0, 20.0, 18.0)),
        ] {
            let mut engine = one_rect();
            let ids = run_undoable(
                &mut engine,
                Command::ShapesReplicateSide {
                    ids: vec![1],
                    side,
                    gap_mm: 2.0,
                },
            );
            assert_eq!(ids.len(), 1);
            assert_eq!(engine.doc.shape_count(), 2);
            assert_rect(bounds_of(&engine, ids[0]), expected);
        }
    }

    #[test]
    fn replicate_array_builds_rows_and_columns() {
        let mut engine = one_rect();
        let ids = run_undoable(
            &mut engine,
            Command::ShapesReplicateArray {
                ids: vec![1],
                axis: DistributionAxis::Horizontal,
                count: 4,
                gap_mm: 1.0,
            },
        );
        assert_eq!(ids.len(), 3, "count includes the original");
        for (k, id) in ids.iter().enumerate() {
            let x0 = 10.0 + 11.0 * (k + 1) as f64;
            assert_rect(bounds_of(&engine, *id), (x0, 20.0, x0 + 10.0, 25.0));
        }
        let mut engine = one_rect();
        let ids = run_undoable(
            &mut engine,
            Command::ShapesReplicateArray {
                ids: vec![1],
                axis: DistributionAxis::Vertical,
                count: 3,
                gap_mm: 0.5,
            },
        );
        assert_rect(bounds_of(&engine, ids[1]), (10.0, 31.0, 20.0, 36.0));
    }

    #[test]
    fn replicate_fill_covers_the_board_with_whole_copies() {
        let mut engine = one_rect();
        let ids = run_undoable(
            &mut engine,
            Command::ShapesReplicateFill {
                ids: vec![1],
                gap_mm: 0.0,
            },
        );
        // The 10 × 5 grid through (10, 20) tiles the 200 × 100 board exactly.
        assert_eq!(ids.len(), 20 * 20 - 1);
        let all = engine
            .doc
            .shapes()
            .filter_map(|shape| shape.bounds())
            .reduce(|a, b| a.union(b))
            .unwrap();
        assert_rect(all, (0.0, 0.0, 200.0, 100.0));

        let mut engine = one_rect();
        let ids = added(
            engine
                .run(Command::ShapesReplicateFill {
                    ids: vec![1],
                    gap_mm: 3.0,
                })
                .unwrap(),
        );
        // Pitch 13 × 8: columns at x0 = 10 − 13k ≥ 0 … ≤ 190, rows at 20 − 8k ≥ 0 … ≤ 95.
        let columns = (0..).take_while(|k| 10 + 13 * k <= 190).count()
            + (1..).take_while(|k| 10 - 13 * k >= 0).count();
        let rows = (0..).take_while(|k| 20 + 8 * k <= 95).count()
            + (1..).take_while(|k| 20 - 8 * k >= 0).count();
        assert_eq!(ids.len(), columns * rows - 1);
        for id in ids {
            let b = bounds_of(&engine, id);
            assert!(b.x0 >= -1e-9 && b.y0 >= -1e-9 && b.x1 <= 200.0 + 1e-9 && b.y1 <= 100.0 + 1e-9);
        }
    }

    #[test]
    fn mirror_copy_flips_and_sits_beside_the_selection() {
        // A right triangle with its right angle at the bottom-left.
        let mut triangle = BezPath::new();
        triangle.move_to((0.0, 0.0));
        triangle.line_to((10.0, 0.0));
        triangle.line_to((0.0, 6.0));
        triangle.close_path();
        let mut engine = Engine::default();
        engine
            .run(Command::ShapeAddPath {
                path: triangle,
                style: CutStyle::Cut,
            })
            .unwrap();
        let ids = run_undoable(
            &mut engine,
            Command::ShapesMirrorCopy {
                ids: vec![1],
                side: Side::Right,
                gap_mm: 1.0,
            },
        );
        let copy = &engine.doc.get_shape(ids[0]).unwrap().path;
        assert_rect(kurbo::Shape::bounding_box(copy), (11.0, 0.0, 21.0, 6.0));
        // The right angle moved to the bottom-right: (21, 6) is the flipped apex.
        let points: Vec<kurbo::Point> = copy
            .elements()
            .iter()
            .filter_map(|e| e.end_point())
            .collect();
        assert!(
            points
                .iter()
                .any(|p| (*p - kurbo::Point::new(21.0, 6.0)).hypot() < 1e-9)
        );
        assert!(
            points
                .iter()
                .any(|p| (*p - kurbo::Point::new(21.0, 0.0)).hypot() < 1e-9)
        );

        let ids = added(
            engine
                .run(Command::ShapesMirrorCopy {
                    ids: vec![1],
                    side: Side::Below,
                    gap_mm: 0.0,
                })
                .unwrap(),
        );
        let copy = &engine.doc.get_shape(ids[0]).unwrap().path;
        assert_rect(kurbo::Shape::bounding_box(copy), (0.0, -6.0, 10.0, 0.0));
        let points: Vec<kurbo::Point> = copy
            .elements()
            .iter()
            .filter_map(|e| e.end_point())
            .collect();
        assert!(
            points
                .iter()
                .any(|p| (*p - kurbo::Point::new(0.0, -6.0)).hypot() < 1e-9)
        );
    }

    #[test]
    fn half_turn_rotate_copies_fan_over_180_degrees() {
        // Silhouette's Rotate Three Copies: four in all, 45° apart.
        let mut engine = one_rect();
        let ids = run_undoable(
            &mut engine,
            Command::ShapesRotateCopies {
                ids: vec![1],
                count: 4,
                half_turn: true,
            },
        );
        assert_eq!(ids.len(), 3);
        // The second copy is the quarter turn; the others are diagonal (wider than both).
        assert_rect(bounds_of(&engine, ids[1]), (12.5, 17.5, 17.5, 27.5));
        let diagonal = bounds_of(&engine, ids[0]);
        assert!(
            diagonal.width() > 10.0 && diagonal.height() > 10.0,
            "{diagonal:?}"
        );
    }

    #[test]
    fn rotate_copies_spin_about_the_selection_centre() {
        let mut engine = one_rect();
        let ids = run_undoable(
            &mut engine,
            Command::ShapesRotateCopies {
                ids: vec![1],
                count: 4,
                half_turn: false,
            },
        );
        assert_eq!(ids.len(), 3);
        // Centre (15, 22.5): a quarter turn swaps width and height, a half turn is the
        // original footprint again.
        assert_rect(bounds_of(&engine, ids[0]), (12.5, 17.5, 17.5, 27.5));
        assert_rect(bounds_of(&engine, ids[1]), (10.0, 20.0, 20.0, 25.0));
        assert_rect(bounds_of(&engine, ids[2]), (12.5, 17.5, 17.5, 27.5));
    }

    #[test]
    fn offset_adds_outlines_and_supports_internal_offsets() {
        for (distance, join, expected) in [
            (1.0, JoinStyle::Miter, (9.0, 19.0, 21.0, 26.0)),
            (1.0, JoinStyle::Round, (9.0, 19.0, 21.0, 26.0)),
            (-1.0, JoinStyle::Round, (11.0, 21.0, 19.0, 24.0)),
        ] {
            let mut engine = one_rect();
            let ids = run_undoable(
                &mut engine,
                Command::ShapesOffset {
                    ids: vec![1],
                    distance_mm: distance,
                    join,
                    miter_limit: 4.0,
                    weld: false,
                },
            );
            assert_eq!(engine.doc.shape_count(), 2, "the original stays");
            assert_rect(bounds_of(&engine, ids[0]), expected);
        }
        // Defaults come from serde: miter join, corner limit 4.
        let command: Command = serde_json::from_str(
            r#"{"command":"shapes.offset","params":{"ids":[1],"distance_mm":-0.5}}"#,
        )
        .unwrap();
        assert_eq!(
            command,
            Command::ShapesOffset {
                ids: vec![1],
                distance_mm: -0.5,
                join: JoinStyle::Miter,
                miter_limit: 4.0,
                weld: false,
            }
        );
    }

    #[test]
    fn offset_weld_unites_overlapping_outlines() {
        let mut engine = Engine::default();
        for x in [0.0, 8.0] {
            engine
                .run(Command::ShapeAddRect {
                    x,
                    y: 0.0,
                    width: 10.0,
                    height: 10.0,
                })
                .unwrap();
        }
        let ids: Vec<u64> = engine.doc.shapes().map(|s| s.id).collect();
        let run = |engine: &mut Engine, weld| {
            let before = engine.doc.shape_count();
            engine
                .run(Command::ShapesOffset {
                    ids: ids.clone(),
                    distance_mm: 2.0,
                    join: JoinStyle::Round,
                    miter_limit: 4.0,
                    weld,
                })
                .unwrap();
            engine.doc.shape_count() - before
        };
        assert_eq!(run(&mut engine, false), 2, "one offset per shape");
        assert!(engine.undo());
        assert_eq!(
            run(&mut engine, true),
            1,
            "overlapping offsets weld into one"
        );
        let welded = engine.doc.shapes().last().map(|s| s.path.clone()).unwrap();
        let b = kurbo::Shape::bounding_box(&welded);
        assert!(
            (b.x0 + 2.0).abs() < 1e-3 && (b.y0 + 2.0).abs() < 1e-3 && (b.x1 - 20.0).abs() < 1e-3,
            "the weld keeps every offset corner: {b:?}"
        );
        // Every point of the outline is 2 mm outside the squares: no corner is cut short.
        let mut points = Vec::new();
        kurbo::flatten(welded.iter(), 0.01, |el| {
            if let kurbo::PathEl::LineTo(p) | kurbo::PathEl::MoveTo(p) = el {
                points.push(p);
            }
        });
        let gap = |p: kurbo::Point| {
            [(0.0, 10.0), (8.0, 18.0)]
                .iter()
                .map(|(x0, x1)| {
                    let dx = (x0 - p.x).max(p.x - x1).max(0.0);
                    let dy = (0.0 - p.y).max(p.y - 10.0).max(0.0);
                    dx.hypot(dy)
                })
                .fold(f64::INFINITY, f64::min)
        };
        for p in points {
            assert!((gap(p) - 2.0).abs() < 0.05, "{p:?} is {} mm out", gap(p));
        }
    }

    #[test]
    fn replicate_commands_reject_bad_input_without_editing() {
        let mut engine = one_rect();
        let before = engine.doc.clone();
        let side = |ids: Vec<u64>, gap_mm| Command::ShapesReplicateSide {
            ids,
            side: Side::Right,
            gap_mm,
        };
        let array = |count| Command::ShapesReplicateArray {
            ids: vec![1],
            axis: DistributionAxis::Horizontal,
            count,
            gap_mm: 0.0,
        };
        let bad = vec![
            side(vec![], 1.0),
            side(vec![1, 1], 1.0),
            side(vec![99], 1.0),
            side(vec![1], f64::NAN),
            side(vec![1], f64::INFINITY),
            side(vec![1], -1.0),
            side(vec![1], 1e308),
            array(0),
            array(1),
            array(MAX_REPLICATE_COUNT + 1),
            array(u32::MAX),
            Command::ShapesRotateCopies {
                ids: vec![1],
                count: 0,
                half_turn: false,
            },
            Command::ShapesRotateCopies {
                ids: vec![],
                count: 4,
                half_turn: false,
            },
            Command::ShapesMirrorCopy {
                ids: vec![1],
                side: Side::Above,
                gap_mm: f64::NEG_INFINITY,
            },
            // The gap is so big no second copy fits on the board.
            Command::ShapesReplicateFill {
                ids: vec![1],
                gap_mm: 500.0,
            },
            Command::ShapesOffset {
                ids: vec![1],
                distance_mm: f64::NAN,
                join: JoinStyle::Round,
                miter_limit: 4.0,
                weld: false,
            },
            Command::ShapesOffset {
                ids: vec![1],
                distance_mm: 1.0,
                join: JoinStyle::Miter,
                miter_limit: 0.0,
                weld: false,
            },
        ];
        for command in bad {
            assert!(engine.run(command.clone()).is_err(), "{command:?}");
            assert_eq!(engine.doc, before, "{command:?} left the document alone");
        }

        // A hairline selection would need far too many copies to fill the board.
        let mut engine = Engine::default();
        engine
            .run(Command::ShapeAddRect {
                x: 0.0,
                y: 0.0,
                width: 0.01,
                height: 0.01,
            })
            .unwrap();
        let before = engine.doc.clone();
        assert!(
            engine
                .run(Command::ShapesReplicateFill {
                    ids: vec![1],
                    gap_mm: 0.0,
                })
                .is_err()
        );
        assert_eq!(engine.doc, before);
        // Still editable after the failures.
        assert!(
            engine
                .run(Command::ShapesReplicateSide {
                    ids: vec![1],
                    side: Side::Right,
                    gap_mm: 0.0,
                })
                .is_ok()
        );
    }

    #[test]
    fn path_reverse_flips_open_endpoints_and_closed_winding_with_undo() {
        use kurbo::Shape as _;

        let mut engine = Engine::default();
        let mut open = BezPath::new();
        open.move_to((0.0, 0.0));
        open.line_to((10.0, 0.0));
        open.line_to((20.0, 5.0));
        let Effect::ShapeAdded { id: open_id } = engine
            .run(Command::ShapeAddPath {
                path: open,
                style: CutStyle::Cut,
            })
            .unwrap()
        else {
            panic!()
        };
        let Effect::ShapeAdded { id: rect_id } = engine
            .run(Command::ShapeAddRect {
                x: 0.0,
                y: 0.0,
                width: 20.0,
                height: 10.0,
            })
            .unwrap()
        else {
            panic!()
        };

        let area_before = engine.doc.get_shape(rect_id).unwrap().path.area();
        let cmd: Command = serde_json::from_value(json!({
            "command": "path.reverse",
            "params": { "ids": [open_id, rect_id] }
        }))
        .unwrap();
        engine.run(cmd).unwrap();

        let open_after = &engine.doc.get_shape(open_id).unwrap().path;
        assert_eq!(
            open_after.elements().first(),
            Some(&kurbo::PathEl::MoveTo(kurbo::Point::new(20.0, 5.0)))
        );
        let area_after = engine.doc.get_shape(rect_id).unwrap().path.area();
        assert!(
            (area_after + area_before).abs() < 1e-6 && area_before.abs() > 1.0,
            "closed contour winding flips: {area_before} -> {area_after}"
        );

        assert!(engine.undo());
        assert_eq!(
            engine
                .doc
                .get_shape(open_id)
                .unwrap()
                .path
                .elements()
                .first(),
            Some(&kurbo::PathEl::MoveTo(kurbo::Point::new(0.0, 0.0)))
        );
        assert!((engine.doc.get_shape(rect_id).unwrap().path.area() - area_before).abs() < 1e-6);

        // Locked shapes are refused.
        engine
            .run(Command::ShapesSetLocked {
                ids: vec![open_id],
                locked: true,
            })
            .unwrap();
        assert!(
            engine
                .run(Command::PathReverse { ids: vec![open_id] })
                .is_err()
        );
    }

    #[test]
    fn path_add_anchor_points_doubles_nodes_and_preserves_area_with_undo() {
        use kurbo::Shape as _;

        let mut engine = Engine::default();
        let Effect::ShapeAdded { id } = engine
            .run(Command::ShapeAddRect {
                x: 0.0,
                y: 0.0,
                width: 20.0,
                height: 10.0,
            })
            .unwrap()
        else {
            panic!()
        };
        let Effect::NodeCount(before) = engine
            .run(Command::QueryNodeCount { ids: vec![id] })
            .unwrap()
        else {
            panic!()
        };
        let area_before = engine.doc.get_shape(id).unwrap().path.area().abs();

        let cmd: Command = serde_json::from_value(json!({
            "command": "path.add-anchor-points",
            "params": { "ids": [id] }
        }))
        .unwrap();
        engine.run(cmd).unwrap();

        let Effect::NodeCount(after) = engine
            .run(Command::QueryNodeCount { ids: vec![id] })
            .unwrap()
        else {
            panic!()
        };
        let area_after = engine.doc.get_shape(id).unwrap().path.area().abs();
        assert_eq!(after.nodes, before.nodes * 2);
        assert!((area_after - area_before).abs() < 1e-6);

        assert!(engine.undo());
        let Effect::NodeCount(undone) = engine
            .run(Command::QueryNodeCount { ids: vec![id] })
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(undone.nodes, before.nodes);
    }

    #[test]
    fn path_average_and_join_fuses_endpoints_at_midpoint_and_clean_up_removes_strays() {
        let mut engine = Engine::default();
        let mut p1 = BezPath::new();
        p1.move_to((0.0, 0.0));
        p1.line_to((10.0, 0.0));
        let mut p2 = BezPath::new();
        p2.move_to((14.0, 4.0));
        p2.line_to((20.0, 10.0));
        let Effect::ShapeAdded { id: a } = engine
            .run(Command::ShapeAddPath {
                path: p1,
                style: CutStyle::Cut,
            })
            .unwrap()
        else {
            panic!()
        };
        let Effect::ShapeAdded { id: b } = engine
            .run(Command::ShapeAddPath {
                path: p2,
                style: CutStyle::Cut,
            })
            .unwrap()
        else {
            panic!()
        };
        let cmd: Command = serde_json::from_value(json!({
            "command": "path.average-and-join",
            "params": { "a": a, "b": b }
        }))
        .unwrap();
        engine.run(cmd).unwrap();
        assert!(engine.doc.get_shape(b).is_none());
        let joined = AnchorPath::from_bezpath(&engine.doc.get_shape(a).unwrap().path);
        assert_eq!(joined.subpaths.len(), 1);
        assert_eq!(joined.subpaths[0].anchors.len(), 3);
        // Midpoint of (10, 0) and (14, 4) is (12, 2).
        assert!((joined.subpaths[0].anchors[1].p - kurbo::Point::new(12.0, 2.0)).hypot() < 1e-6);

        // Average & Close one 3-node open contour.
        engine
            .run(Command::PathAverageAndJoin {
                a,
                a_contour: 0,
                b: a,
                b_contour: 0,
                a_end: None,
                b_end: None,
            })
            .unwrap();
        let closed = AnchorPath::from_bezpath(&engine.doc.get_shape(a).unwrap().path);
        assert!(closed.subpaths[0].closed);
        assert_eq!(closed.subpaths[0].anchors.len(), 2);

        assert!(engine.undo());
        assert!(engine.undo());
        assert!(engine.doc.get_shape(b).is_some());

        // Clean Up removes stray move-only shapes and stray contours inside compound paths.
        let mut stray = BezPath::new();
        stray.move_to((50.0, 50.0));
        let Effect::ShapeAdded { id: stray_id } = engine
            .run(Command::ShapeAddPath {
                path: stray,
                style: CutStyle::Cut,
            })
            .unwrap()
        else {
            panic!()
        };
        let mut mixed = BezPath::new();
        mixed.move_to((1.0, 1.0));
        mixed.line_to((5.0, 1.0));
        mixed.move_to((9.0, 9.0));
        let Effect::ShapeAdded { id: mixed_id } = engine
            .run(Command::ShapeAddPath {
                path: mixed,
                style: CutStyle::Cut,
            })
            .unwrap()
        else {
            panic!()
        };

        let clean: Command = serde_json::from_value(json!({
            "command": "path.clean-up",
            "params": {}
        }))
        .unwrap();
        engine.run(clean).unwrap();
        assert!(engine.doc.get_shape(stray_id).is_none());
        let cleaned = &engine.doc.get_shape(mixed_id).unwrap().path;
        assert_eq!(cleaned.elements().len(), 2);
        // Second clean-up finds nothing left.
        assert!(
            engine
                .run(Command::PathCleanUp { ids: Vec::new() })
                .is_err()
        );
        assert!(engine.undo());
        assert!(engine.doc.get_shape(stray_id).is_some());
    }

    #[test]
    fn create_trim_marks_and_split_into_grid_work_and_undo() {
        let mut engine = Engine::default();
        let Effect::ShapeAdded { id } = engine
            .run(Command::ShapeAddRect {
                x: 20.0,
                y: 30.0,
                width: 40.0,
                height: 20.0,
            })
            .unwrap()
        else {
            panic!();
        };

        let trim: Command = serde_json::from_value(serde_json::json!({
            "command": "shapes.create-trim-marks",
            "params": { "ids": [id], "length_mm": 5.0, "offset_mm": 2.0 }
        }))
        .unwrap();
        let Effect::ShapeAdded { id: mark_id } = engine.run(trim).unwrap() else {
            panic!();
        };
        let marks_bounds = kurbo::Shape::bounding_box(&engine.doc.get_shape(mark_id).unwrap().path);
        assert!((marks_bounds.x0 - 13.0).abs() < 1e-6);
        assert!((marks_bounds.x1 - 67.0).abs() < 1e-6);
        assert!((marks_bounds.y0 - 23.0).abs() < 1e-6);
        assert!((marks_bounds.y1 - 57.0).abs() < 1e-6);
        assert!(engine.undo());
        assert!(engine.doc.get_shape(mark_id).is_none());

        let split: Command = serde_json::from_value(serde_json::json!({
            "command": "path.split-into-grid",
            "params": { "ids": [id], "rows": 2, "columns": 2, "row_gutter_mm": 2.0, "col_gutter_mm": 2.0 }
        }))
        .unwrap();
        let Effect::ShapesAdded { ids: cells } = engine.run(split).unwrap() else {
            panic!();
        };
        assert_eq!(cells.len(), 4);
        assert!(engine.doc.get_shape(id).is_none());
        let first_cell = kurbo::Shape::bounding_box(&engine.doc.get_shape(cells[0]).unwrap().path);
        assert!((first_cell.width() - 19.0).abs() < 1e-6);
        assert!((first_cell.height() - 9.0).abs() < 1e-6);
        assert!(
            engine
                .run(Command::PathSplitIntoGrid {
                    ids: vec![cells[0]],
                    rows: 2,
                    columns: 2,
                    row_gutter_mm: 50.0,
                    col_gutter_mm: 50.0,
                })
                .is_err()
        );
        assert!(engine.undo());
        assert!(engine.doc.get_shape(id).is_some());
        assert!(engine.doc.get_shape(cells[0]).is_none());
    }

    #[test]
    fn a_shape_a_command_uses_up_is_gone_from_layers_and_operations() {
        for command in [
            Command::ShapesMakeCompound { ids: vec![1, 2] },
            Command::ShapesErase {
                ids: vec![2],
                points: vec![[15.0, 15.0]],
                size_mm: 60.0,
                brush: cut_tools::BrushShape::Round,
                mode: cut_tools::CutMode::Solid,
            },
        ] {
            let name = format!("{command:?}");
            let mut engine = Engine::default();
            for (at, size) in [(0.0, 30.0), (10.0, 10.0)] {
                engine
                    .run(Command::ShapeAddRect {
                        x: at,
                        y: at,
                        width: size,
                        height: size,
                    })
                    .unwrap();
            }
            let before = engine.doc.clone();

            engine.run(command).unwrap();
            assert!(engine.doc.get_shape(2).is_none(), "{name}");
            assert!(engine.doc.validate().is_ok(), "{name}: exports need this");

            assert!(engine.undo());
            assert_eq!(engine.doc.layers, before.layers, "{name}");
            assert_eq!(engine.doc.operations, before.operations, "{name}");
        }
    }

    #[test]
    fn combine_and_uncombine_keep_shapes_in_their_group() {
        let mut engine = Engine::default();
        for x in [0.0, 5.0] {
            engine
                .run(Command::ShapeAddRect {
                    x,
                    y: 0.0,
                    width: 10.0,
                    height: 10.0,
                })
                .unwrap();
        }
        let group = document::DocumentCommand::GroupCreate {
            ids: vec![1, 2],
            groups: Vec::new(),
            name: "pair".to_string(),
        };
        engine.run(Command::Document(group)).unwrap();
        let groups = engine.doc.groups.clone();
        let combine = ProductionCommand::Combine {
            ids: vec![1, 2],
            operation: stencilcraft_doc::CombineOp::Unite,
        };
        let Effect::ShapeAdded { id } = engine.run(Command::Production(combine)).unwrap() else {
            panic!("combine adds one shape");
        };
        engine
            .run(Command::Production(ProductionCommand::Uncombine { id }))
            .unwrap();
        assert_eq!(engine.doc.groups, groups);
    }
}
