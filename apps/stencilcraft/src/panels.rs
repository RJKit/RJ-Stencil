//! Silhouette Studio's right-hand panels where the engine has the commands: Transform, Replicate,
//! Offset, Modify and Point Editing (`docs/reference-apps.md`), plus the menu actions behind them.
//! Every button runs one engine command, so each is one undo step.

use craft_behavior::{Anchor9, IconId};
use craft_draw::ui::pen::PathSelection;
use craft_theme::TypeRole;
use craft_theme::{ControlSize, Variant};
use craft_ui::bars::AlignAction;
use craft_ui::buttons::{Button, IconButton};
use craft_ui::choice::{Checkbox, Segmented};
use craft_ui::contract::{Bind, Entry, Props as _, Show as _, ShowContainer as _};
use craft_ui::display::{Divider, Shade, Text};
use craft_ui::layout_components::Row;
use craft_ui::sections::{Panel, Section};
use craft_ui::text::NumberField;
use eframe::egui;
use stencilcraft_engine::document::{DocumentCommand, TransformRequest};
use stencilcraft_engine::{
    BooleanOperation, Command, DistributionAxis, Effect, NodeAxis, NodeRef, NodeType, SegmentType,
    Side,
};
use stencilcraft_geom::BezPath;
use stencilcraft_kerf::JoinStyle;

use crate::{AlignCommand, StencilApp, align_command};

/// A read-only data colour, without a focusable colour picker.
pub(crate) fn colour_sample(ui: &mut egui::Ui, colour: egui::Color32) {
    let face = craft_ui::choice::SwatchFace::new(craft_theme::Srgba::from(colour));
    craft_ui::display::Picture::painter(
        stencilcraft_raster::hex([colour.r(), colour.g(), colour.b()]),
        craft_ui::list::ThumbAspect::SQUARE,
        move |cx, rect| face.paint(cx, rect),
    )
    .show(ui);
}

/// A side as the user sees it on the canvas. The canvas draws document y downwards while the
/// engine's sides are y-up (`above` = larger y), so screen Above is the engine's `below`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ScreenSide {
    Left,
    Right,
    Above,
    Below,
}

impl ScreenSide {
    pub const ALL: [ScreenSide; 4] = [Self::Left, Self::Right, Self::Above, Self::Below];

    pub fn engine(self) -> Side {
        match self {
            Self::Left => Side::Left,
            Self::Right => Side::Right,
            Self::Above => Side::Below,
            Self::Below => Side::Above,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Left => "Left",
            Self::Right => "Right",
            Self::Above => "Above",
            Self::Below => "Below",
        }
    }

    fn icon(self) -> IconId {
        match self {
            Self::Left => IconId::new("chevron_left"),
            Self::Right => IconId::new("chevron_right"),
            Self::Above => IconId::new("chevron_up"),
            Self::Below => IconId::new("chevron_down"),
        }
    }
}

/// An editing action the menus, shortcuts and panels share.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditAction {
    Duplicate(ScreenSide),
    Mirror(ScreenSide),
    /// A row (horizontal) or column (vertical) of the Replicate panel's copy count.
    Array(DistributionAxis),
    FillPage,
    /// A radial array of the Replicate panel's count.
    RotateCopies,
    /// Silhouette's Row/Column of Three/Four: `n` in all along `axis`.
    ArrayOf(DistributionAxis, u32),
    /// Silhouette's Rotate One/Two/Three/Five Copies: `n` copies over half a turn.
    RotatePreset(u32),
    Lock,
    LockAbove,
    LockOtherLayers,
    UnlockAll,
    Hide,
    HideAbove,
    HideOtherLayers,
    HideUnselected,
    ShowAll,
    ToPath,
    MakeCompound,
    ReleaseCompound,
    /// Object › Modify › Detach Lines: the line becomes its own filled shape.
    DetachLines,
    /// With the Point Editing panel's tolerance.
    Simplify,
    /// Reverse the contour direction of selected paths.
    ReversePath,
    /// Insert a midpoint anchor on every segment of selected paths.
    AddAnchorPoints,
    /// Join the first two selected shapes' open ends.
    Join,
    /// Average the endpoints of two open paths (or both ends of one open path) and join them.
    AverageAndJoin,
    /// Remove stray points and empty contours.
    CleanUp,
    /// Average the selected nodes.
    Average(NodeAxis),
    MergeNodes,
    DeleteNodes,
    /// Break the path at the first selected node.
    Break,
    Close,
    NodeType(NodeType),
    Segment(SegmentType),
    /// With the Modify panel's stroke width.
    OutlineStroke,
    SelectSameFill,
    SelectSameStroke,
    SelectInverse,
    /// Open the Offset panel, set to an external or internal offset.
    Offset {
        internal: bool,
    },
    TogglePointEdit,
}

/// The Offset panel's settings, kept while the panel is closed.
#[derive(Clone, Debug, PartialEq)]
pub struct OffsetDraft {
    pub distance_mm: f64,
    pub internal: bool,
    pub join: JoinStyle,
    pub limit: f64,
    /// Unite overlapping offsets into one outline.
    pub weld: bool,
    /// The preview shows (a control was touched and neither Apply nor Cancel came since).
    pub armed: bool,
}

impl Default for OffsetDraft {
    fn default() -> Self {
        Self {
            distance_mm: 2.0,
            internal: false,
            join: JoinStyle::Round,
            limit: stencilcraft_kerf::DEFAULT_MITER_LIMIT,
            weld: false,
            armed: false,
        }
    }
}

impl OffsetDraft {
    /// The `shapes.offset` command for `ids`.
    pub fn command(&self, ids: Vec<u64>) -> Command {
        let distance = self.distance_mm.abs();
        Command::ShapesOffset {
            ids,
            distance_mm: if self.internal { -distance } else { distance },
            join: self.join,
            miter_limit: self.limit,
            weld: self.weld,
        }
    }
}

/// Preview outlines and what they were made from, so they are not rebuilt every frame.
#[derive(Clone, Debug, PartialEq)]
pub struct OffsetPreview {
    pub source: Vec<BezPath>,
    pub draft: OffsetDraft,
    pub result: Result<Vec<BezPath>, String>,
}

/// State of the Silhouette-style panels.
#[derive(Clone, Debug, PartialEq)]
pub struct PanelState {
    pub gap_mm: f64,
    pub copies: f64,
    pub rotate_count: f64,
    pub offset: OffsetDraft,
    pub offset_preview: Option<OffsetPreview>,
    /// The canvas paints the preview only in a frame the Offset panel was drawn in.
    pub offset_preview_shown: bool,
    pub simplify_mm: f64,
    pub stroke_mm: f64,
    pub move_mm: [f64; 2],
    pub rotate_deg: f64,
    pub scale_pct: [f64; 2],
    pub scale_linked: bool,
    pub shear_deg: f64,
    /// Transform each object about its own centre (Transform Each).
    pub each: bool,
    /// Distribute Spacing by Value's gap.
    pub spacing_mm: f64,
    /// The options bar's reference point for X/Y/W/H.
    pub pivot: Anchor9,
    /// Regular polygon sides for new polygons (Silhouette's default is 5).
    pub polygon_sides: f64,
    /// Star points for new stars.
    pub star_points: f64,
    /// A new star's inner radius as a percentage of its outer radius.
    pub star_inner_pct: f64,
    /// A new rounded rectangle's corner radius, capped at half its shorter side.
    pub corner_radius_mm: f64,
    /// Knife: Solid (closed pieces) or Outline (open lines, Silhouette's default).
    pub knife_solid: bool,
    /// Knife: the gap left along the cut.
    pub knife_gap_mm: f64,
    /// The Trace panel's settings and trace area.
    pub trace: crate::trace_panel::TraceDraft,
    /// The canvas paints the trace preview only in a frame the Trace panel was drawn in.
    pub trace_shown: bool,
    /// Eraser: Solid (Silhouette's default) removes area; Outline removes lines.
    pub eraser_solid: bool,
    /// Eraser: a round brush, else square.
    pub eraser_round: bool,
    pub eraser_size_mm: f64,
    /// Freehand: close strokes automatically when ending near their start point.
    pub freehand_auto_close: bool,
}

