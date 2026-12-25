//! Document and canvas commands: groups, stacking order, layer management and Color Sync,
//! pages, ruler guides and the grid, snapping, measuring, selection helpers, the engine
//! clipboard and repeatable transforms.
//!
//! These commands edit the StencilCraft document directly (no VectorCraft operation fits
//! them), so each successful edit is one snapshot in the shared history and the VectorCraft
//! session is rebuilt from the document afterwards, as for the other snapshot commands in
//! `lib.rs`. Queries answer without touching the document or history. Coordinates are
//! millimetres; the canvas shows y growing downwards, so "top" is the smaller y.

use std::collections::BTreeSet;

use kurbo::{Affine, Rect};
use serde::{Deserialize, Serialize};
use stencilcraft_doc::canvas::{self, color_distance, format_hex_color, parse_hex_color};
use stencilcraft_doc::templates::{
    ProjectTemplate, TemplateInfo, TemplateParams, list_templates, new_from_template,
};
use stencilcraft_doc::{
    CutStyle, Document, Group, GroupChild, Guide, GuideAxis, Operation, OperationKind,
    OperationSettings, Orientation, Page, PagePreset, PageSetup,
};

use super::{
    Alignment, DistributionAxis, Effect, Engine, EngineError, HistoryEntry, POINTS_PER_MM,
    path_element_is_finite, transform_path, unique_ids,
};

/// Largest page side accepted, millimetres (100 m).
const MAX_PAGE_MM: f64 = 100_000.0;
/// Space left between a new page and the pages before it, millimetres.
const PAGE_GAP_MM: f64 = 10.0;
/// Largest offset, gap or position a command accepts, millimetres.
const MAX_DISTANCE_MM: f64 = 1_000_000.0;
/// Most shapes the clipboard holds.
const MAX_CLIPBOARD_SHAPES: usize = 10_000;
/// Longest operation name accepted by `operation.rename`, characters.
const MAX_OPERATION_NAME_CHARS: usize = 120;
/// Thumbnail budget for `document.update-thumbnail`, bytes.
const THUMBNAIL_BYTES: usize = 64 * 1024;

/// Commands of this module. Serialised exactly like [`super::Command`] (`{"command":
/// "group.create", "params": {...}}`); `Command::Document` carries them untagged.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "command", content = "params")]
pub enum DocumentCommand {
    /// Group shapes `ids` and groups `groups` (two or more members, all directly in the same
    /// parent group or all top-level). The new group takes their place in that parent.
    #[serde(rename = "group.create")]
    GroupCreate {
        #[serde(default)]
        ids: Vec<u64>,
        #[serde(default)]
        groups: Vec<u64>,
        #[serde(default)]
        name: String,
    },
    /// Dissolve group `id`; its members move up to its parent. Answers the shapes it held.
    #[serde(rename = "group.ungroup")]
    GroupUngroup { id: u64 },
    #[serde(rename = "group.rename")]
    GroupRename { id: u64, name: String },
    /// Query: every shape inside group `id`, nested groups included.
    #[serde(rename = "group.members")]
    GroupMembers { id: u64 },
    /// Query: the outermost group holding shape `id` and all its shapes (what a click on
    /// the shape selects); just the shape when it is not grouped.
    #[serde(rename = "group.of")]
    GroupOf { id: u64 },
    /// Change stacking order within each shape's layer.
    #[serde(rename = "shapes.arrange")]
    ShapesArrange { ids: Vec<u64>, order: ArrangeOrder },
    /// Move shapes to the top of layer `layer`; they take that layer's operation.
    #[serde(rename = "shapes.move-to-layer")]
    ShapesMoveToLayer { ids: Vec<u64>, layer: usize },
    /// Move layer `from` to position `to` (both indices into the current list).
    #[serde(rename = "layer.move")]
    LayerMove { from: usize, to: usize },
    #[serde(rename = "layer.rename")]
    LayerRename { index: usize, name: String },
    /// Lock or unlock a layer: its shapes cannot be selected or edited while locked.
    #[serde(rename = "layer.set-locked")]
    LayerSetLocked { index: usize, locked: bool },
    /// Make a layer a template (guide) layer: shown, never exported or cut.
    #[serde(rename = "layer.set-template")]
    LayerSetTemplate { index: usize, template: bool },
    /// Add shapes to a layer's membership: additive and idempotent, never touches
    /// `Document.shapes` and never removes a shape from another layer.
    #[serde(rename = "layer.add-members")]
    LayerAddMembers { layer: usize, ids: Vec<u64> },
    /// Remove memberships from a layer; a no-op for shapes that are not members.
    #[serde(rename = "layer.remove-members")]
    LayerRemoveMembers { layer: usize, ids: Vec<u64> },
    /// Set or clear (`null`) a layer's operation.
    /// Deprecated alias over `Document::operations` (kept for the UI this wave).
    #[serde(rename = "layer.set-operation")]
    LayerSetOperation {
        index: usize,
        #[serde(default)]
        operation: Option<OperationKind>,
    },
    /// Set or clear (`null`) a layer's material colour, `#rrggbb`.
    #[serde(rename = "layer.set-color")]
    LayerSetColor { index: usize, color: Option<String> },
    /// Color Sync: every coloured, non-guide operation within `tolerance` (RGB distance,
    /// 0-442) of an earlier one takes its colour. With `merge`, operations that then
    /// share the same colour, kind and effective strategy are merged into the first; a
    /// Fill pass and a Raster pass burn differently, so they stay apart.
    /// Deprecated alias over `Document::operations` (kept for the UI this wave).
    #[serde(rename = "layer.color-sync")]
    LayerColorSync {
        tolerance: f64,
        #[serde(default)]
        merge: bool,
    },
    /// Create a production operation (a pass). Undoable. `members` names live objects:
    /// editable shapes and placed images alike, whatever the strategy.
    #[serde(rename = "operation.create")]
    OperationCreate {
        name: String,
        kind: OperationKind,
        #[serde(default)]
        settings: OperationSettings,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        icon: Option<String>,
        #[serde(default)]
        members: Vec<u64>,
    },
    /// Add shapes or images to an operation's membership: additive and idempotent (N:M).
    #[serde(rename = "operation.add-members")]
    OperationAddMembers { id: u64, ids: Vec<u64> },
    /// Remove memberships from an operation; a no-op for shapes that are not members.
    #[serde(rename = "operation.remove-members")]
    OperationRemoveMembers { id: u64, ids: Vec<u64> },
    #[serde(rename = "operation.set-kind")]
    OperationSetKind { id: u64, kind: OperationKind },
    /// Rename an operation; the name is trimmed and must not be empty. Undoable.
    #[serde(rename = "operation.rename")]
    OperationRename { id: u64, name: String },
    /// Replace an operation's settings. Membership is geometry, not a strategy
    /// decision, so every member stays; `drop_incompatible_members` is kept only for
    /// wire compatibility with older clients and does nothing.
    #[serde(rename = "operation.set-settings")]
    OperationSetSettings {
        id: u64,
        settings: OperationSettings,
        #[serde(default)]
        drop_incompatible_members: bool,
    },
    /// Set or clear (`null`) an operation's material colour, `#rrggbb`.
    #[serde(rename = "operation.set-color")]
    OperationSetColor { id: u64, color: Option<String> },
    #[serde(rename = "operation.set-visible")]
    OperationSetVisible { id: u64, visible: bool },
    /// Lock or unlock an operation: its shapes cannot be selected or edited while locked.
    #[serde(rename = "operation.set-locked")]
    OperationSetLocked { id: u64, locked: bool },
    /// Move operation `from` to position `to` (both indices into `Document::operations`);
    /// the pass order is the operations order.
    #[serde(rename = "operation.move")]
    OperationMove { from: usize, to: usize },
    /// Move (or with `copy`, add) member shapes from operation `from` to
    /// operation `to`; one undo step, and a no-op for shapes already there.
    #[serde(rename = "operation.move-members")]
    OperationMoveMembers {
        from: u64,
        to: u64,
        ids: Vec<u64>,
        #[serde(default)]
        copy: bool,
    },
    /// Move (or with `copy`, add) members from several source operations to `to` in one
    /// undoable edit; each source is validated before anything changes.
    #[serde(rename = "operation.move-members-many")]
    OperationMoveMembersMany {
        to: u64,
        moves: Vec<(u64, Vec<u64>)>,
        #[serde(default)]
        copy: bool,
    },
    /// Delete an operation and its memberships; the shapes' geometry stays in `Document::shapes`.
    #[serde(rename = "operation.delete")]
    OperationDelete { id: u64 },
    /// Add a page beside the existing ones. Size comes from `preset`, or from `width_mm`
    /// and `height_mm` for `custom` (which also override a preset); `orientation` swaps
    /// sides. Answers the new page index.
    #[serde(rename = "page.add")]
    PageAdd(PageRequest),
    /// Change page `index` (0 is the main board); fields left out keep their value, an
    /// empty string clears a label.
    #[serde(rename = "page.set")]
    PageSet {
        index: usize,
        #[serde(flatten)]
        request: PageRequest,
    },
    /// Remove extra page `index` (≥ 1); its shapes stay where they are.
    #[serde(rename = "page.remove")]
    PageRemove { index: usize },
    #[serde(rename = "guide.add")]
    GuideAdd { axis: GuideAxis, position_mm: f64 },
    #[serde(rename = "guide.move")]
    GuideMove { index: usize, position_mm: f64 },
    #[serde(rename = "guide.set-locked")]
    GuideSetLocked { index: usize, locked: bool },
    #[serde(rename = "guide.remove")]
    GuideRemove { index: usize },
    /// Remove every unlocked guide.
    #[serde(rename = "guide.clear")]
    GuideClear {},
    /// Lock or unlock every guide (Illustrator's View › Guides › Lock Guides).
    #[serde(rename = "guide.lock-all")]
    GuideLockAll { locked: bool },
    /// Make Guides: replace shapes `ids` with guides along their bounds' edges (a vertical
    /// guide at each side, a horizontal one at the top and bottom). Guides already at a
    /// position are not doubled.
    #[serde(rename = "guide.make")]
    GuideMake { ids: Vec<u64> },
    /// Release Guides: turn every unlocked guide into an open line shape across the main
    /// board on layer 0, and remove those guides.
    #[serde(rename = "guide.release")]
    GuideRelease {},
    #[serde(rename = "grid.set")]
    GridSet {
        spacing_mm: f64,
        subdivisions: u32,
        #[serde(default)]
        visible: Option<bool>,
    },
    /// Change which targets snapping uses; fields left out keep their value.
    #[serde(rename = "snap.set")]
    SnapSet {
        #[serde(default)]
        grid: Option<bool>,
        #[serde(default)]
        guides: Option<bool>,
        #[serde(default)]
        objects: Option<bool>,
        #[serde(default)]
        spacing: Option<bool>,
        /// Snap to shapes' anchor points.
        #[serde(default)]
        points: Option<bool>,
        #[serde(default)]
        tolerance_mm: Option<f64>,
    },
    /// Query: snap a point or a moving box ([`snap`]).
    #[serde(rename = "snap.point")]
    SnapPoint(SnapQuery),
    /// Query: distance and angle from `from` to `to` ([`measure`]).
    #[serde(rename = "measure.distance")]
    MeasureDistance { from: [f64; 2], to: [f64; 2] },
    /// Query: combined bounds of shapes `ids`.
    #[serde(rename = "query.dimensions")]
    QueryDimensions { ids: Vec<u64> },
    /// Query: every selectable shape outside template layers.
    #[serde(rename = "select.all")]
    SelectAll {},
    /// Query: the empty selection.
    #[serde(rename = "select.none")]
    SelectNone {},
    /// Query: selectable shapes on layers whose colour is within `tolerance` of `color`.
    #[serde(rename = "select.by-color")]
    SelectByColor {
        color: String,
        #[serde(default)]
        tolerance: f64,
    },
    /// Query: selectable shapes with operation `style`, outside template layers.
    #[serde(rename = "select.by-operation")]
    SelectByOperation { style: CutStyle },
    /// Query: selectable shapes on layer `index`.
    #[serde(rename = "select.by-layer")]
    SelectByLayer { index: usize },
    /// Copy shapes (and the groups wholly inside them) to the engine clipboard. Not undoable.
    #[serde(rename = "clipboard.copy")]
    ClipboardCopy { ids: Vec<u64> },
    /// Copy, then remove the shapes.
    #[serde(rename = "clipboard.cut")]
    ClipboardCut { ids: Vec<u64> },
    /// Paste the clipboard: `offset` (default; moved right and down by `offset_mm`),
    /// `in-place` (same position, top of the layer) or `in-front` (same position, directly
    /// above each original).
    #[serde(rename = "clipboard.paste")]
    ClipboardPaste {
        #[serde(default)]
        mode: PasteMode,
        #[serde(default = "default_paste_offset")]
        offset_mm: f64,
    },
    /// Move, scale and rotate shapes, about their combined centre or (`each`) about each
    /// object's own centre; a group counts as one object. Remembered for `transform.again`.
    #[serde(rename = "transform.each")]
    TransformEach(TransformRequest),
    /// Repeat the last `transform.each` or `shapes.shear` on shapes `ids`.
    #[serde(rename = "transform.again")]
    TransformAgain { ids: Vec<u64> },
    /// Slant shapes about their combined centre by `degrees` (|degrees| <= 89):
    /// `horizontal` moves x by tan(degrees) * (y - centre y), `vertical` moves y by
    /// tan(degrees) * (x - centre x). Remembered for `transform.again`.
    #[serde(rename = "shapes.shear")]
    ShapesShear {
        ids: Vec<u64>,
        degrees: f64,
        axis: DistributionAxis,
    },
    /// Align objects to the key shape `key` (which, with its group, stays still).
    #[serde(rename = "shapes.align-to-key")]
    ShapesAlignToKey {
        ids: Vec<u64>,
        key: u64,
        alignment: Alignment,
    },
    /// Space objects `gap_mm` apart along `axis`, keeping the first (leftmost/topmost).
    #[serde(rename = "shapes.distribute-spacing")]
    ShapesDistributeSpacing {
        ids: Vec<u64>,
        axis: DistributionAxis,
        gap_mm: f64,
    },
    /// Set the title and/or notes stored in the file.
    #[serde(rename = "document.set-meta")]
    DocumentSetMeta {
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        notes: Option<String>,
    },
    /// Store a fresh SVG thumbnail of the main board in the file.
    #[serde(rename = "document.update-thumbnail")]
    DocumentUpdateThumbnail {},
    /// Query: the project templates `document.new-from-template` offers (id, name,
    /// description, category, params), for a new-project wizard.
    #[serde(rename = "templates.list")]
    TemplatesList {},
    /// Replace the document with a new one from a project template (keeps the kerf
    /// setting, like `document.new`; undoable).
    #[serde(rename = "document.new-from-template")]
    DocumentNewFromTemplate {
        template: ProjectTemplate,
        #[serde(default)]
        params: TemplateParams,
    },
}

fn default_paste_offset() -> f64 {
    5.0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ArrangeOrder {
    Front,
    Back,
    Forward,
    Backward,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PasteMode {
    #[default]
    Offset,
    InPlace,
    InFront,
    /// In place, each copy directly behind its original.
    InBack,
}

/// Page size and labels for `page.add` / `page.set`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PageRequest {
    #[serde(default)]
    pub preset: Option<PagePreset>,
    #[serde(default)]
    pub width_mm: Option<f64>,
    #[serde(default)]
    pub height_mm: Option<f64>,
    #[serde(default)]
    pub orientation: Option<Orientation>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub mat: Option<String>,
    #[serde(default)]
    pub media: Option<String>,
    /// Page colour, `#rrggbb`.
    #[serde(default)]
    pub color: Option<String>,
}

/// A transform for `transform.each`: shear, scale and rotation about a centre, then a move.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TransformRequest {
    #[serde(default)]
    pub ids: Vec<u64>,
    #[serde(default)]
    pub dx_mm: f64,
    #[serde(default)]
    pub dy_mm: f64,
    #[serde(default = "one")]
    pub scale_x: f64,
    #[serde(default = "one")]
    pub scale_y: f64,
    #[serde(default)]
    pub degrees: f64,
    /// About each object's own centre instead of the selection's.
    #[serde(default)]
    pub each: bool,
    /// Shear angle, applied before scale and rotation (see `shapes.shear`); |degrees| <= 89.
    #[serde(default)]
    pub shear_degrees: f64,
    #[serde(default = "horizontal")]
    pub shear_axis: DistributionAxis,
}

impl Default for TransformRequest {
    fn default() -> Self {
        Self {
            ids: Vec::new(),
            dx_mm: 0.0,
            dy_mm: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            degrees: 0.0,
            each: false,
            shear_degrees: 0.0,
            shear_axis: DistributionAxis::Horizontal,
        }
    }
}

fn one() -> f64 {
    1.0
}

fn horizontal() -> DistributionAxis {
    DistributionAxis::Horizontal
}

/// A snapping request. With zero `width`/`height`, (`x`, `y`) is a point; otherwise it is
/// the top-left (smallest x and y) corner of a moving box whose edges and centre snap.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SnapQuery {
    pub x: f64,
    pub y: f64,
    #[serde(default)]
    pub width: f64,
    #[serde(default)]
    pub height: f64,
    /// Shapes not to snap to (usually the ones being moved).
    #[serde(default)]
    pub exclude: Vec<u64>,
    /// Overrides the document's tolerance (the UI converts a screen distance at its zoom).
    #[serde(default)]
    pub tolerance_mm: Option<f64>,
    /// Silhouette's "Smart Snap only within media": off the pages (the moving box's centre on
    /// no page), only the grid and guides snap; points, edges, centres and spacing do not.
    #[serde(default)]
    pub within_media: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum SnapKind {
    Grid,
    Guide,
    Edge,
    Center,
    Page,
    Spacing,
    /// A shape's anchor point (snap to point); its line is zero-length, at the point.
    Point,
}

/// What one axis snapped to: `value_mm` is the coordinate matched.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SnapTarget {
    pub kind: SnapKind,
    pub value_mm: f64,
}

/// A line segment for the UI to draw while snapping (alignment or spacing marker).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SnapLine {
    pub kind: SnapKind,
    pub from: [f64; 2],
    pub to: [f64; 2],
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SnapResult {
    /// The snapped point (or box corner).
    pub x: f64,
    pub y: f64,
    pub dx: f64,
    pub dy: f64,
    pub snapped_x: Option<SnapTarget>,
    pub snapped_y: Option<SnapTarget>,
    pub lines: Vec<SnapLine>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Measurement {
    pub distance_mm: f64,
    pub dx_mm: f64,
    pub dy_mm: f64,
    /// Angle of the line from `from` to `to` in document coordinates: degrees from +x
    /// towards +y, in (-180, 180].
    pub angle_degrees: f64,
}

/// Results of this module's commands.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub enum DocumentEffect {
    /// Document or canvas settings changed (layers, pages, guides, grid, metadata).
    Changed,
    GroupCreated {
        id: u64,
    },
    /// The outermost group of a shape (if any) and the shapes a click selects.
    GroupOf {
        group: Option<u64>,
        ids: Vec<u64>,
    },
    PageAdded {
        index: usize,
    },
    GuideAdded {
        index: usize,
    },
    GuidesCleared {
        removed: usize,
    },
    Snap(SnapResult),
    Measure(Measurement),
    Dimensions {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    },
    Copied {
        count: usize,
    },
    Templates(Vec<TemplateInfo>),
}

/// Per-engine state that is not part of the document or its history.
#[derive(Debug, Clone, Default)]
pub struct EditorState {
    clipboard: Option<Clip>,
    last_transform: Option<TransformRequest>,
}

#[derive(Debug, Clone)]
pub struct Clip {
    /// Shape IDs and layer indices are meaningful only in the engine that copied them.
    source_engine: Option<u64>,
    /// Keep the original layer for a cut whose shape is no longer in the document.
    shapes: Vec<(Option<usize>, stencilcraft_doc::Shape)>,
    /// Groups wholly inside the copied shapes.
    groups: Vec<Group>,
    /// The operations of the copied shapes and images; `None` for artwork from another app.
    operations: Option<Vec<Operation>>,
    images: Vec<stencilcraft_doc::RasterImage>,
}

impl Clip {
    /// The document-order geometry and whole groups of this copy.
    pub fn shapes(&self) -> impl Iterator<Item = &stencilcraft_doc::Shape> {
        self.shapes.iter().map(|(_, shape)| shape)
    }

    pub fn groups(&self) -> &[Group] {
        &self.groups
    }

    pub fn images(&self) -> &[stencilcraft_doc::RasterImage] {
        &self.images
    }

    /// Accept only validated artwork, assigning the destination layer on paste.
    pub fn artwork(doc: Document) -> Result<Self, EngineError> {
        doc.validate().map_err(|e| invalid(e.to_string()))?;
        if doc.shapes.len() > MAX_CLIPBOARD_SHAPES
            || (doc.shapes.is_empty() && doc.images.is_empty())
        {
            return Err(invalid(
                "No compatible artwork or too many clipboard shapes.".into(),
            ));
        }
        Ok(Self {
            source_engine: None,
            shapes: doc.shapes.into_iter().map(|s| (None, s)).collect(),
            groups: doc.groups,
            operations: (!doc.operations.is_empty()).then_some(doc.operations),
            images: doc.images,
        })
    }
}

impl Engine {
    /// A native clipboard snapshot preserves editable text and production settings.
    pub fn clipboard_snapshot(&self, ids: &[u64]) -> Result<Clip, EngineError> {
        snapshot(self, ids, "clipboard.copy")
    }