impl PanelState {
    pub fn polygon_sides(&self) -> u32 {
        whole_in(self.polygon_sides, 3, 64)
    }

    pub fn star_points(&self) -> u32 {
        whole_in(self.star_points, 3, 64)
    }

    pub fn star_inner_ratio(&self) -> f64 {
        let pct = if self.star_inner_pct.is_finite() {
            self.star_inner_pct
        } else {
            50.0
        };
        pct.clamp(5.0, 95.0) / 100.0
    }

    /// The corner radius for a `width` × `height` rounded rectangle.
    pub fn corner_radius(&self, width: f64, height: f64) -> f64 {
        let wanted = if self.corner_radius_mm.is_finite() {
            self.corner_radius_mm.max(0.0)
        } else {
            0.0
        };
        wanted.min(width.min(height) / 2.0).max(0.0)
    }
}

/// `value` rounded into `min..=max`; non-finite values give `min`.
fn whole_in(value: f64, min: u32, max: u32) -> u32 {
    if !value.is_finite() {
        return min;
    }
    // In range after the clamp, so the cast is exact.
    value.round().clamp(f64::from(min), f64::from(max)) as u32
}

impl Default for PanelState {
    fn default() -> Self {
        Self {
            // Silhouette's presets leave no gap: a Row of Three is the shape's width × 3.
            gap_mm: 0.0,
            copies: 3.0,
            rotate_count: 4.0,
            offset: OffsetDraft::default(),
            offset_preview: None,
            offset_preview_shown: false,
            trace: crate::trace_panel::TraceDraft::default(),
            trace_shown: false,
            simplify_mm: 0.1,
            stroke_mm: 1.0,
            move_mm: [10.0, 10.0],
            rotate_deg: 45.0,
            scale_pct: [100.0, 100.0],
            scale_linked: true,
            shear_deg: 15.0,
            each: false,
            spacing_mm: 5.0,
            pivot: Anchor9::TopLeft,
            polygon_sides: 5.0,
            star_points: 5.0,
            star_inner_pct: 50.0,
            corner_radius_mm: 5.0,
            knife_solid: false,
            knife_gap_mm: 0.0,
            eraser_solid: true,
            eraser_round: true,
            eraser_size_mm: 5.0,
            freehand_auto_close: true,
        }
    }
}

/// Greatest kerf exposed in UI controls (New Document, options bar, and Inspector), millimetres.
pub(crate) const MAX_KERF_MM: f64 = 2.0;

/// The selection bounds `[x, y, w, h]` after `value` is typed into options-bar field `field`
/// (0 X, 1 Y, 2 W, 3 H). X and Y place the reference point `pivot`; W and H resize about it,
/// the other side following in proportion when `linked`.
pub fn edit_bounds(
    bounds: [f64; 4],
    pivot: Anchor9,
    field: usize,
    value: f64,
    linked: bool,
) -> [f64; 4] {
    let (u, v) = pivot.uv();
    let [x, y, w, h] = bounds;
    let (px, py) = (x + u * w, y + v * h);
    let (nw, nh) = match field {
        0 => return [value - u * w, y, w, h],
        1 => return [x, value - v * h, w, h],
        2 if linked && w > 1e-9 => (value, h * value / w),
        2 => (value, h),
        3 if linked && h > 1e-9 => (w * value / h, value),
        3 => (w, value),
        _ => return bounds,
    };
    [px - u * nw, py - v * nh, nw, nh]
}

/// The `shapes.transform` that takes `ids` from bounds `from` to `to` (`[x, y, w, h]`): it scales
/// about the bounds centre, then moves the centre. A zero-width or -height side keeps its scale.
pub fn bounds_command(ids: Vec<u64>, from: [f64; 4], to: [f64; 4]) -> Option<Command> {
    let scale = |new: f64, old: f64| if old > 1e-9 { new / old } else { 1.0 };
    let (scale_x, scale_y) = (scale(to[2], from[2]), scale(to[3], from[3]));
    let dx_mm = (to[0] + to[2] / 2.0) - (from[0] + from[2] / 2.0);
    let dy_mm = (to[1] + to[3] / 2.0) - (from[1] + from[3] / 2.0);
    let finite = [scale_x, scale_y, dx_mm, dy_mm]
        .iter()
        .all(|v| v.is_finite());
    (finite && scale_x > 0.0 && scale_y > 0.0 && !ids.is_empty()).then_some(
        Command::ShapesTransform {
            ids,
            dx_mm,
            dy_mm,
            scale_x,
            scale_y,
            degrees: 0.0,
        },
    )
}

/// The engine's node addresses for the Direct Select anchors (contours and nodes are counted
/// the same way: a closed contour does not repeat its first node).
pub fn node_refs(selection: &PathSelection) -> Vec<NodeRef> {
    selection
        .anchors
        .iter()
        .map(|k| NodeRef {
            contour: k.subpath,
            node: k.knot,
        })
        .collect()
}

/// A number field that reports a committed value.
pub(crate) fn number(
    ui: &mut egui::Ui,
    id: &str,
    label: &str,
    value: &mut f64,
    range: std::ops::RangeInclusive<f64>,
    unit: &str,
    _numbers: &LocaleNumbers,
) -> bool {
    number_enabled(ui, id, label, value, range, unit, true)
}

/// A number field with explicit enabled state that reports a committed value.
pub(crate) fn number_enabled(
    ui: &mut egui::Ui,
    id: &str,
    label: &str,
    value: &mut f64,
    range: std::ops::RangeInclusive<f64>,
    unit: &str,
    enabled: bool,
) -> bool {
    let (shown, range, unit, per) = in_display(*value, range, unit);
    let edit = NumberField::new(label.to_owned(), Bind::given(Some(shown)))
        .id_salt(id.to_owned())
        .range(range)
        .max_decimals(3)
        .unit(unit_text(unit))
        .enabled(enabled)
        .show(ui);
    match edit.events.committed() {
        Some(Some(v)) if v.is_finite() => {
            *value = v / per;
            true
        }
        _ => false,
    }
}

/// An integer number field backed by a `u8` value.
pub(crate) fn number_u8(
    ui: &mut egui::Ui,
    id: impl egui::AsIdSalt,
    label: &str,
    value: &mut u8,
    range: std::ops::RangeInclusive<u8>,
) -> bool {
    let shown = f64::from(*value);
    let edit = NumberField::new(label.to_owned(), Bind::given(Some(shown)))
        .id_salt(id)
        .range(f64::from(*range.start())..=f64::from(*range.end()))
        .max_decimals(0)
        .show(ui);
    if let Some(Some(v)) = edit.events.value().copied()
        && v.is_finite()
    {
        let next = v
            .round()
            .clamp(f64::from(*range.start()), f64::from(*range.end())) as u8;
        if next != *value {
            *value = next;
            return true;
        }
    }
    false
}