    /// A native clipboard snapshot of shapes, whole groups, and placed images together.
    pub fn clipboard_snapshot_objects(
        &self,
        shape_ids: &[u64],
        image_ids: &[u64],
    ) -> Result<Clip, EngineError> {
        snapshot_objects(self, shape_ids, image_ids, "clipboard.copy")
    }

    pub fn use_clipboard(&mut self, clip: Clip) {
        self.document_state.clipboard = Some(clip);
    }
}

fn invalid(message: String) -> EngineError {
    EngineError::Invalid(message)
}

/// Legacy `CutStyle` input mapped onto the operation kinds (D-16): Cut/Engrave become
/// the matching `OperationKind`; never a per-shape style.
pub fn op_of_style(style: CutStyle) -> Option<OperationKind> {
    Some(match style {
        CutStyle::Cut => OperationKind::Cut,
        CutStyle::Engrave => OperationKind::Engrave,
    })
}

/// The legacy `CutStyle` a shape's owning operation maps back to.
pub fn style_of_shape(doc: &Document, id: u64) -> CutStyle {
    doc.operation_of_shape(id)
        .map_or(CutStyle::Cut, |op| match op.kind {
            OperationKind::Engrave => CutStyle::Engrave,
            _ => CutStyle::Cut,
        })
}

/// Appends ids not already present; never touches `Document.shapes`.
pub(crate) fn add_members(doc: &mut Document, layer_index: usize, ids: &[u64]) {
    if let Some(layer) = doc.layers.get_mut(layer_index) {
        for id in ids {
            if !layer.members.contains(id) {
                layer.members.push(*id);
            }
        }
    }
}

/// Retains ids not in the removal set; a no-op for absent members.
pub(crate) fn remove_members(doc: &mut Document, layer_index: usize, ids: &[u64]) {
    if let Some(layer) = doc.layers.get_mut(layer_index) {
        layer.members.retain(|m| !ids.contains(m));
    }
}

/// Id of an existing operation with the same kind and settings, otherwise a new
/// operation is appended. Never removes memberships from other operations.
pub(crate) fn ensure_operation(
    doc: &mut Document,
    kind: OperationKind,
    settings: OperationSettings,
) -> u64 {
    if let Some(op) = doc
        .operations
        .iter()
        .find(|o| o.kind == kind && o.settings == settings)
    {
        return op.id;
    }
    let id = doc.next_operation_id();
    doc.operations.push(Operation {
        id,
        name: kind.kind_name().to_string(),
        kind,
        settings,
        color: None,
        visible: true,
        locked: false,
        members: Vec::new(),
        icon: None,
    });
    id
}

/// Appends ids not already present to an operation; never touches `Document.shapes`.
pub(crate) fn op_add_members(doc: &mut Document, op_id: u64, ids: &[u64]) {
    if let Some(op) = doc.operations.iter_mut().find(|o| o.id == op_id) {
        for id in ids {
            if !op.members.contains(id) {
                op.members.push(*id);
            }
        }
    }
}

/// Puts `pieces`, cut out of shape `source`, in every operation `source` is in, right after it.
pub(crate) fn share_operations(doc: &mut Document, source: u64, pieces: &[u64]) {
    for op in &mut doc.operations {
        if let Some(at) = op.members.iter().position(|m| *m == source) {
            op.members.splice(at + 1..at + 1, pieces.iter().copied());
        }
    }
}

/// Retains ids not in the removal set; a no-op for absent members.
pub(crate) fn op_remove_members(doc: &mut Document, op_id: u64, ids: &[u64]) {
    if let Some(op) = doc.operations.iter_mut().find(|o| o.id == op_id) {
        op.members.retain(|m| !ids.contains(m));
    }
}

/// Position of operation `id`, with a calm error naming the command.
fn op_index(engine: &Engine, id: u64, command: &str) -> Result<usize, EngineError> {
    engine
        .doc
        .operations
        .iter()
        .position(|o| o.id == id)
        .ok_or_else(|| {
            invalid(format!(
                "{command}: no operation has id {id} (document has {})",
                engine.doc.operations.len()
            ))
        })
}

/// The operation belonging to a layer (deprecated Layer* alias): the one named after
/// the layer with the same members, else the first with the same member set.
fn layer_operation(doc: &Document, layer_index: usize) -> Option<usize> {
    let layer = doc.layers.get(layer_index)?;
    doc.operations
        .iter()
        .position(|o| o.name == layer.name && o.members == layer.members)
        .or_else(|| {
            doc.operations
                .iter()
                .position(|o| o.members == layer.members)
        })
}

/// Entry point from [`Engine::run`].
pub(crate) fn run(engine: &mut Engine, command: DocumentCommand) -> Result<Effect, EngineError> {
    if let Some(result) = query(engine, &command) {
        return result;
    }
    if let DocumentCommand::ClipboardCopy { ids } = &command {
        let count = copy(engine, ids, "clipboard.copy")?;
        return Ok(Effect::Document(DocumentEffect::Copied { count }));
    }
    let before = engine.capture_history_entry(false, true);
    let state = engine.document_state.clone();
    let result = apply(engine, command).and_then(|effect| {
        engine.doc.groups = engine.doc.pruned_groups();
        engine.doc.validate().map_err(|e| invalid(e.to_string()))?;
        Ok(effect)
    });
    match result {
        Ok(effect) => {
            engine.sync_session_from_doc();
            engine.history.rebase_to_snapshots();
            engine.history.push_snapshot(HistoryEntry {
                vectorcraft: false,
                rebuild_session: true,
                ..before
            });
            Ok(effect)
        }
        Err(error) => {
            // Only the document and this module's state were touched: restore both.
            engine.doc = before.snapshot;
            engine.restore_mappings(before.mappings);
            engine.document_state = state;
            Err(error)
        }
    }
}

fn selection(ids: Vec<u64>) -> Result<Effect, EngineError> {
    Ok(Effect::Selection { ids })
}

/// Shapes a selection may contain: on a visible, unlocked layer, not hidden or locked.
fn selectable(engine: &Engine, include_templates: bool) -> Vec<(usize, u64)> {
    let doc = &engine.doc;
    let guide: std::collections::BTreeSet<u64> = doc
        .operations
        .iter()
        .filter(|o| o.kind.is_guide())
        .flat_map(|o| o.members.iter().copied())
        .collect();
    doc.shapes()
        .filter(|s| !s.hidden && !s.locked)
        .filter(|s| include_templates || !guide.contains(&s.id))
        .filter_map(|s| {
            doc.layers
                .iter()
                .enumerate()
                .find(|(_, l)| l.visible && !l.locked && l.members.contains(&s.id))
                .map(|(i, _)| (i, s.id))
        })
        .collect()
}

fn query(engine: &Engine, command: &DocumentCommand) -> Option<Result<Effect, EngineError>> {
    let doc = &engine.doc;
    Some(match command {
        DocumentCommand::GroupMembers { id } => match doc.group(*id) {
            Some(_) => selection(doc.group_shapes(*id)),
            None => Err(invalid(format!("group.members: no group has id {id}"))),
        },
        DocumentCommand::GroupOf { id } => {
            if doc.get_shape(*id).is_none() {
                return Some(Err(invalid(format!("group.of: no shape has id {id}"))));
            }
            let group = doc.group_chain(GroupChild::Shape(*id)).first().copied();
            let ids = group.map_or_else(|| vec![*id], |g| doc.group_shapes(g));
            Ok(Effect::Document(DocumentEffect::GroupOf { group, ids }))
        }
        DocumentCommand::SnapPoint(q) => {
            snap(doc, q).map(|r| Effect::Document(DocumentEffect::Snap(r)))
        }
        DocumentCommand::MeasureDistance { from, to } => {
            measure(*from, *to).map(|m| Effect::Document(DocumentEffect::Measure(m)))
        }
        DocumentCommand::QueryDimensions { ids } => units_bounds(engine, ids, "query.dimensions")
            .map(|r| {
                Effect::Document(DocumentEffect::Dimensions {
                    x: r.x0,
                    y: r.y0,
                    width: r.width(),
                    height: r.height(),
                })
            }),
        DocumentCommand::SelectAll {} => selection(
            selectable(engine, false)
                .into_iter()
                .map(|(_, id)| id)
                .collect(),
        ),
        DocumentCommand::SelectNone {} => selection(Vec::new()),
        DocumentCommand::TemplatesList {} => Ok(Effect::Document(DocumentEffect::Templates(
            list_templates(),
        ))),
        DocumentCommand::SelectByColor { color, tolerance } => {
            let Some(rgb) = parse_hex_color(color) else {
                return Some(Err(invalid(
                    "select.by-color: color must be #rrggbb".to_string(),
                )));
            };
            if !(0.0..=442.0).contains(tolerance) {
                return Some(Err(invalid(
                    "select.by-color: tolerance must be 0-442".to_string(),
                )));
            }
            selection(
                selectable(engine, false)
                    .into_iter()
                    .filter(|(_, id)| {
                        doc.operation_of_shape(*id)
                            .and_then(|o| o.color.as_deref())
                            .and_then(parse_hex_color)
                            .is_some_and(|c| color_distance(c, rgb) <= *tolerance)
                    })
                    .map(|(_, id)| id)
                    .collect(),
            )
        }
        DocumentCommand::SelectByOperation { style } => selection(
            selectable(engine, false)
                .into_iter()
                .filter(|(_, id)| {
                    let wanted = op_of_style(*style);
                    doc.operation_of_shape(*id)
                        .is_some_and(|o| Some(o.kind) == wanted)
                })
                .map(|(_, id)| id)
                .collect(),
        ),
        DocumentCommand::SelectByLayer { index } => {
            if *index >= doc.layers.len() {
                return Some(Err(invalid(format!(
                    "select.by-layer: no layer {index} (document has {})",
                    doc.layers.len()
                ))));
            }
            selection(
                selectable(engine, true)
                    .into_iter()
                    .filter(|(li, _)| li == index)
                    .map(|(_, id)| id)
                    .collect(),
            )
        }
        _ => return None,
    })
}

fn layer_index(engine: &Engine, index: usize, command: &str) -> Result<usize, EngineError> {
    if index < engine.doc.layers.len() {
        Ok(index)
    } else {
        Err(invalid(format!(
            "{command}: no layer {index} (document has {})",
            engine.doc.layers.len()
        )))
    }
}

/// Unique, existing, unlocked shape ids.
fn editable_ids(engine: &Engine, ids: &[u64], command: &str) -> Result<Vec<u64>, EngineError> {
    let ids = unique_ids(ids, command)?;
    for id in &ids {
        if engine.doc.get_shape(*id).is_none() {
            return Err(invalid(format!("{command}: no shape has id {id}")));
        }
        if engine.doc.shape_locked(*id) {
            return Err(invalid(format!(
                "{command}: shape {id} is locked; unlock it first"
            )));
        }
    }
    Ok(ids)
}

fn member_ids(engine: &Engine, ids: &[u64], command: &str) -> Result<Vec<u64>, EngineError> {
    let ids = unique_ids(ids, command)?;
    for id in &ids {
        if engine.doc.get_image(*id).is_some() {
            continue;
        }
        // A shape member must be editable; an image has no lock of its own.
        if engine.doc.get_shape(*id).is_none() {
            return Err(invalid(format!("{command}: no shape or image has id {id}")));
        }
    }
    let shapes: Vec<u64> = ids
        .iter()
        .copied()
        .filter(|id| engine.doc.get_shape(*id).is_some())
        .collect();
    if !shapes.is_empty() {
        editable_ids(engine, &shapes, command)?;
    }
    Ok(ids)
}