/// The app's number locale. At the pin a number field reads its locale from the runtime's env, so this keeps
/// only the app's call sites (`from_tag("en-US")` was the app's one locale).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LocaleNumbers;

impl LocaleNumbers {
    pub fn from_tag(_tag: &str) -> Self {
        LocaleNumbers
    }

    pub fn of_ctx(_ctx: &egui::Context) -> Self {
        LocaleNumbers
    }
}

/// The text after a number for a unit template: `{n} mm` is `mm`, `{n} ×` is `×`, `{n}` is none.
pub(crate) fn unit_text(template: &str) -> String {
    template.replace("{n}", "").trim().to_owned()
}

/// The align buttons of the old `AlignBar`: the six align commands and the two distribute ones the app runs,
/// as icon buttons, each enabled by `enabled`. At the pin `AlignBar` shows app commands from the command
/// registry, which the app does not have, so the app shows the same buttons itself.
pub(crate) fn align_bar(
    ui: &mut egui::Ui,
    salt: &str,
    enabled: impl Fn(AlignAction) -> bool,
) -> Option<AlignAction> {
    const BUTTONS: [(AlignAction, &str, &str); 8] = [
        (
            AlignAction::AlignLeftEdges,
            "align_edge_left",
            "Align Left Edges",
        ),
        (
            AlignAction::AlignHorizontalCenters,
            "align_edge_hcenter",
            "Align Horizontal Centers",
        ),
        (
            AlignAction::AlignRightEdges,
            "align_edge_right",
            "Align Right Edges",
        ),
        (
            AlignAction::DistributeVertically,
            "distribute_vertical",
            "Distribute Vertically",
        ),
        (
            AlignAction::AlignTopEdges,
            "align_edge_top",
            "Align Top Edges",
        ),
        (
            AlignAction::AlignVerticalCenters,
            "align_edge_vcenter",
            "Align Vertical Centers",
        ),
        (
            AlignAction::AlignBottomEdges,
            "align_edge_bottom",
            "Align Bottom Edges",
        ),
        (
            AlignAction::DistributeHorizontally,
            "distribute_horizontal",
            "Distribute Horizontally",
        ),
    ];
    let mut picked = None;
    Row::new().wrap(true).show(ui, |ui, _| {
        for (i, (action, icon, label)) in BUTTONS.into_iter().enumerate() {
            if i == 4 {
                Divider::vertical().show(ui);
            }
            if IconButton::new(IconId::new(icon))
                .label(label)
                .id_salt((salt.to_owned(), i))
                .enabled(enabled(action))
                .show(ui)
                .clicked()
            {
                picked = Some(action);
            }
        }
    });
    picked
}

/// A field whose unit is `{n} mm` shows its value, range and unit in the display unit
/// (Preferences › Units); divide what comes back by the returned factor for millimetres.
/// Any other unit passes through with a factor of 1.
pub(crate) fn in_display(
    value: f64,
    range: std::ops::RangeInclusive<f64>,
    unit: &str,
) -> (f64, std::ops::RangeInclusive<f64>, &str, f64) {
    if unit != "{n} mm" {
        return (value, range, unit, 1.0);
    }
    let u = stencilcraft_ui_egui::length_unit();
    let per = u.per_mm();
    (
        value * per,
        (range.start() * per)..=(range.end() * per),
        u.template(),
        per,
    )
}

/// A numeric field for a length in millimetres, shown in the display unit.
pub(crate) fn length_drag(
    ui: &mut egui::Ui,
    id: &str,
    label: &str,
    mm: &mut f64,
    range: std::ops::RangeInclusive<f64>,
) -> bool {
    let unit = stencilcraft_ui_egui::length_unit();
    let per = unit.per_mm();
    let shown = *mm * per;
    let edit = NumberField::new(label.to_owned(), Bind::given(Some(shown)))
        .id_salt(id.to_owned())
        .range((range.start() * per)..=(range.end() * per))
        .max_decimals(unit.decimals().saturating_add(1))
        .unit(unit.symbol().to_owned())
        .show(ui);
    if let Some(Some(v)) = edit.events.value().copied()
        && v.is_finite()
        && per > 0.0
    {
        *mm = (v / per).clamp(*range.start(), *range.end());
        true
    } else {
        false
    }
}

/// A length in millimetres written in the display unit, e.g. `12.3 mm` or `0.484 in`.
pub(crate) fn len(mm: f64) -> String {
    stencilcraft_ui_egui::length_unit().format(mm, 0)
}

pub(crate) fn labelled(ui: &mut egui::Ui, label: &str, mut add: impl FnMut(&mut egui::Ui)) {
    Row::new().show(ui, |ui, _| {
        let _ = Text::new(label.to_owned()).role(TypeRole::Label).show(ui);
        add(ui);
    });
}

pub(crate) fn button(ui: &mut egui::Ui, label: &str, enabled: bool) -> bool {
    Button::new(label.to_owned())
        .size(ControlSize::Sm)
        .enabled(enabled)
        .show(ui)
        .clicked()
}

pub(crate) fn hint(ui: &mut egui::Ui, text: &str) {
    let _ = Text::new(text.to_owned())
        .role(TypeRole::Caption)
        .shade(Shade::Muted)
        .show(ui);
}

impl StencilApp {
    /// Run `command`; when it adds shapes, select them (with the old selection when `keep`).
    pub(crate) fn run_adding(&mut self, command: Command, keep: bool, done: &str) {
        match self.engine.run(command) {
            Ok(Effect::ShapesAdded { ids } | Effect::Selection { ids }) => {
                let mut selection = if keep {
                    self.selected_shapes.clone()
                } else {
                    Vec::new()
                };
                selection.extend(ids);
                self.set_selection(selection);
                self.status = done.to_string();
            }
            Ok(_) => {
                self.retain_valid_selection();
                self.status = done.to_string();
            }
            Err(error) => self.status = error.to_string(),
        }
    }

    fn node_shape(&self) -> Option<u64> {
        self.path_selection
            .path
            .filter(|id| self.selected_shapes.contains(id))
            .or(self.selected_shape)
    }

    pub fn handle_edit_action(&mut self, action: EditAction) {
        let ids = self.selected_shapes.clone();
        let gap_mm = self.panels.gap_mm;
        match action {
            EditAction::Duplicate(side) => self.run_adding(
                Command::ShapesReplicateSide {
                    ids,
                    side: side.engine(),
                    gap_mm,
                },
                false,
                "duplicated",
            ),
            EditAction::Mirror(side) => self.run_adding(
                Command::ShapesMirrorCopy {
                    ids,
                    side: side.engine(),
                    gap_mm,
                },
                false,
                "mirrored copy added",
            ),
            EditAction::Array(axis) => self.run_adding(
                Command::ShapesReplicateArray {
                    ids,
                    axis,
                    count: self.panels.copies.clamp(2.0, 1000.0) as u32,
                    gap_mm,
                },
                true,
                "copies added",
            ),
            EditAction::FillPage => self.run_adding(
                Command::ShapesReplicateFill { ids, gap_mm },
                true,
                "page filled",
            ),
            EditAction::ArrayOf(axis, n) => self.run_adding(
                Command::ShapesReplicateArray {
                    ids,
                    axis,
                    count: n.clamp(2, 1000),
                    gap_mm,
                },
                true,
                "copies added",
            ),
            EditAction::RotatePreset(n) => self.run_adding(
                Command::ShapesRotateCopies {
                    ids,
                    count: n.clamp(1, 999) + 1,
                    half_turn: true,
                },
                true,
                "rotated copies added",
            ),
            EditAction::RotateCopies => self.run_adding(
                Command::ShapesRotateCopies {
                    ids,
                    count: self.panels.rotate_count.clamp(2.0, 1000.0) as u32,
                    half_turn: false,
                },
                true,
                "rotated copies added",
            ),
            EditAction::Lock => {
                self.run_command(Command::ShapesSetLocked { ids, locked: true });
                self.retain_valid_selection();
            }
            EditAction::LockAbove | EditAction::HideAbove => {
                let lock = action == EditAction::LockAbove;
                let order: Vec<u64> = self
                    .engine
                    .doc
                    .layers
                    .iter()
                    .filter(|l| l.visible && !l.locked)
                    .flat_map(|l| l.members.iter().copied())
                    .filter(|id| {
                        self.engine
                            .doc
                            .get_shape(*id)
                            .is_some_and(stencilcraft_ui_egui::is_selectable)
                    })
                    .collect();
                let Some(top) = order
                    .iter()
                    .rposition(|id| self.selected_shapes.contains(id))
                else {
                    return;
                };
                let above = order.get(top + 1..).unwrap_or_default().to_vec();
                if above.is_empty() {
                    self.status = "no artwork above the selection".to_string();
                    return;
                }
                let command = if lock {
                    Command::ShapesSetLocked {
                        ids: above,
                        locked: true,
                    }
                } else {
                    Command::ShapesSetHidden {
                        ids: above,
                        hidden: true,
                    }
                };
                self.run_adding(
                    command,
                    false,
                    if lock {
                        "locked artwork above"
                    } else {
                        "hidden artwork above"
                    },
                );
                self.retain_valid_selection();
            }
            EditAction::LockOtherLayers | EditAction::HideOtherLayers => {
                let lock = action == EditAction::LockOtherLayers;
                let selected_layers: std::collections::BTreeSet<usize> = self
                    .engine
                    .doc
                    .layers
                    .iter()
                    .enumerate()
                    .filter(|(_, layer)| {
                        layer
                            .members
                            .iter()
                            .any(|id| self.selected_shapes.contains(id))
                    })
                    .map(|(i, _)| i)
                    .collect();
                if selected_layers.is_empty() {
                    return;
                }
                let indices: Vec<usize> = (0..self.engine.doc.layers.len())
                    .filter(|i| !selected_layers.contains(i))
                    .collect();
                for index in indices {
                    if lock {
                        if self.engine.doc.layers.get(index).is_some_and(|l| !l.locked) {
                            self.run_command(Command::Document(
                                stencilcraft_engine::document::DocumentCommand::LayerSetLocked {
                                    index,
                                    locked: true,
                                },
                            ));
                        }
                    } else if self.engine.doc.layers.get(index).is_some_and(|l| l.visible) {
                        self.run_command(Command::LayerSetVisible {
                            index,
                            visible: false,
                        });
                    }
                }
                self.retain_valid_selection();
            }
            EditAction::HideUnselected => {
                let unselected: Vec<u64> = self
                    .engine
                    .doc
                    .layers
                    .iter()
                    .filter(|l| l.visible && !l.locked)
                    .flat_map(|l| l.members.iter().copied())
                    .filter(|id| {
                        !self.selected_shapes.contains(id)
                            && self
                                .engine
                                .doc
                                .get_shape(*id)
                                .is_some_and(stencilcraft_ui_egui::is_selectable)
                    })
                    .collect();
                if unselected.is_empty() {
                    self.status = "no unselected artwork to hide".to_string();
                    return;
                }
                self.run_adding(
                    Command::ShapesSetHidden {
                        ids: unselected,
                        hidden: true,
                    },
                    false,
                    "hidden unselected artwork",
                );
            }
            EditAction::UnlockAll | EditAction::ShowAll => {
                let lock = action == EditAction::UnlockAll;
                let flagged: Vec<u64> = self
                    .engine
                    .doc
                    .shapes()
                    .filter(|s| if lock { s.locked } else { s.hidden })
                    .map(|s| s.id)
                    .collect();
                if flagged.is_empty() {
                    self.status = "nothing to change".to_string();
                    return;
                }
                let command = if lock {
                    Command::ShapesSetLocked {
                        ids: flagged.clone(),
                        locked: false,
                    }
                } else {
                    Command::ShapesSetHidden {
                        ids: flagged.clone(),
                        hidden: false,
                    }
                };
                self.run_command(command);
                self.set_selection(flagged);
            }
            EditAction::Hide => {
                self.run_command(Command::ShapesSetHidden { ids, hidden: true });
                self.retain_valid_selection();
            }
            EditAction::ToPath => self.run_adding(Command::ShapesToPath { ids }, true, "converted"),
            EditAction::MakeCompound => self.run_adding(
                Command::ShapesMakeCompound { ids },
                false,
                "compound path made",
            ),
            EditAction::ReleaseCompound => self.run_adding(
                Command::ShapesReleaseCompound { ids },
                false,
                "compound path released",
            ),
            // The line width is the Outline Stroke width until shapes carry their own.
            EditAction::DetachLines => self.run_adding(
                Command::ShapesDetachLines {
                    ids,
                    width_mm: self.panels.stroke_mm,
                },
                false,
                "lines detached",
            ),
            EditAction::Simplify => self.run_adding(
                Command::PathSimplify {
                    ids,
                    tolerance_mm: self.panels.simplify_mm,
                },
                true,
                "simplified",
            ),
            EditAction::ReversePath => {
                self.run_adding(Command::PathReverse { ids }, true, "path reversed")
            }
            EditAction::AddAnchorPoints => self.run_adding(
                Command::PathAddAnchorPoints { ids },
                true,
                "anchor points added",
            ),
            EditAction::OutlineStroke => self.run_adding(
                Command::PathOutlineStroke {
                    ids,
                    width_mm: self.panels.stroke_mm,
                    join: stencilcraft_engine::StrokeJoin::Round,
                    cap: stencilcraft_engine::StrokeCap::Round,
                    miter_limit: None,
                },
                true,
                "stroke outlined",
            ),
            EditAction::Join => {
                let (Some(&a), Some(&b)) = (ids.first(), ids.get(1).or(ids.first())) else {
                    self.status = "select two open paths to join".to_string();
                    return;
                };
                // One shape: join its first two contours.
                let b_contour = usize::from(a == b);
                self.run_adding(
                    Command::PathJoin {
                        a,
                        a_contour: 0,
                        b,
                        b_contour,
                        a_end: None,
                        b_end: None,
                    },
                    true,
                    "joined",
                );
            }
            EditAction::AverageAndJoin => {
                let (Some(&a), Some(&b)) = (ids.first(), ids.get(1).or(ids.first())) else {
                    self.status = "select one or two open paths to average and join".to_string();
                    return;
                };
                let (a_contour, b_contour) = if a == b {
                    let open_contours: Vec<usize> = self
                        .engine
                        .doc
                        .get_shape(a)
                        .map(|s| {
                            let mut contours = Vec::new();
                            let mut idx = 0usize;
                            let mut closed = false;
                            let mut started = false;
                            for el in s.path.elements() {
                                match el {
                                    kurbo::PathEl::MoveTo(_) => {
                                        if started {
                                            if !closed {
                                                contours.push(idx);
                                            }
                                            idx += 1;
                                        }
                                        started = true;
                                        closed = false;
                                    }
                                    kurbo::PathEl::ClosePath => closed = true,
                                    _ => {}
                                }
                            }
                            if started && !closed {
                                contours.push(idx);
                            }
                            contours
                        })
                        .unwrap_or_default();
                    match open_contours.as_slice() {
                        [c0, c1, ..] => (*c0, *c1),
                        [c0] => (*c0, *c0),
                        [] => (0, 0),
                    }
                } else {
                    (0, 0)
                };
                self.run_adding(
                    Command::PathAverageAndJoin {
                        a,
                        a_contour,
                        b,
                        b_contour,
                        a_end: None,
                        b_end: None,
                    },
                    true,
                    "averaged and joined",
                );
            }
            EditAction::CleanUp => {
                self.run_command(Command::PathCleanUp { ids });
                self.retain_valid_selection();
            }
            EditAction::Close => {
                let Some(id) = self.node_shape() else { return };
                let contour = self.path_selection.anchors.first().map_or(0, |k| k.subpath);
                self.run_command(Command::PathClose { id, contour });
            }
            EditAction::Average(axis) => {
                self.node_command(|id, nodes| Command::PathAverageNodes { id, nodes, axis })
            }
            EditAction::MergeNodes => {
                self.node_command(|id, nodes| Command::PathMergeNodes { id, nodes });
                self.path_selection.anchors.clear();
            }
            EditAction::DeleteNodes => {
                // As the Delete key: neighbours join with a line, nothing is refitted.
                match (self.node_shape(), self.path_selection.anchors.clone()) {
                    (Some(id), anchors) if !anchors.is_empty() => {
                        self.remove_path_points(id, &anchors);
                    }
                    _ => {
                        self.status = "select nodes with Direct Select (A) first".to_string();
                    }
                }
            }
            EditAction::NodeType(kind) => {
                self.node_command(|id, nodes| Command::PathSetNodeType { id, nodes, kind });
            }
            EditAction::Break => {
                let Some(first) = self.path_selection.anchors.first().copied() else {
                    self.status = "select a node with Direct Select (A) first".to_string();
                    return;
                };
                self.node_command(|id, _| Command::PathBreak {
                    id,
                    contour: first.subpath,
                    node: first.knot,
                });
                self.path_selection.anchors.clear();
            }
            EditAction::Segment(kind) => {
                let Some(id) = self.node_shape() else { return };
                let Some(at) = self
                    .path_selection
                    .segment
                    .or_else(|| self.path_selection.anchors.first().copied())
                else {
                    self.status = "select a segment or node first".to_string();
                    return;
                };
                self.run_command(Command::PathSetSegment {
                    id,
                    contour: at.subpath,
                    segment: at.knot,
                    kind,
                });
            }
            EditAction::SelectSameFill | EditAction::SelectSameStroke => {
                let Some(id) = self.selected_shape else {
                    return;
                };
                let command = if action == EditAction::SelectSameFill {
                    Command::SelectSameFill { id }
                } else {
                    Command::SelectSameStroke { id }
                };
                self.run_adding(command, false, "selected");
            }
            EditAction::SelectInverse => {
                self.run_adding(Command::SelectInverse { ids }, false, "selection inverted");
            }
            EditAction::Offset { internal } => {
                self.panels.offset.internal = internal;
                self.panels.offset.armed = true;
                self.handle_menu_action(crate::TopMenuAction::ShowPanel(
                    crate::WorkspacePanel::Offset,
                ));
            }
            EditAction::TogglePointEdit => {
                self.active_tool = if self.active_tool == crate::ActiveTool::DirectSelect {
                    crate::ActiveTool::Select
                } else {
                    crate::ActiveTool::DirectSelect
                };
            }
        }
    }