fn apply(engine: &mut Engine, command: DocumentCommand) -> Result<Effect, EngineError> {
    let changed = Ok(Effect::Document(DocumentEffect::Changed));
    match command {
        DocumentCommand::GroupCreate { ids, groups, name } => {
            group_create(engine, &ids, &groups, name)
        }
        DocumentCommand::GroupUngroup { id } => {
            let doc = &mut engine.doc;
            let shapes = doc.group_shapes(id);
            let Some(position) = doc.groups.iter().position(|g| g.id == id) else {
                return Err(invalid(format!("group.ungroup: no group has id {id}")));
            };
            let group = doc.groups.remove(position);
            if let Some(parent) = doc
                .groups
                .iter_mut()
                .find(|g| g.children.contains(&GroupChild::Group(id)))
            {
                let at = parent
                    .children
                    .iter()
                    .position(|c| *c == GroupChild::Group(id))
                    .unwrap_or(parent.children.len());
                parent.children.splice(at..=at, group.children);
            }
            selection(shapes)
        }
        DocumentCommand::GroupRename { id, name } => {
            let Some(group) = engine.doc.groups.iter_mut().find(|g| g.id == id) else {
                return Err(invalid(format!("group.rename: no group has id {id}")));
            };
            group.name = name;
            changed
        }
        DocumentCommand::ShapesArrange { ids, order } => {
            let ids = editable_ids(engine, &ids, "shapes.arrange")?;
            let selected: BTreeSet<u64> = ids.iter().copied().collect();
            for layer in &mut engine.doc.layers {
                arrange_members(&mut layer.members, &selected, order);
            }
            Ok(Effect::ShapesEdited { ids })
        }
        DocumentCommand::ShapesMoveToLayer { ids, layer } => {
            let ids = editable_ids(engine, &ids, "shapes.move-to-layer")?;
            let target = layer_index(engine, layer, "shapes.move-to-layer")?;
            let doc = &mut engine.doc;
            if doc.layers.get(target).is_some_and(|l| l.locked) {
                return Err(invalid(format!(
                    "shapes.move-to-layer: layer {target} is locked"
                )));
            }
            let selected: BTreeSet<u64> = ids.iter().copied().collect();
            for l in &mut doc.layers {
                l.members.retain(|m| !selected.contains(m));
            }
            add_members(doc, target, &ids);
            // Production follows the move: shapes leave every operation and join the
            // target layer's operation, if it has one.
            for op in doc.operations.iter_mut() {
                op.members.retain(|m| !selected.contains(m));
            }
            let name = doc.layers[target].name.clone();
            if let Some(op_id) = doc.operations.iter().find(|o| o.name == name).map(|o| o.id) {
                op_add_members(doc, op_id, &ids);
            }
            Ok(Effect::ShapesStyled { ids })
        }
        DocumentCommand::LayerMove { from, to } => {
            let from = layer_index(engine, from, "layer.move")?;
            let to = layer_index(engine, to, "layer.move")?;
            let layer = engine.doc.layers.remove(from);
            engine.doc.layers.insert(to, layer);
            changed
        }
        DocumentCommand::LayerRename { index, name } => {
            let index = layer_index(engine, index, "layer.rename")?;
            if name.trim().is_empty() {
                return Err(invalid("layer.rename: name cannot be empty".to_string()));
            }
            if let Some(l) = engine.doc.layers.get_mut(index) {
                l.name = name;
            }
            changed
        }
        DocumentCommand::LayerSetLocked { index, locked } => {
            let index = layer_index(engine, index, "layer.set-locked")?;
            if let Some(l) = engine.doc.layers.get_mut(index) {
                l.locked = locked;
            }
            changed
        }
        DocumentCommand::LayerSetTemplate { index, template } => {
            // Deprecated alias: the layer's operation (the one covering exactly its
            // members) becomes Guide, or is removed when unset.
            let index = layer_index(engine, index, "layer.set-template")?;
            let members = engine.doc.layers[index].members.clone();
            let pos = engine
                .doc
                .operations
                .iter()
                .position(|o| o.members == members);
            match (template, pos) {
                (true, Some(p)) => engine.doc.operations[p].kind = OperationKind::Guide,
                (true, None) => {
                    let id = engine.doc.next_operation_id();
                    let (name, visible, locked) = {
                        let l = &engine.doc.layers[index];
                        (l.name.clone(), l.visible, l.locked)
                    };
                    engine.doc.operations.push(Operation {
                        id,
                        name,
                        kind: OperationKind::Guide,
                        settings: OperationSettings::default(),
                        color: None,
                        visible,
                        locked,
                        members,
                        icon: None,
                    });
                }
                (false, Some(p)) => {
                    engine.doc.operations.remove(p);
                }
                (false, None) => {}
            }
            changed
        }
        DocumentCommand::LayerAddMembers { layer, ids } => {
            let layer = layer_index(engine, layer, "layer.add-members")?;
            let ids = editable_ids(engine, &ids, "layer.add-members")?;
            if engine.doc.layers[layer].locked {
                return Err(invalid(format!(
                    "layer.add-members: layer {layer} is locked"
                )));
            }
            add_members(&mut engine.doc, layer, &ids);
            Ok(Effect::LayerMembersChanged { layer, ids })
        }
        DocumentCommand::LayerRemoveMembers { layer, ids } => {
            let layer = layer_index(engine, layer, "layer.remove-members")?;
            let ids = unique_ids(&ids, "layer.remove-members")?;
            if engine.doc.layers[layer].locked {
                return Err(invalid(format!(
                    "layer.remove-members: layer {layer} is locked"
                )));
            }
            remove_members(&mut engine.doc, layer, &ids);
            Ok(Effect::LayerMembersChanged { layer, ids })
        }
        DocumentCommand::LayerSetOperation { index, operation } => {
            // Deprecated alias: set/clear the operation covering exactly this layer's
            // members, creating it with default settings when setting.
            let index = layer_index(engine, index, "layer.set-operation")?;
            if engine.doc.layers[index].locked {
                return Err(invalid(format!(
                    "layer.set-operation: layer {index} is locked"
                )));
            }
            let members = engine.doc.layers[index].members.clone();
            let pos = layer_operation(&engine.doc, index);
            match (operation, pos) {
                (Some(kind), Some(p)) => engine.doc.operations[p].kind = kind,
                (Some(kind), None) => {
                    let id = engine.doc.next_operation_id();
                    let (name, visible, locked) = {
                        let l = &engine.doc.layers[index];
                        (l.name.clone(), l.visible, l.locked)
                    };
                    engine.doc.operations.push(Operation {
                        id,
                        name,
                        kind,
                        settings: OperationSettings::default(),
                        color: None,
                        visible,
                        locked,
                        members,
                        icon: None,
                    });
                }
                (None, Some(p)) => {
                    engine.doc.operations.remove(p);
                }
                (None, None) => {}
            }
            Ok(Effect::LayerOperationChanged { index })
        }
        DocumentCommand::LayerSetColor { index, color } => {
            // Deprecated alias: colour the operation covering exactly this layer's members.
            let index = layer_index(engine, index, "layer.set-color")?;
            let color = match color {
                None => None,
                Some(text) => Some(format_hex_color(parse_hex_color(&text).ok_or_else(
                    || invalid("layer.set-color: color must be #rrggbb".to_string()),
                )?)),
            };
            if let Some(p) = layer_operation(&engine.doc, index) {
                engine.doc.operations[p].color = color;
            }
            changed
        }
        DocumentCommand::LayerColorSync { tolerance, merge } => {
            color_sync(engine, tolerance, merge)
        }
        DocumentCommand::OperationCreate {
            name,
            kind,
            settings,
            color,
            icon,
            members,
        } => {
            if name.trim().is_empty() {
                return Err(invalid(
                    "operation.create: name cannot be empty".to_string(),
                ));
            }
            let color = match color {
                None => None,
                Some(text) => Some(format_hex_color(parse_hex_color(&text).ok_or_else(
                    || invalid("operation.create: color must be #rrggbb".to_string()),
                )?)),
            };
            let ids = member_ids(engine, &members, "operation.create")?;
            let op = Operation {
                id: engine.doc.next_operation_id(),
                name,
                kind,
                settings,
                color,
                visible: true,
                locked: false,
                members: ids,
                icon,
            };
            op.validate()
                .map_err(|e| invalid(format!("operation.create: {e}")))?;
            engine.doc.operations.push(op);
            changed
        }
        DocumentCommand::OperationAddMembers { id, ids } => {
            let p = op_index(engine, id, "operation.add-members")?;
            if engine.doc.operations[p].locked {
                return Err(invalid(format!(
                    "operation.add-members: operation {id} is locked"
                )));
            }
            let ids = member_ids(engine, &ids, "operation.add-members")?;
            op_add_members(&mut engine.doc, id, &ids);
            Ok(Effect::ShapesStyled { ids })
        }
        DocumentCommand::OperationRemoveMembers { id, ids } => {
            let p = op_index(engine, id, "operation.remove-members")?;
            if engine.doc.operations[p].locked {
                return Err(invalid(format!(
                    "operation.remove-members: operation {id} is locked"
                )));
            }
            let ids = unique_ids(&ids, "operation.remove-members")?;
            op_remove_members(&mut engine.doc, id, &ids);
            Ok(Effect::ShapesStyled { ids })
        }
        DocumentCommand::OperationSetKind { id, kind } => {
            let p = op_index(engine, id, "operation.set-kind")?;
            engine.doc.operations[p].kind = kind;
            // Strategy overrides and the Fill/Raster blocks belong to Engrave alone. Any
            // other kind runs its own strategy; its members stay where they are.
            if kind != OperationKind::Engrave {
                let settings = &mut engine.doc.operations[p].settings;
                settings.strategy = None;
                settings.fill = None;
                settings.raster = None;
            }
            changed
        }
        DocumentCommand::OperationRename { id, name } => {
            let p = op_index(engine, id, "operation.rename")?;
            let name = name.trim();
            if name.is_empty() {
                return Err(invalid(
                    "operation.rename: name cannot be empty".to_string(),
                ));
            }
            if name.chars().count() > MAX_OPERATION_NAME_CHARS {
                return Err(invalid(format!(
                    "operation.rename: name is longer than {MAX_OPERATION_NAME_CHARS} characters"
                )));
            }
            engine.doc.operations[p].name = name.to_string();
            changed
        }
        DocumentCommand::OperationSetSettings {
            id,
            settings,
            drop_incompatible_members: _,
        } => {
            let p = op_index(engine, id, "operation.set-settings")?;
            let op = Operation {
                id,
                name: engine.doc.operations[p].name.clone(),
                kind: engine.doc.operations[p].kind,
                settings: settings.clone(),
                color: engine.doc.operations[p].color.clone(),
                visible: engine.doc.operations[p].visible,
                locked: engine.doc.operations[p].locked,
                members: engine.doc.operations[p].members.clone(),
                icon: engine.doc.operations[p].icon.clone(),
            };
            // Members are geometry, not a strategy decision: switching Fill → Raster →
            // Fill keeps every shape and image the operation held.
            op.validate()
                .map_err(|e| invalid(format!("operation.set-settings: {e}")))?;
            engine.doc.operations[p] = op;
            changed
        }
        DocumentCommand::OperationSetColor { id, color } => {
            let p = op_index(engine, id, "operation.set-color")?;
            let color = match &color {
                None => None,
                Some(text) => Some(format_hex_color(parse_hex_color(text).ok_or_else(
                    || invalid("operation.set-color: color must be #rrggbb".to_string()),
                )?)),
            };
            engine.doc.operations[p].color = color;
            changed
        }
        DocumentCommand::OperationSetVisible { id, visible } => {
            let p = op_index(engine, id, "operation.set-visible")?;
            engine.doc.operations[p].visible = visible;
            changed
        }
        DocumentCommand::OperationSetLocked { id, locked } => {
            let p = op_index(engine, id, "operation.set-locked")?;
            engine.doc.operations[p].locked = locked;
            changed
        }
        DocumentCommand::OperationMove { from, to } => {
            if from >= engine.doc.operations.len() || to >= engine.doc.operations.len() {
                return Err(invalid(format!(
                    "operation.move: no operation at {from} or {to} (document has {})",
                    engine.doc.operations.len()
                )));
            }
            let op = engine.doc.operations.remove(from);
            engine.doc.operations.insert(to, op);
            changed
        }
        DocumentCommand::OperationMoveMembers {
            from,
            to,
            ids,
            copy,
        } => {
            if from == to {
                return Err(invalid(
                    "operation.move-members: source and target are the same operation".to_string(),
                ));
            }
            let p_from = op_index(engine, from, "operation.move-members")?;
            let p_to = op_index(engine, to, "operation.move-members")?;
            if engine.doc.operations[p_to].locked || (!copy && engine.doc.operations[p_from].locked)
            {
                return Err(invalid(
                    "operation.move-members: operation is locked".to_string(),
                ));
            }
            let ids = member_ids(engine, &ids, "operation.move-members")?;
            if !copy {
                op_remove_members(&mut engine.doc, from, &ids);
            }
            op_add_members(&mut engine.doc, to, &ids);
            Ok(Effect::ShapesStyled { ids })
        }
        DocumentCommand::OperationMoveMembersMany { to, moves, copy } => {
            let p_to = op_index(engine, to, "operation.move-members-many")?;
            if engine.doc.operations[p_to].locked {
                return Err(invalid(
                    "operation.move-members-many: operation is locked".to_string(),
                ));
            }
            // Validate every source and every id before mutating, so a bad batch leaves the
            // document untouched.
            let mut union: Vec<u64> = Vec::new();
            let mut sources: Vec<(u64, Vec<u64>)> = Vec::with_capacity(moves.len());
            for (from, ids) in moves {
                if from == to {
                    return Err(invalid(
                        "operation.move-members-many: source and target are the same operation"
                            .to_string(),
                    ));
                }
                let p_from = op_index(engine, from, "operation.move-members-many")?;
                if !copy && engine.doc.operations[p_from].locked {
                    return Err(invalid(
                        "operation.move-members-many: operation is locked".to_string(),
                    ));
                }
                let ids = member_ids(engine, &ids, "operation.move-members-many")?;
                for &id in &ids {
                    if !union.contains(&id) {
                        union.push(id);
                    }
                }
                sources.push((from, ids));
            }
            if !copy {
                for (from, ids) in &sources {
                    op_remove_members(&mut engine.doc, *from, ids);
                }
            }
            op_add_members(&mut engine.doc, to, &union);
            Ok(Effect::ShapesStyled { ids: union })
        }
        DocumentCommand::OperationDelete { id } => {
            let p = op_index(engine, id, "operation.delete")?;
            engine.doc.operations.remove(p);
            changed
        }
        DocumentCommand::PageAdd(request) => {
            if engine.doc.pages.len() + 1 >= canvas::MAX_PAGES {
                return Err(invalid(format!(
                    "page.add: a document holds at most {} pages",
                    canvas::MAX_PAGES
                )));
            }
            let (width_mm, height_mm) = page_size(&request, None, "page.add")?;
            let x_mm = engine
                .doc
                .all_pages()
                .iter()
                .map(|p| p.x_mm + p.width_mm)
                .fold(0.0, f64::max)
                + PAGE_GAP_MM;
            let mut setup = PageSetup::default();
            apply_labels(&mut setup, &request, "page.add")?;
            engine.doc.pages.push(Page {
                x_mm,
                y_mm: 0.0,
                width_mm,
                height_mm,
                setup,
            });
            Ok(Effect::Document(DocumentEffect::PageAdded {
                index: engine.doc.pages.len(),
            }))
        }
        DocumentCommand::PageSet { index, request } => {
            let doc = &mut engine.doc;
            let current = doc.all_pages();
            let Some(page) = current.get(index) else {
                return Err(invalid(format!(
                    "page.set: no page {index} (document has {})",
                    current.len()
                )));
            };
            let size = page_size(&request, Some((page.width_mm, page.height_mm)), "page.set")?;
            let (setup, (w, h)) = if index == 0 {
                (
                    &mut doc.board_setup,
                    (&mut doc.board.width_mm, &mut doc.board.height_mm),
                )
            } else {
                let Some(p) = doc.pages.get_mut(index - 1) else {
                    return Err(EngineError::Internal("page disappeared".to_string()));
                };
                (&mut p.setup, (&mut p.width_mm, &mut p.height_mm))
            };
            (*w, *h) = size;
            apply_labels(setup, &request, "page.set")?;
            changed
        }
        DocumentCommand::PageRemove { index } => {
            if index == 0 {
                return Err(invalid(
                    "page.remove: page 0 is the main board and cannot be removed".to_string(),
                ));
            }
            if index > engine.doc.pages.len() {
                return Err(invalid(format!("page.remove: no page {index}")));
            }
            engine.doc.pages.remove(index - 1);
            changed
        }
        DocumentCommand::GuideAdd { axis, position_mm } => {
            finite_distance(position_mm, "guide.add: position")?;
            if engine.doc.guides.len() >= canvas::MAX_GUIDES {
                return Err(invalid(format!(
                    "guide.add: a document holds at most {} guides",
                    canvas::MAX_GUIDES
                )));
            }
            engine.doc.guides.push(Guide {
                axis,
                position_mm,
                locked: false,
            });
            Ok(Effect::Document(DocumentEffect::GuideAdded {
                index: engine.doc.guides.len() - 1,
            }))
        }
        DocumentCommand::GuideMove { index, position_mm } => {
            finite_distance(position_mm, "guide.move: position")?;
            guide_mut(engine, index, "guide.move", true)?.position_mm = position_mm;
            changed
        }
        DocumentCommand::GuideSetLocked { index, locked } => {
            guide_mut(engine, index, "guide.set-locked", false)?.locked = locked;
            changed
        }
        DocumentCommand::GuideRemove { index } => {
            guide_mut(engine, index, "guide.remove", true)?;
            engine.doc.guides.remove(index);
            changed
        }
        DocumentCommand::GuideClear {} => {
            let before = engine.doc.guides.len();
            engine.doc.guides.retain(|g| g.locked);
            Ok(Effect::Document(DocumentEffect::GuidesCleared {
                removed: before - engine.doc.guides.len(),
            }))
        }
        DocumentCommand::GuideLockAll { locked } => {
            for guide in &mut engine.doc.guides {
                guide.locked = locked;
            }
            changed
        }
        DocumentCommand::GuideMake { ids } => guide_make(engine, &ids),
        DocumentCommand::GuideRelease {} => guide_release(engine),
        DocumentCommand::GridSet {
            spacing_mm,
            subdivisions,
            visible,
        } => {
            let grid = &mut engine.doc.grid;
            grid.spacing_mm = spacing_mm;
            grid.subdivisions = subdivisions;
            if let Some(v) = visible {
                grid.visible = v;
            }
            // `validate` (run after every edit) enforces the ranges.
            changed
        }
        DocumentCommand::SnapSet {
            grid,
            guides,
            objects,
            spacing,
            points,
            tolerance_mm,
        } => {
            let snap = &mut engine.doc.snap;
            for (field, value) in [
                (&mut snap.grid, grid),
                (&mut snap.guides, guides),
                (&mut snap.objects, objects),
                (&mut snap.spacing, spacing),
                (&mut snap.points, points),
            ] {
                if let Some(v) = value {
                    *field = v;
                }
            }
            if let Some(t) = tolerance_mm {
                snap.tolerance_mm = t;
            }
            changed
        }
        DocumentCommand::ClipboardCut { ids } => {
            let ids = editable_ids(engine, &ids, "clipboard.cut")?;
            copy(engine, &ids, "clipboard.cut")?;
            let selected: BTreeSet<u64> = ids.iter().copied().collect();
            for layer in &mut engine.doc.layers {
                layer.members.retain(|m| !selected.contains(m));
            }
            for op in &mut engine.doc.operations {
                op.members.retain(|m| !selected.contains(m));
            }
            engine.doc.shapes.retain(|s| !selected.contains(&s.id));
            Ok(Effect::ShapesRemoved { ids })
        }
        DocumentCommand::ClipboardPaste { mode, offset_mm } => paste(engine, mode, offset_mm),
        DocumentCommand::TransformEach(request) => transform(engine, request),
        DocumentCommand::TransformAgain { ids } => {
            let Some(last) = engine.document_state.last_transform.clone() else {
                return Err(invalid(
                    "transform.again: no transform to repeat yet".to_string(),
                ));
            };
            transform(engine, TransformRequest { ids, ..last })
        }
        DocumentCommand::ShapesShear { ids, degrees, axis } => {
            let request = TransformRequest {
                ids,
                shear_degrees: degrees,
                shear_axis: axis,
                ..TransformRequest::default()
            };
            transform(engine, request)
        }
        DocumentCommand::ShapesAlignToKey {
            ids,
            key,
            alignment,
        } => align_to_key(engine, &ids, key, alignment),
        DocumentCommand::ShapesDistributeSpacing { ids, axis, gap_mm } => {
            distribute_spacing(engine, &ids, axis, gap_mm)
        }
        DocumentCommand::DocumentSetMeta { title, notes } => {
            if let Some(title) = title {
                engine.doc.meta.title = title;
            }
            if let Some(notes) = notes {
                engine.doc.meta.notes = notes;
            }
            changed
        }
        DocumentCommand::DocumentUpdateThumbnail {} => {
            engine.doc.meta.thumbnail_svg = Some(engine.doc.render_thumbnail(THUMBNAIL_BYTES));
            changed
        }
        DocumentCommand::DocumentNewFromTemplate { template, params } => {
            let mut doc =
                new_from_template(template, &params).map_err(|e| invalid(e.to_string()))?;
            doc.kerf = engine.doc.kerf.clone();
            engine.replace_document(doc);
            Ok(Effect::DocumentReset)
        }
        DocumentCommand::GroupMembers { .. }
        | DocumentCommand::GroupOf { .. }
        | DocumentCommand::SnapPoint(_)
        | DocumentCommand::MeasureDistance { .. }
        | DocumentCommand::QueryDimensions { .. }
        | DocumentCommand::SelectAll {}
        | DocumentCommand::SelectNone {}
        | DocumentCommand::TemplatesList {}
        | DocumentCommand::SelectByColor { .. }
        | DocumentCommand::SelectByOperation { .. }
        | DocumentCommand::SelectByLayer { .. }
        | DocumentCommand::ClipboardCopy { .. } => Err(EngineError::Internal(
            "a query reached the edit path".to_string(),
        )),
    }
}

fn group_create(
    engine: &mut Engine,
    ids: &[u64],
    groups: &[u64],
    name: String,
) -> Result<Effect, EngineError> {
    const NAME: &str = "group.create";
    let doc = &mut engine.doc;
    let mut members: Vec<GroupChild> = Vec::new();
    for id in ids {
        if doc.get_shape(*id).is_none() {
            return Err(invalid(format!("{NAME}: no shape has id {id}")));
        }
        members.push(GroupChild::Shape(*id));
    }
    for id in groups {
        if doc.group(*id).is_none() {
            return Err(invalid(format!("{NAME}: no group has id {id}")));
        }
        members.push(GroupChild::Group(*id));
    }
    if members.len() < 2 || BTreeSet::from_iter(members.iter()).len() != members.len() {
        return Err(invalid(format!(
            "{NAME}: expected two or more distinct shapes or groups"
        )));
    }
    let parents: BTreeSet<Option<u64>> = members.iter().map(|m| doc.group_parent(*m)).collect();
    let [parent] = parents.into_iter().collect::<Vec<_>>()[..] else {
        return Err(invalid(format!(
            "{NAME}: members sit in different groups; group their outer groups instead"
        )));
    };
    let id = doc.next_group_id();
    if let Some(parent) = parent.and_then(|p| doc.groups.iter_mut().find(|g| g.id == p)) {
        let at = parent
            .children
            .iter()
            .position(|c| members.contains(c))
            .unwrap_or(parent.children.len());
        parent.children.retain(|c| !members.contains(c));
        parent
            .children
            .insert(at.min(parent.children.len()), GroupChild::Group(id));
    }
    doc.groups.push(Group {
        id,
        name,
        children: members,
    });
    Ok(Effect::Document(DocumentEffect::GroupCreated { id }))
}

/// `ids` from the back of the artwork to the front: layer by layer, each in its member order.
/// Arrange changes that order, but not the order of `Document::shapes`.
pub fn back_to_front(doc: &Document, ids: impl IntoIterator<Item = u64>) -> Vec<u64> {
    // A shape in several layers counts where it shows: in the topmost visible one. Later
    // entries win, so the hidden layers come first.
    let mut place = std::collections::BTreeMap::new();
    for visible in [false, true] {
        for (at, layer) in doc.layers.iter().enumerate() {
            if layer.visible == visible {
                for (member, id) in layer.members.iter().enumerate() {
                    place.insert(*id, (at, member));
                }
            }
        }
    }
    let wanted: BTreeSet<u64> = ids.into_iter().collect();
    let mut order: Vec<u64> = doc
        .shapes()
        .map(|s| s.id)
        .filter(|id| wanted.contains(id))
        .collect();
    // A shape in no layer goes to the front, in document order.
    order.sort_by_key(|id| place.get(id).copied().unwrap_or((usize::MAX, 0)));
    order
}

/// Reorders one layer's shapes; `selected` may name shapes of other layers.
/// Same stacking logic as [`arrange`], on a layer's member ids.
fn arrange_members(members: &mut Vec<u64>, selected: &BTreeSet<u64>, order: ArrangeOrder) {
    let picked = |id: &u64| selected.contains(id);
    match order {
        ArrangeOrder::Front | ArrangeOrder::Back => {
            let (sel, rest): (Vec<_>, Vec<_>) = members.drain(..).partition(picked);
            *members = if order == ArrangeOrder::Front {
                rest.into_iter().chain(sel).collect()
            } else {
                sel.into_iter().chain(rest).collect()
            };
        }
        ArrangeOrder::Forward => {
            for i in (0..members.len().saturating_sub(1)).rev() {
                if picked(&members[i]) && !picked(&members[i + 1]) {
                    members.swap(i, i + 1);
                }
            }
        }
        ArrangeOrder::Backward => {
            for i in 1..members.len() {
                if picked(&members[i]) && !picked(&members[i - 1]) {
                    members.swap(i, i - 1);
                }
            }
        }
    }
}

fn color_sync(engine: &mut Engine, tolerance: f64, merge: bool) -> Result<Effect, EngineError> {
    if !(0.0..=442.0).contains(&tolerance) {
        return Err(invalid(
            "layer.color-sync: tolerance must be 0-442 (RGB distance)".to_string(),
        ));
    }
    let doc = &mut engine.doc;
    let mut representatives: Vec<[u8; 3]> = Vec::new();
    for op in doc.operations.iter_mut().filter(|o| !o.kind.is_guide()) {
        let Some(rgb) = op.color.as_deref().and_then(parse_hex_color) else {
            continue;
        };
        match representatives
            .iter()
            .find(|r| color_distance(**r, rgb) <= tolerance)
        {
            Some(r) => op.color = Some(format_hex_color(*r)),
            None => representatives.push(rgb),
        }
    }
    if merge {
        let mut i = 0;
        while i < doc.operations.len() {
            let key = |o: &Operation| {
                (!o.kind.is_guide() && !o.locked && o.color.is_some())
                    .then(|| (o.color.clone(), o.kind, o.effective_strategy()))
            };
            let Some(target) = doc.operations.get(i).and_then(key) else {
                i += 1;
                continue;
            };
            let mut j = i + 1;
            while j < doc.operations.len() {
                if doc.operations.get(j).and_then(key) == Some(target.clone()) {
                    let merged = doc.operations.remove(j);
                    if let Some(into) = doc.operations.get_mut(i) {
                        for m in &merged.members {
                            if !into.members.contains(m) {
                                into.members.push(*m);
                            }
                        }
                        into.visible |= merged.visible;
                    }
                } else {
                    j += 1;
                }
            }
            i += 1;
        }
    }
    Ok(Effect::Document(DocumentEffect::Changed))
}

fn positive_mm(value: f64, what: &str) -> Result<f64, EngineError> {
    if value.is_finite() && value > 0.0 && value <= MAX_PAGE_MM {
        Ok(value)
    } else {
        Err(invalid(format!(
            "{what}: {value} is not a positive size up to {MAX_PAGE_MM} mm"
        )))
    }
}

fn finite_distance(value: f64, what: &str) -> Result<f64, EngineError> {
    if value.is_finite() && value.abs() <= MAX_DISTANCE_MM {
        Ok(value)
    } else {
        Err(invalid(format!(
            "{what}: {value} is not a finite distance within {MAX_DISTANCE_MM} mm"
        )))
    }
}

/// The page size a request asks for; `current` is kept when it names no size.
fn page_size(
    request: &PageRequest,
    current: Option<(f64, f64)>,
    command: &str,
) -> Result<(f64, f64), EngineError> {
    let preset = request.preset.and_then(PagePreset::size_mm);
    let base = preset.or(current);
    let width = request.width_mm.or(base.map(|b| b.0));
    let height = request.height_mm.or(base.map(|b| b.1));
    let (Some(w), Some(h)) = (width, height) else {
        return Err(invalid(format!(
            "{command}: give a preset, or width_mm and height_mm"
        )));
    };
    let size = (
        positive_mm(w, &format!("{command}: width"))?,
        positive_mm(h, &format!("{command}: height"))?,
    );
    Ok(request.orientation.map_or(size, |o| o.apply(size)))
}

fn apply_labels(
    setup: &mut PageSetup,
    request: &PageRequest,
    command: &str,
) -> Result<(), EngineError> {
    let label = |value: &Option<String>| value.as_ref().map(|v| (!v.is_empty()).then(|| v.clone()));
    if let Some(name) = &request.name {
        setup.name = name.clone();
    }
    if let Some(mat) = label(&request.mat) {
        setup.mat = mat;
    } else if let Some(mat) = request.preset.and_then(PagePreset::mat_label) {
        setup.mat = Some(mat.to_string());
    }
    if let Some(media) = label(&request.media) {
        setup.media = media;
    }
    if let Some(color) = label(&request.color) {
        setup.color = match color {
            None => None,
            Some(text) => Some(format_hex_color(
                parse_hex_color(&text)
                    .ok_or_else(|| invalid(format!("{command}: color must be #rrggbb")))?,
            )),
        };
    }
    Ok(())
}

fn guide_make(engine: &mut Engine, ids: &[u64]) -> Result<Effect, EngineError> {
    let ids = editable_ids(engine, ids, "guide.make")?;
    if ids.is_empty() {
        return Err(invalid("guide.make: no shapes given".to_string()));
    }
    for id in &ids {
        let bounds = engine
            .doc
            .get_shape(*id)
            .and_then(stencilcraft_doc::Shape::bounds)
            .ok_or_else(|| invalid(format!("guide.make: shape {id} has no bounds")))?;
        for (axis, position_mm) in [
            (GuideAxis::Vertical, bounds.x0),
            (GuideAxis::Vertical, bounds.x1),
            (GuideAxis::Horizontal, bounds.y0),
            (GuideAxis::Horizontal, bounds.y1),
        ] {
            let exists = engine
                .doc
                .guides
                .iter()
                .any(|g| g.axis == axis && (g.position_mm - position_mm).abs() < 1e-9);
            if exists {
                continue;
            }
            if engine.doc.guides.len() >= canvas::MAX_GUIDES {
                return Err(invalid(format!(
                    "guide.make: a document holds at most {} guides",
                    canvas::MAX_GUIDES
                )));
            }
            engine.doc.guides.push(Guide {
                axis,
                position_mm,
                locked: false,
            });
        }
    }
    let selected: BTreeSet<u64> = ids.iter().copied().collect();
    for layer in &mut engine.doc.layers {
        layer.members.retain(|m| !selected.contains(m));
    }
    for op in &mut engine.doc.operations {
        op.members.retain(|m| !selected.contains(m));
    }
    engine.doc.shapes.retain(|s| !selected.contains(&s.id));
    Ok(Effect::ShapesRemoved { ids })
}