    /// Run a command on the Direct Select anchors of the edited shape.
    fn node_command(&mut self, make: impl FnOnce(u64, Vec<NodeRef>) -> Command) {
        let nodes = node_refs(&self.path_selection);
        let Some(id) = self.node_shape() else { return };
        if nodes.is_empty() {
            self.status = "select nodes with Direct Select (A) first".to_string();
            return;
        }
        self.run_command(make(id, nodes));
    }

    pub fn replicate_panel(&mut self, ui: &mut egui::Ui) {
        let any = !self.selected_shapes.is_empty();
        let numbers = self.locale_numbers.clone();
        let mut action = None;
        let state = &mut self.panels;
        let _ = Panel::new("Replicate")
            .id_salt("stencilcraft-replicate-panel")
            .show(ui, |ui, _| {
                labelled(ui, "Spacing", |ui| {
                    number(
                        ui,
                        "rep-gap",
                        "Spacing",
                        &mut state.gap_mm,
                        0.0..=1000.0,
                        "{n} mm",
                        &numbers,
                    );
                });
                for (id, title, mirror) in [
                    ("rep-dup", "Duplicate", false),
                    ("rep-mirror", "Mirror", true),
                ] {
                    let _ = Section::new(title).id_salt(id).show(ui, |ui, _| {
                        Row::new().wrap(true).show(ui, |ui, _| {
                            for side in ScreenSide::ALL {
                                let label = format!("{title} {}", side.label());
                                let b = Button::new(side.label())
                                    .icon(if mirror {
                                        IconId::new("symmetry_vertical")
                                    } else {
                                        side.icon()
                                    })
                                    .id_salt((id, side.label()))
                                    .size(ControlSize::Sm)
                                    .enabled(any)
                                    .tooltip(label);
                                if b.show(ui).clicked() {
                                    action = Some(if mirror {
                                        EditAction::Mirror(side)
                                    } else {
                                        EditAction::Duplicate(side)
                                    });
                                }
                            }
                        });
                    });
                }
                let _ = Section::new("Rows and columns")
                    .id_salt("rep-array")
                    .show(ui, |ui, _| {
                        labelled(ui, "Copies", |ui| {
                            number(
                                ui,
                                "rep-copies",
                                "Copies",
                                &mut state.copies,
                                2.0..=1000.0,
                                "{n}",
                                &numbers,
                            );
                        });
                        Row::new().wrap(true).show(ui, |ui, _| {
                            if button(ui, "Row", any) {
                                action = Some(EditAction::Array(DistributionAxis::Horizontal));
                            }
                            if button(ui, "Column", any) {
                                action = Some(EditAction::Array(DistributionAxis::Vertical));
                            }
                            if Button::new("Fill Page")
                                .icon(IconId::new("grid"))
                                .size(ControlSize::Sm)
                                .enabled(any)
                                .show(ui)
                                .clicked()
                            {
                                action = Some(EditAction::FillPage);
                            }
                        });
                    });
                let _ = Section::new("Rotate copies")
                    .id_salt("rep-rotate")
                    .show(ui, |ui, _| {
                        labelled(ui, "Count", |ui| {
                            number(
                                ui,
                                "rep-rot",
                                "Rotate count",
                                &mut state.rotate_count,
                                2.0..=1000.0,
                                "{n}",
                                &numbers,
                            );
                        });
                        Row::new().wrap(true).show(ui, |ui, _| {
                            for n in [2.0, 4.0, 6.0, 8.0] {
                                if button(ui, &format!("{n:.0}"), any) {
                                    state.rotate_count = n;
                                    action = Some(EditAction::RotateCopies);
                                }
                            }
                            if Button::new("Rotate")
                                .icon(IconId::new("rotate_cw"))
                                .size(ControlSize::Sm)
                                .enabled(any)
                                .show(ui)
                                .clicked()
                            {
                                action = Some(EditAction::RotateCopies);
                            }
                        });
                    });
                if !any {
                    hint(ui, "Select shapes to replicate.");
                }
            });
        if let Some(action) = action {
            self.handle_edit_action(action);
        }
    }

    /// Rebuild the offset preview when the selection, its paths or the draft changed.
    pub fn refresh_offset_preview(&mut self) {
        let source: Vec<BezPath> = self
            .selected_shapes
            .iter()
            .filter_map(|id| self.engine.doc.get_shape(*id).map(|s| s.path.clone()))
            .collect();
        let draft = self.panels.offset.clone();
        if self
            .panels
            .offset_preview
            .as_ref()
            .is_some_and(|p| p.source == source && p.draft == draft)
        {
            return;
        }
        let distance = if draft.internal {
            -draft.distance_mm.abs()
        } else {
            draft.distance_mm.abs()
        };
        let options = stencilcraft_kerf::OffsetOptions {
            join: draft.join,
            miter_limit: draft.limit,
        };
        let result: Result<Vec<BezPath>, String> = source
            .iter()
            .map(|path| {
                stencilcraft_kerf::offset_path(path, distance, &options).map_err(|e| e.to_string())
            })
            .collect();
        let result = match result {
            Ok(paths) if draft.weld => stencilcraft_engine::weld_by_style(
                paths
                    .into_iter()
                    .map(|p| (p, stencilcraft_doc::CutStyle::Cut))
                    .collect(),
            )
            .map(|welded| welded.into_iter().map(|(p, _)| p).collect()),
            other => other,
        };
        self.panels.offset_preview = Some(OffsetPreview {
            source,
            draft,
            result,
        });
    }

    pub fn offset_panel(&mut self, ui: &mut egui::Ui) {
        let any = !self.selected_shapes.is_empty();
        let numbers = self.locale_numbers.clone();
        let before = self.panels.offset.clone();
        let mut apply = false;
        let mut cancel = false;
        let error = self
            .panels
            .offset_preview
            .as_ref()
            .and_then(|p| p.result.as_ref().err().cloned());
        let draft = &mut self.panels.offset;
        let kind_entries = [
            Entry::new(false, "Offset"),
            Entry::new(true, "Internal Offset"),
        ];
        let join_entries = [
            Entry::new(JoinStyle::Miter, "Sharp").icon(IconId::new("stroke_join_miter")),
            Entry::new(JoinStyle::Round, "Round").icon(IconId::new("stroke_join_round")),
            Entry::new(JoinStyle::Bevel, "Bevel").icon(IconId::new("stroke_join_bevel")),
        ];
        let _ = Panel::new("Offset")
            .id_salt("stencilcraft-offset-panel")
            .show(ui, |ui, _| {
                let _ = Segmented::new(
                    "Offset direction",
                    Bind::bound(&mut draft.internal),
                    &kind_entries,
                )
                .id_salt("offset-kind")
                .show(ui);
                labelled(ui, "Distance", |ui| {
                    number(
                        ui,
                        "offset-distance",
                        "Offset distance",
                        &mut draft.distance_mm,
                        0.01..=1000.0,
                        "{n} mm",
                        &numbers,
                    );
                });
                labelled(ui, "Corner", |ui| {
                    let _ = Segmented::new("Corner", Bind::bound(&mut draft.join), &join_entries)
                        .id_salt("offset-join")
                        .show(ui);
                });
                if draft.join == JoinStyle::Miter {
                    labelled(ui, "Corner limit", |ui| {
                        number(
                            ui,
                            "offset-limit",
                            "Corner limit",
                            &mut draft.limit,
                            1.0..=100.0,
                            "{n} ×",
                            &numbers,
                        );
                    });
                }
                let _ = Checkbox::new(Bind::bound(&mut draft.weld))
                    .label("Weld overlapping offsets")
                    .show(ui);
                if let Some(error) = &error {
                    let _ = Text::new(error.clone()).shade(Shade::Muted).show(ui);
                }
                Row::new().show(ui, |ui, _| {
                    cancel = Button::new("Cancel")
                        .size(ControlSize::Sm)
                        .enabled(draft.armed)
                        .show(ui)
                        .clicked();
                    apply = Button::new("Apply")
                        .variant(Variant::PRIMARY)
                        .size(ControlSize::Sm)
                        .enabled(any && error.is_none())
                        .show(ui)
                        .clicked();
                });
                hint(
                    ui,
                    if any {
                        "The blue outline previews the offset; Apply adds it."
                    } else {
                        "Select shapes to offset."
                    },
                );
            });
        if self.panels.offset != before {
            self.panels.offset.armed = true;
        }
        if cancel {
            self.panels.offset.armed = false;
            self.panels.offset_preview = None;
        }
        if apply {
            let command = self.panels.offset.command(self.selected_shapes.clone());
            self.run_adding(command, false, "offset added");
            self.panels.offset.armed = false;
            self.panels.offset_preview = None;
        }
        self.panels.offset_preview_shown = self.panels.offset.armed && any;
        if self.panels.offset_preview_shown {
            self.refresh_offset_preview();
        } else {
            self.panels.offset_preview = None;
        }
    }

    pub fn modify_panel(&mut self, ui: &mut egui::Ui) {
        let count = self.selected_shapes.len();
        let numbers = self.locale_numbers.clone();
        let mut op = None;
        let mut action = None;
        let stroke = &mut self.panels.stroke_mm;
        let _ = Panel::new("Modify")
            .id_salt("stencilcraft-modify-panel")
            .show(ui, |ui, _| {
                let _ = Section::new("Combine")
                    .id_salt("modify-weld")
                    .show(ui, |ui, _| {
                        Row::new().wrap(true).show(ui, |ui, _| {
                            for (label, o) in [
                                ("Weld", BooleanOperation::Union),
                                ("Subtract", BooleanOperation::Difference),
                                ("Subtract All", BooleanOperation::SubtractAll),
                                ("Intersect", BooleanOperation::Intersect),
                                ("Crop", BooleanOperation::Crop),
                                ("Divide", BooleanOperation::Divide),
                                ("Exclude", BooleanOperation::Xor),
                            ] {
                                if button(ui, label, count >= 2) {
                                    op = Some(o);
                                }
                            }
                        });
                    });
                let _ = Section::new("Pathfinder")
                    .id_salt("modify-pathfinder")
                    .show(ui, |ui, _| {
                        Row::new().wrap(true).show(ui, |ui, _| {
                            for (label, o) in [
                                ("Trim", BooleanOperation::Trim),
                                ("Merge", BooleanOperation::Merge),
                                ("Outline", BooleanOperation::Outline),
                                ("Minus Back", BooleanOperation::MinusBack),
                            ] {
                                if button(ui, label, count >= 2) {
                                    op = Some(o);
                                }
                            }
                        });
                    });
                let _ = Section::new("Compound paths")
                    .id_salt("modify-compound")
                    .show(ui, |ui, _| {
                        Row::new().wrap(true).show(ui, |ui, _| {
                            for (label, a, enabled) in [
                                ("Make Compound", EditAction::MakeCompound, count >= 2),
                                ("Release Compound", EditAction::ReleaseCompound, count >= 1),
                                ("Convert to Path", EditAction::ToPath, count >= 1),
                            ] {
                                if button(ui, label, enabled) {
                                    action = Some(a);
                                }
                            }
                        });
                    });
                let _ = Section::new("Outline stroke")
                    .id_salt("modify-stroke")
                    .show(ui, |ui, _| {
                        labelled(ui, "Width", |ui| {
                            number(
                                ui,
                                "modify-stroke-w",
                                "Stroke width",
                                stroke,
                                0.01..=1000.0,
                                "{n} mm",
                                &numbers,
                            );
                        });
                        if button(ui, "Outline Stroke", count >= 1) {
                            action = Some(EditAction::OutlineStroke);
                        }
                    });
                if count < 2 {
                    hint(
                        ui,
                        "Select two or more shapes to weld, subtract or intersect.",
                    );
                }
            });
        if let Some(op) = op {
            self.run_pathfinder(op);
        }
        if let Some(a) = action {
            self.handle_edit_action(a);
        }
    }