fn guide_release(engine: &mut Engine) -> Result<Effect, EngineError> {
    let (w, h) = (engine.doc.board.width_mm, engine.doc.board.height_mm);
    let released: Vec<Guide> = engine
        .doc
        .guides
        .iter()
        .filter(|g| !g.locked)
        .cloned()
        .collect();
    let mut ids = Vec::with_capacity(released.len());
    for guide in &released {
        let p = guide.position_mm;
        let (a, b) = match guide.axis {
            GuideAxis::Vertical => ((p, 0.0), (p, h)),
            GuideAxis::Horizontal => ((0.0, p), (w, p)),
        };
        let mut path = kurbo::BezPath::new();
        path.move_to(a);
        path.line_to(b);
        let shape = engine
            .doc
            .push_shape(0, path)
            .map_err(|e| invalid(format!("guide.release: {e}")))?;
        ids.push(shape.id);
    }
    if !ids.is_empty() {
        let cut = ensure_operation(
            &mut engine.doc,
            OperationKind::Cut,
            OperationSettings::default(),
        );
        op_add_members(&mut engine.doc, cut, &ids);
    }
    engine.doc.guides.retain(|g| g.locked);
    Ok(Effect::ShapesAdded { ids })
}

fn guide_mut<'a>(
    engine: &'a mut Engine,
    index: usize,
    command: &str,
    refuse_locked: bool,
) -> Result<&'a mut Guide, EngineError> {
    let count = engine.doc.guides.len();
    let guide = engine.doc.guides.get_mut(index).ok_or_else(|| {
        invalid(format!(
            "{command}: no guide {index} (document has {count})"
        ))
    })?;
    if refuse_locked && guide.locked {
        return Err(invalid(format!(
            "{command}: guide {index} is locked; unlock it first"
        )));
    }
    Ok(guide)
}

/// Copies shapes to the clipboard; returns how many.
fn copy(engine: &mut Engine, ids: &[u64], command: &str) -> Result<usize, EngineError> {
    let clip = snapshot(engine, ids, command)?;
    let count = clip.shapes.len();
    engine.use_clipboard(clip);
    Ok(count)
}

fn snapshot(engine: &Engine, ids: &[u64], command: &str) -> Result<Clip, EngineError> {
    snapshot_objects(engine, ids, &[], command)
}

fn snapshot_objects(
    engine: &Engine,
    ids: &[u64],
    image_ids: &[u64],
    command: &str,
) -> Result<Clip, EngineError> {
    let doc = &engine.doc;
    if ids.is_empty() && image_ids.is_empty() {
        return Err(invalid(format!("{command}: nothing selected")));
    }
    let (shapes, groups) = if ids.is_empty() {
        (Vec::new(), Vec::new())
    } else {
        let ids = unique_ids(ids, command)?;
        if ids.len() > MAX_CLIPBOARD_SHAPES {
            return Err(invalid(format!(
                "{command}: at most {MAX_CLIPBOARD_SHAPES} shapes at a time"
            )));
        }
        if let Some(id) = ids.iter().find(|id| doc.get_shape(**id).is_none()) {
            return Err(invalid(format!("{command}: no shape has id {id}")));
        }
        let selected: BTreeSet<u64> = ids.iter().copied().collect();
        let shapes: Vec<_> = back_to_front(doc, selected.iter().copied())
            .into_iter()
            .filter_map(|id| doc.get_shape(id))
            .map(|s| (doc.layer_of_shape(s.id), s.clone()))
            .collect();
        let whole: BTreeSet<u64> = doc
            .groups
            .iter()
            .filter(|g| {
                let members = doc.group_shapes(g.id);
                !members.is_empty() && members.iter().all(|s| selected.contains(s))
            })
            .map(|g| g.id)
            .collect();
        let groups = doc
            .groups
            .iter()
            .filter(|g| whole.contains(&g.id))
            .map(|g| Group {
                children: g
                    .children
                    .iter()
                    .copied()
                    .filter(|c| match c {
                        GroupChild::Shape(s) => selected.contains(s),
                        GroupChild::Group(g) => whole.contains(g),
                    })
                    .collect(),
                ..g.clone()
            })
            .collect();
        (shapes, groups)
    };
    let mut seen_images = BTreeSet::new();
    for &id in image_ids {
        if doc.get_image(id).is_none() {
            return Err(invalid(format!("{command}: no image has id {id}")));
        }
        seen_images.insert(id);
    }
    let images: Vec<_> = doc
        .images
        .iter()
        .filter(|img| seen_images.contains(&img.id))
        .cloned()
        .collect();
    let mut operations = doc.operations.clone();
    for op in &mut operations {
        op.members
            .retain(|m| seen_images.contains(m) || shapes.iter().any(|(_, s)| s.id == *m));
    }
    operations.retain(|op| !op.members.is_empty());
    Ok(Clip {
        source_engine: Some(engine.instance_id()),
        shapes,
        groups,
        operations: Some(operations),
        images,
    })
}

/// The surviving original operation `op` in the document it was copied from, when unlocked and
/// not already claimed.
fn original_operation_for_paste(
    doc: &Document,
    op: &Operation,
    same_document: bool,
    taken: &BTreeSet<u64>,
) -> Option<u64> {
    if !same_document {
        return None;
    }
    // Deleting or undoing an operation frees its id for another one, so the id alone is not enough.
    doc.operations
        .iter()
        .find(|o| {
            !o.locked
                && !taken.contains(&o.id)
                && o.id == op.id
                && o.kind == op.kind
                && (o.settings == op.settings || op.members.iter().any(|m| o.members.contains(m)))
        })
        .map(|o| o.id)
}

/// A fallback operation for pasting or replicating `op`: an unlocked, unclaimed operation with
/// matching kind, settings and visibility, else a new unlocked copy of `op`.
pub(crate) fn fallback_operation_for_paste(
    doc: &mut Document,
    op: &Operation,
    taken: &BTreeSet<u64>,
) -> u64 {
    if let Some(o) = doc.operations.iter().find(|o| {
        !o.locked
            && !taken.contains(&o.id)
            && o.kind == op.kind
            && o.settings == op.settings
            && o.visible == op.visible
    }) {
        return o.id;
    }
    let id = doc.next_operation_id();
    doc.operations.push(Operation {
        id,
        locked: false,
        members: Vec::new(),
        ..op.clone()
    });
    id
}

/// An existing unlocked operation with `kind` and `settings`, or a new one.
fn ensure_unlocked_operation(
    doc: &mut Document,
    kind: OperationKind,
    settings: OperationSettings,
) -> u64 {
    if let Some(op) = doc
        .operations
        .iter()
        .find(|o| !o.locked && o.kind == kind && o.settings == settings)
    {
        return op.id;
    }
    let id = doc.next_operation_id();
    doc.operations.push(Operation {
        id,
        name: kind.kind_name().to_string(),
        kind,
        settings,
        color: None,
        visible: true,
        locked: false,
        members: Vec::new(),
        icon: None,
    });
    id
}

fn paste(engine: &mut Engine, mode: PasteMode, offset_mm: f64) -> Result<Effect, EngineError> {
    const NAME: &str = "clipboard.paste";
    let Some(clip) = engine.document_state.clipboard.clone() else {
        return Err(invalid(format!("{NAME}: the clipboard is empty")));
    };
    let offset = match mode {
        PasteMode::Offset => finite_distance(offset_mm, "clipboard.paste: offset_mm")?,
        PasteMode::InPlace | PasteMode::InFront | PasteMode::InBack => 0.0,
    };
    let shift = Affine::translate((offset, offset));
    let same_document = clip.source_engine == Some(engine.instance_id());
    let doc = &mut engine.doc;
    let mut new_ids = Vec::with_capacity(clip.shapes.len());
    let mut remap = std::collections::BTreeMap::new();
    let eligible = |layer: &stencilcraft_doc::Layer| layer.visible && layer.takes_new_shapes();
    for (layer, shape) in &clip.shapes {
        let source_layer = if same_document {
            layer.filter(|&index| doc.layers.get(index).is_some_and(eligible))
        } else {
            None
        };
        let target = source_layer
            .or_else(|| doc.layers.iter().rposition(eligible))
            .ok_or_else(|| invalid(format!("{NAME}: no visible unlocked layer to paste into")))?;
        let id = doc.next_shape_id;
        doc.next_shape_id = id
            .checked_add(1)
            .ok_or_else(|| EngineError::Internal("shape ids exhausted".to_string()))?;
        let path = transform_path(&shape.path, shift);
        check_finite_path(&path, NAME)?;
        let mut copy = shape.clone();
        copy.id = id;
        copy.path = path;
        if layer.is_some() {
            copy.locked = false;
        }
        doc.shapes.push(copy);
        // Undo can free an ID for a different shape, even within the same tab.
        let at = match mode {
            PasteMode::InPlace | PasteMode::Offset => None,
            _ if source_layer.is_none() || doc.get_shape(shape.id) != Some(shape) => None,
            PasteMode::InFront => doc
                .layers
                .get(target)
                .and_then(|l| l.members.iter().position(|m| *m == shape.id))
                .map(|at| {
                    let l = doc.layers.get(target).map(|l| &l.members);
                    at + 1
                        + l.map_or(0, |ms| {
                            ms[at + 1..]
                                .iter()
                                .take_while(|m| remap.values().any(|v| *v == **m))
                                .count()
                        })
                }),
            PasteMode::InBack => doc
                .layers
                .get(target)
                .and_then(|l| l.members.iter().position(|m| *m == shape.id)),
        };
        match at {
            // Directly above the original, after copies already placed there.
            Some(at) => {
                let at = at.min(doc.layers.get(target).map_or(0, |l| l.members.len()));
                if let Some(l) = doc.layers.get_mut(target) {
                    l.members.insert(at, id);
                }
            }
            None => add_members(doc, target, &[id]),
        }
        remap.insert(shape.id, id);
        new_ids.push(id);
    }
    let mut group_ids = std::collections::BTreeMap::new();
    // Even a destination using u64::MAX can accept a nested group. Allocate from
    // the free IDs once so a saturated next_group_id cannot merge unrelated groups.
    let occupied: BTreeSet<_> = doc.groups.iter().map(|group| group.id).collect();
    let mut free = (1..=u64::MAX).filter(|id| !occupied.contains(id));
    for group in &clip.groups {
        let id = free
            .next()
            .ok_or_else(|| invalid("No free group IDs.".into()))?;
        group_ids.insert(group.id, id);
    }
    for group in &clip.groups {
        let children = group
            .children
            .iter()
            .filter_map(|c| match c {
                GroupChild::Shape(s) => remap.get(s).map(|n| GroupChild::Shape(*n)),
                GroupChild::Group(g) => group_ids.get(g).map(|n| GroupChild::Group(*n)),
            })
            .collect();
        doc.groups.push(Group {
            id: group_ids.get(&group.id).copied().unwrap_or_default(),
            name: group.name.clone(),
            children,
        });
    }
    let mut last_image = None;
    for mut image in clip.images {
        let source = image.id;
        image.x_mm += offset;
        image.y_mm += offset;
        let id = doc.push_image(image).map_err(|e| invalid(e.to_string()))?;
        remap.insert(source, id);
        last_image = Some(id);
    }
    if let Some(operations) = clip.operations {
        // Each copied operation has one of its own here: a shape in two equal cuts is cut twice.
        // Reserve surviving original targets first so a locked operation's fallback cannot steal
        // another copied operation's own target.
        let mut taken = BTreeSet::new();
        let mut targets: Vec<Option<u64>> = vec![None; operations.len()];
        for (slot, op) in targets.iter_mut().zip(&operations) {
            if let Some(target) = original_operation_for_paste(doc, op, same_document, &taken) {
                taken.insert(target);
                *slot = Some(target);
            }
        }
        for (slot, op) in targets.into_iter().zip(operations) {
            let target = slot.unwrap_or_else(|| {
                let id = fallback_operation_for_paste(doc, &op, &taken);
                taken.insert(id);
                id
            });
            let ids: Vec<u64> = op
                .members
                .iter()
                .filter_map(|m| remap.get(m).copied())
                .collect();
            op_add_members(doc, target, &ids);
        }
    } else if !new_ids.is_empty() {
        let cut = ensure_unlocked_operation(doc, OperationKind::Cut, OperationSettings::default());
        op_add_members(doc, cut, &new_ids);
    }
    if new_ids.is_empty()
        && let Some(id) = last_image
    {
        return Ok(Effect::ImageAdded { id });
    }
    Ok(Effect::ShapesAdded { ids: new_ids })
}

fn check_finite_path(path: &kurbo::BezPath, command: &str) -> Result<(), EngineError> {
    // VectorCraft stores points; the path must stay finite in both units.
    let ok = transform_path(path, Affine::scale(POINTS_PER_MM))
        .elements()
        .iter()
        .chain(path.elements())
        .all(path_element_is_finite);
    if ok {
        Ok(())
    } else {
        Err(invalid(format!(
            "{command}: the result lands outside the finite coordinate range"
        )))
    }
}

/// Selected shapes bundled into objects: a shape's outermost group is one object.
fn units(engine: &Engine, ids: &[u64], command: &str) -> Result<Vec<Vec<u64>>, EngineError> {
    let ids = editable_ids(engine, ids, command)?;
    let parents = engine.doc.group_parent_map();
    let mut out: Vec<(Option<u64>, Vec<u64>)> = Vec::new();
    for id in ids {
        let outer = canvas::group_chain_in(&parents, GroupChild::Shape(id))
            .first()
            .copied();
        match out.iter_mut().find(|(g, _)| outer.is_some() && *g == outer) {
            Some((_, members)) => members.push(id),
            None => out.push((outer, vec![id])),
        }
    }
    Ok(out.into_iter().map(|(_, members)| members).collect())
}

fn bounds_of(engine: &Engine, ids: &[u64], command: &str) -> Result<Rect, EngineError> {
    ids.iter()
        .filter_map(|id| {
            engine
                .doc
                .get_shape(*id)
                .and_then(stencilcraft_doc::Shape::bounds)
        })
        .reduce(|a, b| a.union(b))
        .ok_or_else(|| invalid(format!("{command}: the shapes have no bounds")))
}

fn units_bounds(engine: &Engine, ids: &[u64], command: &str) -> Result<Rect, EngineError> {
    let ids = unique_ids(ids, command)?;
    if let Some(id) = ids.iter().find(|id| engine.doc.get_shape(**id).is_none()) {
        return Err(invalid(format!("{command}: no shape has id {id}")));
    }
    bounds_of(engine, &ids, command)
}

fn apply_affine(
    engine: &mut Engine,
    ids: &[u64],
    affine: Affine,
    command: &str,
) -> Result<(), EngineError> {
    for id in ids {
        let shape = engine
            .doc
            .get_shape_mut(*id)
            .ok_or_else(|| invalid(format!("{command}: no shape has id {id}")))?;
        let path = transform_path(&shape.path, affine);
        check_finite_path(&path, command)?;
        shape.path = path;
    }
    Ok(())
}

fn transform(engine: &mut Engine, request: TransformRequest) -> Result<Effect, EngineError> {
    const NAME: &str = "transform.each";
    let scale_ok = |s: f64| s.is_finite() && (1e-6..=1e6).contains(&s.abs());
    if !(scale_ok(request.scale_x)
        && scale_ok(request.scale_y)
        && request.degrees.is_finite()
        && request.shear_degrees.is_finite()
        && request.shear_degrees.abs() <= 89.0
        && request.dx_mm.is_finite()
        && request.dy_mm.is_finite()
        && request.dx_mm.abs() <= MAX_DISTANCE_MM
        && request.dy_mm.abs() <= MAX_DISTANCE_MM)
    {
        return Err(invalid(format!(
            "{NAME}: moves must be finite, scales finite and non-zero (|s| 1e-6 to 1e6), degrees finite, shear within ±89°"
        )));
    }
    let objects = if request.each {
        units(engine, &request.ids, NAME)?
    } else {
        vec![editable_ids(engine, &request.ids, NAME)?]
    };
    let tan = request.shear_degrees.to_radians().tan();
    let shear = match request.shear_axis {
        DistributionAxis::Horizontal => Affine::skew(tan, 0.0),
        DistributionAxis::Vertical => Affine::skew(0.0, tan),
    };
    for object in &objects {
        let c = bounds_of(engine, object, NAME)?.center();
        let affine = Affine::translate((request.dx_mm + c.x, request.dy_mm + c.y))
            * Affine::rotate(request.degrees.to_radians())
            * Affine::scale_non_uniform(request.scale_x, request.scale_y)
            * shear
            * Affine::translate((-c.x, -c.y));
        apply_affine(engine, object, affine, NAME)?;
    }
    let ids = request.ids.clone();
    engine.document_state.last_transform = Some(TransformRequest {
        ids: Vec::new(),
        ..request
    });
    Ok(Effect::ShapesEdited { ids })
}

fn align_to_key(
    engine: &mut Engine,
    ids: &[u64],
    key: u64,
    alignment: Alignment,
) -> Result<Effect, EngineError> {
    const NAME: &str = "shapes.align-to-key";
    let objects = units(engine, ids, NAME)?;
    let Some(key_object) = objects.iter().find(|o| o.contains(&key)) else {
        return Err(invalid(format!(
            "{NAME}: key {key} must be one of the selected shapes"
        )));
    };
    let k = bounds_of(engine, key_object, NAME)?;
    for object in objects.iter().filter(|o| !o.contains(&key)) {
        let b = bounds_of(engine, object, NAME)?;
        let (dx, dy) = match alignment {
            Alignment::Left => (k.x0 - b.x0, 0.0),
            Alignment::HorizontalCenter => (k.center().x - b.center().x, 0.0),
            Alignment::Right => (k.x1 - b.x1, 0.0),
            Alignment::Top => (0.0, k.y0 - b.y0),
            Alignment::VerticalCenter => (0.0, k.center().y - b.center().y),
            Alignment::Bottom => (0.0, k.y1 - b.y1),
            Alignment::Center => (k.center().x - b.center().x, k.center().y - b.center().y),
        };
        apply_affine(engine, object, Affine::translate((dx, dy)), NAME)?;
    }
    Ok(Effect::ShapesEdited { ids: ids.to_vec() })
}

fn distribute_spacing(
    engine: &mut Engine,
    ids: &[u64],
    axis: DistributionAxis,
    gap_mm: f64,
) -> Result<Effect, EngineError> {
    const NAME: &str = "shapes.distribute-spacing";
    finite_distance(gap_mm, "shapes.distribute-spacing: gap_mm")?;
    let mut objects = units(engine, ids, NAME)?
        .into_iter()
        .map(|o| Ok((bounds_of(engine, &o, NAME)?, o)))
        .collect::<Result<Vec<_>, EngineError>>()?;
    if objects.len() < 2 {
        return Err(invalid(format!("{NAME}: select two or more objects")));
    }
    let horizontal = axis == DistributionAxis::Horizontal;
    let lo = |r: &Rect| if horizontal { r.x0 } else { r.y0 };
    objects.sort_by(|a, b| lo(&a.0).total_cmp(&lo(&b.0)));
    let mut next = objects
        .first()
        .map(|(r, _)| if horizontal { r.x1 } else { r.y1 })
        .unwrap_or_default()
        + gap_mm;
    for (bounds, object) in objects.iter().skip(1) {
        let d = next - lo(bounds);
        let shift = if horizontal { (d, 0.0) } else { (0.0, d) };
        apply_affine(engine, object, Affine::translate(shift), NAME)?;
        next += if horizontal {
            bounds.width()
        } else {
            bounds.height()
        } + gap_mm;
    }
    Ok(Effect::ShapesEdited { ids: ids.to_vec() })
}

/// Distance and angle from `from` to `to` (millimetres, document coordinates).
pub fn measure(from: [f64; 2], to: [f64; 2]) -> Result<Measurement, EngineError> {
    if !from.iter().chain(&to).all(|v| v.is_finite()) {
        return Err(invalid(
            "measure.distance: points must be finite".to_string(),
        ));
    }
    let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
    let mut angle = dy.atan2(dx).to_degrees();
    if angle <= -180.0 {
        angle += 360.0;
    }
    Ok(Measurement {
        distance_mm: dx.hypot(dy),
        dx_mm: dx,
        dy_mm: dy,
        angle_degrees: angle,
    })
}

#[derive(Clone, Copy, PartialEq)]
enum Axis {
    X,
    Y,
}

fn span(r: &Rect, axis: Axis) -> (f64, f64) {
    match axis {
        Axis::X => (r.x0, r.x1),
        Axis::Y => (r.y0, r.y1),
    }
}

/// A segment at main-axis coordinate pair (`a`, `b`) and cross coordinates (`c`, `d`).
fn line(axis: Axis, kind: SnapKind, (a, c): (f64, f64), (b, d): (f64, f64)) -> SnapLine {
    match axis {
        Axis::X => SnapLine {
            kind,
            from: [a, c],
            to: [b, d],
        },
        Axis::Y => SnapLine {
            kind,
            from: [c, a],
            to: [d, b],
        },
    }
}

struct Hit {
    offset: f64,
    target: SnapTarget,
    lines: Vec<SnapLine>,
}