    pub fn points_panel(&mut self, ui: &mut egui::Ui) {
        let editing = self.active_tool == crate::ActiveTool::DirectSelect;
        let ids = self.selected_shapes.clone();
        let nodes = !self.path_selection.anchors.is_empty();
        let segment = self.path_selection.segment.is_some() || nodes;
        let counts = (!ids.is_empty())
            .then(|| {
                self.engine
                    .run(Command::QueryNodeCount { ids: ids.clone() })
                    .ok()
            })
            .flatten();
        let numbers = self.locale_numbers.clone();
        let mut action = None;
        let tolerance = &mut self.panels.simplify_mm;
        let _ = Panel::new("Point Editing")
            .id_salt("stencilcraft-points-panel")
            .show(ui, |ui, _| {
                let label = if editing {
                    "Stop Editing Points"
                } else {
                    "Edit Points"
                };
                if Button::new(label)
                    .icon(IconId::new("direct_select"))
                    .size(ControlSize::Sm)
                    .enabled(!ids.is_empty() || editing)
                    .show(ui)
                    .clicked()
                {
                    action = Some(EditAction::TogglePointEdit);
                }
                match &counts {
                    Some(Effect::NodeCount(c)) => {
                        let _ = Text::new(format!(
                            "{} nodes · {} contours ({} corner, {} curve)",
                            c.nodes, c.contours, c.linear, c.bezier
                        ))
                        .show(ui);
                    }
                    _ => hint(ui, "Double-click a shape to edit its points."),
                }
                let _ = Section::new("Nodes")
                    .id_salt("points-nodes")
                    .show(ui, |ui, _| {
                        Row::new().wrap(true).show(ui, |ui, _| {
                            for (label, a, enabled) in [
                                ("Delete", EditAction::DeleteNodes, nodes),
                                ("Break", EditAction::Break, nodes),
                                ("Corner", EditAction::NodeType(NodeType::Corner), nodes),
                                ("Smooth", EditAction::NodeType(NodeType::Smooth), nodes),
                                ("Merge", EditAction::MergeNodes, nodes),
                                ("Average", EditAction::Average(NodeAxis::Both), nodes),
                            ] {
                                if button(ui, label, enabled) {
                                    action = Some(a);
                                }
                            }
                        });
                    });
                let _ = Section::new("Segments")
                    .id_salt("points-segments")
                    .show(ui, |ui, _| {
                        Row::new().wrap(true).show(ui, |ui, _| {
                            for (label, a, enabled) in [
                                ("Make Flat", EditAction::Segment(SegmentType::Line), segment),
                                (
                                    "Make Curve",
                                    EditAction::Segment(SegmentType::Curve),
                                    segment,
                                ),
                                ("Close Path", EditAction::Close, !ids.is_empty()),
                                ("Join", EditAction::Join, !ids.is_empty()),
                            ] {
                                if button(ui, label, enabled) {
                                    action = Some(a);
                                }
                            }
                        });
                    });
                let _ = Section::new("Path")
                    .id_salt("points-path")
                    .show(ui, |ui, _| {
                        labelled(ui, "Tolerance", |ui| {
                            number(
                                ui,
                                "points-tol",
                                "Simplify tolerance",
                                tolerance,
                                0.001..=1000.0,
                                "{n} mm",
                                &numbers,
                            );
                        });
                        Row::new().wrap(true).show(ui, |ui, _| {
                            if button(ui, "Simplify", !ids.is_empty()) {
                                action = Some(EditAction::Simplify);
                            }
                            if button(ui, "Convert to Path", !ids.is_empty()) {
                                action = Some(EditAction::ToPath);
                            }
                        });
                    });
            });
        if let Some(a) = action {
            self.handle_edit_action(a);
        }
    }