/// Snaps a point or moving box to the grid, guides, other shapes' edges and centres, page
/// edges and centres, and equal spacing between neighbours, per the document's
/// [`stencilcraft_doc::SnapSettings`]. Each axis snaps independently to its nearest target
/// within the tolerance; ties go to guides, then objects and pages, then spacing, then grid.
/// A pure function of the document and the query.
pub fn snap(
    doc: &stencilcraft_doc::Document,
    query: &SnapQuery,
) -> Result<SnapResult, EngineError> {
    let settings = &doc.snap;
    let tolerance = query.tolerance_mm.unwrap_or(settings.tolerance_mm);
    let finite = [query.x, query.y, query.width, query.height, tolerance]
        .iter()
        .all(|v| v.is_finite() && v.abs() <= MAX_DISTANCE_MM);
    if !finite || query.width < 0.0 || query.height < 0.0 || tolerance < 0.0 {
        return Err(invalid(
            "snap.point: position, size and tolerance must be finite, size and tolerance non-negative"
                .to_string(),
        ));
    }
    let moving = Rect::new(
        query.x,
        query.y,
        query.x + query.width,
        query.y + query.height,
    );
    let exclude: BTreeSet<u64> = query.exclude.iter().copied().collect();
    let other_shapes: Vec<&stencilcraft_doc::Shape> = doc
        .layers
        .iter()
        .filter(|l| l.visible)
        .flat_map(|l| l.members.iter().filter_map(|id| doc.get_shape(*id)))
        .filter(|s| !s.hidden && !exclude.contains(&s.id))
        .collect();
    let others: Vec<Rect> = other_shapes.iter().filter_map(|s| s.bounds()).collect();
    let pages: Vec<Rect> = doc.all_pages().iter().map(Page::rect).collect();
    let smart = !query.within_media || pages.iter().any(|page| page.contains(moving.center()));
    if smart
        && settings.points
        && let Some(result) = snap_to_point(query, moving, &other_shapes, tolerance)
    {
        return Ok(result);
    }
    let extent = pages
        .iter()
        .chain(&others)
        .fold(moving, |acc, r| acc.union(*r));
    // Off the media with `within_media`, nothing but the grid and guides: no shape or page
    // targets.
    let (others, pages) = if smart {
        (others, pages)
    } else {
        (Vec::new(), Vec::new())
    };
    let x = snap_axis(doc, Axis::X, moving, &others, &pages, extent, tolerance);
    let y = snap_axis(doc, Axis::Y, moving, &others, &pages, extent, tolerance);
    let dx = x.as_ref().map_or(0.0, |h| h.offset);
    let dy = y.as_ref().map_or(0.0, |h| h.offset);
    let mut lines = Vec::new();
    let mut targets = [None, None];
    for (slot, hit) in targets.iter_mut().zip([x, y]) {
        if let Some(hit) = hit {
            lines.extend(hit.lines);
            *slot = Some(hit.target);
        }
    }
    let [snapped_x, snapped_y] = targets;
    Ok(SnapResult {
        x: query.x + dx,
        y: query.y + dy,
        dx,
        dy,
        snapped_x,
        snapped_y,
        lines,
    })
}

/// Snap to point: the nearest anchor point of another shape to the moving point (or to a
/// corner or the centre of the moving box), when it lies within `tolerance` in both axes.
/// A point match moves both axes at once, so it wins over the per-axis targets.
fn snap_to_point(
    query: &SnapQuery,
    moving: Rect,
    others: &[&stencilcraft_doc::Shape],
    tolerance: f64,
) -> Option<SnapResult> {
    let refs = if moving.width() > 0.0 || moving.height() > 0.0 {
        vec![
            kurbo::Point::new(moving.x0, moving.y0),
            kurbo::Point::new(moving.x1, moving.y0),
            kurbo::Point::new(moving.x1, moving.y1),
            kurbo::Point::new(moving.x0, moving.y1),
            moving.center(),
        ]
    } else {
        vec![kurbo::Point::new(moving.x0, moving.y0)]
    };
    let mut best: Option<(f64, kurbo::Point, kurbo::Point)> = None;
    for shape in others {
        for el in shape.path.elements() {
            let node = match *el {
                kurbo::PathEl::MoveTo(p)
                | kurbo::PathEl::LineTo(p)
                | kurbo::PathEl::QuadTo(_, p)
                | kurbo::PathEl::CurveTo(_, _, p) => p,
                kurbo::PathEl::ClosePath => continue,
            };
            for r in &refs {
                let d = node - *r;
                if d.x.abs() <= tolerance
                    && d.y.abs() <= tolerance
                    && best.is_none_or(|(b, ..)| d.hypot() < b)
                {
                    best = Some((d.hypot(), node, *r));
                }
            }
        }
    }
    let (_, node, r) = best?;
    let (dx, dy) = (node.x - r.x, node.y - r.y);
    let target = |value_mm| SnapTarget {
        kind: SnapKind::Point,
        value_mm,
    };
    Some(SnapResult {
        x: query.x + dx,
        y: query.y + dy,
        dx,
        dy,
        snapped_x: Some(target(node.x)),
        snapped_y: Some(target(node.y)),
        lines: vec![SnapLine {
            kind: SnapKind::Point,
            from: [node.x, node.y],
            to: [node.x, node.y],
        }],
    })
}