    pub fn transform_panel(&mut self, ui: &mut egui::Ui) {
        let ids = self.selected_shapes.clone();
        let any = !ids.is_empty();
        let many = ids.len() >= 2;
        let numbers = self.locale_numbers.clone();
        let mut command = None;
        let mut center = false;
        let state = &mut self.panels;
        let _ = Panel::new("Transform")
            .id_salt("stencilcraft-transform-panel")
            .show(ui, |ui, _| {
                let _ = Section::new("Align")
                    .id_salt("transform-align")
                    .show(ui, |ui, _| {
                        let picked = align_bar(ui, "transform-align-bar", |a| {
                            many && align_command(a).is_some()
                        });
                        command = match picked.and_then(align_command) {
                            Some(AlignCommand::Align(alignment)) => Some(Command::ShapesAlign {
                                ids: ids.clone(),
                                alignment,
                                to_board: false,
                            }),
                            Some(AlignCommand::Distribute(axis)) => {
                                Some(Command::ShapesDistribute {
                                    ids: ids.clone(),
                                    axis,
                                })
                            }
                            None => None,
                        };
                        center = button(ui, "Center to Page", any);
                        labelled(ui, "Spacing", |ui| {
                            number(
                                ui,
                                "transform-spacing",
                                "Distribute spacing",
                                &mut state.spacing_mm,
                                0.0..=10_000.0,
                                "{n} mm",
                                &numbers,
                            );
                        });
                        Row::new().wrap(true).show(ui, |ui, _| {
                            for (label, axis) in [
                                ("Space Horizontally", DistributionAxis::Horizontal),
                                ("Space Vertically", DistributionAxis::Vertical),
                            ] {
                                if button(ui, label, many) {
                                    command = Some(Command::Document(
                                        DocumentCommand::ShapesDistributeSpacing {
                                            ids: ids.clone(),
                                            axis,
                                            gap_mm: state.spacing_mm,
                                        },
                                    ));
                                }
                            }
                        });
                    });
                let _ = Checkbox::new(Bind::bound(&mut state.each))
                    .label("Transform each object about its own centre")
                    .show(ui);
                let each = state.each;
                // `transform.each` is remembered, so Transform Again repeats any of these.
                let request = |dx_mm: f64, dy_mm: f64, scale_x: f64, scale_y: f64, degrees: f64| {
                    TransformRequest {
                        ids: ids.clone(),
                        dx_mm,
                        dy_mm,
                        scale_x,
                        scale_y,
                        degrees,
                        each,
                        ..TransformRequest::default()
                    }
                };
                let transform = |dx: f64, dy: f64, sx: f64, sy: f64, deg: f64| {
                    Command::Document(DocumentCommand::TransformEach(request(dx, dy, sx, sy, deg)))
                };
                let _ = Section::new("Rotate")
                    .id_salt("transform-rotate")
                    .show(ui, |ui, _| {
                        labelled(ui, "Angle", |ui| {
                            number(
                                ui,
                                "transform-deg",
                                "Rotation angle",
                                &mut state.rotate_deg,
                                -360.0..=360.0,
                                "{n}°",
                                &numbers,
                            );
                        });
                        Row::new().wrap(true).show(ui, |ui, _| {
                            for deg in [-90.0, -45.0, 45.0, 90.0, 180.0] {
                                if button(ui, &format!("{deg:+.0}°"), any) {
                                    command = Some(transform(0.0, 0.0, 1.0, 1.0, deg));
                                }
                            }
                            if button(ui, "Rotate", any) {
                                command = Some(transform(0.0, 0.0, 1.0, 1.0, state.rotate_deg));
                            }
                        });
                    });
                let _ = Section::new("Scale")
                    .id_salt("transform-scale")
                    .show(ui, |ui, _| {
                        Row::new().show(ui, |ui, _| {
                            let [mut w, mut h] = state.scale_pct;
                            let wc = number(
                                ui,
                                "transform-sw",
                                "Scale width",
                                &mut w,
                                1.0..=10_000.0,
                                "{n} %",
                                &numbers,
                            );
                            let _ = craft_ui::text::link_toggle(
                                "Keep ratio",
                                Bind::bound(&mut state.scale_linked),
                            )
                            .id_salt("transform-scale-link")
                            .size(ControlSize::Sm)
                            .show(ui);
                            let hc = number(
                                ui,
                                "transform-sh",
                                "Scale height",
                                &mut h,
                                1.0..=10_000.0,
                                "{n} %",
                                &numbers,
                            );
                            if state.scale_linked && wc {
                                h = w;
                            } else if state.scale_linked && hc {
                                w = h;
                            }
                            state.scale_pct = [w, h];
                        });
                        Row::new().wrap(true).show(ui, |ui, _| {
                            for pct in [33.0, 50.0, 100.0, 200.0, 300.0] {
                                if button(ui, &format!("{pct:.0}%"), any) {
                                    command =
                                        Some(transform(0.0, 0.0, pct / 100.0, pct / 100.0, 0.0));
                                }
                            }
                            if button(ui, "Scale", any) {
                                let [w, h] = state.scale_pct;
                                command = Some(transform(0.0, 0.0, w / 100.0, h / 100.0, 0.0));
                            }
                        });
                    });
                let _ = Section::new("Shear")
                    .id_salt("transform-shear")
                    .show(ui, |ui, _| {
                        labelled(ui, "Angle", |ui| {
                            number(
                                ui,
                                "transform-shear-deg",
                                "Shear angle",
                                &mut state.shear_deg,
                                -89.0..=89.0,
                                "{n}°",
                                &numbers,
                            );
                        });
                        Row::new().wrap(true).show(ui, |ui, _| {
                            for (label, axis) in [
                                ("Shear Horizontally", DistributionAxis::Horizontal),
                                ("Shear Vertically", DistributionAxis::Vertical),
                            ] {
                                if button(ui, label, any) {
                                    command = Some(Command::Document(
                                        DocumentCommand::TransformEach(TransformRequest {
                                            shear_degrees: state.shear_deg,
                                            shear_axis: axis,
                                            ..request(0.0, 0.0, 1.0, 1.0, 0.0)
                                        }),
                                    ));
                                }
                            }
                        });
                    });
                let _ = Section::new("Move by")
                    .id_salt("transform-move")
                    .show(ui, |ui, _| {
                        Row::new().show(ui, |ui, _| {
                            let [mut dx, mut dy] = state.move_mm;
                            let _ = Text::new("X").role(TypeRole::Label).show(ui);
                            number(
                                ui,
                                "transform-dx",
                                "Move horizontally",
                                &mut dx,
                                -10_000.0..=10_000.0,
                                "{n} mm",
                                &numbers,
                            );
                            let _ = Text::new("Y").role(TypeRole::Label).show(ui);
                            number(
                                ui,
                                "transform-dy",
                                "Move vertically",
                                &mut dy,
                                -10_000.0..=10_000.0,
                                "{n} mm",
                                &numbers,
                            );
                            state.move_mm = [dx, dy];
                        });
                        if button(ui, "Move", any) {
                            let [dx, dy] = state.move_mm;
                            command = Some(transform(dx, dy, 1.0, 1.0, 0.0));
                        }
                    });
                if !any {
                    hint(ui, "Select shapes to transform.");
                }
            });
        if let Some(command) = command {
            self.run_command(command);
        }
        if center {
            self.handle_menu_action(crate::TopMenuAction::CenterToPage);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn width_edits_resize_about_the_reference_point() {
        let b = [10.0, 20.0, 40.0, 20.0];
        // Top left stays put; linked height follows.
        assert_eq!(
            edit_bounds(b, Anchor9::TopLeft, 2, 80.0, true),
            [10.0, 20.0, 80.0, 40.0]
        );
        // Centre stays put; unlinked height stays.
        assert_eq!(
            edit_bounds(b, Anchor9::Centre, 2, 80.0, false),
            [-10.0, 20.0, 80.0, 20.0]
        );
        // Bottom right fixed, height edit.
        assert_eq!(
            edit_bounds(b, Anchor9::BottomRight, 3, 10.0, false),
            [10.0, 30.0, 40.0, 10.0]
        );
        // X and Y place the reference point.
        assert_eq!(
            edit_bounds(b, Anchor9::Centre, 0, 0.0, true),
            [-20.0, 20.0, 40.0, 20.0]
        );
        assert_eq!(
            edit_bounds(b, Anchor9::Bottom, 1, 100.0, true),
            [10.0, 80.0, 40.0, 20.0]
        );
        // A line has no height to keep in proportion.
        let line = [0.0, 0.0, 10.0, 0.0];
        assert_eq!(
            edit_bounds(line, Anchor9::TopLeft, 3, 5.0, true),
            [0.0, 0.0, 10.0, 5.0]
        );
    }

    #[test]
    fn bounds_command_scales_then_moves_the_centre() {
        let from = [0.0, 0.0, 10.0, 10.0];
        let Some(Command::ShapesTransform {
            dx_mm,
            dy_mm,
            scale_x,
            scale_y,
            ..
        }) = bounds_command(vec![1], from, [0.0, 0.0, 20.0, 10.0])
        else {
            panic!("expected a transform");
        };
        assert_eq!((dx_mm, dy_mm, scale_x, scale_y), (5.0, 0.0, 2.0, 1.0));
        assert!(bounds_command(vec![1], from, [0.0, 0.0, 0.0, 10.0]).is_none());
        assert!(bounds_command(vec![], from, from).is_none());
    }

    #[test]
    fn screen_sides_flip_vertically_for_the_y_up_engine() {
        assert_eq!(ScreenSide::Above.engine(), Side::Below);
        assert_eq!(ScreenSide::Below.engine(), Side::Above);
        assert_eq!(ScreenSide::Left.engine(), Side::Left);
    }

    #[test]
    fn offset_draft_signs_internal_offsets() {
        let mut draft = OffsetDraft {
            distance_mm: 2.0,
            internal: true,
            ..OffsetDraft::default()
        };
        assert!(matches!(
            draft.command(vec![1]),
            Command::ShapesOffset { distance_mm, .. } if distance_mm == -2.0
        ));
        draft.internal = false;
        assert!(matches!(
            draft.command(vec![1]),
            Command::ShapesOffset { distance_mm, .. } if distance_mm == 2.0
        ));
    }
}

#[cfg(test)]
mod unit_tests {
    #[test]
    fn only_millimetre_fields_convert() {
        // The process-wide unit is millimetres unless a test sets it; this one reads it only.
        let (value, range, unit, per) = super::in_display(5.0, 0.0..=10.0, "{n}");
        assert_eq!((value, unit, per), (5.0, "{n}", 1.0));
        assert_eq!(range, 0.0..=10.0);
    }
}