fn snap_axis(
    doc: &stencilcraft_doc::Document,
    axis: Axis,
    moving: Rect,
    others: &[Rect],
    pages: &[Rect],
    extent: Rect,
    tolerance: f64,
) -> Option<Hit> {
    let settings = &doc.snap;
    let cross = match axis {
        Axis::X => Axis::Y,
        Axis::Y => Axis::X,
    };
    let (lo, hi) = span(&moving, axis);
    let (clo, chi) = span(&moving, cross);
    let refs: Vec<f64> = if hi > lo {
        vec![lo, (lo + hi) / 2.0, hi]
    } else {
        vec![lo]
    };
    let (elo, ehi) = span(&extent, cross);
    // Candidates in tie-break order; the nearest within tolerance wins, the first on ties.
    let mut hits: Vec<Hit> = Vec::new();
    let hit = |offset: f64, target: SnapTarget, lines: Vec<SnapLine>| Hit {
        offset,
        target,
        lines,
    };
    // A target at `value`: each reference may snap to it; the line spans `cross_span`.
    let at = |value: f64, kind: SnapKind, cross_span: (f64, f64)| {
        let (a, b) = (cross_span.0.min(clo), cross_span.1.max(chi));
        refs.iter()
            .map(|r| {
                hit(
                    value - r,
                    SnapTarget {
                        kind,
                        value_mm: value,
                    },
                    vec![line(axis, kind, (value, a), (value, b))],
                )
            })
            .collect::<Vec<_>>()
    };
    if settings.guides {
        let wanted = match axis {
            Axis::X => GuideAxis::Vertical,
            Axis::Y => GuideAxis::Horizontal,
        };
        for g in doc.guides.iter().filter(|g| g.axis == wanted) {
            hits.extend(at(g.position_mm, SnapKind::Guide, (elo, ehi)));
        }
    }
    if settings.objects {
        for (rects, edge, center) in [
            (others, SnapKind::Edge, SnapKind::Center),
            (pages, SnapKind::Page, SnapKind::Page),
        ] {
            for r in rects {
                let (a, b) = span(r, axis);
                let s = span(r, cross);
                hits.extend(at(a, edge, s));
                hits.extend(at((a + b) / 2.0, center, s));
                hits.extend(at(b, edge, s));
            }
        }
    }
    if settings.spacing && hi > lo {
        // Neighbours level with the moving box along the cross axis, in main-axis order.
        let mut row: Vec<(f64, f64)> = others
            .iter()
            .filter(|r| {
                let (a, b) = span(r, cross);
                a < chi && b > clo
            })
            .map(|r| span(r, axis))
            .collect();
        row.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mid = (clo.max(elo) + chi.min(ehi)) / 2.0;
        let w = hi - lo;
        for pair in row.windows(2) {
            let [(a0, a1), (b0, b1)] = [pair[0], pair[1]];
            let gap = b0 - a1;
            if gap < 0.0 {
                continue;
            }
            let marks = |segments: [(f64, f64); 2]| {
                segments
                    .iter()
                    .map(|(s, e)| line(axis, SnapKind::Spacing, (*s, mid), (*e, mid)))
                    .collect::<Vec<_>>()
            };
            let target = |value| SnapTarget {
                kind: SnapKind::Spacing,
                value_mm: value,
            };
            // After the pair, before it, or centred in its gap.
            let after = b1 + gap;
            hits.push(hit(
                after - lo,
                target(after),
                marks([(a1, b0), (b1, after)]),
            ));
            let before = a0 - gap;
            hits.push(hit(
                before - hi,
                target(before - w),
                marks([(before, a0), (a1, b0)]),
            ));
            if gap >= w {
                let start = a1 + (gap - w) / 2.0;
                hits.push(hit(
                    start - lo,
                    target(start),
                    marks([(a1, start), (start + w, b0)]),
                ));
            }
        }
    }
    if settings.grid {
        let step = doc.grid.step_mm();
        if step.is_finite() && step > 0.0 {
            for r in &refs {
                let value = (r / step).round() * step;
                hits.extend(at(value, SnapKind::Grid, (elo, ehi)));
            }
        }
    }
    let mut best: Option<Hit> = None;
    for h in hits {
        if h.offset.abs() <= tolerance
            && best
                .as_ref()
                .is_none_or(|b| h.offset.abs() < b.offset.abs())
        {
            best = Some(h);
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::super::Command;
    use super::*;
    use stencilcraft_doc::{Document, Strategy};

    fn rect(x: f64, y: f64, w: f64, h: f64) -> kurbo::BezPath {
        super::super::rect_path(x, y, w, h)
    }

    /// An engine with three 10 mm squares at x = 0, 20 and 40 (ids 1, 2, 3).
    fn three() -> Engine {
        let mut doc = Document::default();
        for x in [0.0, 20.0, 40.0] {
            doc.push_shape(0, rect(x, 0.0, 10.0, 10.0)).unwrap();
        }
        Engine::new(doc)
    }

    fn run(engine: &mut Engine, command: DocumentCommand) -> Effect {
        engine.run(Command::Document(command)).unwrap()
    }

    fn bounds(engine: &Engine, id: u64) -> Rect {
        engine.doc.get_shape(id).unwrap().bounds().unwrap()
    }

    fn order(engine: &Engine) -> Vec<u64> {
        engine.doc.layers[0].members.clone()
    }

    #[test]
    fn commands_round_trip_through_the_command_json() {
        let samples = [
            DocumentCommand::GroupCreate {
                ids: vec![1, 2],
                groups: vec![],
                name: "g".to_string(),
            },
            DocumentCommand::GuideClear {},
            DocumentCommand::GuideLockAll { locked: true },
            DocumentCommand::GuideMake { ids: vec![1] },
            DocumentCommand::GuideRelease {},
            DocumentCommand::PageAdd(PageRequest {
                preset: Some(PagePreset::A4),
                ..PageRequest::default()
            }),
            DocumentCommand::PageSet {
                index: 0,
                request: PageRequest {
                    width_mm: Some(100.0),
                    ..PageRequest::default()
                },
            },
            DocumentCommand::SnapPoint(SnapQuery::default()),
            DocumentCommand::TransformEach(TransformRequest {
                ids: vec![1],
                dx_mm: 1.0,
                dy_mm: 0.0,
                scale_x: 1.0,
                scale_y: 1.0,
                degrees: 0.0,
                each: true,
                ..TransformRequest::default()
            }),
            DocumentCommand::ShapesShear {
                ids: vec![1],
                degrees: 20.0,
                axis: DistributionAxis::Vertical,
            },
            DocumentCommand::LayerAddMembers {
                layer: 0,
                ids: vec![1, 2],
            },
            DocumentCommand::LayerRemoveMembers {
                layer: 0,
                ids: vec![2],
            },
            DocumentCommand::LayerSetOperation {
                index: 0,
                operation: Some(OperationKind::Cut),
            },
            DocumentCommand::OperationCreate {
                name: "cut".to_string(),
                kind: OperationKind::Cut,
                settings: OperationSettings::default(),
                color: None,
                icon: None,
                members: vec![1, 2],
            },
            DocumentCommand::OperationMove { from: 0, to: 1 },
            DocumentCommand::OperationSetLocked {
                id: 1,
                locked: true,
            },
            DocumentCommand::OperationMoveMembers {
                from: 1,
                to: 2,
                ids: vec![1, 2],
                copy: false,
            },
            DocumentCommand::OperationMoveMembersMany {
                to: 2,
                moves: vec![(1, vec![1]), (3, vec![2, 4])],
                copy: true,
            },
        ];
        for command in samples {
            let wrapped = Command::Document(command);
            let json = serde_json::to_value(&wrapped).unwrap();
            assert!(json["command"].is_string(), "{json}");
            let back: Command = serde_json::from_value(json).unwrap();
            assert_eq!(back, wrapped);
        }
        // Old commands still parse to their own variants; MCP-style `{}` params work.
        let undo: Command =
            serde_json::from_value(serde_json::json!({"command": "edit.undo"})).unwrap();
        assert_eq!(undo, Command::Undo);
        let clear: Command =
            serde_json::from_value(serde_json::json!({"command": "guide.clear", "params": {}}))
                .unwrap();
        assert_eq!(clear, Command::Document(DocumentCommand::GuideClear {}));
        let paste: Command =
            serde_json::from_value(serde_json::json!({"command": "clipboard.paste", "params": {}}))
                .unwrap();
        assert_eq!(
            paste,
            Command::Document(DocumentCommand::ClipboardPaste {
                mode: PasteMode::Offset,
                offset_mm: 5.0
            })
        );
        assert!(
            serde_json::from_value::<Command>(serde_json::json!({"command": "no.such"})).is_err()
        );
    }

    #[test]
    fn groups_nest_ungroup_and_undo() {
        let mut e = three();
        let Effect::Document(DocumentEffect::GroupCreated { id: inner }) = run(
            &mut e,
            DocumentCommand::GroupCreate {
                ids: vec![1, 2],
                groups: vec![],
                name: "pair".to_string(),
            },
        ) else {
            panic!("no group");
        };
        let Effect::Document(DocumentEffect::GroupCreated { id: outer }) = run(
            &mut e,
            DocumentCommand::GroupCreate {
                ids: vec![3],
                groups: vec![inner],
                name: String::new(),
            },
        ) else {
            panic!("no group");
        };
        assert_eq!(
            run(&mut e, DocumentCommand::GroupOf { id: 1 }),
            Effect::Document(DocumentEffect::GroupOf {
                group: Some(outer),
                ids: vec![1, 2, 3]
            })
        );
        // Members in different parents are refused, and nothing changes.
        let err = e.run(Command::Document(DocumentCommand::GroupCreate {
            ids: vec![1, 3],
            groups: vec![],
            name: String::new(),
        }));
        assert!(err.is_err());
        // Save/load keeps the nesting; a vectorcraft edit keeps groups too.
        let back = Document::load_json(&e.doc.save_json().unwrap()).unwrap();
        assert_eq!(back.group_chain(GroupChild::Shape(1)), vec![outer, inner]);
        e.run(Command::ShapeMove {
            id: 1,
            dx_mm: 1.0,
            dy_mm: 0.0,
        })
        .unwrap();
        assert_eq!(e.doc.group_chain(GroupChild::Shape(1)), vec![outer, inner]);
        e.run(Command::Undo).unwrap();
        // Ungroup the outer group: the inner one becomes top-level.
        run(&mut e, DocumentCommand::GroupUngroup { id: outer });
        assert_eq!(e.doc.group_chain(GroupChild::Shape(1)), vec![inner]);
        assert_eq!(e.doc.group_chain(GroupChild::Shape(3)), Vec::<u64>::new());
        e.run(Command::Undo).unwrap();
        assert_eq!(e.doc.group_chain(GroupChild::Shape(1)), vec![outer, inner]);
        // Removing grouped shapes prunes the groups on the next save.
        e.run(Command::ShapesRemove { ids: vec![1, 2] }).unwrap();
        let back = Document::load_json(&e.doc.save_json().unwrap()).unwrap();
        assert_eq!(back.groups.len(), 1);
        assert_eq!(back.groups[0].children, vec![GroupChild::Shape(3)]);
    }

    #[test]
    fn editing_one_shape_leaves_the_others_in_their_operations() {
        let mut e = Engine::new(Document::default());
        let square = |x: f64| Command::ShapeAddRect {
            x,
            y: 10.0,
            width: 10.0,
            height: 10.0,
        };
        for x in [10.0, 30.0, 50.0] {
            e.run(square(x)).unwrap();
        }
        let cut = e.doc.operations[0].id;
        // 2 is a fold line, 3 has a cut of its own, and neither is in the plain cut.
        for (name, kind, id) in [
            ("Fold", stencilcraft_doc::OperationKind::Score, 2),
            ("Deep cut", stencilcraft_doc::OperationKind::Cut, 3),
        ] {
            run(
                &mut e,
                DocumentCommand::OperationCreate {
                    name: name.to_string(),
                    kind,
                    settings: Default::default(),
                    color: None,
                    icon: None,
                    members: vec![id],
                },
            );
        }
        run(
            &mut e,
            DocumentCommand::OperationRemoveMembers {
                id: cut,
                ids: vec![2, 3],
            },
        );
        // 4 is in no operation.
        e.run(square(90.0)).unwrap();
        run(
            &mut e,
            DocumentCommand::OperationRemoveMembers {
                id: cut,
                ids: vec![4],
            },
        );
        let members = |e: &Engine| -> Vec<Vec<u64>> {
            e.doc
                .operations
                .iter()
                .map(|op| op.members.clone())
                .collect()
        };
        assert_eq!(members(&e), [vec![1], vec![2], vec![3]]);

        e.run(square(70.0)).unwrap();
        assert_eq!(members(&e), [vec![1, 5], vec![2], vec![3]], "drawing");
        for id in [1, 2] {
            e.run(Command::ShapeMove {
                id,
                dx_mm: 1.0,
                dy_mm: 0.0,
            })
            .unwrap();
            assert_eq!(members(&e), [vec![1, 5], vec![2], vec![3]], "moving {id}");
        }
        e.run(Command::ShapesRemove { ids: vec![5] }).unwrap();
        assert_eq!(members(&e), [vec![1], vec![2], vec![3]], "deleting");
        e.doc.validate().unwrap();
    }

    /// What each operation holds, by kind.
    fn by_kind(e: &Engine) -> Vec<(OperationKind, Vec<u64>)> {
        let ops = e.doc.operations.iter();
        ops.map(|op| (op.kind, op.members.clone())).collect()
    }

    /// A document with one 10 mm square, which is only scored.
    fn scored_square() -> Engine {
        let mut e = Engine::new(Document::default());
        e.run(Command::ShapeAddRect {
            x: 10.0,
            y: 10.0,
            width: 10.0,
            height: 10.0,
        })
        .unwrap();
        let id = e.doc.operations[0].id;
        let kind = OperationKind::Score;
        run(&mut e, DocumentCommand::OperationSetKind { id, kind });
        assert_eq!(by_kind(&e), [(OperationKind::Score, vec![1])]);
        e
    }

    fn nudge(e: &mut Engine, id: u64) {
        e.run(Command::ShapeMove {
            id,
            dx_mm: 1.0,
            dy_mm: 0.0,
        })
        .unwrap();
    }

    #[test]
    fn the_pieces_of_a_shape_stay_in_its_operations() {
        let mut e = scored_square();
        e.run(Command::ShapesKnife {
            ids: vec![1],
            from: [15.0, 0.0],
            to: [15.0, 30.0],
            mode: crate::cut_tools::CutMode::Solid,
            gap_mm: 0.0,
        })
        .unwrap();
        assert_eq!(by_kind(&e), [(OperationKind::Score, vec![1, 2])]);
        nudge(&mut e, 1);
        assert_eq!(by_kind(&e), [(OperationKind::Score, vec![1, 2])]);
    }

    #[test]
    fn a_pasted_shape_joins_the_operations_of_the_original() {
        let mut e = scored_square();
        let clip = e.clipboard_snapshot(&[1]).unwrap();
        let paste = DocumentCommand::ClipboardPaste {
            mode: PasteMode::InPlace,
            offset_mm: 0.0,
        };
        e.use_clipboard(clip.clone());
        run(&mut e, paste.clone());
        nudge(&mut e, 2);
        assert_eq!(by_kind(&e), [(OperationKind::Score, vec![1, 2])]);

        // Another document gets the operation with the shape.
        let mut other = Engine::new(Document::default());
        other.use_clipboard(clip);
        run(&mut other, paste.clone());
        nudge(&mut other, 1);
        assert_eq!(by_kind(&other), [(OperationKind::Score, vec![1])]);

        // Artwork from another app has none, so it is cut, like a drawn shape.
        let mut artwork = Document::default();
        artwork.push_shape(0, rect(0.0, 0.0, 5.0, 5.0)).unwrap();
        let mut foreign = Engine::new(Document::default());
        foreign.use_clipboard(Clip::artwork(artwork).unwrap());
        run(&mut foreign, paste);
        nudge(&mut foreign, 1);
        assert_eq!(by_kind(&foreign), [(OperationKind::Cut, vec![1])]);
    }

    #[test]
    fn pasting_into_another_document_keeps_each_operation_apart_and_switched_off() {
        let mut e = scored_square();
        for _ in 0..2 {
            run(
                &mut e,
                DocumentCommand::OperationCreate {
                    name: "Pass".to_string(),
                    kind: OperationKind::Cut,
                    settings: Default::default(),
                    color: None,
                    icon: None,
                    members: vec![1],
                },
            );
        }
        let off = e.doc.operations[0].id;
        run(
            &mut e,
            DocumentCommand::OperationSetVisible {
                id: off,
                visible: false,
            },
        );
        let clip = e.clipboard_snapshot(&[1]).unwrap();
        let mut other = Engine::new(Document::default());
        other.use_clipboard(clip);
        run(
            &mut other,
            DocumentCommand::ClipboardPaste {
                mode: PasteMode::InPlace,
                offset_mm: 0.0,
            },
        );
        let state = |e: &Engine| -> Vec<_> {
            let ops = e.doc.operations.iter();
            ops.map(|op| (op.kind, op.visible, op.members.clone()))
                .collect()
        };
        assert_eq!(state(&other), state(&e));
    }

    #[test]
    fn a_paste_leaves_a_locked_operation_and_one_that_reuses_the_id_alone() {
        let paste = DocumentCommand::ClipboardPaste {
            mode: PasteMode::InPlace,
            offset_mm: 0.0,
        };
        let mut e = scored_square();
        let clip = e.clipboard_snapshot(&[1]).unwrap();
        let id = e.doc.operations[0].id;
        run(
            &mut e,
            DocumentCommand::OperationSetLocked { id, locked: true },
        );
        e.use_clipboard(clip);
        run(&mut e, paste.clone());
        assert_eq!(
            by_kind(&e),
            [
                (OperationKind::Score, vec![1]),
                (OperationKind::Score, vec![2])
            ]
        );

        // The score operation is replaced by another one, which gets its id.
        let mut e = scored_square();
        let clip = e.clipboard_snapshot(&[1]).unwrap();
        run(&mut e, DocumentCommand::OperationDelete { id });
        let settings = OperationSettings {
            passes: 3,
            ..Default::default()
        };
        run(
            &mut e,
            DocumentCommand::OperationCreate {
                name: "Other".to_string(),
                kind: OperationKind::Score,
                settings,
                color: None,
                icon: None,
                members: vec![1],
            },
        );
        run(
            &mut e,
            DocumentCommand::OperationRemoveMembers { id, ids: vec![1] },
        );
        assert_eq!(e.doc.operations[0].id, id);
        e.use_clipboard(clip);
        run(&mut e, paste);
        assert_eq!(
            by_kind(&e),
            [
                (OperationKind::Score, vec![]),
                (OperationKind::Score, vec![2])
            ]
        );
    }

    #[test]
    fn locked_source_fallback_does_not_steal_another_copied_operation_or_foreign_paste() {
        let paste = DocumentCommand::ClipboardPaste {
            mode: PasteMode::InPlace,
            offset_mm: 0.0,
        };
        let mut e = Engine::new(Document::default());
        e.run(Command::ShapeAddRect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        })
        .unwrap();
        e.run(Command::ShapeAddRect {
            x: 20.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        })
        .unwrap();
        let op_a = e.doc.operations[0].id;
        run(
            &mut e,
            DocumentCommand::OperationRemoveMembers {
                id: op_a,
                ids: vec![2],
            },
        );
        run(
            &mut e,
            DocumentCommand::OperationCreate {
                name: "Cut B".to_string(),
                kind: OperationKind::Cut,
                settings: Default::default(),
                color: None,
                icon: None,
                members: vec![2],
            },
        );
        let clip = e.clipboard_snapshot(&[1, 2]).unwrap();
        run(
            &mut e,
            DocumentCommand::OperationSetLocked {
                id: op_a,
                locked: true,
            },
        );
        e.use_clipboard(clip);
        run(&mut e, paste.clone());
        // Shape 1's copy gets a new operation; shape 2's copy still rejoins Cut B (op 1).
        assert_eq!(
            by_kind(&e),
            [
                (OperationKind::Cut, vec![1]),
                (OperationKind::Cut, vec![2, 4]),
                (OperationKind::Cut, vec![3]),
            ]
        );

        // Foreign artwork also skips a locked default Cut operation.
        let mut foreign = Engine::new(Document::default());
        foreign
            .run(Command::ShapeAddRect {
                x: 0.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            })
            .unwrap();
        let locked_cut = foreign.doc.operations[0].id;
        run(
            &mut foreign,
            DocumentCommand::OperationSetLocked {
                id: locked_cut,
                locked: true,
            },
        );
        let mut artwork = Document::default();
        artwork.push_shape(0, rect(0.0, 0.0, 5.0, 5.0)).unwrap();
        foreign.use_clipboard(Clip::artwork(artwork).unwrap());
        run(&mut foreign, paste);
        assert_eq!(
            by_kind(&foreign),
            [(OperationKind::Cut, vec![1]), (OperationKind::Cut, vec![2])]
        );
        assert!(foreign.doc.operations[0].locked);
        assert!(!foreign.doc.operations[1].locked);
    }

    #[test]
    fn back_to_front_counts_a_shape_where_it_shows() {
        let mut e = three();
        e.doc.layers = vec![
            stencilcraft_doc::Layer::new("below"),
            stencilcraft_doc::Layer::new("above"),
        ];
        e.doc.layers[0].members = vec![1, 2, 3];
        e.doc.layers[1].members = vec![1];
        assert_eq!(back_to_front(&e.doc, [1, 2, 3]), [2, 3, 1]);
        // Hidden, the upper layer does not lift shape 1 any more.
        e.doc.layers[1].visible = false;
        assert_eq!(back_to_front(&e.doc, [1, 2, 3]), [1, 2, 3]);
        // A shape that is only in hidden layers still has its place there.
        e.doc.layers[0].members = vec![2, 3];
        assert_eq!(back_to_front(&e.doc, [1, 2, 3]), [2, 3, 1]);
    }

    #[test]
    fn deleting_shapes_prunes_their_operation_memberships() {
        let mut e = three();
        run(
            &mut e,
            DocumentCommand::OperationCreate {
                name: "Cut".to_string(),
                kind: stencilcraft_doc::OperationKind::Cut,
                settings: Default::default(),
                color: None,
                icon: None,
                members: vec![1, 2, 3],
            },
        );
        let op = e.doc.operations[0].id;
        e.run(Command::ShapesRemove { ids: vec![1, 2] }).unwrap();
        assert_eq!(
            e.doc.operations[0].members,
            vec![3],
            "the deleted shapes are gone and the live one stays"
        );
        // Undo brings the shapes back with their membership.
        e.run(Command::Undo).unwrap();
        assert_eq!(e.doc.shape_count(), 3);
        assert_eq!(e.doc.operations[0].members, vec![1, 2, 3]);
        e.run(Command::Redo).unwrap();
        assert_eq!(e.doc.operations[0].members, vec![3]);
        // The document stays valid, so the operation itself can still be deleted.
        run(&mut e, DocumentCommand::OperationDelete { id: op });
        assert!(e.doc.operations.iter().all(|other| other.id != op));
    }

    #[test]
    fn arrange_orders_and_undo() {
        let mut e = three();
        let arrange = |e: &mut Engine, ids: Vec<u64>, order| {
            run(e, DocumentCommand::ShapesArrange { ids, order });
        };
        arrange(&mut e, vec![1], ArrangeOrder::Front);
        assert_eq!(order(&e), vec![2, 3, 1]);
        arrange(&mut e, vec![1], ArrangeOrder::Backward);
        assert_eq!(order(&e), vec![2, 1, 3]);
        arrange(&mut e, vec![2, 1], ArrangeOrder::Forward);
        assert_eq!(order(&e), vec![3, 2, 1]);
        arrange(&mut e, vec![1], ArrangeOrder::Back);
        assert_eq!(order(&e), vec![1, 3, 2]);
        e.run(Command::Undo).unwrap();
        assert_eq!(order(&e), vec![3, 2, 1]);
        // The VectorCraft session follows the new order: a later edit keeps it.
        e.run(Command::ShapeMove {
            id: 3,
            dx_mm: 1.0,
            dy_mm: 1.0,
        })
        .unwrap();
        assert_eq!(order(&e), vec![3, 2, 1]);
    }

    #[test]
    fn layers_move_rename_lock_template_and_shapes_change_layer() {
        let mut e = three();
        e.run(Command::LayerAdd {
            name: "score".to_string(),
            operation: op_of_style(CutStyle::Engrave),
        })
        .unwrap();
        run(
            &mut e,
            DocumentCommand::ShapesMoveToLayer {
                ids: vec![2],
                layer: 1,
            },
        );
        assert_eq!(e.doc.layers[1].members, vec![2]);
        assert!(
            e.doc
                .operations
                .iter()
                .any(|o| o.kind == OperationKind::Engrave)
        );
        run(&mut e, DocumentCommand::LayerMove { from: 1, to: 0 });
        assert_eq!(e.doc.layers[0].name, "score");
        run(
            &mut e,
            DocumentCommand::LayerRename {
                index: 0,
                name: "Score lines".to_string(),
            },
        );
        assert_eq!(e.doc.layers[0].name, "Score lines");
        // A locked layer refuses edits from both command sets.
        run(
            &mut e,
            DocumentCommand::LayerSetLocked {
                index: 1,
                locked: true,
            },
        );
        assert!(
            e.run(Command::ShapeMove {
                id: 1,
                dx_mm: 1.0,
                dy_mm: 0.0
            })
            .is_err()
        );
        assert!(
            e.run(Command::Document(DocumentCommand::ShapesArrange {
                ids: vec![1],
                order: ArrangeOrder::Front
            }))
            .is_err()
        );
        let Effect::Selection { ids } = run(&mut e, DocumentCommand::SelectAll {}) else {
            panic!()
        };
        assert_eq!(ids, vec![2], "locked layer shapes are not selectable");
        // New shapes skip locked and template layers.
        run(
            &mut e,
            DocumentCommand::LayerSetTemplate {
                index: 0,
                template: true,
            },
        );
        let Effect::ShapeAdded { id } = e
            .run(Command::ShapeAddPath {
                path: rect(0.0, 50.0, 5.0, 5.0),
                style: CutStyle::Engrave,
            })
            .unwrap()
        else {
            panic!()
        };
        let layer = e.doc.layer_of_shape(id).unwrap();
        assert!(
            e.doc.layers[layer].takes_new_shapes(),
            "landed on layer {layer}"
        );
        let undo_count = (0..10).filter(|_| e.undo()).count();
        assert!(undo_count >= 6);
        assert_eq!(e.doc.layers.len(), 1);
        assert_eq!(order(&e), vec![1, 2, 3]);
        assert!(
            e.run(Command::Document(DocumentCommand::LayerRename {
                index: 5,
                name: "x".to_string()
            }))
            .is_err()
        );
    }

    #[test]
    fn templates_are_not_exported() {
        let mut e = three();
        run(
            &mut e,
            DocumentCommand::LayerSetOperation {
                index: 0,
                operation: op_of_style(CutStyle::Cut),
            },
        );
        e.run(Command::LayerAdd {
            name: "template".to_string(),
            operation: op_of_style(CutStyle::Cut),
        })
        .unwrap();
        run(
            &mut e,
            DocumentCommand::ShapesMoveToLayer {
                ids: vec![3],
                layer: 1,
            },
        );
        run(
            &mut e,
            DocumentCommand::LayerSetTemplate {
                index: 1,
                template: true,
            },
        );
        let back = Document::load_json(&e.doc.save_json().unwrap()).unwrap();
        assert!(
            back.operations
                .iter()
                .any(|o| o.kind == OperationKind::Guide)
        );
        assert!(
            !back
                .operations
                .iter()
                .any(|o| o.is_output() && o.members == back.layers[1].members)
        );
        let thumb = back.render_thumbnail(64 * 1024);
        assert_eq!(thumb.matches("<path").count(), 2);
    }

    #[test]
    fn color_sync_merges_similar_colours() {
        let mut e = three();
        run(
            &mut e,
            DocumentCommand::LayerSetOperation {
                index: 0,
                operation: op_of_style(CutStyle::Cut),
            },
        );
        for (name, color) in [("b", "#ff0505"), ("c", "#0000ff"), ("d", "#fa0000")] {
            e.run(Command::LayerAdd {
                name: name.to_string(),
                operation: op_of_style(CutStyle::Cut),
            })
            .unwrap();
            let index = e.doc.layers.len() - 1;
            run(
                &mut e,
                DocumentCommand::LayerSetColor {
                    index,
                    color: Some(color.to_string()),
                },
            );
        }
        run(
            &mut e,
            DocumentCommand::LayerSetColor {
                index: 0,
                color: Some("#FF0000".to_string()),
            },
        );
        assert_eq!(e.doc.operations[0].color.as_deref(), Some("#ff0000"));
        run(
            &mut e,
            DocumentCommand::ShapesMoveToLayer {
                ids: vec![3],
                layer: 3,
            },
        );
        run(
            &mut e,
            DocumentCommand::LayerColorSync {
                tolerance: 20.0,
                merge: false,
            },
        );
        let colors: Vec<_> = e
            .doc
            .operations
            .iter()
            .map(|o| o.color.clone().unwrap())
            .collect();
        assert_eq!(colors, ["#ff0000", "#ff0000", "#0000ff", "#ff0000"]);
        let Effect::Selection { ids } = run(
            &mut e,
            DocumentCommand::SelectByColor {
                color: "#ff0000".to_string(),
                tolerance: 0.0,
            },
        ) else {
            panic!()
        };
        assert_eq!(ids, vec![1, 2, 3]);
        e.run(Command::Undo).unwrap();
        run(
            &mut e,
            DocumentCommand::LayerColorSync {
                tolerance: 20.0,
                merge: true,
            },
        );
        // Merge folds operations, not geometry layers; shape 3 moved to layer 3.
        assert_eq!(e.doc.layers.len(), 4);
        assert_eq!(e.doc.layers[0].members.len(), 2);
        assert_eq!(
            e.doc.operations.len(),
            2,
            "base+b+d merged into one #ff0000 cut, c stays blue"
        );
        assert!(
            e.run(Command::Document(DocumentCommand::LayerColorSync {
                tolerance: f64::NAN,
                merge: false
            }))
            .is_err()
        );
    }

    #[test]
    fn color_sync_keeps_a_fill_and_a_raster_engrave_apart() {
        let mut e = three();
        let engrave =
            |name: &str, strategy: Strategy, member: u64| DocumentCommand::OperationCreate {
                name: name.to_string(),
                kind: OperationKind::Engrave,
                settings: OperationSettings {
                    strategy: Some(strategy),
                    ..OperationSettings::default()
                },
                color: Some("#ff0000".to_string()),
                icon: None,
                members: vec![member],
            };
        run(&mut e, engrave("fill", Strategy::Fill, 1));
        run(&mut e, engrave("raster", Strategy::Raster, 2));
        let before = e.doc.operations.len();
        run(
            &mut e,
            DocumentCommand::LayerColorSync {
                tolerance: 0.0,
                merge: true,
            },
        );
        assert_eq!(
            e.doc.operations.len(),
            before,
            "a Fill pass and a Raster pass burn differently, so Color Sync keeps them apart"
        );
        let engrave = |strategy: Strategy| {
            e.doc
                .operations
                .iter()
                .filter(|op| {
                    op.kind == OperationKind::Engrave && op.effective_strategy() == strategy
                })
                .count()
        };
        assert_eq!(engrave(Strategy::Fill), 1);
        assert_eq!(engrave(Strategy::Raster), 1);
    }

    #[test]
    fn pages_add_set_remove_with_presets() {
        let mut e = three();
        let Effect::Document(DocumentEffect::PageAdded { index }) = run(
            &mut e,
            DocumentCommand::PageAdd(PageRequest {
                preset: Some(PagePreset::Mat12x24),
                orientation: Some(Orientation::Landscape),
                color: Some("#eeeeee".to_string()),
                ..PageRequest::default()
            }),
        ) else {
            panic!()
        };
        assert_eq!(index, 1);
        let page = &e.doc.pages[0];
        assert!((page.width_mm - 609.6).abs() < 1e-9 && (page.height_mm - 304.8).abs() < 1e-9);
        assert_eq!(
            page.x_mm, 110.0,
            "placed right of the 100 mm board with a gap"
        );
        assert_eq!(page.setup.mat.as_deref(), Some("12x24"));
        run(
            &mut e,
            DocumentCommand::PageSet {
                index: 0,
                request: PageRequest {
                    preset: Some(PagePreset::Letter),
                    media: Some("cardstock".to_string()),
                    ..PageRequest::default()
                },
            },
        );
        assert!((e.doc.board.width_mm - 215.9).abs() < 1e-9);
        assert_eq!(e.doc.board_setup.media.as_deref(), Some("cardstock"));
        run(
            &mut e,
            DocumentCommand::PageAdd(PageRequest {
                preset: Some(PagePreset::Custom),
                width_mm: Some(50.0),
                height_mm: Some(60.0),
                ..PageRequest::default()
            }),
        );
        let back = Document::load_json(&e.doc.save_json().unwrap()).unwrap();
        assert_eq!(back.pages, e.doc.pages);
        assert_eq!(back.board_setup, e.doc.board_setup);
        for bad in [
            DocumentCommand::PageRemove { index: 0 },
            DocumentCommand::PageRemove { index: 9 },
            DocumentCommand::PageAdd(PageRequest {
                preset: Some(PagePreset::Custom),
                ..PageRequest::default()
            }),
            DocumentCommand::PageAdd(PageRequest {
                width_mm: Some(-1.0),
                height_mm: Some(5.0),
                ..PageRequest::default()
            }),
            DocumentCommand::PageAdd(PageRequest {
                preset: Some(PagePreset::A4),
                color: Some("blue".to_string()),
                ..PageRequest::default()
            }),
        ] {
            assert!(e.run(Command::Document(bad)).is_err());
        }
        run(&mut e, DocumentCommand::PageRemove { index: 1 });
        assert_eq!(e.doc.pages.len(), 1);
        e.run(Command::Undo).unwrap();
        assert_eq!(e.doc.pages.len(), 2);
    }

    #[test]
    fn guides_and_grid() {
        let mut e = three();
        run(
            &mut e,
            DocumentCommand::GuideAdd {
                axis: GuideAxis::Vertical,
                position_mm: 33.0,
            },
        );
        run(
            &mut e,
            DocumentCommand::GuideAdd {
                axis: GuideAxis::Horizontal,
                position_mm: 5.0,
            },
        );
        run(
            &mut e,
            DocumentCommand::GuideMove {
                index: 0,
                position_mm: 34.0,
            },
        );
        run(
            &mut e,
            DocumentCommand::GuideSetLocked {
                index: 0,
                locked: true,
            },
        );
        assert!(
            e.run(Command::Document(DocumentCommand::GuideMove {
                index: 0,
                position_mm: 1.0
            }))
            .is_err()
        );
        assert_eq!(
            run(&mut e, DocumentCommand::GuideClear {}),
            Effect::Document(DocumentEffect::GuidesCleared { removed: 1 })
        );
        assert_eq!(e.doc.guides.len(), 1);
        assert_eq!(e.doc.guides[0].position_mm, 34.0);
        run(
            &mut e,
            DocumentCommand::GridSet {
                spacing_mm: 25.4,
                subdivisions: 4,
                visible: Some(true),
            },
        );
        assert!((e.doc.grid.step_mm() - 6.35).abs() < 1e-12);
        for bad in [
            DocumentCommand::GridSet {
                spacing_mm: 0.0,
                subdivisions: 4,
                visible: None,
            },
            DocumentCommand::GridSet {
                spacing_mm: 10.0,
                subdivisions: 1000,
                visible: None,
            },
            DocumentCommand::GuideAdd {
                axis: GuideAxis::Vertical,
                position_mm: f64::NAN,
            },
            DocumentCommand::SnapSet {
                grid: None,
                guides: None,
                objects: None,
                spacing: None,
                points: None,
                tolerance_mm: Some(-1.0),
            },
        ] {
            assert!(e.run(Command::Document(bad)).is_err());
        }
        assert!(e.doc.grid.visible);
        let back = Document::load_json(&e.doc.save_json().unwrap()).unwrap();
        assert_eq!(
            (back.guides, back.grid),
            (e.doc.guides.clone(), e.doc.grid.clone())
        );
    }

    #[test]
    fn guides_make_release_and_lock_all() {
        let mut e = three();
        // Square 2 spans x 20..30, y 0..10: four guides, the square goes away.
        assert_eq!(
            run(&mut e, DocumentCommand::GuideMake { ids: vec![2] }),
            Effect::ShapesRemoved { ids: vec![2] }
        );
        assert!(e.doc.get_shape(2).is_none());
        let at = |e: &Engine| {
            e.doc
                .guides
                .iter()
                .map(|g| (g.axis, g.position_mm))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            at(&e),
            vec![
                (GuideAxis::Vertical, 20.0),
                (GuideAxis::Vertical, 30.0),
                (GuideAxis::Horizontal, 0.0),
                (GuideAxis::Horizontal, 10.0),
            ]
        );
        // Square 1 shares the top and bottom: only its sides are new.
        run(&mut e, DocumentCommand::GuideMake { ids: vec![1] });
        assert_eq!(e.doc.guides.len(), 6);
        assert!(
            e.run(Command::Document(DocumentCommand::GuideMake {
                ids: vec![]
            }))
            .is_err()
        );
        assert!(
            e.run(Command::Document(DocumentCommand::GuideMake {
                ids: vec![99]
            }))
            .is_err()
        );

        run(&mut e, DocumentCommand::GuideLockAll { locked: true });
        assert!(e.doc.guides.iter().all(|g| g.locked));
        // Locked guides stay put on release.
        assert_eq!(
            run(&mut e, DocumentCommand::GuideRelease {}),
            Effect::ShapesAdded { ids: vec![] }
        );
        run(&mut e, DocumentCommand::GuideLockAll { locked: false });
        let Effect::ShapesAdded { ids } = run(&mut e, DocumentCommand::GuideRelease {}) else {
            panic!("release adds shapes");
        };
        // The released lines are cut, like any drawn line.
        let cut = e.doc.operations.iter().find(|op| op.members == ids);
        assert_eq!(cut.map(|op| op.kind), Some(OperationKind::Cut));
        assert_eq!(ids.len(), 6);
        assert!(e.doc.guides.is_empty());
        let first = e.doc.get_shape(ids[0]).unwrap().bounds().unwrap();
        assert_eq!(
            (first.x0, first.x1, first.y0, first.y1),
            (20.0, 20.0, 0.0, e.doc.board.height_mm)
        );
        // One undo step brings the guides back.
        e.run(Command::Undo).unwrap();
        assert_eq!(e.doc.guides.len(), 6);
    }

    #[test]
    fn snap_to_point_moves_both_axes_onto_an_anchor() {
        let mut doc = three().doc;
        doc.snap.objects = false;
        doc.snap.spacing = false;
        doc.snap.guides = false;
        // Off: nothing snaps.
        assert_eq!(snap_at(&doc, 19.2, 0.7, 0.0, 0.0, vec![]).dx, 0.0);
        doc.snap.points = true;
        let r = snap_at(&doc, 19.2, 0.7, 0.0, 0.0, vec![]);
        assert!((r.x - 20.0).abs() < 1e-12 && r.y.abs() < 1e-12, "{r:?}");
        assert_eq!(r.snapped_x.unwrap().kind, SnapKind::Point);
        assert_eq!(r.lines[0].from, [20.0, 0.0]);
        // A moving box snaps its nearest corner; excluded shapes are not targets.
        let r = snap_at(&doc, 31.0, 11.0, 5.0, 5.0, vec![]);
        assert!(
            (r.x - 30.0).abs() < 1e-12 && (r.y - 10.0).abs() < 1e-12,
            "{r:?}"
        );
        let r = snap_at(&doc, 31.0, 11.0, 5.0, 5.0, vec![2]);
        assert_eq!((r.dx, r.dy), (0.0, 0.0));
        // Only within the tolerance on both axes.
        assert_eq!(snap_at(&doc, 23.0, 0.5, 0.0, 0.0, vec![]).dx, 0.0);
    }

    #[test]
    fn smart_snaps_stay_on_the_media_when_asked() {
        // A 100 × 150 page with a 20 × 20 shape at its right edge, objects on, grid off.
        let mut doc = Document::default();
        doc.board.width_mm = 100.0;
        doc.board.height_mm = 150.0;
        doc.snap = stencilcraft_doc::SnapSettings {
            grid: false,
            objects: true,
            tolerance_mm: 3.0,
            ..stencilcraft_doc::SnapSettings::default()
        };
        let mut path = kurbo::BezPath::new();
        path.move_to((80.0, 10.0));
        path.line_to((100.0, 10.0));
        path.line_to((100.0, 30.0));
        path.close_path();
        doc.push_shape(0, path).unwrap();
        // Just off the page's right edge (x 101.5): the shape's edge at 100 is in reach.
        let query = |within_media| SnapQuery {
            x: 101.5,
            y: 20.0,
            within_media,
            ..SnapQuery::default()
        };
        let free = snap(&doc, &query(false)).unwrap();
        assert!(
            free.dx.abs() > 0.0,
            "objects snap off the page by default: {free:?}"
        );
        let held = snap(&doc, &query(true)).unwrap();
        assert_eq!(
            (held.dx, held.dy),
            (0.0, 0.0),
            "off the media nothing smart snaps"
        );
        // On the page the same option still snaps to the shape.
        let on = snap(
            &doc,
            &SnapQuery {
                x: 98.5,
                ..query(true)
            },
        )
        .unwrap();
        assert!(on.dx.abs() > 0.0, "on the media objects still snap: {on:?}");
    }

    fn snap_at(doc: &Document, x: f64, y: f64, w: f64, h: f64, exclude: Vec<u64>) -> SnapResult {
        snap(
            doc,
            &SnapQuery {
                x,
                y,
                width: w,
                height: h,
                exclude,
                tolerance_mm: None,
                within_media: false,
            },
        )
        .unwrap()
    }

    #[test]
    fn snapping_to_guides_grid_edges_and_centres() {
        let mut doc = three().doc;
        doc.snap.objects = false;
        doc.snap.spacing = false;
        // Nothing enabled near: unchanged.
        let r = snap_at(&doc, 61.3, 71.7, 0.0, 0.0, vec![]);
        assert_eq!((r.x, r.y, r.snapped_x.clone()), (61.3, 71.7, None));
        // Grid: 5 mm step.
        doc.snap.grid = true;
        doc.grid.spacing_mm = 10.0;
        doc.grid.subdivisions = 2;
        let r = snap_at(&doc, 61.3, 71.7, 0.0, 0.0, vec![]);
        assert!((r.x - 60.0).abs() < 1e-9 && (r.y - 70.0).abs() < 1e-9);
        assert_eq!(r.snapped_x.unwrap().kind, SnapKind::Grid);
        assert_eq!(r.lines.len(), 2);
        // A guide wins over the grid when it is nearer.
        doc.guides.push(Guide {
            axis: GuideAxis::Vertical,
            position_mm: 61.0,
            locked: false,
        });
        let r = snap_at(&doc, 61.3, 71.7, 0.0, 0.0, vec![]);
        assert!((r.x - 61.0).abs() < 1e-9);
        assert_eq!(r.snapped_x.unwrap().kind, SnapKind::Guide);
        // Object edges and centres: a box's centre lines up with square 2's centre (25).
        doc.snap.grid = false;
        doc.snap.objects = true;
        let r = snap_at(&doc, 19.0, 40.0, 10.0, 10.0, vec![]);
        assert!((r.dx - 1.0).abs() < 1e-9, "{r:?}");
        let target = r.snapped_x.unwrap();
        assert!(matches!(target.kind, SnapKind::Edge | SnapKind::Center));
        // Excluded shapes are not targets; out of tolerance means no snap.
        let r = snap_at(&doc, 85.0, 40.0, 0.0, 0.0, vec![]);
        assert!(r.snapped_x.is_none(), "{r:?}");
        let r = snap_at(&doc, 41.0, 40.0, 0.0, 0.0, vec![3]);
        assert!(r.snapped_x.is_none() || r.snapped_x.unwrap().kind == SnapKind::Page);
        // Bad input is an error, not a panic.
        assert!(
            snap(
                &doc,
                &SnapQuery {
                    x: f64::NAN,
                    ..SnapQuery::default()
                }
            )
            .is_err()
        );
    }

    #[test]
    fn smart_guides_offer_equal_spacing() {
        let mut doc = three().doc;
        doc.layers[0].members.truncate(2); // squares at 0..10 and 20..30: gap 10
        doc.snap.objects = false;
        // A 10 mm box dropped near x = 41 snaps to x = 40, repeating the 10 mm gap.
        let r = snap_at(&doc, 41.2, 0.0, 10.0, 10.0, vec![]);
        assert!((r.x - 40.0).abs() < 1e-9, "{r:?}");
        assert_eq!(r.snapped_x.unwrap().kind, SnapKind::Spacing);
        let marks: Vec<_> = r
            .lines
            .iter()
            .filter(|l| l.kind == SnapKind::Spacing)
            .collect();
        assert_eq!(marks.len(), 2);
        let len = |l: &SnapLine| (l.to[0] - l.from[0]).abs();
        assert!((len(marks[0]) - 10.0).abs() < 1e-9 && (len(marks[1]) - 10.0).abs() < 1e-9);
        // Before the pair too: right edge at -10.
        let r = snap_at(&doc, -21.0, 0.0, 10.0, 10.0, vec![]);
        assert!((r.x + 20.0).abs() < 1e-9, "{r:?}");
        // A box not level with the row gets no spacing snap.
        let r = snap_at(&doc, 41.2, 50.0, 10.0, 10.0, vec![]);
        assert!(r.snapped_x.is_none(), "{r:?}");
    }

    #[test]
    fn measure_and_dimensions() {
        let m = measure([0.0, 0.0], [3.0, -4.0]).unwrap();
        assert!((m.distance_mm - 5.0).abs() < 1e-12);
        assert!(
            (m.angle_degrees + 53.130_102_354_155_98).abs() < 1e-9,
            "{m:?}"
        );
        assert_eq!(
            measure([0.0, 0.0], [-1.0, 0.0]).unwrap().angle_degrees,
            180.0
        );
        assert!(measure([f64::NAN, 0.0], [0.0, 0.0]).is_err());
        let mut e = three();
        assert_eq!(
            run(&mut e, DocumentCommand::QueryDimensions { ids: vec![1, 3] }),
            Effect::Document(DocumentEffect::Dimensions {
                x: 0.0,
                y: 0.0,
                width: 50.0,
                height: 10.0
            })
        );
        assert!(!e.can_undo(), "queries add no history");
        assert!(
            e.run(Command::Document(DocumentCommand::QueryDimensions {
                ids: vec![9]
            }))
            .is_err()
        );
    }

    #[test]
    fn select_by_operation_layer_and_none() {
        let mut e = three();
        e.run(Command::ShapesSetStyle {
            ids: vec![2],
            style: CutStyle::Engrave,
        })
        .unwrap();
        let sel = |e: &mut Engine, c| match run(e, c) {
            Effect::Selection { ids } => ids,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            sel(
                &mut e,
                DocumentCommand::SelectByOperation {
                    style: CutStyle::Engrave
                }
            ),
            vec![2]
        );
        // Geometry layers no longer separate styles; all three shapes stay on
        // layer 0, and the Engrave operation selects shape 2 alone.
        assert_eq!(
            sel(&mut e, DocumentCommand::SelectByLayer { index: 0 }),
            vec![1, 2, 3]
        );
        assert_eq!(sel(&mut e, DocumentCommand::SelectAll {}).len(), 3);
        assert!(sel(&mut e, DocumentCommand::SelectNone {}).is_empty());
        assert!(
            e.run(Command::Document(DocumentCommand::SelectByColor {
                color: "red".to_string(),
                tolerance: 0.0
            }))
            .is_err()
        );
    }

    #[test]
    fn native_paste_in_another_document_keeps_text_but_ignores_the_source_layer() {
        let mut source = three();
        source.doc.get_shape_mut(1).unwrap().text = Some(
            serde_json::from_value(serde_json::json!({
                "text": "Editable", "font": {"family": "Sans"}, "size": 12.0,
                "x": 0.0, "y": 10.0
            }))
            .unwrap(),
        );
        let mut destination = three();
        destination.doc.layers[0].visible = false;
        destination
            .doc
            .layers
            .push(stencilcraft_doc::Layer::new("Artwork"));
        destination.use_clipboard(source.clipboard_snapshot(&[1]).unwrap());
        let Effect::ShapesAdded { ids } = run(
            &mut destination,
            DocumentCommand::ClipboardPaste {
                mode: PasteMode::InPlace,
                offset_mm: 0.0,
            },
        ) else {
            panic!("missing pasted text")
        };
        assert_eq!(destination.doc.layer_of_shape(ids[0]), Some(1));
        let pasted = destination.doc.get_shape(ids[0]).unwrap();
        assert_eq!(pasted.text.as_ref().unwrap().text, "Editable");
    }

    #[test]
    fn paste_skips_hidden_top_layers_and_refuses_an_invisible_destination() {
        let mut destination = three();
        let mut hidden = stencilcraft_doc::Layer::new("Hidden");
        hidden.visible = false;
        destination.doc.layers.push(hidden);
        destination.use_clipboard(three().clipboard_snapshot(&[1]).unwrap());
        let paste = DocumentCommand::ClipboardPaste {
            mode: PasteMode::InPlace,
            offset_mm: 0.0,
        };
        run(&mut destination, paste.clone());
        assert_eq!(order(&destination), vec![1, 2, 3, 4]);
        destination.doc.layers[0].locked = true;
        let before = destination.doc.clone();
        assert!(destination.run(Command::Document(paste)).is_err());
        assert_eq!(destination.doc, before);
    }

    #[test]
    fn replacement_and_history_keep_clipboard_anchors_with_their_document() {
        let mut e = three();
        run(&mut e, DocumentCommand::ClipboardCopy { ids: vec![1] });
        let original = e.instance_id();
        e.run(Command::DocumentNew {
            width_mm: 100.0,
            height_mm: 100.0,
        })
        .unwrap();
        let replacement = e.instance_id();
        assert_ne!(original, replacement);
        assert!(e.undo());
        assert_eq!(e.instance_id(), original);
        assert!(e.redo());
        assert_eq!(e.instance_id(), replacement);
        e.run(Command::ShapeAddRect {
            x: 1.0,
            y: 1.0,
            width: 5.0,
            height: 5.0,
        })
        .unwrap();
        let paste = DocumentCommand::ClipboardPaste {
            mode: PasteMode::InBack,
            offset_mm: 0.0,
        };
        run(&mut e, paste.clone());
        assert_eq!(order(&e), vec![1, 2], "new shape 1 is unrelated");
        assert!(e.undo());
        assert!(e.undo());
        assert!(e.undo());
        run(&mut e, paste);
        assert_eq!(order(&e), vec![4, 1, 2, 3], "original anchor restored");
    }

    #[test]
    fn reused_ids_do_not_redirect_a_paste_after_undo() {
        for other_layer in [false, true] {
            let mut e = three();
            e.run(Command::ShapeAddRect {
                x: 1.,
                y: 1.,
                width: 3.,
                height: 4.,
            })
            .unwrap();
            let clip = e.clipboard_snapshot(&[4]).unwrap();
            assert!(e.undo());
            if other_layer {
                e.doc.layers.push(stencilcraft_doc::Layer::new("Other"));
            }
            let replacement = e
                .doc
                .push_shape(usize::from(other_layer), rect(60., 0., 5., 5.))
                .unwrap();
            assert_eq!(replacement.id, 4);
            e.use_clipboard(clip);
            run(
                &mut e,
                DocumentCommand::ClipboardPaste {
                    mode: PasteMode::InBack,
                    offset_mm: 0.,
                },
            );
            assert_eq!(e.doc.layer_of_shape(5), Some(0));
            assert_eq!(order(&e).last(), Some(&5));
        }
    }

    #[test]
    fn only_the_source_document_stacks_a_native_paste_against_the_original() {
        for (mode, expected) in [
            (PasteMode::InFront, vec![1, 4, 2, 3]),
            (PasteMode::InBack, vec![4, 1, 2, 3]),
        ] {
            let mut source = three();
            let mut other = three();
            let clip = source.clipboard_snapshot(&[1]).unwrap();
            let paste = DocumentCommand::ClipboardPaste {
                mode,
                offset_mm: 0.0,
            };
            other.use_clipboard(clip.clone());
            run(&mut other, paste.clone());
            assert_eq!(order(&other), vec![1, 2, 3, 4]);
            source.use_clipboard(clip);
            run(&mut source, paste);
            assert_eq!(order(&source), expected);
        }
    }

    #[test]
    fn clipboard_copy_cut_paste_modes_keep_groups() {
        let mut e = three();
        run(
            &mut e,
            DocumentCommand::GroupCreate {
                ids: vec![1, 2],
                groups: vec![],
                name: "pair".to_string(),
            },
        );
        assert!(
            e.run(Command::Document(DocumentCommand::ClipboardPaste {
                mode: PasteMode::Offset,
                offset_mm: 5.0
            }))
            .is_err(),
            "empty clipboard"
        );
        let history = e.can_undo();
        run(&mut e, DocumentCommand::ClipboardCopy { ids: vec![1, 2] });
        assert_eq!(e.can_undo(), history);
        let Effect::ShapesAdded { ids } = run(
            &mut e,
            DocumentCommand::ClipboardPaste {
                mode: PasteMode::Offset,
                offset_mm: 5.0,
            },
        ) else {
            panic!()
        };
        assert_eq!(ids, vec![4, 5]);
        assert_eq!(bounds(&e, 4).x0, 5.0);
        assert_eq!(bounds(&e, 4).y0, 5.0);
        let chain = e.doc.group_chain(GroupChild::Shape(4));
        assert_eq!(chain.len(), 1, "the pasted pair is grouped");
        assert_eq!(e.doc.group_shapes(chain[0]), vec![4, 5]);
        // In front: directly above each original.
        run(
            &mut e,
            DocumentCommand::ClipboardPaste {
                mode: PasteMode::InFront,
                offset_mm: 5.0,
            },
        );
        assert_eq!(order(&e), vec![1, 6, 2, 7, 3, 4, 5]);
        assert_eq!(bounds(&e, 6), bounds(&e, 1));
        // In place: same position, top of the layer.
        run(
            &mut e,
            DocumentCommand::ClipboardPaste {
                mode: PasteMode::InPlace,
                offset_mm: 5.0,
            },
        );
        assert_eq!(*order(&e).last().unwrap(), 9);
        assert_eq!(bounds(&e, 9), bounds(&e, 2));
        // In back: directly behind each original.
        run(
            &mut e,
            DocumentCommand::ClipboardPaste {
                mode: PasteMode::InBack,
                offset_mm: 5.0,
            },
        );
        assert_eq!(order(&e), vec![10, 1, 6, 11, 2, 7, 3, 4, 5, 8, 9]);
        assert_eq!(bounds(&e, 11), bounds(&e, 2));
        // Cut removes and is undoable.
        run(&mut e, DocumentCommand::ClipboardCut { ids: vec![3] });
        assert!(e.doc.get_shape(3).is_none());
        e.run(Command::Undo).unwrap();
        assert!(e.doc.get_shape(3).is_some());
        assert!(
            e.run(Command::Document(DocumentCommand::ClipboardCopy {
                ids: vec![42]
            }))
            .is_err()
        );
    }

    #[test]
    fn transform_each_and_again() {
        let mut e = three();
        run(
            &mut e,
            DocumentCommand::TransformEach(TransformRequest {
                ids: vec![1, 2],
                dx_mm: 0.0,
                dy_mm: 0.0,
                scale_x: 2.0,
                scale_y: 2.0,
                degrees: 0.0,
                each: true,
                ..TransformRequest::default()
            }),
        );
        // Each square doubled about its own centre.
        let b = bounds(&e, 1);
        assert!((b.x0 + 5.0).abs() < 1e-9 && (b.width() - 20.0).abs() < 1e-9);
        let b = bounds(&e, 2);
        assert!((b.x0 - 15.0).abs() < 1e-9);
        run(
            &mut e,
            DocumentCommand::TransformEach(TransformRequest {
                ids: vec![3],
                dx_mm: 3.0,
                dy_mm: -1.0,
                scale_x: 1.0,
                scale_y: 1.0,
                degrees: 0.0,
                each: false,
                ..TransformRequest::default()
            }),
        );
        run(&mut e, DocumentCommand::TransformAgain { ids: vec![3] });
        let b = bounds(&e, 3);
        assert!(
            (b.x0 - 46.0).abs() < 1e-9 && (b.y0 + 2.0).abs() < 1e-9,
            "{b:?}"
        );
        e.run(Command::Undo).unwrap();
        assert!((bounds(&e, 3).x0 - 43.0).abs() < 1e-9);
        // Grouped shapes transform as one object.
        run(
            &mut e,
            DocumentCommand::GroupCreate {
                ids: vec![1, 2],
                groups: vec![],
                name: String::new(),
            },
        );
        let before = bounds(&e, 1).union(bounds(&e, 2));
        run(
            &mut e,
            DocumentCommand::TransformEach(TransformRequest {
                ids: vec![1, 2],
                dx_mm: 0.0,
                dy_mm: 0.0,
                scale_x: 1.0,
                scale_y: 1.0,
                degrees: 180.0,
                each: true,
                ..TransformRequest::default()
            }),
        );
        let after = bounds(&e, 1).union(bounds(&e, 2));
        assert!((after.x0 - before.x0).abs() < 1e-9 && (after.x1 - before.x1).abs() < 1e-9);
        assert!(
            bounds(&e, 1).x0 > bounds(&e, 2).x0,
            "rotated about the group centre"
        );
        let bad = TransformRequest {
            ids: vec![3],
            dx_mm: f64::INFINITY,
            dy_mm: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            degrees: 0.0,
            each: false,
            ..TransformRequest::default()
        };
        assert!(
            e.run(Command::Document(DocumentCommand::TransformEach(bad)))
                .is_err()
        );
        assert!(
            three()
                .run(Command::Document(DocumentCommand::TransformAgain {
                    ids: vec![1]
                }))
                .is_err()
        );
    }

    #[test]
    fn shear_slants_about_the_centre_and_repeats() {
        let mut e = three();
        let before = bounds(&e, 1);
        run(
            &mut e,
            DocumentCommand::ShapesShear {
                ids: vec![1],
                degrees: 45.0,
                axis: DistributionAxis::Horizontal,
            },
        );
        // A 45° horizontal shear widens the box by its height; the height and centre stay.
        let b = bounds(&e, 1);
        assert!((b.width() - before.width() - before.height()).abs() < 1e-9);
        assert!((b.height() - before.height()).abs() < 1e-9);
        assert!((b.center() - before.center()).hypot() < 1e-9);
        run(&mut e, DocumentCommand::TransformAgain { ids: vec![1] });
        assert!((bounds(&e, 1).width() - before.width() - 2.0 * before.height()).abs() < 1e-9);
        e.run(Command::Undo).unwrap();
        e.run(Command::Undo).unwrap();
        assert_eq!(bounds(&e, 1), before);
        run(
            &mut e,
            DocumentCommand::ShapesShear {
                ids: vec![2],
                degrees: -45.0,
                axis: DistributionAxis::Vertical,
            },
        );
        let b = bounds(&e, 2);
        assert!((b.height() - 2.0 * b.width()).abs() < 1e-9, "{b:?}");
        for degrees in [90.0, -120.0, f64::NAN] {
            let bad = DocumentCommand::ShapesShear {
                ids: vec![3],
                degrees,
                axis: DistributionAxis::Horizontal,
            };
            assert!(e.run(Command::Document(bad)).is_err());
        }
        let missing = DocumentCommand::ShapesShear {
            ids: vec![99],
            degrees: 10.0,
            axis: DistributionAxis::Horizontal,
        };
        assert!(e.run(Command::Document(missing)).is_err());
    }

    #[test]
    fn align_to_key_and_distribute_by_spacing() {
        let mut e = three();
        e.run(Command::ShapeMove {
            id: 2,
            dx_mm: 0.0,
            dy_mm: 7.0,
        })
        .unwrap();
        run(
            &mut e,
            DocumentCommand::ShapesAlignToKey {
                ids: vec![1, 2, 3],
                key: 2,
                alignment: Alignment::Top,
            },
        );
        for id in [1, 2, 3] {
            assert!((bounds(&e, id).y0 - 7.0).abs() < 1e-9);
        }
        run(
            &mut e,
            DocumentCommand::ShapesDistributeSpacing {
                ids: vec![3, 1, 2],
                axis: DistributionAxis::Horizontal,
                gap_mm: 2.5,
            },
        );
        let xs: Vec<f64> = [1, 2, 3].iter().map(|id| bounds(&e, *id).x0).collect();
        assert_eq!(xs, vec![0.0, 12.5, 25.0]);
        assert!(
            e.run(Command::Document(DocumentCommand::ShapesAlignToKey {
                ids: vec![1, 3],
                key: 2,
                alignment: Alignment::Left
            }))
            .is_err()
        );
        assert!(
            e.run(Command::Document(
                DocumentCommand::ShapesDistributeSpacing {
                    ids: vec![1],
                    axis: DistributionAxis::Vertical,
                    gap_mm: 1.0
                }
            ))
            .is_err()
        );
    }

    #[test]
    fn new_from_template_replaces_the_document_undoably() {
        let mut e = three();
        e.run(Command::KerfSet { width_mm: 0.2 }).unwrap();
        let command: Command = serde_json::from_value(serde_json::json!({
            "command": "document.new-from-template",
            "params": {"template": "card", "params": {"fold": "horizontal"}}
        }))
        .unwrap();
        let original = e.instance_id();
        assert_eq!(e.run(command).unwrap(), Effect::DocumentReset);
        assert_ne!(e.instance_id(), original);
        assert_eq!(e.doc.shape_count(), 2);
        assert_eq!(e.doc.kerf.width_mm, 0.2);
        assert_eq!(e.doc.groups.len(), 1);
        // The new shapes are editable through the VectorCraft path.
        e.run(Command::ShapeMove {
            id: 1,
            dx_mm: 1.0,
            dy_mm: 0.0,
        })
        .unwrap();
        e.run(Command::Undo).unwrap();
        e.run(Command::Undo).unwrap();
        assert_eq!(order(&e), vec![1, 2, 3]);
        assert_eq!(e.instance_id(), original);
        assert!(
            e.run(Command::Document(
                DocumentCommand::DocumentNewFromTemplate {
                    template: ProjectTemplate::GiftTag,
                    params: TemplateParams {
                        hole_mm: Some(-1.0),
                        ..TemplateParams::default()
                    },
                }
            ))
            .is_err()
        );
    }

    #[test]
    fn metadata_and_thumbnail_round_trip_with_caps() {
        let mut e = three();
        run(
            &mut e,
            DocumentCommand::LayerSetOperation {
                index: 0,
                operation: op_of_style(CutStyle::Cut),
            },
        );
        run(
            &mut e,
            DocumentCommand::DocumentSetMeta {
                title: Some("Birthday card".to_string()),
                notes: Some("12x12 cardstock".to_string()),
            },
        );
        run(&mut e, DocumentCommand::DocumentUpdateThumbnail {});
        let thumb = e.doc.meta.thumbnail_svg.clone().unwrap();
        assert_eq!(thumb.matches("<path").count(), 3);
        let back = Document::load_json(&e.doc.save_json().unwrap()).unwrap();
        assert_eq!(back.meta, e.doc.meta);
        assert!(
            e.run(Command::Document(DocumentCommand::DocumentSetMeta {
                title: Some("x".repeat(5000)),
                notes: None
            }))
            .is_err()
        );
        assert_eq!(e.doc.meta.title, "Birthday card");
        e.run(Command::Undo).unwrap();
        e.run(Command::Undo).unwrap();
        assert!(e.doc.meta.is_empty());
    }

    #[test]
    fn layer_add_is_operationless() {
        let mut e = three();
        e.run(Command::LayerAdd {
            name: "notes".to_string(),
            operation: None,
        })
        .unwrap();
        let layer = &e.doc.layers[1];
        assert_eq!(layer.name, "notes");
        assert!(
            e.doc.operations.is_empty(),
            "a plain layer add creates no operation"
        );
    }

    #[test]
    fn document_new_has_no_cut() {
        let mut e = three();
        e.run(Command::DocumentNew {
            width_mm: 100.0,
            height_mm: 50.0,
        })
        .unwrap();
        assert_eq!(e.doc.layers.len(), 1);
        assert_eq!(e.doc.layers[0].name, "base");
        assert!(e.doc.operations.is_empty());
        assert_eq!(e.doc.shape_count(), 0);
    }

    #[test]
    fn assign_preserves_geometry() {
        let mut e = three();
        let before: Vec<(u64, kurbo::BezPath, Option<kurbo::Rect>)> = e
            .doc
            .shapes()
            .map(|s| (s.id, s.path.clone(), s.bounds()))
            .collect();
        run(
            &mut e,
            DocumentCommand::LayerAddMembers {
                layer: 0,
                ids: vec![1, 2],
            },
        );
        let after: Vec<(u64, kurbo::BezPath, Option<kurbo::Rect>)> = e
            .doc
            .shapes()
            .map(|s| (s.id, s.path.clone(), s.bounds()))
            .collect();
        assert_eq!(before, after, "membership must not move geometry");
    }

    #[test]
    fn assign_is_additive_and_idempotent() {
        let mut e = three();
        e.run(Command::LayerAdd {
            name: "cut".to_string(),
            operation: op_of_style(CutStyle::Cut),
        })
        .unwrap();
        let cut = e.doc.layers.len() - 1;
        run(
            &mut e,
            DocumentCommand::LayerAddMembers {
                layer: cut,
                ids: vec![1, 2],
            },
        );
        run(
            &mut e,
            DocumentCommand::LayerAddMembers {
                layer: cut,
                ids: vec![2, 3],
            },
        );
        assert_eq!(e.doc.layers[cut].members, vec![1, 2, 3]);
        // Shape 2 is still a member of the base layer too: additive, never exclusive.
        assert!(e.doc.layers[0].members.contains(&2));
        assert_eq!(e.doc.shape_count(), 3, "membership never duplicates shapes");
    }

    #[test]
    fn remove_is_noop_when_absent() {
        let mut e = three();
        run(
            &mut e,
            DocumentCommand::LayerRemoveMembers {
                layer: 0,
                ids: vec![2],
            },
        );
        assert_eq!(e.doc.layers[0].members, vec![1, 3]);
        run(
            &mut e,
            DocumentCommand::LayerRemoveMembers {
                layer: 0,
                ids: vec![2],
            },
        );
        assert_eq!(e.doc.layers[0].members, vec![1, 3]);
        assert_eq!(e.doc.shape_count(), 3, "removal never deletes geometry");
    }

    #[test]
    fn assign_rejects_locked_layer() {
        let mut e = three();
        run(
            &mut e,
            DocumentCommand::LayerSetLocked {
                index: 0,
                locked: true,
            },
        );
        assert!(
            e.run(Command::Document(DocumentCommand::LayerAddMembers {
                layer: 0,
                ids: vec![1],
            }))
            .is_err()
        );
        assert!(
            e.run(Command::Document(DocumentCommand::LayerRemoveMembers {
                layer: 0,
                ids: vec![1],
            }))
            .is_err()
        );
        assert!(
            e.run(Command::Document(DocumentCommand::LayerSetOperation {
                index: 0,
                operation: op_of_style(CutStyle::Cut),
            }))
            .is_err()
        );
    }

    #[test]
    fn set_operation_validates_and_clears() {
        let mut e = three();
        run(
            &mut e,
            DocumentCommand::LayerSetOperation {
                index: 0,
                operation: Some(OperationKind::Cut),
            },
        );
        assert_eq!(e.doc.operations.len(), 1);
        assert_eq!(e.doc.operations[0].kind, OperationKind::Cut);
        assert_eq!(e.doc.operations[0].members, e.doc.layers[0].members);
        run(
            &mut e,
            DocumentCommand::LayerSetOperation {
                index: 0,
                operation: None,
            },
        );
        assert!(e.doc.operations.is_empty());
        // An invalid operation (non-finite power) is rejected.
        assert!(
            e.run(Command::Document(DocumentCommand::OperationCreate {
                name: "bad".to_string(),
                kind: OperationKind::Cut,
                settings: OperationSettings {
                    power: f64::NAN,
                    ..OperationSettings::default()
                },
                color: None,
                icon: None,
                members: vec![],
            }))
            .is_err()
        );
    }

    #[test]
    fn reorder_changes_pass_order() {
        let mut e = three();
        run(
            &mut e,
            DocumentCommand::OperationCreate {
                name: "cut".to_string(),
                kind: OperationKind::Cut,
                settings: OperationSettings::default(),
                color: None,
                icon: None,
                members: vec![1],
            },
        );
        run(
            &mut e,
            DocumentCommand::OperationCreate {
                name: "engrave".to_string(),
                kind: OperationKind::Engrave,
                settings: OperationSettings::default(),
                color: None,
                icon: None,
                members: vec![2],
            },
        );
        let before: Vec<&str> = e
            .doc
            .production_sequence()
            .map(|(o, _)| o.name.as_str())
            .collect();
        assert_eq!(before, ["cut", "engrave"]);
        run(&mut e, DocumentCommand::OperationMove { from: 1, to: 0 });
        let after: Vec<&str> = e
            .doc
            .production_sequence()
            .map(|(o, _)| o.name.as_str())
            .collect();
        assert_eq!(
            after,
            ["engrave", "cut"],
            "Pass N is derived from operations order"
        );
    }

    #[test]
    fn rename_trims_and_rejects_blank_names() {
        let mut e = three();
        run(
            &mut e,
            DocumentCommand::OperationCreate {
                name: "cut".to_string(),
                kind: OperationKind::Cut,
                settings: OperationSettings::default(),
                color: None,
                icon: None,
                members: vec![1],
            },
        );
        let id = e.doc.operations[0].id;
        run(
            &mut e,
            DocumentCommand::OperationRename {
                id,
                name: "  Engrave line  ".to_string(),
            },
        );
        assert_eq!(e.doc.operations[0].name, "Engrave line");
        assert!(
            e.run(Command::Document(DocumentCommand::OperationRename {
                id,
                name: "   ".to_string(),
            }))
            .is_err(),
            "blank names are rejected"
        );
        assert!(e.undo());
        assert_eq!(e.doc.operations[0].name, "cut");
    }

    #[test]
    fn move_members_moves_or_copies_between_operations() {
        let mut e = three();
        run(
            &mut e,
            DocumentCommand::OperationCreate {
                name: "one".to_string(),
                kind: OperationKind::Cut,
                settings: OperationSettings::default(),
                color: None,
                icon: None,
                members: vec![1, 2],
            },
        );
        run(
            &mut e,
            DocumentCommand::OperationCreate {
                name: "two".to_string(),
                kind: OperationKind::Engrave,
                settings: OperationSettings::default(),
                color: None,
                icon: None,
                members: vec![3],
            },
        );
        let one = e.doc.operations[0].id;
        let two = e.doc.operations[1].id;
        run(
            &mut e,
            DocumentCommand::OperationMoveMembers {
                from: one,
                to: two,
                ids: vec![2],
                copy: false,
            },
        );
        assert_eq!(e.doc.operations[0].members, [1]);
        assert_eq!(e.doc.operations[1].members, [3, 2]);
        run(
            &mut e,
            DocumentCommand::OperationMoveMembers {
                from: one,
                to: two,
                ids: vec![1],
                copy: true,
            },
        );
        assert_eq!(e.doc.operations[0].members, [1]);
        assert_eq!(e.doc.operations[1].members, [3, 2, 1]);
        assert!(
            e.run(Command::Document(DocumentCommand::OperationMoveMembers {
                from: one,
                to: one,
                ids: vec![1],
                copy: false,
            }))
            .is_err()
        );
        e.run(Command::Undo).unwrap();
        assert_eq!(e.doc.operations[1].members, [3, 2]);
    }

    #[test]
    fn operation_move_members_many_from_two_sources_is_one_undo() {
        let mut e = three();
        for (name, members) in [("one", vec![1]), ("two", vec![2]), ("target", vec![3])] {
            run(
                &mut e,
                DocumentCommand::OperationCreate {
                    name: name.to_string(),
                    kind: OperationKind::Cut,
                    settings: OperationSettings::default(),
                    color: None,
                    icon: None,
                    members,
                },
            );
        }
        let one = e.doc.operations[0].id;
        let two = e.doc.operations[1].id;
        let target = e.doc.operations[2].id;
        let Effect::ShapesStyled { ids } = run(
            &mut e,
            DocumentCommand::OperationMoveMembersMany {
                to: target,
                moves: vec![(one, vec![1]), (two, vec![2])],
                copy: false,
            },
        ) else {
            panic!("no shapes styled");
        };
        assert_eq!(ids, vec![1, 2]);
        assert_eq!(e.doc.operations[0].members, Vec::<u64>::new());
        assert_eq!(e.doc.operations[1].members, Vec::<u64>::new());
        assert_eq!(e.doc.operations[2].members, [3, 1, 2]);
        // One undo restores both sources and the target.
        e.run(Command::Undo).unwrap();
        assert_eq!(e.doc.operations[0].members, [1]);
        assert_eq!(e.doc.operations[1].members, [2]);
        assert_eq!(e.doc.operations[2].members, [3]);
    }

    #[test]
    fn operation_commands_cover_the_full_lifecycle_and_undo() {
        let mut e = three();
        run(
            &mut e,
            DocumentCommand::OperationCreate {
                name: "cut".to_string(),
                kind: OperationKind::Cut,
                settings: OperationSettings {
                    power: 80.0,
                    ..OperationSettings::default()
                },
                color: Some("#ff0000".to_string()),
                icon: Some("star".to_string()),
                members: vec![1],
            },
        );
        let id = e.doc.operations[0].id;
        assert_eq!(e.doc.operations[0].kind, OperationKind::Cut);
        run(
            &mut e,
            DocumentCommand::OperationAddMembers {
                id,
                ids: vec![2, 3],
            },
        );
        assert_eq!(
            e.doc.operations[0].members,
            vec![1, 2, 3],
            "additive and idempotent (N:M)"
        );
        run(
            &mut e,
            DocumentCommand::OperationRemoveMembers { id, ids: vec![2] },
        );
        assert_eq!(e.doc.operations[0].members, vec![1, 3]);
        run(
            &mut e,
            DocumentCommand::OperationSetKind {
                id,
                kind: OperationKind::Engrave,
            },
        );
        assert_eq!(e.doc.operations[0].kind, OperationKind::Engrave);
        run(
            &mut e,
            DocumentCommand::OperationSetSettings {
                id,
                settings: OperationSettings {
                    power: 10.0,
                    ..OperationSettings::default()
                },
                drop_incompatible_members: false,
            },
        );
        assert_eq!(e.doc.operations[0].settings.power, 10.0);
        run(
            &mut e,
            DocumentCommand::OperationSetColor {
                id,
                color: Some("#00ff00".to_string()),
            },
        );
        assert_eq!(e.doc.operations[0].color.as_deref(), Some("#00ff00"));
        run(
            &mut e,
            DocumentCommand::OperationSetVisible { id, visible: false },
        );
        assert!(!e.doc.operations[0].visible);
        run(
            &mut e,
            DocumentCommand::OperationSetLocked { id, locked: true },
        );
        assert!(e.doc.operations[0].locked);
        assert!(
            e.doc.shape_locked(1),
            "a locked operation locks its members"
        );
        // Undo restores the previous snapshot step by step.
        e.run(Command::Undo).unwrap();
        assert!(!e.doc.operations[0].locked);
        // Delete removes memberships but never geometry.
        run(&mut e, DocumentCommand::OperationDelete { id });
        assert!(e.doc.operations.is_empty());
        assert_eq!(
            e.doc.shape_count(),
            3,
            "geometry survives operation deletion"
        );
        assert_eq!(e.doc.unassigned_shapes().count(), 3);
        assert!(
            e.run(Command::Document(DocumentCommand::OperationDelete { id }))
                .is_err()
        );
    }

    #[test]
    fn layer_properties_roundtrip() {
        let mut e = three();
        run(
            &mut e,
            DocumentCommand::LayerAddMembers {
                layer: 0,
                ids: vec![1, 3],
            },
        );
        run(
            &mut e,
            DocumentCommand::LayerSetOperation {
                index: 0,
                operation: Some(OperationKind::Engrave),
            },
        );
        let json = serde_json::to_value(Command::Document(DocumentCommand::LayerAddMembers {
            layer: 0,
            ids: vec![2],
        }))
        .unwrap();
        assert_eq!(json["command"], "layer.add-members");
        let back: Command = serde_json::from_value(json).unwrap();
        assert!(matches!(
            back,
            Command::Document(DocumentCommand::LayerAddMembers { .. })
        ));
        let json = serde_json::to_value(Command::Document(DocumentCommand::LayerRemoveMembers {
            layer: 0,
            ids: vec![3],
        }))
        .unwrap();
        assert_eq!(json["command"], "layer.remove-members");
        let json = serde_json::to_value(Command::Document(DocumentCommand::LayerSetOperation {
            index: 0,
            operation: None,
        }))
        .unwrap();
        assert_eq!(json["command"], "layer.set-operation");
        // The document itself round-trips through its own serde form.
        let saved = e.doc.save_json().unwrap();
        let loaded = Document::load_json(&saved).unwrap();
        assert_eq!(loaded, e.doc);
    }

    fn raster_settings() -> OperationSettings {
        OperationSettings {
            strategy: Some(Strategy::Raster),
            raster: Some(stencilcraft_doc::RasterSettings::default()),
            ..OperationSettings::default()
        }
    }

    fn raster_op(members: Vec<u64>) -> Operation {
        Operation {
            id: 10,
            name: "raster".to_string(),
            kind: OperationKind::Engrave,
            settings: raster_settings(),
            color: None,
            visible: true,
            locked: false,
            members,
            icon: None,
        }
    }

    fn image(engine: &mut Engine) -> u64 {
        engine
            .doc
            .push_image(stencilcraft_doc::RasterImage {
                id: 0,
                name: "img".to_string(),
                x_mm: 0.0,
                y_mm: 0.0,
                width_mm: 1.0,
                height_mm: 1.0,
                rotation_deg: 0.0,
                width_px: 1,
                height_px: 1,
                png_base64: String::new().into(),
                original_png_base64: None,
            })
            .unwrap()
    }

    #[test]
    fn switching_the_strategy_keeps_every_member() {
        let mut e = three();
        e.doc.operations.push(Operation {
            id: 10,
            name: "engrave".to_string(),
            kind: OperationKind::Engrave,
            settings: OperationSettings::default(),
            color: None,
            visible: true,
            locked: false,
            members: vec![1, 2],
            icon: None,
        });
        run(
            &mut e,
            DocumentCommand::OperationSetSettings {
                id: 10,
                settings: raster_settings(),
                drop_incompatible_members: false,
            },
        );
        assert_eq!(
            e.doc.operations[0].members,
            vec![1, 2],
            "shapes stay in the operation that turns Raster"
        );
        assert_eq!(
            e.doc.operations[0].settings.strategy,
            Some(Strategy::Raster)
        );
        run(
            &mut e,
            DocumentCommand::OperationSetSettings {
                id: 10,
                settings: OperationSettings::default(),
                drop_incompatible_members: false,
            },
        );
        assert_eq!(
            e.doc.operations[0].members,
            vec![1, 2],
            "and come back with it"
        );
    }

    #[test]
    fn any_operation_holds_shapes_and_images_alike() {
        let mut e = three();
        let image = image(&mut e);
        e.doc.operations.push(raster_op(Vec::new()));
        run(
            &mut e,
            DocumentCommand::OperationAddMembers {
                id: 10,
                ids: vec![image, 1],
            },
        );
        assert_eq!(
            e.doc.operations[0].members,
            vec![image, 1],
            "a Raster operation takes an image and a shape"
        );
        e.doc.validate().expect("mixed membership is valid");
        e.run(Command::ImageRemove { id: image }).unwrap();
        assert_eq!(
            e.doc.operations[0].members,
            vec![1],
            "removing the image leaves the shape"
        );
        e.doc.validate().expect("the document stays valid");
    }

    #[test]
    fn a_pasted_image_joins_the_operation_of_the_original() {
        let mut e = three();
        let image = image(&mut e);
        e.doc.operations.push(raster_op(vec![image, 1]));
        let clip = e.clipboard_snapshot_objects(&[1], &[image]).unwrap();
        e.use_clipboard(clip);
        run(
            &mut e,
            DocumentCommand::ClipboardPaste {
                mode: PasteMode::InPlace,
                offset_mm: 0.0,
            },
        );
        assert_eq!(e.doc.images.len(), 2);
        let members = &e.doc.operations[0].members;
        assert_eq!(members.len(), 4);
        assert!(members.contains(&e.doc.images[1].id));
        e.doc.validate().expect("the document stays valid");
    }

    #[test]
    fn changing_the_kind_moves_the_operation_to_its_new_default_strategy() {
        let mut e = three();
        e.doc.operations.push(raster_op(vec![1]));
        run(
            &mut e,
            DocumentCommand::OperationSetKind {
                id: 10,
                kind: OperationKind::Cut,
            },
        );
        assert_eq!(e.doc.operations[0].kind, OperationKind::Cut);
        assert_eq!(
            e.doc.operations[0].members,
            vec![1],
            "the member stays through the kind change"
        );
        assert_eq!(
            e.doc.operations[0].effective_strategy(),
            Strategy::Line,
            "the new kind runs its own strategy"
        );
    }
}
