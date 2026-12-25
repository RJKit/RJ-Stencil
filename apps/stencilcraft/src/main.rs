//! The StencilCraft desktop app: window bootstrap, Craft-suite chrome (`MenuBar`, `OptionsBar`,
//! `ToolRail`, `Workspace`, `DockArea`, `Panel`, `StatusBar`, `Rulers`, `BezierOverlay`,
//! `PenDraft`), file dialogs, and machine cut preparation.
//!
//! All user-visible document mutations route through `stencilcraft_engine::Command`; canvas
//! painting and geometry conversions live in `stencilcraft_ui_egui`.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use crate::framework::{CMD_ALT, CMD_SHIFT, SHIFT_ALT, take_shortcut};
use craft_behavior::{IconId, Selection};
use craft_draw::ui::pen::{
    BezierHit, BezierOverlay, BezierTool, EditPath, EditSubpath, HandlesShown, PathEdit,
    PathSelection, PenDraft,
};
use craft_keymap::{Key, Mods};
#[cfg(not(target_arch = "wasm32"))]
use craft_settings::{Location, Settings, SettingsStore};
#[cfg(not(target_arch = "wasm32"))]
use craft_theme::Variant;
use craft_theme::{ControlSize, TypeRole};
use craft_ui::bars::{AlignAction, Bar, BarKind, BarTool, StatusMessage};
use craft_ui::buttons::{Button, IconButton, ToggleButton};
use craft_ui::choice::Checkbox;
use craft_ui::contract::{Entry, Props as _, Show as _, ShowContainer as _, Trigger};
use craft_ui::display::{Divider, Shade, Text};
use craft_ui::layout_components::{Row, Stack};
use craft_ui::menu::{Menu, MenuItem};
use craft_ui::patterns::panels::Inspector;
use craft_ui::pickers::{ReferencePoint, Select};
use craft_ui::primitives::IconSpec;
use craft_ui::rails::{LastUsed, RailTool, ToolSlot};
use craft_ui::runtime::env::{WheelScope, with_env};
use craft_ui::sections::{Panel, Section};
use craft_ui::text::{NumberField, TextField};
use craft_ui::value_drag::{Slider, SliderScale};
use panels::LocaleNumbers;
use std::sync::Arc;
use stencilcraft_machine::MakeConnection;

use craft_behavior::EditEvent;
use craft_behavior::dock::SplitSize;
use craft_behavior::dock::{Column, DockEdge, Group, Layout, Node, Permissions, Workspace};
use craft_behavior::flow::Axis;
use craft_ui::contract::{Bind, BodyCx, Tracked};
use craft_ui::docking::{DockConfig, DockPanels, GroupAt, PanelSpec, PanelSpecs};
use craft_ui::patterns::dock::DockArea;
use craft_ui::shell::{Title, TitleBar};
use craft_window::policy::WindowKind;
use eframe::egui;
use serde::{Deserialize, Serialize};
use stencilcraft_doc::CutStyle;
use stencilcraft_engine::document::{DocumentCommand, TransformRequest};
use stencilcraft_engine::{
    Alignment, BooleanOperation, Command, DistributionAnchor, DistributionAxis,
};

/// CLI/agent control channel: JSON lines on a TCP socket, one session per
/// connection (the same session core the CLI's `mcp` mode uses).
mod actions;
mod arc_draw;
mod build_channel;
mod build_flavor;
mod bulk;
mod click_draw;
mod colour_panels;
mod contributors;
mod control;
mod control_access;
mod design_file_compatibility;
mod distort_tool;
mod doc_tabs;
mod e2e_bridge;
mod effects;
mod erase_colour;
mod file_menu;
mod framework;
mod freehand;
mod geometry_panel;
mod glyph_source;
mod graphic_styles;
mod home;
mod i18n;
mod launch_profile;
mod measure_tool;
mod media_presets;
mod nightly_session;
mod objects;
mod operation_actions;
mod operation_popovers;
mod operations_panel;
mod preview_panel;
mod print_preview;
mod profile;
mod profile_popovers;
mod profile_root;
mod profiles_panel;
mod selection_menu;
use bulk::{PendingBulk, SimilarBy};
mod rows;
use rows::{GeoKey, Highlight, OpKey, TagTarget};
mod find_replace;
mod spelling;

/// The menu bar (Silhouette Studio order plus Illustrator-grade items; docs/menu-map.md).
mod menus;

/// File › New: the New Document dialog (preset cards and details).
mod library_panel;
mod machine_catalog;
mod machine_menu;
mod mail_merge;
mod misc_panels;
mod new_doc;
mod object_menu;
mod operations;

/// Silhouette-style Transform, Replicate, Offset, Modify and Point Editing panels.
mod page_setup;
mod panels;
mod pickers;
mod pixscan;
mod print_marks;
mod send_modes;
mod send_network;
mod sizing_templates;
mod text_tool;
mod tool_rail;
mod trace_panel;
#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(not(target_arch = "wasm32"))]
mod workspace_store;

#[cfg(target_arch = "wasm32")]
fn main() {
    web::start();
}

const APP_ICON_PNG: &[u8] = if cfg!(stencilcraft_nightly_v1) {
    include_bytes!("../../../assets/app-icon/stencilcraft-nightly.png")
} else {
    include_bytes!("../../../assets/app-icon/hicolor/256x256/apps/ai.storyteller.stencilcraft.png")
};

/// Persistent user preferences stored via `craft-settings`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UserPrefs {
    pub dark_theme: bool,
    pub show_rulers: bool,
    pub show_grid: bool,
    /// View › Guides › Show Guides.
    pub show_guides: bool,
    /// View › Smart Guides: draw the alignment lines snapping found while dragging.
    pub smart_guides: bool,
    pub print_cut_marks: bool,
    /// Print & Cut: registration mark size and inset, and bleed.
    pub marks: print_marks::MarkSettings,
    /// View › Show Cut Border (on, as in Silhouette).
    pub show_cut_border: bool,
    /// View › Show Print Border.
    pub show_print_border: bool,
    /// View › Show Dimensions: the selection's width and height beside it.
    pub show_dimensions: bool,
    /// View › Outline View: hairlines only.
    pub outline_view: bool,
    /// Machine › Mat Preview: draw the cutting mat behind the page.
    pub mat_preview: bool,
    /// Panels › Starter Mode: only the everyday panels.
    pub starter_mode: bool,
    /// Send › My materials: saved cut settings.
    pub custom_materials: Vec<send_modes::CustomMaterial>,
    /// Page Setup › My sizes: media sizes saved under a name.
    pub media_presets: Vec<media_presets::MediaPreset>,
    /// The cutter model and material last used, restored at start (Silhouette remembers
    /// them).
    pub machine_model: Option<String>,
    pub media_id: Option<u16>,
    /// The cutting mat last used (`Mat::id`).
    pub mat_id: Option<String>,
    /// Preparation surface for offline export, independent of the direct cutter mat.
    pub preparation_surface: String,
    /// Text Style › Recently used font families, newest first.
    pub recent_fonts: Vec<String>,
    /// Spelling: the words the person added to the dictionary.
    pub spelling_words: Vec<String>,
    /// Page Setup › Constrain Media to Cutting Mat (Silhouette's default: on): the page is no
    /// larger than the mat's usable area.
    pub constrain_media: bool,
    /// Preferences › Defaults › Panel Mode (Silhouette's, Flexible by default).
    pub panel_mode: PanelMode,
    /// Preferences › Defaults › Cut to Edge of Page (Silhouette: off): the cut border is the
    /// page edge instead of 1.5 mm inside it.
    pub cut_to_page_edge: bool,
    /// Preferences › Defaults › Default Fill Style: the fill drawn shapes start with
    /// (`#rrggbb`); `None` is Silhouette's default, Outline Only.
    pub default_fill: Option<String>,
    /// The line colour drawn shapes start with; `None` keeps the default cut line.
    pub default_line: Option<String>,
    /// Preferences › Advanced › Packet Size in bytes; `None` is Auto (1000), as in Silhouette.
    pub packet_bytes: Option<usize>,
    /// Preferences › General › Print Resolution (Silhouette: 600 dpi).
    pub print_dpi: f64,
    /// Preferences › General › Show Print Preview (Silhouette: on).
    pub show_print_preview: bool,
    /// Page Setup › page colour (`#rrggbb`); paper white when `None`. View only.
    pub page_colour: Option<String>,
    /// Page Setup › Transparency, 0 (opaque) to 100 %. View only.
    pub page_transparency: f64,
    /// Page Setup › Grid Settings › Primary Lines and Secondary Lines colours (`#rrggbb`);
    /// `None` is the theme's grid colour.
    pub grid_primary: Option<String>,
    pub grid_secondary: Option<String>,
    /// Preferences › Import › DXF Open: Fit to Page (Silhouette's default) or As-is.
    pub dxf_fit_to_page: bool,
    /// Preferences › Import › Join lines into polylines (endpoints within 0.05 mm).
    pub import_join_lines: bool,
    /// Preferences › Import › PNG Autotrace: a PNG with transparency comes in with a cut
    /// line round its opaque area.
    pub png_autotrace: bool,
    /// Return to the Select tool after drawing a shape (else the tool stays, as by default).
    pub select_after_drawing: bool,
    /// Preferences › Tools: return to Select after drawing freehand (Silhouette: continue).
    pub select_after_freehand: bool,
    /// After using the Eraser (Silhouette: continue).
    pub select_after_eraser: bool,
    /// After using the Knife (Silhouette: continue).
    pub select_after_knife: bool,
    /// After a Zoom tool click (Silhouette: Choose Select).
    pub select_after_zoom: bool,
    /// When drag selecting: only shapes fully inside the box (Silhouette: touching).
    pub drag_select_inside: bool,
    /// Page Setup › Smart Snap only within media: off the page only the grid and guides snap.
    pub snap_within_media: bool,
    /// Panels › Graphic Styles: saved line/fill/operation sets.
    pub graphic_styles: Vec<graphic_styles::GraphicStyle>,
    /// Panels › Actions: recorded edit sequences.
    pub actions: Vec<actions::SavedAction>,
    /// Preferences › Units: what lengths are shown and typed in.
    pub length_unit: stencilcraft_ui_egui::LengthUnit,
    pub rail_columns: u8,
    pub link_aspect: bool,
    pub recent_files: Vec<String>,
    /// Sizes created from New Document, newest first (its Recent tab).
    pub recent_new: Vec<new_doc::RecentDoc>,
    /// File › New: presets the person saved (Save as Preset).
    pub saved_new: Vec<new_doc::RecentDoc>,
    /// UI language preference (`"auto"` matches the system locale; otherwise a BCP 47 tag).
    #[serde(default = "default_language")]
    pub language: String,
    /// Modifier that opens the operation popup on the Add Layer button (D-02).
    pub op_popup_modifier: OpPopupModifier,
    /// Import source styling as operation layers instead of keeping geometry untouched
    /// with non-binding hints (ADR 0001, GEO-03; default false).
    pub import_legacy_style_operations: bool,
    /// Bulk "new operation" actions over more shapes than this ask first
    /// ("Create N operations? Continue?") (D-07; default 10).
    pub bulk_confirm_threshold: u32,
    /// The profile library size above which the user is warned (default 1000).
    /// It never stops anything or drops a saved profile.
    pub profile_limit: usize,
    /// Operation profiles (OP-03), shared across documents. An operation is
    /// linked to a profile when its kind and settings match it.
    pub profiles: operations::Lenient<operations::Profile>,
    /// The tool+strategy registry the profiles share (OUT-07).
    pub definitions: operations::Lenient<operations::Definition>,
    /// The profile-model version written by the last save; 0 means legacy.
    #[serde(default)]
    pub profiles_version: u32,
    /// How strongly the canvas dims behind the G-code preview (0 = no dim, 0.7 = the
    /// slider's maximum).
    pub gcode_preview_dim: f32,
    /// Profile settings apply straight away, without the shape-count question.
    pub suppress_profile_apply_confirm: bool,
}

/// A profile Apply held behind the shape-count question: the settings to commit, how many
/// distinct shapes the linked operations carry, and whether the user silenced the question.
#[derive(Clone, Debug)]
pub struct PendingProfileApply {
    pub index: usize,
    pub settings: stencilcraft_doc::OperationSettings,
    pub shape_count: usize,
    pub remember: bool,
}

/// The current profile-model version (OUT-07: profiles carry definition ids).
const PROFILE_MODEL_VERSION: u32 = 2;

/// Brings the saved profiles and definitions up to date at startup. The registry and the
/// references are validated every time, not only when the stored version is old: the pass
/// changes nothing for valid data, and a current-version file can still hold a profile that
/// points at another kind's definition.
fn upgrade_profiles(prefs: &mut UserPrefs) -> operations::Migration {
    let migration = operations::migrate_profiles(&mut prefs.definitions, &mut prefs.profiles);
    prefs.profiles_version = PROFILE_MODEL_VERSION;
    migration
}

/// The seed library: one definition per base profile and the profiles using it.
fn default_profiles() -> (
    operations::Lenient<operations::Definition>,
    operations::Lenient<operations::Profile>,
) {
    let mut definitions = operations::Lenient::default();
    let mut profiles = operations::Lenient::default();
    for (id, kind, name, color) in operations::BASE_PROFILES {
        let Some((process, strategy)) = operations::pair_for_kind(kind) else {
            continue;
        };
        let definition =
            operations::ensure_definition(&mut definitions, &mut profiles, process, strategy);
        profiles.push(operations::Profile::new(id, definition, name, kind, color));
    }
    (definitions, profiles)
}

fn default_language() -> String {
    i18n::SYSTEM.to_string()
}

/// The keyboard modifier that turns an Add Layer click into the operation popup (D-02).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum OpPopupModifier {
    #[default]
    Shift,
    Alt,
    Control,
    Command,
}

impl OpPopupModifier {
    pub fn held(self, modifiers: egui::Modifiers) -> bool {
        match self {
            Self::Shift => modifiers.shift,
            Self::Alt => modifiers.alt,
            Self::Control => modifiers.ctrl,
            Self::Command => modifiers.command,
        }
    }
}

impl Default for UserPrefs {
    fn default() -> Self {
        let (definitions, profiles) = default_profiles();
        Self {
            dark_theme: true,
            show_rulers: true,
            show_grid: true,
            show_guides: true,
            smart_guides: true,
            print_cut_marks: false,
            marks: print_marks::MarkSettings::default(),
            show_cut_border: true,
            show_print_border: false,
            show_dimensions: true,
            outline_view: false,
            mat_preview: true,
            starter_mode: false,
            custom_materials: Vec::new(),
            media_presets: Vec::new(),
            machine_model: None,
            media_id: None,
            mat_id: None,
            preparation_surface: String::new(),
            recent_fonts: Vec::new(),
            spelling_words: Vec::new(),
            constrain_media: true,
            page_colour: None,
            page_transparency: 0.0,
            grid_primary: None,
            grid_secondary: None,
            panel_mode: PanelMode::Flexible,
            cut_to_page_edge: false,
            default_fill: None,
            default_line: None,
            print_dpi: 600.0,
            packet_bytes: None,
            show_print_preview: true,
            dxf_fit_to_page: true,
            import_join_lines: true,
            png_autotrace: true,
            select_after_drawing: false,
            select_after_freehand: false,
            select_after_eraser: false,
            select_after_knife: false,
            select_after_zoom: true,
            drag_select_inside: false,
            snap_within_media: false,
            graphic_styles: Vec::new(),
            actions: Vec::new(),
            length_unit: Default::default(),
            rail_columns: 1,
            link_aspect: false,
            recent_files: Vec::new(),
            recent_new: Vec::new(),
            saved_new: Vec::new(),
            language: default_language(),
            op_popup_modifier: OpPopupModifier::default(),
            import_legacy_style_operations: false,
            bulk_confirm_threshold: 10,
            profile_limit: operations::DEFAULT_PROFILE_LIMIT,
            profiles,
            definitions,
            profiles_version: PROFILE_MODEL_VERSION,
            gcode_preview_dim: 0.35,
            suppress_profile_apply_confirm: false,
        }
    }
}

/// Silhouette's Preferences › Defaults › Panel Mode: how opening a panel treats the others.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PanelMode {
    /// Panels open as tabs where they last were (the default).
    #[default]
    Flexible,
    /// Opening a panel closes the other panels of its group: one at a time.
    Single,
    /// A newly opened panel stacks under the one opened before it.
    Multiple,
}

#[cfg(not(target_arch = "wasm32"))]
impl Settings for UserPrefs {
    const APP_ID: &'static str = "stencilcraft";
    const SCHEMA_VERSION: u32 = 1;
    // The names the Windows portable zip ships, so `Location::Auto` keeps settings beside the exe.
    const PORTABLE_MARKERS: &'static [&'static str] = &[profile::PORTABLE_MARKER];
    const PORTABLE_DIR: &'static str = profile::PORTABLE_DATA_DIR;
}

/// The status-line warning for a tiled export that left `count` shapes partly or wholly
/// off the page, which tiling does not cover; `None` when nothing was left out.
pub(crate) fn tiling_past_page_warning(count: usize) -> Option<String> {
    (count > 0).then(|| {
        crate::i18n::t(
            "Warning: {count} shape(s) extend past the page and their parts outside it are on no sheet. Move them onto the page or enlarge it",
        )
        .replace("{count}", &count.to_string())
    })
}

/// An arrow key pressed alone or with Shift: unit direction `(dx, dy)` in screen axes and whether
/// Shift was held.
fn arrow_step(ctx: &egui::Context) -> Option<(f64, f64, bool)> {
    for (key, dx, dy) in [
        (Key::Left, -1.0, 0.0),
        (Key::Right, 1.0, 0.0),
        (Key::Up, 0.0, -1.0),
        (Key::Down, 0.0, 1.0),
    ] {
        for (mods, shift) in [(Mods::SHIFT, true), (Mods::NONE, false)] {
            if take_shortcut(ctx, mods, key) {
                return Some((dx, dy, shift));
            }
        }
    }
    None
}

/// Silhouette's Object › Replicate shortcuts other than Ctrl+Arrow (SS 5.0.556): Shift+Alt+Arrow
/// mirrors, Ctrl+Shift+F1/F2/F3/F5 rotates 1/2/3/5 copies, Ctrl+Shift/Alt+Right/Down makes a
/// row/column of three/four, Ctrl+Shift+F fills the page.
fn replicate_shortcut(ctx: &egui::Context) -> Option<panels::EditAction> {
    use panels::{EditAction as E, ScreenSide as S};
    use stencilcraft_engine::DistributionAxis as D;
    let table = [
        (SHIFT_ALT, Key::Left, E::Mirror(S::Left)),
        (SHIFT_ALT, Key::Right, E::Mirror(S::Right)),
        (SHIFT_ALT, Key::Up, E::Mirror(S::Above)),
        (SHIFT_ALT, Key::Down, E::Mirror(S::Below)),
        (CMD_SHIFT, Key::F1, E::RotatePreset(1)),
        (CMD_SHIFT, Key::F2, E::RotatePreset(2)),
        (CMD_SHIFT, Key::F3, E::RotatePreset(3)),
        (CMD_SHIFT, Key::F5, E::RotatePreset(5)),
        (CMD_SHIFT, Key::Right, E::ArrayOf(D::Horizontal, 3)),
        (CMD_ALT, Key::Right, E::ArrayOf(D::Horizontal, 4)),
        (CMD_SHIFT, Key::Down, E::ArrayOf(D::Vertical, 3)),
        (CMD_ALT, Key::Down, E::ArrayOf(D::Vertical, 4)),
        (CMD_SHIFT, Key::F, E::FillPage),
    ];
    table
        .into_iter()
        .find(|(mods, key, _)| take_shortcut(ctx, *mods, *key))
        .map(|(_, _, action)| action)
}

/// Takes this pass's Escape: from egui's input while one of the app's own widgets has focus,
/// else the window's Cancel, which the runtime routes Escape to.
pub(crate) fn take_escape(ctx: &egui::Context) -> bool {
    let egui_escape = take_shortcut(ctx, Mods::NONE, Key::Escape);
    egui_escape || framework::take_window_cancel(ctx)
}

/// Modifier keys that shape a drag-drawn box, read at release as in Silhouette Studio.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DragMods {
    /// Shift: equal width and height (square, circle, regular polygon).
    pub square: bool,
    /// Alt: the press point is the centre of the shape.
    pub from_centre: bool,
}

/// The one anchor a node drag moved, snapped as the node overlay snapped it before: an open end
/// dragged within `join_reach` of another open end lands on it (it joins on release), otherwise the
/// anchor snaps by the document's snap settings unless `off` (Ctrl/Cmd, a suspended snap). Its
/// handles move with it.
pub fn snap_moved_anchor(
    edited: &mut [EditSubpath],
    change: &PathEdit,
    doc: &stencilcraft_doc::Document,
    exclude: &[u64],
    join_reach: f64,
    off: bool,
    within_media: bool,
) {
    let PathEdit::MoveAnchors { anchors, .. } = change else {
        return;
    };
    let [moved] = anchors.as_slice() else {
        return;
    };
    let Some(at) = edited
        .get(moved.subpath)
        .and_then(|s| s.knots.get(moved.knot))
        .map(|k| k.anchor)
    else {
        return;
    };
    let join = stencilcraft_ui_egui::open_path_ends(edited)
        .contains(moved)
        .then(|| stencilcraft_ui_egui::open_end_near(edited, *moved, at, join_reach))
        .flatten()
        .and_then(|end| edited.get(end.subpath)?.knots.get(end.knot))
        .map(|k| k.anchor);
    let snapped = match join {
        Some(target) => target,
        None if off => return,
        None => snap_point_in(doc, at, exclude, within_media),
    };
    if let Some(knot) = edited
        .get_mut(moved.subpath)
        .and_then(|s| s.knots.get_mut(moved.knot))
    {
        let shift = snapped - knot.anchor;
        knot.anchor = snapped;
        knot.in_ctrl += shift;
        knot.out_ctrl += shift;
    }
}

/// The affine that maps the selection box's start `bounds` onto `state`'s quad (scale and
/// rotation; the box allows no skew or distortion). `None` for an empty or non-finite box.
pub fn box_affine(
    bounds: stencilcraft_geom::Rect,
    state: &craft_behavior::geometry::quad::BoxState,
) -> Option<craft_behavior::kurbo::Affine> {
    let (w, h) = (bounds.width(), bounds.height());
    if !(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0) {
        return None;
    }
    let [q0, q1, _, q3] = state.quad;
    let ux = (q1 - q0) / w;
    let uy = (q3 - q0) / h;
    let (a, b, c, d) = (ux.x, ux.y, uy.x, uy.y);
    let e = q0.x - a * bounds.x0 - c * bounds.y0;
    let f = q0.y - b * bounds.x0 - d * bounds.y0;
    let coeffs = [a, b, c, d, e, f];
    coeffs
        .iter()
        .all(|v| v.is_finite())
        .then(|| craft_behavior::kurbo::Affine::new(coeffs))
}

/// Paints `rows` (a label and a value each) beside the pointer at `at` for this pass: the value
/// readout of a canvas gesture.
pub fn pointer_readout(ui: &egui::Ui, at: egui::Pos2, rows: &[(&str, String)]) {
    let env = craft_ui::runtime::env::Env::of(ui);
    let rows: Vec<(craft_ui::runtime::env::Label, String)> = rows
        .iter()
        .map(|(label, value)| {
            (
                craft_ui::runtime::env::Label::from((*label).to_owned()),
                value.clone(),
            )
        })
        .collect();
    craft_ui::contract::ghost::readout(ui.ctx(), &env.view(), at, &rows);
}

/// The first guide of `before` that `after` moves, turns or removes, as a drag preview.
pub fn guide_change(
    before: &[craft_ui::canvas::Guide],
    after: &[craft_ui::canvas::Guide],
) -> Option<stencilcraft_ui_egui::GuidePreview> {
    before
        .iter()
        .find_map(|old| match after.iter().find(|g| g.key == old.key) {
            None => Some(stencilcraft_ui_egui::GuidePreview {
                key: old.key,
                along: old.along,
                at: None,
            }),
            Some(new) if new.along != old.along || new.position != old.position => {
                Some(stencilcraft_ui_egui::GuidePreview {
                    key: new.key,
                    along: new.along,
                    at: Some(new.position),
                })
            }
            Some(_) => None,
        })
}

/// The guide a drag in progress changes, as [`stencilcraft_ui_egui::canvas_guides`] previews
/// it: a moved, turned or removed document guide, else one being dragged out of a ruler (a key
/// `before` does not hold).
pub fn guide_drag(
    before: &[craft_ui::canvas::Guide],
    proposed: &[craft_ui::canvas::Guide],
) -> Option<stencilcraft_ui_egui::GuidePreview> {
    guide_change(before, proposed).or_else(|| {
        proposed
            .iter()
            .find(|g| !before.iter().any(|b| b.key == g.key))
            .map(|g| stencilcraft_ui_egui::GuidePreview {
                key: g.key,
                along: g.along,
                at: Some(g.position),
            })
    })
}

/// Longest group name, in characters.
const MAX_GROUP_NAME: usize = 120;

/// How near (screen points) the pointer must be to a selection box handle or a guide to be on it.
const CONTROL_REACH_PX: f32 = 10.0;
/// How far out from the box the rotate knob's stem may reach, in screen points.
const KNOB_REACH_PX: f32 = 60.0;

/// Whether `at` (screen) is on the selection box of `bounds` (millimetres): one of its eight
/// The four corners of an axis-aligned box, clockwise from the top left (millimetres).
fn box_corners(bounds: stencilcraft_geom::Rect) -> [stencilcraft_geom::Point; 4] {
    [
        stencilcraft_geom::Point::new(bounds.x0, bounds.y0),
        stencilcraft_geom::Point::new(bounds.x1, bounds.y0),
        stencilcraft_geom::Point::new(bounds.x1, bounds.y1),
        stencilcraft_geom::Point::new(bounds.x0, bounds.y1),
    ]
}

/// The placement a box quad gives an image: the unturned rectangle's origin, width, height and
/// clockwise turn in degrees. `None` when a side collapsed or the corners are not finite.
fn image_from_quad(quad: [stencilcraft_geom::Point; 4]) -> Option<(f64, f64, f64, f64, f64)> {
    let (q0, q1, _, q3) = (quad[0], quad[1], quad[2], quad[3]);
    let across = q1 - q0;
    let down = q3 - q0;
    let (width, height) = (across.hypot(), down.hypot());
    let centre = quad.iter().fold((0.0, 0.0), |(x, y), p| (x + p.x, y + p.y));
    let centre = stencilcraft_geom::Point::new(centre.0 / 4.0, centre.1 / 4.0);
    if !(width.is_finite() && height.is_finite() && centre.x.is_finite() && centre.y.is_finite())
        || width < 1e-9
        || height < 1e-9
    {
        return None;
    }
    let deg = across.y.atan2(across.x).to_degrees().rem_euclid(360.0);
    let deg = if deg > 180.0 { deg - 360.0 } else { deg };
    // The image turns about its centre, so the unturned rectangle's origin sits half a size
    // back from the box's centre.
    Some((
        centre.x - width / 2.0,
        centre.y - height / 2.0,
        width,
        height,
        deg,
    ))
}

/// Whether `at` (screen) is on one of the eight handles of the box `corners` (millimetres,
/// clockwise from the top left).
fn over_box_handles(
    view: &stencilcraft_ui_egui::View,
    corners: [stencilcraft_geom::Point; 4],
    at: egui::Pos2,
) -> bool {
    let corners = corners.map(|p| view.world_to_screen(p));
    let mids = [(0, 1), (1, 2), (2, 3), (3, 0)].map(|(a, b)| corners[a].lerp(corners[b], 0.5));
    corners
        .iter()
        .chain(&mids)
        .any(|p| p.distance(at) <= CONTROL_REACH_PX)
}

fn over_selection_box_part(
    view: &stencilcraft_ui_egui::View,
    bounds: stencilcraft_geom::Rect,
    at: egui::Pos2,
) -> bool {
    over_box_parts(view, box_corners(bounds), at)
}

/// Whether `at` (screen) is on a handle of the box with `corners` (world), or on its rotate knob.
/// A placed image's box is the same box, turned, so it passes its own corners.
fn over_box_parts(
    view: &stencilcraft_ui_egui::View,
    corners: [stencilcraft_geom::Point; 4],
    at: egui::Pos2,
) -> bool {
    if over_box_handles(view, corners, at) {
        return true;
    }
    let corners = corners.map(|p| view.world_to_screen(p));
    let mids = [(0, 1), (1, 2), (2, 3), (3, 0)].map(|(a, b)| corners[a].lerp(corners[b], 0.5));
    // Silhouette's rotate knob: on a stem out from the middle of the top side (the bottom side
    // when there is no room above). The stem's whole reach counts, whatever the theme's length.
    let centre = corners[0].lerp(corners[2], 0.5);
    let on_stem = |mid: egui::Pos2| {
        let out = (mid - centre).normalized();
        let end = mid + out * KNOB_REACH_PX;
        let along = (at - mid).dot(out).clamp(0.0, KNOB_REACH_PX);
        (mid + out * along).distance(at) <= CONTROL_REACH_PX + 2.0 && (end - mid).length() > 0.0
    };
    on_stem(mids[0]) || on_stem(mids[2])
}

/// Whether `at` (screen) is on one of `guides`.
fn over_guide_line(
    view: &stencilcraft_ui_egui::View,
    guides: &[stencilcraft_doc::Guide],
    at: egui::Pos2,
) -> bool {
    guides.iter().any(|guide| {
        let (a, b) = match guide.axis {
            stencilcraft_doc::GuideAxis::Vertical => (
                stencilcraft_geom::Point::new(guide.position_mm, 0.0),
                stencilcraft_geom::Point::new(guide.position_mm, 1.0),
            ),
            stencilcraft_doc::GuideAxis::Horizontal => (
                stencilcraft_geom::Point::new(0.0, guide.position_mm),
                stencilcraft_geom::Point::new(1.0, guide.position_mm),
            ),
        };
        let (a, b) = (view.world_to_screen(a), view.world_to_screen(b));
        let dir = b - a;
        let len = dir.length();
        len > f32::EPSILON
            && ((at - a).x * dir.y - (at - a).y * dir.x).abs() / len <= CONTROL_REACH_PX / 2.0
    })
}

/// `p` snapped by the document's snap settings, ignoring shapes `exclude` (a dragged node
/// must not snap to its own shape's bounds). `p` itself when nothing is in reach.
pub fn snap_point_in(
    doc: &stencilcraft_doc::Document,
    p: stencilcraft_geom::Point,
    exclude: &[u64],
    within_media: bool,
) -> stencilcraft_geom::Point {
    let snap = &doc.snap;
    if !(snap.grid || snap.guides || snap.objects || snap.points) {
        return p;
    }
    let query = stencilcraft_engine::document::SnapQuery {
        x: p.x,
        y: p.y,
        width: 0.0,
        height: 0.0,
        exclude: exclude.to_vec(),
        tolerance_mm: None,
        within_media,
    };
    match stencilcraft_engine::document::snap(doc, &query) {
        Ok(r) if r.x.is_finite() && r.y.is_finite() => stencilcraft_geom::Point::new(r.x, r.y),
        _ => p,
    }
}

impl From<Mods> for DragMods {
    fn from(modifiers: Mods) -> Self {
        Self {
            square: modifiers.shift,
            from_centre: modifiers.alt,
        }
    }
}

/// Where the Line tool's line ends: Shift (`mods.square`) snaps its angle to the nearest 45°
/// step, keeping its length, as Silhouette Studio does.
pub fn line_end(
    start: stencilcraft_geom::Point,
    end: stencilcraft_geom::Point,
    mods: DragMods,
) -> stencilcraft_geom::Point {
    let run = end - start;
    if !mods.square || run.hypot() == 0.0 {
        return end;
    }
    let step = std::f64::consts::FRAC_PI_4;
    let angle = (run.y.atan2(run.x) / step).round() * step;
    start + stencilcraft_geom::Vec2::from_angle(angle) * run.hypot()
}

/// The box a shape tool draws from a press at `start` dragged to `end`.
pub fn drag_box(
    start: stencilcraft_geom::Point,
    end: stencilcraft_geom::Point,
    mods: DragMods,
) -> stencilcraft_geom::Rect {
    let (mut dx, mut dy) = (end.x - start.x, end.y - start.y);
    if mods.square {
        let side = dx.abs().max(dy.abs());
        dx = side.copysign(dx);
        dy = side.copysign(dy);
    }
    if mods.from_centre {
        stencilcraft_geom::Rect::new(
            start.x - dx.abs(),
            start.y - dy.abs(),
            start.x + dx.abs(),
            start.y + dy.abs(),
        )
    } else {
        stencilcraft_geom::Rect::from_points(
            start,
            stencilcraft_geom::Point::new(start.x + dx, start.y + dy),
        )
    }
}

/// Interactive canvas tools in the left `ToolRail`.
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    Hash,
    craft_ui::contract::MemoProps,
    craft_ui::contract::PlainData,
)]
pub enum ActiveTool {
    #[default]
    Select,
    DirectSelect,
    ConvertPoint,
    BoxSelect,
    LassoSelect,
    Pen,
    Line,
    Polyline,
    Curve,
    Arc,
    Freehand,
    SmoothFreehand,
    Knife,
    Eraser,
    Rect,
    RoundedRect,
    Ellipse,
    Polygon,
    Star,
    Text,
    TraceImage,
    Hand,
    Zoom,
    /// Measure: drag a line to read its length and angle.
    Measure,
}

impl ActiveTool {
    /// Stable app-scope command id for use by the framework's tool surfaces.
    pub fn command_id(self) -> &'static str {
        match self {
            Self::Select => "stencilcraft.tool.select",
            Self::DirectSelect => "stencilcraft.tool.direct-select",
            Self::ConvertPoint => "stencilcraft.tool.convert-point",
            Self::BoxSelect => "stencilcraft.tool.box-select",
            Self::LassoSelect => "stencilcraft.tool.lasso-select",
            Self::Pen => "stencilcraft.tool.pen",
            Self::Line => "stencilcraft.tool.line",
            Self::Polyline => "stencilcraft.tool.polyline",
            Self::Curve => "stencilcraft.tool.curve",
            Self::Arc => "stencilcraft.tool.arc",
            Self::Freehand => "stencilcraft.tool.freehand",
            Self::SmoothFreehand => "stencilcraft.tool.smooth-freehand",
            Self::Knife => "stencilcraft.tool.knife",
            Self::Eraser => "stencilcraft.tool.eraser",
            Self::Rect => "stencilcraft.tool.rect",
            Self::RoundedRect => "stencilcraft.tool.rounded-rect",
            Self::Ellipse => "stencilcraft.tool.ellipse",
            Self::Polygon => "stencilcraft.tool.polygon",
            Self::Star => "stencilcraft.tool.star",
            Self::Text => "stencilcraft.tool.text",
            Self::TraceImage => "stencilcraft.tool.trace-image",
            Self::Hand => "stencilcraft.tool.hand",
            Self::Zoom => "stencilcraft.tool.zoom",
            Self::Measure => "stencilcraft.tool.measure",
        }
    }

    pub fn from_command_id(id: &str) -> Option<Self> {
        match id {
            "stencilcraft.tool.select" => Some(Self::Select),
            "stencilcraft.tool.direct-select" => Some(Self::DirectSelect),
            "stencilcraft.tool.convert-point" => Some(Self::ConvertPoint),
            "stencilcraft.tool.box-select" => Some(Self::BoxSelect),
            "stencilcraft.tool.lasso-select" => Some(Self::LassoSelect),
            "stencilcraft.tool.pen" => Some(Self::Pen),
            "stencilcraft.tool.line" => Some(Self::Line),
            "stencilcraft.tool.polyline" => Some(Self::Polyline),
            "stencilcraft.tool.curve" => Some(Self::Curve),
            "stencilcraft.tool.arc" => Some(Self::Arc),
            "stencilcraft.tool.freehand" => Some(Self::Freehand),
            "stencilcraft.tool.smooth-freehand" => Some(Self::SmoothFreehand),
            "stencilcraft.tool.knife" => Some(Self::Knife),
            "stencilcraft.tool.eraser" => Some(Self::Eraser),
            "stencilcraft.tool.rect" => Some(Self::Rect),
            "stencilcraft.tool.rounded-rect" => Some(Self::RoundedRect),
            "stencilcraft.tool.ellipse" => Some(Self::Ellipse),
            "stencilcraft.tool.polygon" => Some(Self::Polygon),
            "stencilcraft.tool.star" => Some(Self::Star),
            "stencilcraft.tool.text" => Some(Self::Text),
            "stencilcraft.tool.trace-image" => Some(Self::TraceImage),
            "stencilcraft.tool.hand" => Some(Self::Hand),
            "stencilcraft.tool.zoom" => Some(Self::Zoom),
            "stencilcraft.tool.measure" => Some(Self::Measure),
            _ => None,
        }
    }

    pub fn icon(self) -> IconId {
        IconId::new(self.icon_name())
    }

    /// The tool's icon in the pin's icon registry.
    pub fn icon_name(self) -> &'static str {
        match self {
            Self::Select => "pointer",
            Self::DirectSelect => "direct_select",
            Self::ConvertPoint => "convert_point",
            Self::BoxSelect => "marquee_rect",
            Self::LassoSelect => "lasso",
            Self::Pen => "pen_tool",
            Self::Line => "slash",
            Self::Polyline => "route_elbow",
            Self::Curve => "spline",
            Self::Arc => "route_curved",
            Self::Freehand => "pencil",
            Self::SmoothFreehand => "brush",
            Self::Knife => "slice_knife",
            Self::Eraser => "eraser",
            Self::Rect => "square",
            Self::RoundedRect => "frame_placeholder",
            Self::Ellipse => "circle",
            Self::Polygon => "pentagon",
            Self::Star => "star",
            Self::Text => "text",
            Self::TraceImage => "image",
            Self::Hand => "hand",
            Self::Zoom => "zoom_in",
            Self::Measure => "ruler",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Select => "Select",
            Self::DirectSelect => "Direct Select",
            Self::ConvertPoint => "Convert Point",
            Self::BoxSelect => "Box Select",
            Self::LassoSelect => "Lasso Select",
            Self::Pen => "Pen",
            Self::Line => "Line",
            Self::Polyline => "Polyline",
            Self::Curve => "Curve",
            Self::Arc => "Arc",
            Self::Freehand => "Freehand",
            Self::SmoothFreehand => "Smooth Freehand",
            Self::Knife => "Knife",
            Self::Eraser => "Eraser",
            Self::Rect => "Rectangle",
            Self::RoundedRect => "Rounded Rectangle",
            Self::Ellipse => "Ellipse",
            Self::Polygon => "Polygon",
            Self::Star => "Star",
            Self::Text => "Text",
            Self::TraceImage => "Trace Image",
            Self::Hand => "Hand",
            Self::Zoom => "Zoom",
            Self::Measure => "Measure",
        }
    }

    /// The click-to-place tools (Silhouette's Polyline and Curved Shape tools).
    pub fn click_kind(self) -> Option<click_draw::ClickKind> {
        match self {
            Self::Polyline => Some(click_draw::ClickKind::Polyline),
            Self::Curve => Some(click_draw::ClickKind::Curve),
            _ => None,
        }
    }

    pub fn is_shape_creator(self) -> bool {
        matches!(
            self,
            Self::Line
                | Self::Rect
                | Self::RoundedRect
                | Self::Ellipse
                | Self::Polygon
                | Self::Star
        )
    }
}

/// The app's tool groups and command metadata, independent of the rail widget.
type ToolSpec = (ActiveTool, &'static str, Option<&'static str>);

pub(crate) const TOOL_GROUPS: &[(u32, &[ToolSpec])] = &[
    (
        0,
        &[
            (ActiveTool::Select, "Select", Some("V")),
            (ActiveTool::DirectSelect, "Direct Select (Nodes)", Some("A")),
            (ActiveTool::ConvertPoint, "Convert Anchor Point", Some("X")),
        ],
    ),
    (
        1,
        &[
            (ActiveTool::BoxSelect, "Box Select", Some("M")),
            (ActiveTool::LassoSelect, "Lasso Select", Some("L")),
        ],
    ),
    (
        2,
        &[
            (ActiveTool::Pen, "Pen (Draw Path)", Some("P")),
            (ActiveTool::Line, "Line", Some("\\")),
            (ActiveTool::Polyline, "Polyline", None),
            (ActiveTool::Curve, "Curve", None),
            (ActiveTool::Arc, "Arc", None),
        ],
    ),
    (
        3,
        &[
            (ActiveTool::Rect, "Rectangle", Some("R")),
            (ActiveTool::RoundedRect, "Rounded Rectangle", Some("U")),
            (ActiveTool::Ellipse, "Ellipse", Some("O")),
            (ActiveTool::Polygon, "Polygon", Some("G")),
            (ActiveTool::Star, "Star", Some("S")),
        ],
    ),
    (
        7,
        &[
            (ActiveTool::Freehand, "Freehand", Some("N")),
            (ActiveTool::SmoothFreehand, "Smooth Freehand", None),
        ],
    ),
    (8, &[(ActiveTool::Eraser, "Eraser", Some("E"))]),
    (9, &[(ActiveTool::Knife, "Knife", Some("K"))]),
    (4, &[(ActiveTool::Text, "Text Lettering", Some("T"))]),
    (
        5,
        &[(ActiveTool::TraceImage, "Trace Image Silhouette", Some("I"))],
    ),
    (
        6,
        &[
            (ActiveTool::Hand, "Hand (Pan)", Some("H")),
            (ActiveTool::Zoom, "Zoom", Some("Z")),
        ],
    ),
    (10, &[(ActiveTool::Measure, "Measure", None)]),
];

fn build_tool_slots() -> Vec<ToolSlot<ActiveTool>> {
    TOOL_GROUPS
        .iter()
        .map(|(slot, tools)| {
            ToolSlot::new(
                *slot,
                tools
                    .iter()
                    .map(|(tool, _, _)| RailTool::new(*tool, tool.command_id()))
                    .collect(),
            )
        })
        .collect()
}

/// Menu items in the integrated window title bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TopMenuAction {
    NewDoc,
    NewFromTemplate,
    OpenDoc,
    OpenRecent(usize),
    ActivateTab(u64),
    /// The title bar's Home: the start screen, or back to the design.
    ToggleHome,
    SaveDoc,
    SaveAsDoc,
    SaveCopyDoc,
    RevertDoc,
    ImportSvg,
    ImportImage,
    ExportSvg,
    ExportPrintCutSvg,
    ExportDxf,
    ExportGcode,
    ExportTiledSvg,
    Undo,
    Redo,
    Duplicate,
    Cut,
    Copy,
    Paste(stencilcraft_engine::document::PasteMode),
    Arrange(stencilcraft_engine::document::ArrangeOrder),
    Group,
    Ungroup,
    FitImageToBoard,
    Delete,
    SelectAll,
    Deselect,
    Reselect,
    Pathfinder(BooleanOperation),
    Align(Alignment),
    Distribute(DistributionAxis),
    DistributeAnchors(DistributionAnchor),
    /// Rotate the selection by whole degrees (positive is clockwise on screen).
    RotateBy(i16),
    /// Mirror the selection in place: `Horizontal` swaps left and right.
    Flip(DistributionAxis),
    /// Align the selection to the last-selected shape, which stays still.
    AlignToKey(Alignment),
    TransformAgain,
    CenterToPage,
    SetStyle(CutStyle),
    PlaceText,
    EditText,
    ToggleTextBold,
    ToggleTextItalic,
    UseRecentFont(usize),
    InsertGlyph(char),
    /// Type › Change Case: convert letter case of selected live text shapes.
    TextChangeCase(stencilcraft_engine::text::TextCase),
    /// Type › Create Outlines: selected text becomes plain paths.
    TextToOutlines,
    /// Type › Ungroup to Letters: each selected text splits into one text per letter.
    TextUngroupLetters,
    /// Select › Next Object Above/Below: step the selection through the stacking order.
    SelectNextObject {
        above: bool,
    },
    SelectInverse,
    SelectMatching(selection_menu::SelectionMatch),
    SelectSameStyle,
    SelectSameLayer,
    ShowDesign,
    ShowSend,
    ShowPanel(WorkspacePanel),
    DirectSelectTool,
    DryRun,
    Quit,
    /// A planned item with no command yet; its menu row is disabled.
    NotYet,
    /// Replicate, offset, path and lock/hide actions (`panels.rs`).
    Edit(panels::EditAction),
    FitView,
    CenterView,
    ActualSize,
    ZoomIn,
    ZoomOut,
    /// View › Zoom › Selection: fit the selection's bounds.
    ZoomSelection,
    /// View › Zoom presets: 100 is one screen point per millimetre, as the status bar shows.
    ZoomPercent(u16),
    /// View › Rotate Page: clockwise quarter turns of the view (0–3).
    RotateView(u8),
    ToggleRulers,
    ToggleGrid,
    ToggleSnapGrid,
    ToggleSmartSnapping,
    ToggleSnapPoint,
    ToggleSmartGuides,
    ToggleShowGuides,
    ToggleLockGuides,
    MakeGuides,
    ReleaseGuides,
    ClearGuides,
    ToggleKerfPreview,
    /// Window › G-code Preview: open or close the live preview panel and its overlay.
    ToggleGcodePreview,
    /// File › Import › DXF/CDR/CMX/PLT/PDF/AI-EPS.
    ImportVector(file_menu::ImportKind),
    /// File › Mail Merge…: fill the document from a CSV file.
    MailMerge,
    /// File › Export › PDF/PNG/JPEG.
    Export(file_menu::ExportKind),
    SaveSelectionAs,
    ExportSelection,
    /// Machine › Connect / Rescan, Test Cut and Cut (run from the Send tab).
    Machine(machine_menu::MachineAction),
    /// Machine › Mat Preview and Mirror on Mat.
    ToggleMatPreview,
    /// Object › Distort › Free Distort (1 × 1) and Effect › Lattice (a grid).
    BeginDistort {
        rows: u32,
        columns: u32,
    },
    /// Machine › Send Mode.
    SetSendMode(send_modes::SendMode),
    /// Machine › Cancel: stop a send before its next job.
    CancelSend,
    /// Panels › Starter Mode.
    ToggleStarterMode,
    ToggleMirror,
    /// Machine › Load Type: on a mat (`true`) or without one.
    LoadOnMat(bool),
    /// Type › Type on a Path / Curve Text.
    TypeOnPath,
    CurveText,
    /// File › Print: the page as a PDF in the system viewer.
    Print,
    /// File › Close Tab: back to a new, empty document (asking before discarding changes).
    CloseDoc,
    /// File › Close All: close every open tab (asking once before discarding changes).
    CloseAllDocs,
    /// Object › Arrange › Send to Layer.
    SendToLayer(usize),
    /// Object › Attach / Detach.
    ToggleAttach,
    /// Object › Flatten.
    Flatten,
    /// Object › Clipping Mask › Make / Release.
    ClipMake,
    ClipRelease,
    /// Object › Combine (live), with its operation.
    LiveCombine(stencilcraft_doc::CombineOp),
    /// Object › Combine › Uncombine.
    Uncombine,
    /// An Effect menu item: the Effects panel on that effect.
    OpenEffect(effects::EffectMenu),
    /// Effect › Apply Last Effect.
    ApplyLastEffect,
    ToggleOutlineView,
    ToggleCutBorder,
    TogglePrintBorder,
    ToggleDimensions,
    TogglePrintCutMarks,
    ResetWorkspace,
    SetTheme(stencilcraft_ui_egui::ColorTheme),
    HelpManual,
    HelpCheatsheet,
    HelpFileCompatibility,
    HelpAbout,
    /// Object › Create Trim Marks: corner crop lines around the selection.
    CreateTrimMarks,
    /// Object › Path › Split Into Grid…: open the Split Into Grid dialog.
    OpenSplitIntoGrid,
    /// Type › Smart Punctuation…: open the Smart Punctuation dialog.
    OpenSmartPunctuation,
    /// File › Show in Folder: reveal the active document in the OS file manager.
    ShowInFolder,
    /// File › File Info…: read-only document metadata and counts.
    FileInfo,
    /// Edit › Edit Custom Dictionary…: view and edit learned spelling words.
    EditCustomDictionary,
    /// Edit › Keyboard Shortcuts…: searchable reference of active menu shortcuts.
    KeyboardShortcuts,
    /// Select › Update Selection: replace the active saved selection with the current shapes.
    UpdateSelection,
    /// View › Presentation Mode: hide panels, tool rail, options and status bars for canvas review.
    TogglePresentationMode,
    /// View › Screen Mode › Normal / Full Screen.
    SetScreenMode(bool),
    /// Type › Spelling…: the Check Spelling dialog.
    CheckSpelling,
    /// Edit › Find and Replace…: the shared Find and Replace dialog.
    FindAndReplace,
    /// Edit › Find Next: step to the next live-text match.
    FindNext,
}

fn apply_edit<T: Clone>(
    value: &mut T,
    before: &mut Option<T>,
    events: &craft_behavior::EditEvents<T>,
) -> bool {
    let mut changed = false;
    for event in events.iter() {
        match event {
            EditEvent::Begin { .. } => *before = Some(value.clone()),
            EditEvent::Update { value: next, .. } => {
                *value = next.clone();
                changed = true;
            }
            EditEvent::Set { after, .. } | EditEvent::Commit { after, .. } => {
                *value = after.clone();
                *before = None;
                changed = true;
            }
            EditEvent::Cancel { reason, .. } => {
                // The old `External` (the app changed the value) is the pin's document-moved reasons.
                if !reason.document_moved()
                    && let Some(original) = before.take()
                {
                    *value = original;
                    changed = true;
                }
                *before = None;
            }
            _ => {}
        }
    }
    changed
}

/// The value a number field's events propose this pass (Update, Commit or Set), as the old field's
/// `event.value()`; `None` for an empty or non-finite one.
fn live_number(events: &craft_behavior::EditEvents<Option<f64>>) -> Option<f64> {
    events.value().copied().flatten().filter(|v| v.is_finite())
}

/// The value a number field committed or set this pass; `None` for an empty or non-finite one.
fn committed_number(events: &craft_behavior::EditEvents<Option<f64>>) -> Option<f64> {
    events
        .committed()
        .copied()
        .flatten()
        .filter(|v| v.is_finite())
}

/// Display label for a media preset index (parallel to `MEDIA_PRESETS`).
fn media_label(index: usize) -> String {
    match stencilcraft_machine::MEDIA_PRESETS.get(index) {
        Some(m) => format!("{} (ID {})", m.name, m.id),
        None => "Custom (ID 300)".to_string(),
    }
}

/// Mat chooser entries: (device mat, label).
pub const MAT_CHOICES: &[(stencilcraft_machine::Mat, &str)] = &[
    (stencilcraft_machine::Mat::None, "no mat"),
    (
        stencilcraft_machine::Mat::Cameo12x12,
        "12 × 12 in (305 × 305 mm)",
    ),
    (
        stencilcraft_machine::Mat::Cameo12x24,
        "12 × 24 in (305 × 610 mm)",
    ),
    (
        stencilcraft_machine::Mat::Portrait8x12,
        "Portrait, 8 × 12 in (203 × 305 mm)",
    ),
    (
        stencilcraft_machine::Mat::CameoPlus15x15,
        "Plus, 15 × 15 in (381 × 381 mm)",
    ),
    (
        stencilcraft_machine::Mat::CameoPro24x24,
        "Pro, 24 × 24 in (610 × 610 mm)",
    ),
    (
        stencilcraft_machine::Mat::Portrait8_5x12,
        "Portrait, 8.5 × 12 in (216 × 305 mm)",
    ),
];

fn mat_supported(
    caps: Option<&stencilcraft_machine::Capabilities>,
    mat: stencilcraft_machine::Mat,
) -> bool {
    mat == stencilcraft_machine::Mat::None
        || caps.is_some_and(|c| {
            c.stock_surface == stencilcraft_machine::StockSurface::RollerCarrier
                && c.mats.contains(&mat)
        })
}

pub fn mat_label(mat: stencilcraft_machine::Mat) -> &'static str {
    MAT_CHOICES
        .iter()
        .find(|(m, _)| *m == mat)
        .map(|(_, label)| *label)
        .unwrap_or("no mat")
}

/// The canvas backdrop for the currently selected mat.
pub fn mat_backdrop(mat: stencilcraft_machine::Mat) -> stencilcraft_ui_egui::MatBackdrop {
    let (down, right) = mat.extent_mm();
    stencilcraft_ui_egui::MatBackdrop {
        width_mm: right,
        height_mm: down,
        label: mat_label(mat).to_string(),
    }
}

/// Flatten every visible shape into machine paths (document mm coordinates:
/// x right, y down), closing closed polylines. Applies kerf compensation when enabled.
fn machine_paths(doc: &stencilcraft_doc::Document) -> Vec<Vec<(f64, f64)>> {
    let working = stencilcraft_kerf::apply_for_export(doc, &Default::default())
        .unwrap_or(std::borrow::Cow::Borrowed(doc));
    let doc = working.as_ref();
    let mut paths = Vec::new();
    for layer in &doc.layers {
        if !layer.visible {
            continue;
        }
        for shape in layer.members.iter().filter_map(|id| doc.get_shape(*id)) {
            for pl in stencilcraft_geom::path_to_polylines(
                &shape.path,
                stencilcraft_geom::DEFAULT_FLATTEN_STEPS,
            ) {
                if pl.points.len() < 2 {
                    continue;
                }
                let mut path: Vec<(f64, f64)> = pl.points.iter().map(|p| (p.x, p.y)).collect();
                if pl.closed
                    && let Some(first) = pl.points.first()
                {
                    path.push((first.x, first.y));
                }
                paths.push(path);
            }
        }
    }
    paths
}

fn print_usage() {
    println!("stencilcraft — desktop app");
    println!(
        "usage: stencilcraft [--control PORT [--control-token TOKEN | --control-token-file PATH]] [FILE.{}]",
        stencilcraft_doc::FORMAT_EXTENSION
    );
}

fn early_help_query(argv: &[std::ffi::OsString]) -> bool {
    matches!(argv, [only] if matches!(only.to_str(), Some("--help" | "-h")))
}

/// Preserves the Launcher's `--` separator when forwarding arguments to `parse_cli_args`.
fn forwarded_args(launch: &launch_profile::Launch) -> Vec<std::ffi::OsString> {
    launch.passthrough_args_with_launcher_separator()
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, PartialEq, Eq)]
enum CliAction {
    Help,
    Run {
        control_port: Option<u16>,
        /// `--control-token` / `--control-token-file`, before the environment is read.
        control_auth: craft_automation::args::ControlOptions,
        open_path: Option<String>,
    },
}

#[cfg(not(target_arch = "wasm32"))]
fn parse_cli_args(args: &[std::ffi::OsString], nightly: bool) -> Result<CliAction, String> {
    let mut control_port: Option<u16> = None;
    let mut control_auth = craft_automation::args::ControlOptions::default();
    let mut open_path: Option<String> = None;
    let mut iter = args.iter();
    let mut files_only = false;
    while let Some(arg) = iter.next() {
        if files_only {
            if arg == "--" {
                continue;
            }
            if !nightly || open_path.is_none() {
                open_path = Some(arg.to_string_lossy().into_owned());
            }
            continue;
        }
        match arg.to_str() {
            Some("--") => files_only = true,
            Some("--control") => {
                let port = iter
                    .next()
                    .ok_or_else(|| "--control needs a port".to_string())?;
                control_port = Some(
                    port.to_string_lossy()
                        .parse()
                        .map_err(|_| "--control needs a numeric port".to_string())?,
                );
            }
            Some("-h" | "--help") => return Ok(CliAction::Help),
            Some(flag) if flag.starts_with("--control-token") => {
                let mut rest = iter.by_ref().map_while(|v| v.to_str().map(str::to_owned));
                if !control_auth
                    .take_flag(flag, &mut rest)
                    .map_err(|e| e.to_string())?
                {
                    return Err(format!("unknown option {flag}"));
                }
            }
            _ => {
                if !nightly || open_path.is_none() {
                    open_path = Some(arg.to_string_lossy().into_owned());
                }
            }
        }
    }
    if nightly && control_port.is_some() {
        return Err("StencilCraft Nightly does not open the automation control server".into());
    }
    Ok(CliAction::Run {
        control_port,
        control_auth,
        open_path,
    })
}

/// Export the document as G-code with `settings`, returning the text and any warnings
/// (skipped operations, clamped passes). The single desktop call site for `export_report`.
pub(crate) fn export_gcode_text(
    doc: &stencilcraft_doc::Document,
    settings: &stencilcraft_gcode::GcodeSettings,
) -> Result<stencilcraft_gcode::GcodeReport, stencilcraft_gcode::GcodeError> {
    let working = stencilcraft_kerf::apply_for_export(doc, &Default::default())
        .map_err(|e| stencilcraft_gcode::GcodeError::Invalid(e.to_string()))?;
    stencilcraft_gcode::export_report(&working, settings)
}

/// The G-code settings the desktop exports and previews with: the CLI's defaults, since the
/// desktop has no G-code profile controls yet. The export menu and the preview both call this,
/// so what is previewed is what is exported.
pub(crate) fn desktop_gcode_settings() -> stencilcraft_gcode::GcodeSettings {
    stencilcraft_gcode::GcodeSettings::default()
}

/// The status line for a successful export: the base message plus a warning count and the first
/// warning when there are any (English only, AGENTS 16).
fn export_status(base: &str, warnings: &[String]) -> String {
    match warnings {
        [] => base.to_string(),
        [first] => format!("{base} (1 warning: {first})"),
        [first, ..] => format!("{base} ({} warnings; first: {first})", warnings.len()),
    }
}

/// Resolves and validates the desktop control token when `--control PORT` is enabled.
/// Uses the supplied token or token file (from CLI flags or `STENCILCRAFT_CONTROL_TOKEN[_FILE]`),
/// or generates a fresh token and logs the startup notice to stderr.
#[cfg(not(target_arch = "wasm32"))]
fn resolve_control_token(
    control_port: Option<u16>,
    control_auth: craft_automation::args::ControlOptions,
) -> Result<Option<String>, String> {
    let Some(port) = control_port else {
        return Ok(None);
    };
    let names = craft_automation::args::EnvNames::for_app("STENCILCRAFT");
    let mut options = craft_automation::args::ControlOptions::resolve_tokens(control_auth, &names)
        .map_err(|e| e.to_string())?;
    options.port = Some(port);
    options
        .check(&craft_automation::args::FlagNames::default(), &names)
        .map_err(|e| e.to_string())?;
    let token = options.server_token().map_err(|e| e.to_string())?;
    eprintln!("stencilcraft: {}", options.token_notice(&token));
    Ok(Some(token))
}

#[cfg(not(target_arch = "wasm32"))]
fn main() -> Result<(), String> {
    let argv: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    // Plain `--version` or `--help` are answered before logging, root validation, or any window.
    if build_flavor::version_query(&argv) {
        println!(
            "{}",
            build_flavor::version_line(
                build_flavor::COMPILED,
                build_flavor::STABLE_VERSION_LINE,
                build_flavor::VERSION,
            )
        );
        return Ok(());
    }
    if early_help_query(&argv) {
        print_usage();
        return Ok(());
    }

    #[cfg(windows)]
    let interactive = launch_profile::is_interactive(
        &argv,
        std::env::var_os("STENCILCRAFT_NO_STARTUP_DIALOG").as_deref()
            == Some(std::ffi::OsStr::new("1")),
    );
    let launch = launch_profile::prepare_launch(build_flavor::COMPILED, argv).map_err(|error| {
        eprintln!("StencilCraft launch profile: {error}");
        // The Windows release executable has no console for an Explorer launch.
        #[cfg(windows)]
        if interactive {
            i18n::set_current(i18n::resolve(i18n::SYSTEM));
            let _ = rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Error)
                .set_title(i18n::t("StencilCraft cannot start"))
                .set_description(launch_profile::failure_message(&error))
                .set_buttons(rfd::MessageButtons::Ok)
                .show();
        }
        error.to_string()
    })?;
    if launch.is_version_query() {
        println!(
            "{}",
            build_flavor::version_line(
                build_flavor::COMPILED,
                build_flavor::STABLE_VERSION_LINE,
                build_flavor::VERSION,
            )
        );
        return Ok(());
    }
    let nightly = launch.profile.is_nightly();

    let (control_port, control_auth, open_path) =
        match parse_cli_args(&forwarded_args(&launch), nightly)? {
            CliAction::Help => {
                print_usage();
                return Ok(());
            }
            CliAction::Run {
                control_port,
                control_auth,
                open_path,
            } => (control_port, control_auth, open_path),
        };
    // The control socket takes commands that read and write files and drive the cutter, so it
    // always has a token: the one given (flag or STENCILCRAFT_CONTROL_TOKEN[_FILE]) or a fresh one.
    let control = resolve_control_token(control_port, control_auth)?;

    let mut session = nightly_session::shared();
    let mut previous_unclean = false;
    if nightly {
        match nightly_session::Session::begin_with_health(
            launch_profile::current().root(),
            build_flavor::VERSION,
            option_env!("STENCILCRAFT_NIGHTLY_COMMIT"),
        ) {
            Ok((watch, unavailable)) => {
                previous_unclean = watch
                    .as_ref()
                    .is_some_and(nightly_session::Session::previous_unclean);
                if unavailable {
                    log::warn!("another StencilCraft Nightly holds this profile's session record");
                }
                session = nightly_session::shared_with(watch);
            }
            Err(error) => {
                log::warn!("Nightly session state unavailable: {error}");
            }
        }
    }

    let decision = craft_window::policy::decide_for(
        craft_window::Prefix::new("STENCILCRAFT"),
        craft_window::policy::Backend::from_env(),
        craft_window::policy::TitleBarPref::Integrated,
    );

    let app_title = if nightly {
        "StencilCraft Nightly"
    } else {
        "StencilCraft"
    };
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1120.0, 760.0])
        .with_title(app_title);

    if let Ok(rgba) = craft_raster_codecs::common::decode_rgba(
        APP_ICON_PNG,
        craft_raster_codecs::common::DecodeLimits::default(),
    ) {
        let (w, h) = rgba.dimensions();
        viewport = viewport.with_icon(egui::IconData {
            rgba: rgba.into_raw(),
            width: w,
            height: h,
        });
    }

    let viewport = craft_window::policy::apply(viewport, &decision.frame);

    let mut app = StencilApp::new(open_path.as_deref());
    let install_frame = decision;
    app.control_port = control_port;
    app.control_token = control;
    app.nightly_session = session.clone();
    if previous_unclean {
        app.unclean_notice_shown = true;
        app.status = "Previous StencilCraft Nightly session ended unexpectedly.".to_string();
    }
    if open_path.is_none() {
        app.open_new_document(0);
    }

    let mut options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    if nightly {
        options.persistence_path = profile::config_dir().map(|dir| dir.join("eframe.ron"));
    }
    // Windows: DirectX 12 alone when a graphics card supports it, so no Vulkan driver is loaded
    // (some Intel ones crash on load, #364). Without such a card craft-gpu keeps OpenGL in play,
    // and `WGPU_BACKEND` still wins.
    if cfg!(windows)
        && let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut options.wgpu_options.wgpu_setup
    {
        craft_gpu::configure(setup);
    }
    let exit_session = session;
    let app_id = if nightly {
        "stencilcraft-nightly"
    } else {
        "stencilcraft"
    };
    let result = eframe::run_native(
        app_id,
        options,
        Box::new(move |cc| {
            framework::install(cc, install_frame)?;
            let mut app = app.with_egui(cc);
            app.object_clipboard = Some(craft_ui::runtime::commands::ClipboardHandle::of(
                &cc.egui_ctx,
            ));
            app.native_menu = menus::native::State::install(&app, &cc.egui_ctx);
            Ok(Box::new(app))
        }),
    )
    .map_err(|e| format!("stencilcraft: {e}"));
    nightly_session::finish_once(&exit_session, false);
    result
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WorkspacePanel {
    Canvas,
    Tools,
    Inspector,
    Geometry,
    Operations,
    Layers,
    Profiles,
    Transform,
    Replicate,
    Offset,
    Modify,
    Points,
    Trace,
    TextStyle,
    PageSetup,
    Effects,
    Contour,
    Library,
    Glyphs,
    FillColor,
    LineStyle,
    SelectByColor,
    History,
    Preferences,
    Selections,
    Distort,
    GraphicStyles,
    Actions,
    PixScan,
    PrintCut,
    EraseColour,
    Templates,
    GcodePreview,
}

struct WorkspaceContent<'a> {
    app: &'a mut StencilApp,
}

/// What the dock reads of each panel: its tab label, the canvas as the document group, and
/// every body the app's own egui code.
#[derive(Clone, Copy, Debug, Default, PartialEq, craft_ui::contract::PlainData)]
struct WorkspaceSpecs {
    lang_index: u32,
}

impl PanelSpecs<WorkspacePanel> for WorkspaceSpecs {
    fn spec(&self, panel: &WorkspacePanel) -> PanelSpec {
        let spec = PanelSpec::new(i18n::t(panel_label(*panel))).host_body();
        if *panel == WorkspacePanel::Canvas {
            spec.canvas().window_kind(WindowKind::Document)
        } else {
            spec
        }
    }

    fn permissions(&self, panel: &WorkspacePanel) -> Permissions {
        panel_permissions(panel)
    }
}

fn panel_permissions(panel: &WorkspacePanel) -> Permissions {
    if *panel == WorkspacePanel::Canvas {
        Permissions::PROTECTED
    } else {
        Permissions::default()
    }
}

#[derive(Clone, Copy, Debug)]
enum DockPassWorkspaceOp {
    ShowPanel {
        panel: WorkspacePanel,
        panel_mode: PanelMode,
        previous: Option<WorkspacePanel>,
    },
    ActivateInspector,
    ClosePanel(WorkspacePanel),
    ResetLayout,
}

fn apply_show_panel(
    workspace: &mut Arc<Workspace<WorkspacePanel>>,
    panel: WorkspacePanel,
    panel_mode: PanelMode,
    previous: Option<WorkspacePanel>,
) -> Result<(), craft_behavior::dock::DockError> {
    use craft_behavior::dock::{Action, DockPlacement};
    let present = workspace.layout().contains(&panel);
    let previous = previous.filter(|p| *p != panel && workspace.layout().contains(p));
    let mut actions = vec![match (present, panel_mode, previous) {
        // Multiple: even a panel that is already a tab moves into its own group below.
        (true, PanelMode::Multiple, Some(anchor)) => {
            Action::move_beside(panel, anchor, DockPlacement::group(true, None))
        }
        (true, _, _) => Action::activate(panel),
        (false, PanelMode::Multiple, Some(anchor)) => {
            Action::open_at(panel, anchor, DockPlacement::group(true, None))
        }
        // A panel off the dock joins the everyday panels' group as a tab, where every panel
        // used to be docked, instead of crowding Properties' group.
        (false, _, _) if workspace.layout().contains(&WorkspacePanel::Transform) => {
            Action::open_at(panel, WorkspacePanel::Transform, DockPlacement::tab(None))
        }
        (false, _, _) => Action::open(panel, None),
    }];
    if panel_mode == PanelMode::Single {
        actions.push(Action::close_others(panel));
    }
    let ws = Arc::make_mut(workspace);
    for action in actions {
        ws.apply(action, false, panel_permissions)?;
    }
    Ok(())
}

impl DockPanels<WorkspacePanel> for WorkspaceContent<'_> {
    /// The canvas group is the app's canvas, drawn in the group's room with no tab strip.
    fn group_view(
        &mut self,
        panels: &[WorkspacePanel],
        _active: usize,
        ui: &mut egui::Ui,
        at: GroupAt,
        _cx: &mut BodyCx<'_>,
    ) -> Option<f32> {
        if !panels.contains(&WorkspacePanel::Canvas) {
            return None;
        }
        match at {
            GroupAt::Measure(_) => Some(0.0),
            GroupAt::Show(rect) => {
                framework::app_style(ui);
                self.app.canvas_body(ui);
                Some(rect.height())
            }
        }
    }

    fn body(&mut self, panel: &WorkspacePanel, ui: &mut egui::Ui, _cx: &mut BodyCx<'_>) {
        if *panel == WorkspacePanel::Canvas {
            self.app.canvas_body(ui);
            return;
        }
        let scope = wheel_scope_under_pointer(ui);
        with_env(
            ui,
            |set| set.wheel = Some(scope),
            |ui| self.panel_body(panel, ui),
        );
    }
}

/// The wheel scope of a region (the options bar, a docked panel): a focused number field in it
/// steps by the wheel only while the pointer is over the region. Elsewhere the wheel goes to
/// what is under the pointer, so scrolling another panel never edits the field (#335).
fn wheel_scope_under_pointer(ui: &egui::Ui) -> WheelScope {
    if ui.rect_contains_pointer(ui.max_rect()) {
        WheelScope::Plain
    } else {
        WheelScope::Scroll
    }
}

impl WorkspaceContent<'_> {
    fn panel_body(&mut self, panel: &WorkspacePanel, ui: &mut egui::Ui) {
        match panel {
            WorkspacePanel::Canvas => self.app.canvas_body(ui),
            WorkspacePanel::Tools => self.app.tools_panel(ui),
            WorkspacePanel::Inspector => self.app.inspector_panel(ui),
            WorkspacePanel::Geometry => self.app.geometry_panel(ui),
            WorkspacePanel::Operations => self.app.operations_panel(ui),
            WorkspacePanel::Layers => self.app.layers_panel(ui),
            WorkspacePanel::Profiles => self.app.profiles_panel(ui),
            WorkspacePanel::Transform => self.app.transform_panel(ui),
            WorkspacePanel::Replicate => self.app.replicate_panel(ui),
            WorkspacePanel::Offset => self.app.offset_panel(ui),
            WorkspacePanel::Modify => self.app.modify_panel(ui),
            WorkspacePanel::Points => self.app.points_panel(ui),
            WorkspacePanel::Trace => self.app.trace_panel(ui),
            WorkspacePanel::TextStyle => self.app.text_style_panel(ui),
            WorkspacePanel::PageSetup => self.app.page_setup_panel(ui),
            WorkspacePanel::Effects => self.app.effects_panel(ui),
            WorkspacePanel::Contour => self.app.contour_panel(ui),
            WorkspacePanel::Library => self.app.library_panel(ui),
            WorkspacePanel::Glyphs => self.app.glyphs_panel(ui),
            WorkspacePanel::FillColor => self.app.fill_colour_panel(ui),
            WorkspacePanel::LineStyle => self.app.line_style_panel(ui),
            WorkspacePanel::SelectByColor => self.app.select_by_colour_panel(ui),
            WorkspacePanel::History => self.app.history_panel(ui),
            WorkspacePanel::Preferences => self.app.preferences_panel(ui),
            WorkspacePanel::Selections => self.app.selections_panel(ui),
            WorkspacePanel::Distort => self.app.distort_panel(ui),
            WorkspacePanel::GraphicStyles => self.app.graphic_styles_panel(ui),
            WorkspacePanel::Actions => self.app.actions_panel(ui),
            WorkspacePanel::PixScan => self.app.pixscan_panel(ui),
            WorkspacePanel::EraseColour => self.app.erase_colour_panel(ui),
            WorkspacePanel::Templates => self.app.sizing_templates_panel(ui),
            WorkspacePanel::PrintCut => self.app.print_cut_panel(ui),
            WorkspacePanel::GcodePreview => self.app.gcode_preview_panel(ui),
        }
    }
}

/// A panel's tab label.
fn panel_label(panel: WorkspacePanel) -> &'static str {
    match panel {
        WorkspacePanel::Canvas => "Canvas",
        WorkspacePanel::Tools => "Tools",
        WorkspacePanel::Inspector => "Properties",
        WorkspacePanel::Geometry => "Geometry",
        WorkspacePanel::Operations => "Operations",
        WorkspacePanel::Layers => "Layers",
        WorkspacePanel::Profiles => "Profiles",
        WorkspacePanel::Transform => "Transform",
        WorkspacePanel::Replicate => "Replicate",
        WorkspacePanel::Offset => "Offset",
        WorkspacePanel::Modify => "Modify",
        WorkspacePanel::Points => "Point Editing",
        WorkspacePanel::Trace => "Trace",
        WorkspacePanel::TextStyle => "Text Style",
        WorkspacePanel::PageSetup => "Page Setup",
        WorkspacePanel::Effects => "Effects",
        WorkspacePanel::Contour => "Contour",
        WorkspacePanel::Library => "Library",
        WorkspacePanel::Glyphs => "Glyphs",
        WorkspacePanel::FillColor => "Fill Color",
        WorkspacePanel::LineStyle => "Line Style",
        WorkspacePanel::SelectByColor => "Select by Color",
        WorkspacePanel::History => "History",
        WorkspacePanel::Preferences => "Preferences",
        WorkspacePanel::Selections => "Selections",
        WorkspacePanel::Distort => "Distort",
        WorkspacePanel::GraphicStyles => "Graphic Styles",
        WorkspacePanel::Actions => "Actions",
        WorkspacePanel::PixScan => "PixScan",
        WorkspacePanel::EraseColour => "Erase",
        WorkspacePanel::Templates => "Templates",
        WorkspacePanel::PrintCut => "Print & Cut",
        WorkspacePanel::GcodePreview => "G-code Preview",
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CanvasViewCommand {
    Fit,
    Center,
    /// Fit the selection's bounds (does nothing without a selection).
    Selection,
    /// Zoom to a percentage about the canvas centre.
    ZoomPercent(u16),
    /// Turn the view to this many clockwise quarter turns about the canvas centre.
    Rotate(u8),
}

pub struct StencilApp {
    #[cfg(target_arch = "wasm32")]
    web_files: web::Files,
    /// The panel arrangement the dock shows and edits.
    pub workspace: Arc<Workspace<WorkspacePanel>>,
    /// The dock's panel specs; one value across frames, so the dock reads them once.
    panel_specs: Tracked<WorkspaceSpecs>,
    pub engine: stencilcraft_engine::Engine,
    /// The native menu, when the platform can install one; otherwise keep the window menu.
    native_menu: Option<menus::native::State>,
    /// App-scope command states published to the Craft runtime (Undo/Redo availability).
    command_bridge: framework::CommandBridge,
    pub view: stencilcraft_ui_egui::View,
    pub pending_view_command: Option<CanvasViewCommand>,
    /// Apply status-bar zoom changes at the canvas center once its bounds are known.
    pub pending_zoom: Option<f32>,
    pub kerf_preview: bool,
    pub kerf_preview_cache: Option<KerfPreviewCache>,
    pub gcode_preview_cache: preview_panel::GcodePreviewCache,
    /// A Dry Run asked for the preview; report its result when the job lands.
    pub dry_run_waiting: bool,
    pub kerf_draft: Option<f64>,
    kerf_draft_source: Option<KerfDraftSource>,
    pub pressure_before: Option<f64>,
    pub speed_before: Option<f64>,
    pub preview_dim_before: Option<f64>,
    pub zoom_before: Option<f64>,
    /// A ruler guide being dragged on the canvas: its key and where it is now.
    pub guide_preview: Option<stencilcraft_ui_egui::GuidePreview>,
    /// The selection's bounds when a move drag began, so snapping works from the start.
    pub drag_origin: Option<stencilcraft_geom::Rect>,
    /// Smart guides: the lines the last snap of a move drag found, in millimetres.
    pub snap_lines: Vec<(stencilcraft_geom::Point, stencilcraft_geom::Point)>,
    /// Holding Ctrl (Cmd on macOS) suspends snapping for this frame.
    pub snap_suspended: bool,
    /// The Inspector's group name field while it is being edited: the group and the text.
    pub group_name_draft: Option<(u64, String)>,
    /// This pass the app's canvas widget only hovers: the pointer is over a framework canvas
    /// control's part (the node overlay, the selection box, a guide).
    pub canvas_hover_only: bool,
    /// The file and folder dialogs; a test or a headless run scripts the answers.
    pub picker: pickers::Picker,
    /// Page Setup › My sizes: the name field and the saved size picked.
    pub media_presets: media_presets::MediaPresetUi,
    pub status: String,
    pub open_path: Option<String>,
    startup_raster: bool,
    pub send_mode: bool,
    pub theme: stencilcraft_ui_egui::ColorTheme,
    pub view_initialized: bool,
    /// Board size the canvas was last framed for, millimetres.
    pub last_board: Option<(f64, f64)>,
    pub recent_files: Vec<String>,
    pub mat: stencilcraft_machine::Mat,
    pub selected_shape: Option<u64>,
    pending_clipboard: framework::ClipboardCommands,
    object_clipboard: Option<craft_ui::runtime::commands::ClipboardHandle>,
    pub selected_shapes: Vec<u64>,
    pub last_selection: Vec<u64>,
    pub selected_layer: Option<usize>,
    /// Which geometry-tree groups are expanded (group ids plus the Unassigned sentinel).
    pub open_geo_groups: std::collections::BTreeSet<u64>,
    /// The group the geometry panel is entered into (double-click), if any.
    pub entered_group: Option<u64>,
    /// The geometry tree's selection.
    pub geo_selection: Selection<GeoKey>,
    /// The shape selection the Geometry tree last matched: when `selected_shapes`
    /// differs (a click on the canvas, a box select), the tree follows it.
    pub geo_synced: Vec<u64>,
    /// The operations list's selection.
    pub op_selection: Selection<OpKey>,
    /// What is highlighted on the canvas by a double-click: an operation's members or
    /// one member shape. A non-operable, dotted overlay, never a selection.
    /// A separate overlay: it never changes `selected_shapes`.
    pub operation_highlight: Option<Highlight>,
    /// Operation ids whose member rows are expanded.
    pub open_ops: std::collections::BTreeSet<u64>,
    /// Operation ids explicitly unlinked from a matching profile (OP-03).
    /// Links are derived from kind+settings; this detach marker is session-only.
    pub detached_ops: std::collections::BTreeSet<u64>,
    /// A profile application waiting for its differing-settings confirm (OP-03).
    /// A pending operation → profile link: the profile index and the operations
    /// that asked, captured when the dialog opened.
    pub pending_profile_link: Option<(usize, Vec<u64>)>,
    /// Whether the profile-link confirm dialog is open.
    pub profile_link_dialog_open: bool,
    /// A profile Apply waiting for its "this affects N shapes" question, when the user has
    /// not silenced it with the footer's Don't ask again.
    pub pending_profile_apply: Option<PendingProfileApply>,
    /// One-frame open command for the apply confirmation.
    pub profile_apply_dialog_open: bool,
    /// The open profile-settings popup: the profile index and its anchor (OP-03).
    pub profile_edit: Option<(usize, egui::Response)>,
    /// One-frame open command for the profile-settings popup.
    pub profile_edit_open: bool,
    /// The open profile colour popup: the profile index and its anchor.
    pub profile_color_popup: Option<(usize, egui::Response)>,
    /// The operation settings popover: the operation id and its anchor.
    pub op_settings: Option<(u64, egui::Response)>,
    /// One-frame open command for the settings popover.
    pub op_settings_open: bool,
    /// The engine instance the settings popover was opened on: a pending
    /// strategy switch belongs to that document, never a same-numbered operation.
    pub op_settings_engine: Option<u64>,
    /// The rename popover: the operation id and its anchor.
    pub op_rename: Option<(u64, egui::Response)>,
    /// The rename popover stays open until it closes itself.
    pub op_rename_open: bool,
    /// The name being typed in the rename popover.
    pub op_rename_text: String,
    /// A bulk action waiting for its confirm gate (D-07).
    pub pending_bulk: Option<PendingBulk>,
    /// Whether the bulk confirm dialog is open.
    pub bulk_dialog_open: bool,
    /// The inspector's "Add to operation" dialog (OP-07).
    pub assign_dialog: bool,
    /// The open tag-overflow popup: the shape row and the anchor it hangs from.
    pub tag_popup: Option<(u64, TagTarget, egui::Response)>,
    /// One-frame open command for the tag popup.
    pub tag_popup_open: bool,
    /// Shapes the hammer was clicked for, dispatched after the UI pass.
    pub pending_hammer: Option<Vec<u64>>,
    /// The open colour-picker popup (UI-05): the operation id it targets and the anchor.
    pub color_popup: Option<(u64, egui::Response)>,
    /// The engine the open operation-colour popup was opened on; a replaced document
    /// discards the draft instead of recolouring its same-numbered operation.
    pub color_popup_engine: Option<u64>,
    /// Working colour while the colour popup is open; committed on close when dirty.
    pub color_popup_value: egui::Color32,
    /// Whether the working colour changed since the popup opened.
    pub color_popup_dirty: bool,
    /// The colour popups stay open until they close themselves.
    pub color_popup_open: bool,
    pub profile_color_open: bool,
    pub text_dialog: bool,
    /// File › Quit was chosen; the next frame closes the window.
    pub quit_requested: bool,
    /// A Quit or window close was requested while at least one tab has unsaved changes.
    pub pending_quit: bool,
    /// File › Revert was requested while the active document has unsaved changes.
    pub pending_revert: bool,
    /// The user explicitly confirmed discarding unsaved changes before quitting.
    pub quit_confirmed: bool,
    /// File › New's dialog.
    pub new_doc: new_doc::NewDocState,
    saved_document: stencilcraft_doc::Document,
    /// The open documents (tabs); the live one is the fields above.
    pub tabs: doc_tabs::DocTabs,
    /// Name of an unsaved document (New Document's Name), shown in the title bar.
    pub doc_title: String,
    /// Font family and size for new text and the Text Style panel.
    pub text_family: String,
    pub text_size: f64,
    pub text_fonts: Vec<stencilcraft_engine::text::FontFamily>,
    /// Font files loaded with Text Style › Load Font File…: family → file, so new text in
    /// that family records the file and reloads it wherever the design is opened.
    pub font_files: std::collections::BTreeMap<String, String>,
    /// The Glyphs panel's category, zoom and recent glyphs.
    pub glyphs_settings: craft_font_manager::glyphs::GlyphsPanelSettings,
    /// The rest of the Text Style panel's settings.
    pub text_style: text_tool::TextStyle,
    /// Text being typed on the canvas.
    pub text_session: Option<text_tool::TextSession>,
    /// A panel to bring forward once the dock has drawn (the canvas draws inside the dock,
    /// while its layout cannot change).
    pub pending_panel: Option<WorkspacePanel>,
    /// The Effects panel and its live preview.
    pub effects: effects::EffectsState,
    pub effect_preview: Option<effects::EffectPreview>,
    barcode: stencilcraft_engine::barcode::Barcode,
    /// Recovery snapshots and the design library.
    pub stores: library_panel::FileStores,
    /// The colour panels' hex field, and a line style picked there (applied after drawing).
    pub colour_hex_draft: String,
    /// Line Style › Perforate: cut and gap lengths (mm).
    pub perforate: (f64, f64),
    /// Select by Color: the colour row whose recolour palette is open.
    pub recolor_row: Option<usize>,
    /// A Machine-menu hardware action waiting for the Send tab.
    pub machine_action: Option<machine_menu::MachineAction>,
    /// Select › Save Selection: named selections for this session.
    pub saved_selections: Vec<misc_panels::SavedSelection>,
    /// Index in `saved_selections` updated by Select › Update Selection.
    pub active_saved_selection: Option<usize>,
    /// Graphic Styles panel: the name field.
    pub style_name_draft: String,
    /// Actions panel: the name field.
    pub action_name_draft: String,
    /// Free Distort / Lattice in progress.
    pub distort: Option<distort_tool::DistortDraft>,
    /// PixScan: corners picked on a photo of the page.
    pub pixscan: pixscan::PixScanState,
    /// Effect › Erase Colour: clicks on an image erase a colour.
    pub erase_colour: erase_colour::EraseColourState,
    /// Home: the start screen in place of the design.
    pub home: home::HomeState,
    /// The Measure tool's line (millimetres), shown until the next measurement.
    pub measure_line: Option<(stencilcraft_geom::Point, stencilcraft_geom::Point)>,
    /// File › Print's preview, while open.
    pub print_preview: Option<print_preview::PrintPreview>,
    /// File › Print was chosen; the next frame (which has the context) shows the preview.
    pub print_requested: bool,
    /// Whether Help → About is showing project credits.
    pub about_open: bool,
    /// Whether File › File Info… is open.
    pub file_info_open: bool,
    /// Whether Edit › Edit Custom Dictionary… is open.
    pub custom_dictionary_open: bool,
    pub custom_dictionary_draft: String,
    /// Object › Path › Split Into Grid… dialog state.
    pub split_grid: misc_panels::SplitGridDraft,
    /// Type › Smart Punctuation… dialog state.
    pub smart_punctuation: misc_panels::SmartPunctuationDraft,
    /// File › Export › Tiled SVG Sheets… dialog state.
    pub tiled_export: misc_panels::TiledExportDraft,
    /// Whether Edit › Keyboard Shortcuts… is open.
    pub keyboard_shortcuts_open: bool,
    pub keyboard_shortcuts_filter: String,
    /// Background worker result for File › Show in Folder.
    #[cfg(not(target_arch = "wasm32"))]
    pending_reveal: Option<std::sync::mpsc::Receiver<Result<(), String>>>,
    /// Whether View › Presentation Mode is active (canvas-only distraction-free view).
    pub presentation_mode: bool,
    /// Whether View › Screen Mode is currently full screen.
    pub fullscreen: bool,
    /// Pending full-screen change to apply on the next frame.
    pub pending_fullscreen: Option<bool>,
    /// Help-only file compatibility reference; never changes a device setting.
    pub design_file_reference: Option<design_file_compatibility::ReferenceVendor>,
    /// The panel shown last (Panel Mode › Multiple stacks the next one under it).
    pub last_shown_panel: Option<WorkspacePanel>,
    /// Preferences › Restore Factory Defaults is waiting for its confirmation.
    pub confirm_restore_defaults: bool,
    /// The last image import that failed, file and reason; its dialog waits for Close.
    pub import_error: Option<String>,
    /// Type › Spelling…, while open.
    pub spelling: Option<craft_text::ui::spelling::CheckSpellingDialog>,
    /// Edit › Find and Replace… and Find Next state.
    pub find_replace: find_replace::FindReplaceState,
    pub selection_name_draft: String,
    /// The mat before Load Type › Without Mat / Roll, for On Mat.
    pub mat_before_unload: Option<stencilcraft_machine::Mat>,
    pub pending_style: Option<CutStyle>,
    pub pending_perforate: bool,
    pub canvas_drag_shape: Option<u64>,
    pub canvas_selection_start: Option<egui::Pos2>,
    pub canvas_selection_additive: bool,
    /// The picked images before an additive drag, so sweeping back drops images again.
    pub canvas_image_base: Vec<u64>,
    pub selected_images: Vec<u64>,
    /// The selection before a Shift marquee started, so the marquee can shrink back.
    pub canvas_selection_base: Vec<u64>,
    /// Moves applied while dragging the selection, folded into one undo step on release.
    pub drag_steps: usize,
    pub canvas_selection_points: Vec<egui::Pos2>,
    pub canvas_panning: bool,
    pub last_drag_delta: egui::Vec2,
    pub send: SendTab,
    pub active_tool: ActiveTool,
    pub rail_last_used: Tracked<LastUsed<ActiveTool>>,
    rail_slots: Tracked<Vec<ToolSlot<ActiveTool>>>,
    pub path_selection: PathSelection,
    pub bezier_gesture_base: Option<(u64, Vec<EditSubpath>)>,
    pub bezier_live_path: Option<(u64, stencilcraft_geom::BezPath)>,
    pub handles_shown: HandlesShown,
    pub pen_draft: Option<EditSubpath>,
    /// The Pen tool on the canvas's tool host; it keeps its run between frames.
    pub pen_tool: craft_draw::ui::pen::PenTool,
    /// Set by Cmd+Z while a pen path is being drawn: the pen drops its last anchor this frame
    /// instead of the document undoing its last command.
    pub pen_undo_requested: bool,
    /// The Polyline/Curve tool's points while placing them.
    pub click_draft: Option<click_draw::ClickDraft>,
    /// Uploaded textures of placed images, keyed by image id with the pixel data they show.
    pub image_textures: std::collections::HashMap<u64, (usize, egui::TextureHandle)>,
    /// A placed image picked on the canvas (images select on their own, as in Silhouette).
    pub selected_image: Option<u64>,
    /// An image being dragged: its id and the press point.
    pub image_drag: Option<(u64, egui::Pos2)>,
    /// The Trace panel's live preview.
    pub trace_preview: Option<trace_panel::TracePreview>,
    /// Where a trace-area drag started (millimetres).
    pub trace_area_drag: Option<stencilcraft_geom::Point>,
    /// A drag on the trace box: what it grabs, the box before and the press point.
    pub trace_area_grab: Option<(trace_panel::AreaGrab, [f64; 4], stencilcraft_geom::Point)>,
    /// The selection box part under the pointer, which picks how a drag of it scales.
    pub box_part: Option<craft_behavior::geometry::quad::BoxPart>,
    /// The transform a selection-box drag would apply, previewed until release.
    pub box_preview: Option<craft_behavior::kurbo::Affine>,
    /// The bounds an image-box drag would give the picked image, previewed until release.
    pub image_box_preview: Option<[stencilcraft_geom::Point; 4]>,
    /// The Arc tool after its first drag: centre and radius are set, the sweep follows the pointer.
    pub arc_draft: Option<arc_draw::ArcDraft>,
    /// The Freehand/Smooth Freehand stroke while the pointer is down.
    pub freehand_stroke: Option<freehand::Stroke>,
    pub shape_drag_start: Option<stencilcraft_geom::Point>,
    pub shape_drag_current: Option<stencilcraft_geom::Point>,
    pub ruler_origin: stencilcraft_geom::Point,
    pub locale_numbers: LocaleNumbers,
    pub prefs: UserPrefs,
    pub installed_lang: Option<craft_i18n::Lang>,
    #[cfg(not(target_arch = "wasm32"))]
    pub settings_store: Option<SettingsStore<UserPrefs>>,
    #[cfg(not(target_arch = "wasm32"))]
    pub workspace_path: Option<std::path::PathBuf>,
    #[cfg(not(target_arch = "wasm32"))]
    pub workspace_file_preserved: bool,
    #[cfg(not(target_arch = "wasm32"))]
    pub workspace_dirty: bool,
    #[cfg(not(target_arch = "wasm32"))]
    workspace_flush_on_release: bool,
    in_dock_pass: bool,
    dock_pass_ops: Vec<DockPassWorkspaceOp>,
    /// Port requested with `--control`; the socket starts once eframe hands us the
    /// paint context, so requests can wake the window.
    pub control_port: Option<u16>,
    /// The token every control connection must present (set with `control_port`).
    pub control_token: Option<String>,
    /// Queued control requests, handled on the UI thread against `engine`.
    pub control_jobs: Option<control::Jobs>,
    control_hardware: Option<std::sync::mpsc::Receiver<()>>,
    /// Events a `ui.input` request queued, fed to egui in gesture order (see `e2e_bridge`).
    pub synthetic_events: std::collections::VecDeque<e2e_bridge::QueuedInput>,
    pub synthetic_pos: Option<egui::Pos2>,
    /// Frames still to draw after the last queued event, so egui's one-frame-late widget results land.
    pub synthetic_settle: u8,
    /// Settings of the Transform, Replicate, Offset, Modify and Point Editing panels.
    pub panels: panels::PanelState,
    /// Nightly session-health handle (empty in stable builds).
    pub nightly_session: nightly_session::Shared,
    pub unclean_notice_shown: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KerfDraftSource {
    OptionsBar,
    Inspector,
}

#[derive(Clone, Debug)]
pub struct KerfPreviewCache {
    pub source: stencilcraft_doc::Document,
    pub kerf_width_mm: f64,
    pub preview: Result<stencilcraft_doc::Document, String>,
}

type HardwareResult =
    std::sync::Arc<std::sync::Mutex<Option<Result<stencilcraft_engine::Effect, String>>>>;

/// A row whose delivery is uncertain must remain the last result shown.
fn run_cut_rows(
    cancel: &std::sync::atomic::AtomicBool,
    mut rows: impl ExactSizeIterator<Item = Result<stencilcraft_engine::Effect, String>>,
) -> Result<stencilcraft_engine::Effect, String> {
    use stencilcraft_engine::Effect;
    let mut last = Err("no jobs".to_string());
    if cancel.load(std::sync::atomic::Ordering::Relaxed) {
        return Err(i18n::t("Cancelled before sending any jobs."));
    }
    let mut sent = 0usize;
    while let Some(result) = rows.next() {
        let mut effect = match result {
            Ok(effect) => effect,
            Err(error) if sent > 0 => {
                return Err(i18n::fill(
                    "{count} row(s) already sent. Check the cutter before retrying. {error}",
                    &[("count", &sent.to_string()), ("error", &error)],
                ));
            }
            Err(error) => return Err(error),
        };
        if let Effect::Hardware(value) = &mut effect {
            if value["sent"].as_bool() == Some(true) {
                sent += 1;
            }
            let unconfirmed = value["finished"].as_bool() == Some(false);
            let cancelled = rows.len() > 0 && cancel.load(std::sync::atomic::Ordering::Relaxed);
            if unconfirmed || cancelled {
                // A cancelled queue doesn't change the completion of its last sent row.
                value["unsent_rows"] = rows.len().into();
                return Ok(effect);
            }
        }
        last = Ok(effect);
    }
    last
}

#[derive(Debug, Clone)]
pub struct SendTab {
    /// The firmware version the cutter reported on the last send (Silhouette's machine card).
    pub firmware: Option<String>,
    pub media_index: usize,
    pub model: &'static str,
    pub pressure_override: u8,
    pub speed_override: u8,
    pub bbox_only: bool,
    pub set_blade_depth: bool,
    pub blade_depth: u8,
    pub draw: bool,
    pub tool: Option<stencilcraft_machine::ToolKind>,
    pub holder: u8,
    pub passes: u8,
    pub mirror: bool,
    pub summary: Option<Vec<String>>,
    pub devices: Vec<(String, String, String)>,
    pub device: String,
    pub connection_mode: MakeConnection,
    pub manual_classic: bool,
    pub bluetooth_address: String,
    pub bluetooth_channel: u8,
    /// The `HOST:PORT` typed for a network plotter.
    pub network_address: String,
    pub hardware_result: HardwareResult,
    pub busy: bool,
    /// Stop waiting for completion and skip subsequent rows. This does not stop motion.
    pub cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Machine › Send Mode: one set of settings, or a row per line colour, fill colour or
    /// layer.
    pub mode: send_modes::SendMode,
    pub rows: Vec<send_modes::SendRow>,
    /// Advanced: path order (`roller`, `speed`, `none`), interior contours first, closed
    /// overcut (mm), weld on cut and roller track enhancing.
    pub order: String,
    /// My materials: the chosen saved material and the name field for saving one.
    pub custom_material: Option<usize>,
    pub custom_name: String,
    pub interior_first: bool,
    pub overcut_mm: f64,
    pub weld: bool,
    pub track_enhancing: bool,
    /// Designs waiting to be cut one after another (Silhouette Business's job queue).
    pub queue: Vec<send_modes::QueuedJob>,
    /// How many times Add to Queue adds the current design.
    pub queue_repeat: u8,
    /// Send cut goes to every recognised USB cutter, one after another (Silhouette
    /// Business's multiple cutters).
    pub all_cutters: bool,
}

impl Default for SendTab {
    fn default() -> Self {
        SendTab {
            firmware: None,
            media_index: machine_index_of_media(102),
            model: stencilcraft_machine::Model::Cameo4Pro.id(),
            pressure_override: 10,
            speed_override: 5,
            bbox_only: false,
            set_blade_depth: false,
            blade_depth: 1,
            draw: false,
            tool: None,
            holder: 1,
            passes: 1,
            mirror: false,
            summary: None,
            devices: Vec::new(),
            device: String::new(),
            connection_mode: MakeConnection::Usb,
            manual_classic: false,
            bluetooth_address: String::new(),
            bluetooth_channel: 1,
            network_address: String::new(),
            hardware_result: Default::default(),
            busy: false,
            cancel: Default::default(),
            mode: send_modes::SendMode::Standard,
            rows: Vec::new(),
            order: "roller".to_string(),
            custom_material: None,
            custom_name: String::new(),
            interior_first: true,
            overcut_mm: 0.0,
            weld: false,
            track_enhancing: false,
            queue: Vec::new(),
            queue_repeat: 1,
            all_cutters: false,
        }
    }
}

pub fn default_workspace() -> Arc<Workspace<WorkspacePanel>> {
    workspace_with(DOCKED_PANELS.to_vec())
}

/// The everyday panels docked under Operations. Few enough that each tab shows its whole name
/// in the 320 pt dock (a crowded panel strip shrinks every tab to its first letters); every
/// other panel opens from the Window menu.
const DOCKED_PANELS: &[WorkspacePanel] = &[
    WorkspacePanel::Transform,
    WorkspacePanel::Replicate,
    WorkspacePanel::Offset,
];

/// Starter Mode's few panels, as in Silhouette (Page Setup, Fill, Line Style, Trace,
/// Transform, Replicate, Text Style).
const STARTER_PANELS: &[WorkspacePanel] = &[
    WorkspacePanel::PageSetup,
    WorkspacePanel::LineStyle,
    WorkspacePanel::Trace,
    WorkspacePanel::Transform,
    WorkspacePanel::Replicate,
    WorkspacePanel::TextStyle,
];

pub fn starter_workspace() -> Arc<Workspace<WorkspacePanel>> {
    workspace_with(STARTER_PANELS.to_vec())
}

fn workspace_with(strip: Vec<WorkspacePanel>) -> Arc<Workspace<WorkspacePanel>> {
    let root = Node::split(
        Axis::X,
        SplitSize::Ratio(0.78),
        Node::tabs(vec![WorkspacePanel::Canvas], 0),
        Node::dock(
            DockEdge::End,
            vec![
                Column::new(vec![
                    Group::new(
                        vec![
                            WorkspacePanel::Inspector,
                            WorkspacePanel::Geometry,
                            WorkspacePanel::FillColor,
                        ],
                        1,
                    ),
                    Group::new(
                        vec![WorkspacePanel::Operations, WorkspacePanel::Profiles],
                        0,
                    ),
                    // The everyday panels; the rest open from the Window menu.
                    Group::new(strip, 0),
                ])
                .with_width(320.0),
            ],
        ),
    );
    Arc::new(Workspace::new(Layout::new(Some(root), Vec::new())))
}

fn machine_index_of_media(id: u16) -> usize {
    stencilcraft_machine::MEDIA_PRESETS
        .iter()
        .position(|m| m.id == id)
        .unwrap_or(0)
}

struct OpenedDocument {
    doc: stencilcraft_doc::Document,
    writable: bool,
    source_kind: Option<&'static str>,
    is_raster: bool,
    /// What the reader left out or changed, for the status line.
    warnings: Vec<String>,
}

/// `status` followed by what an import left out or changed.
fn with_warnings(status: String, warnings: &[String]) -> String {
    if warnings.is_empty() {
        status
    } else {
        format!("{status}. Note: {}", warnings.join("; "))
    }
}

fn file_stem_title(path: &str) -> Option<String> {
    std::path::Path::new(path)
        .file_stem()
        .and_then(std::ffi::OsStr::to_str)
        .map(str::trim)
        .filter(|stem| !stem.is_empty())
        .map(str::to_string)
}

/// Loads any document format StencilCraft can open from disk: native `.stencilcraft` projects
/// (writable), Silhouette Studio files, SVG/DXF/PDF/EPS/AI vector files, and raster images
/// (opened as unsaved StencilCraft documents so Save never overwrites the original source file).
fn load_document_from_path(
    path: &str,
    options: &stencilcraft_import::ImportOptions,
) -> Result<OpenedDocument, String> {
    match stencilcraft_studio::import_path(path) {
        Ok(Some(imported)) => {
            return Ok(OpenedDocument {
                doc: imported.doc,
                writable: false,
                source_kind: Some("Silhouette Studio"),
                is_raster: false,
                warnings: Vec::new(),
            });
        }
        Ok(None) => {}
        Err(error) => return Err(error),
    }
    let ext = std::path::Path::new(path)
        .extension()
        .and_then(std::ffi::OsStr::to_str);
    if ext.is_some_and(|e| e.eq_ignore_ascii_case(stencilcraft_doc::FORMAT_EXTENSION)) {
        return stencilcraft_doc::load_from(path)
            .map(|doc| OpenedDocument {
                doc,
                writable: true,
                source_kind: None,
                is_raster: false,
                warnings: Vec::new(),
            })
            .map_err(|e| e.to_string());
    }
    match stencilcraft_import::import_file_with_warnings(path, options) {
        Ok((doc, warnings)) => {
            let label = match ext.map(str::to_ascii_lowercase).as_deref() {
                Some("svg" | "svgz") => "SVG",
                Some("dxf") => "DXF",
                Some("cdr" | "cdt") => "CDR",
                Some("cmx") => "CMX",
                Some("pdf") => "PDF",
                Some("eps" | "ps" | "ai") => "Vector",
                _ => "Imported",
            };
            let is_raster = doc.shapes.is_empty() && !doc.images.is_empty();
            Ok(OpenedDocument {
                doc,
                writable: false,
                source_kind: Some(label),
                is_raster,
                warnings,
            })
        }
        Err(import_error) => {
            let known_import = ext.is_some_and(|e| {
                stencilcraft_import::FORMAT_CAPABILITIES.iter().any(|cap| {
                    cap.extensions
                        .iter()
                        .any(|candidate| candidate.eq_ignore_ascii_case(e))
                })
            });
            if known_import {
                return Err(import_error.to_string());
            }
            stencilcraft_doc::load_from(path)
                .map(|doc| OpenedDocument {
                    doc,
                    writable: true,
                    source_kind: None,
                    is_raster: false,
                    warnings: Vec::new(),
                })
                .map_err(|_| import_error.to_string())
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn is_raster_path(path: &std::path::Path) -> bool {
    let Some(ext) = path.extension().and_then(std::ffi::OsStr::to_str) else {
        return false;
    };
    stencilcraft_import::FORMAT_CAPABILITIES
        .iter()
        .filter(|capability| capability.raster)
        .any(|capability| {
            capability
                .extensions
                .iter()
                .any(|candidate| candidate.eq_ignore_ascii_case(ext))
        })
}

/// Matches `craft_file_import::MAX_INPUT_BYTES` (64 MiB), which is only a wasm32 dep here.
const MAX_IMAGE_INPUT_BYTES: usize = 64 * 1024 * 1024;

/// Read a file into memory up to `limit` bytes, enforcing the cap before and during
/// the read so an oversized or growing file cannot allocate unbounded memory.
fn read_bounded_file(path: &std::path::Path, limit: usize) -> Result<Vec<u8>, String> {
    use std::io::Read as _;
    let too_large = || {
        if limit == MAX_IMAGE_INPUT_BYTES {
            "the file exceeds the 64 MiB input limit".to_string()
        } else {
            format!("the file exceeds the {limit}-byte input limit")
        }
    };
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let limit_u64 = limit as u64;
    if let Ok(meta) = file.metadata()
        && meta.len() > limit_u64
    {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    file.take(limit_u64.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > limit {
        return Err(too_large());
    }
    Ok(bytes)
}

/// A stable category for a settings failure; never the path or the raw error text.
#[cfg(not(target_arch = "wasm32"))]
fn settings_error_category(error: &craft_settings::SettingsError) -> String {
    match error {
        craft_settings::SettingsError::Io(error) => format!("{:?}", error.kind()),
        craft_settings::SettingsError::ReadOnly(_) => "read-only".to_owned(),
        craft_settings::SettingsError::Serialize(_) => "serialize".to_owned(),
    }
}

impl StencilApp {
    pub fn new(open_path: Option<&str>) -> Self {
        let mut engine = stencilcraft_engine::Engine::default();
        let mut status = String::from("ready");
        let mut doc_title = String::from("Untitled");
        let mut recent_open: Option<String> = None;
        let mut startup_raster = false;
        let open_path = open_path.and_then(|path| {
            match load_document_from_path(path, &stencilcraft_import::ImportOptions::default()) {
                Ok(opened) => {
                    engine = stencilcraft_engine::Engine::new(opened.doc);
                    startup_raster = opened.is_raster;
                    if let Some(title) = file_stem_title(path) {
                        doc_title = title;
                    }
                    recent_open = Some(path.to_string());
                    status = match opened.source_kind {
                        Some(kind) => {
                            format!("opened {path} ({kind}); Save writes a StencilCraft file")
                        }
                        None => format!("opened {path}"),
                    };
                    status = with_warnings(std::mem::take(&mut status), &opened.warnings);
                    opened.writable.then(|| path.to_string())
                }
                Err(e) => {
                    status = format!("could not open: {e}");
                    None
                }
            }
        });
        let prefs = UserPrefs::default();
        let theme = if prefs.dark_theme {
            stencilcraft_ui_egui::ColorTheme::Dark
        } else {
            stencilcraft_ui_egui::ColorTheme::Light
        };
        let saved_document = engine.doc.clone();
        Self {
            workspace: default_workspace(),
            #[cfg(target_arch = "wasm32")]
            web_files: web::Files::default(),
            panel_specs: Tracked::new(WorkspaceSpecs::default()),
            engine,
            native_menu: None,
            command_bridge: framework::CommandBridge::default(),
            view: stencilcraft_ui_egui::View::default(),
            pending_view_command: None,
            pending_zoom: None,
            kerf_preview: false,
            kerf_preview_cache: None,
            gcode_preview_cache: preview_panel::GcodePreviewCache::default(),
            dry_run_waiting: false,
            kerf_draft: None,
            kerf_draft_source: None,
            pressure_before: None,
            speed_before: None,
            preview_dim_before: None,
            zoom_before: None,
            guide_preview: None,
            drag_origin: None,
            snap_lines: Vec::new(),
            snap_suspended: false,
            group_name_draft: None,
            canvas_hover_only: false,
            picker: pickers::Picker::from_env(),
            media_presets: media_presets::MediaPresetUi::default(),
            status,
            open_path: open_path.clone(),
            startup_raster,
            send_mode: false,
            theme,
            view_initialized: false,
            last_board: None,
            recent_files: recent_open.into_iter().collect(),
            mat: stencilcraft_machine::Mat::CameoPro24x24,
            selected_shape: None,
            pending_clipboard: Default::default(),
            object_clipboard: None,
            selected_shapes: Vec::new(),
            last_selection: Vec::new(),
            selected_layer: Some(0),
            open_geo_groups: Default::default(),
            entered_group: None,
            geo_selection: Selection::default(),
            geo_synced: Vec::new(),
            op_selection: Selection::default(),
            operation_highlight: None,
            open_ops: Default::default(),
            detached_ops: Default::default(),
            pending_profile_link: None,
            profile_link_dialog_open: false,
            pending_profile_apply: None,
            profile_apply_dialog_open: false,
            profile_edit: None,
            profile_edit_open: false,
            profile_color_popup: None,
            op_settings: None,
            op_settings_open: false,
            op_settings_engine: None,
            op_rename: None,
            op_rename_open: false,
            op_rename_text: String::new(),
            pending_bulk: None,
            bulk_dialog_open: false,
            assign_dialog: false,
            tag_popup: None,
            tag_popup_open: false,
            pending_hammer: None,
            color_popup: None,
            color_popup_engine: None,
            color_popup_value: egui::Color32::WHITE,
            color_popup_dirty: false,
            color_popup_open: false,
            profile_color_open: false,
            text_dialog: false,
            quit_requested: false,
            pending_quit: false,
            pending_revert: false,
            quit_confirmed: false,
            new_doc: new_doc::NewDocState::default(),
            saved_document,
            tabs: doc_tabs::DocTabs::default(),
            doc_title,
            text_family: String::new(),
            text_size: text_tool::DEFAULT_TEXT_SIZE_PT,
            text_fonts: Vec::new(),
            font_files: std::collections::BTreeMap::new(),
            glyphs_settings: craft_font_manager::glyphs::GlyphsPanelSettings::default(),
            text_style: text_tool::TextStyle::default(),
            text_session: None,
            pending_panel: None,
            effects: effects::EffectsState::default(),
            effect_preview: None,
            barcode: stencilcraft_engine::barcode::Barcode {
                symbology: stencilcraft_engine::barcode::Symbology::Qr,
                text: String::new(),
                x: 10.0,
                y: 10.0,
                width: 40.0,
                height: 15.0,
            },
            stores: library_panel::FileStores::default(),
            colour_hex_draft: String::new(),
            perforate: (3.0, 1.0),
            recolor_row: None,
            machine_action: None,
            saved_selections: Vec::new(),
            active_saved_selection: None,
            style_name_draft: String::new(),
            action_name_draft: String::new(),
            distort: None,
            pixscan: pixscan::PixScanState::default(),
            erase_colour: erase_colour::EraseColourState::default(),
            home: home::HomeState::default(),
            measure_line: None,
            spelling: None,
            find_replace: find_replace::FindReplaceState::default(),
            confirm_restore_defaults: false,
            import_error: None,
            last_shown_panel: None,
            print_preview: None,
            print_requested: false,
            about_open: false,
            file_info_open: false,
            custom_dictionary_open: false,
            custom_dictionary_draft: String::new(),
            split_grid: misc_panels::SplitGridDraft::default(),
            smart_punctuation: misc_panels::SmartPunctuationDraft::default(),
            tiled_export: misc_panels::TiledExportDraft::default(),
            keyboard_shortcuts_open: false,
            keyboard_shortcuts_filter: String::new(),
            #[cfg(not(target_arch = "wasm32"))]
            pending_reveal: None,
            presentation_mode: false,
            fullscreen: false,
            pending_fullscreen: None,
            design_file_reference: None,
            selection_name_draft: String::new(),
            mat_before_unload: None,
            pending_style: None,
            pending_perforate: false,
            canvas_drag_shape: None,
            canvas_selection_start: None,
            canvas_selection_additive: false,
            canvas_image_base: Vec::new(),
            selected_images: Vec::new(),
            canvas_selection_base: Vec::new(),
            drag_steps: 0,
            canvas_selection_points: Vec::new(),
            canvas_panning: false,
            last_drag_delta: egui::Vec2::ZERO,
            send: SendTab::default(),
            active_tool: ActiveTool::Select,
            rail_last_used: Tracked::new(LastUsed::default()),
            rail_slots: Tracked::new(build_tool_slots()),
            path_selection: PathSelection::default(),
            bezier_gesture_base: None,
            bezier_live_path: None,
            handles_shown: HandlesShown::Selected,
            pen_draft: None,
            pen_tool: craft_draw::ui::pen::PenTool::new(),
            pen_undo_requested: false,
            click_draft: None,
            image_textures: std::collections::HashMap::new(),
            selected_image: None,
            image_drag: None,
            trace_preview: None,
            trace_area_drag: None,
            trace_area_grab: None,
            box_part: None,
            box_preview: None,
            image_box_preview: None,
            arc_draft: None,
            freehand_stroke: None,
            shape_drag_start: None,
            shape_drag_current: None,
            ruler_origin: stencilcraft_geom::Point::ZERO,
            locale_numbers: LocaleNumbers::from_tag("en-US"),
            prefs,
            installed_lang: None,
            #[cfg(not(target_arch = "wasm32"))]
            settings_store: None,
            #[cfg(not(target_arch = "wasm32"))]
            workspace_path: None,
            #[cfg(not(target_arch = "wasm32"))]
            workspace_file_preserved: false,
            #[cfg(not(target_arch = "wasm32"))]
            workspace_dirty: false,
            #[cfg(not(target_arch = "wasm32"))]
            workspace_flush_on_release: false,
            in_dock_pass: false,
            dock_pass_ops: Vec::new(),
            control_port: None,
            control_token: None,
            control_jobs: None,
            control_hardware: None,
            synthetic_events: std::collections::VecDeque::new(),
            synthetic_pos: None,
            synthetic_settle: 0,
            panels: panels::PanelState::default(),
            nightly_session: nightly_session::shared(),
            unclean_notice_shown: false,
        }
    }

    /// Run queued `--control` requests against the document on screen. The socket
    /// hands work to the UI thread, so an agent edits what the user sees (and the
    /// user can undo it) instead of a private copy of the file.
    fn drain_control_requests(&mut self, ctx: &egui::Context) {
        if self.control_hardware.as_ref().is_some_and(|done| {
            matches!(
                done.try_recv(),
                Err(std::sync::mpsc::TryRecvError::Disconnected)
            )
        }) {
            self.control_hardware = None;
            self.send.busy = false;
        }
        let Some(jobs) = self.control_jobs.as_ref() else {
            return;
        };
        let mut pending = Vec::new();
        while let Some(job) = jobs.try_recv() {
            pending.push(job);
        }
        for job in pending {
            if let Some(offer) = job.hardware {
                if self.send.busy {
                    let _ = offer.send(Err(control::hardware_busy(&job.line)));
                } else {
                    let (done, finished) = std::sync::mpsc::channel();
                    self.send
                        .cancel
                        .store(false, std::sync::atomic::Ordering::Relaxed);
                    let work = control::HardwareWork {
                        doc: self.engine.doc.clone(),
                        cancel: self.send.cancel.clone(),
                        done,
                    };
                    if offer.send(Ok(work)).is_ok() {
                        self.send.busy = true;
                        self.control_hardware = Some(finished);
                    }
                }
                continue;
            }
            if let Some(reply) = control_access::request(ctx, &job.line) {
                let _ = job.reply.send(reply);
                continue;
            }
            if let Some(path) = screenshot_request(&job.line) {
                request_screenshot(ctx, path, job);
                continue;
            }
            if let Some(reply) = self.e2e_request(&job.line) {
                let _ = job.reply.send(reply);
                continue;
            }
            if let Some((id, ids)) = select_request(&job.line) {
                // Selection is view state, not a document command: the window owns it.
                self.set_selection(ids);
                let reply = serde_json::json!({"id": id, "ok": true, "result": {"selected": self.selected_shapes}});
                let _ = job.reply.send(reply.to_string());
                continue;
            }
            if let Some((id, kerf_preview, theme)) = view_request(&job.line) {
                if let Some(on) = kerf_preview {
                    self.kerf_preview = on;
                }
                if let Some(theme) = theme {
                    self.theme = theme;
                }
                let dark = self.theme == stencilcraft_ui_egui::ColorTheme::Dark;
                let reply = serde_json::json!({"id": id, "ok": true, "result": {
                    "kerf_preview": self.kerf_preview,
                    "theme": if dark { "dark" } else { "light" },
                }});
                let _ = job.reply.send(reply.to_string());
                continue;
            }
            let reply = self.handle_control_document_request(&job.line);
            let _ = job.reply.send(reply);
        }
        if let Some(jobs) = self.control_jobs.as_ref() {
            jobs.publish(&self.engine.doc);
        }
    }

    /// Run a control document command on the same live document as the UI. New/Open stage
    /// their result first so a failed request cannot replace the user's current tab.
    fn handle_control_document_request(&mut self, line: &str) -> String {
        let action = control_document_action(line);
        let replaces = matches!(
            action,
            Some(ControlDocumentAction::New | ControlDocumentAction::Open(_))
        );
        let prev_instance = self.engine.instance_id();
        let prev_revision = self.engine.revision();
        let engine = if replaces {
            stencilcraft_engine::Engine::new(stencilcraft_doc::Document {
                kerf: self.engine.doc.kerf.clone(),
                ..Default::default()
            })
        } else {
            std::mem::take(&mut self.engine)
        };
        let mut session = stencilcraft_mcp::Session::with_engine(engine).on_editor_thread();
        let reply = match session.handle_stdio_line(line) {
            Ok(Some(response)) => response,
            Ok(None) => String::new(),
            Err(e) => {
                self.status = format!("control: {e}");
                r#"{"id":null,"ok":false,"error":"internal control error"}"#.to_string()
            }
        };
        let engine = session.into_engine();
        let succeeded = action.is_some() && control_reply_succeeded(&reply);
        if replaces {
            if !succeeded {
                return reply;
            }
            if !self.tab_for_new_document() {
                return control_document_error(line, &self.status);
            }
        }
        self.engine = engine;
        self.retain_valid_selection();
        if replaces
            || self.engine.instance_id() != prev_instance
            || self.engine.revision() != prev_revision
        {
            self.clear_kerf_preview_state();
        } else {
            self.kerf_preview_cache = None;
        }
        // The G-code preview is keyed by engine instance and revision, so it follows a replaced
        // or edited document by itself and a read-only request leaves it alone.
        if succeeded {
            if replaces {
                self.set_selection([]);
                self.reset_geo_state();
                self.view_initialized = false;
                self.last_board = None;
            }
            self.saved_document = self.engine.doc.clone();
            self.new_doc.open = false;
            match action {
                Some(ControlDocumentAction::New) => {
                    self.open_path = None;
                }
                Some(ControlDocumentAction::Open(path)) => {
                    self.open_path = (std::path::Path::new(&path)
                        .extension()
                        .and_then(std::ffi::OsStr::to_str)
                        .is_some_and(|ext| {
                            ext.eq_ignore_ascii_case(stencilcraft_doc::FORMAT_EXTENSION)
                        }))
                    .then(|| path.clone());
                    self.record_recent_file(path);
                }
                Some(ControlDocumentAction::Save(path)) => {
                    self.open_path = Some(path.clone());
                    self.discard_own_snapshot();
                    self.record_recent_file(path);
                }
                None => {}
            }
        }
        reply
    }

    pub fn with_egui(mut self, cc: &eframe::CreationContext) -> Self {
        #[cfg(target_arch = "wasm32")]
        if let Some(prefs) = cc
            .storage
            .and_then(|storage| eframe::get_value(storage, "web_prefs"))
        {
            self.prefs = prefs;
            if self.prefs.starter_mode {
                self.workspace = starter_workspace();
            }
        }
        if let (Some(port), Some(token)) = (self.control_port, self.control_token.clone()) {
            let wake = framework::root_wake(&cc.egui_ctx);
            self.control_jobs = control::serve(port, token, move || wake.wake());
            if self.control_jobs.is_some() {
                control_access::install(&cc.egui_ctx);
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let location = if launch_profile::current().is_nightly() {
                profile::config_dir().map_or(Location::Memory, Location::Dir)
            } else {
                Location::Auto
            };
            let (mut store, _report) = SettingsStore::<UserPrefs>::open(location);
            self.prefs = store.get().clone();
            let migration = upgrade_profiles(&mut self.prefs);
            let mut save_error = None;
            if migration.changed() {
                let p = self.prefs.clone();
                store.update(|val| *val = p);
                save_error = store.flush().err().map(|error| error.to_string());
            }
            let unreadable =
                self.prefs.definitions.unreadable_len() + self.prefs.profiles.unreadable_len();
            let over_limit = operations::profile_limit_warning(
                self.prefs.profiles.len(),
                self.prefs.profile_limit,
            );
            if unreadable > 0
                || over_limit.is_some()
                || migration.unmigrated > 0
                || save_error.is_some()
            {
                let mut status = crate::i18n::fill(
                    "profiles: {unreadable} unreadable, {unmigrated} without a definition",
                    &[
                        ("unreadable", &unreadable.to_string()),
                        ("unmigrated", &migration.unmigrated.to_string()),
                    ],
                );
                if let Some(warning) = over_limit {
                    status.push_str(&format!("; {warning}"));
                }
                if let Some(error) = save_error {
                    status.push_str("; ");
                    status.push_str(&crate::i18n::fill(
                        "the migrated profiles were not saved: {error}",
                        &[("error", &error)],
                    ));
                }
                self.status = status;
            }
            self.stores = library_panel::FileStores::open();
            // A fresh install or unavailable saved profile has no identified machine.
            self.send.model = machine_catalog::DESIGN_ONLY;
            self.restore_machine_prefs();
            // The New Document dialog shown at start was opened before the preferences loaded.
            if self.new_doc.open {
                self.new_doc.choice.model = self.send.model;
                self.new_doc.choice.mat = self.mat;
                self.new_doc
                    .choice
                    .preparation_surface
                    .clone_from(&self.prefs.preparation_surface);
                self.new_doc.saved.clone_from(&self.prefs.saved_new);
            }
            if self.prefs.starter_mode {
                self.workspace = starter_workspace();
            }
            let default_ws = Arc::clone(&self.workspace);
            self.workspace_path =
                profile::config_dir().map(|dir| dir.join(workspace_store::FILE_NAME));
            if let Some(path) = &self.workspace_path {
                match workspace_store::load(path, &default_ws, panel_permissions) {
                    workspace_store::LoadOutcome::Loaded(ws) => {
                        self.workspace = Arc::new(ws);
                    }
                    workspace_store::LoadOutcome::Missing => {}
                    workspace_store::LoadOutcome::Preserved(reason) => {
                        log::warn!("saved workspace kept untouched: {reason}");
                        self.workspace_file_preserved = true;
                    }
                }
            }
            // The Library panel opens on its own with them: no status line to outstay it.
            if !self.stores.recovered.is_empty() {
                self.pending_panel = Some(WorkspacePanel::Library);
            }
            self.settings_store = Some(store);
            if !self.prefs.recent_files.is_empty() {
                self.recent_files = self.prefs.recent_files.clone();
            }
        }
        self.constrain_startup_raster();
        if self.recent_files.is_empty() {
            self.recent_files = cc
                .storage
                .and_then(|storage| eframe::get_value(storage, "recent_files"))
                .unwrap_or_default();
        }
        if let Some(path) = self.open_path.clone() {
            self.record_recent_file(path);
        }
        self.theme = if self.prefs.dark_theme {
            stencilcraft_ui_egui::ColorTheme::Dark
        } else {
            stencilcraft_ui_egui::ColorTheme::Light
        };
        self.sync_language(&cc.egui_ctx);
        self
    }

    /// Synchronizes thread-local UI language, dock tab specs, and language fonts from `prefs.language`.
    pub fn sync_language(&mut self, ctx: &egui::Context) {
        let lang = i18n::resolve(&self.prefs.language);
        i18n::set_current(lang);
        if self.installed_lang != Some(lang) {
            let lang_index = i18n::languages()
                .iter()
                .position(|entry| entry.lang == lang)
                .unwrap_or(0) as u32;
            self.panel_specs = Tracked::new(WorkspaceSpecs { lang_index });
            framework::install_fonts(ctx, lang);
            self.installed_lang = Some(lang);
        }
    }

    pub fn save_prefs(&mut self) {
        self.prefs.recent_files = self.recent_files.clone();
        self.prefs.dark_theme = self.theme == stencilcraft_ui_egui::ColorTheme::Dark;
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(store) = self.settings_store.as_mut() {
            let p = self.prefs.clone();
            store.update(|val| *val = p);
            if let Err(error) = store.flush() {
                log::warn!(
                    "save preferences failed: {}",
                    settings_error_category(&error)
                );
            }
        }
    }

    pub fn save_workspace(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.workspace_flush_on_release = false;
            if self.workspace_file_preserved {
                self.workspace_dirty = false;
                return;
            }
            let Some(path) = &self.workspace_path else {
                self.workspace_dirty = false;
                return;
            };
            match workspace_store::save(path, &self.workspace) {
                Ok(()) => self.workspace_dirty = false,
                Err(error) => {
                    self.workspace_dirty = true;
                    log::warn!("save workspace failed: {error}");
                }
            }
        }
    }

    /// Use the cutter model and material saved in the preferences.
    pub fn restore_machine_prefs(&mut self) {
        let id = self
            .prefs
            .machine_model
            .as_deref()
            .unwrap_or(machine_catalog::DESIGN_ONLY);
        if id == machine_catalog::DESIGN_ONLY {
            self.send.model = machine_catalog::DESIGN_ONLY;
        } else if let Some(model) = self
            .prefs
            .machine_model
            .as_deref()
            .and_then(machine_catalog::caps)
        {
            self.send.model = &model.id;
        }
        if let Some(mat) = self
            .prefs
            .mat_id
            .as_deref()
            .and_then(stencilcraft_machine::Mat::parse)
        {
            self.mat = mat;
        }
        self.mat = machine_catalog::compatible_mat(self.send.model, self.mat);
        if let Some(media) = self
            .prefs
            .media_id
            .and_then(stencilcraft_machine::Media::by_id)
        {
            self.send.media_index = machine_index_of_media(media.id);
            self.send.pressure_override = media.pressure.unwrap_or(10);
            self.send.speed_override = media.speed.unwrap_or(5);
        }
    }

    /// Manually choosing a preparation profile ends the old connection selection.
    fn select_machine(&mut self, id: &'static str) {
        if self.send.model != id {
            self.send.model = id;
            self.prefs.preparation_surface.clear();
            self.mat = machine_catalog::compatible_mat(id, self.mat);
            self.mat_before_unload = None;
            self.send.device.clear();
            self.send.bluetooth_address.clear();
            self.send.network_address.clear();
            self.send.manual_classic = false;
            self.send.firmware = None;
            self.send.summary = None;
            self.send.all_cutters = false;
            self.send.set_blade_depth = false;
        }
    }

    /// Save the cutter model and material when they change.
    pub fn remember_machine_prefs(&mut self) {
        let model = Some(self.send.model.to_string());
        let media = stencilcraft_machine::MEDIA_PRESETS
            .get(self.send.media_index)
            .map(|m| m.id);
        let mat = Some(self.mat.id().to_string());
        if self.prefs.machine_model != model
            || self.prefs.media_id != media
            || self.prefs.mat_id != mat
        {
            self.prefs.machine_model = model;
            self.prefs.media_id = media;
            self.prefs.mat_id = mat;
            self.save_prefs();
        }
    }

    /// Update the active cutting mat, constraining the board when `constrain_media` is
    /// enabled, and persist the mat preference.
    pub(crate) fn set_mat(&mut self, mat: stencilcraft_machine::Mat) {
        let mat = machine_catalog::compatible_mat(self.send.model, mat);
        let changed = mat != self.mat;
        self.mat = mat;
        if self.prefs.constrain_media {
            let (w, h) = (
                self.engine.doc.board.width_mm,
                self.engine.doc.board.height_mm,
            );
            let (cw, ch) = page_setup::constrain_to_mat(w, h, mat);
            if cw.is_finite()
                && ch.is_finite()
                && cw > 0.0
                && ch > 0.0
                && ((cw - w).abs() > 1e-9 || (ch - h).abs() > 1e-9)
            {
                self.run_command(Command::DocumentSetBoard {
                    width_mm: cw,
                    height_mm: ch,
                });
            }
        }
        if changed {
            self.remember_machine_prefs();
        }
    }

    fn constrained_raster_board(&self, board: &stencilcraft_doc::Board) -> Option<(f64, f64)> {
        if !self.prefs.constrain_media {
            return None;
        }
        let mat = machine_catalog::compatible_mat(self.send.model, self.mat);
        let (w, h) = page_setup::constrain_to_mat(board.width_mm, board.height_mm, mat);
        (w.is_finite()
            && h.is_finite()
            && w > 0.0
            && h > 0.0
            && ((w - board.width_mm).abs() > 1e-9 || (h - board.height_mm).abs() > 1e-9))
            .then_some((w, h))
    }

    /// Apply `constrain_media` to a raster opened on the command line once saved machine
    /// and mat preferences have been restored.
    pub(crate) fn constrain_startup_raster(&mut self) {
        if !std::mem::take(&mut self.startup_raster) {
            return;
        }
        if let Some((w, h)) = self.constrained_raster_board(&self.engine.doc.board) {
            self.engine.doc.board.width_mm = w;
            self.engine.doc.board.height_mm = h;
            self.saved_document = self.engine.doc.clone();
            self.view_initialized = false;
            self.last_board = None;
        }
    }

    /// Show `panel` as Preferences › Panel Mode says: as a tab (Flexible), alone in its group
    /// (Single), or stacked under the panel shown before it (Multiple).
    pub fn show_panel(&mut self, panel: WorkspacePanel) {
        let previous = self.last_shown_panel;
        let panel_mode = self.prefs.panel_mode;
        if let Err(error) = apply_show_panel(&mut self.workspace, panel, panel_mode, previous) {
            self.status = format!("could not show panel: {error}");
            return;
        }
        self.last_shown_panel = Some(panel);
        if self.in_dock_pass {
            self.dock_pass_ops.push(DockPassWorkspaceOp::ShowPanel {
                panel,
                panel_mode,
                previous,
            });
            #[cfg(not(target_arch = "wasm32"))]
            {
                self.workspace_dirty = true;
                self.workspace_flush_on_release = true;
            }
        } else {
            self.save_workspace();
        }
    }

    pub fn close_panel(&mut self, panel: WorkspacePanel) {
        let action = craft_behavior::dock::Action::close(panel);
        if let Err(error) =
            Arc::make_mut(&mut self.workspace).apply(action, false, panel_permissions)
        {
            self.status = format!("could not close panel: {error}");
            return;
        }
        if self.in_dock_pass {
            self.dock_pass_ops
                .push(DockPassWorkspaceOp::ClosePanel(panel));
            #[cfg(not(target_arch = "wasm32"))]
            {
                self.workspace_dirty = true;
                self.workspace_flush_on_release = true;
            }
        } else {
            self.save_workspace();
        }
    }

    /// Switch to Make and bring Properties forward: the Send controls live in that panel,
    /// which may sit behind another tab (Geometry is the default). Returns `false` when the
    /// panel could not be activated, so a caller that queued work for it can cancel.
    #[cfg(target_arch = "wasm32")]
    pub fn show_send(&mut self) -> bool {
        self.web_unavailable();
        false
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn show_send(&mut self) -> bool {
        use craft_behavior::dock::Action;
        self.send_mode = true;
        if self.workspace.layout().contains(&WorkspacePanel::Inspector) {
            if let Err(error) = Arc::make_mut(&mut self.workspace).apply(
                Action::activate(WorkspacePanel::Inspector),
                false,
                panel_permissions,
            ) {
                self.status = format!("could not show panel: {error}");
                return false;
            }
            if self.in_dock_pass {
                self.dock_pass_ops
                    .push(DockPassWorkspaceOp::ActivateInspector);
                self.workspace_dirty = true;
                self.workspace_flush_on_release = true;
            } else {
                self.save_workspace();
            }
        } else {
            self.show_panel(WorkspacePanel::Inspector);
        }
        true
    }

    /// Keep the firmware version a send reported (trimmed, at most 64 characters).
    pub fn note_firmware(&mut self, value: &serde_json::Value) -> Option<String> {
        let firmware = value["firmware"]
            .as_str()
            .map(|f| f.trim().chars().take(64).collect::<String>())
            .filter(|f| !f.is_empty())?;
        self.send.firmware = Some(firmware.clone());
        Some(firmware)
    }

    /// Preferences › Restore Factory Defaults (Silhouette's Advanced tab): every setting back
    /// to its default and the panels reset. The person's own things stay: recent files and
    /// fonts, saved New Document presets, graphic styles, recorded actions and dictionary words.
    pub fn restore_factory_defaults(&mut self) {
        let old = std::mem::take(&mut self.prefs);
        self.prefs.recent_files = old.recent_files;
        self.prefs.recent_fonts = old.recent_fonts;
        self.prefs.recent_new = old.recent_new;
        self.prefs.saved_new = old.saved_new;
        self.prefs.media_presets = old.media_presets;
        self.prefs.graphic_styles = old.graphic_styles;
        self.prefs.actions = old.actions;
        self.prefs.spelling_words = old.spelling_words;
        self.theme = if self.prefs.dark_theme {
            stencilcraft_ui_egui::ColorTheme::Dark
        } else {
            stencilcraft_ui_egui::ColorTheme::Light
        };
        self.reset_workspace();
        self.save_prefs();
        self.status = "preferences restored to their defaults".to_string();
    }

    pub(crate) fn apply_default_workspace(&mut self, clear_preserved: bool) {
        self.workspace = if self.prefs.starter_mode {
            starter_workspace()
        } else {
            default_workspace()
        };
        #[cfg(not(target_arch = "wasm32"))]
        if clear_preserved {
            self.workspace_file_preserved = false;
        }
        if self.in_dock_pass {
            self.dock_pass_ops.clear();
            self.dock_pass_ops.push(DockPassWorkspaceOp::ResetLayout);
            #[cfg(not(target_arch = "wasm32"))]
            {
                self.workspace_dirty = true;
                self.workspace_flush_on_release = true;
            }
        } else {
            self.save_workspace();
        }
        self.status = "panel layout restored".to_string();
    }

    pub fn reset_workspace(&mut self) {
        self.apply_default_workspace(true);
    }

    /// Whether every guide is locked (and there is at least one): View › Guides › Lock Guides.
    pub fn guides_locked(&self) -> bool {
        let guides = &self.engine.doc.guides;
        !guides.is_empty() && guides.iter().all(|g| g.locked)
    }

    /// Change snapping settings through `snap.set`, leaving the fields `edit` doesn't set.
    fn run_snap_set(&mut self, edit: impl FnOnce(&mut SnapToggles)) {
        let mut t = SnapToggles::default();
        edit(&mut t);
        self.run_command(Command::Document(DocumentCommand::SnapSet {
            grid: t.grid,
            guides: None,
            objects: t.objects,
            spacing: t.spacing,
            points: t.points,
            tolerance_mm: None,
        }));
    }

    pub fn run_command(&mut self, command: Command) {
        let _ = self.run_command_result(command);
    }

    /// Runs `command`, applies the document-mutation side effects, and returns the engine
    /// result so a caller that creates several operations can report each command's outcome.
    pub(crate) fn run_command_result(
        &mut self,
        command: Command,
    ) -> Result<stencilcraft_engine::Effect, stencilcraft_engine::EngineError> {
        let is_document = matches!(&command, Command::Document(_));
        match self.engine.run(command) {
            Ok(effect) => {
                self.status = "done".to_string();
                if is_document {
                    // A document mutation invalidates a highlighted operation, and
                    // selected operation rows whose operation it removed.
                    self.operation_highlight = None;
                    self.prune_operation_selection();
                }
                Ok(effect)
            }
            Err(e) => {
                self.status = e.to_string();
                Err(e)
            }
        }
    }

    pub fn save_to(&mut self, path: String) {
        if let Some(other) = self.tab_with_path(&path)
            && other != self.tabs.active
        {
            self.status = "Choose a different file; this document is already open".to_owned();
            return;
        }
        match stencilcraft_doc::save_to(&self.engine.doc, &path) {
            Ok(()) => {
                self.open_path = Some(path.clone());
                if let Some(title) = file_stem_title(&path) {
                    self.doc_title = title;
                }
                self.saved_document = self.engine.doc.clone();
                self.discard_own_snapshot();
                self.record_recent_file(path);
                self.status = "saved".to_string();
            }
            Err(e) => self.status = e.to_string(),
        }
    }

    pub fn record_recent_file(&mut self, path: String) {
        let path = std::fs::canonicalize(&path)
            .unwrap_or_else(|_| std::path::PathBuf::from(path))
            .to_string_lossy()
            .into_owned();
        self.recent_files.retain(|recent| recent != &path);
        self.recent_files.insert(0, path);
        self.recent_files.truncate(8);
        self.save_prefs();
    }

    /// Records the board size the view is framed for. Returns true when the size is new,
    /// which the canvas turns into a `Fit` so a resized canvas is framed instead of
    /// leaving the artwork wherever the old sheet happened to place it.
    pub fn note_board_size(&mut self, width_mm: f64, height_mm: f64) -> bool {
        let board = (width_mm, height_mm);
        if self.last_board == Some(board) {
            return false;
        }
        self.last_board = Some(board);
        true
    }

    /// Open the file at `path`: its tab when it is open already, else the live tab when it is
    /// blank, else a new tab.
    /// File › Show in Folder: reveal the active saved document in the OS file manager.
    pub fn show_in_folder(&mut self) {
        #[cfg(target_arch = "wasm32")]
        {
            self.web_unavailable();
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let Some(path) = self.open_path.as_deref().map(std::path::PathBuf::from) else {
                self.status = i18n::t("Save the document before showing it in a folder.");
                return;
            };
            let (tx, rx) = std::sync::mpsc::channel();
            self.pending_reveal = Some(rx);
            std::thread::spawn(move || {
                let _ = tx.send(craft_platform::open::reveal(&path));
            });
        }
    }

    pub fn open_document(&mut self, path: &str) {
        if let Some(id) = self.tab_with_path(path) {
            self.switch_tab(id);
            self.status = format!("{path} is open");
            return;
        }
        let options = self.import_options_for(std::path::Path::new(path));
        match load_document_from_path(path, &options) {
            Ok(mut opened) => {
                if opened.is_raster
                    && let Some((w, h)) = self.constrained_raster_board(&opened.doc.board)
                {
                    opened.doc.board.width_mm = w;
                    opened.doc.board.height_mm = h;
                }
                let writable = opened.writable.then_some(path);
                if !self.install_opened_document(opened.doc, writable, Some(path)) {
                    return;
                }
                self.record_recent_file(path.to_string());
                self.status = match opened.source_kind {
                    Some(kind) => {
                        format!("opened {path} ({kind}); Save writes a StencilCraft file")
                    }
                    None => format!("opened {path}"),
                };
                self.status = with_warnings(std::mem::take(&mut self.status), &opened.warnings);
            }
            Err(error) => self.status = format!("open: {error}"),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn open_dropped_path(&mut self, path: std::path::PathBuf) {
        self.home.shown = false;
        if is_raster_path(&path) {
            self.import_image(path);
        } else {
            self.open_document(&path.to_string_lossy());
        }
    }

    /// Install a decoded document in the editor. Only hosts that can overwrite the source
    /// supply `writable_path`; imported formats and browser picks still pass `source_path`
    /// so the tab title reflects the opened file name.
    fn install_opened_document(
        &mut self,
        doc: stencilcraft_doc::Document,
        writable_path: Option<&str>,
        source_path: Option<&str>,
    ) -> bool {
        if !self.tab_for_new_document() {
            return false;
        }
        self.end_live_drafts();
        self.engine = stencilcraft_engine::Engine::new(doc);
        #[cfg(target_arch = "wasm32")]
        self.invalidate_web_imports();
        self.saved_document = self.engine.doc.clone();
        if let Some(title) = source_path.or(writable_path).and_then(file_stem_title) {
            self.doc_title = title;
        }
        self.set_selection([]);
        self.last_selection.clear();
        self.selected_image = None;
        self.reset_geo_state();
        self.open_path = writable_path.map(str::to_owned);
        self.startup_raster = false;
        self.view_initialized = false;
        self.last_board = None;
        self.clear_kerf_preview_state();
        self.gcode_preview_cache = Default::default();
        true
    }

    pub(crate) fn clear_kerf_preview_state(&mut self) {
        self.kerf_preview_cache = None;
        self.kerf_draft = None;
        self.kerf_draft_source = None;
    }

    fn commit_pending_options_bar_kerf(&mut self) {
        if self.kerf_draft_source != Some(KerfDraftSource::OptionsBar) {
            return;
        }
        let pending = self.kerf_draft.take();
        self.kerf_draft_source = None;
        if let Some(k) = pending
            && k.is_finite()
            && k >= 0.0
            && (k - self.engine.doc.kerf.width_mm).abs() > 1e-12
        {
            self.run_command(Command::KerfSet { width_mm: k });
        }
    }

    fn kerf_ui_max_mm(&self) -> f64 {
        let current = self.engine.doc.kerf.width_mm;
        if current.is_finite() && current > panels::MAX_KERF_MM {
            current
        } else {
            panels::MAX_KERF_MM
        }
    }

    pub fn update_kerf_preview_cache(&mut self, doc: &stencilcraft_doc::Document) -> bool {
        let unchanged_geometry = self.kerf_preview_cache.as_ref().is_some_and(|cache| {
            cache.kerf_width_mm == doc.kerf.width_mm
                && cache.source.layers.len() == doc.layers.len()
                && cache.source.operations.len() == doc.operations.len()
                && cache
                    .source
                    .operations
                    .iter()
                    .zip(&doc.operations)
                    .all(|(old, new)| {
                        old.id == new.id
                            && old.kind == new.kind
                            && old.members == new.members
                            && old.settings.kerf_mm == new.settings.kerf_mm
                    })
                && cache
                    .source
                    .layers
                    .iter()
                    .zip(&doc.layers)
                    .all(|(old, new)| {
                        old.members == new.members
                            && old.members.iter().all(|id| {
                                let Some(a) = cache.source.get_shape(*id) else {
                                    return false;
                                };
                                let Some(b) = doc.get_shape(*id) else {
                                    return false;
                                };
                                a.id == b.id
                                    && a.path == b.path
                                    && stencilcraft_engine::document::style_of_shape(
                                        &cache.source,
                                        *id,
                                    ) == stencilcraft_engine::document::style_of_shape(doc, *id)
                            })
                    })
        });

        if unchanged_geometry {
            if let Some(cache) = self.kerf_preview_cache.as_mut()
                && let Ok(preview) = &mut cache.preview
            {
                preview.board = doc.board.clone();
                preview.kerf = doc.kerf.clone();
                preview.grid = doc.grid.clone();
                preview.images = doc.images.clone();
                preview.operations = doc.operations.clone();
                preview.next_shape_id = doc.next_shape_id;
                for (preview_layer, source_layer) in preview.layers.iter_mut().zip(&doc.layers) {
                    preview_layer.name.clone_from(&source_layer.name);
                    preview_layer.visible = source_layer.visible;
                    preview_layer.locked = source_layer.locked;
                }
                for shape in &mut preview.shapes {
                    if let Some(src) = doc.get_shape(shape.id) {
                        shape.hidden = src.hidden;
                        shape.locked = src.locked;
                        shape.production = src.production.clone();
                    }
                }
            }
            return false;
        }
        let preview = stencilcraft_kerf::apply(doc, 4.0).map_err(|error| error.to_string());
        self.kerf_preview_cache = Some(KerfPreviewCache {
            source: doc.clone(),
            kerf_width_mm: doc.kerf.width_mm,
            preview,
        });
        true
    }

    /// The group the selection is, when it is exactly one whole outermost group.
    pub fn selected_group(&self) -> Option<u64> {
        let first = *self.selected_shapes.first()?;
        let group = self.outer_group(first)?;
        let mut members = self.engine.doc.group_shapes(group);
        let mut selected = self.selected_shapes.clone();
        members.sort_unstable();
        selected.sort_unstable();
        (members == selected).then_some(group)
    }

    /// Rename group `id` (one undo step); a blank name clears it.
    pub fn rename_group(&mut self, id: u64, name: &str) {
        let name: String = name.trim().chars().take(MAX_GROUP_NAME).collect();
        let selection = self.selected_shapes.clone();
        self.run_command(Command::Document(DocumentCommand::GroupRename { id, name }));
        self.set_selection(selection);
    }

    /// The outermost group holding shape `id`, if it is grouped.
    fn outer_group(&self, id: u64) -> Option<u64> {
        self.engine
            .doc
            .group_chain(stencilcraft_doc::GroupChild::Shape(id))
            .first()
            .copied()
    }

    /// `id` and, when it is grouped, every other shape of its outermost group: what a click on
    /// a grouped shape selects in Silhouette.
    fn with_group(&self, id: u64) -> Vec<u64> {
        match self.outer_group(id) {
            Some(group) => self.engine.doc.group_shapes(group),
            None => vec![id],
        }
    }

    /// Select `ids`, widened to whole groups (a group is selected as one object).
    pub fn set_selection(&mut self, ids: impl IntoIterator<Item = u64>) {
        // Any selection change (canvas press, box/lasso, Esc) drops the
        // non-operable operation highlight.
        self.operation_highlight = None;
        let ids: Vec<u64> = ids.into_iter().flat_map(|id| self.with_group(id)).collect();
        self.select_exact(ids);
        // A new selection replaces the picked images too (Deselect, Esc, a click on a shape).
        // A caller that wants images beside the shapes picks them after this call.
        self.selected_images.clear();
        self.selected_image = None;
    }

    pub fn select_latest_shape(&mut self) {
        if let Some(id) = self.engine.doc.next_shape_id.checked_sub(1) {
            self.set_selection([id]);
        }
    }

    /// Drop selected ids that no longer exist or can no longer be selected. Runs every
    /// frame, so it changes nothing (no group widening, no highlight reset) while the
    /// selection is still valid.
    pub fn retain_valid_selection(&mut self) {
        let valid: Vec<u64> = self
            .selected_shapes
            .iter()
            .copied()
            .filter(|id| {
                self.engine
                    .doc
                    .get_shape(*id)
                    .is_some_and(stencilcraft_ui_egui::is_selectable)
            })
            .collect();
        if valid != self.selected_shapes {
            self.select_exact(valid);
        }
        // An undone placement or another document can leave the picked image gone.
        if let Some(id) = self.selected_image
            && self.engine.doc.get_image(id).is_none()
        {
            self.selected_image = None;
        }
        let before = self.selected_images.len();
        self.selected_images
            .retain(|id| self.engine.doc.get_image(*id).is_some());
        if self.selected_images.len() != before {
            self.selected_image = self.selected_images.last().copied();
        }
    }

    pub fn select_all_shapes(&mut self) {
        let ids = self
            .engine
            .doc
            .shapes()
            .map(|shape| shape.id)
            .collect::<Vec<_>>();
        self.set_selection(ids);
        // Select All takes the placed images too, so a following Nesting (or delete, or zoom
        // to selection) works on everything on the page.
        self.selected_images = self
            .engine
            .doc
            .images
            .iter()
            .map(|image| image.id)
            .collect();
        if self.selected_shapes.is_empty() {
            self.selected_image = self.selected_images.last().copied();
        }
    }

    /// One screen pixel in millimetres at the current zoom.
    fn screen_px_mm(&self) -> f64 {
        1.0 / f64::from(self.view.zoom.max(f32::EPSILON))
    }

    /// Duplicate the selection beside itself, 40 screen pixels to the right, as Silhouette does
    /// (the copy is easy to see and grab); the copies become the selection.
    pub fn duplicate_selection(&mut self) {
        let ids = self.selected_shapes.clone();
        let dx_mm = 40.0 * self.screen_px_mm();
        self.select_added(Command::ShapesDuplicate {
            ids,
            dx_mm,
            dy_mm: 0.0,
        });
    }

    /// Run a command that adds shapes and select what it added.
    fn select_added(&mut self, command: Command) {
        match self.engine.run(command) {
            Ok(stencilcraft_engine::Effect::ShapesAdded { ids }) => {
                self.path_selection = PathSelection::default();
                self.set_selection(ids);
                self.status = "done".to_string();
            }
            // One new shape (a Combine, a Flatten): select it too.
            Ok(stencilcraft_engine::Effect::ShapeAdded { id }) => {
                self.path_selection = PathSelection::default();
                self.set_selection([id]);
                self.status = "done".to_string();
            }
            Ok(_) => self.status = "done".to_string(),
            Err(error) => self.status = error.to_string(),
        }
    }

    /// Copy the selected shapes or image to the clipboard (Craft Objects + SVG/PNG when
    /// available, falling back to plain SVG + in-app clipboard in headless tests).
    fn copy_selection_to_clipboard(&mut self, ctx: &egui::Context) {
        if self.selected_shapes.is_empty()
            && self.selected_image.is_none()
            && self.selected_images.is_empty()
        {
            return;
        }
        if self.object_clipboard.is_none()
            && !self.selected_shapes.is_empty()
            && let Some(svg) = self.selection_svg()
        {
            use craft_ui::runtime::commands::{ClipItem, ClipboardHandle};
            ClipboardHandle::of(ctx).put(&[ClipItem::Text(svg.into())]);
        }
        self.clipboard_copy();
    }

    /// Cut the selected shapes or image to the clipboard.
    fn cut_selection_to_clipboard(&mut self, ctx: &egui::Context) {
        if self.selected_shapes.is_empty()
            && self.selected_image.is_none()
            && self.selected_images.is_empty()
        {
            return;
        }
        if self.object_clipboard.is_none()
            && !self.selected_shapes.is_empty()
            && let Some(svg) = self.selection_svg()
        {
            use craft_ui::runtime::commands::{ClipItem, ClipboardHandle};
            ClipboardHandle::of(ctx).put(&[ClipItem::Text(svg.into())]);
        }
        self.clipboard_cut();
    }

    /// The desktop backend routes clipboard commands separately from key presses.
    fn handle_clipboard_events(
        &mut self,
        ctx: &egui::Context,
        mut commands: framework::ClipboardCommands,
    ) -> bool {
        if !menus::native::canvas_editing(self, ctx) {
            return false;
        }
        ctx.input_mut(|input| commands.take_from(&mut input.events));
        let framework::ClipboardCommands { cut, copy, paste } = commands;
        if cut {
            self.cut_selection_to_clipboard(ctx);
        } else if copy {
            self.copy_selection_to_clipboard(ctx);
        }
        if paste {
            let mode = if craft_ui::runtime::pointer::mods(ctx).shift {
                stencilcraft_engine::document::PasteMode::InPlace
            } else {
                stencilcraft_engine::document::PasteMode::Offset
            };
            self.clipboard_paste(mode);
        }
        cut || copy || paste
    }

    /// The selected shapes as an SVG document, for the system clipboard.
    fn selection_svg(&self) -> Option<String> {
        // Production passes can omit a shape or run it more than once.
        // Give the SVG writer a single temporary pass in artwork order.
        let source = &self.engine.doc;
        let mut doc = stencilcraft_doc::Document {
            board: source.board.clone(),
            next_shape_id: source.next_shape_id,
            ..Default::default()
        };
        let selected = stencilcraft_engine::document::back_to_front(
            source,
            self.selected_shapes.iter().copied(),
        );
        for shape in selected
            .into_iter()
            .filter_map(|id| source.get_shape(id))
            .filter(|s| !s.hidden)
        {
            let path = shape.cut_path();
            if path.segments().next().is_none() {
                continue;
            }
            let mut copy = shape.clone();
            copy.path = path.into_owned();
            copy.production.hidden_contours.clear();
            doc.shapes.push(copy);
        }
        if doc.shapes.is_empty() {
            return None;
        }
        let members: Vec<_> = doc.shapes().map(|shape| shape.id).collect();
        doc.layers.first_mut()?.members.clone_from(&members);
        doc.operations.push(stencilcraft_doc::Operation {
            id: 1,
            name: "Selection".into(),
            kind: stencilcraft_doc::OperationKind::Cut,
            settings: Default::default(),
            color: None,
            visible: true,
            locked: false,
            members,
            icon: None,
        });
        let bytes = stencilcraft_import::write_document(&doc, "svg", 300.0).ok()?;
        String::from_utf8(bytes).ok()
    }

    /// Group the selection (Silhouette's Group, Cmd+G): its loose shapes and the outermost
    /// groups it holds become one group, which then selects as one object.
    pub fn group_selection(&mut self) {
        let mut ids = Vec::new();
        let mut groups = Vec::new();
        for &id in &self.selected_shapes {
            match self.outer_group(id) {
                Some(group) if !groups.contains(&group) => groups.push(group),
                Some(_) => {}
                None => ids.push(id),
            }
        }
        if ids.len() + groups.len() < 2 {
            self.status = "select two or more objects to group".to_string();
            return;
        }
        self.run_command(Command::Document(DocumentCommand::GroupCreate {
            ids,
            groups,
            name: String::new(),
        }));
        self.status = "grouped".to_string();
    }

    /// Ungroup (Cmd+Shift+G): dissolve the selected outermost groups so their parts select on
    /// their own. As in Silhouette, ungrouping a compound path releases it into its contours.
    pub fn ungroup_selection(&mut self) {
        let mut groups = Vec::new();
        let mut loose = Vec::new();
        for &id in &self.selected_shapes {
            match self.outer_group(id) {
                Some(group) if !groups.contains(&group) => groups.push(group),
                Some(_) => {}
                None => loose.push(id),
            }
        }
        let keep = self.selected_shapes.clone();
        for group in groups {
            self.run_command(Command::Document(DocumentCommand::GroupUngroup {
                id: group,
            }));
        }
        let compound: Vec<u64> = loose
            .into_iter()
            .filter(|id| {
                self.engine.doc.get_shape(*id).is_some_and(|shape| {
                    stencilcraft_ui_egui::bezpath_to_edit_subpaths(&shape.path).len() > 1
                })
            })
            .collect();
        let mut selection = keep;
        if !compound.is_empty() {
            match self
                .engine
                .run(Command::ShapesReleaseCompound { ids: compound })
            {
                Ok(stencilcraft_engine::Effect::ShapesAdded { ids }) => selection.extend(ids),
                Ok(_) => {}
                Err(error) => self.status = error.to_string(),
            }
        }
        // The parts stay selected, now as separate objects.
        self.set_selection(selection);
        self.status = "ungrouped".to_string();
    }

    /// Selected shapes that are live text.
    pub fn selected_text_ids(&self) -> impl Iterator<Item = u64> + '_ {
        self.selected_shapes.iter().copied().filter(|id| {
            self.engine
                .doc
                .get_shape(*id)
                .is_some_and(|shape| shape.text.is_some())
        })
    }

    /// Select the next selectable shape above (or below) the selection in stacking order,
    /// across layers; at the end of the stack the selection stays.
    pub fn select_next_object(&mut self, above: bool) {
        let order: Vec<u64> = self
            .engine
            .doc
            .layers
            .iter()
            .filter(|layer| layer.visible && !layer.locked)
            .flat_map(|layer| {
                layer
                    .members
                    .iter()
                    .filter_map(|id| self.engine.doc.get_shape(*id))
            })
            .filter(|shape| stencilcraft_ui_egui::is_selectable(shape))
            .map(|shape| shape.id)
            .collect();
        let positions = order
            .iter()
            .enumerate()
            .filter(|(_, id)| self.selected_shapes.contains(id))
            .map(|(i, _)| i);
        let next = if above {
            positions.max().and_then(|i| order.get(i.saturating_add(1)))
        } else {
            positions
                .min()
                .and_then(|i| i.checked_sub(1))
                .and_then(|i| order.get(i))
        };
        if let Some(&id) = next {
            self.set_selection([id]);
        }
    }

    /// Arrow keys move the selection by screen pixels, so the step suits the zoom (Silhouette:
    /// about 2 px, 16 px with Shift). One undo step per press.
    pub fn nudge_selection(&mut self, dx_px: f64, dy_px: f64) {
        if self.selected_shapes.is_empty() {
            return;
        }
        let px = self.screen_px_mm();
        self.run_command(Command::ShapesTransform {
            ids: self.selected_shapes.clone(),
            dx_mm: dx_px * px,
            dy_mm: dy_px * px,
            scale_x: 1.0,
            scale_y: 1.0,
            degrees: 0.0,
        });
    }

    /// Pans the canvas view by `dx_px`/`dy_px` screen pixels (positive moves the viewport
    /// right/down over the board). Guarded against non-finite or non-positive zoom.
    pub fn pan_canvas_by_px(&mut self, dx_px: f32, dy_px: f32) {
        let zoom = self.view.zoom;
        if !zoom.is_finite() || zoom <= 0.0 || !dx_px.is_finite() || !dy_px.is_finite() {
            return;
        }
        self.view.pan_mm += egui::vec2(dx_px / zoom, dy_px / zoom);
    }

    /// Applies an arrow-key step in screen axes: pans the canvas when nothing is selected, or
    /// nudges the selected shapes otherwise.
    fn apply_arrow_step(&mut self, dx: f64, dy: f64, shift: bool) {
        if self.selected_shapes.is_empty() {
            let step = if shift { 160.0 } else { 40.0 };
            self.pan_canvas_by_px(dx as f32 * step, dy as f32 * step);
        } else {
            let step = if shift { 16.0 } else { 2.0 };
            self.nudge_selection(dx * step, dy * step);
        }
    }

    /// Move the dragged selection so its bounds sit `total_screen` from where the drag
    /// began, snapped by `snap.point` (grid, guides, objects, spacing, points as the
    /// document's snap settings say). The snap's lines become the smart guides.
    /// `p` snapped to the grid, guides, objects and points the document's snap settings
    /// turn on (drawing snaps like moving); the smart-guide lines are kept for painting.
    /// Resizing the selection box snaps its moving edges (Silhouette's snapping applies to
    /// resizes too). Only plain scales snap; rotations pass through. A proportional (corner)
    /// resize keeps its proportions: the axis that snapped sets the scale for both.
    pub fn snap_box_scale(
        &mut self,
        bounds: stencilcraft_geom::Rect,
        affine: craft_behavior::kurbo::Affine,
    ) -> craft_behavior::kurbo::Affine {
        use craft_behavior::kurbo::Affine;
        let [sx, b, c, sy, _, _] = affine.as_coeffs();
        // A move (the arrow keys' nudge) keeps its exact step and leaves no smart guides.
        if (sx - 1.0).abs() < 1e-12
            && (sy - 1.0).abs() < 1e-12
            && b.abs() < 1e-12
            && c.abs() < 1e-12
        {
            self.snap_lines.clear();
            return affine;
        }
        if b.abs() > 1e-9 || c.abs() > 1e-9 || !(sx > 0.0 && sy > 0.0) {
            return affine;
        }
        let moved = affine.transform_rect_bbox(bounds);
        let proportional = (sx - sy).abs() < 1e-9 && (sx - 1.0).abs() > 1e-12;
        // The moving edge on each axis: the one that went further.
        let x_moves = (moved.x0 - bounds.x0).abs() > 1e-9 || (moved.x1 - bounds.x1).abs() > 1e-9;
        let y_moves = (moved.y0 - bounds.y0).abs() > 1e-9 || (moved.y1 - bounds.y1).abs() > 1e-9;
        let left = (moved.x0 - bounds.x0).abs() > (moved.x1 - bounds.x1).abs();
        let top = (moved.y0 - bounds.y0).abs() > (moved.y1 - bounds.y1).abs();
        let (mx, my) = (
            if left { moved.x0 } else { moved.x1 },
            if top { moved.y0 } else { moved.y1 },
        );
        let snapped = self.snap_world_point(stencilcraft_geom::Point::new(mx, my));
        let mut out = moved;
        if x_moves {
            if left {
                out.x0 = snapped.x
            } else {
                out.x1 = snapped.x
            }
        }
        if y_moves {
            if top {
                out.y0 = snapped.y
            } else {
                out.y1 = snapped.y
            }
        }
        if proportional && out != moved {
            // The axis that snapped (x first) sets one scale for both.
            let scale = if (snapped.x - mx).abs() > 1e-12 {
                out.width() / bounds.width()
            } else {
                out.height() / bounds.height()
            };
            let (w, h) = (bounds.width() * scale, bounds.height() * scale);
            out = if left {
                out.with_origin((moved.x1 - w, out.y0))
                    .with_size((w, out.height()))
            } else {
                out.with_size((w, out.height()))
            };
            out = if top {
                out.with_origin((out.x0, moved.y1 - h))
                    .with_size((out.width(), h))
            } else {
                out.with_size((out.width(), h))
            };
        }
        if !(out.width() > 1e-9 && out.height() > 1e-9) {
            return affine;
        }
        let (nsx, nsy) = (out.width() / bounds.width(), out.height() / bounds.height());
        let candidate = Affine::new([
            nsx,
            0.0,
            0.0,
            nsy,
            out.x0 - bounds.x0 * nsx,
            out.y0 - bounds.y0 * nsy,
        ]);
        if candidate.as_coeffs().iter().all(|v| v.is_finite()) {
            candidate
        } else {
            affine
        }
    }

    pub fn snap_world_point(&mut self, p: stencilcraft_geom::Point) -> stencilcraft_geom::Point {
        let snap = &self.engine.doc.snap;
        if self.snap_suspended || !(snap.grid || snap.guides || snap.objects || snap.points) {
            self.snap_lines.clear();
            return p;
        }
        let query = stencilcraft_engine::document::SnapQuery {
            x: p.x,
            y: p.y,
            width: 0.0,
            height: 0.0,
            exclude: Vec::new(),
            tolerance_mm: None,
            within_media: self.prefs.snap_within_media,
        };
        match self
            .engine
            .run(Command::Document(DocumentCommand::SnapPoint(query)))
        {
            Ok(stencilcraft_engine::Effect::Document(
                stencilcraft_engine::document::DocumentEffect::Snap(r),
            )) if r.x.is_finite() && r.y.is_finite() => {
                self.snap_lines = r
                    .lines
                    .iter()
                    .map(|l| {
                        (
                            stencilcraft_geom::Point::new(l.from[0], l.from[1]),
                            stencilcraft_geom::Point::new(l.to[0], l.to[1]),
                        )
                    })
                    .collect();
                stencilcraft_geom::Point::new(r.x, r.y)
            }
            _ => p,
        }
    }

    pub fn drag_selection_to(&mut self, id: u64, total_screen: egui::Vec2) {
        let Some(origin) = self.drag_origin else {
            return;
        };
        let d = self.view.screen_delta_to_world(total_screen);
        let (mut x, mut y) = (origin.x0 + d.x, origin.y0 + d.y);
        self.snap_lines.clear();
        let snap = &self.engine.doc.snap;
        if !self.snap_suspended
            && (snap.grid || snap.guides || snap.objects || snap.spacing || snap.points)
        {
            let query = stencilcraft_engine::document::SnapQuery {
                x,
                y,
                width: origin.width(),
                height: origin.height(),
                exclude: self.selected_shapes.clone(),
                tolerance_mm: None,
                within_media: self.prefs.snap_within_media,
            };
            if let Ok(stencilcraft_engine::Effect::Document(
                stencilcraft_engine::document::DocumentEffect::Snap(r),
            )) = self
                .engine
                .run(Command::Document(DocumentCommand::SnapPoint(query)))
            {
                (x, y) = (r.x, r.y);
                self.snap_lines = r
                    .lines
                    .iter()
                    .map(|l| {
                        (
                            stencilcraft_geom::Point::new(l.from[0], l.from[1]),
                            stencilcraft_geom::Point::new(l.to[0], l.to[1]),
                        )
                    })
                    .collect();
            }
        }
        let Some(now) =
            stencilcraft_ui_egui::selected_world_bounds(&self.engine.doc, &self.selected_shapes)
        else {
            return;
        };
        let (dx_mm, dy_mm) = (x - now.x0, y - now.y0);
        if dx_mm.abs() < 1e-9 && dy_mm.abs() < 1e-9 {
            return;
        }
        let command = if self.selected_shapes.len() > 1 {
            Command::ShapesTransform {
                ids: self.selected_shapes.clone(),
                dx_mm,
                dy_mm,
                scale_x: 1.0,
                scale_y: 1.0,
                degrees: 0.0,
            }
        } else {
            Command::ShapeMove { id, dx_mm, dy_mm }
        };
        match self.engine.run(command) {
            Ok(_) => self.drag_steps = self.drag_steps.saturating_add(1),
            Err(error) => self.status = error.to_string(),
        }
    }

    /// A drag moves the selection a little every frame; on release those moves become one
    /// undo step: undo them and apply the total move once.
    pub fn fold_drag_into_one_step(&mut self) {
        let steps = std::mem::take(&mut self.drag_steps);
        if steps < 2 {
            return;
        }
        let Some(end) =
            stencilcraft_ui_egui::selected_world_bounds(&self.engine.doc, &self.selected_shapes)
        else {
            return;
        };
        let mut undone = 0;
        while undone < steps && self.engine.undo() {
            undone += 1;
        }
        let Some(start) =
            stencilcraft_ui_egui::selected_world_bounds(&self.engine.doc, &self.selected_shapes)
        else {
            return;
        };
        let (dx_mm, dy_mm) = (end.x0 - start.x0, end.y0 - start.y0);
        let ids = self.selected_shapes.clone();
        let command = match ids.as_slice() {
            [id] => Command::ShapeMove {
                id: *id,
                dx_mm,
                dy_mm,
            },
            _ => Command::ShapesTransform {
                ids,
                dx_mm,
                dy_mm,
                scale_x: 1.0,
                scale_y: 1.0,
                degrees: 0.0,
            },
        };
        self.run_command(command);
    }

    /// Turn a canvas guide edit into `guide.*` commands: a drag shows as a preview and
    /// commits once; a guide dragged out of a ruler is added; one dropped off the page
    /// (or deleted) is removed. Keys are guide index + 1 ([`stencilcraft_ui_egui::canvas_guides`]).
    ///
    /// `before` is the document's guides as the canvas shows them with no drag
    /// ([`stencilcraft_ui_egui::canvas_guides`] with no preview); `events` the guides control's edit
    /// of the whole list, which this pass changes at most one guide of.
    pub fn apply_guide_edit(
        &mut self,
        before: &[craft_ui::canvas::Guide],
        events: &craft_behavior::EditEvents<Vec<craft_ui::canvas::Guide>>,
    ) {
        if events.is_empty() {
            return;
        }
        if events.cancel_reason().is_some() {
            self.guide_preview = None;
            return;
        }
        // A drag's updates only preview; the document changes once, on its Commit (or a Set).
        // (`EditEvents::landed` carries an Update's value too, which added a guide per update.)
        let Some(after) = events.committed() else {
            if let Some(proposed) = events.value() {
                self.guide_preview = guide_drag(before, proposed);
            }
            return;
        };
        self.guide_preview = None;
        // A moved, turned or removed guide, else one dragged out of a ruler (a key not shown before).
        let added = after
            .iter()
            .find(|g| !before.iter().any(|b| b.key == g.key));
        let (index, along, position) = match (guide_change(before, after), added) {
            (Some(change), _) => (
                before.iter().position(|g| g.key == change.key),
                change.along,
                change.at,
            ),
            (None, Some(guide)) => (None, guide.along, Some(guide.position)),
            (None, None) => return,
        };
        {
            {
                // A horizontal guide runs along x.
                let axis = if along == craft_behavior::Axis::X {
                    stencilcraft_doc::GuideAxis::Horizontal
                } else {
                    stencilcraft_doc::GuideAxis::Vertical
                };
                let command = match (index, position) {
                    (None, Some(position_mm)) => DocumentCommand::GuideAdd { axis, position_mm },
                    (None, None) => return,
                    (Some(index), None) => DocumentCommand::GuideRemove { index },
                    (Some(index), Some(position_mm)) => {
                        if self.engine.doc.guides.get(index).map(|g| g.axis) != Some(axis) {
                            // shortcut: an Alt-turned guide is re-added on its new axis;
                            // two undo steps instead of one.
                            self.run_command(Command::Document(DocumentCommand::GuideRemove {
                                index,
                            }));
                            DocumentCommand::GuideAdd { axis, position_mm }
                        } else {
                            DocumentCommand::GuideMove { index, position_mm }
                        }
                    }
                };
                self.run_command(Command::Document(command));
            }
        }
    }

    pub fn delete_selection(&mut self) {
        if self.selected_shapes.is_empty() && self.selected_images.is_empty() {
            if let Some(id) = self.selected_image.take() {
                self.run_command(Command::ImageRemove { id });
            }
            return;
        }
        // Shapes and images can be picked together (Select All, a marquee): delete them all
        // as one step, so one Undo brings the whole selection back.
        let images = std::mem::take(&mut self.selected_images);
        self.selected_image = None;
        if images.is_empty() {
            let ids = self.selected_shapes.clone();
            match self.engine.run(Command::ShapesRemove { ids }) {
                Ok(_) => {
                    self.set_selection([]);
                    self.status = "deleted".to_string();
                }
                Err(error) => self.status = error.to_string(),
            }
            return;
        }
        let shape_ids = self.selected_shapes.clone();
        match self.engine.run(Command::ObjectsRemove {
            shape_ids,
            image_ids: images,
        }) {
            Ok(_) => {
                self.set_selection([]);
                self.status = "deleted".to_string();
            }
            Err(error) => self.status = error.to_string(),
        }
    }

    /// Remove points from a shape, their neighbours joining with a connecting line (Silhouette's
    /// Delete Point); a shape left with no points is removed.
    pub fn remove_path_points(&mut self, id: u64, knots: &[craft_draw::ui::pen::KnotRef]) {
        let Some(shape) = self.engine.doc.get_shape(id) else {
            return;
        };
        let mut subs = stencilcraft_ui_egui::bezpath_to_edit_subpaths(&shape.path);
        stencilcraft_ui_egui::delete_path_knots(&mut subs, knots);
        let path = stencilcraft_ui_egui::edit_subpaths_to_bezpath(&subs);
        if path.elements().is_empty() {
            self.run_command(Command::ShapeRemove { id });
            self.path_selection = PathSelection::default();
        } else {
            self.run_command(Command::ShapeSetPath { id, path });
            self.path_selection.anchors.clear();
        }
    }

    /// The right-click menu of the Select tool, in Silhouette's order: undo/redo, clipboard,
    /// flip, edit points/weld/offset, group, arrange. With nothing selected it offers undo,
    /// paste and Select All.
    fn shape_context_menu(&mut self, ui: &mut egui::Ui) {
        use stencilcraft_engine::document::{ArrangeOrder, PasteMode};
        let count = self.selected_shapes.len();
        let any = count > 0;
        let grouped = self
            .selected_shapes
            .iter()
            .any(|id| self.outer_group(*id).is_some());
        let mut chosen = None;
        let mut item =
            |ui: &mut egui::Ui, label: &'static str, enabled: bool, action: TopMenuAction| {
                if MenuItem::new(label).enabled(enabled).show(ui).ran {
                    chosen = Some(action);
                }
            };
        item(ui, "Undo", self.can_undo_action(), TopMenuAction::Undo);
        item(ui, "Redo", self.engine.can_redo(), TopMenuAction::Redo);
        Divider::horizontal().show(ui);
        if any {
            item(ui, "Cut", true, TopMenuAction::Cut);
            item(ui, "Copy", true, TopMenuAction::Copy);
        }
        item(ui, "Paste", true, TopMenuAction::Paste(PasteMode::Offset));
        item(
            ui,
            "Paste in Front",
            true,
            TopMenuAction::Paste(PasteMode::InFront),
        );
        item(
            ui,
            "Paste in Back",
            true,
            TopMenuAction::Paste(PasteMode::InBack),
        );
        if !any {
            item(ui, "Select All", true, TopMenuAction::SelectAll);
            if let Some(action) = chosen {
                self.handle_menu_action(action);
            }
            return;
        }
        item(ui, "Duplicate", true, TopMenuAction::Duplicate);
        item(ui, "Delete", true, TopMenuAction::Delete);
        Divider::horizontal().show(ui);
        item(
            ui,
            "Flip Horizontally",
            true,
            TopMenuAction::Flip(DistributionAxis::Horizontal),
        );
        item(
            ui,
            "Flip Vertically",
            true,
            TopMenuAction::Flip(DistributionAxis::Vertical),
        );
        Divider::horizontal().show(ui);
        let mut edit_points = false;
        if MenuItem::new("Edit Points")
            .enabled(count == 1 && !grouped)
            .show(ui)
            .ran
        {
            edit_points = true;
        }
        item(
            ui,
            "Weld",
            count >= 2,
            TopMenuAction::Pathfinder(BooleanOperation::Union),
        );
        let mut offset = false;
        if MenuItem::new("Offset").show(ui).ran {
            offset = true;
        }
        Divider::horizontal().show(ui);
        item(ui, "Group", count >= 2, TopMenuAction::Group);
        item(ui, "Ungroup", grouped || count >= 1, TopMenuAction::Ungroup);
        Divider::horizontal().show(ui);
        item(
            ui,
            "Send to Back",
            true,
            TopMenuAction::Arrange(ArrangeOrder::Back),
        );
        item(
            ui,
            "Bring to Front",
            true,
            TopMenuAction::Arrange(ArrangeOrder::Front),
        );
        item(
            ui,
            "Bring Forward",
            true,
            TopMenuAction::Arrange(ArrangeOrder::Forward),
        );
        item(
            ui,
            "Send Backward",
            true,
            TopMenuAction::Arrange(ArrangeOrder::Backward),
        );
        if let Some(action) = chosen {
            self.handle_menu_action(action);
        }
        if edit_points {
            self.path_selection = PathSelection::default();
            self.active_tool = ActiveTool::DirectSelect;
        }
        if offset {
            self.handle_edit_action(panels::EditAction::Offset { internal: false });
        }
    }

    /// The right-click menu in point editing (Silhouette's Delete Point / Break Path and the
    /// Point Editing panel's actions), acting on the point or line under the click.
    fn point_context_menu(&mut self, ui: &mut egui::Ui) {
        let has_point = !self.path_selection.anchors.is_empty();
        let has_line = has_point || self.path_selection.segment.is_some();
        // With every row disabled the canvas keeps focus. Route its Escape
        // to the open menu before it can clear the document selection.
        use craft_ui::runtime::{focus, overlay};
        if !has_line
            && let Some(menu) = focus::running_menu(ui.ctx())
            && overlay::top(ui.ctx()) == Some(menu)
            && take_escape(ui.ctx())
        {
            overlay::request_close(ui.ctx(), menu, overlay::CloseReason::Escape);
        }
        let items: [(&str, bool, panels::EditAction); 6] = [
            ("Delete Point", has_point, panels::EditAction::DeleteNodes),
            ("Break Path", has_point, panels::EditAction::Break),
            (
                "Corner",
                has_point,
                panels::EditAction::NodeType(stencilcraft_engine::NodeType::Corner),
            ),
            (
                "Smooth",
                has_point,
                panels::EditAction::NodeType(stencilcraft_engine::NodeType::Smooth),
            ),
            (
                "Make Flat",
                has_line,
                panels::EditAction::Segment(stencilcraft_engine::SegmentType::Line),
            ),
            (
                "Make Curve",
                has_line,
                panels::EditAction::Segment(stencilcraft_engine::SegmentType::Curve),
            ),
        ];
        for (label, enabled, action) in items {
            if MenuItem::new(label).enabled(enabled).show(ui).ran {
                self.handle_edit_action(action);
            }
        }
    }

    /// Finish the Polyline/Curve draft as a cut path (needs two points; fewer are dropped).
    pub fn commit_click_draft(&mut self) {
        if let Some(draft) = self.click_draft.take()
            && let Some(path) = draft.finish()
        {
            self.run_command(Command::ShapeAddPath {
                path,
                style: CutStyle::Cut,
            });
            self.select_latest_shape();
            self.status = match draft.kind {
                click_draw::ClickKind::Polyline => "created polyline",
                click_draw::ClickKind::Curve => "created curve",
            }
            .to_string();
        }
    }

    /// The auto-close radius in millimetres for the current zoom, or `0.0` when disabled.
    pub(crate) fn freehand_close_radius_mm(&self, px_mm: f64) -> f64 {
        if self.panels.freehand_auto_close && px_mm.is_finite() && px_mm > 0.0 {
            freehand::AUTO_CLOSE_RADIUS_PX * px_mm
        } else {
            0.0
        }
    }

    /// Finish a freehand stroke as a cut path. `px_mm` is one screen pixel in millimetres, so
    /// the simplification and the close radius feel the same at every zoom.
    pub fn commit_freehand(&mut self, stroke: &freehand::Stroke, smooth: bool, px_mm: f64) {
        let close_radius = self.freehand_close_radius_mm(px_mm);
        if let Some(path) = stroke.finish(smooth, freehand::SIMPLIFY_PX * px_mm, close_radius) {
            self.run_command(Command::ShapeAddPath {
                path,
                style: CutStyle::Cut,
            });
            self.select_latest_shape();
            self.status = if smooth {
                "created smooth freehand path"
            } else {
                "created freehand path"
            }
            .to_string();
        }
    }

    /// The Knife: cut the selected shapes along `from` → `to` with the options bar's mode and gap.
    /// Like Silhouette it needs a selection; the pieces become the new selection.
    pub fn knife_cut(&mut self, from: stencilcraft_geom::Point, to: stencilcraft_geom::Point) {
        if self.selected_shapes.is_empty() {
            self.status = "select the shapes to cut first".to_string();
            return;
        }
        let mode = if self.panels.knife_solid {
            stencilcraft_engine::cut_tools::CutMode::Solid
        } else {
            stencilcraft_engine::cut_tools::CutMode::Outline
        };
        let gap_mm = if self.panels.knife_gap_mm.is_finite() {
            self.panels.knife_gap_mm.clamp(0.0, 100.0)
        } else {
            0.0
        };
        self.run_cut(Command::ShapesKnife {
            ids: self.selected_shapes.clone(),
            from: [from.x, from.y],
            to: [to.x, to.y],
            mode,
            gap_mm,
        });
    }

    /// The Eraser: erase along `points` from the selected shapes, or from every visible,
    /// unlocked shape when nothing is selected.
    pub fn erase_stroke(&mut self, points: &[stencilcraft_geom::Point]) {
        let ids = if self.selected_shapes.is_empty() {
            self.engine
                .doc
                .layers
                .iter()
                .filter(|layer| {
                    layer.visible
                        && !layer.locked
                        && !layer.members.iter().any(|id| {
                            self.engine
                                .doc
                                .operation_of_shape(*id)
                                .is_some_and(|op| op.kind == stencilcraft_doc::OperationKind::Guide)
                        })
                })
                .flat_map(|layer| {
                    layer
                        .members
                        .iter()
                        .filter_map(|id| self.engine.doc.get_shape(*id))
                })
                .filter(|shape| !shape.hidden && !shape.locked)
                .map(|shape| shape.id)
                .collect()
        } else {
            self.selected_shapes.clone()
        };
        if ids.is_empty() || points.is_empty() {
            return;
        }
        let size_mm = if self.panels.eraser_size_mm.is_finite() {
            self.panels.eraser_size_mm.clamp(0.01, 500.0)
        } else {
            5.0
        };
        self.run_cut(Command::ShapesErase {
            ids,
            points: points.iter().map(|p| [p.x, p.y]).collect(),
            size_mm,
            brush: if self.panels.eraser_round {
                stencilcraft_engine::cut_tools::BrushShape::Round
            } else {
                stencilcraft_engine::cut_tools::BrushShape::Square
            },
            mode: if self.panels.eraser_solid {
                stencilcraft_engine::cut_tools::CutMode::Solid
            } else {
                stencilcraft_engine::cut_tools::CutMode::Outline
            },
        });
    }

    fn run_cut(&mut self, command: Command) {
        match self.engine.run(command) {
            Ok(stencilcraft_engine::Effect::ShapesAdded { ids }) => {
                self.path_selection = PathSelection::default();
                self.set_selection(ids);
                self.status = "cut".to_string();
            }
            Ok(_) => self.status = "done".to_string(),
            Err(error) => self.status = error.to_string(),
        }
        self.retain_valid_selection();
    }

    /// Place the arc being swept as an open cut path; the Arc tool stays active.
    pub fn commit_arc_draft(&mut self) {
        if let Some(path) = self.arc_draft.take().and_then(|draft| draft.path()) {
            self.run_command(Command::ShapeAddPath {
                path,
                style: CutStyle::Cut,
            });
            self.select_latest_shape();
            self.status = "created arc".to_string();
        }
    }

    /// Enter/Esc end a Polyline/Curve draft and keep it; Backspace, Delete and Cmd+Z take back
    /// its last point. Returns whether a key was used.
    fn handle_click_draft_keys(&mut self, ctx: &egui::Context) -> bool {
        if self.arc_draft.is_some() && !crate::framework::editing_text(ctx) {
            // Enter places the arc as swept so far; Esc or Backspace drops it.
            let (place, back) = (
                take_shortcut(ctx, Mods::NONE, Key::Enter),
                take_shortcut(ctx, Mods::NONE, Key::Backspace),
            );
            let drop = take_escape(ctx) | back;
            if place {
                self.commit_arc_draft();
            } else if drop {
                self.arc_draft = None;
            }
            if place || drop {
                return true;
            }
        }
        if self.click_draft.is_none() || crate::framework::editing_text(ctx) {
            return false;
        }
        let escape = take_escape(ctx);

        let end = take_shortcut(ctx, Mods::NONE, Key::Enter) | escape;
        let back = take_shortcut(ctx, Mods::NONE, Key::Backspace)
            | take_shortcut(ctx, Mods::NONE, Key::Delete)
            | take_shortcut(ctx, Mods::CMD, Key::Z);

        if end {
            self.commit_click_draft();
        } else if back
            && let Some(draft) = self.click_draft.as_mut()
            && !draft.undo()
        {
            self.click_draft = None;
        }
        end || back
    }

    /// A pen path is being drawn: Delete, Backspace, Esc and undo belong to the pen.
    fn pen_drawing(&self) -> bool {
        self.active_tool == ActiveTool::Pen
            && self
                .pen_draft
                .as_ref()
                .is_some_and(|draft| !draft.knots.is_empty())
    }

    /// Points are selected in point editing: Delete and Backspace remove those points (the
    /// neighbours rejoin) and Esc deselects them, instead of acting on whole shapes.
    fn editing_points(&self) -> bool {
        matches!(
            self.active_tool,
            ActiveTool::DirectSelect | ActiveTool::ConvertPoint
        ) && !self.path_selection.anchors.is_empty()
    }

    /// Whether Cmd/Ctrl+] and Cmd/Ctrl+[ arrange the selected shapes (Bring Forward, Send
    /// Backward). Where the platform's command key is Ctrl, the same chord reorders the
    /// operation selected in the Operations list, and that reorder wins; arrange also
    /// leaves the chord alone when no shape is selected, so nothing swallows it.
    fn arrange_owns_bracket_keys(&self, ctx: &egui::Context) -> bool {
        let operation_wins = craft_keymap::egui::platform(ctx) != craft_keymap::Platform::Mac
            && self.operation_reorder_selected();
        !operation_wins && !self.selected_shapes.is_empty()
    }

    /// Whether an application modal dialog is currently open.
    pub(crate) fn modal_open(&self) -> bool {
        self.new_doc.open
            || self.tabs.pending_close.is_some()
            || self.tabs.pending_close_all
            || self.pending_quit
            || self.pending_revert
            || self.spelling.is_some()
            || self.about_open
            || self.file_info_open
            || self.custom_dictionary_open
            || self.keyboard_shortcuts_open
            || self.split_grid.open
            || self.smart_punctuation.open
            || self.tiled_export.open
            || self.design_file_reference.is_some()
            || self.confirm_restore_defaults
            || self.import_error.is_some()
            || self.print_preview.is_some()
            || self.pending_bulk.is_some()
            || self.assign_dialog
            || self.pending_profile_link.is_some()
            || self.profile_edit.is_some()
            || self.pending_profile_apply.is_some()
    }

    /// Whether Undo has an active draft step or document history entry to revert.
    pub(crate) fn can_undo_action(&self) -> bool {
        self.engine.can_undo() || self.pen_drawing() || self.click_draft.is_some()
    }

    fn command_availability(&self) -> framework::CommandAvailability {
        let active = !self.send_mode && !self.modal_open() && !self.home.shown;
        let has_selection = !self.selected_shapes.is_empty()
            || self.selected_image.is_some()
            || !self.selected_images.is_empty();
        framework::CommandAvailability {
            can_undo: active && self.can_undo_action(),
            can_redo: active && self.engine.can_redo(),
            can_copy: active && has_selection,
            can_cut: active && has_selection,
            can_paste: active,
        }
    }

    /// Apply a clipboard action fired by the runtime (`EditCommands::{Copy, Cut, Paste}`).
    fn apply_fired_clipboard(&mut self, ctx: &egui::Context, action: framework::FiredAction) {
        if self.send_mode || self.modal_open() || self.home.shown {
            return;
        }
        match action {
            framework::FiredAction::Copy if self.text_session.is_none() => {
                self.copy_selection_to_clipboard(ctx);
            }
            framework::FiredAction::Cut if self.text_session.is_none() => {
                self.cut_selection_to_clipboard(ctx);
            }
            framework::FiredAction::Paste { shift, text } => {
                if self.text_session.is_some() {
                    if let Some(text) = text {
                        self.text_paste(&text);
                    }
                } else {
                    let mode = if shift {
                        stencilcraft_engine::document::PasteMode::InPlace
                    } else {
                        stencilcraft_engine::document::PasteMode::Offset
                    };
                    self.clipboard_paste(mode);
                }
            }
            _ => {}
        }
    }

    /// Undo the active canvas edit (text session, polyline/curve draft, pen draft) or the
    /// latest document command.
    pub(crate) fn perform_undo(&mut self) {
        if self.text_session.is_some() {
            self.text_session_history(false);
        } else if let Some(draft) = self.click_draft.as_mut() {
            if !draft.undo() {
                self.click_draft = None;
            }
        } else if self.pen_drawing() {
            self.pen_undo_requested = true;
        } else {
            let _ = self.engine.undo();
            self.retain_valid_selection();
        }
    }

    /// Redo the active canvas text session edit or the latest undone document command.
    pub(crate) fn perform_redo(&mut self) {
        if self.text_session.is_some() {
            self.text_session_history(true);
        } else {
            let _ = self.engine.redo();
            self.retain_valid_selection();
        }
    }

    pub fn handle_keyboard_shortcuts(&mut self, ctx: &egui::Context) {
        stencilcraft_ui_egui::set_length_unit(self.prefs.length_unit);
        self.snap_suspended = craft_ui::runtime::pointer::mods(ctx).cmd;
        let clipboard = std::mem::take(&mut self.pending_clipboard);
        // Modal dialogs can open before their first frame mounts an overlay.
        if self.modal_open() {
            return;
        }
        // Let modals, menus, popovers and flyouts handle Escape and keys before canvas shortcuts,
        // while keeping floating dock panels from blocking the document's keyboard shortcuts.
        if craft_ui::runtime::overlay::any_open(ctx, craft_ui::runtime::overlay::OpenFilter::Modal)
            || !craft_ui::runtime::overlay::open_popups(ctx).is_empty()
        {
            return;
        }
        // Drain key-fired runtime commands while no text field holds the keyboard so before_input
        // does not replay them next frame, keeping clipboard and undo/redo commands that the
        // runtime stripped from raw egui events (notably Copy/Cut/Paste on desktop backends).
        let key_fired: Vec<framework::FiredAction> = if !crate::framework::editing_text(ctx) {
            craft_ui::runtime::commands::take_key_fired(ctx)
                .iter()
                .filter_map(framework::decode_fired)
                .collect()
        } else {
            Vec::new()
        };
        if self.home.shown {
            if crate::framework::editing_text(ctx) {
                return;
            }
            if take_shortcut(ctx, CMD_SHIFT, Key::N) {
                self.handle_menu_action(TopMenuAction::NewFromTemplate);
            } else if take_shortcut(ctx, Mods::CMD, Key::N) {
                self.handle_menu_action(TopMenuAction::NewDoc);
            } else if take_shortcut(ctx, Mods::CMD, Key::O) {
                self.handle_menu_action(TopMenuAction::OpenDoc);
            } else if take_shortcut(ctx, Mods::CMD, Key::K)
                || take_shortcut(ctx, Mods::CMD, Key::Comma)
            {
                self.handle_menu_action(TopMenuAction::ShowPanel(WorkspacePanel::Preferences));
            } else if take_shortcut(ctx, Mods::CMD, Key::Q) {
                self.handle_menu_action(TopMenuAction::Quit);
            } else if take_shortcut(ctx, Mods::NONE, Key::F1) {
                self.handle_menu_action(TopMenuAction::HelpManual);
            }
            return;
        }
        let mut fired_clip = false;
        let mut fired_undo = false;
        let mut fired_redo = false;
        for action in key_fired {
            match action {
                framework::FiredAction::Copy
                | framework::FiredAction::Cut
                | framework::FiredAction::Paste { .. } => {
                    self.apply_fired_clipboard(ctx, action);
                    fired_clip = true;
                }
                framework::FiredAction::Undo => fired_undo = true,
                framework::FiredAction::Redo => fired_redo = true,
                framework::FiredAction::Tool(_) => {}
            }
        }
        if fired_clip {
            // Drain any residual raw clipboard events/chords from the same pass so nothing runs twice.
            let mut residual = framework::ClipboardCommands::default();
            ctx.input_mut(|input| residual.take_from(&mut input.events));
            let _ = take_shortcut(ctx, CMD_SHIFT, Key::V);
            let _ = take_shortcut(ctx, Mods::CMD, Key::X);
            let _ = take_shortcut(ctx, Mods::CMD, Key::C);
            let _ = take_shortcut(ctx, Mods::CMD, Key::V);
        }
        // Typing on the canvas takes every plain key; Cmd shortcuts other than undo still work.
        let text_used = self.handle_text_session_keys(ctx);
        if self.handle_distort_keys(ctx)
            || self.handle_spelling_key(ctx)
            || self.handle_click_draft_keys(ctx)
            || (!fired_clip && self.handle_clipboard_events(ctx, clipboard))
        {
            return;
        }
        // Buttons and other controls can retain keyboard focus after a click. Only
        // text edits should consume Delete as text rather than removing shapes.
        // The pen draft and the point overlay read their own Delete keys later this frame.
        if !crate::framework::editing_text(ctx)
            && !self.pen_drawing()
            && !self.editing_points()
            && (take_shortcut(ctx, Mods::NONE, Key::Delete)
                || take_shortcut(ctx, Mods::NONE, Key::Backspace))
        {
            self.delete_selection();
            return;
        }
        // Only a focused text field keeps the keys: canvas controls (the selection box, a
        // button just clicked) hold keyboard focus too, and must not swallow Cmd+Z and friends.
        if self.send_mode || crate::framework::editing_text(ctx) {
            return;
        }
        // Shifted shortcuts first (harmless now that keys match exactly).
        // Object and Path menu keys (menus.rs), modified variants before their plain twins.
        let edit_keys = [
            (CMD_ALT, Key::Num2, panels::EditAction::UnlockAll),
            (CMD_ALT, Key::Num3, panels::EditAction::ShowAll),
            (
                CMD_ALT,
                Key::J,
                panels::EditAction::Average(stencilcraft_engine::NodeAxis::Both),
            ),
            (CMD_SHIFT, Key::E, panels::EditAction::ReleaseCompound),
            (CMD_SHIFT, Key::J, panels::EditAction::Join),
            (Mods::CMD, Key::Num2, panels::EditAction::Lock),
            (Mods::CMD, Key::Num3, panels::EditAction::Hide),
            (Mods::CMD, Key::E, panels::EditAction::MakeCompound),
            (Mods::CMD, Key::J, panels::EditAction::Simplify),
        ];
        // View menu keys (menus.rs), modified variants before their plain twins.
        let view_keys = [
            (CMD_ALT, Key::Num0, TopMenuAction::ZoomSelection),
            (CMD_ALT, Key::Num5, TopMenuAction::ReleaseGuides),
            (CMD_ALT, Key::Semicolon, TopMenuAction::ToggleLockGuides),
            (CMD_ALT, Key::Quote, TopMenuAction::ToggleSnapPoint),
            (CMD_SHIFT, Key::Quote, TopMenuAction::ToggleSnapGrid),
            (Mods::CMD, Key::Num5, TopMenuAction::MakeGuides),
            (Mods::CMD, Key::Semicolon, TopMenuAction::ToggleShowGuides),
            (Mods::CMD, Key::U, TopMenuAction::ToggleSmartGuides),
        ];
        if let Some(action) = view_keys.into_iter().find_map(|(modifiers, key, action)| {
            take_shortcut(ctx, modifiers, key).then_some(action)
        }) {
            self.handle_menu_action(action);
        } else if let Some(action) = edit_keys.into_iter().find_map(|(modifiers, key, action)| {
            take_shortcut(ctx, modifiers, key).then_some(action)
        }) {
            self.handle_edit_action(action);
        } else if take_shortcut(ctx, CMD_SHIFT, Key::N) {
            self.handle_menu_action(TopMenuAction::NewFromTemplate);
        } else if take_shortcut(ctx, Mods::CMD, Key::N) {
            self.handle_menu_action(TopMenuAction::NewDoc);
        } else if take_shortcut(ctx, CMD_SHIFT, Key::O) {
            self.handle_menu_action(TopMenuAction::ImportSvg);
        } else if take_shortcut(ctx, Mods::CMD, Key::O) {
            self.handle_menu_action(TopMenuAction::OpenDoc);
        } else if take_shortcut(ctx, CMD_SHIFT, Key::S) {
            self.handle_menu_action(TopMenuAction::SaveAsDoc);
        } else if take_shortcut(ctx, Mods::CMD, Key::S) {
            self.handle_menu_action(TopMenuAction::SaveDoc);
        } else if take_shortcut(ctx, Mods::CMD, Key::Q) {
            self.handle_menu_action(TopMenuAction::Quit);
        } else if take_shortcut(ctx, CMD_ALT, Key::Num7) {
            self.handle_menu_action(TopMenuAction::ClipRelease);
        } else if take_shortcut(ctx, Mods::CMD, Key::Num7) {
            self.handle_menu_action(TopMenuAction::ClipMake);
        } else if take_shortcut(ctx, Mods::CMD, Key::Plus)
            || take_shortcut(ctx, Mods::CMD, Key::Equals)
        {
            self.handle_menu_action(TopMenuAction::ZoomIn);
        } else if take_shortcut(ctx, Mods::CMD, Key::Minus) {
            self.handle_menu_action(TopMenuAction::ZoomOut);
        } else if take_shortcut(ctx, CMD_SHIFT, Key::A) {
            self.handle_menu_action(TopMenuAction::Deselect);
        } else if take_shortcut(ctx, CMD_SHIFT, Key::D) {
            self.handle_menu_action(TopMenuAction::TransformAgain);
        } else if take_shortcut(ctx, CMD_SHIFT, Key::W) {
            self.handle_menu_action(TopMenuAction::Pathfinder(BooleanOperation::Union));
        } else if take_shortcut(ctx, Mods::CMD, Key::L) {
            self.handle_menu_action(TopMenuAction::ShowSend);
        } else if take_shortcut(ctx, Mods::CMD, Key::A) {
            self.select_all_shapes();
        } else if take_shortcut(ctx, Mods::NONE, Key::F) || take_shortcut(ctx, Mods::CMD, Key::Num0)
        {
            self.pending_view_command = Some(CanvasViewCommand::Fit);
        } else if take_shortcut(ctx, Mods::NONE, Key::C) {
            self.pending_view_command = Some(CanvasViewCommand::Center);
        } else if take_shortcut(ctx, Mods::CMD, Key::Num1) {
            self.pending_view_command = Some(CanvasViewCommand::ZoomPercent(100));
        } else if take_shortcut(ctx, CMD_SHIFT, Key::G) {
            self.ungroup_selection();
        } else if take_shortcut(ctx, Mods::CMD, Key::G) {
            self.group_selection();
        } else if take_shortcut(ctx, CMD_SHIFT, Key::CloseBracket) {
            self.handle_menu_action(TopMenuAction::Arrange(
                stencilcraft_engine::document::ArrangeOrder::Front,
            ));
        } else if take_shortcut(ctx, CMD_SHIFT, Key::OpenBracket) {
            self.handle_menu_action(TopMenuAction::Arrange(
                stencilcraft_engine::document::ArrangeOrder::Back,
            ));
        } else if self.arrange_owns_bracket_keys(ctx)
            && take_shortcut(ctx, Mods::CMD, Key::CloseBracket)
        {
            self.handle_menu_action(TopMenuAction::Arrange(
                stencilcraft_engine::document::ArrangeOrder::Forward,
            ));
        } else if self.arrange_owns_bracket_keys(ctx)
            && take_shortcut(ctx, Mods::CMD, Key::OpenBracket)
        {
            self.handle_menu_action(TopMenuAction::Arrange(
                stencilcraft_engine::document::ArrangeOrder::Backward,
            ));
        } else if take_shortcut(ctx, CMD_SHIFT, Key::V) {
            self.clipboard_paste(stencilcraft_engine::document::PasteMode::InPlace);
        } else if take_shortcut(ctx, Mods::CMD, Key::X) {
            self.cut_selection_to_clipboard(ctx);
        } else if take_shortcut(ctx, Mods::CMD, Key::C) {
            self.copy_selection_to_clipboard(ctx);
        } else if take_shortcut(ctx, Mods::CMD, Key::V) {
            self.clipboard_paste(stencilcraft_engine::document::PasteMode::Offset);
        } else if take_shortcut(ctx, Mods::CMD, Key::F) {
            self.clipboard_paste(stencilcraft_engine::document::PasteMode::InFront);
        } else if take_shortcut(ctx, Mods::CMD, Key::B) {
            self.clipboard_paste(stencilcraft_engine::document::PasteMode::InBack);
        } else if take_shortcut(ctx, Mods::CMD, Key::T) || take_shortcut(ctx, CMD_ALT, Key::T) {
            self.handle_menu_action(TopMenuAction::ShowPanel(WorkspacePanel::TextStyle));
        } else if take_shortcut(ctx, Mods::CMD, Key::K) || take_shortcut(ctx, Mods::CMD, Key::Comma)
        {
            self.handle_menu_action(TopMenuAction::ShowPanel(WorkspacePanel::Preferences));
        } else if take_shortcut(ctx, Mods::CMD, Key::P) {
            self.handle_menu_action(TopMenuAction::Print);
        } else if take_shortcut(ctx, Mods::CMD, Key::W) {
            self.handle_menu_action(TopMenuAction::CloseDoc);
        } else if take_shortcut(ctx, CMD_SHIFT, Key::P) {
            self.handle_menu_action(TopMenuAction::TogglePrintBorder);
        } else if take_shortcut(ctx, CMD_SHIFT, Key::L) {
            self.handle_menu_action(TopMenuAction::ToggleCutBorder);
        } else if let Some((dx, dy, shift)) =
            (!self.editing_points()).then(|| arrow_step(ctx)).flatten()
        {
            self.apply_arrow_step(dx, dy, shift);
        } else if let Some(side) = {
            [
                (Key::Left, panels::ScreenSide::Left),
                (Key::Right, panels::ScreenSide::Right),
                (Key::Up, panels::ScreenSide::Above),
                (Key::Down, panels::ScreenSide::Below),
            ]
            .into_iter()
            .find(|(key, _)| take_shortcut(ctx, Mods::CMD, *key))
            .map(|(_, side)| side)
        } {
            // Silhouette: Ctrl+Arrow duplicates the selection to that side.
            self.handle_edit_action(panels::EditAction::Duplicate(side));
        } else if let Some(action) = replicate_shortcut(ctx) {
            self.handle_edit_action(action);
        } else if take_shortcut(ctx, Mods::CMD, Key::D) {
            self.duplicate_selection();
        } else if take_shortcut(ctx, CMD_SHIFT, Key::Z) || take_shortcut(ctx, Mods::CMD, Key::Y) {
            self.perform_redo();
        } else if take_shortcut(ctx, Mods::CMD, Key::Z) {
            self.perform_undo();
        } else if !text_used && fired_redo {
            self.perform_redo();
        } else if !text_used && fired_undo {
            self.perform_undo();
        } else if take_shortcut(ctx, CMD_SHIFT, Key::R) {
            self.prefs.show_rulers = !self.prefs.show_rulers;
            self.save_prefs();
        } else if take_shortcut(ctx, Mods::CMD, Key::Quote) {
            self.prefs.show_grid = !self.prefs.show_grid;
            self.save_prefs();
        } else if take_shortcut(ctx, Mods::NONE, Key::F1) {
            self.handle_menu_action(TopMenuAction::HelpManual);
        } else if self.presentation_mode && take_escape(ctx) {
            self.presentation_mode = false;
        } else if !self.pen_drawing() && !self.editing_points() && take_escape(ctx) {
            self.set_selection([]);
            self.selected_image = None;
            self.path_selection = PathSelection::default();
            self.pen_draft = None;
            self.shape_drag_start = None;
            self.measure_line = None;
            self.panels.trace.picking = false;
            self.trace_area_drag = None;
            self.erase_colour.picking = false;
            self.pixscan.picking = false;
        } else if take_shortcut(ctx, Mods::NONE, Key::V) {
            self.active_tool = ActiveTool::Select;
        } else if take_shortcut(ctx, Mods::NONE, Key::A) {
            self.active_tool = ActiveTool::DirectSelect;
        } else if take_shortcut(ctx, Mods::NONE, Key::X) {
            self.active_tool = ActiveTool::ConvertPoint;
        } else if take_shortcut(ctx, Mods::NONE, Key::M) {
            self.active_tool = ActiveTool::BoxSelect;
        } else if take_shortcut(ctx, Mods::NONE, Key::L) {
            self.active_tool = ActiveTool::LassoSelect;
        } else if take_shortcut(ctx, Mods::NONE, Key::P) {
            self.active_tool = ActiveTool::Pen;
        } else if take_shortcut(ctx, Mods::NONE, Key::Backslash) {
            self.active_tool = ActiveTool::Line;
        } else if take_shortcut(ctx, Mods::NONE, Key::N) {
            self.active_tool = ActiveTool::Freehand;
        } else if take_shortcut(ctx, Mods::NONE, Key::E) {
            self.active_tool = ActiveTool::Eraser;
        } else if take_shortcut(ctx, Mods::NONE, Key::K) {
            self.active_tool = ActiveTool::Knife;
        } else if take_shortcut(ctx, Mods::NONE, Key::R) {
            self.active_tool = ActiveTool::Rect;
        } else if take_shortcut(ctx, Mods::NONE, Key::U) {
            self.active_tool = ActiveTool::RoundedRect;
        } else if take_shortcut(ctx, Mods::NONE, Key::O) {
            self.active_tool = ActiveTool::Ellipse;
        } else if take_shortcut(ctx, Mods::NONE, Key::G) {
            self.active_tool = ActiveTool::Polygon;
        } else if take_shortcut(ctx, Mods::NONE, Key::S) {
            self.active_tool = ActiveTool::Star;
        } else if take_shortcut(ctx, Mods::NONE, Key::T) {
            self.active_tool = ActiveTool::Text;
        } else if take_shortcut(ctx, Mods::NONE, Key::I) {
            self.active_tool = ActiveTool::TraceImage;
        } else if take_shortcut(ctx, Mods::NONE, Key::H) {
            self.active_tool = ActiveTool::Hand;
        } else if take_shortcut(ctx, Mods::NONE, Key::Z) {
            self.active_tool = ActiveTool::Zoom;
        }
    }

    pub fn run_pathfinder(&mut self, operation: BooleanOperation) {
        let ids = self.selected_shapes.clone();
        match self.engine.run(Command::ShapePathfinder { ids, operation }) {
            Ok(stencilcraft_engine::Effect::ShapesAdded { ids }) => {
                self.set_selection(ids);
                self.status = "done".to_string();
            }
            Ok(_) => {}
            Err(error) => self.status = error.to_string(),
        }
    }

    pub fn add_imported_shapes(&mut self, imported: stencilcraft_doc::Document, label: &str) {
        let count = imported.shapes.len();
        if count == 0 {
            self.status = format!("no vector paths found in {label}");
            return;
        }
        match self.engine.run(Command::ShapeImportArtwork {
            source: Box::new(imported),
        }) {
            Ok(stencilcraft_engine::Effect::ShapesAdded { ids }) => {
                self.set_selection(ids);
                self.status = format!("imported {count} paths from {label}");
            }
            Ok(_) => {}
            Err(error) => self.status = format!("import failed: {error}"),
        }
    }

    #[cfg(test)]
    pub(crate) fn set_native_menu_for_test(&mut self, menu: menus::native::State) {
        self.native_menu = Some(menu);
    }

    /// The import options Preferences › Import set for the file at `path`: DXF fits the
    /// page or comes in as is, lines join into polylines or stay apart.
    pub fn import_options_for(&self, path: &std::path::Path) -> stencilcraft_import::ImportOptions {
        let dxf = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("dxf"));
        let board = &self.engine.doc.board;
        stencilcraft_import::ImportOptions {
            fit_to_page: dxf && self.prefs.dxf_fit_to_page,
            page_mm: (board.width_mm, board.height_mm),
            join: self.prefs.import_join_lines,
            ..stencilcraft_import::ImportOptions::default()
        }
    }

    pub fn import_svg(&mut self, path: std::path::PathBuf) {
        let options = self.import_options_for(&path);
        let name = path.to_string_lossy();
        let result = stencilcraft_import::import_file_with_warnings(&name, &options)
            .map_err(|error| error.to_string());
        match result {
            Ok((document, warnings)) => {
                self.add_imported_shapes(document, &name);
                self.status = with_warnings(std::mem::take(&mut self.status), &warnings);
            }
            Err(error) => self.status = error,
        }
    }

    /// Place a raster image at its embedded DPI (or 300 dpi fallback) at the page's top left, selected.
    pub fn import_image(&mut self, path: std::path::PathBuf) {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "image".to_string());
        let png = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("png"));
        let placed = read_bounded_file(&path, MAX_IMAGE_INPUT_BYTES)
            .and_then(|bytes| {
                stencilcraft_raster::decode_with_dpi(&bytes).map_err(|e| e.to_string())
            })
            .and_then(|(pixels, embedded_dpi)| {
                let clear = stencilcraft_raster::has_transparency(&pixels);
                let (dpi_x, dpi_y) = embedded_dpi
                    .map(|(x, y)| (f64::from(x), f64::from(y)))
                    .filter(|(x, y)| {
                        x.is_finite()
                            && y.is_finite()
                            && (1.0..=10_000.0).contains(x)
                            && (1.0..=10_000.0).contains(y)
                    })
                    .unwrap_or((300.0, 300.0));
                stencilcraft_raster::place_with_dpi_xy(&pixels, &name, dpi_x, dpi_y)
                    .map(|image| (image, clear))
                    .map_err(|e| e.to_string())
            });
        match placed {
            Ok((image, clear)) => {
                self.place_image(image);
                if png && clear && self.prefs.png_autotrace {
                    self.autotrace_latest_image();
                }
            }
            Err(error) => {
                let message = format!("{}: {error}", path.display());
                self.import_error = Some(message.clone());
                self.status = message;
            }
        }
    }

    /// PNG Autotrace: a cut line round the opaque area of the image placed last.
    pub fn autotrace_latest_image(&mut self) {
        let Some(id) = self.engine.doc.images.iter().map(|i| i.id).max() else {
            return;
        };
        let options = stencilcraft_raster::TraceOptions {
            alpha: true,
            ..stencilcraft_raster::TraceOptions::default()
        };
        match self.engine.run(Command::ImageTrace {
            id,
            options,
            style: CutStyle::Cut,
            area: None,
            compound: false,
        }) {
            Ok(_) => self.status = "placed and traced round its transparency".to_string(),
            Err(e) => self.status = format!("autotrace: {e}"),
        }
    }

    /// Move a placed image by `by` millimetres in one undoable step.
    pub fn move_image(&mut self, id: u64, by: stencilcraft_geom::Vec2) {
        let Some(image) = self.engine.doc.get_image(id) else {
            return;
        };
        if by.hypot() < 1e-9 {
            return;
        }
        let (x, y, width, height) = (
            image.x_mm + by.x,
            image.y_mm + by.y,
            image.width_mm,
            image.height_mm,
        );
        self.run_command(Command::ImageSetBounds {
            id,
            x,
            y,
            width,
            height,
            rotation_deg: None,
        });
    }

    pub fn place_image(&mut self, image: stencilcraft_doc::RasterImage) {
        let before: std::collections::BTreeSet<u64> =
            self.engine.doc.images.iter().map(|i| i.id).collect();
        self.run_command(Command::ImagePlace { image });
        let placed = self
            .engine
            .doc
            .images
            .iter()
            .map(|i| i.id)
            .find(|id| !before.contains(id));
        if let Some(id) = placed {
            // The new image replaces whatever was picked.
            self.set_selection([]);
            self.selected_image = Some(id);
            self.selected_images = vec![id];
            self.status = "placed image (trace it from the Trace panel)".to_string();
        }
    }

    /// Upload or refresh the textures of placed images; drop those of removed ones.
    fn sync_image_textures(&mut self, ctx: &egui::Context) {
        let live: std::collections::BTreeSet<u64> =
            self.engine.doc.images.iter().map(|i| i.id).collect();
        self.image_textures.retain(|id, _| live.contains(id));
        for image in &self.engine.doc.images {
            let key = std::sync::Arc::as_ptr(&image.png_base64).cast::<u8>() as usize;
            if self
                .image_textures
                .get(&image.id)
                .is_some_and(|(cached, _)| *cached == key)
            {
                continue;
            }
            let Ok(pixels) = stencilcraft_raster::image_pixels(image) else {
                continue;
            };
            let (w, h) = pixels.dimensions();
            let (Ok(w), Ok(h)) = (usize::try_from(w), usize::try_from(h)) else {
                continue;
            };
            let colour = egui::ColorImage::from_rgba_unmultiplied([w, h], &pixels.into_raw());
            let texture = ctx.load_texture(
                format!("placed-image-{}", image.id),
                colour,
                egui::TextureOptions::LINEAR,
            );
            self.image_textures.insert(image.id, (key, texture));
        }
    }

    /// Open a new text dialog, or edit the selected live text shape.
    /// Opens File › New on `tab` (0 Recent, 1.. the preset categories).
    pub fn open_new_document(&mut self, tab: usize) {
        let kerf = self.engine.doc.kerf.width_mm;
        self.new_doc.open(tab, kerf, self.mat, self.send.model);
        self.new_doc
            .choice
            .preparation_surface
            .clone_from(&self.prefs.preparation_surface);
        // An Untitled name counts up past the open documents' names.
        let name = self.new_doc.choice.name.trim();
        if name.is_empty()
            || name
                .strip_prefix("Untitled-")
                .is_some_and(|n| n.parse::<u32>().is_ok())
        {
            self.new_doc.choice.name = self.next_untitled();
        }
        self.new_doc.saved.clone_from(&self.prefs.saved_new);
    }

    pub fn new_document_dialog(&mut self, parent: &mut egui::Ui) {
        let previous_model = self.new_doc.choice.model;
        let created = self.new_doc.show(parent, &self.prefs.recent_new);
        // Machine selection is an application preference. The document options stay in the dialog.
        if self.new_doc.choice.model != previous_model {
            self.select_machine(self.new_doc.choice.model);
            self.remember_machine_prefs();
        }
        if std::mem::take(&mut self.new_doc.save_requested) {
            let preset = self.new_doc.choice.recent();
            self.prefs.saved_new.retain(|p| p.name != preset.name);
            self.prefs.saved_new.insert(0, preset);
            self.prefs.saved_new.truncate(new_doc::MAX_SAVED);
            self.new_doc.saved.clone_from(&self.prefs.saved_new);
            self.save_prefs();
        }
        if let Some(name) = self.new_doc.delete_saved.take() {
            self.prefs.saved_new.retain(|p| p.name != name);
            self.new_doc.saved.clone_from(&self.prefs.saved_new);
            self.new_doc.selected = None;
            self.save_prefs();
        }
        if let Some(choice) = created {
            self.request_new_document(choice);
        }
    }

    /// Create from New Document: in the live tab when it is blank, else in a new tab.
    fn request_new_document(&mut self, choice: new_doc::Choice) {
        if self.tab_for_new_document() {
            self.create_document(&choice);
        }
    }

    /// Create in New Document: a fresh board and kerf through the engine, then the mat,
    /// machine and title the details chose.
    pub fn create_document(&mut self, choice: &new_doc::Choice) {
        self.end_live_drafts();
        for command in choice.commands() {
            if let Err(e) = self.engine.run(command) {
                self.status = e.to_string();
                return;
            }
        }
        // A brand-new document starts with a clean undo stack so Ctrl+Z never reverts initial setup.
        self.engine = stencilcraft_engine::Engine::new(self.engine.doc.clone());
        #[cfg(target_arch = "wasm32")]
        self.invalidate_web_imports();
        self.saved_document = self.engine.doc.clone();
        if choice.starter == new_doc::Starter::PrintMarks {
            self.prefs.print_cut_marks = true;
        }
        self.select_machine(choice.model);
        self.mat = machine_catalog::compatible_mat(choice.model, choice.mat);
        self.prefs
            .preparation_surface
            .clone_from(&choice.preparation_surface);
        self.remember_machine_prefs();
        self.doc_title = choice.name.trim().to_string();
        self.open_path = None;
        self.startup_raster = false;
        self.set_selection([]);
        self.last_selection.clear();
        self.selected_image = None;
        self.reset_geo_state();
        self.view_initialized = false;
        self.last_board = None;
        new_doc::push_recent(
            &mut self.prefs.recent_new,
            choice.recent(),
            new_doc::MAX_RECENT,
        );
        self.save_prefs();
        self.status = format!(
            "new document {}",
            new_doc::size_line(choice.width_mm, choice.height_mm, choice.units)
        );
    }

    pub fn commit_pen_draft(&mut self) {
        if let Some(draft) = self.pen_draft.take() {
            let path = stencilcraft_ui_egui::edit_subpaths_to_bezpath(&[draft]);
            if !path.elements().is_empty() {
                self.run_command(Command::ShapeAddPath {
                    path,
                    style: CutStyle::Cut,
                });
                self.select_latest_shape();
                self.status = "created cut path with pen tool".to_string();
            }
        }
    }

    pub fn commit_dragged_shape(
        &mut self,
        start: stencilcraft_geom::Point,
        end: stencilcraft_geom::Point,
        mods: DragMods,
    ) {
        if let Some(command) = self.dragged_shape_command(start, end, mods) {
            self.run_command(command);
            self.select_latest_shape();
            // Silhouette's "action after tool use" preference.
            if self.prefs.select_after_drawing {
                self.active_tool = ActiveTool::Select;
            }
        }
    }

    fn dragged_shape_command(
        &self,
        start: stencilcraft_geom::Point,
        end: stencilcraft_geom::Point,
        mods: DragMods,
    ) -> Option<Command> {
        if self.active_tool == ActiveTool::Line {
            let end = line_end(start, end, mods);
            if (end - start).hypot() < 1.0 {
                return None;
            }
            let mut path = stencilcraft_geom::BezPath::new();
            path.move_to(start);
            path.line_to(end);
            return Some(Command::ShapeAddPath {
                path,
                style: CutStyle::Cut,
            });
        }
        let drag = drag_box(start, end, mods);
        let (x, y, w, h) = (drag.x0, drag.y0, drag.width(), drag.height());
        if w < 1.0 && h < 1.0 {
            return None;
        }
        let centre = drag.center();
        match self.active_tool {
            ActiveTool::Rect => Some(Command::ShapeAddRect {
                x,
                y,
                width: w.max(2.0),
                height: h.max(2.0),
            }),
            ActiveTool::RoundedRect => Some(Command::ShapeAddRoundedRect {
                x,
                y,
                width: w.max(2.0),
                height: h.max(2.0),
                radius: self.panels.corner_radius(w.max(2.0), h.max(2.0)),
            }),
            ActiveTool::Ellipse => Some(Command::ShapeAddEllipse {
                x,
                y,
                width: w.max(2.0),
                height: h.max(2.0),
            }),
            ActiveTool::Polygon => Some(Command::ShapeAddPolygon {
                cx: centre.x,
                cy: centre.y,
                radius: (w.max(h) / 2.0).max(2.0),
                sides: self.panels.polygon_sides(),
                rotation: 0.0,
            }),
            ActiveTool::Star => Some(Command::ShapeAddStar {
                cx: centre.x,
                cy: centre.y,
                radius: (w.max(h) / 2.0).max(3.0),
                inner_radius: (w.max(h) / 2.0).max(3.0) * self.panels.star_inner_ratio(),
                points: self.panels.star_points(),
                rotation: 0.0,
            }),
            _ => None,
        }
    }

    fn build_menu_bar(&self) -> Vec<menus::MenuItem<TopMenuAction>> {
        #[cfg(not(target_arch = "wasm32"))]
        return menus::build(self);
        #[cfg(target_arch = "wasm32")]
        menus::build_web(self)
    }

    pub fn handle_menu_action(&mut self, action: TopMenuAction) {
        #[cfg(target_arch = "wasm32")]
        if !web::action_available(action) {
            self.web_unavailable();
            return;
        }
        match action {
            #[cfg(target_arch = "wasm32")]
            TopMenuAction::OpenDoc => self.web_pick(web::Read::Document),
            #[cfg(target_arch = "wasm32")]
            TopMenuAction::ImportSvg => self.web_pick(web::Read::Svg),
            #[cfg(target_arch = "wasm32")]
            TopMenuAction::SaveDoc | TopMenuAction::SaveAsDoc => self.web_download_document(false),
            #[cfg(target_arch = "wasm32")]
            TopMenuAction::ExportSvg => self.web_export_svg(),
            #[cfg(target_arch = "wasm32")]
            TopMenuAction::ExportPrintCutSvg
            | TopMenuAction::ExportDxf
            | TopMenuAction::ExportGcode
            | TopMenuAction::ExportTiledSvg => self.web_unavailable(),
            TopMenuAction::NewDoc => self.open_new_document(0),
            TopMenuAction::NewFromTemplate => self.open_new_document(2),
            #[cfg(not(target_arch = "wasm32"))]
            TopMenuAction::OpenDoc => {
                if let Some(path) = self.picker.open(&[
                    (
                        "All supported",
                        &[
                            stencilcraft_doc::FORMAT_EXTENSION,
                            "studio3",
                            "studio",
                            "svg",
                            "svgz",
                            "dxf",
                            "cdr",
                            "cdt",
                            "cmx",
                            "plt",
                            "hpgl",
                            "pdf",
                            "ai",
                            "eps",
                            "ps",
                            "png",
                            "jpg",
                            "jpeg",
                            "webp",
                            "bmp",
                            "gif",
                            "tif",
                            "tiff",
                        ],
                    ),
                    ("StencilCraft", &[stencilcraft_doc::FORMAT_EXTENSION]),
                    ("Silhouette Studio", &["studio3", "studio"]),
                    ("SVG", &["svg", "svgz"]),
                    ("DXF / PDF / AI / EPS", &["dxf", "pdf", "ai", "eps", "ps"]),
                    ("CDR / CMX", &["cdr", "cdt", "cmx"]),
                    ("PLT / HP-GL", &["plt", "hpgl"]),
                ]) {
                    self.open_document(&path.to_string_lossy());
                }
            }
            TopMenuAction::ToggleHome => self.home.shown = !self.home.shown,
            TopMenuAction::ActivateTab(id) => self.switch_tab(id),
            TopMenuAction::OpenRecent(idx) => {
                if let Some(path) = self.recent_files.get(idx).cloned() {
                    self.open_document(&path);
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            TopMenuAction::SaveDoc => {
                let pick = match &self.open_path {
                    Some(p) => Some(std::path::PathBuf::from(p)),
                    None => {
                        let suggested =
                            format!("{}.{}", self.doc_title, stencilcraft_doc::FORMAT_EXTENSION);
                        self.picker.save(
                            &[("StencilCraft", &[stencilcraft_doc::FORMAT_EXTENSION])],
                            &suggested,
                        )
                    }
                };
                if let Some(path) = pick {
                    self.save_to(path.to_string_lossy().into_owned());
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            TopMenuAction::SaveAsDoc => {
                let suggested = self.open_path.clone().unwrap_or_else(|| {
                    format!("{}.{}", self.doc_title, stencilcraft_doc::FORMAT_EXTENSION)
                });
                if let Some(path) = self.picker.save(
                    &[("StencilCraft", &[stencilcraft_doc::FORMAT_EXTENSION])],
                    &suggested,
                ) {
                    self.save_to(path.to_string_lossy().into_owned());
                }
            }
            TopMenuAction::SaveCopyDoc => self.save_copy_dialog(),
            #[cfg(not(target_arch = "wasm32"))]
            TopMenuAction::ImportSvg => {
                if let Some(path) = self.picker.open(&[("SVG", &["svg", "svgz"])]) {
                    self.import_svg(path);
                }
            }
            TopMenuAction::ImportImage => self.import_image_dialog(),
            #[cfg(not(target_arch = "wasm32"))]
            TopMenuAction::ExportSvg => {
                if let Some(path) = self.picker.save(&[("SVG", &["svg"])], "export.svg") {
                    let result =
                        stencilcraft_kerf::apply_for_export(&self.engine.doc, &Default::default())
                            .map_err(|e| e.to_string())
                            .and_then(|working| {
                                stencilcraft_import::write_document(&working, "svg", 300.0)
                                    .map_err(|e| e.to_string())
                            });
                    match result {
                        Ok(svg) => {
                            if let Err(e) = std::fs::write(&path, svg) {
                                self.status = format!("export failed: {e}");
                            } else {
                                self.status = format!("exported SVG to {}", path.display());
                            }
                        }
                        Err(e) => self.status = format!("SVG export error: {e}"),
                    }
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            TopMenuAction::ExportPrintCutSvg => {
                if let Some(path) = self.picker.save(&[("SVG", &["svg"])], "print_and_cut.svg") {
                    match self.print_sheet_svg() {
                        Ok(svg) => {
                            if let Err(e) = std::fs::write(&path, svg) {
                                self.status = format!("export failed: {e}");
                            } else {
                                self.status =
                                    format!("exported Print & Cut SVG to {}", path.display());
                            }
                        }
                        Err(e) => self.status = format!("Print & Cut SVG export error: {e}"),
                    }
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            TopMenuAction::ExportDxf => {
                if let Some(path) = self.picker.save(&[("DXF", &["dxf"])], "export.dxf") {
                    let result =
                        stencilcraft_kerf::apply_for_export(&self.engine.doc, &Default::default())
                            .map_err(|e| e.to_string())
                            .and_then(|working| {
                                stencilcraft_import::write_document(&working, "dxf", 300.0)
                                    .map_err(|e| e.to_string())
                            });
                    match result {
                        Ok(dxf) => {
                            if let Err(e) = std::fs::write(&path, dxf) {
                                self.status = format!("export failed: {e}");
                            } else {
                                self.status = format!("exported DXF to {}", path.display());
                            }
                        }
                        Err(e) => self.status = format!("DXF export error: {e}"),
                    }
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            TopMenuAction::ExportGcode => {
                if let Some(path) = self
                    .picker
                    .save(&[("G-code", &["gcode", "nc"])], "export.gcode")
                {
                    match export_gcode_text(&self.engine.doc, &desktop_gcode_settings()) {
                        Ok(report) => {
                            if let Err(e) = std::fs::write(&path, report.text) {
                                self.status = format!("export failed: {e}");
                            } else {
                                self.status = export_status(
                                    &format!("exported G-code to {}", path.display()),
                                    &report.warnings,
                                );
                            }
                        }
                        Err(e) => self.status = format!("G-code export error: {e}"),
                    }
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            TopMenuAction::ExportTiledSvg => {
                self.tiled_export.open = true;
            }
            TopMenuAction::Undo => self.perform_undo(),
            TopMenuAction::Redo => self.perform_redo(),
            TopMenuAction::Duplicate => self.duplicate_selection(),
            TopMenuAction::Group => self.group_selection(),
            TopMenuAction::FitImageToBoard => {
                if let Some(id) = self.selected_image {
                    self.run_command(Command::ImageFitBoard { id });
                }
            }
            TopMenuAction::Ungroup => self.ungroup_selection(),
            TopMenuAction::Cut => self.clipboard_cut(),
            TopMenuAction::Copy => self.clipboard_copy(),
            TopMenuAction::Paste(mode) => self.clipboard_paste(mode),
            TopMenuAction::Arrange(order) => {
                self.run_command(Command::Document(DocumentCommand::ShapesArrange {
                    ids: self.selected_shapes.clone(),
                    order,
                }))
            }
            TopMenuAction::Delete => self.delete_selection(),
            TopMenuAction::SelectAll => self.select_all_shapes(),
            TopMenuAction::Deselect => {
                self.set_selection([]);
                self.selected_image = None;
                self.path_selection = PathSelection::default();
            }
            TopMenuAction::Reselect => self.reselect(),
            TopMenuAction::Pathfinder(op) => self.run_pathfinder(op),
            TopMenuAction::Align(alignment) => {
                self.run_command(Command::ShapesAlign {
                    ids: self.selected_shapes.clone(),
                    alignment,
                    to_board: false,
                });
            }
            TopMenuAction::Distribute(axis) => {
                self.run_command(Command::ShapesDistribute {
                    ids: self.selected_shapes.clone(),
                    axis,
                });
            }
            TopMenuAction::DistributeAnchors(anchor) => {
                self.run_command(Command::ShapesDistributeAnchors {
                    ids: self.selected_shapes.clone(),
                    anchor,
                });
            }
            TopMenuAction::RotateBy(degrees) => {
                self.run_command(Command::Document(DocumentCommand::TransformEach(
                    TransformRequest {
                        ids: self.selected_shapes.clone(),
                        degrees: f64::from(degrees),
                        ..TransformRequest::default()
                    },
                )));
            }
            TopMenuAction::Flip(axis) => {
                let (scale_x, scale_y) = match axis {
                    DistributionAxis::Horizontal => (-1.0, 1.0),
                    DistributionAxis::Vertical => (1.0, -1.0),
                };
                self.run_command(Command::Document(DocumentCommand::TransformEach(
                    TransformRequest {
                        ids: self.selected_shapes.clone(),
                        scale_x,
                        scale_y,
                        ..TransformRequest::default()
                    },
                )));
            }
            TopMenuAction::AlignToKey(alignment) => {
                if let Some(key) = self.selected_shape {
                    self.run_command(Command::Document(DocumentCommand::ShapesAlignToKey {
                        ids: self.selected_shapes.clone(),
                        key,
                        alignment,
                    }));
                }
            }
            TopMenuAction::TransformAgain => {
                self.run_command(Command::Document(DocumentCommand::TransformAgain {
                    ids: self.selected_shapes.clone(),
                }));
            }
            TopMenuAction::CenterToPage => {
                // One move of the whole selection, so one shape works and it is one undo step.
                if let Some(bounds) = stencilcraft_ui_egui::selected_world_bounds(
                    &self.engine.doc,
                    &self.selected_shapes,
                ) {
                    let board = &self.engine.doc.board;
                    let target = stencilcraft_geom::Point::new(board.width_mm, board.height_mm)
                        .midpoint(stencilcraft_geom::Point::ZERO);
                    let shift = target - bounds.center();
                    self.run_command(Command::ShapesTransform {
                        ids: self.selected_shapes.clone(),
                        dx_mm: shift.x,
                        dy_mm: shift.y,
                        scale_x: 1.0,
                        scale_y: 1.0,
                        degrees: 0.0,
                    });
                }
            }
            TopMenuAction::SetStyle(style) => self.run_command(Command::ShapesSetStyle {
                ids: self.selected_shapes.clone(),
                style,
            }),
            TopMenuAction::PlaceText => {
                self.active_tool = ActiveTool::Text;
                self.status = "click the page where the text starts".to_string();
            }
            TopMenuAction::EditText => self.edit_selected_text(),
            TopMenuAction::InsertGlyph(glyph) => self.insert_glyph(&glyph.to_string()),
            TopMenuAction::ToggleTextBold => self.toggle_text_face(true),
            TopMenuAction::ToggleTextItalic => self.toggle_text_face(false),
            TopMenuAction::UseRecentFont(index) => self.use_recent_font(index),
            TopMenuAction::TextChangeCase(case) => {
                let ids: Vec<u64> = self.selected_text_ids().collect();
                if !ids.is_empty() {
                    if self
                        .text_session
                        .as_ref()
                        .and_then(|s| s.id)
                        .is_some_and(|id| ids.contains(&id))
                    {
                        self.text_session = None;
                    }
                    self.run_adding(
                        Command::TextChangeCase { ids, case },
                        true,
                        "changed text case",
                    );
                }
            }
            TopMenuAction::TextToOutlines => {
                let ids: Vec<u64> = self.selected_text_ids().collect();
                if !ids.is_empty() {
                    self.select_added(Command::TextToOutlines { ids });
                }
            }
            TopMenuAction::TextUngroupLetters => {
                let ids: Vec<u64> = self.selected_text_ids().collect();
                let mut letters = Vec::new();
                for id in ids {
                    match self.engine.run(Command::TextUngroup {
                        id,
                        to: stencilcraft_engine::text::UngroupTo::Letters,
                    }) {
                        Ok(stencilcraft_engine::Effect::ShapesAdded { ids }) => letters.extend(ids),
                        Ok(_) => {}
                        Err(e) => self.status = e.to_string(),
                    }
                }
                if !letters.is_empty() {
                    self.set_selection(letters);
                    self.status = "ungrouped to letters".to_string();
                }
            }
            TopMenuAction::SelectNextObject { above } => self.select_next_object(above),
            TopMenuAction::SelectInverse => {
                self.handle_edit_action(panels::EditAction::SelectInverse);
            }
            TopMenuAction::SelectMatching(kind) => self.select_matching(kind),
            TopMenuAction::SelectSameStyle => {
                let styles: Vec<CutStyle> = self
                    .selected_shapes
                    .iter()
                    .map(|id| stencilcraft_engine::document::style_of_shape(&self.engine.doc, *id))
                    .collect();
                let same: Vec<u64> = self
                    .engine
                    .doc
                    .shapes()
                    .filter(|shape| {
                        styles.contains(&stencilcraft_engine::document::style_of_shape(
                            &self.engine.doc,
                            shape.id,
                        ))
                    })
                    .map(|shape| shape.id)
                    .collect();
                self.set_selection(same);
            }
            TopMenuAction::SelectSameLayer => {
                let same: Vec<u64> = self
                    .engine
                    .doc
                    .layers
                    .iter()
                    .filter(|layer| {
                        layer
                            .members
                            .iter()
                            .any(|id| self.selected_shapes.contains(id))
                    })
                    .flat_map(|layer| layer.members.iter().copied())
                    .collect();
                self.set_selection(same);
            }
            TopMenuAction::ShowDesign => self.send_mode = false,
            TopMenuAction::ShowSend => {
                self.show_send();
            }
            TopMenuAction::ShowPanel(panel) => self.show_panel(panel),
            TopMenuAction::DirectSelectTool => self.active_tool = ActiveTool::DirectSelect,
            TopMenuAction::DryRun => {
                // The laser program the machine will run, not the cutter outline.
                self.show_panel(WorkspacePanel::GcodePreview);
                // Read the program off the UI thread so a dense raster never freezes the
                // window; the status reports it when the job lands.
                self.refresh_gcode_preview_now();
                self.dry_run_waiting = true;
                self.status = "dry run: generating the preview…".to_string();
            }
            TopMenuAction::Quit => {
                if self.any_tab_modified() {
                    self.pending_quit = true;
                } else {
                    self.quit_requested = true;
                }
            }
            TopMenuAction::NotYet => self.status = menus::NOT_YET.to_lowercase(),
            TopMenuAction::Edit(action) => self.handle_edit_action(action),
            TopMenuAction::FitView => self.pending_view_command = Some(CanvasViewCommand::Fit),
            TopMenuAction::CenterView => {
                self.pending_view_command = Some(CanvasViewCommand::Center)
            }
            TopMenuAction::ActualSize => {
                self.pending_view_command = Some(CanvasViewCommand::ZoomPercent(100))
            }
            TopMenuAction::ZoomSelection => {
                if self.picked_geometry().is_empty() {
                    self.status = "zoom to selection: select shapes first".to_string();
                } else {
                    self.pending_view_command = Some(CanvasViewCommand::Selection);
                }
            }
            TopMenuAction::ZoomPercent(percent) => {
                self.pending_view_command = Some(CanvasViewCommand::ZoomPercent(percent))
            }
            TopMenuAction::RotateView(turns) => {
                self.pending_view_command = Some(CanvasViewCommand::Rotate(turns))
            }
            TopMenuAction::ToggleSnapGrid => {
                let on = !self.engine.doc.snap.grid;
                self.run_snap_set(|s| s.grid = Some(on));
            }
            TopMenuAction::ToggleSmartSnapping => {
                // Silhouette's Smart Snapping: other objects' edges, centres and spacing.
                let on = !self.engine.doc.snap.objects;
                self.run_snap_set(|s| {
                    s.objects = Some(on);
                    s.spacing = Some(on);
                });
            }
            TopMenuAction::ToggleSnapPoint => {
                let on = !self.engine.doc.snap.points;
                self.run_snap_set(|s| s.points = Some(on));
            }
            TopMenuAction::ToggleSmartGuides => {
                self.prefs.smart_guides = !self.prefs.smart_guides;
                self.save_prefs();
            }
            TopMenuAction::ToggleShowGuides => {
                self.prefs.show_guides = !self.prefs.show_guides;
                self.save_prefs();
            }
            TopMenuAction::ToggleLockGuides => {
                let locked = !self.guides_locked();
                self.run_command(Command::Document(DocumentCommand::GuideLockAll { locked }));
            }
            TopMenuAction::MakeGuides => {
                let ids = self.selected_shapes.clone();
                self.run_command(Command::Document(DocumentCommand::GuideMake { ids }));
                self.retain_valid_selection();
            }
            TopMenuAction::ReleaseGuides => {
                if let Ok(stencilcraft_engine::Effect::ShapesAdded { ids }) = self
                    .engine
                    .run(Command::Document(DocumentCommand::GuideRelease {}))
                {
                    self.status = format!("released {} guides", ids.len());
                    self.set_selection(ids);
                }
            }
            TopMenuAction::ClearGuides => {
                self.run_command(Command::Document(DocumentCommand::GuideClear {}))
            }
            TopMenuAction::ZoomIn => {
                let current = self.pending_zoom.unwrap_or(self.view.zoom);
                self.pending_zoom = Some((current * 1.25).clamp(0.05, 400.0));
            }
            TopMenuAction::ZoomOut => {
                let current = self.pending_zoom.unwrap_or(self.view.zoom);
                self.pending_zoom = Some((current / 1.25).clamp(0.05, 400.0));
            }
            TopMenuAction::ToggleRulers => {
                self.prefs.show_rulers = !self.prefs.show_rulers;
                self.save_prefs();
            }
            TopMenuAction::ToggleGrid => {
                self.prefs.show_grid = !self.prefs.show_grid;
                self.save_prefs();
            }
            TopMenuAction::ToggleKerfPreview => self.kerf_preview = !self.kerf_preview,
            TopMenuAction::ToggleGcodePreview => {
                let panel = WorkspacePanel::GcodePreview;
                if self.workspace.layout().contains(&panel) {
                    self.close_panel(panel);
                } else {
                    self.show_panel(panel);
                }
            }
            TopMenuAction::OpenEffect(menu) => self.open_effect(menu),
            TopMenuAction::SendToLayer(index) => self.send_to_layer(index),
            TopMenuAction::ImportVector(kind) => self.import_vector_dialog(kind),
            TopMenuAction::MailMerge => self.mail_merge_dialog(),
            TopMenuAction::Export(kind) => self.export_dialog(kind),
            TopMenuAction::SaveSelectionAs => self.save_selection_dialog(),
            TopMenuAction::ExportSelection => self.export_selection_dialog(),
            TopMenuAction::RevertDoc => self.request_revert_document(),
            TopMenuAction::Print => self.print_requested = true,
            TopMenuAction::TypeOnPath => self.type_on_path(),
            TopMenuAction::Machine(action) => self.queue_machine_action(action),
            TopMenuAction::ToggleMatPreview => {
                self.prefs.mat_preview = !self.prefs.mat_preview;
                self.save_prefs();
            }
            TopMenuAction::ToggleMirror => self.send.mirror = !self.send.mirror,
            TopMenuAction::BeginDistort { rows, columns } => self.begin_distort(rows, columns),
            TopMenuAction::CancelSend => {
                self.send
                    .cancel
                    .store(true, std::sync::atomic::Ordering::SeqCst);
                self.status = i18n::t("Cancel requested. Use the cutter controls to stop motion.");
            }
            TopMenuAction::SetSendMode(mode) => {
                self.send.mode = mode;
                self.show_send();
            }
            TopMenuAction::ToggleStarterMode => {
                self.prefs.starter_mode = !self.prefs.starter_mode;
                self.save_prefs();
                self.apply_default_workspace(false);
            }
            TopMenuAction::LoadOnMat(on) => {
                if on {
                    if machine_catalog::has_mats(self.send.model)
                        && self.mat == stencilcraft_machine::Mat::None
                    {
                        let mat = self
                            .mat_before_unload
                            .take()
                            .filter(|m| mat_supported(machine_catalog::caps(self.send.model), *m))
                            .or_else(|| {
                                machine_catalog::caps(self.send.model)?
                                    .mats
                                    .first()
                                    .copied()
                            })
                            .unwrap_or(stencilcraft_machine::Mat::None);
                        self.set_mat(mat);
                    }
                } else if self.mat != stencilcraft_machine::Mat::None {
                    self.mat_before_unload = Some(self.mat);
                    self.set_mat(stencilcraft_machine::Mat::None);
                }
            }
            TopMenuAction::CurveText => self.curve_text(),
            TopMenuAction::CloseDoc => self.request_close_tab(self.tabs.active),
            TopMenuAction::CloseAllDocs => self.request_close_all_tabs(),
            TopMenuAction::ToggleAttach => self.toggle_attach(),
            TopMenuAction::Flatten => self.flatten_selection(),
            TopMenuAction::ClipMake => self.make_clipping_mask(),
            TopMenuAction::ClipRelease => self.release_clipping_mask(),
            TopMenuAction::LiveCombine(operation) => self.live_combine(operation),
            TopMenuAction::Uncombine => self.release_clipping_mask(),
            TopMenuAction::ApplyLastEffect => self.apply_last_effect(),
            TopMenuAction::ToggleOutlineView => {
                self.prefs.outline_view = !self.prefs.outline_view;
                self.save_prefs();
            }
            TopMenuAction::ToggleCutBorder => {
                self.prefs.show_cut_border = !self.prefs.show_cut_border;
                self.save_prefs();
            }
            TopMenuAction::TogglePrintBorder => {
                self.prefs.show_print_border = !self.prefs.show_print_border;
                self.save_prefs();
            }
            TopMenuAction::ToggleDimensions => {
                self.prefs.show_dimensions = !self.prefs.show_dimensions;
                self.save_prefs();
            }
            TopMenuAction::TogglePrintCutMarks => {
                self.prefs.print_cut_marks = !self.prefs.print_cut_marks;
                self.save_prefs();
            }
            TopMenuAction::ResetWorkspace => self.reset_workspace(),
            TopMenuAction::CreateTrimMarks => self.create_trim_marks(),
            TopMenuAction::OpenSplitIntoGrid => self.split_grid.open = true,
            TopMenuAction::OpenSmartPunctuation => self.smart_punctuation.open = true,
            TopMenuAction::ShowInFolder => self.show_in_folder(),
            TopMenuAction::FileInfo => self.file_info_open = true,
            TopMenuAction::EditCustomDictionary => self.custom_dictionary_open = true,
            TopMenuAction::KeyboardShortcuts => self.keyboard_shortcuts_open = true,
            TopMenuAction::UpdateSelection => self.update_active_saved_selection(),
            TopMenuAction::TogglePresentationMode => {
                self.presentation_mode = !self.presentation_mode;
            }
            TopMenuAction::SetScreenMode(on) => {
                self.fullscreen = on;
                self.pending_fullscreen = Some(on);
            }
            TopMenuAction::CheckSpelling => self.open_spelling(),
            TopMenuAction::FindAndReplace => {
                self.open_find_replace(craft_text::ui::find::FindTab::Replace);
            }
            TopMenuAction::FindNext => self.find_next_action(),
            TopMenuAction::SetTheme(theme) => {
                self.theme = theme;
                self.save_prefs();
            }
            TopMenuAction::HelpFileCompatibility => {
                self.design_file_reference =
                    Some(design_file_compatibility::ReferenceVendor::default());
            }
            TopMenuAction::HelpAbout => self.about_open = true,
            TopMenuAction::HelpManual | TopMenuAction::HelpCheatsheet => {
                self.status = "StencilCraft: clean-room Rust cut preparation".to_string();
            }
        }
    }

    pub fn top_panel(&mut self, ui: &mut egui::Ui) {
        let doc_name = self
            .open_path
            .as_deref()
            .and_then(|p| std::path::Path::new(p).file_name()?.to_str())
            .map(str::to_string)
            .unwrap_or_else(|| {
                format!("{}.{}", self.doc_title, stencilcraft_doc::FORMAT_EXTENSION)
            });
        let app_name = if launch_profile::current().is_nightly() {
            "StencilCraft Nightly"
        } else {
            "StencilCraft"
        };
        let title_text = format!("{app_name} — {doc_name}");

        let menus = self.build_menu_bar();
        let mut chosen_action = None;
        let mut undo_clicked = false;
        let mut redo_clicked = false;
        let mut switch_theme_clicked = false;

        let can_undo = self.can_undo_action();
        let can_redo = self.engine.can_redo();
        let (theme_icon, next_theme) = match self.theme {
            stencilcraft_ui_egui::ColorTheme::Dark => {
                (IconId::new("sun"), stencilcraft_ui_egui::ColorTheme::Light)
            }
            stencilcraft_ui_egui::ColorTheme::Light => {
                (IconId::new("moon"), stencilcraft_ui_egui::ColorTheme::Dark)
            }
        };

        let resp = TitleBar::new()
            .id_salt("stencilcraft-title-bar")
            .show_titled(
                ui,
                Title::new(title_text),
                |ui, _| {
                    #[cfg(not(target_arch = "wasm32"))]
                    if IconButton::new(IconId::new("home"))
                        .label(i18n::t("Home"))
                        .show(ui)
                        .clicked()
                    {
                        chosen_action = Some(TopMenuAction::ToggleHome);
                    }
                    if self.native_menu.is_none() {
                        chosen_action = chosen_action.or(menus::show_bar(ui, &menus));
                    }
                },
                |ui, _| {
                    if IconButton::new(theme_icon.clone())
                        .label(i18n::t("Switch Theme"))
                        .show(ui)
                        .clicked()
                    {
                        switch_theme_clicked = true;
                    }
                    Divider::vertical().show(ui);
                    if IconButton::new(IconId::new("undo"))
                        .label(i18n::t("Undo"))
                        .enabled(can_undo)
                        .show(ui)
                        .clicked()
                    {
                        undo_clicked = true;
                    }
                    if IconButton::new(IconId::new("redo"))
                        .label(i18n::t("Redo"))
                        .enabled(can_redo)
                        .show(ui)
                        .clicked()
                    {
                        redo_clicked = true;
                    }
                },
            );

        if resp.close_requested {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }

        if undo_clicked {
            self.perform_undo();
        }
        if redo_clicked {
            self.perform_redo();
        }
        if switch_theme_clicked {
            self.theme = next_theme;
            self.save_prefs();
        }
        if let Some(action) = chosen_action {
            self.handle_menu_action(action);
        }
    }

    pub fn options_bar(&mut self, ui: &mut egui::Ui) {
        let active_tool = self.active_tool;
        let count = self.selected_shapes.len();
        let selected_shape_id = self.selected_shape;
        let selection_bounds =
            stencilcraft_ui_egui::selected_world_bounds(&self.engine.doc, &self.selected_shapes)
                .map(|b| [b.x0, b.y0, b.width(), b.height()]);
        let mut pivot = self.panels.pivot;
        let mut link_aspect = self.prefs.link_aspect;
        let mut bound_edit = None;
        let kerf_val_init = self.kerf_draft.unwrap_or(self.engine.doc.kerf.width_mm);
        let kerf_max_mm = self.kerf_ui_max_mm();
        let object_count = self.engine.doc.shape_count();

        let mut preview_kerf = self.kerf_preview;
        let mut show_rulers = self.prefs.show_rulers;
        let mut show_grid = self.prefs.show_grid;
        #[cfg(not(target_arch = "wasm32"))]
        let mut send_mode = self.send_mode;
        let mut new_kerf = None;
        let mut live_kerf_draft: Option<Option<f64>> = None;
        let mut similar: Option<SimilarBy> = None;
        let mut do_unite = false;
        let mut do_minus = false;
        let mut knife_solid = self.panels.knife_solid;
        let mut knife_gap = self.panels.knife_gap_mm;
        let mut eraser_solid = self.panels.eraser_solid;
        let mut eraser_round = self.panels.eraser_round;
        let mut eraser_size = self.panels.eraser_size_mm;
        let mut freehand_auto_close = self.panels.freehand_auto_close;
        let mut shape_options = (
            self.panels.polygon_sides,
            self.panels.star_points,
            self.panels.star_inner_pct,
            self.panels.corner_radius_mm,
        );

        // The old bar's leading, body and trailing cells, in reading order in the bar's body.
        let _ = Bar::new("Tool options", BarKind::Options)
            .id_salt("stencilcraft-options")
            // Make stays at the bar's far end, where the selection's own controls never move it.
            .trailing(|ui, _| {
                let noun = if object_count == 1 {
                    "object"
                } else {
                    "objects"
                };
                let _ = Text::new(format!("{object_count} {noun}")).show(ui);
                #[cfg(not(target_arch = "wasm32"))]
                let (mode_label, variant) = if send_mode {
                    ("← Design", Variant::SECONDARY)
                } else {
                    ("Make →", Variant::PRIMARY)
                };
                #[cfg(not(target_arch = "wasm32"))]
                if Button::new(mode_label)
                    .id_salt("opt-send-mode")
                    .variant(variant)
                    .size(ControlSize::Sm)
                    .show(ui)
                    .clicked()
                {
                    send_mode = !send_mode;
                }
            })
            .show(ui, |ui, _| {
                {
                    let _ = BarTool::new(active_tool.icon(), active_tool.label()).show(ui);
                }
                {
                    // The drawing tool's own settings come first, as in Silhouette Studio,
                    // whether or not the shape just drawn is selected.
                    let field = |ui: &mut egui::Ui,
                                 id: &str,
                                 label: &str,
                                 value: &mut f64,
                                 range: std::ops::RangeInclusive<f64>,
                                 unit: &str| {
                        let _ = Text::new(label.to_owned()).show(ui);
                        let (shown, range, unit, per) = panels::in_display(*value, range, unit);
                        let edit = NumberField::new(label.to_owned(), Bind::given(Some(shown)))
                            .id_salt(id.to_owned())
                            .range(range)
                            .max_decimals(3)
                            .unit(panels::unit_text(unit))
                            .show(ui);
                        if let Some(v) = live_number(&edit.events) {
                            *value = v / per;
                        }
                    };
                    let (sides, points, inner, corner) = &mut shape_options;
                    let shown = match active_tool {
                        ActiveTool::Polygon => {
                            field(ui, "opt-sides", "Sides", sides, 3.0..=64.0, "{n}");
                            true
                        }
                        ActiveTool::Star => {
                            field(ui, "opt-points", "Points", points, 3.0..=64.0, "{n}");
                            field(ui, "opt-inner", "Inner", inner, 5.0..=95.0, "{n} %");
                            true
                        }
                        ActiveTool::RoundedRect => {
                            field(ui, "opt-corner", "Corner", corner, 0.0..=500.0, "{n} mm");
                            true
                        }
                        ActiveTool::Freehand | ActiveTool::SmoothFreehand => {
                            let _ = ToggleButton::new(
                                crate::i18n::t("Auto Close"),
                                Bind::bound(&mut freehand_auto_close),
                            )
                            .id_salt("opt-freehand-auto-close")
                            .size(ControlSize::Sm)
                            .show(ui);
                            true
                        }
                        ActiveTool::Knife => {
                            let _ = ToggleButton::new("Solid", Bind::bound(&mut knife_solid))
                                .id_salt("opt-knife-solid")
                                .size(ControlSize::Sm)
                                .show(ui);
                            field(
                                ui,
                                "opt-knife-gap",
                                "Gap",
                                &mut knife_gap,
                                0.0..=100.0,
                                "{n} mm",
                            );
                            true
                        }
                        ActiveTool::Eraser => {
                            let _ = ToggleButton::new("Solid", Bind::bound(&mut eraser_solid))
                                .id_salt("opt-eraser-solid")
                                .size(ControlSize::Sm)
                                .show(ui);
                            let _ = ToggleButton::new("Round", Bind::bound(&mut eraser_round))
                                .id_salt("opt-eraser-round")
                                .size(ControlSize::Sm)
                                .show(ui);
                            field(
                                ui,
                                "opt-eraser-size",
                                "Size",
                                &mut eraser_size,
                                0.1..=500.0,
                                "{n} mm",
                            );
                            true
                        }
                        _ => false,
                    };
                    if shown {
                        Divider::vertical().show(ui);
                    }
                    if count == 0 {
                        let _ = Text::new("No selection").show(ui);
                        Divider::vertical().show(ui);
                        let kerf_val = kerf_val_init;
                        let _ = Text::new("Kerf:").show(ui);
                        let (shown, range, unit, per) =
                            panels::in_display(kerf_val, 0.0..=kerf_max_mm, "{n} mm");
                        let edit = NumberField::new("Kerf", Bind::given(Some(shown)))
                            .id_salt("opt-kerf")
                            .range(range)
                            .max_decimals(4)
                            .unit(panels::unit_text(unit))
                            .show(ui);
                        if let Some(val) = committed_number(&edit.events) {
                            new_kerf = Some((val / per).clamp(0.0, kerf_max_mm));
                            live_kerf_draft = Some(None);
                        } else if edit.events.cancel_reason().is_some() {
                            live_kerf_draft = Some(None);
                        } else if let Some(raw) = edit.events.value() {
                            live_kerf_draft = Some(
                                raw.filter(|v| v.is_finite())
                                    .map(|v| (v / per).clamp(0.0, kerf_max_mm)),
                            );
                        }
                        let _ = ToggleButton::new("Preview Kerf", Bind::bound(&mut preview_kerf))
                            .id_salt("opt-preview-kerf")
                            .size(ControlSize::Sm)
                            .show(ui);
                    } else {
                        let title = match (count, selected_shape_id) {
                            (1, Some(id)) => format!("Shape #{id}"),
                            _ => format!("{count} shapes"),
                        };
                        let _ = Text::new(title).show(ui);
                        // A generic "select similar" pill: pick what to match on.
                        let pill = Button::new("Select similar")
                            .id_salt("opt-select-similar")
                            .size(ControlSize::Sm)
                            .show(ui)
                            .response;
                        let modes = [
                            Entry::new(SimilarBy::Stroke, "Same stroke"),
                            Entry::new(SimilarBy::Fill, "Same fill"),
                            Entry::new(SimilarBy::Both, "Same stroke and fill"),
                        ];
                        if let Some(by) = Menu::new("Select similar")
                            .opened_by(&pill, Trigger::Press)
                            .pick(ui, &modes)
                            .picked
                        {
                            similar = Some(by);
                        }
                        if let Some(b) = selection_bounds {
                            Divider::vertical().show(ui);
                            let mut picked = Some(pivot);
                            let _ =
                                ReferencePoint::new("Reference point", Bind::bound(&mut picked))
                                    .id_salt("opt-ref-point")
                                    .compact()
                                    .show(ui);
                            if let Some(anchor) = picked {
                                pivot = anchor;
                            }
                            let (u, v) = pivot.uv();
                            let shown = [b[0] + u * b[2], b[1] + v * b[3], b[2], b[3]];
                            for (i, name) in ["X", "Y", "W", "H"].into_iter().enumerate() {
                                if i == 3 {
                                    let _ = craft_ui::text::link_toggle(
                                        "Keep ratio",
                                        Bind::bound(&mut link_aspect),
                                    )
                                    .id_salt("opt-aspect-link")
                                    .size(ControlSize::Sm)
                                    .show(ui);
                                }
                                let _ = Text::new(format!("{name}:")).show(ui);
                                let min = if i < 2 { -10_000.0 } else { 0.01 };
                                let (value, range, unit, per) =
                                    panels::in_display(shown[i], min..=10_000.0, "{n} mm");
                                let edit = NumberField::new(name, Bind::given(Some(value)))
                                    .id_salt(("opt-bound", selected_shape_id, i))
                                    .range(range)
                                    .max_decimals(3)
                                    .unit(panels::unit_text(unit))
                                    .show(ui);
                                if let Some(value) = committed_number(&edit.events) {
                                    bound_edit = Some((b, i, value / per));
                                }
                            }
                        }
                    }
                    if count >= 2 {
                        Divider::vertical().show(ui);
                        if Button::new("Unite")
                            .id_salt("opt-unite")
                            .size(ControlSize::Sm)
                            .show(ui)
                            .clicked()
                        {
                            do_unite = true;
                        }
                        if Button::new("Minus Front")
                            .id_salt("opt-minus-front")
                            .size(ControlSize::Sm)
                            .show(ui)
                            .clicked()
                        {
                            do_minus = true;
                        }
                    }
                }
                {
                    Divider::vertical().show(ui);
                    let _ = ToggleButton::new("Rulers", Bind::bound(&mut show_rulers))
                        .id_salt("opt-rulers")
                        .icon(IconId::new("ruler"))
                        .size(ControlSize::Sm)
                        .show(ui);
                    let _ = ToggleButton::new("Grid", Bind::bound(&mut show_grid))
                        .id_salt("opt-grid")
                        .icon(IconId::new("grid"))
                        .size(ControlSize::Sm)
                        .show(ui);
                }
            });

        self.panels.pivot = pivot;
        if link_aspect != self.prefs.link_aspect {
            self.prefs.link_aspect = link_aspect;
            self.save_prefs();
        }
        if let Some((from, field, value)) = bound_edit {
            let to = panels::edit_bounds(from, pivot, field, value, link_aspect);
            if let Some(command) = panels::bounds_command(self.selected_shapes.clone(), from, to) {
                self.run_command(command);
            }
        }
        self.kerf_preview = preview_kerf;
        if let Some(draft) = live_kerf_draft {
            self.kerf_draft = draft;
            self.kerf_draft_source = draft.map(|_| KerfDraftSource::OptionsBar);
        } else if count > 0 && new_kerf.is_none() {
            self.commit_pending_options_bar_kerf();
        }
        if show_rulers != self.prefs.show_rulers || show_grid != self.prefs.show_grid {
            self.prefs.show_rulers = show_rulers;
            self.prefs.show_grid = show_grid;
            self.save_prefs();
        }
        #[cfg(not(target_arch = "wasm32"))]
        if send_mode && !self.send_mode {
            self.commit_pending_options_bar_kerf();
            self.show_send();
        } else {
            self.send_mode = send_mode;
        }
        (
            self.panels.polygon_sides,
            self.panels.star_points,
            self.panels.star_inner_pct,
            self.panels.corner_radius_mm,
        ) = shape_options;
        self.panels.knife_solid = knife_solid;
        self.panels.knife_gap_mm = knife_gap;
        self.panels.eraser_solid = eraser_solid;
        self.panels.eraser_round = eraser_round;
        self.panels.eraser_size_mm = eraser_size;
        self.panels.freehand_auto_close = freehand_auto_close;
        if let Some(by) = similar {
            self.select_similar(by);
        }
        if let Some(k) = new_kerf {
            self.run_command(Command::KerfSet { width_mm: k });
        }
        if do_unite {
            self.run_pathfinder(BooleanOperation::Union);
        }
        if do_minus {
            self.run_pathfinder(BooleanOperation::Difference);
        }
    }

    fn barcode_controls(&mut self, ui: &mut egui::Ui) {
        use stencilcraft_engine::barcode::Symbology;
        let draft = &mut self.barcode;
        let choices = [
            Entry::new(Symbology::Qr, "QR code"),
            Entry::new(Symbology::Code128, "Code 128"),
        ];
        let _ = Select::new("Format", Bind::bound(&mut draft.symbology), &choices)
            .id_salt("barcode-format")
            .show(ui);
        let _ = TextField::new("Text to encode", Bind::bound(&mut draft.text))
            .id_salt("barcode-text")
            .placeholder("Text or URL")
            .show(ui);
        let qr = draft.symbology == Symbology::Qr;
        if !qr {
            panels::hint(ui, "Use up to 128 ASCII characters.");
        }
        for (key, label, value) in [
            ("barcode-x", "X", &mut draft.x),
            ("barcode-y", "Y", &mut draft.y),
        ] {
            panels::number(
                ui,
                key,
                label,
                value,
                -10000.0..=10000.0,
                "{n} mm",
                &self.locale_numbers,
            );
        }
        panels::number(
            ui,
            "barcode-width",
            if qr { "Side" } else { "Width" },
            &mut draft.width,
            0.1..=10000.0,
            "{n} mm",
            &self.locale_numbers,
        );
        if !qr {
            panels::number(
                ui,
                "barcode-height",
                "Height",
                &mut draft.height,
                0.1..=10000.0,
                "{n} mm",
                &self.locale_numbers,
            );
        }
        panels::hint(
            ui,
            "Size includes the blank margin. Keep it clear of other artwork.",
        );
        if Button::new("Add code")
            .id_salt("barcode-add")
            .enabled(!draft.text.is_empty())
            .show(ui)
            .clicked()
        {
            let mut args = draft.clone();
            if qr {
                args.height = args.width;
            }
            self.select_added(Command::GenerateBarcode(args));
        }
    }

    pub fn tools_panel(&mut self, ui: &mut egui::Ui) {
        let has_selection = !self.selected_shapes.is_empty();
        let mut lasso = self.active_tool == ActiveTool::LassoSelect;
        let was_lasso = lasso;
        let mut clicked = None;
        let _ = Panel::new("Tools")
            .id_salt("stencilcraft-tools-panel")
            .show(ui, |ui, _| {
                let _ = Section::fixed("Select")
                    .id_salt("tools-select")
                    .show(ui, |ui, _| {
                        Row::new().wrap(true).show(ui, |ui, _| {
                            let _ = ToggleButton::new("Lasso select", Bind::bound(&mut lasso))
                                .id_salt("tools-lasso")
                                .icon(IconId::new("lasso"))
                                .size(ControlSize::Sm)
                                .show(ui);
                            for (label, icon, enabled, tool) in [
                                ("Deselect", "close", has_selection, ToolsAction::Deselect),
                                ("Duplicate", "copy", has_selection, ToolsAction::Duplicate),
                                ("Delete", "trash", has_selection, ToolsAction::Delete),
                            ] {
                                if Button::new(label)
                                    .id_salt(("tools", label))
                                    .icon(IconId::new(icon))
                                    .enabled(enabled)
                                    .size(ControlSize::Sm)
                                    .show(ui)
                                    .clicked()
                                {
                                    clicked = Some(tool);
                                }
                            }
                        });
                    });
                let _ = Section::fixed("Add")
                    .id_salt("tools-add")
                    .show(ui, |ui, _| {
                        Row::new().wrap(true).show(ui, |ui, _| {
                            for (label, icon, tool) in [
                                ("Rectangle", "rectangle", ToolsAction::Rectangle),
                                ("Image", "image", ToolsAction::Image),
                                ("Text", "text", ToolsAction::Text),
                            ] {
                                if Button::new(label)
                                    .id_salt(("tools-add", label))
                                    .icon(IconId::new(icon))
                                    .size(ControlSize::Sm)
                                    .show(ui)
                                    .clicked()
                                {
                                    clicked = Some(tool);
                                }
                            }
                        });
                    });
                let _ = Section::new("Barcode and QR code")
                    .id_salt("tools-barcode")
                    .show(ui, |ui, _| self.barcode_controls(ui));
            });
        if lasso != was_lasso {
            self.active_tool = if lasso {
                ActiveTool::LassoSelect
            } else {
                ActiveTool::Select
            };
        }
        match clicked {
            Some(ToolsAction::Deselect) => self.set_selection([]),
            Some(ToolsAction::Duplicate) => self.duplicate_selection(),
            Some(ToolsAction::Delete) => self.delete_selection(),
            Some(ToolsAction::Rectangle) => {
                self.run_command(Command::ShapeAddRect {
                    x: 20.0,
                    y: 20.0,
                    width: 40.0,
                    height: 30.0,
                });
                self.select_latest_shape();
            }
            Some(ToolsAction::Image) => self.import_image_dialog(),
            Some(ToolsAction::Text) => self.active_tool = ActiveTool::Text,
            None => {}
        }
    }

    pub fn inspector_panel(&mut self, ui: &mut egui::Ui) {
        // The header: icon, title and kind, as the old `InspectorHeader`s.
        let (icon, title, kind, target): (Option<&str>, String, Option<&str>, u64) =
            if self.send_mode {
                (Some("scissors"), "Make".to_owned(), Some("USB cutter"), 0)
            } else {
                match self.selected_shapes.as_slice() {
                    [] => (None, "Document".to_owned(), None, 1),
                    [id] => (
                        Some("spline"),
                        format!("Shape #{id}"),
                        Some("Path"),
                        2 + *id,
                    ),
                    ids => (None, format!("{} objects", ids.len()), None, 1),
                }
            };
        let mut inspector = Inspector::new("Properties")
            .target(("stencilcraft-inspector", target))
            .header(title);
        if let Some(icon) = icon {
            inspector = inspector.icon(IconSpec::svg(IconId::new(icon)));
        }
        if let Some(kind) = kind {
            inspector = inspector.kind(kind);
        }
        let _ = inspector.show(ui, |ui, _| {
            // Inspector owns the scroll region for both Properties and Send.
            Stack::new()
                .pad(craft_ui::contract::Pad::Regular)
                .fill_width()
                .show(ui, |ui, _| {
                    if self.send_mode {
                        let _ =
                            Text::new("Review your material and machine settings before cutting.")
                                .role(TypeRole::Caption)
                                .shade(Shade::Muted)
                                .show(ui);
                        self.send_tab(ui);
                        if Button::new("← Back to canvas")
                            .id_salt("send-back")
                            .show(ui)
                            .clicked()
                        {
                            self.send_mode = false;
                        }
                    } else {
                        self.inspector(ui);
                    }
                });
        });
    }

    pub fn inspector(&mut self, ui: &mut egui::Ui) {
        if !self.selected_shapes.is_empty()
            && Button::new("Add to operation")
                .size(ControlSize::Sm)
                .show(ui)
                .clicked()
        {
            self.assign_dialog = true;
        }
        if machine_catalog::has_mats(self.send.model) {
            let mat_entries = machine_catalog::mat_entries(self.send.model);
            let mut committed = None;
            panels::labelled(ui, "Cutting mat", |ui| {
                let edit = Select::new("Cutting mat", Bind::given(self.mat), &mat_entries)
                    .id_salt("design-mat")
                    .show(ui);
                if let Some(&mat) = edit.events.committed() {
                    committed = Some(mat);
                }
            });
            if let Some(mat) = committed {
                self.set_mat(mat);
            }
        } else {
            self.preparation_surface_ui(ui);
        }

        if let Some(id) = (self.selected_shapes.len() == 1)
            .then_some(self.selected_shape)
            .flatten()
        {
            if let Some(bounds) = self
                .engine
                .doc
                .get_shape(id)
                .and_then(stencilcraft_doc::Shape::bounds)
            {
                let from = [bounds.x0, bounds.y0, bounds.width(), bounds.height()];
                let mut edited_field: Option<(usize, f64)> = None;
                let mut action = None;
                let _ = Section::new("Transform")
                    .id_salt("inspector-transform")
                    .show(ui, |ui, _| {
                        // X and Y, then W and H, two to a row, each named by its glyph as before.
                        let names = ["X", "Y", "W", "H"];
                        for (a, b) in [(0, 1), (2, 3)] {
                            Row::new().show(ui, |ui, _| {
                                for index in [a, b] {
                                    let _ = Text::new(names[index]).role(TypeRole::Label).show(ui);
                                    let min = if index < 2 { -10_000.0 } else { 0.01 };
                                    let (value, range, unit, per) =
                                        panels::in_display(from[index], min..=10_000.0, "{n} mm");
                                    let edit =
                                        NumberField::new(names[index], Bind::given(Some(value)))
                                            .id_salt(("bound", id, index))
                                            .range(range)
                                            .max_decimals(3)
                                            .unit(panels::unit_text(unit))
                                            .show(ui);
                                    if let Some(v) = committed_number(&edit.events) {
                                        edited_field = Some((index, v / per));
                                    }
                                }
                            });
                        }
                        Row::new().wrap(true).show(ui, |ui, _| {
                            for (label, op) in [
                                ("−15°", ShapeAction::Rotate(-15.0)),
                                ("+15°", ShapeAction::Rotate(15.0)),
                                ("−10%", ShapeAction::Scale(0.9)),
                                ("+10%", ShapeAction::Scale(1.1)),
                            ] {
                                if Button::new(label)
                                    .id_salt(("inspector-shape", label))
                                    .size(ControlSize::Sm)
                                    .show(ui)
                                    .clicked()
                                {
                                    action = Some(op);
                                }
                            }
                        });
                        let _ = Text::new("Drag an object on the mat to reposition it.")
                            .role(TypeRole::Caption)
                            .shade(Shade::Muted)
                            .show(ui);
                    });
                if let Some((index, value)) = edited_field {
                    let to = panels::edit_bounds(
                        from,
                        craft_behavior::Anchor9::TopLeft,
                        index,
                        value,
                        false,
                    );
                    if let Some(command) = panels::bounds_command(vec![id], from, to) {
                        self.run_command(command);
                    }
                }
                match action {
                    Some(ShapeAction::Rotate(degrees)) => {
                        self.run_command(Command::ShapeRotate { id, degrees });
                    }
                    Some(ShapeAction::Scale(s)) => {
                        self.run_command(Command::ShapeScale {
                            id,
                            scale_x: s,
                            scale_y: s,
                        });
                    }
                    None => {}
                }
            } else if self.engine.doc.get_shape(id).is_none() {
                self.set_selection([]);
            }
        }

        if self.selected_shapes.len() >= 2 {
            let mut operation = None;
            let _ = Section::new("Pathfinder")
                .id_salt("inspector-pathfinder")
                .show(ui, |ui, _| {
                    Row::new().wrap(true).show(ui, |ui, _| {
                        for (label, op) in [
                            ("Unite", BooleanOperation::Union),
                            ("Minus Front", BooleanOperation::Difference),
                            ("Intersect", BooleanOperation::Intersect),
                            ("Exclude", BooleanOperation::Xor),
                            ("Divide", BooleanOperation::Divide),
                            ("Trim", BooleanOperation::Trim),
                            ("Merge", BooleanOperation::Merge),
                            ("Crop", BooleanOperation::Crop),
                            ("Outline", BooleanOperation::Outline),
                            ("Minus Back", BooleanOperation::MinusBack),
                        ] {
                            if Button::new(label)
                                .id_salt(("inspector-pathfinder", label))
                                .size(ControlSize::Sm)
                                .show(ui)
                                .clicked()
                            {
                                operation = Some(op);
                            }
                        }
                    });
                });
            if let Some(op) = operation {
                self.run_pathfinder(op);
            }
            let mut picked = None;
            let _ = Section::new("Align")
                .id_salt("inspector-align")
                .show(ui, |ui, _| {
                    if let Some(action) = panels::align_bar(ui, "inspector-align-bar", |action| {
                        align_command(action).is_some()
                    }) {
                        picked = Some(action);
                    }
                });
            match picked.and_then(align_command) {
                Some(AlignCommand::Align(alignment)) => {
                    self.run_command(Command::ShapesAlign {
                        ids: self.selected_shapes.clone(),
                        alignment,
                        to_board: false,
                    });
                }
                Some(AlignCommand::Distribute(axis)) => {
                    self.run_command(Command::ShapesDistribute {
                        ids: self.selected_shapes.clone(),
                        axis,
                    });
                }
                None => {}
            }
            Row::new().show(ui, |ui, _| {
                if Button::new("−15°")
                    .id_salt("inspector-rotate-ccw")
                    .show(ui)
                    .clicked()
                {
                    self.run_command(Command::ShapesTransform {
                        ids: self.selected_shapes.clone(),
                        dx_mm: 0.0,
                        dy_mm: 0.0,
                        scale_x: 1.0,
                        scale_y: 1.0,
                        degrees: -15.0,
                    });
                }
                if Button::new("+15°")
                    .id_salt("inspector-rotate-cw")
                    .show(ui)
                    .clicked()
                {
                    self.run_command(Command::ShapesTransform {
                        ids: self.selected_shapes.clone(),
                        dx_mm: 0.0,
                        dy_mm: 0.0,
                        scale_x: 1.0,
                        scale_y: 1.0,
                        degrees: 15.0,
                    });
                }
            });
        }

        // A group selected on its own: its name (Silhouette's Objects panel names groups).
        if let Some(group) = self.selected_group() {
            let current = self
                .engine
                .doc
                .groups
                .iter()
                .find(|g| g.id == group)
                .map(|g| g.name.clone())
                .unwrap_or_default();
            let mut draft = match &self.group_name_draft {
                Some((id, name)) if *id == group => name.clone(),
                _ => current.clone(),
            };
            let mut rename = false;
            let _ = Section::new("Group")
                .id_salt("inspector-group")
                .show(ui, |ui, _| {
                    let _ = craft_ui::text::TextField::new("Group name", Bind::bound(&mut draft))
                        .id_salt("inspector-group-name")
                        .show(ui);
                    rename = panels::button(ui, "Rename", draft.trim() != current);
                });
            if draft.chars().count() > MAX_GROUP_NAME {
                draft = draft.chars().take(MAX_GROUP_NAME).collect();
            }
            if rename {
                self.rename_group(group, &draft);
                self.group_name_draft = None;
            } else {
                self.group_name_draft = Some((group, draft));
            }
        }

        // A live Combine's operation can change later (Object › Combine (live)).
        if let Some((id, op)) = self.selected_combine() {
            let mut picked = op;
            let entries = [
                Entry::new(stencilcraft_doc::CombineOp::Unite, "Unite"),
                Entry::new(stencilcraft_doc::CombineOp::Subtract, "Subtract"),
                Entry::new(stencilcraft_doc::CombineOp::Intersect, "Intersect"),
                Entry::new(stencilcraft_doc::CombineOp::Exclude, "Exclude"),
            ];
            let mut uncombine = false;
            let _ = Section::new("Combine")
                .id_salt("inspector-combine")
                .show(ui, |ui, _| {
                    let _ = craft_ui::pickers::Select::new(
                        "Combine operation",
                        Bind::bound(&mut picked),
                        &entries,
                    )
                    .id_salt("inspector-combine-op")
                    .show(ui);
                    uncombine = panels::button(ui, "Uncombine", true);
                });
            if picked != op {
                self.run_command(Command::Production(
                    stencilcraft_engine::ProductionCommand::SetCombine {
                        id,
                        operation: picked,
                    },
                ));
                self.set_selection([id]);
            }
            if uncombine {
                self.release_clipping_mask();
            }
        }

        let kerf_width = self.kerf_draft.unwrap_or(self.engine.doc.kerf.width_mm);
        let kerf_max_mm = self.kerf_ui_max_mm();
        let mut kerf_events = craft_behavior::EditEvents::new();
        let mut kerf_preview = self.kerf_preview;
        let _ = Section::new("Cut settings")
            .id_salt("inspector-cut")
            .show(ui, |ui, _| {
                let _ = Text::new(format!(
                    "Kerf  {}",
                    stencilcraft_ui_egui::length_unit().format(kerf_width, 2)
                ))
                .role(TypeRole::Label)
                .shade(Shade::Muted)
                .show(ui);
                kerf_events = Slider::new(Bind::given(kerf_width), 0.0..=kerf_max_mm)
                    .label("Kerf")
                    .id_salt("kerf")
                    .show(ui)
                    .events;
                let _ = Checkbox::new(Bind::bound(&mut kerf_preview))
                    .label("Preview kerf compensation")
                    .id_salt("inspector-kerf-preview")
                    .show(ui);
            });
        self.kerf_preview = kerf_preview;
        for event in kerf_events.iter() {
            match event {
                EditEvent::Begin { .. } => {
                    self.kerf_draft = Some(kerf_width);
                    self.kerf_draft_source = Some(KerfDraftSource::Inspector);
                }
                EditEvent::Update { value, .. } => {
                    self.kerf_draft = Some(*value);
                    self.kerf_draft_source = Some(KerfDraftSource::Inspector);
                }
                EditEvent::Commit { before, after, .. } => {
                    self.kerf_draft = None;
                    self.kerf_draft_source = None;
                    // The old Commit's `changed`: the value differs from the one the drag began with.
                    let changed = !matches!(before, craft_behavior::Mixed::Same(b) if b == after);
                    if changed {
                        self.run_command(Command::KerfSet { width_mm: *after });
                    }
                }
                EditEvent::Set { after, .. } => {
                    self.kerf_draft = None;
                    self.kerf_draft_source = None;
                    self.run_command(Command::KerfSet { width_mm: *after })
                }
                EditEvent::Cancel { .. } => {
                    self.kerf_draft = None;
                    self.kerf_draft_source = None;
                }
                _ => {}
            }
        }
    }

    fn start_hardware(
        &mut self,
        command: stencilcraft_engine::HardwareCommand,
        wake: craft_host::Wake,
    ) {
        let doc = self.engine.doc.clone();
        self.start_hardware_on(doc, command, wake);
    }

    /// Run cut jobs one after another in the background (a by-colour send has one per row).
    pub fn start_hardware_jobs(
        &mut self,
        jobs: Vec<(
            stencilcraft_doc::Document,
            stencilcraft_engine::HardwareCommand,
        )>,
        wake: craft_host::Wake,
    ) {
        if self.send.busy || jobs.is_empty() {
            return;
        }
        if jobs
            .iter()
            .any(|(_, command)| !machine_catalog::command_supported(command))
        {
            self.send.summary = Some(vec![i18n::t(
                "The selected machine has no direct connection for this job.",
            )]);
            return;
        }
        self.send.busy = true;
        let result = self.send.hardware_result.clone();
        let cancel = std::sync::Arc::clone(&self.send.cancel);
        cancel.store(false, std::sync::atomic::Ordering::SeqCst);
        let spawned = std::thread::Builder::new()
            .name("cutter-jobs".into())
            .spawn(move || {
                let outcome = run_cut_rows(
                    &cancel,
                    jobs.into_iter().map(|(doc, command)| {
                        stencilcraft_engine::hardware::run_cancellable(&doc, &command, &cancel)
                            .map_err(|e| e.to_string())
                    }),
                );
                if let Ok(mut slot) = result.lock() {
                    *slot = Some(outcome);
                }
                wake.wake();
            });
        if let Err(error) = spawned {
            self.send.busy = false;
            self.send.summary = Some(vec![error.to_string()]);
        }
    }

    /// Run a hardware command on `doc` in the background (the test cut sends its own design).
    fn start_hardware_on(
        &mut self,
        doc: stencilcraft_doc::Document,
        command: stencilcraft_engine::HardwareCommand,
        wake: craft_host::Wake,
    ) {
        self.start_hardware_jobs(vec![(doc, command)], wake);
    }

    /// The Send tab's cut (or validation, when `send` is false) with its current settings.
    pub fn cut_command(&self, send: bool) -> stencilcraft_engine::HardwareCommand {
        stencilcraft_engine::HardwareCommand::Cut {
            model: self.send.model.into(),
            location: self.send.device.clone(),
            mat: self.mat,
            force: u32::from(self.send.pressure_override),
            speed: u32::from(self.send.speed_override),
            depth: self.send.set_blade_depth.then_some(self.send.blade_depth),
            tool: self.send.tool,
            draw: self.send.draw,
            holder: self.send.holder,
            passes: self.send.passes,
            mirror: self.send.mirror,
            bluetooth: (self.send.connection_mode != MakeConnection::Usb).then(|| {
                stencilcraft_engine::hardware::BluetoothTarget {
                    address: if self.send.connection_mode == MakeConnection::BluetoothLe
                        || !self.send.manual_classic
                    {
                        self.send.device.clone()
                    } else {
                        self.send.bluetooth_address.trim().to_owned()
                    },
                    channel: self.send.bluetooth_channel,
                    ble: self.send.connection_mode == MakeConnection::BluetoothLe,
                }
            }),
            send,
            order: Some(self.send.order.clone()),
            interior_first: self.send.interior_first,
            overcut_mm: self.send.overcut_mm,
            weld: self.send.weld,
            track_enhancing: self.send.track_enhancing,
            packet_bytes: self.prefs.packet_bytes,
            clip_inset_mm: Some(if self.prefs.cut_to_page_edge {
                0.0
            } else {
                stencilcraft_ui_egui::CUT_BORDER_INSET_MM
            }),
        }
    }

    pub fn send_tab(&mut self, ui: &mut egui::Ui) {
        self.run_machine_action(ui.ctx());
        self.remember_machine_prefs();
        let result = self
            .send
            .hardware_result
            .lock()
            .ok()
            .and_then(|mut slot| slot.take());
        let has_new_result = result.is_some();
        if let Some(result) = result {
            self.send.busy = false;
            match result {
                Ok(stencilcraft_engine::Effect::Hardware(value)) => {
                    if let Some(devices) = value
                        .as_array()
                        .or_else(|| value.get("bluetooth_devices").and_then(|d| d.as_array()))
                    {
                        self.send.devices = devices
                            .iter()
                            .filter_map(|d| {
                                Some((
                                    d["location"].as_str()?.to_owned(),
                                    d["model"].as_str()?.to_owned(),
                                    d["name"].as_str()?.to_owned(),
                                ))
                            })
                            .collect();
                        self.send.device.clear();
                        let unsupported: Vec<_> = devices.iter().filter(|d| d["model"].is_null()).map(|d| format!("{}: direct cutting unsupported; export SVG for the manufacturer software.", d["product"].as_str().unwrap_or("Unknown USB cutter"))).collect();
                        self.send.summary = Some(vec![format!(
                            "{} recognized cutters. Select your cutter below.",
                            self.send.devices.len()
                        )]);
                        if let Some(summary) = &mut self.send.summary {
                            summary.extend(unsupported);
                        }
                    } else if let Some(status) = value["status"].as_str() {
                        let firmware = self.note_firmware(&value);
                        let mut lines = vec![format!("Cutter status: {status}.")];
                        lines.extend(firmware.map(|f| format!("Machine firmware: {f}")));
                        self.send.summary = Some(lines);
                    } else {
                        let bytes = value["bytes"].as_u64().unwrap_or_default();
                        let firmware = self.note_firmware(&value);
                        self.send.summary = Some(if value["sent"].as_bool() == Some(true) {
                            let mut lines = vec![
                                format!("Sent {bytes} bytes to the cutter."),
                                i18n::t(match value["finished"].as_bool() {
                                    Some(true) => "The cutter reports that it has finished.",
                                    Some(false) => {
                                        "The cutter did not confirm that it had finished; check the cutter."
                                    }
                                    None => {
                                        "Sending finished; physical cutting may still be in progress."
                                    }
                                }),
                            ];
                            if let Some(reason) = value["completion_error"].as_str() {
                                lines.push(i18n::t(reason));
                            }
                            if let Some(n) = value["unsent_rows"].as_u64().filter(|&n| n > 0) {
                                if value["finished"].as_bool() != Some(false) {
                                    lines.push(i18n::t("Remaining cutter jobs cancelled."));
                                }
                                lines.push(i18n::fill(
                                    "Later rows not sent: {count}",
                                    &[("count", &n.to_string())],
                                ));
                            }
                            lines.extend(firmware.map(|f| format!("Machine firmware: {f}")));
                            lines
                        } else {
                            vec![
                                format!(
                                    "Validation passed: {bytes} bytes prepared. Nothing has been sent."
                                ),
                                "When ready, use the Send cut button.".into(),
                            ]
                        });
                    }
                }
                Err(error) => self.send.summary = Some(vec![error]),
                _ => {}
            }
        }
        if self.send.busy {
            let _ =
                Text::new("Communicating with cutter… Use the machine's controls to stop motion.")
                    .show(ui);
            return;
        }
        if let Some(summary) = &self.send.summary {
            const RESULT_HEIGHT: f32 = 160.0;
            craft_ui::contract::Lazy::new("cutter-summary", RESULT_HEIGHT)
                .reveal(has_new_result)
                .show(ui, |ui| {
                    Stack::new()
                        .pad(craft_ui::contract::Pad::Control)
                        .fill_width()
                        .show(ui, |ui, _| {
                            let _ = Text::new("Cutter result")
                                .role(TypeRole::BodyStrong)
                                .show(ui);
                            Stack::new()
                                .id_salt("cutter-result")
                                .room_height(RESULT_HEIGHT)
                                .fill_width()
                                .scroll(craft_ui::contract::Scroll::vertical())
                                .show(ui, |ui, _| {
                                    for line in summary {
                                        let _ =
                                            Text::new(line.clone()).role(TypeRole::Mono).show(ui);
                                    }
                                });
                        });
                });
        }
        let mut model = self.send.model;
        let models = machine_catalog::entries();
        let _ = Select::new("Model", Bind::bound(&mut model), &models)
            .id_salt("send-model")
            .show(ui);
        if self.send.model != model {
            self.select_machine(model);
            self.remember_machine_prefs();
        }
        let profile = machine_catalog::caps(model);
        if !profile.is_some_and(machine_catalog::direct) {
            self.offline_make_ui(ui, profile);
            if let Some(profile) = profile.filter(|c| send_network::network_capable(c)) {
                self.network_send_ui(ui, profile);
            }
            return;
        }
        #[cfg(all(
            feature = "bluetooth",
            any(target_os = "linux", target_os = "macos", target_os = "windows")
        ))]
        if let Some(profile) = profile {
            let previous = self.send.connection_mode;
            let connections: Vec<_> = profile
                .make_connections
                .iter()
                .copied()
                .filter(|mode| machine_catalog::connection_supported(profile, *mode))
                .map(|mode| {
                    Entry::new(
                        mode,
                        match mode {
                            MakeConnection::Usb => "USB",
                            MakeConnection::BluetoothLe => "Bluetooth LE",
                            MakeConnection::BluetoothClassic => "Bluetooth Classic",
                        },
                    )
                })
                .collect();
            if !machine_catalog::connection_supported(profile, self.send.connection_mode)
                && let Some(mode) = connections.first().and_then(|entry| entry.value())
            {
                self.send.connection_mode = *mode;
            }
            let _ = Select::new(
                "Connection",
                Bind::bound(&mut self.send.connection_mode),
                &connections,
            )
            .id_salt("cutter-connection")
            .show(ui);
            if previous != self.send.connection_mode {
                self.send.manual_classic = false;
                self.send.bluetooth_address.clear();
                self.send.device.clear();
                self.send.devices.clear();
                self.send.summary = None;
            }
        }
        let classic = self.send.connection_mode == MakeConnection::BluetoothClassic;
        if classic {
            let _ = Text::new(i18n::t(
                "Pair the cutter in system settings, then find it by name.",
            ))
            .show(ui);
            let _ = Checkbox::new(Bind::bound(&mut self.send.manual_classic))
                .label(i18n::t("Enter address manually"))
                .show(ui);
        }
        if classic && self.send.manual_classic {
            Row::new().show(ui, |ui, _| {
                let _ = Text::new("Bluetooth address")
                    .role(TypeRole::Label)
                    .show(ui);
                let _ = TextField::new(
                    "Bluetooth address",
                    Bind::bound(&mut self.send.bluetooth_address),
                )
                .id_salt("send-bt-address")
                .show(ui);
            });
        } else {
            let command = self.discovery_command();
            let label = match self.send.connection_mode {
                MakeConnection::BluetoothClassic => "Find paired Classic cutters",
                MakeConnection::BluetoothLe if cfg!(target_os = "linux") => {
                    "Find paired Bluetooth cutters"
                }
                MakeConnection::BluetoothLe => "Find Bluetooth cutters",
                MakeConnection::Usb => "Find USB cutters",
            };
            if Button::new(i18n::t(label))
                .id_salt("send-find")
                .show(ui)
                .clicked()
            {
                self.start_hardware(command, crate::framework::root_wake(ui.ctx()));
            }
            let devices: Vec<Entry<String>> = self
                .send
                .devices
                .iter()
                .map(|(location, _, name)| {
                    Entry::new(location.clone(), format!("{name} ({location})"))
                })
                .collect();
            let _ = Select::new(
                if classic {
                    "Paired cutter"
                } else {
                    "Connected cutter"
                },
                Bind::bound(&mut self.send.device),
                &devices,
            )
            .id_salt("cutter-device")
            .show(ui);
            if self.send.connection_mode == MakeConnection::Usb && self.send.devices.len() > 1 {
                let count = self.send.devices.len();
                let _ = Checkbox::new(Bind::bound(&mut self.send.all_cutters))
                    .label(format!("Send to all {count} cutters"))
                    .show(ui);
            }
            if self.send.connection_mode == MakeConnection::Usb
                && !self.send.device.is_empty()
                && Button::new("Check status")
                    .id_salt("send-status")
                    .show(ui)
                    .clicked()
            {
                let command = stencilcraft_engine::HardwareCommand::Status {
                    location: self.send.device.clone(),
                };
                self.start_hardware(command, crate::framework::root_wake(ui.ctx()));
            }
            if let Some((_, model, _)) = self.send.devices.iter().find(|d| d.0 == self.send.device)
                && let Some(model) = machine_catalog::caps(model)
                && self.send.model != model.id
            {
                // This endpoint supplied the model. Keep it selected across the profile change.
                let device = std::mem::take(&mut self.send.device);
                self.select_machine(&model.id);
                self.send.device = device;
                self.remember_machine_prefs();
            }
        }

        if classic {
            Row::new().show(ui, |ui, _| {
                let _ = Text::new("RFCOMM channel").role(TypeRole::Label).show(ui);
                panels::number_u8(
                    ui,
                    "send-bt-channel",
                    "RFCOMM channel",
                    &mut self.send.bluetooth_channel,
                    1..=30,
                );
            });
        }
        self.send_assign_ui(ui);
        Divider::horizontal().show(ui);
        if let Some(firmware) = &self.send.firmware {
            let _ = Text::new(format!("Firmware: {firmware}")).show(ui);
        }
        let caps = machine_catalog::caps(self.send.model);
        if !mat_supported(caps, self.mat) {
            self.set_mat(stencilcraft_machine::Mat::None);
            self.send.summary = Some(vec![
                "The previous mat is unavailable for this model. Select your loaded mat.".into(),
            ]);
        }
        if machine_catalog::has_mats(self.send.model) {
            let mats = machine_catalog::mat_entries(self.send.model);
            let edit = Select::new("Loaded mat", Bind::given(self.mat), &mats)
                .id_salt("send-mat")
                .show(ui);
            if let Some(&mat) = edit.events.committed() {
                self.set_mat(mat);
            }
        }
        if self.mat == stencilcraft_machine::Mat::None {
            if caps.is_some_and(|c| {
                c.roll_feed && c.stock_surface == stencilcraft_machine::StockSurface::RollerCarrier
            }) {
                let _ = Text::new(
                    "Matless: backed materials only. Pop-out cardstock is not supported yet.",
                )
                .show(ui);
                let _ = Text::new("Align the sheet with the left guide, adjust and lock the right roller so both grip the material, then load it. The page edge is shown on the canvas; roller margins are not yet shown.").show(ui);
            }
            self.stock_size_ui(ui);
        }
        let _ = Text::new("Material").show(ui);
        let media: Vec<Entry<usize>> = (0..stencilcraft_machine::MEDIA_PRESETS.len())
            .map(|i| Entry::new(i, media_label(i)))
            .collect();
        let media_edit = Select::new("Material", Bind::bound(&mut self.send.media_index), &media)
            .id_salt("send-material")
            .show(ui);
        if let Some(&index) = media_edit.events.committed()
            && let Some(media) = stencilcraft_machine::MEDIA_PRESETS.get(index)
        {
            self.send.pressure_override = media.pressure.unwrap_or(10);
            self.send.speed_override = media.speed.unwrap_or(5);
        }
        for (label, id, range, value, before) in [
            (
                "Pressure",
                "send-pressure",
                caps.and_then(|c| c.force.as_ref()),
                &mut self.send.pressure_override,
                &mut self.pressure_before,
            ),
            (
                "Speed",
                "send-speed",
                caps.and_then(|c| c.speed.as_ref()),
                &mut self.send.speed_override,
                &mut self.speed_before,
            ),
        ] {
            let Some(range) = range else { continue };
            let Ok(min) = u8::try_from(range.min) else {
                continue;
            };
            let max = u8::try_from(range.max).unwrap_or(u8::MAX);
            *value = (*value).clamp(min, max);
            let _ = Text::new(format!("{}  {}", i18n::t(label), *value)).show(ui);
            let mut editing = f64::from(*value);
            let edit = Slider::new(Bind::given(editing), f64::from(min)..=f64::from(max))
                .label(i18n::t(label))
                .id_salt(id)
                .step(1.0)
                .show(ui);
            if apply_edit(&mut editing, before, &edit.events) {
                *value = editing as u8;
            }
        }
        let _ = Text::new("Action").show(ui);
        let actions = [Entry::new(false, "Cut"), Entry::new(true, "Draw with pen")];
        let _ = Select::new("Action", Bind::bound(&mut self.send.draw), &actions)
            .id_salt("send-action")
            .show(ui);
        if self.send.draw
            && self
                .send
                .tool
                .is_some_and(|t| t != stencilcraft_machine::ToolKind::Pen)
        {
            self.send.tool = None;
        }
        if !self.send.draw && self.send.tool == Some(stencilcraft_machine::ToolKind::Pen) {
            self.send.tool = None;
        }
        if self
            .send
            .tool
            .is_some_and(|t| caps.is_none_or(|c| !c.tools.contains(&t)))
        {
            self.send.tool = None;
        }
        let mut tools = vec![Entry::new(None, "Loaded tool (unspecified)")];
        if let Some(caps) = caps {
            for (tool, label) in [
                (stencilcraft_machine::ToolKind::AutoBlade, "AutoBlade"),
                (
                    stencilcraft_machine::ToolKind::RatchetBlade,
                    "Ratchet blade",
                ),
                (
                    stencilcraft_machine::ToolKind::DeepCutBlade,
                    "Deep-cut blade",
                ),
                (stencilcraft_machine::ToolKind::Pen, "Pen"),
            ] {
                if caps.tools.contains(&tool)
                    && ((tool == stencilcraft_machine::ToolKind::Pen) == self.send.draw)
                {
                    tools.push(Entry::new(Some(tool), label));
                }
            }
        }
        let _ = Select::new("Tool", Bind::bound(&mut self.send.tool), &tools)
            .id_salt("send-tool")
            .show(ui);
        Row::new().show(ui, |ui, _| {
            let _ = Text::new("Tool holder").role(TypeRole::Label).show(ui);
            let max = caps.and_then(|c| c.tool_holders).unwrap_or(1).max(1);
            self.send.holder = self.send.holder.clamp(1, max);
            panels::number_u8(
                ui,
                "send-holder",
                "Tool holder",
                &mut self.send.holder,
                1..=max,
            );
            let _ = Text::new("Passes").role(TypeRole::Label).show(ui);
            let max_passes = if caps.is_some_and(|c| c.multi_pass) {
                10
            } else {
                1
            };
            self.send.passes = self.send.passes.clamp(1, max_passes);
            panels::number_u8(
                ui,
                "send-passes",
                "Passes",
                &mut self.send.passes,
                1..=max_passes,
            );
        });
        let _ = Checkbox::new(Bind::bound(&mut self.send.mirror))
            .label("Mirror on material")
            .id_salt("send-mirror")
            .show(ui);
        let supports_depth =
            caps.is_some_and(|c| c.tools.contains(&stencilcraft_machine::ToolKind::AutoBlade));
        if !supports_depth
            || self.send.draw
            || self
                .send
                .tool
                .is_some_and(|t| t != stencilcraft_machine::ToolKind::AutoBlade)
            || self.send.holder != 1
        {
            self.send.set_blade_depth = false;
        }
        if supports_depth
            && !self.send.draw
            && self.send.holder == 1
            && self
                .send
                .tool
                .is_none_or(|t| t == stencilcraft_machine::ToolKind::AutoBlade)
        {
            let _ = Checkbox::new(Bind::bound(&mut self.send.set_blade_depth))
                .label("Set AutoBlade depth")
                .id_salt("send-blade-depth")
                .show(ui);
        }
        if self.send.set_blade_depth {
            Row::new().show(ui, |ui, _| {
                let _ = Text::new("AutoBlade depth").role(TypeRole::Label).show(ui);
                panels::number_u8(
                    ui,
                    "send-blade-depth-value",
                    "AutoBlade depth",
                    &mut self.send.blade_depth,
                    0..=10,
                );
            });
        }
        let _ = Checkbox::new(Bind::bound(&mut self.send.bbox_only))
            .label("Bounding box preview")
            .id_salt("send-bbox")
            .show(ui);
        self.send_mode_ui(ui);
        Divider::horizontal().show(ui);
        let selected_connection = self.cutter_chosen();
        if selected_connection && !self.send.bbox_only {
            let _ = Text::new(
                "Load the material and selected tool. The action applies to all visible paths.",
            )
            .show(ui);
            let (validate_label, send_label) = if self.send.connection_mode != MakeConnection::Usb {
                ("Validate Bluetooth cut", "Send cut via Bluetooth")
            } else {
                ("Validate USB cut", "Send cut to selected USB cutter")
            };
            for (label, send) in [(validate_label, false), (send_label, true)] {
                if Button::new(label)
                    .id_salt(("send-cut", send))
                    .show(ui)
                    .clicked()
                {
                    let jobs = self.send_jobs(send);
                    self.start_hardware_jobs(jobs, crate::framework::root_wake(ui.ctx()));
                }
            }
        }

        if Button::new("Encode dry run")
            .id_salt("send-dry-run")
            .show(ui)
            .clicked()
        {
            self.send.summary = Some(self.encode_send_summary());
            if let Some(summary) = &mut self.send.summary {
                summary.push("Legacy preview: action, tool, holder, passes and mirror are not reflected. Use Validate USB cut for the selected settings.".into());
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        if Button::new(i18n::t("Save plot data…"))
            .id_salt("send-save-plot-data")
            .show(ui)
            .clicked()
        {
            self.save_plot_data();
        }
        self.send_advanced_ui(ui);
        self.send_queue_ui(ui);
        self.custom_materials_ui(ui);
    }

    /// Encode the visible flattened design through the machine crate and
    /// build the summary lines shown in the Send tab (always a dry run).
    pub fn encode_send_summary(&self) -> Vec<String> {
        let mut out = Vec::new();
        let Some(caps) = machine_catalog::caps(self.send.model).filter(|c| c.encodable()) else {
            return vec![i18n::t("This profile uses file export in Make.")];
        };
        let paths = machine_paths(&self.engine.doc);
        if paths.is_empty() {
            out.push("no visible shapes to cut".to_string());
            return out;
        }
        let media = stencilcraft_machine::MEDIA_PRESETS
            .get(self.send.media_index)
            .copied()
            .unwrap_or(stencilcraft_machine::Media {
                id: 300,
                name: "Custom",
                pressure: None,
                speed: None,
                depth: None,
            });
        let mut settings = stencilcraft_machine::CutSettings::from_media(&media);
        settings.pressure = Some(self.send.pressure_override);
        settings.speed = Some(self.send.speed_override);
        settings.mat = self.mat;
        let program = stencilcraft_machine::encode_cut_for_caps(
            caps,
            &settings,
            &paths,
            &stencilcraft_machine::PlotOptions::default(),
            self.send.bbox_only,
        );
        out.push(format!(
            "{} commands, {} bytes for {}",
            program.commands.len(),
            program.to_stream().len(),
            caps.name,
        ));
        if let Some((sd, sr, ed, er)) = program.bbox_mm {
            out.push(format!(
                "cut area {:.0} x {:.0} mm, mat: {}",
                er - sr,
                ed - sd,
                mat_label(self.mat),
            ));
        }
        out.push("program:".to_string());
        for command in program.commands.iter().take(80) {
            out.push(command.to_ascii());
        }
        if program.commands.len() > 80 {
            out.push(format!("… {} more", program.commands.len() - 80));
        }
        out
    }

    pub fn canvas_body(&mut self, ui: &mut egui::Ui) {
        if self.home.shown {
            self.home_body(ui);
            return;
        }
        Stack::new()
            .fill_width()
            .surface(craft_ui::style::SurfaceKind::Chrome)
            .show(ui, |ui, _| self.tab_strip(ui));
        // Keep the workspace rulers, cutting mat, and vector canvas coordinates LTR in RTL UI.
        ui.scope(|ui| {
            ui.style_mut().right_to_left = false;
            self.canvas_workspace(ui);
        });
    }

    fn canvas_workspace(&mut self, ui: &mut egui::Ui) {
        use craft_behavior::geometry::quad::{BoxAllow, BoxPart, BoxRules, BoxState, ScaleRule};
        use craft_draw::ui::pen::PenEvent;
        use craft_ui::canvas::{
            Canvas, CanvasScrollbars, RulerText, Rulers, ToolHost, canvas_space, tool_pass,
        };
        use craft_ui::canvas_controls::Guides;
        use craft_ui::contract::ShowContainer as _;
        // Canvas picking modes (Trace Area, Erase Colour, PixScan corners) operate in Select mode;
        // switching to any other tool cancels picking so the cursor does not stay trapped.
        if self.active_tool != ActiveTool::Select {
            self.panels.trace.picking = false;
            self.trace_area_drag = None;
            self.erase_colour.picking = false;
            self.pixscan.picking = false;
        }
        let mut doc = self.engine.doc.clone();
        if let Some(width_mm) = self.kerf_draft {
            doc.kerf.width_mm = width_mm;
        }
        let mat = machine_catalog::compatible_mat(self.send.model, self.mat);
        let backdrop = (mat != stencilcraft_machine::Mat::None).then(|| mat_backdrop(mat));
        let full_rect = ui.available_rect_before_wrap();
        // The view lies inside the rulers' strips while they show (the canvas lays them out).
        let clip = if self.prefs.show_rulers {
            let (top, left, _) = Rulers::strips(ui, full_rect);
            egui::Rect::from_min_max(egui::pos2(left.max.x, top.max.y), full_rect.max)
        } else {
            full_rect
        };

        let mut view_command = self.pending_view_command.take();
        // A new board size (document setup, New, an agent's `document.set-board`) leaves
        // the old zoom and pan pointing at where the previous sheet was: re-frame it.
        if self.note_board_size(doc.board.width_mm, doc.board.height_mm) && self.view_initialized {
            view_command = Some(CanvasViewCommand::Fit);
        }
        let extent_width = backdrop
            .as_ref()
            .map_or(doc.board.width_mm, |b| b.width_mm.max(doc.board.width_mm));
        let extent_height = backdrop.as_ref().map_or(doc.board.height_mm, |b| {
            b.height_mm.max(doc.board.height_mm)
        });
        if !self.view_initialized {
            self.view
                .fit_extent(extent_width, extent_height, clip, 24.0);
            self.view_initialized = true;
        }
        if let Some(command) = view_command {
            let selection = self.picked_bounds();
            apply_canvas_view_command(
                &mut self.view,
                command,
                extent_width,
                extent_height,
                selection,
                clip,
            );
        }
        if let Some(zoom) = self.pending_zoom.take() {
            self.view.zoom_at(zoom / self.view.zoom, clip.center());
        }

        let view = self.view;
        let canvas_view = self.view.to_canvas_view(clip);
        let length_unit = stencilcraft_ui_egui::length_unit();
        let unit_kind = length_unit.kind();
        // The canvas publishes the units to its rulers, guides, node overlay and selection box.
        let mm_units = RulerText::new(
            craft_behavior::RulerUnits::new(
                length_unit.per_mm(),
                craft_behavior::Ticks::decimal(false),
            ),
            unit_kind,
        );
        let guides_before = stencilcraft_ui_egui::canvas_guides(&doc.guides, None);
        let guides_shown = stencilcraft_ui_egui::canvas_guides(&doc.guides, self.guide_preview);
        let scroll_document = stencilcraft_ui_egui::scroll_extent(extent_width, extent_height);
        let canvas_id = ui.scope_id().with("stencil-canvas");
        let mut origin = self.ruler_origin;
        let mut canvas = Canvas::new("Canvas")
            .id(canvas_id)
            .view(canvas_view)
            .rulers(mm_units, mm_units)
            .keys_to_body(self.text_session.is_some());
        if self.prefs.show_rulers {
            canvas = canvas.with_rulers(Some(Rulers::new("Rulers", Bind::bound(&mut origin))));
        }
        // The node overlay and the canvas share a single context menu for this pass.
        let point_tool = matches!(
            self.active_tool,
            ActiveTool::DirectSelect | ActiveTool::ConvertPoint
        );
        let shown = canvas.show_at(ui, full_rect, |ui, body| {
            // The measuring run has no tool pass: the app's canvas runs once, in the real run.
            let pass = tool_pass(&body.env)?;
            // The node overlay's points, handles and lines take their own presses: the app's
            // canvas widget below them is an egui widget, which the pin gives every press over
            // it, so it only hovers there (and for as long as a press that began there lasts).
            let pointer = craft_ui::runtime::pointer::frame(ui.ctx());
            let origin = framework::press_origin(ui, &pointer);
            let press_or_hover = origin
                .filter(|_| !pointer.buttons.is_empty())
                .or(pointer.pos);
            let over_node_part = point_tool && {
                let paths: Vec<EditPath> = self
                    .selected_shapes
                    .iter()
                    .filter_map(|&id| {
                        let shape = self.engine.doc.get_shape(id)?;
                        let subpaths = stencilcraft_ui_egui::bezpath_to_edit_subpaths(&shape.path);
                        Some(EditPath::new(id, subpaths))
                    })
                    .collect();
                press_or_hover
                    .and_then(|at| {
                        BezierOverlay::hit_test(
                            &paths,
                            &self.path_selection,
                            self.handles_shown,
                            &canvas_view,
                            at,
                            8.0,
                        )
                    })
                    .is_some()
            };
            // The same for the selection box's handles and rotate knob, and the guides.
            let over_box_part = self.active_tool == ActiveTool::Select
                && press_or_hover.is_some_and(|at| {
                    stencilcraft_ui_egui::selected_world_bounds(
                        &self.engine.doc,
                        &self.selected_shapes,
                    )
                    .is_some_and(|bounds| over_selection_box_part(&view, bounds, at))
                        || (self.selected_shapes.is_empty()
                            // With several images picked no box is drawn, so none has handles.
                            && self.selected_images.len() <= 1
                            && self
                                .selected_image
                                .and_then(|id| self.engine.doc.get_image(id))
                                .is_some_and(|image| over_box_parts(&view, image.corners(), at)))
                });
            let over_guide = self.prefs.show_guides
                && press_or_hover.is_some_and(|at| over_guide_line(&view, &doc.guides, at));
            let over_node_part = over_node_part || over_box_part || over_guide;
            let sense = if over_node_part {
                egui::Sense::hover()
            } else {
                egui::Sense::click_and_drag()
            };
            self.canvas_hover_only = over_node_part;
            let response = ui.allocate_rect(clip, sense);
            framework::host_canvas(ui.ctx(), response.id);
            let gesture =
                framework::CanvasInput::new(&response, pointer, origin, self.canvas_hover_only);
            let preview_updated = self.kerf_preview && self.update_kerf_preview_cache(&doc);
            if preview_updated
                && let Some(Err(error)) =
                    self.kerf_preview_cache.as_ref().map(|cache| &cache.preview)
            {
                self.status = format!("kerf preview: {error}");
            }
            let gcode_preview_open = self
                .workspace
                .layout()
                .contains(&WorkspacePanel::GcodePreview);
            if gcode_preview_open {
                let now = gesture.pointer.time;
                self.refresh_gcode_preview(now);
                // The repaint tick paces a real window; a test harness has no wall clock
                // and would spin its step budget while the worker thread finishes.
                #[cfg(not(test))]
                if self.gcode_preview_cache.is_pending() {
                    craft_ui::runtime::frame::request_repaint_after(ui.ctx(), 0.150);
                }
            }
            self.sync_image_textures(ui.ctx());
            let kerf_preview_doc = self
                .kerf_preview
                .then_some(self.kerf_preview_cache.as_ref())
                .flatten()
                .and_then(|cache| cache.preview.as_ref().ok());
            let paint_doc = kerf_preview_doc.unwrap_or(&doc);
            let view = self.view;
            let env = craft_ui::runtime::env::Env::of(ui);
            let painter = craft_ui::primitives::ContentPainterCx::new(
                ui.painter_at(clip),
                &env,
                craft_ui::style::Ink::OnPanel,
            );
            let (highlighted_shapes, highlight_dimmed) = match self.operation_highlight {
                Some(Highlight::Operation(op_id)) => doc
                    .operations
                    .iter()
                    .find(|op| op.id == op_id)
                    .map(|op| (op.members.clone(), op.locked))
                    .unwrap_or_default(),
                Some(Highlight::Member { op, shape }) => doc
                    .operations
                    .iter()
                    .find(|entry| entry.id == op && entry.members.contains(&shape))
                    .map(|entry| (vec![shape], entry.locked))
                    .unwrap_or_default(),
                None => (Vec::new(), false),
            };
            let selection = stencilcraft_ui_egui::SelectionState {
                selected_shapes: self.selected_shapes.clone(),
                highlighted_shapes,
                highlight_dimmed,
                operation_colours: self.linked_operation_colours(),
                overlay: self
                    .canvas_selection_start
                    .zip(gesture.pointer.pick_pos)
                    .map(|(start, end)| {
                        if self.active_tool == ActiveTool::LassoSelect {
                            let mut points = self.canvas_selection_points.clone();
                            if points.last().is_none_or(|last| *last != end) {
                                points.push(end);
                            }
                            stencilcraft_ui_egui::SelectionOverlay::Lasso(points)
                        } else {
                            stencilcraft_ui_egui::SelectionOverlay::Box(egui::Rect::from_two_pos(
                                start, end,
                            ))
                        }
                    }),
            };
            let textures: std::collections::HashMap<u64, egui::TextureId> = self
                .image_textures
                .iter()
                .map(|(id, (_, texture))| (*id, texture.id()))
                .collect();
            let physical_cut_border = machine_catalog::caps(self.send.model).is_some_and(|c| {
                c.stock_surface == stencilcraft_machine::StockSurface::RollerCarrier
            });
            stencilcraft_ui_egui::paint_document(
                &painter,
                clip,
                paint_doc,
                &view,
                stencilcraft_ui_egui::CanvasLayers {
                    backdrop: backdrop.as_ref().filter(|_| self.prefs.mat_preview),
                    image_textures: &textures,
                    kerf_source: kerf_preview_doc.is_some().then_some(&doc),
                },
                stencilcraft_ui_egui::CanvasOptions {
                    kerf_preview: self.kerf_preview,
                    show_grid: self.prefs.show_grid,
                    print_cut_marks: self.prefs.print_cut_marks,
                    mark_geometry: self.prefs.marks.geometry(),
                    four_marks: self.shown_marks().four_marks,
                    compact_art: self
                        .prefs
                        .print_cut_marks
                        .then(|| self.compact_art())
                        .flatten(),
                    page_colour: self
                        .prefs
                        .page_colour
                        .as_deref()
                        .and_then(stencilcraft_ui_egui::parse_hex_colour)
                        .map(|c| [c.r(), c.g(), c.b()]),
                    page_transparency: self.prefs.page_transparency,
                    grid_primary: self
                        .prefs
                        .grid_primary
                        .as_deref()
                        .and_then(stencilcraft_ui_egui::parse_hex_colour)
                        .map(|c| [c.r(), c.g(), c.b()]),
                    grid_secondary: self
                        .prefs
                        .grid_secondary
                        .as_deref()
                        .and_then(stencilcraft_ui_egui::parse_hex_colour)
                        .map(|c| [c.r(), c.g(), c.b()]),
                    show_selection_bounds: true,
                    theme: self.theme,
                    outline_view: self.prefs.outline_view,
                    cut_border: physical_cut_border && self.prefs.show_cut_border,
                    cut_to_page_edge: self.prefs.cut_to_page_edge,
                    print_border: self.prefs.show_print_border,
                    show_dimensions: self.prefs.show_dimensions,
                },
                &selection,
            );
            if gcode_preview_open {
                let dim = self.prefs.gcode_preview_dim.clamp(0.0, 1.0);
                if dim > 0.0 {
                    let bg = stencilcraft_ui_egui::Palette::for_theme(self.theme).canvas_bg;
                    let alpha = (dim * 255.0).round() as u8;
                    let scrim =
                        egui::Color32::from_rgba_unmultiplied(bg.r(), bg.g(), bg.b(), alpha);
                    painter.with_draw(|draw| {
                        draw.data_fill(
                            &craft_ui::primitives::PaintShape::Rect(clip, Default::default()),
                            scrim.into(),
                        )
                    });
                }
                let (overlay, rasters) = self.gcode_preview_overlay(&doc, ui.ctx());
                stencilcraft_ui_egui::paint_gcode_rasters(&painter, &view, rasters);
                stencilcraft_ui_egui::paint_gcode_preview(&painter, &view, overlay);
            }
            // The picked images: an outline for each, so a multi-image pick is visible on the
            // canvas. The lead image also carries the drag in progress and the transform box.
            let lead = self.selected_image;
            let picked: Vec<u64> = if self.selected_images.is_empty() {
                lead.into_iter().collect()
            } else {
                self.selected_images.clone()
            };
            for id in picked {
                let Some(image) = self.engine.doc.get_image(id) else {
                    continue;
                };
                let is_lead = Some(id) == lead;
                let shift = match self.image_drag {
                    Some((drag, from)) if is_lead && drag == image.id => gesture
                        .pointer
                        .pick_pos
                        .map(|now| self.view.screen_delta_to_world(now - from))
                        .unwrap_or_default(),
                    _ => stencilcraft_geom::Vec2::ZERO,
                };
                let corners = if is_lead {
                    self.image_box_preview.unwrap_or_else(|| image.corners())
                } else {
                    image.corners()
                }
                .map(|p| p + shift);
                let mut outline = stencilcraft_geom::BezPath::new();
                for (i, corner) in corners.into_iter().enumerate() {
                    if i == 0 {
                        outline.move_to(corner);
                    } else {
                        outline.line_to(corner);
                    }
                }
                outline.close_path();
                stencilcraft_ui_egui::paint_preview_paths(
                    &painter,
                    &view,
                    &[outline],
                    stencilcraft_ui_egui::Palette::for_theme(self.theme).selection,
                );
            }
            // The Offset panel's live preview, painted only while that panel is on screen.
            if std::mem::take(&mut self.panels.offset_preview_shown)
                && let Some(Ok(paths)) = self.panels.offset_preview.as_ref().map(|p| &p.result)
            {
                let color = stencilcraft_ui_egui::Palette::for_theme(self.theme).kerf_line;
                stencilcraft_ui_egui::paint_preview_paths(&painter, &view, paths, color);
            }

            // Scroll bars over the mat/board extent (plus a margin): drag one to bring the mat
            // back after scrolling or zooming it out of view.
            let bars =
                CanvasScrollbars::new("Scroll bars", Bind::given(canvas_view), scroll_document)
                    .show_at(ui, clip);
            if let Some(scrolled) = bars.view.value() {
                self.view.from_canvas_view(scrolled);
                craft_ui::runtime::frame::request_repaint(ui.ctx());
            }
            let mut guides_claimed = bars.over;

            if self.prefs.show_guides {
                let guides = Guides::new("Guides", canvas_id, Bind::given(guides_shown.clone()))
                    .interactive(true)
                    .show_at(ui, body.rect);
                self.apply_guide_edit(&guides_before, &guides.edit.events);
                // A press on a guide never reaches the canvas below it.
                guides_claimed |= guides.edit.response.hovered()
                    || guides.edit.response.dragged()
                    || !guides.edit.events.is_empty();
            }

            let mut overlay_claimed = guides_claimed;
            overlay_claimed |= self.trace_canvas(ui, &gesture, &painter);
            overlay_claimed |= self.text_canvas(ui, &gesture, &painter);
            overlay_claimed |= self.distort_canvas(&gesture, &painter);
            overlay_claimed |= self.pixscan_canvas(ui, &gesture, &painter);
            overlay_claimed |= self.erase_colour_canvas(ui, &gesture, &painter);
            self.paint_effect_preview(&painter);

            // Interactive BezierOverlay for node editing
            if point_tool {
                let b_tool = if self.active_tool == ActiveTool::ConvertPoint {
                    BezierTool::Convert
                } else {
                    BezierTool::Direct
                };
                let edit_paths: Vec<EditPath> = self
                    .selected_shapes
                    .iter()
                    .filter_map(|&id| {
                        let shape = self.engine.doc.get_shape(id)?;
                        let subpaths = stencilcraft_ui_egui::bezpath_to_edit_subpaths(&shape.path);
                        Some(EditPath::new(id, subpaths))
                    })
                    .collect();

                // Within 8 px an open end is "on" another (as for shape hit tests).
                let join_reach = 8.0 / f64::from(view.zoom.max(f32::EPSILON));
                // Dragged points snap like everything else (grid, guides, other shapes); Ctrl (Cmd)
                // suspends it.
                let snap_off = self.snap_suspended || gesture.pointer.mods.cmd;
                let b_resp = BezierOverlay::new(
                    "Paths",
                    Bind::given(edit_paths.clone()),
                    &self.path_selection,
                )
                .tool(b_tool)
                .handles(self.handles_shown)
                .show_at(ui, body.rect);

                // The overlay's parts take their presses before the canvas below them. The
                // app's canvas widget sees the same press, and egui may start its drag a pass
                // before the overlay reports one: a press that began on a point, handle or line
                // is the overlay's for as long as it lasts (it used to start a marquee there and
                // clear the selection).
                let press_on_part = gesture
                    .origin
                    .and_then(|at| {
                        BezierOverlay::hit_test(
                            &edit_paths,
                            &self.path_selection,
                            self.handles_shown,
                            &canvas_view,
                            at,
                            8.0,
                        )
                    })
                    .is_some();
                overlay_claimed |=
                    b_resp.hover.is_some() || !b_resp.edit.events.is_empty() || press_on_part;
                if let Some(sel) = b_resp.select.clone() {
                    if let Some(pid) = sel.path {
                        self.selected_shape = Some(pid);
                        self.selected_shapes = vec![pid];
                    }
                    self.path_selection = sel;
                }
                // The drag's updates preview the path; it reshapes once, on Commit (or a key's
                // Set): one undo step. (`landed` carries an Update's value too.)
                let landed = b_resp.edit.events.committed().is_some();
                let cancelled = b_resp.edit.events.cancel_reason().is_some();
                if cancelled {
                    self.bezier_gesture_base = None;
                    self.bezier_live_path = None;
                } else if let Some(value) = b_resp.change.as_ref() {
                    match landed {
                        false if b_resp.edit.events.is_empty() => {}
                        false => {
                            let pid = value.path();
                            if self.bezier_gesture_base.is_none()
                                && let Some(orig) = self.engine.doc.get_shape(pid)
                            {
                                let base =
                                    stencilcraft_ui_egui::bezpath_to_edit_subpaths(&orig.path);
                                self.bezier_gesture_base = Some((pid, base));
                            }
                            if let Some((base_id, ref base)) = self.bezier_gesture_base
                                && base_id == pid
                            {
                                let mut edited = stencilcraft_ui_egui::apply_path_edit(base, value);
                                snap_moved_anchor(
                                    &mut edited,
                                    value,
                                    &self.engine.doc,
                                    &self.selected_shapes,
                                    join_reach,
                                    snap_off,
                                    self.prefs.snap_within_media,
                                );
                                self.bezier_live_path = Some((
                                    pid,
                                    stencilcraft_ui_egui::edit_subpaths_to_bezpath(&edited),
                                ));
                            }
                        }
                        true => {
                            let pid = value.path();
                            let base = self
                                .bezier_gesture_base
                                .take()
                                .filter(|(id, _)| *id == pid)
                                .or_else(|| {
                                    self.engine.doc.get_shape(pid).map(|s| {
                                        (
                                            pid,
                                            stencilcraft_ui_egui::bezpath_to_edit_subpaths(&s.path),
                                        )
                                    })
                                });
                            self.bezier_live_path = None;
                            if let Some(base) = base {
                                let mut edited =
                                    stencilcraft_ui_egui::apply_path_edit(&base.1, value);
                                snap_moved_anchor(
                                    &mut edited,
                                    value,
                                    &self.engine.doc,
                                    &self.selected_shapes,
                                    join_reach,
                                    snap_off,
                                    self.prefs.snap_within_media,
                                );
                                // An open end dropped on another open end rejoins the path.
                                if let PathEdit::MoveAnchors { anchors, .. } = value
                                    && let [moved] = anchors.as_slice()
                                    && let Some(at) = edited
                                        .get(moved.subpath)
                                        .and_then(|s| s.knots.get(moved.knot))
                                        .map(|k| k.anchor)
                                    && let Some(target) = stencilcraft_ui_egui::open_end_near(
                                        &edited, *moved, at, join_reach,
                                    )
                                    && stencilcraft_ui_egui::join_path_ends(
                                        &mut edited,
                                        *moved,
                                        target,
                                    )
                                {
                                    self.path_selection = PathSelection::default();
                                    self.status = "joined path ends".to_string();
                                }
                                let path = stencilcraft_ui_egui::edit_subpaths_to_bezpath(&edited);
                                if !path.elements().is_empty() {
                                    self.run_command(Command::ShapeSetPath { id: pid, path });
                                }
                            }
                        }
                    }
                }
                if let Some((pid, seg, t)) = b_resp.insert
                    && let Some(s) = self.engine.doc.get_shape(pid)
                {
                    let mut subs = stencilcraft_ui_egui::bezpath_to_edit_subpaths(&s.path);
                    if let Some(new_knot) =
                        stencilcraft_ui_egui::insert_path_knot(&mut subs, seg, t)
                    {
                        let path = stencilcraft_ui_egui::edit_subpaths_to_bezpath(&subs);
                        self.run_command(Command::ShapeSetPath { id: pid, path });
                        self.path_selection = PathSelection::new(Some(pid), vec![new_knot], None);
                    }
                }
                // Silhouette: in point editing a click on a line where no point is adds one there.
                if self.active_tool == ActiveTool::DirectSelect
                    && gesture.click.is_some()
                    && !gesture.pointer.mods.shift
                    && let Some(pointer) = gesture.at
                    && let Some(BezierHit::Segment {
                        path: pid,
                        segment,
                        t,
                        ..
                    }) = BezierOverlay::hit_test(
                        &edit_paths,
                        &self.path_selection,
                        self.handles_shown,
                        &canvas_view,
                        pointer,
                        6.0,
                    )
                    && let Some(shape) = self.engine.doc.get_shape(pid)
                {
                    let mut subs = stencilcraft_ui_egui::bezpath_to_edit_subpaths(&shape.path);
                    if let Some(new_knot) =
                        stencilcraft_ui_egui::insert_path_knot(&mut subs, segment, t)
                    {
                        let path = stencilcraft_ui_egui::edit_subpaths_to_bezpath(&subs);
                        self.run_command(Command::ShapeSetPath { id: pid, path });
                        self.path_selection = PathSelection::new(Some(pid), vec![new_knot], None);
                        self.status = "added a point".to_string();
                    }
                }
                // A right-click on a point or line selects it for the point menu below.
                if let Some((hit, _)) = &b_resp.context {
                    self.path_selection = match *hit {
                        BezierHit::Anchor { path, knot, .. }
                        | BezierHit::Handle { path, knot, .. } => {
                            PathSelection::new(Some(path), vec![knot], None)
                        }
                        BezierHit::Segment { path, segment, .. } => {
                            PathSelection::new(Some(path), Vec::new(), Some(segment))
                        }
                        _ => self.path_selection.clone(),
                    };
                }
                Menu::context("Point actions", &response)
                    .opened_by(&b_resp.edit.response, Trigger::Context)
                    .show(ui, |ui, _| self.point_context_menu(ui));
                if let Some(delete) = b_resp.delete {
                    self.remove_path_points(delete.path, &delete.anchors);
                }
            }

            // The Pen tool: the framework's pen draft, run on the canvas's tool host.
            if self.active_tool == ActiveTool::Pen {
                if std::mem::take(&mut self.pen_undo_requested) {
                    let _ = self.pen_tool.remove_last();
                }
                self.pen_tool
                    .draft(self.pen_draft.as_ref().map(PenDraft::Own));
                let pen_resp = ToolHost::new().run(ui, &pass, &mut self.pen_tool);
                overlay_claimed = overlay_claimed || pen_resp.gesture.is_some();
                for event in self.pen_tool.take_events() {
                    match event {
                        PenEvent::Edit(EditEvent::Update { value, .. }) => {
                            self.pen_draft = Some(value);
                        }
                        PenEvent::Edit(
                            EditEvent::Commit { after, .. } | EditEvent::Set { after, .. },
                        ) => {
                            self.pen_draft = Some(after);
                            self.commit_pen_draft();
                        }
                        PenEvent::Edit(EditEvent::Cancel { .. }) => {
                            self.pen_draft = None;
                        }
                        // The pen ended a draft without a commit: commit what the app holds, as before.
                        PenEvent::Finished(_) if self.pen_draft.is_some() => {
                            self.commit_pen_draft();
                        }
                        _ => {}
                    }
                }
            }

            // The selection box: corner handles scale in proportion and edge handles stretch (as in
            // Silhouette Studio), the knob above the box rotates (Shift snaps 15°). Presses
            // inside stay with the move-drag below, which snaps. One `shapes.affine` on release.
            if self.active_tool == ActiveTool::Select
                && !overlay_claimed
                && self.canvas_drag_shape.is_none()
                && self.canvas_selection_start.is_none()
                && let Some(bounds) = stencilcraft_ui_egui::selected_world_bounds(
                    &self.engine.doc,
                    &self.selected_shapes,
                )
                && bounds.width() > 0.0
                && bounds.height() > 0.0
            {
                let state = BoxState::from_rect(bounds);
                let rules = BoxRules::default()
                    .with_scale(if matches!(self.box_part, Some(BoxPart::Corner(_))) {
                        ScaleRule::Proportional
                    } else {
                        ScaleRule::Free
                    })
                    .with_allow(BoxAllow::new(true, false, false).with_warp(false));
                let r = craft_draw::ui::TransformBox::new(
                    "Selection box",
                    Bind::given(state),
                    bounds,
                    0.0,
                )
                .rules(rules)
                .rotate_zone(craft_draw::ui::RotateZone::Knob)
                .inside_moves(false)
                .reference_point(false)
                .show_at(ui, body.rect);
                overlay_claimed = overlay_claimed || r.hovered.is_some() || r.held.is_some();
                // Updates preview; the shapes change once, on Commit or Set (`landed` carries an
                // Update's value too, which would apply the box per drag update).
                if let Some(after) = r.edit.events.committed() {
                    self.box_preview = None;
                    let affine = box_affine(bounds, after).map(|a| self.snap_box_scale(bounds, a));
                    // The snap above draws its guides; once the edit lands none stay.
                    self.snap_lines.clear();
                    if let Some(affine) = affine
                        && affine != craft_behavior::kurbo::Affine::IDENTITY
                    {
                        self.run_command(Command::ShapesAffine {
                            ids: self.selected_shapes.clone(),
                            matrix: affine.as_coeffs(),
                        });
                    }
                } else if let Some(value) = r.edit.value() {
                    self.box_preview =
                        box_affine(bounds, value).map(|a| self.snap_box_scale(bounds, a));
                } else if !r.edit.events.is_empty() {
                    self.box_preview = None;
                }
                if self.box_preview.is_none() {
                    self.box_part = r.held.or(r.hovered).or(r.picked);
                }
                if let Some(affine) = self.box_preview {
                    let paths: Vec<_> = self
                        .selected_shapes
                        .iter()
                        .filter_map(|id| self.engine.doc.get_shape(*id))
                        .map(|shape| affine * shape.path.clone())
                        .collect();
                    stencilcraft_ui_egui::paint_preview_paths(
                        &painter,
                        &view,
                        &paths,
                        stencilcraft_ui_egui::Palette::for_theme(self.theme).kerf_line,
                    );
                }
            } else {
                self.box_preview = None;
            }
            // The same box for a picked image: corners scale in proportion, edges stretch and
            // the knob above turns it (a raster only packs when it can turn). Presses inside
            // stay with the image move-drag above; one `image.set-bounds` on release.
            if self.active_tool == ActiveTool::Select
                && !overlay_claimed
                && self.selected_shapes.is_empty()
                && self.canvas_drag_shape.is_none()
                && self.canvas_selection_start.is_none()
                && self.image_drag.is_none()
                // One image picked means one box. With several, the boxes would all drive the
                // same handles: the outlines above say what is picked, the box stays for one.
                && self.selected_images.len() <= 1
                && let Some(image) = self
                    .selected_image
                    .and_then(|id| self.engine.doc.get_image(id))
            {
                let id = image.id;
                let corners = image.corners();
                let bounds = image.bounds();
                let (w, h) = (image.width_mm, image.height_mm);
                if w > 0.0 && h > 0.0 {
                    let state = BoxState::new(corners, image.centre());
                    let rules = BoxRules::default()
                        .with_scale(if matches!(self.box_part, Some(BoxPart::Corner(_))) {
                            ScaleRule::Proportional
                        } else {
                            ScaleRule::Free
                        })
                        .with_allow(BoxAllow::new(true, false, false).with_warp(false));
                    let r = craft_draw::ui::TransformBox::new(
                        "Image box",
                        Bind::given(state),
                        bounds,
                        0.0,
                    )
                    .rules(rules)
                    .rotate_zone(craft_draw::ui::RotateZone::Knob)
                    .inside_moves(false)
                    .reference_point(false)
                    .show_at(ui, body.rect);
                    overlay_claimed = overlay_claimed || r.hovered.is_some() || r.held.is_some();
                    if let Some(after) = r.edit.events.committed() {
                        self.image_box_preview = None;
                        if let Some((x, y, width, height, rotation_deg)) =
                            image_from_quad(after.quad)
                        {
                            self.run_command(Command::ImageSetBounds {
                                id,
                                x,
                                y,
                                width,
                                height,
                                rotation_deg: Some(rotation_deg),
                            });
                        }
                    } else if let Some(value) = r.edit.value() {
                        self.image_box_preview = Some(value.quad);
                    } else if !r.edit.events.is_empty() {
                        self.image_box_preview = None;
                    }
                    if self.image_box_preview.is_none() {
                        // The part held through a drag first: `hovered` is where a press would land
                        // and is empty once the pointer leaves the handle, which would drop the
                        // corners' proportional rule a frame into the drag.
                        self.box_part = r.held.or(r.hovered).or(r.picked);
                    }
                    if let Some(corners) = self.image_box_preview
                        && let Some((_, texture)) = self.image_textures.get(&id)
                    {
                        stencilcraft_ui_egui::paint_texture_quad(
                            &painter,
                            &view,
                            corners,
                            texture.id(),
                        );
                    }
                } else {
                    self.image_box_preview = None;
                }
            } else {
                self.image_box_preview = None;
            }
            // The framework `Canvas` routes plain and Shift+Arrow keys (and Home/End when
            // `keys_to_body` is set) to canvas_space rather than leaving them in egui's raw input.
            // While typing on the canvas they move the text caret; otherwise arrows nudge/pan.
            if let Some(space) = canvas_space(&body.env) {
                if self.text_session.is_some()
                    && !self.send_mode
                    && !crate::framework::editing_text(ui.ctx())
                {
                    if let Some((nav, _mods)) = space.keys().page {
                        use craft_behavior::NavMove;
                        match nav {
                            NavMove::Start => self.move_text_caret_home(),
                            NavMove::End => self.move_text_caret_end(),
                            _ => {}
                        }
                        craft_ui::runtime::frame::request_repaint(ui.ctx());
                    }
                    if let Some((dir, mods)) = space.take_nudge(ui.ctx())
                        && !mods.cmd
                        && !mods.ctrl
                        && !mods.alt
                    {
                        if dir.x < 0.0 {
                            self.move_text_caret_left();
                        } else if dir.x > 0.0 {
                            self.move_text_caret_right();
                        } else if dir.y < 0.0 {
                            self.move_text_caret_up();
                        } else if dir.y > 0.0 {
                            self.move_text_caret_down();
                        }
                        craft_ui::runtime::frame::request_repaint(ui.ctx());
                    }
                } else if !self.editing_points()
                    && !self.send_mode
                    && !crate::framework::editing_text(ui.ctx())
                    && let Some((dir, mods)) = space.take_nudge(ui.ctx())
                    && !mods.cmd
                    && !mods.ctrl
                    && !mods.alt
                {
                    self.apply_arrow_step(f64::from(dir.x), f64::from(dir.y), mods.shift);
                    craft_ui::runtime::frame::request_repaint(ui.ctx());
                }
            }
            Some((response, gesture, overlay_claimed))
        });
        self.ruler_origin = origin;
        let Some(Some((response, gesture, overlay_claimed))) = shown.inner else {
            return;
        };
        let env = craft_ui::runtime::env::Env::of(ui);
        let painter = craft_ui::primitives::ContentPainterCx::new(
            ui.painter_at(clip),
            &env,
            craft_ui::style::Ink::OnPanel,
        );

        // Evaluate panning first so Space+drag, middle-drag and Hand pan take priority over
        // every drawing, cutting, erasing and selection tool.
        let pointer = &gesture.pointer;
        let space_down = craft_ui::runtime::keys::held(ui.ctx()).contains(&Key::Space);
        let primary_down = pointer.buttons.contains(craft_behavior::Buttons::PRIMARY);
        let middle_down = pointer.buttons.contains(craft_behavior::Buttons::MIDDLE);
        let pointer_delta = pointer.delta;
        let pan_requested = middle_down
            || (space_down && primary_down)
            || (self.active_tool == ActiveTool::Hand && primary_down);
        if pan_requested && gesture.hover.is_some() {
            self.canvas_panning = true;
            self.canvas_drag_shape = None;
        } else if !pan_requested {
            self.canvas_panning = false;
        }
        let tool_blocked = overlay_claimed || self.canvas_panning;

        // Polyline and Curve: click to place points (Silhouette Studio's tools). Switching to
        // another tool keeps what was placed, like the pen.
        if self
            .click_draft
            .as_ref()
            .is_some_and(|draft| self.active_tool.click_kind() != Some(draft.kind))
        {
            self.commit_click_draft();
        }
        if let Some(kind) = self.active_tool.click_kind() {
            let constrain = gesture.pointer.mods.shift;
            // A click within 8 px of a point is on it, as for shape hit tests.
            let snap = 8.0 / f64::from(view.zoom.max(f32::EPSILON));
            if !tool_blocked && let Some(pointer) = gesture.click {
                let at = self.view.screen_to_world(pointer.to_vec2());
                // The first click of a double-click placed the point; the second ends the line.
                let finish = gesture.double_click.is_some()
                    || self
                        .click_draft
                        .get_or_insert_with(|| click_draw::ClickDraft::new(kind))
                        .click(at, snap, constrain)
                        == click_draw::ClickResult::Closed;
                if finish {
                    self.commit_click_draft();
                }
            }
            if let Some(draft) = &self.click_draft {
                let cursor = gesture
                    .hover
                    .map(|pointer| self.view.screen_to_world(pointer.to_vec2()));
                stencilcraft_ui_egui::paint_preview_paths(
                    &painter,
                    &view,
                    &[draft.preview(cursor, constrain)],
                    stencilcraft_ui_egui::Palette::for_theme(self.theme).kerf_line,
                );
                craft_ui::runtime::frame::request_repaint(ui.ctx());
            }
        }

        // Arc: drag centre → start sets the radius, then the pointer sweeps the arc and a
        // click places it (Silhouette Studio's Arc tool).
        if self.active_tool != ActiveTool::Arc {
            self.arc_draft = None;
        } else {
            let snap = gesture.pointer.mods.shift;
            let preview_colour = stencilcraft_ui_egui::Palette::for_theme(self.theme).kerf_line;
            if let Some(mut draft) = self.arc_draft {
                if let Some(pointer) = gesture.hover {
                    draft.track(self.view.screen_to_world(pointer.to_vec2()), snap);
                    pointer_readout(
                        ui,
                        pointer,
                        &[
                            ("R", panels::len(draft.radius)),
                            ("∠", format!("{:.0}°", draft.sweep_degrees())),
                        ],
                    );
                }
                self.arc_draft = Some(draft);
                let end = draft.end();
                let mut guides = stencilcraft_geom::BezPath::new();
                guides.move_to(draft.start());
                guides.line_to(draft.centre);
                guides.line_to(end);
                let mut paths = vec![guides];
                paths.extend(draft.path());
                stencilcraft_ui_egui::paint_preview_paths(&painter, &view, &paths, preview_colour);
                craft_ui::runtime::frame::request_repaint(ui.ctx());
                if !tool_blocked && gesture.click.is_some() {
                    self.commit_arc_draft();
                }
            } else if !tool_blocked {
                if gesture.started
                    && let Some(press) = gesture.origin.or(gesture.at)
                {
                    let world_pt =
                        self.snap_world_point(self.view.screen_to_world(press.to_vec2()));
                    self.shape_drag_start = Some(world_pt);
                    self.shape_drag_current = Some(world_pt);
                }
                if gesture.dragging
                    && let (Some(start), Some(pointer)) = (self.shape_drag_start, gesture.at)
                {
                    let world_pt =
                        self.snap_world_point(self.view.screen_to_world(pointer.to_vec2()));
                    self.shape_drag_current = Some(world_pt);
                    let mut radius = stencilcraft_geom::BezPath::new();
                    radius.move_to(start);
                    radius.line_to(world_pt);
                    stencilcraft_ui_egui::paint_preview_paths(
                        &painter,
                        &view,
                        &[radius],
                        preview_colour,
                    );
                    pointer_readout(
                        ui,
                        pointer,
                        &[("R", panels::len((world_pt - start).hypot()))],
                    );
                }
                if gesture.stopped
                    && let (Some(centre), Some(start)) =
                        (self.shape_drag_start.take(), self.shape_drag_current.take())
                {
                    self.arc_draft = arc_draw::ArcDraft::new(centre, start);
                    craft_ui::runtime::frame::request_repaint(ui.ctx());
                }
            }
        }

        // Freehand / Smooth Freehand: the stroke follows the pointer until release.
        if matches!(
            self.active_tool,
            ActiveTool::Freehand | ActiveTool::SmoothFreehand
        ) {
            let px_mm = 1.0 / f64::from(view.zoom.max(f32::EPSILON));
            let close_radius = self.freehand_close_radius_mm(px_mm);
            let smooth = self.active_tool == ActiveTool::SmoothFreehand;
            if !tool_blocked && gesture.started {
                // Start at the press, not where the drag threshold was crossed.
                let mut stroke = freehand::Stroke::default();
                if let Some(press) = gesture.origin {
                    stroke.push(self.view.screen_to_world(press.to_vec2()), 0.0);
                }
                self.freehand_stroke = Some(stroke);
            }
            if !self.canvas_panning
                && let (Some(stroke), Some(pointer)) = (self.freehand_stroke.as_mut(), gesture.at)
                && gesture.dragging
            {
                stroke.push(self.view.screen_to_world(pointer.to_vec2()), px_mm);
            }
            if let Some(stroke) = &self.freehand_stroke {
                let live_world = (!self.canvas_panning)
                    .then_some(gesture.at)
                    .flatten()
                    .map(|p| self.view.screen_to_world(p.to_vec2()));
                let preview = stroke.preview(
                    live_world,
                    smooth,
                    freehand::SIMPLIFY_PX * px_mm,
                    close_radius,
                );
                let will_close = preview.close_state == freehand::CloseState::Ready;
                let palette = stencilcraft_ui_egui::Palette::for_theme(self.theme);
                stencilcraft_ui_egui::paint_preview_paths(
                    &painter,
                    &view,
                    &[preview.path],
                    palette.kerf_line,
                );
                if preview.close_state != freehand::CloseState::Inactive
                    && let Some(start) = stroke.points.first().copied()
                {
                    let start_screen = view.world_to_screen(start);
                    painter.with_draw(|draw| {
                        use craft_ui::primitives::{DataWidth, PaintShape};
                        use craft_ui::style::DataColor;
                        if will_close {
                            let ink = DataColor::from(palette.selection);
                            draw.stroke(
                                &PaintShape::Circle(start_screen, 7.0),
                                DataWidth::points(2.0),
                                ink,
                            );
                            draw.data_fill(&PaintShape::Circle(start_screen, 3.5), ink);
                        } else {
                            let ink = DataColor::from(palette.kerf_line);
                            draw.stroke(
                                &PaintShape::Circle(start_screen, 4.5),
                                DataWidth::points(1.5),
                                ink,
                            );
                        }
                    });
                }
            }
            if gesture.stopped
                && let Some(mut stroke) = self.freehand_stroke.take()
            {
                // End where the button came up, so a loop can meet its start (unless panning).
                if !self.canvas_panning
                    && let Some(pointer) = craft_ui::runtime::pointer::frame(ui.ctx()).pos
                {
                    stroke.push(self.view.screen_to_world(pointer.to_vec2()), 0.0);
                }
                self.commit_freehand(&stroke, smooth, px_mm);
                if self.prefs.select_after_freehand {
                    self.active_tool = ActiveTool::Select;
                }
                craft_ui::runtime::frame::request_repaint(ui.ctx());
            }
        } else if self.active_tool != ActiveTool::Eraser {
            self.freehand_stroke = None;
        }

        // Zoom: a click zooms in around the pointer, Alt+click zooms out.
        if self.active_tool == ActiveTool::Zoom
            && !tool_blocked
            && let Some(pointer) = gesture.click
        {
            let factor = if gesture.pointer.mods.alt {
                1.0 / 1.5
            } else {
                1.5
            };
            self.view.zoom_at(factor, pointer);
            if self.prefs.select_after_zoom {
                self.active_tool = ActiveTool::Select;
            }
        }

        // Measure: drag a line; its length and angle stay shown until the next one.
        if self.active_tool == ActiveTool::Measure && !tool_blocked {
            self.measure_canvas(&gesture, &painter);
        }

        // Knife: drag the cut line across the selection (Shift snaps to 45°).
        if self.active_tool == ActiveTool::Knife && !tool_blocked {
            let mods = DragMods::from(gesture.pointer.mods);
            if gesture.started
                && let Some(press) = gesture.origin
            {
                let world_pt = self.snap_world_point(self.view.screen_to_world(press.to_vec2()));
                self.shape_drag_start = Some(world_pt);
                self.shape_drag_current = Some(world_pt);
            }
            if gesture.dragging
                && let Some(pointer) = gesture.at
            {
                let world_pt = self.snap_world_point(self.view.screen_to_world(pointer.to_vec2()));
                self.shape_drag_current = Some(world_pt);
            }
            if let (Some(start), Some(current)) = (self.shape_drag_start, self.shape_drag_current) {
                let end = line_end(start, current, mods);
                let mut cut = stencilcraft_geom::BezPath::new();
                cut.move_to(start);
                cut.line_to(end);
                stencilcraft_ui_egui::paint_preview_paths(
                    &painter,
                    &view,
                    &[cut],
                    stencilcraft_ui_egui::Palette::for_theme(self.theme).kerf_line,
                );
                if let Some(pointer) = gesture.at {
                    pointer_readout(ui, pointer, &[("L", panels::len((end - start).hypot()))]);
                }
            }
            if gesture.stopped
                && let (Some(start), Some(current)) =
                    (self.shape_drag_start.take(), self.shape_drag_current.take())
            {
                self.knife_cut(start, line_end(start, current, mods));
                if self.prefs.select_after_knife {
                    self.active_tool = ActiveTool::Select;
                }
                craft_ui::runtime::frame::request_repaint(ui.ctx());
            }
        }

        // Eraser: the stroke follows the pointer; the brush is shown under it.
        if self.active_tool == ActiveTool::Eraser {
            let px_mm = 1.0 / f64::from(view.zoom.max(f32::EPSILON));
            if !tool_blocked && gesture.started {
                let mut stroke = freehand::Stroke::default();
                if let Some(press) = gesture.origin {
                    stroke.push(self.view.screen_to_world(press.to_vec2()), 0.0);
                }
                self.freehand_stroke = Some(stroke);
            }
            if !self.canvas_panning
                && let (Some(stroke), Some(pointer)) = (self.freehand_stroke.as_mut(), gesture.at)
                && gesture.dragging
            {
                stroke.push(self.view.screen_to_world(pointer.to_vec2()), px_mm);
            }
            let brush = if self.panels.eraser_round {
                stencilcraft_engine::cut_tools::BrushShape::Round
            } else {
                stencilcraft_engine::cut_tools::BrushShape::Square
            };
            let size = if self.panels.eraser_size_mm.is_finite() {
                self.panels.eraser_size_mm.clamp(0.01, 500.0)
            } else {
                5.0
            };
            let mut preview = Vec::new();
            if let Some(stroke) = &self.freehand_stroke {
                preview.push(stencilcraft_engine::cut_tools::brush_region(
                    &stroke.points,
                    size,
                    brush,
                ));
            } else if let Some(pointer) = gesture.hover {
                let at = self.view.screen_to_world(pointer.to_vec2());
                preview.push(stencilcraft_engine::cut_tools::brush_region(
                    &[at],
                    size,
                    brush,
                ));
                craft_ui::runtime::frame::request_repaint(ui.ctx());
            }
            stencilcraft_ui_egui::paint_preview_paths(
                &painter,
                &view,
                &preview,
                stencilcraft_ui_egui::Palette::for_theme(self.theme).kerf_line,
            );
            if gesture.stopped
                && let Some(mut stroke) = self.freehand_stroke.take()
            {
                if let Some(pointer) = craft_ui::runtime::pointer::frame(ui.ctx()).pos {
                    stroke.push(self.view.screen_to_world(pointer.to_vec2()), px_mm);
                }
                self.erase_stroke(&stroke.points);
                if self.prefs.select_after_eraser {
                    self.active_tool = ActiveTool::Select;
                }
                craft_ui::runtime::frame::request_repaint(ui.ctx());
            }
        }

        // Live shape creation via drag
        if self.active_tool.is_shape_creator() && !tool_blocked {
            // A click with a drawing tool picks what is under the pointer. The tool stays for
            // the next shape, but the one it just drew is not the only shape a person can have:
            // choosing the Select tool to reach the others made the next drag draw another
            // square instead of picking the one aimed at.
            if let Some(pointer) = gesture.click {
                let hit = stencilcraft_ui_egui::hit_test_shape(&doc, &view, pointer, 8.0);
                self.set_selection(hit);
                self.selected_image = if hit.is_none() {
                    stencilcraft_ui_egui::hit_test_image(&doc, &view, pointer)
                } else {
                    None
                };
                self.selected_images = self.selected_image.into_iter().collect();
            }
            if gesture.started
                && let Some(press) = gesture.origin.or(gesture.at)
            {
                let world_pt = self.snap_world_point(self.view.screen_to_world(press.to_vec2()));
                self.shape_drag_start = Some(world_pt);
                self.shape_drag_current = Some(world_pt);
            }
            let mods = DragMods::from(gesture.pointer.mods);
            if gesture.dragging
                && let Some(pointer) = gesture.at
            {
                let world_pt = self.snap_world_point(self.view.screen_to_world(pointer.to_vec2()));
                self.shape_drag_current = Some(world_pt);
                if let Some(start) = self.shape_drag_start {
                    if self.active_tool == ActiveTool::Line {
                        let run = line_end(start, world_pt, mods) - start;
                        // Screen y grows downward; report the angle the way it looks.
                        // `+ 0.0` turns -0 into 0 so a level line reads 0°, not -0°.
                        let angle = (-run.y).atan2(run.x).to_degrees() + 0.0;
                        pointer_readout(
                            ui,
                            pointer,
                            &[
                                ("L", panels::len(run.hypot())),
                                ("∠", format!("{angle:.0}°")),
                            ],
                        );
                    } else {
                        let drag = drag_box(start, world_pt, mods);
                        let (w, h) = (drag.width(), drag.height());
                        pointer_readout(
                            ui,
                            pointer,
                            &[("W", panels::len(w)), ("H", panels::len(h))],
                        );
                    }
                }
            }
            if let (Some(start), Some(end)) = (self.shape_drag_start, self.shape_drag_current)
                && let Some(command) = self.dragged_shape_command(start, end, mods)
            {
                let mut preview =
                    stencilcraft_engine::Engine::new(stencilcraft_doc::Document::default());
                if preview.run(command).is_ok() {
                    let paths: Vec<_> = preview
                        .doc
                        .layers
                        .iter()
                        .flat_map(|layer| {
                            layer
                                .members
                                .iter()
                                .filter_map(|id| preview.doc.get_shape(*id))
                                .map(|shape| shape.path.clone())
                        })
                        .collect();
                    stencilcraft_ui_egui::paint_preview_paths(
                        &painter,
                        &view,
                        &paths,
                        stencilcraft_ui_egui::Palette::for_theme(self.theme).kerf_line,
                    );
                }
            }
            if gesture.stopped
                && let (Some(start), Some(end)) =
                    (self.shape_drag_start.take(), self.shape_drag_current.take())
            {
                self.commit_dragged_shape(start, end, mods);
                craft_ui::runtime::frame::request_repaint(ui.ctx());
            }
        }

        if self.canvas_panning {
            if pointer_delta != egui::Vec2::ZERO {
                self.view.pan_mm -= pointer_delta / self.view.zoom;
            }
            craft_ui::runtime::cursor::request(
                ui.ctx(),
                craft_behavior::CursorIcon::Grabbing.into(),
                craft_behavior::CursorPriority::Drag,
            );
        } else if !overlay_claimed
            && !self.active_tool.is_shape_creator()
            && self.active_tool.click_kind().is_none()
            && !matches!(
                self.active_tool,
                ActiveTool::Arc
                    | ActiveTool::Freehand
                    | ActiveTool::SmoothFreehand
                    | ActiveTool::Knife
                    | ActiveTool::Eraser
                    | ActiveTool::Zoom
                    | ActiveTool::Measure
            )
        {
            if gesture.started
                && let Some(pointer) = gesture.at
            {
                let hit = stencilcraft_ui_egui::hit_test_shape(&doc, &view, pointer, 8.0);
                // Shift adds to (or takes from) the selection; the marquee and a press on a
                // placed image start from the images already picked too.
                self.canvas_selection_additive = gesture.pointer.mods.shift;
                let lasso = self.active_tool == ActiveTool::LassoSelect;
                let box_select = self.active_tool == ActiveTool::BoxSelect;
                self.canvas_selection_base = if self.canvas_selection_additive {
                    self.selected_shapes.clone()
                } else {
                    Vec::new()
                };
                self.canvas_image_base = if self.canvas_selection_additive {
                    self.selected_images.clone()
                } else {
                    Vec::new()
                };
                self.canvas_drag_shape = if lasso || box_select || self.canvas_selection_additive {
                    None
                } else {
                    hit.filter(|id| self.selected_shapes.contains(id))
                };
                if lasso {
                    self.canvas_selection_start = Some(pointer);
                    self.canvas_selection_points.clear();
                    self.canvas_selection_points.push(pointer);
                    if !self.canvas_selection_additive {
                        self.set_selection([]);
                    }
                } else if box_select {
                    self.canvas_selection_start = Some(pointer);
                    if !self.canvas_selection_additive {
                        self.set_selection([]);
                        self.selected_image = None;
                    }
                } else if let Some(id) = hit {
                    if self.canvas_selection_additive {
                        // Shift+press on a shape adds or takes away its whole group and leaves
                        // the picked images alone.
                        let mut ids = self.canvas_selection_base.clone();
                        let members = self.with_group(id);
                        if ids.contains(&id) {
                            ids.retain(|selected| !members.contains(selected));
                        } else {
                            ids.extend(members);
                        }
                        self.set_selection(ids);
                        self.selected_images = self.canvas_image_base.clone();
                        self.selected_image = self.selected_images.last().copied();
                    } else if !self.selected_shapes.contains(&id) {
                        self.set_selection([id]);
                        self.canvas_drag_shape = Some(id);
                    }
                } else if let Some(image) = stencilcraft_ui_egui::hit_test_image(
                    &doc,
                    &view,
                    gesture.origin.unwrap_or(pointer),
                ) {
                    if self.canvas_selection_additive {
                        let mut images = self.canvas_image_base.clone();
                        if images.contains(&image) {
                            images.retain(|picked| *picked != image);
                        } else {
                            images.push(image);
                        }
                        self.selected_images = images;
                        self.selected_image = self.selected_images.last().copied();
                    } else {
                        // A press on a placed image (and no shape) drags the image. The drag
                        // starts only once the pointer has moved, so test where the button went
                        // down. Pressing an image that is already picked keeps the whole pick
                        // (a marquee that took shapes and images is not thrown away by pressing
                        // one of its images), as pressing a picked shape does; the drag moves
                        // the pressed one. An image that was not picked becomes the pick alone.
                        if !self.selected_images.contains(&image) {
                            self.set_selection([]);
                            self.selected_images = vec![image];
                        }
                        self.selected_image = Some(image);
                        self.image_drag = Some((image, gesture.origin.unwrap_or(pointer)));
                    }
                } else {
                    self.canvas_selection_start = Some(pointer);
                    if !self.canvas_selection_additive {
                        self.set_selection([]);
                        self.selected_image = None;
                        self.selected_images.clear();
                    }
                }
                self.last_drag_delta = egui::Vec2::ZERO;
            } else if let Some(pointer) = gesture.click {
                let hit = stencilcraft_ui_egui::hit_test_shape(&doc, &view, pointer, 8.0);
                let additive = gesture.pointer.mods.shift;
                let image = hit
                    .is_none()
                    .then(|| stencilcraft_ui_egui::hit_test_image(&doc, &view, pointer))
                    .flatten();
                if additive {
                    // Shift adds or takes away what the press landed on: a shape's whole group,
                    // or a placed image. Shapes and images are picked in one selection, which
                    // is what Nesting and Delete act on.
                    if let Some(id) = hit {
                        // The images picked now stay picked; the press only changes shapes.
                        let mut kept = self.selected_images.clone();
                        if kept.is_empty() {
                            kept.extend(self.selected_image);
                        }
                        let mut ids = self.selected_shapes.clone();
                        let members = self.with_group(id);
                        if ids.contains(&id) {
                            ids.retain(|selected| !members.contains(selected));
                        } else {
                            ids.extend(members);
                        }
                        self.set_selection(ids);
                        self.selected_images = kept;
                        self.selected_image = if self.selected_shapes.is_empty() {
                            self.selected_images.last().copied()
                        } else {
                            None
                        };
                    } else if let Some(id) = image {
                        let mut images = self.selected_images.clone();
                        if images.contains(&id) {
                            images.retain(|picked| *picked != id);
                        } else {
                            images.push(id);
                        }
                        self.selected_images = images;
                        self.selected_image = self.selected_images.last().copied();
                    }
                } else {
                    self.set_selection(hit);
                    // No shape there: a placed image under the click is picked instead.
                    self.selected_images = image.into_iter().collect();
                    self.selected_image = self.selected_images.last().copied();
                }
            }
            // Silhouette's point editing: double-click a shape to edit its points, double-click
            // empty canvas to leave.
            // Over the selection box's or the overlay's parts the canvas widget only hovers, so a
            // double click there is read from the input (the parts take drags, not double clicks).
            if let Some(pointer) = gesture.double_click {
                let hit = stencilcraft_ui_egui::hit_test_shape(&doc, &view, pointer, 8.0);
                let text_hit = hit.filter(|id| {
                    self.engine
                        .doc
                        .get_shape(*id)
                        .is_some_and(|shape| shape.text.is_some())
                });
                match (self.active_tool, hit) {
                    // Double-clicking text edits it, as in Silhouette.
                    (ActiveTool::Select, Some(_)) if text_hit.is_some() => {
                        if let Some(id) = text_hit {
                            let p = self.view.screen_to_world(pointer.to_vec2());
                            self.begin_text_edit(id, None);
                            self.place_text_caret(p);
                        }
                    }
                    (ActiveTool::Select, Some(id)) => {
                        self.set_selection([id]);
                        self.path_selection = PathSelection::default();
                        self.active_tool = ActiveTool::DirectSelect;
                        self.status = "editing points: double-click empty canvas to finish".into();
                    }
                    (ActiveTool::DirectSelect, None) => {
                        self.path_selection = PathSelection::default();
                        self.active_tool = ActiveTool::Select;
                    }
                    _ => {}
                }
            }

            if gesture.started {
                self.drag_steps = 0;
                self.drag_origin = self.canvas_drag_shape.and_then(|_| {
                    stencilcraft_ui_egui::selected_world_bounds(
                        &self.engine.doc,
                        &self.selected_shapes,
                    )
                });
                self.snap_lines.clear();
            }
            if gesture.dragging && !self.canvas_panning {
                if let Some(id) = self.canvas_drag_shape {
                    let total = response.total_drag_delta().unwrap_or_default();
                    self.drag_selection_to(id, total);
                } else if self.canvas_selection_start.is_none() && self.image_drag.is_none() {
                    self.view.pan_mm -= response.drag_delta() / self.view.zoom;
                }
                // Live position callout while a selection is dragged.
                if self.canvas_drag_shape.is_some()
                    && let Some(b) = stencilcraft_ui_egui::selected_world_bounds(
                        &self.engine.doc,
                        &self.selected_shapes,
                    )
                    && let Some(pointer) = gesture.at
                {
                    pointer_readout(
                        ui,
                        pointer,
                        &[
                            ("X", panels::len(b.x0)),
                            ("Y", panels::len(b.y0)),
                            ("W", panels::len(b.width())),
                            ("H", panels::len(b.height())),
                        ],
                    );
                }
            }
            if gesture.dragging
                && let Some(start) = self.canvas_selection_start
                && let Some(end) = gesture.at
            {
                // Preferences › Tools › When Drag Selecting.
                let drag_mode = if self.prefs.drag_select_inside {
                    stencilcraft_ui_egui::SelectionMode::Contain
                } else {
                    stencilcraft_ui_egui::SelectionMode::Intersect
                };
                let found = if self.active_tool == ActiveTool::LassoSelect {
                    if self
                        .canvas_selection_points
                        .last()
                        .is_none_or(|last| last.distance(end) >= 3.0)
                    {
                        self.canvas_selection_points.push(end);
                    }
                    stencilcraft_ui_egui::select_shapes_in_lasso(
                        &doc,
                        &view,
                        &self.canvas_selection_points,
                        drag_mode,
                    )
                } else {
                    // Silhouette's default: shapes the box touches, whichever way it is drawn.
                    let rect = egui::Rect::from_two_pos(start, end);
                    stencilcraft_ui_egui::select_shapes_in_rect(&doc, &view, rect, drag_mode)
                };
                // From the selection before the drag, so sweeping back drops shapes again.
                let mut ids = self.canvas_selection_base.clone();
                ids.extend(
                    found
                        .into_iter()
                        .filter(|id| !self.canvas_selection_base.contains(id)),
                );
                self.set_selection(ids);
                // The placed images in the same box join the same selection.
                let found_images = if self.active_tool == ActiveTool::LassoSelect {
                    // The lasso's own outline, as for shapes, not the box from its start to
                    // its end.
                    stencilcraft_ui_egui::select_image_ids_in_lasso(
                        &doc,
                        &view,
                        &self.canvas_selection_points,
                        drag_mode,
                    )
                } else {
                    let image_rect = egui::Rect::from_two_pos(start, end);
                    stencilcraft_ui_egui::select_image_ids_in_rect(
                        &doc, &view, image_rect, drag_mode,
                    )
                };
                let mut images = self.canvas_image_base.clone();
                images.extend(
                    found_images
                        .into_iter()
                        .filter(|id| !self.canvas_image_base.contains(id)),
                );
                self.selected_images = images;
                self.selected_image = self.selected_images.last().copied();
            }
            if !point_tool {
                // Silhouette's right-click menu: a right-click on a shape selects it (and its group)
                // first, then the menu acts on the selection.
                if response.secondary_clicked()
                    && let Some(pointer) = gesture.at
                    && let Some(id) =
                        stencilcraft_ui_egui::hit_test_shape(&doc, &view, pointer, 8.0)
                    && !self.selected_shapes.contains(&id)
                {
                    self.set_selection([id]);
                }
                Menu::context("Shape actions", &response)
                    .show(ui, |ui, _| self.shape_context_menu(ui));
            }
            if gesture.stopped {
                if self.canvas_drag_shape.is_some() {
                    self.fold_drag_into_one_step();
                }
                if let Some((id, from)) = self.image_drag.take()
                    && let Some(to) = gesture.at
                {
                    self.move_image(id, self.view.screen_delta_to_world(to - from));
                }
                self.canvas_drag_shape = None;
                self.canvas_selection_base.clear();
                self.canvas_image_base.clear();
                self.canvas_selection_start = None;
                self.canvas_selection_points.clear();
                self.last_drag_delta = egui::Vec2::ZERO;
                self.drag_origin = None;
                self.snap_lines.clear();
            }
        }
        if gesture.stopped {
            self.snap_lines.clear();
        }
        if self.prefs.smart_guides && !self.snap_lines.is_empty() {
            // The smart guide colour of the canvas controls: the theme's `data.magenta`.
            let style = painter.style_cx();
            let color = style.color(style.tokens.color.data.magenta).egui();
            stencilcraft_ui_egui::paint_snap_lines(&painter, &self.view, &self.snap_lines, color);
        }

        // Zoom: scroll wheel around the pointer, only over the visible canvas (the panels
        // beside it scroll their own content).
        if gesture.hover.is_some()
            && let Some(at) = pointer.pos.filter(|at| clip.contains(*at))
            && pointer.scroll.y != 0.0
        {
            self.view.zoom_at((pointer.scroll.y / 400.0).exp(), at);
        }
    }

    pub fn status_bar(&mut self, ui: &mut egui::Ui) {
        let unit = stencilcraft_ui_egui::length_unit();
        let info = format!(
            "{:.*} × {:.*} {} | kerf {} | {} shapes",
            unit.decimals(),
            unit.from_mm(self.engine.doc.board.width_mm),
            unit.decimals(),
            unit.from_mm(self.engine.doc.board.height_mm),
            unit.symbol(),
            unit.format(self.engine.doc.kerf.width_mm, 2),
            self.engine.doc.shape_count()
        );
        let status_msg = self.status.clone();
        let mut zoom_value = f64::from((self.view.zoom * 100.0).round().clamp(5.0, 40000.0));

        // The old bar's leading and trailing cells, in reading order in the bar's body.
        let _ = Bar::new(i18n::t("Status"), BarKind::Status)
            .id_salt("stencilcraft-status")
            .show(ui, |ui, _| {
                if Button::new(i18n::t("Fit"))
                    .id_salt("status-fit")
                    .size(ControlSize::Sm)
                    .tooltip(i18n::t("Fit the mat and board (F)"))
                    .show(ui)
                    .clicked()
                {
                    self.pending_view_command = Some(CanvasViewCommand::Fit);
                }
                if Button::new(i18n::t("Center"))
                    .id_salt("status-center")
                    .size(ControlSize::Sm)
                    .tooltip(i18n::t("Center the mat and board (C)"))
                    .show(ui)
                    .clicked()
                {
                    self.pending_view_command = Some(CanvasViewCommand::Center);
                }
                if IconButton::new(IconId::new("minus"))
                    .label(i18n::t("Zoom out"))
                    .id_salt("status-zoom-out")
                    .show(ui)
                    .clicked()
                {
                    self.pending_zoom = Some((self.view.zoom / 1.2).clamp(0.05, 400.0));
                }
                let mut shown_zoom = zoom_value;
                let edit = Slider::new(Bind::bound(&mut shown_zoom), 5.0..=40000.0)
                    .label(i18n::t("Zoom"))
                    .id_salt("canvas-zoom")
                    .scale(SliderScale::Log)
                    .step(1.0)
                    .show(ui);
                if apply_edit(&mut zoom_value, &mut self.zoom_before, &edit.events) {
                    self.pending_zoom = Some((zoom_value as f32 / 100.0).clamp(0.05, 400.0));
                }
                let _ = Text::new(format!("{zoom_value:.0}%")).show(ui);
                if IconButton::new(IconId::new("plus"))
                    .label(i18n::t("Zoom in"))
                    .id_salt("status-zoom-in")
                    .show(ui)
                    .clicked()
                {
                    self.pending_zoom = Some((self.view.zoom * 1.2).clamp(0.05, 400.0));
                }
                Divider::vertical().show(ui);
                let _ = Text::new(info.clone()).shade(Shade::Muted).show(ui);
                let _ = StatusMessage::new(status_msg.clone()).show(ui);
                Divider::vertical().show(ui);
                let _ = Text::new(i18n::fill(
                    "Tool: {tool}",
                    &[("tool", &i18n::t(self.active_tool.label()))],
                ))
                .tooltip(i18n::t("Space+drag or middle-drag to pan · wheel to zoom"))
                .show(ui);
            });
    }
}

/// The snapping switches the View menu flips (`snap.set` fields).
#[derive(Default)]
struct SnapToggles {
    grid: Option<bool>,
    objects: Option<bool>,
    spacing: Option<bool>,
    points: Option<bool>,
}

/// Apply a view command: `width_mm` × `height_mm` is the extent Fit and Center frame,
/// `selection` the selection's bounds for Zoom to Selection.
pub fn apply_canvas_view_command(
    view: &mut stencilcraft_ui_egui::View,
    command: CanvasViewCommand,
    width_mm: f64,
    height_mm: f64,
    selection: Option<stencilcraft_geom::Rect>,
    viewport: egui::Rect,
) {
    match command {
        CanvasViewCommand::Fit => {
            view.fit_extent(width_mm, height_mm, viewport, 24.0);
        }
        CanvasViewCommand::Center => {
            view.center_extent(width_mm, height_mm, viewport);
        }
        CanvasViewCommand::Selection => {
            if let Some(rect) = selection {
                view.fit_rect(rect, viewport, 24.0);
            }
        }
        CanvasViewCommand::ZoomPercent(percent) => {
            let zoom = f32::from(percent) / 100.0;
            view.zoom_at(zoom / view.zoom, viewport.center());
        }
        CanvasViewCommand::Rotate(turns) => view.set_rotation(turns, viewport),
    }
}

/// A button of the Tools panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ToolsAction {
    Deselect,
    Duplicate,
    Delete,
    Rectangle,
    Image,
    Text,
}

/// A quick transform button in the inspector's Transform section.
#[derive(Clone, Copy, Debug, PartialEq)]
enum ShapeAction {
    Rotate(f64),
    Scale(f64),
}

/// The engine command an [`AlignBar`] pick runs.
#[derive(Clone, Copy, Debug, PartialEq)]
enum AlignCommand {
    Align(Alignment),
    Distribute(DistributionAxis),
}

/// The engine command behind `action`; `None` for the edge-distribute variants the engine does not
/// have (the bar shows them disabled).
fn align_command(action: AlignAction) -> Option<AlignCommand> {
    Some(match action {
        AlignAction::AlignLeftEdges => AlignCommand::Align(Alignment::Left),
        AlignAction::AlignHorizontalCenters => AlignCommand::Align(Alignment::HorizontalCenter),
        AlignAction::AlignRightEdges => AlignCommand::Align(Alignment::Right),
        AlignAction::AlignTopEdges => AlignCommand::Align(Alignment::Top),
        AlignAction::AlignVerticalCenters => AlignCommand::Align(Alignment::VerticalCenter),
        AlignAction::AlignBottomEdges => AlignCommand::Align(Alignment::Bottom),
        AlignAction::DistributeHorizontally => {
            AlignCommand::Distribute(DistributionAxis::Horizontal)
        }
        AlignAction::DistributeVertically => AlignCommand::Distribute(DistributionAxis::Vertical),
        _ => return None,
    })
}

/// Legacy control calls are accepted without IDs; JSON-RPC calls must be valid requests.
fn window_control_request(value: &serde_json::Value) -> bool {
    if value.get("jsonrpc").is_none() {
        return true;
    }
    craft_jsonrpc::request(value, stencilcraft_mcp::rpc_limits()).is_some_and(|request| {
        request.id.is_some() && request.params.is_none_or(serde_json::Value::is_object)
    })
}

/// The output path of an `app.screenshot` control request (`{"method":"app.screenshot",
/// "params":{"path":…}}`), the one control method the window answers itself: the MCP session
/// is headless and has no frame to capture.
fn screenshot_request(line: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(line).ok()?;
    if !window_control_request(&value) || value.get("method")?.as_str()? != "app.screenshot" {
        return None;
    }
    Some(value.get("params")?.get("path")?.as_str()?.to_string())
}

#[derive(Debug, PartialEq, Eq)]
enum ControlDocumentAction {
    New,
    Open(String),
    Save(String),
}

/// Document lifecycle requests, including the equivalent MCP tools and command wrapper.
fn control_document_action(line: &str) -> Option<ControlDocumentAction> {
    let request: serde_json::Value = serde_json::from_str(line).ok()?;
    if !window_control_request(&request) {
        return None;
    }
    let params = request.get("params")?;
    let (method, params) = match request.get("method")?.as_str()? {
        "tools/call" => {
            let method = match params.get("name")?.as_str()? {
                "doc_open" => "doc.open",
                "doc_save" => "doc.save",
                "command_execute" => "command.execute",
                "document_new_from_template" => "document.new-from-template",
                _ => return None,
            };
            (method, params.get("arguments")?)
        }
        method => (method, params),
    };
    match method {
        "doc.open" => Some(ControlDocumentAction::Open(
            params.get("path")?.as_str()?.to_string(),
        )),
        "doc.save" => Some(ControlDocumentAction::Save(
            params.get("path")?.as_str()?.to_string(),
        )),
        "document.new" | "document.new-from-template" => Some(ControlDocumentAction::New),
        "command.execute"
            if matches!(
                params.get("command")?.as_str()?,
                "document.new" | "document.new-from-template"
            ) =>
        {
            Some(ControlDocumentAction::New)
        }
        _ => None,
    }
}

fn control_reply_succeeded(reply: &str) -> bool {
    let Ok(reply) = serde_json::from_str::<serde_json::Value>(reply) else {
        return false;
    };
    reply.get("error").is_none()
        && (reply.get("ok") == Some(&serde_json::Value::Bool(true))
            || (reply.get("result").is_some()
                && reply.pointer("/result/isError") == Some(&serde_json::Value::Bool(false))))
}

fn control_document_error(line: &str, message: &str) -> String {
    let request = serde_json::from_str::<serde_json::Value>(line).unwrap_or_default();
    let id = request.get("id").cloned().unwrap_or_default();
    if request.get("jsonrpc").is_some() {
        serde_json::json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": message}}).to_string()
    } else {
        serde_json::json!({"id": id, "ok": false, "error": message}).to_string()
    }
}

/// The request id and shape ids of an `app.select` control request
/// (`{"method":"app.select","params":{"ids":[1,2]}}`); at most 10 000 ids are read.
fn select_request(line: &str) -> Option<(serde_json::Value, Vec<u64>)> {
    let value: serde_json::Value = serde_json::from_str(line).ok()?;
    if !window_control_request(&value) || value.get("method")?.as_str()? != "app.select" {
        return None;
    }
    let ids = value
        .get("params")?
        .get("ids")?
        .as_array()?
        .iter()
        .take(10_000)
        .filter_map(serde_json::Value::as_u64)
        .collect();
    Some((value.get("id").cloned().unwrap_or_default(), ids))
}

/// The request id, kerf-preview switch and colour theme of an `app.view` control request
/// (`{"method":"app.view","params":{"kerf_preview":true,"theme":"light"}}`); each setting is
/// optional and an unrecognised theme name leaves the theme alone.
fn view_request(
    line: &str,
) -> Option<(
    serde_json::Value,
    Option<bool>,
    Option<stencilcraft_ui_egui::ColorTheme>,
)> {
    let value: serde_json::Value = serde_json::from_str(line).ok()?;
    if !window_control_request(&value) || value.get("method")?.as_str()? != "app.view" {
        return None;
    }
    let params = value.get("params");
    let kerf_preview = params
        .and_then(|p| p.get("kerf_preview"))
        .and_then(serde_json::Value::as_bool);
    let theme = match params.and_then(|p| p.get("theme")).and_then(|t| t.as_str()) {
        Some("dark") => Some(stencilcraft_ui_egui::ColorTheme::Dark),
        Some("light") => Some(stencilcraft_ui_egui::ColorTheme::Light),
        _ => None,
    };
    Some((
        value.get("id").cloned().unwrap_or_default(),
        kerf_preview,
        theme,
    ))
}

/// Capture the next painted frame to a PNG at `path`, then answer `job`.
fn request_screenshot(ctx: &egui::Context, path: String, job: control::Job) {
    let id = serde_json::from_str::<serde_json::Value>(&job.line)
        .ok()
        .and_then(|v| v.get("id").cloned())
        .unwrap_or(serde_json::Value::Null);
    let callback = egui::ScreenshotCallback::new(move |image| {
        let [w, h] = image.size;
        let bytes: Vec<u8> = image.pixels.iter().flat_map(|c| c.to_array()).collect();
        let saved = u32::try_from(w)
            .ok()
            .zip(u32::try_from(h).ok())
            .and_then(|(w, h)| craft_raster_codecs::common::Pixels::from_raw(w, h, bytes))
            .ok_or_else(|| "screenshot: malformed image".to_string())
            .and_then(|img| {
                craft_raster_codecs::common::encode_for_path(&path, &img)
                    .map_err(|e| format!("screenshot: {path}: {e}"))
                    .and_then(|bytes| {
                        std::fs::write(&path, bytes).map_err(|e| format!("screenshot: {path}: {e}"))
                    })
            });
        let reply = match saved {
            Ok(()) => {
                serde_json::json!({"id": id, "ok": true, "result": {"path": path, "size": [w, h]}})
            }
            Err(e) => serde_json::json!({"id": id, "ok": false, "error": e}),
        };
        let _ = job.reply.send(reply.to_string());
    });
    ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(callback));
    craft_ui::runtime::frame::request_repaint(ctx);
}

impl StencilApp {
    fn editor_shell(&mut self, ui: &mut egui::Ui) {
        use craft_ui::runtime::env::WindowKey;
        use craft_ui::shell::{AppShell, Slot, SlotSize};

        if self.presentation_mode {
            self.commit_pending_options_bar_kerf();
            AppShell::<Self>::new(WindowKey::main())
                .title_bar(|_| None, |ui, _, app| app.top_panel(ui))
                .options_bar(false, |_| None, |_, _, _| {})
                .status(false, |_| None, |_, _, _| {})
                .body(|ui, _, app| app.canvas_body(ui))
                .show(ui, self);
            return;
        }

        // Each region reads live editor state, so run it on every pass.
        AppShell::<Self>::new(WindowKey::main())
            .title_bar(|_| None, |ui, _, app| app.top_panel(ui))
            .options_bar(true, |_| None, |ui, _, app| app.options_bar_region(ui))
            .status(true, |_| None, |ui, _, app| app.status_bar(ui))
            .start(
                Slot::new("tools")
                    .label(i18n::t("Tools"))
                    .size(SlotSize::Content)
                    .reveal(),
                |_| None,
                |ui, _, app| app.tool_rail(ui),
            )
            .body(|ui, _, app| app.docked_workspace(ui))
            .show(ui, self);
    }

    fn options_bar_region(&mut self, ui: &mut egui::Ui) {
        let scope = wheel_scope_under_pointer(ui);
        with_env(ui, |set| set.wheel = Some(scope), |ui| self.options_bar(ui));
    }

    fn tool_rail(&mut self, ui: &mut egui::Ui) {
        // The shared rail fires its registered tool commands; the normal raw-input hook
        // applies them on the next pass, just as it does commands from other surfaces.
        if tool_rail::show(
            ui,
            usize::from(self.prefs.rail_columns),
            &self.rail_slots,
            &self.active_tool,
            &mut self.rail_last_used,
        ) {
            self.prefs.rail_columns = if self.prefs.rail_columns == 1 { 2 } else { 1 };
            self.save_prefs();
        }
    }

    pub(crate) fn begin_dock_pass(&mut self) -> Arc<Workspace<WorkspacePanel>> {
        self.in_dock_pass = true;
        self.dock_pass_ops.clear();
        Arc::clone(&self.workspace)
    }

    pub(crate) fn finish_dock_pass(
        &mut self,
        before: &Arc<Workspace<WorkspacePanel>>,
        mut workspace: Arc<Workspace<WorkspacePanel>>,
        requested: Vec<craft_behavior::dock::Action<WorkspacePanel>>,
        pointer_down: bool,
    ) {
        #[cfg(target_arch = "wasm32")]
        let _ = (before, pointer_down);
        self.in_dock_pass = false;
        let body_ops = std::mem::take(&mut self.dock_pass_ops);
        for op in body_ops {
            match op {
                DockPassWorkspaceOp::ShowPanel {
                    panel,
                    panel_mode,
                    previous,
                } => {
                    if let Err(error) =
                        apply_show_panel(&mut workspace, panel, panel_mode, previous)
                    {
                        self.status = format!("could not show panel: {error}");
                    }
                }
                DockPassWorkspaceOp::ActivateInspector => {
                    if workspace.layout().contains(&WorkspacePanel::Inspector) {
                        if let Err(error) = Arc::make_mut(&mut workspace).apply(
                            craft_behavior::dock::Action::activate(WorkspacePanel::Inspector),
                            false,
                            panel_permissions,
                        ) {
                            self.status = format!("could not show panel: {error}");
                        }
                    } else if let Err(error) = apply_show_panel(
                        &mut workspace,
                        WorkspacePanel::Inspector,
                        self.prefs.panel_mode,
                        self.last_shown_panel,
                    ) {
                        self.status = format!("could not show panel: {error}");
                    }
                }
                DockPassWorkspaceOp::ClosePanel(panel) => {
                    if workspace.layout().contains(&panel)
                        && let Err(error) = Arc::make_mut(&mut workspace).apply(
                            craft_behavior::dock::Action::close(panel),
                            false,
                            panel_permissions,
                        )
                    {
                        self.status = format!("could not close panel: {error}");
                    }
                }
                DockPassWorkspaceOp::ResetLayout => {
                    let floor = workspace.layout().window_floor();
                    workspace = if self.prefs.starter_mode {
                        starter_workspace()
                    } else {
                        default_workspace()
                    };
                    if floor > workspace.layout().window_floor() {
                        Arc::make_mut(&mut workspace).raise_window_floor(floor);
                    }
                }
            }
        }
        if !requested.is_empty()
            && let Err(error) =
                Arc::make_mut(&mut workspace).apply_all(requested, false, panel_permissions)
        {
            self.status = format!("workspace layout rejected: {error}");
        }
        #[cfg(not(target_arch = "wasm32"))]
        let changed = !Arc::ptr_eq(before, &workspace) && **before != *workspace;
        self.workspace = workspace;
        #[cfg(not(target_arch = "wasm32"))]
        {
            if changed {
                self.workspace_dirty = true;
                self.workspace_flush_on_release = true;
            }
            if self.workspace_flush_on_release && !pointer_down {
                self.workspace_flush_on_release = false;
                self.save_workspace();
            }
        }
    }

    fn docked_workspace(&mut self, ui: &mut egui::Ui) {
        let before = Arc::clone(&self.workspace);
        let mut workspace = self.begin_dock_pass();
        let specs = std::mem::take(&mut self.panel_specs);
        let mut content = WorkspaceContent { app: self };
        let output = DockArea::new(
            "StencilCraft workspace",
            Bind::bound(&mut workspace),
            &specs,
            &mut content,
            DockConfig::default(),
        )
        .show(ui);
        content.app.panel_specs = specs;
        let pointer_down = ui.input(|i| i.pointer.any_down());
        content
            .app
            .finish_dock_pass(&before, workspace, output.requested, pointer_down);
    }
}

impl eframe::App for StencilApp {
    #[cfg(target_arch = "wasm32")]
    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        Some(self)
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            eframe::set_value(storage, "recent_files", &self.recent_files);
            if self.workspace_dirty {
                self.save_workspace();
            }
        }
        #[cfg(target_arch = "wasm32")]
        eframe::set_value(storage, "web_prefs", &self.prefs);
    }

    fn on_exit(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        if self.workspace_dirty {
            self.save_workspace();
        }
        #[cfg(not(target_arch = "wasm32"))]
        if !self.quit_confirmed {
            self.flush_all_recovery_snapshots();
        }
        nightly_session::finish_once(&self.nightly_session, self.unclean_notice_shown);
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        self.sync_language(ctx);
        self.feed_synthetic_event(ctx, raw_input);
        if let Some(mut menu) = self.native_menu.take() {
            menu.poll(self, ctx, raw_input);
            self.native_menu = Some(menu);
        }
        // Some full-window passes consume clipboard events in the framework
        // before the canvas sees them. Leave text edits and overlays in charge.
        self.pending_clipboard = Default::default();
        if self.object_clipboard.is_some()
            && !raw_input.events.is_empty()
            && menus::native::canvas_editing(self, ctx)
            && !craft_ui::runtime::overlay::any_open(
                ctx,
                craft_ui::runtime::overlay::OpenFilter::Modal,
            )
            && craft_ui::runtime::overlay::open_popups(ctx).is_empty()
        {
            self.pending_clipboard.take_from(&mut raw_input.events);
        }
        let mut bridge = std::mem::take(&mut self.command_bridge);
        framework::before_input(ctx, self.theme, &mut bridge, |actions| {
            for action in actions {
                match action {
                    framework::FiredAction::Tool(tool)
                        if !self.send_mode
                            && !self.modal_open()
                            && !self.home.shown
                            && self.text_session.is_none() =>
                    {
                        self.active_tool = tool;
                    }
                    framework::FiredAction::Undo
                        if !self.send_mode && !self.modal_open() && !self.home.shown =>
                    {
                        self.perform_undo();
                    }
                    framework::FiredAction::Redo
                        if !self.send_mode && !self.modal_open() && !self.home.shown =>
                    {
                        self.perform_redo();
                    }
                    framework::FiredAction::Copy
                    | framework::FiredAction::Cut
                    | framework::FiredAction::Paste { .. } => {
                        self.apply_fired_clipboard(ctx, action);
                    }
                    framework::FiredAction::Tool(_)
                    | framework::FiredAction::Undo
                    | framework::FiredAction::Redo => {}
                }
            }
            self.command_availability()
        });
        self.command_bridge = bridge;
    }

    /// The window's background, which shows in the gaps between docked panels: the theme's
    /// panel colour rather than eframe's default near-black, so light mode has no black seams.
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        visuals.panel_fill.to_normalized_gamma_f32()
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        framework::close_path(ctx, || {
            if self.quit_confirmed || !self.any_tab_modified() {
                framework::CloseDecision::Close
            } else {
                self.pending_quit = true;
                framework::CloseDecision::Hold
            }
        });
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        framework::before_ui(ui.ctx(), frame);
        self.sync_language(ui.ctx());
        // egui's own visuals follow the app's theme too: panels and widgets that use egui's
        // defaults (the tool rail, the dock's background) stayed dark in light mode.
        let egui_theme = match self.theme {
            stencilcraft_ui_egui::ColorTheme::Light => egui::Theme::Light,
            stencilcraft_ui_egui::ColorTheme::Dark => egui::Theme::Dark,
        };
        if ui.ctx().theme() != egui_theme {
            ui.ctx().set_theme(egui_theme);
        }
        self.drain_control_requests(ui.ctx());
        if let Some(mut menu) = self.native_menu.take() {
            menu.run(self, ui.ctx());
            self.native_menu = Some(menu);
        }
        #[cfg(target_arch = "wasm32")]
        self.web_shortcuts(ui.ctx());
        self.handle_keyboard_shortcuts(ui.ctx());
        #[cfg(not(target_arch = "wasm32"))]
        {
            let dropped: Vec<std::path::PathBuf> = ui.ctx().input(|i| {
                i.raw
                    .dropped_files
                    .iter()
                    .map(|file| file.path().to_path_buf())
                    .filter(|path| !path.as_os_str().is_empty())
                    .collect()
            });
            for path in dropped {
                self.open_dropped_path(path);
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(rx) = &self.pending_reveal {
            match rx.try_recv() {
                Ok(Ok(())) => {
                    self.pending_reveal = None;
                }
                Ok(Err(err)) => {
                    self.pending_reveal = None;
                    self.status = err;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.pending_reveal = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        self.autosave_tick();
        #[cfg(target_arch = "wasm32")]
        self.web_finish_pick();
        if std::mem::take(&mut self.quit_requested) {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(on) = self.pending_fullscreen.take() {
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Fullscreen(on));
        } else if let Some(actual) = ui.ctx().input(|i| i.viewport().fullscreen) {
            self.fullscreen = actual;
        }

        self.editor_shell(ui);

        // Preferences › Defaults: the colours drawn shapes start with, for every document.
        self.engine.new_shape_style = stencilcraft_engine::NewShapeStyle {
            fill_color: self.prefs.default_fill.clone(),
            line_color: self.prefs.default_line.clone(),
        };
        if let Some(panel) = self.pending_panel.take() {
            self.handle_menu_action(TopMenuAction::ShowPanel(panel));
        }
        self.retain_valid_selection();
        self.operation_overlays(ui);
        if self.home.shown || self.send_mode {
            self.close_question(ui);
        }
        self.quit_question(ui);
        self.revert_question(ui);
        self.new_document_dialog(ui);
        self.spelling_dialog(ui);
        self.custom_dictionary_dialog(ui);
        self.find_replace_dialog(ui);
        contributors::about(ui, &mut self.about_open);
        self.file_info_dialog(ui);
        self.keyboard_shortcuts_dialog(ui);
        self.split_grid_dialog(ui);
        self.smart_punctuation_dialog(ui);
        #[cfg(not(target_arch = "wasm32"))]
        self.tiled_export_dialog(ui);
        self.design_file_compatibility_dialog(ui);
        self.restore_defaults_dialog(ui);
        self.import_error_dialog(ui);
        if std::mem::take(&mut self.print_requested) {
            self.request_print(ui.ctx());
        }
        self.print_preview_dialog(ui);
        if let Some(mut menu) = self.native_menu.take() {
            menu.sync(self, ui.ctx());
            self.native_menu = Some(menu);
        }
        craft_ui::runtime::frame::request_repaint(ui.ctx());
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod native_font_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use craft_behavior::dock::{Action, DockPlacement};

    #[test]
    fn failed_preferences_save_logs_operation_and_category_but_not_the_path() {
        use crate::nightly_session::tests::{CAPTURED, CaptureLogger};
        static LOGGER: CaptureLogger = CaptureLogger;
        let _ = log::set_logger(&LOGGER);
        log::set_max_level(log::LevelFilter::Warn);
        let dir = std::env::temp_dir().join(format!(
            "stencilcraft-prefs-log-secret-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        let mut app = StencilApp::new(None);
        app.settings_store = Some(SettingsStore::<UserPrefs>::open(Location::Dir(dir.clone())).0);
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::write(&dir, b"not a folder").unwrap();
        CAPTURED.with(|lines| lines.borrow_mut().clear());
        app.save_prefs();
        // The settings library logs its own lines; only this app's warning is under test.
        let output = CAPTURED.with(|lines| {
            lines
                .borrow()
                .iter()
                .filter(|line| line.contains("save preferences"))
                .cloned()
                .collect::<Vec<_>>()
                .join("\n")
        });
        std::fs::remove_file(&dir).unwrap();
        assert!(output.contains("save preferences failed"), "{output}");
        // The kind depends on the platform: Unix reports `NotADirectory`, Windows reports a
        // missing path (`NotFound`) when a file stands where the settings folder was.
        assert!(
            ["NotADirectory", "NotFound", "read-only"]
                .iter()
                .any(|category| output.contains(category)),
            "{output}"
        );
        assert!(
            !output.contains("stencilcraft-prefs-log-secret"),
            "{output}"
        );
    }

    #[test]
    fn the_desktop_exports_with_the_cli_default_settings() {
        // The CLI without G-code flags exports with `GcodeSettings::default()`; the desktop
        // must not drift from it while it has no G-code profile controls.
        assert_eq!(
            desktop_gcode_settings(),
            stencilcraft_gcode::GcodeSettings::default()
        );
    }

    #[test]
    fn a_square_with_fill_previews_and_exports_scan_lines() {
        let mut app = StencilApp::new(None);
        app.run_command(Command::ShapeAddRect {
            x: 10.0,
            y: 10.0,
            width: 30.0,
            height: 30.0,
        });
        let shape = app.engine.doc.shapes().next().expect("one shape").id;
        app.run_command(Command::Document(DocumentCommand::OperationCreate {
            name: "engrave".to_string(),
            kind: stencilcraft_doc::OperationKind::Engrave,
            settings: stencilcraft_doc::OperationSettings {
                power: 10.0,
                speed_mm_per_min: 1000.0,
                strategy: Some(stencilcraft_doc::Strategy::Fill),
                fill: Some(stencilcraft_doc::SweepSettings::default()),
                ..Default::default()
            },
            color: None,
            icon: None,
            members: vec![shape],
        }));

        let report = export_gcode_text(
            &app.engine.doc,
            &stencilcraft_gcode::GcodeSettings::default(),
        )
        .expect("export");
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
        let burns = report
            .text
            .lines()
            .filter(|line| line.starts_with("G1 ") && !line.contains(" S0 "))
            .count();
        assert!(
            burns > 3,
            "a square drawn with the square tool fills with scan lines:\n{}",
            report.text
        );

        app.refresh_gcode_preview(1.0);
        app.refresh_gcode_preview(1.2);
        app.gcode_preview_cache.settle();
        let paths: usize =
            if let crate::preview_panel::GcodePreviewState::Ready { preview, .. } =
                app.gcode_preview_cache.state()
            {
                preview
                    .operations
                    .iter()
                    .map(|operation| operation.paths.len())
                    .sum()
            } else {
                panic!("the G-code preview is ready after the debounce");
            };
        assert!(
            paths > 3,
            "the preview shows the fill as scan paths, got {paths}"
        );
    }

    #[test]
    fn dry_run_shows_the_laser_program_not_the_cutter_outline() {
        let mut app = StencilApp::new(None);
        app.run_command(Command::ShapeAddRect {
            x: 10.0,
            y: 10.0,
            width: 30.0,
            height: 30.0,
        });
        let shape = app.engine.doc.shapes().next().expect("one shape").id;
        app.run_command(Command::Document(DocumentCommand::OperationCreate {
            name: "engrave".to_string(),
            kind: stencilcraft_doc::OperationKind::Engrave,
            settings: stencilcraft_doc::OperationSettings {
                power: 10.0,
                speed_mm_per_min: 1000.0,
                strategy: Some(stencilcraft_doc::Strategy::Fill),
                fill: Some(stencilcraft_doc::SweepSettings::default()),
                ..Default::default()
            },
            color: None,
            icon: None,
            members: vec![shape],
        }));

        app.handle_menu_action(TopMenuAction::DryRun);
        app.gcode_preview_cache.settle();

        assert!(
            app.workspace
                .layout()
                .contains(&WorkspacePanel::GcodePreview),
            "the dry run opens the G-code preview"
        );
        let crate::preview_panel::GcodePreviewState::Ready { report, .. } =
            app.gcode_preview_cache.state()
        else {
            panic!("the dry run computes the program at once");
        };
        assert!(
            !report.warnings.is_empty() || !report.text.is_empty(),
            "the dry run read the program"
        );
        let burns = report
            .text
            .lines()
            .filter(|line| line.starts_with("G1 ") && !line.contains(" S0 "))
            .count();
        assert!(
            burns > 3,
            "a Fill square is a mass of scan lines, not one outline:\n{}",
            report.text
        );
        assert!(
            app.send.summary.is_none(),
            "the cutter dry run is not what this action produced"
        );
    }

    #[test]
    fn export_status_reports_zero_one_and_many_warnings() {
        assert_eq!(export_status("exported", &[]), "exported");
        assert_eq!(
            export_status("exported", &["a".to_string()]),
            "exported (1 warning: a)"
        );
        let many = vec!["a".to_string(), "b".to_string()];
        assert_eq!(
            export_status("exported", &many),
            "exported (2 warnings; first: a)"
        );
    }

    #[test]
    fn mats_follow_machine_capabilities() {
        use stencilcraft_machine::{DeviceRegistry, Mat};
        let registry = DeviceRegistry::builtin();
        let cameo = registry.by_id("cameo-4");
        let pro = registry.by_id("cameo-4-pro");
        assert!(mat_supported(cameo, Mat::Cameo12x12));
        assert!(!mat_supported(cameo, Mat::CameoPro24x24));
        assert!(mat_supported(pro, Mat::CameoPro24x24));
        assert!(mat_supported(cameo, Mat::None));
        assert!(!mat_supported(None, Mat::Cameo12x12));
    }

    #[test]
    fn window_control_methods_parse_and_ignore_everything_else() {
        assert_eq!(
            screenshot_request(
                r#"{"id":1,"method":"app.screenshot","params":{"path":"/tmp/a.png"}}"#
            ),
            Some("/tmp/a.png".to_string())
        );
        assert_eq!(
            screenshot_request(r#"{"id":1,"method":"doc.summary"}"#),
            None
        );
        assert_eq!(screenshot_request("not json"), None);
        assert_eq!(
            screenshot_request(
                r#"{"jsonrpc":"2.0","method":"app.screenshot","params":{"path":"/tmp/a.png"}}"#
            ),
            None
        );
        assert_eq!(
            select_request(r#"{"jsonrpc":"2.0","method":"app.select","params":{"ids":[1]}}"#),
            None
        );
        assert!(
            view_request(r#"{"jsonrpc":"2.0","method":"app.view","params":{"theme":"dark"}}"#)
                .is_none()
        );
        assert_eq!(
            screenshot_request(
                r#"{"jsonrpc":"2.0","id":false,"method":"app.screenshot","params":{"path":"/tmp/a.png"}}"#
            ),
            None
        );
        assert_eq!(
            screenshot_request(
                r#"{"jsonrpc":"2.0","id":1,"method":"app.screenshot","params":{"path":"/tmp/a.png"}}"#
            ),
            Some("/tmp/a.png".to_string())
        );
        let (id, ids) =
            select_request(r#"{"id":7,"method":"app.select","params":{"ids":[1,"x",3]}}"#).unwrap();
        assert_eq!((id, ids), (serde_json::json!(7), vec![1, 3]));
        assert_eq!(
            select_request(r#"{"method":"app.select","params":{}}"#),
            None
        );
        let (id, kerf, theme) = view_request(
            r#"{"id":2,"method":"app.view","params":{"kerf_preview":true,"theme":"light"}}"#,
        )
        .unwrap();
        assert_eq!((id, kerf), (serde_json::json!(2), Some(true)));
        assert!(theme == Some(stencilcraft_ui_egui::ColorTheme::Light));
        let (_, kerf, theme) =
            view_request(r#"{"method":"app.view","params":{"theme":"pink"}}"#).unwrap();
        assert!(kerf.is_none() && theme.is_none());
        assert!(view_request(r#"{"method":"app.select","params":{}}"#).is_none());
        let open = r#"{"id":1,"method":"doc.open","params":{"path":"a.stencilcraft"}}"#;
        assert_eq!(
            control_document_action(open),
            Some(ControlDocumentAction::Open("a.stencilcraft".to_string()))
        );
        let tool = r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"doc_save","arguments":{"path":"b.stencilcraft"}}}"#;
        assert_eq!(
            control_document_action(tool),
            Some(ControlDocumentAction::Save("b.stencilcraft".to_string()))
        );
        assert!(control_reply_succeeded(r#"{"id":1,"ok":true,"result":{}}"#));
        assert!(!control_reply_succeeded(
            r#"{"id":1,"ok":false,"error":"x"}"#
        ));
        assert!(control_reply_succeeded(
            r#"{"jsonrpc":"2.0","id":2,"result":{"isError":false}}"#
        ));
        assert!(!control_reply_succeeded(
            r#"{"jsonrpc":"2.0","id":2,"result":{"isError":true}}"#
        ));
    }

    #[test]
    fn a_read_only_control_request_keeps_the_gcode_preview() {
        let mut app = StencilApp::new(None);
        app.refresh_gcode_preview(0.0);
        app.refresh_gcode_preview(1.0);
        app.gcode_preview_cache.settle();
        assert!(!app.gcode_preview_cache.is_pending());
        let summary = r#"{"id":1,"method":"doc.summary"}"#;
        let _ = app.handle_control_document_request(summary);
        assert!(!app.gcode_preview_cache.is_pending());
    }

    #[test]
    fn control_document_new_dismisses_dialog_without_discarding_existing_edits() {
        let mut app = StencilApp::new(None);
        app.open_new_document(0);
        let invalid = r#"{"id":1,"method":"command.execute","params":{"command":"document.new","params":{"width_mm":0,"height_mm":80}}}"#;
        assert!(!control_reply_succeeded(
            &app.handle_control_document_request(invalid)
        ));
        assert!(app.new_doc.open);
        assert_eq!(app.tabs.entries.len(), 1);
        let new = r#"{"id":2,"method":"command.execute","params":{"command":"document.new","params":{"width_mm":100,"height_mm":80}}}"#;
        assert!(control_reply_succeeded(
            &app.handle_control_document_request(new)
        ));
        assert!(!app.new_doc.open);
        assert_eq!(app.engine.doc.board.width_mm, 100.0);
        assert_eq!(app.tabs.entries.len(), 1);
        app.run_command(Command::ShapeAddRect {
            x: 10.0,
            y: 10.0,
            width: 20.0,
            height: 20.0,
        });
        let original = app.engine.doc.clone();
        let first_tab = app.tabs.active;
        app.open_new_document(0);
        assert!(control_reply_succeeded(
            &app.handle_control_document_request(new)
        ));
        assert!(!app.new_doc.open);
        assert_eq!(app.tabs.entries.len(), 2);
        assert_eq!(app.engine.doc.shape_count(), 0);
        app.switch_tab(first_tab);
        assert_eq!(app.engine.doc, original);
        assert!(app.is_modified());
        assert!(app.engine.can_undo());
    }

    #[test]
    fn control_document_save_and_open_dismiss_dialog_only_on_success() {
        let dir = std::env::temp_dir().join(format!(
            "sc-control-doc-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join(format!("design.{}", stencilcraft_doc::FORMAT_EXTENSION));
        let mut app = StencilApp::new(None);
        app.open_new_document(0);
        let save = serde_json::json!({"id": 1, "method": "doc.save", "params": {"path": path}})
            .to_string();
        assert!(control_reply_succeeded(
            &app.handle_control_document_request(&save)
        ));
        assert!(!app.new_doc.open);
        let mut app = StencilApp::new(None);
        app.run_command(Command::ShapeAddRect {
            x: 10.0,
            y: 10.0,
            width: 20.0,
            height: 20.0,
        });
        let edited = app.engine.doc.clone();
        let original = app.tabs.active;
        app.open_new_document(0);
        let missing = serde_json::json!({"id": 2, "method": "doc.open", "params": {"path": dir.join("missing.stencilcraft")}}).to_string();
        assert!(!control_reply_succeeded(
            &app.handle_control_document_request(&missing)
        ));
        assert!(app.new_doc.open);
        assert_eq!(app.engine.doc, edited);
        assert_eq!(app.tabs.entries.len(), 1);
        let open = serde_json::json!({"id": 3, "method": "doc.open", "params": {"path": path}})
            .to_string();
        assert!(control_reply_succeeded(
            &app.handle_control_document_request(&open)
        ));
        assert!(!app.new_doc.open);
        assert_eq!(app.tabs.entries.len(), 2);
        assert_eq!(app.open_path.as_deref(), path.to_str());
        app.switch_tab(original);
        assert_eq!(app.engine.doc, edited);
        assert!(app.is_modified());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn make_brings_properties_forward_and_startup_keeps_geometry_active() {
        let mut app = StencilApp::new(None);
        let startup = app.workspace.clone();
        let mut properties_forward = default_workspace();
        Arc::make_mut(&mut properties_forward)
            .apply(
                Action::activate(WorkspacePanel::Inspector),
                false,
                panel_permissions,
            )
            .unwrap();
        // Geometry is the tab on top at startup, so activating Properties is a change.
        assert_ne!(startup, properties_forward);

        app.show_send();

        assert!(app.send_mode);
        assert_eq!(app.workspace, properties_forward);
    }

    #[test]
    fn fill_color_is_docked_alongside_geometry_without_being_active() {
        for workspace in [default_workspace(), starter_workspace()] {
            let layout = workspace.layout();
            let fill = layout
                .place(&WorkspacePanel::FillColor)
                .expect("Fill Color is docked");
            let group = layout.group(&fill).expect("Fill Color is in a dock group");
            assert!(group.panels.contains(&WorkspacePanel::Inspector));
            assert_eq!(group.active_panel(), Some(&WorkspacePanel::Geometry));
            let profiles = layout
                .place(&WorkspacePanel::Profiles)
                .expect("Profiles is docked");
            let group = layout
                .group(&profiles)
                .expect("Profiles is in a dock group");
            assert_eq!(group.active_panel(), Some(&WorkspacePanel::Operations));
            assert!(workspace.validate().is_ok());
        }
    }

    #[test]
    fn reset_panels_restores_the_default_docking_positions() {
        let mut app = StencilApp::new(None);
        let default = default_workspace();
        Arc::make_mut(&mut app.workspace)
            .apply_all(
                [Action::move_beside(
                    WorkspacePanel::Geometry,
                    WorkspacePanel::Inspector,
                    DockPlacement::group(true, None),
                )],
                false,
                panel_permissions,
            )
            .unwrap();
        assert_ne!(app.workspace, default);

        app.reset_workspace();

        assert_eq!(app.workspace, default);
        assert_eq!(app.status, "panel layout restored");
        assert!(app.workspace.validate().is_ok());
    }

    #[test]
    fn command_d_duplicates_the_selection_and_selects_the_copies() {
        let ctx = egui::Context::default();
        crate::framework::install_headless(&ctx).unwrap();
        let mut app = StencilApp::new(None);
        app.run_command(Command::ShapeAddRect {
            x: 3.0,
            y: 4.0,
            width: 12.0,
            height: 8.0,
        });
        app.set_selection([1]);
        let mut output = ctx.run_ui(
            egui::RawInput {
                events: vec![egui::Event::Key {
                    key: egui::Key::D,
                    physical_key: Some(egui::Key::D),
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::COMMAND,
                }],
                ..Default::default()
            },
            |ui| app.handle_keyboard_shortcuts(ui.ctx()),
        );
        output.textures_delta.clear();
        assert_eq!(app.engine.doc.shape_count(), 2);
        assert_eq!(app.selected_shapes, vec![2]);
        // Silhouette places a duplicate 40 screen pixels to the right.
        let step = 40.0 / f64::from(app.view.zoom);
        let original = app.engine.doc.get_shape(1).unwrap().bounds().unwrap();
        let copy = app.engine.doc.get_shape(2).unwrap().bounds().unwrap();
        assert!(
            (copy.x0 - original.x0 - step).abs() < 1e-6,
            "{original:?} {copy:?}"
        );
        assert!((copy.y0 - original.y0).abs() < 1e-6);
    }

    /// Whether a Ctrl+] key event is still unconsumed after the global shortcuts ran, on a
    /// platform whose command key is Ctrl.
    fn ctrl_bracket_survives_the_shortcuts(app: &mut StencilApp) -> bool {
        let ctx = egui::Context::default();
        crate::framework::install_headless(&ctx).unwrap();
        ctx.set_os(egui::os::OperatingSystem::Windows);
        let mut left = false;
        let mut output = ctx.run_ui(
            egui::RawInput {
                events: vec![egui::Event::Key {
                    key: egui::Key::CloseBracket,
                    physical_key: Some(egui::Key::CloseBracket),
                    pressed: true,
                    repeat: false,
                    // What egui reports for Ctrl on Windows and Linux.
                    modifiers: egui::Modifiers {
                        ctrl: true,
                        command: true,
                        ..Default::default()
                    },
                }],
                ..Default::default()
            },
            |ui| {
                app.handle_keyboard_shortcuts(ui.ctx());
                left = ui.ctx().input(|input| {
                    input.events.iter().any(|event| {
                        matches!(
                            event,
                            egui::Event::Key {
                                key: egui::Key::CloseBracket,
                                ..
                            }
                        )
                    })
                });
            },
        );
        output.textures_delta.clear();
        left
    }

    #[test]
    fn ctrl_bracket_goes_to_the_selected_operation_before_shape_arrange() {
        let mut app = StencilApp::new(None);
        for x in [0.0, 30.0] {
            app.run_command(Command::ShapeAddRect {
                x,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            });
        }
        app.set_selection([1]);
        let op = app.engine.doc.operations.first().map_or(0, |op| op.id);
        app.op_selection = crate::ui_e2e::one_selection(crate::rows::OpKey::Op(op));
        assert!(
            ctrl_bracket_survives_the_shortcuts(&mut app),
            "the operation reorder gets the chord"
        );

        // With no operation selected, the shape arrange takes it.
        app.op_selection = Selection::default();
        assert!(!ctrl_bracket_survives_the_shortcuts(&mut app));

        // With nothing to arrange the chord is left alone.
        app.set_selection([]);
        assert!(ctrl_bracket_survives_the_shortcuts(&mut app));
    }

    #[test]
    fn flip_rotate_again_and_key_align_menu_actions() {
        let mut app = StencilApp::new(None);
        for x in [0.0, 30.0] {
            app.run_command(Command::ShapeAddRect {
                x,
                y: 0.0,
                width: 10.0,
                height: 20.0,
            });
        }
        let bounds = |app: &StencilApp, id| app.engine.doc.get_shape(id).unwrap().bounds().unwrap();
        app.set_selection([1]);
        let before = bounds(&app, 1);
        app.handle_menu_action(TopMenuAction::Flip(DistributionAxis::Horizontal));
        assert_eq!(bounds(&app, 1), before, "flipped in place");
        app.handle_menu_action(TopMenuAction::RotateBy(90));
        app.handle_menu_action(TopMenuAction::TransformAgain);
        // Two quarter turns: back to 10 wide, 20 tall.
        assert!((bounds(&app, 1).width() - 10.0).abs() < 1e-9);
        // Key = last selected (shape 1) stays; shape 2 moves to its left edge.
        app.set_selection([2, 1]);
        let key = bounds(&app, 1);
        app.handle_menu_action(TopMenuAction::AlignToKey(Alignment::Left));
        assert_eq!(bounds(&app, 1), key);
        assert!((bounds(&app, 2).x0 - key.x0).abs() < 1e-9);
    }

    #[test]
    fn shifted_shortcuts_are_not_taken_by_their_unshifted_twins() {
        let ctx = egui::Context::default();
        crate::framework::install_headless(&ctx).unwrap();
        let mut app = StencilApp::new(None);
        app.run_command(Command::ShapeAddRect {
            x: 3.0,
            y: 4.0,
            width: 12.0,
            height: 8.0,
        });
        assert!(app.engine.undo());
        let mut press = |key, modifiers| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    events: vec![egui::Event::Key {
                        key,
                        physical_key: Some(key),
                        pressed: true,
                        repeat: false,
                        modifiers,
                    }],
                    ..Default::default()
                },
                |ui| app.handle_keyboard_shortcuts(ui.ctx()),
            );
            output.textures_delta.clear();
        };
        let cmd_shift = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
        press(egui::Key::Z, cmd_shift);
        press(egui::Key::A, egui::Modifiers::COMMAND);
        press(egui::Key::A, cmd_shift);
        assert_eq!(app.engine.doc.shape_count(), 1, "Cmd+Shift+Z redoes");
        assert!(app.selected_shapes.is_empty(), "Cmd+Shift+A deselects");
    }

    #[test]
    fn command_a_selects_every_shape_on_the_canvas() {
        let ctx = egui::Context::default();
        crate::framework::install_headless(&ctx).unwrap();
        let mut app = StencilApp::new(None);
        for x in [3.0, 23.0, 43.0] {
            app.run_command(Command::ShapeAddRect {
                x,
                y: 4.0,
                width: 12.0,
                height: 8.0,
            });
        }
        app.set_selection([2]);
        let mut output = ctx.run_ui(
            egui::RawInput {
                events: vec![egui::Event::Key {
                    key: egui::Key::A,
                    physical_key: Some(egui::Key::A),
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::COMMAND,
                }],
                ..Default::default()
            },
            |ui| app.handle_keyboard_shortcuts(ui.ctx()),
        );
        output.textures_delta.clear();
        assert_eq!(app.selected_shapes, vec![1, 2, 3]);
        assert_eq!(app.selected_shape, Some(3));
    }

    #[test]
    fn f_and_c_queue_fit_and_center_without_command_modifiers() {
        for (key, expected) in [
            (egui::Key::F, CanvasViewCommand::Fit),
            (egui::Key::C, CanvasViewCommand::Center),
        ] {
            let ctx = egui::Context::default();
            crate::framework::install_headless(&ctx).unwrap();
            let mut app = StencilApp::new(None);
            let mut output = ctx.run_ui(
                egui::RawInput {
                    events: vec![egui::Event::Key {
                        key,
                        physical_key: Some(key),
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    }],
                    ..Default::default()
                },
                |ui| app.handle_keyboard_shortcuts(ui.ctx()),
            );
            output.textures_delta.clear();
            assert_eq!(app.pending_view_command, Some(expected));

            let mut view = stencilcraft_ui_egui::View {
                zoom: 2.5,
                pan_mm: egui::vec2(700.0, -300.0),
                ..Default::default()
            };
            let viewport =
                egui::Rect::from_min_size(egui::pos2(100.0, 60.0), egui::vec2(800.0, 500.0));
            apply_canvas_view_command(&mut view, expected, 600.0, 300.0, None, viewport);
            let center = view.world_to_screen(stencilcraft_geom::Point::new(300.0, 150.0));
            assert!((center - viewport.center()).length() < 1e-4);
            match expected {
                CanvasViewCommand::Fit => assert!(view.zoom < 2.5),
                _ => assert_eq!(view.zoom, 2.5),
            }
        }
    }

    #[test]
    fn resizing_the_canvas_refits_the_view() {
        let ctx = egui::Context::default();
        crate::framework::install_headless(&ctx).unwrap();
        let mut app = StencilApp::new(None);
        frame(&ctx, &mut app, vec![], |app, ui| app.canvas_body(ui));
        assert!(app.view_initialized);
        // A second frame on the same board keeps what the user set up.
        let steady_zoom = app.view.zoom;
        frame(&ctx, &mut app, vec![], |app, ui| app.canvas_body(ui));
        assert_eq!(app.view.zoom, steady_zoom);

        app.engine
            .run(Command::DocumentSetBoard {
                width_mm: 900.0,
                height_mm: 600.0,
            })
            .expect("set board");
        // A zoom that only made sense for the old 100 × 150 mm sheet.
        app.view.zoom = 6.0;
        frame(&ctx, &mut app, vec![], |app, ui| app.canvas_body(ui));
        assert_eq!(app.last_board, Some((900.0, 600.0)));
        assert!(
            app.view.zoom < 6.0,
            "a resized canvas must refit, zoom stayed {}",
            app.view.zoom
        );
        // Framed, not merely zoomed out: the far corner lands on screen.
        let corner = app
            .view
            .world_to_screen(stencilcraft_geom::Point::new(900.0, 600.0));
        assert!(
            corner.x > 0.0 && corner.y > 0.0,
            "board corner off screen: {corner:?}"
        );
    }

    #[test]
    fn wheel_zoom_keeps_the_point_under_the_pointer() {
        let ctx = egui::Context::default();
        crate::framework::install_headless(&ctx).unwrap();
        let mut app = StencilApp::new(None);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0));
        let pointer = egui::pos2(300.0, 250.0);
        let frame = |app: &mut StencilApp, events: Vec<egui::Event>, t: f64| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(t),
                    events,
                    ..Default::default()
                },
                |ui| app.canvas_body(ui),
            );
            output.textures_delta.clear();
        };
        for i in 0..3 {
            frame(
                &mut app,
                vec![egui::Event::PointerMoved(pointer)],
                f64::from(i) * 0.016,
            );
        }
        let before = app.view.screen_to_world(pointer.to_vec2());
        let zoom_before = app.view.zoom;
        let wheel = egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, 120.0),
            modifiers: egui::Modifiers::NONE,
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
        };
        frame(&mut app, vec![wheel], 0.064);
        for i in 0..40 {
            frame(&mut app, vec![], 0.08 + f64::from(i) * 0.016);
        }
        let after = app.view.screen_to_world(pointer.to_vec2());
        assert!(
            app.view.zoom > zoom_before * 1.05,
            "zoomed in: {zoom_before} -> {}",
            app.view.zoom
        );
        assert!(
            (after.x - before.x).abs() < 0.05 && (after.y - before.y).abs() < 0.05,
            "point under the pointer moved: {before:?} -> {after:?}"
        );
    }

    #[test]
    fn zoom_buttons_zoom_about_the_canvas_centre() {
        let ctx = egui::Context::default();
        crate::framework::install_headless(&ctx).unwrap();
        let mut app = StencilApp::new(None);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0));
        let frame = |app: &mut StencilApp| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| app.canvas_body(ui),
            );
            output.textures_delta.clear();
        };
        frame(&mut app);
        let centre = |app: &StencilApp| app.view.screen_to_world(screen.center().to_vec2());
        let start = centre(&app);
        let start_zoom = app.view.zoom;
        // The anchor is the canvas centre (inside the rulers, below the document tabs), some
        // px from the screen centre, so the world point there may move by those px at the new
        // zoom only.
        for factor in [1.2_f32; 5].into_iter().chain([1.0 / 1.2; 5]) {
            app.pending_zoom = Some(app.view.zoom * factor);
            frame(&mut app);
            let at = centre(&app);
            let slack = 60.0 / f64::from(app.view.zoom);
            assert!(
                (at.x - start.x).abs() < slack && (at.y - start.y).abs() < slack,
                "view centre drifted: {start:?} -> {at:?} at zoom {}",
                app.view.zoom
            );
        }
        let end = centre(&app);
        assert!((app.view.zoom - start_zoom).abs() < 1e-3);
        assert!((end.x - start.x).abs() < 0.01 && (end.y - start.y).abs() < 0.01);
    }

    fn shortcut_control(ui: &mut egui::Ui, text: Option<&mut String>) -> egui::Id {
        use craft_ui::contract::{Bind, Show as _};
        if let Some(text) = text {
            craft_ui::text::TextField::new("Name", Bind::bound(text))
                .show(ui)
                .response
                .id
        } else {
            craft_ui::buttons::Button::new("Control")
                .show(ui)
                .response
                .id
        }
    }

    #[test]
    fn canvas_view_shortcuts_are_ignored_while_text_input_is_wanted() {
        let ctx = egui::Context::default();
        crate::framework::install_headless(&ctx).unwrap();
        let mut app = StencilApp::new(None);
        let mut text = String::new();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            use craft_ui::runtime::focus::{self, FocusTarget};
            let id = shortcut_control(ui, Some(&mut text));
            focus::request(ui.ctx(), FocusTarget::Id(id));
        });
        output.textures_delta.clear();
        let mut output = ctx.run_ui(
            egui::RawInput {
                events: vec![egui::Event::Key {
                    key: egui::Key::F,
                    physical_key: Some(egui::Key::F),
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ui| {
                let id = shortcut_control(ui, Some(&mut text));
                assert!(craft_ui::runtime::focus::is_focused(ui.ctx(), id));
                app.handle_keyboard_shortcuts(ui.ctx());
            },
        );
        output.textures_delta.clear();
        assert_eq!(app.pending_view_command, None);
    }

    #[test]
    fn kerf_preview_cache_reuses_and_invalidates_by_document_content() {
        let mut app = StencilApp::new(None);
        assert!(app.update_kerf_preview_cache(&app.engine.doc.clone()));
        let first = app.kerf_preview_cache.as_ref().unwrap().preview.clone();
        let mut metadata_only_change = app.engine.doc.clone();
        metadata_only_change.board.width_mm += 10.0;
        metadata_only_change.layers[0].visible = false;
        assert!(!app.update_kerf_preview_cache(&metadata_only_change));
        let cached_preview = app
            .kerf_preview_cache
            .as_ref()
            .unwrap()
            .preview
            .as_ref()
            .unwrap();
        assert_eq!(cached_preview.board, metadata_only_change.board);
        assert!(!cached_preview.layers[0].visible);
        assert_eq!(
            cached_preview.layers[0].members,
            first.as_ref().unwrap().layers[0].members
        );
        assert!(!app.update_kerf_preview_cache(&app.engine.doc.clone()));

        app.run_command(Command::ShapeAddRect {
            x: 3.0,
            y: 4.0,
            width: 12.0,
            height: 8.0,
        });
        assert!(app.update_kerf_preview_cache(&app.engine.doc.clone()));
        let preview = app
            .kerf_preview_cache
            .as_ref()
            .unwrap()
            .preview
            .as_ref()
            .unwrap();
        assert_eq!(preview.shape_count(), 1);

        app.run_command(Command::KerfSet { width_mm: 2.0 });
        assert!(app.update_kerf_preview_cache(&app.engine.doc.clone()));
        let compensated = app
            .kerf_preview_cache
            .as_ref()
            .unwrap()
            .preview
            .as_ref()
            .unwrap();
        assert_ne!(
            compensated.get_shape(1).unwrap().path,
            app.engine.doc.get_shape(1).unwrap().path
        );
    }

    #[test]
    fn new_document_opens_a_tab_when_the_document_changed() {
        let mut app = StencilApp::new(None);
        app.run_command(Command::KerfSet { width_mm: 0.4 });
        let changed = app.engine.doc.clone();
        let first = app.tabs.active;
        let choice = new_doc::Choice {
            width_mm: 300.0,
            ..Default::default()
        };
        app.request_new_document(choice);
        assert_eq!(app.tabs.entries.len(), 2);
        assert_eq!(app.engine.doc.board.width_mm, 300.0);
        assert_eq!(app.engine.doc, app.saved_document);
        app.switch_tab(first);
        assert_eq!(
            app.engine.doc, changed,
            "the changed document waits in its tab"
        );
    }

    #[test]
    fn import_preferences_choose_fit_and_joining() {
        let mut app = StencilApp::new(None);
        let dxf = std::path::Path::new("/designs/part.DXF");
        let svg = std::path::Path::new("/designs/part.svg");
        let o = app.import_options_for(dxf);
        assert!(o.fit_to_page && o.join, "Silhouette's defaults");
        let board = &app.engine.doc.board;
        assert_eq!(o.page_mm, (board.width_mm, board.height_mm));
        assert!(
            !app.import_options_for(svg).fit_to_page,
            "only DXF fits the page"
        );
        app.prefs.dxf_fit_to_page = false;
        app.prefs.import_join_lines = false;
        let o = app.import_options_for(dxf);
        assert!(!o.fit_to_page && !o.join);
    }

    #[test]
    fn desktop_places_common_raster_artwork_without_changing_decoded_pixels() {
        let dir = std::env::temp_dir().join(format!(
            "sc-raster-artwork-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&dir).unwrap();
        let fixture = stencilcraft_raster::RgbaImage::from_fn(12, 8, |x, y| {
            craft_raster_codecs::common::Pixel(if x < 6 {
                [235, 140, 50, 255]
            } else if y < 4 {
                [35, 115, 175, 255]
            } else {
                [250, 250, 220, 255]
            })
        });
        let mut app = StencilApp::new(None);
        app.prefs.png_autotrace = false;
        for (index, extension) in ["png", "jpg", "jpeg", "bmp", "gif", "tif", "tiff", "webp"]
            .into_iter()
            .enumerate()
        {
            let name = format!("artwork.{extension}");
            let bytes = craft_raster_codecs::common::encode_for_path(&name, &fixture).unwrap();
            let decoded = stencilcraft_raster::decode(&bytes).unwrap();
            let path = dir.join(&name);
            std::fs::write(&path, bytes).unwrap();
            app.import_image(path);
            assert_eq!(app.engine.doc.images.len(), index + 1, "{extension}");
            let placed = app.engine.doc.images.last().unwrap();
            assert_eq!(placed.name, name);
            assert_eq!(app.selected_image, Some(placed.id));
            assert_eq!((placed.x_mm, placed.y_mm), (0.0, 0.0));
            assert!((placed.width_mm - 12.0 * 25.4 / 300.0).abs() < 1e-9);
            assert!((placed.height_mm - 8.0 * 25.4 / 300.0).abs() < 1e-9);
            assert_eq!(stencilcraft_raster::image_pixels(placed).unwrap(), decoded);
        }
        assert!(app.engine.undo());
        assert_eq!(app.engine.doc.images.len(), 7);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_failed_image_import_opens_a_dialog_and_keeps_the_status() {
        let dir = std::env::temp_dir().join(format!("sc-oversize-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // IHDR-only PNG: the decoder refuses the size from the header, before any chunk
        // scan or pixel allocation, so the test never builds 20 Mpx of image.
        fn png_header(width: u32, height: u32) -> Vec<u8> {
            let mut ihdr = Vec::from(*b"IHDR");
            ihdr.extend_from_slice(&width.to_be_bytes());
            ihdr.extend_from_slice(&height.to_be_bytes());
            ihdr.extend_from_slice(&[8, 0, 0, 0, 0]);
            let mut crc = 0xffff_ffffu32;
            for byte in &ihdr {
                crc ^= u32::from(*byte);
                for _ in 0..8 {
                    crc = if crc & 1 == 1 {
                        (crc >> 1) ^ 0xedb8_8320
                    } else {
                        crc >> 1
                    };
                }
            }
            let mut png = Vec::from(*b"\x89PNG\r\n\x1a\n");
            png.extend_from_slice(&((ihdr.len() - 4) as u32).to_be_bytes());
            png.extend_from_slice(&ihdr);
            png.extend_from_slice(&(!crc).to_be_bytes());
            png.extend_from_slice(&0u32.to_be_bytes());
            png.extend_from_slice(b"IEND");
            png.extend_from_slice(&0xae42_6082u32.to_be_bytes());
            png
        }
        let path = dir.join("oversize.png");
        std::fs::write(&path, png_header(5_000, 4_000)).unwrap();
        let mut app = StencilApp::new(None);
        app.import_image(path.clone());
        assert!(app.engine.doc.images.is_empty(), "nothing is placed");
        assert!(
            app.status.contains("oversize.png") && app.status.contains("limit exceeded"),
            "status: {}",
            app.status
        );
        let dialog = app.import_error.as_deref().unwrap_or_default();
        assert!(
            dialog.contains("oversize.png") && dialog.contains("limit exceeded"),
            "dialog: {dialog}"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn png_autotrace_cuts_round_transparency_only() {
        let dir = std::env::temp_dir().join(format!("sc-autotrace-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut clear = stencilcraft_raster::RgbaImage::from_pixel(
            40,
            40,
            craft_raster_codecs::common::Pixel([0, 0, 0, 0]),
        );
        for y in 10..30 {
            for x in 10..30 {
                clear.put_pixel(x, y, craft_raster_codecs::common::Pixel([250, 250, 0, 255]));
            }
        }
        let opaque = stencilcraft_raster::RgbaImage::from_pixel(
            40,
            40,
            craft_raster_codecs::common::Pixel([0, 0, 0, 255]),
        );
        let (clear_path, opaque_path) = (dir.join("clear.png"), dir.join("opaque.png"));
        for (img, path) in [(&clear, &clear_path), (&opaque, &opaque_path)] {
            let bytes = craft_raster_codecs::common::encode_for_path(
                path.to_string_lossy().into_owned(),
                img,
            )
            .unwrap();
            std::fs::write(path, bytes).unwrap();
        }
        let shapes = |app: &StencilApp| app.engine.doc.shapes().count();
        let mut app = StencilApp::new(None);
        app.import_image(opaque_path.clone());
        assert_eq!(app.engine.doc.images.len(), 1);
        assert_eq!(shapes(&app), 0, "an opaque PNG is only placed");
        app.import_image(clear_path.clone());
        assert_eq!(shapes(&app), 1, "a cut line round the opaque square");
        app.prefs.png_autotrace = false;
        app.import_image(clear_path);
        assert_eq!(shapes(&app), 1, "off: only placed");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn row_failure_reports_prior_sends_but_not_dry_runs() {
        for sent in [false, true] {
            let rows = [
                Ok(stencilcraft_engine::Effect::Hardware(
                    serde_json::json!({"sent":sent}),
                )),
                Err("disconnected".to_owned()),
            ];
            let error = super::run_cut_rows(&Default::default(), rows.into_iter()).unwrap_err();
            assert!(error.contains("disconnected"));
            assert_eq!(error.contains("1 row(s) already sent"), sent);
        }
    }

    #[test]
    fn unconfirmed_row_stops_the_queue_and_counts_the_unsent_rows() {
        use stencilcraft_engine::Effect;
        let mut sent = Vec::new();
        let rows = (0..4).map(|row| {
            sent.push(row);
            Ok(Effect::Hardware(serde_json::json!({"finished": row != 1})))
        });
        let Effect::Hardware(value) = super::run_cut_rows(&Default::default(), rows).unwrap()
        else {
            panic!("missing hardware report");
        };
        assert_eq!(sent, [0, 1]);
        assert_eq!(value["finished"], false);
        assert_eq!(value["unsent_rows"], 2);
    }

    #[test]
    fn cancelling_between_rows_keeps_the_last_confirmation_and_counts_skipped_rows() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use stencilcraft_engine::Effect;
        let cancel = AtomicBool::new(false);
        let mut sent = Vec::new();
        let rows = (0..4).map(|row| {
            sent.push(row);
            cancel.store(true, Ordering::Relaxed);
            Ok(Effect::Hardware(serde_json::json!({"finished": true})))
        });
        let Effect::Hardware(value) = super::run_cut_rows(&cancel, rows).unwrap() else {
            panic!("missing hardware report");
        };
        assert_eq!(sent, [0]);
        assert_eq!(value["finished"], true);
        assert_eq!(value["unsent_rows"], 3);

        // A queue already cancelled before its first job must never call the sender.
        let rows = (0..1).map(|row| {
            sent.push(row);
            Ok(Effect::Hardware(serde_json::json!({"finished": true})))
        });
        assert!(super::run_cut_rows(&cancel, rows).is_err());
        assert_eq!(sent, [0]);
    }

    #[test]
    fn send_tab_reports_the_failure_reason_and_skipped_rows() {
        use egui_kittest::Harness;
        let app = StencilApp::new(None);
        let reason = "Stopped waiting. Check the cutter before sending again.";
        let mut h = Harness::builder()
            .with_size([720.0, 1400.0])
            .with_context_setup(|ctx| crate::framework::install_headless(ctx).expect("runtime"))
            .build_ui_state(|ui, app: &mut StencilApp| app.send_tab(ui), app);
        // Let Send choose a supported connection before the simulated job starts.
        h.run();
        let app = h.state_mut();
        app.send.busy = true;
        *app.send.hardware_result.lock().unwrap() = Some(Ok(
            stencilcraft_engine::Effect::Hardware(serde_json::json!({
                "sent": true, "finished": false, "completion_error": reason, "unsent_rows": 3
            })),
        ));
        h.run();
        assert!(!h.state().send.busy);
        let lines = h.state().send.summary.as_ref().unwrap();
        assert!(lines.contains(&crate::i18n::t(reason)));
        assert!(lines.contains(&crate::i18n::fill(
            "Later rows not sent: {count}",
            &[("count", "3")],
        )));
    }

    #[test]
    fn a_sends_firmware_report_is_kept_for_the_machine_card() {
        let mut app = StencilApp::new(None);
        assert_eq!(
            app.note_firmware(&serde_json::json!({"sent": true, "bytes": 10})),
            None
        );
        assert_eq!(app.send.firmware, None);
        let reported = app.note_firmware(&serde_json::json!({"firmware": "  CAMEO 4 V1.10 \u{3}"}));
        assert_eq!(reported.as_deref(), Some("CAMEO 4 V1.10 \u{3}".trim()));
        assert!(app.send.firmware.is_some());
        let long = "x".repeat(500);
        app.note_firmware(&serde_json::json!({ "firmware": long }));
        assert_eq!(
            app.send.firmware.as_ref().map(String::len),
            Some(64),
            "capped"
        );
    }

    /// A rectangle saved in Silhouette Studio 5.0.556 (not committed: `STUDIO_SAMPLES` names
    /// the folder), 53.47 mm from the left and 51.19 mm from the top.
    #[test]
    fn silhouette_documents_open_upright_as_new_unsaved_documents() {
        let Some(path) = std::env::var("STUDIO_SAMPLES")
            .ok()
            .map(|d| std::path::Path::new(&d).join("r2.studio3"))
            .filter(|p| p.exists())
        else {
            return;
        };
        let mut app = StencilApp::new(None);
        app.open_document(&path.to_string_lossy());
        assert_eq!(app.engine.doc.shape_count(), 1, "{}", app.status);
        assert_eq!(
            app.open_path, None,
            "Save must not overwrite the Silhouette file"
        );
        let b = app
            .engine
            .doc
            .layers
            .iter()
            .enumerate()
            .find_map(|(i, _)| app.engine.doc.layer_bounds(i))
            .unwrap();
        assert!(
            (b.x0 - 53.467).abs() < 0.01 && (b.y0 - 51.191).abs() < 0.01,
            "y down: {b:?}"
        );
    }

    #[test]
    fn panel_modes_show_one_panel_or_stack_them() {
        let mut app = StencilApp::new(None);
        app.prefs.panel_mode = PanelMode::Single;
        app.show_panel(WorkspacePanel::Transform);
        app.show_panel(WorkspacePanel::Glyphs);
        let layout = app.workspace.layout();
        assert!(layout.contains(&WorkspacePanel::Glyphs));
        assert!(
            !layout.contains(&WorkspacePanel::Transform),
            "Single closes the others"
        );
        app.prefs.panel_mode = PanelMode::Multiple;
        app.show_panel(WorkspacePanel::PixScan);
        // A panel already present (Transform's tab group) moves under the last one too.
        app.show_panel(WorkspacePanel::Replicate);
        let layout = app.workspace.layout();
        assert!(layout.contains(&WorkspacePanel::Replicate));
        assert!(
            layout.contains(&WorkspacePanel::Glyphs) && layout.contains(&WorkspacePanel::PixScan),
            "Multiple keeps both"
        );
    }

    #[test]
    fn restoring_factory_defaults_keeps_the_persons_own_things() {
        let mut app = StencilApp::new(None);
        app.prefs.show_grid = false;
        app.prefs.select_after_zoom = false;
        app.prefs.spelling_words = vec!["Stencilcrafty".into()];
        app.recent_files = vec!["/designs/a.stencilcraft".into()];
        app.prefs.recent_files = app.recent_files.clone();
        app.restore_factory_defaults();
        assert!(
            app.prefs.show_grid && app.prefs.select_after_zoom,
            "settings reset"
        );
        assert_eq!(app.prefs.spelling_words, ["Stencilcrafty"]);
        assert_eq!(app.prefs.recent_files, ["/designs/a.stencilcraft"]);
    }

    #[test]
    fn recent_files_are_unique_most_recent_first_and_bounded() {
        let mut app = StencilApp::new(None);
        for index in 0..10 {
            app.record_recent_file(format!("/documents/design-{index}.stencilcraft"));
        }
        app.record_recent_file("/documents/design-5.stencilcraft".to_string());
        assert_eq!(app.recent_files.len(), 8);
        assert_eq!(
            app.recent_files.first().unwrap(),
            "/documents/design-5.stencilcraft"
        );

        assert_eq!(
            app.recent_files
                .iter()
                .filter(|path| path.as_str() == "/documents/design-5.stencilcraft")
                .count(),
            1
        );
    }

    #[test]
    fn recent_file_opens_document_and_updates_recent_order() {
        let mut app = StencilApp::new(None);
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/starter.stencilcraft")
            .to_string_lossy()
            .into_owned();
        app.record_recent_file(path.clone());
        app.open_document(&path);
        let expected = stencilcraft_doc::load_from(&path).unwrap();
        assert_eq!(app.engine.doc, expected);
        assert_eq!(app.open_path.as_deref(), Some(path.as_str()));
        let recent_path = std::fs::canonicalize(path)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert_eq!(app.recent_files.first(), Some(&recent_path));
    }

    #[test]
    fn opening_document_contents_keeps_existing_edits_without_claiming_a_path() {
        let mut app = StencilApp::new(None);
        app.run_command(Command::ShapeAddRect {
            x: 1.0,
            y: 2.0,
            width: 10.0,
            height: 20.0,
        });
        let existing_tab = app.tabs.active;
        let edited = app.engine.doc.clone();
        assert!(app.is_modified());

        let encoded = include_str!("../../../examples/starter.stencilcraft");
        let contents = stencilcraft_doc::Document::load_json(encoded).unwrap();
        assert!(app.install_opened_document(contents.clone(), None, None));

        assert_ne!(app.tabs.active, existing_tab);
        assert_eq!(app.engine.doc, contents);
        assert!(!app.is_modified());
        assert!(app.open_path.is_none());
        assert!(app.recent_files.is_empty());

        app.switch_tab(existing_tab);
        assert_eq!(app.engine.doc, edited);
        assert!(app.is_modified());
        assert!(app.engine.can_undo());
    }

    #[test]
    fn drag_box_follows_shift_and_alt_like_silhouette_studio() {
        use stencilcraft_geom::{Point, Rect};
        let start = Point::new(10.0, 10.0);
        let mods = |square, from_centre| DragMods {
            square,
            from_centre,
        };
        // Plain: the box between press and release, in any drag direction.
        assert_eq!(
            drag_box(start, Point::new(40.0, 20.0), mods(false, false)),
            Rect::new(10.0, 10.0, 40.0, 20.0)
        );
        assert_eq!(
            drag_box(start, Point::new(0.0, 0.0), mods(false, false)),
            Rect::new(0.0, 0.0, 10.0, 10.0)
        );
        // Shift: square, on the side the pointer is, sized by the longer drag.
        assert_eq!(
            drag_box(start, Point::new(40.0, 20.0), mods(true, false)),
            Rect::new(10.0, 10.0, 40.0, 40.0)
        );
        assert_eq!(
            drag_box(start, Point::new(-20.0, 15.0), mods(true, false)),
            Rect::new(-20.0, 10.0, 10.0, 40.0)
        );
        // Alt: the press point is the centre.
        assert_eq!(
            drag_box(start, Point::new(40.0, 20.0), mods(false, true)),
            Rect::new(-20.0, 0.0, 40.0, 20.0)
        );
        // Both: a square centred on the press point.
        assert_eq!(
            drag_box(start, Point::new(15.0, 30.0), mods(true, true)),
            Rect::new(-10.0, -10.0, 30.0, 30.0)
        );
    }

    #[test]
    fn line_tool_draws_an_open_two_point_line_and_shift_snaps_to_45_degrees() {
        use stencilcraft_geom::Point;
        let shift = DragMods {
            square: true,
            from_centre: false,
        };
        // Snapping keeps the length and picks the nearest 45° step.
        let snapped = line_end(Point::new(0.0, 0.0), Point::new(10.0, 1.0), shift);
        assert!(
            (snapped - Point::new(10.0499, 0.0)).hypot() < 1e-3,
            "{snapped:?}"
        );
        let diagonal = line_end(Point::new(0.0, 0.0), Point::new(10.0, 9.0), shift);
        assert!((diagonal.x - diagonal.y).abs() < 1e-9, "{diagonal:?}");
        assert_eq!(
            line_end(
                Point::new(0.0, 0.0),
                Point::new(10.0, 1.0),
                DragMods::default()
            ),
            Point::new(10.0, 1.0)
        );

        let mut app = StencilApp::new(None);
        app.active_tool = ActiveTool::Line;
        app.commit_dragged_shape(Point::new(5.0, 5.0), Point::new(45.0, 7.0), shift);
        let shape = app.engine.doc.get_shape(1).expect("line created");
        let elements = shape.path.elements();
        assert_eq!(
            elements.len(),
            2,
            "open: move + line, no close: {elements:?}"
        );
        assert_eq!(elements[0].end_point(), Some(Point::new(5.0, 5.0)));
        let end = elements[1].end_point().expect("line end");
        assert!(
            (end.y - 5.0).abs() < 1e-9,
            "Shift kept it horizontal: {end:?}"
        );
        assert_eq!(app.selected_shapes, vec![1], "the new line is selected");
        assert_eq!(app.active_tool, ActiveTool::Line, "the tool stays active");
        // A click without a drag draws nothing.
        app.commit_dragged_shape(Point::new(5.0, 5.0), Point::new(5.2, 5.2), shift);
        assert_eq!(app.engine.doc.shape_count(), 1);
    }

    #[test]
    fn shape_tool_options_shape_new_polygons_stars_and_rounded_rects() {
        use stencilcraft_geom::{Point, Shape};
        let knots = |app: &StencilApp, id| {
            let shape = app.engine.doc.get_shape(id).expect("shape");
            stencilcraft_ui_egui::bezpath_to_edit_subpaths(&shape.path)[0]
                .knots
                .len()
        };
        let mut app = StencilApp::new(None);
        // Silhouette's regular polygon starts with five sides.
        app.active_tool = ActiveTool::Polygon;
        app.commit_dragged_shape(
            Point::new(0.0, 0.0),
            Point::new(40.0, 40.0),
            DragMods::default(),
        );
        assert_eq!(knots(&app, 1), 5);
        app.panels.polygon_sides = 8.0;
        app.commit_dragged_shape(
            Point::new(0.0, 0.0),
            Point::new(40.0, 40.0),
            DragMods::default(),
        );
        assert_eq!(knots(&app, 2), 8);

        app.active_tool = ActiveTool::Star;
        app.panels.star_points = 6.0;
        app.panels.star_inner_pct = 30.0;
        app.commit_dragged_shape(
            Point::new(0.0, 0.0),
            Point::new(40.0, 40.0),
            DragMods::default(),
        );
        assert_eq!(knots(&app, 3), 12, "six points, six inner corners");

        // Out-of-range or non-finite settings are clamped, never trusted.
        app.panels.polygon_sides = f64::NAN;
        assert_eq!(app.panels.polygon_sides(), 3);
        app.panels.polygon_sides = 1e9;
        assert_eq!(app.panels.polygon_sides(), 64);
        app.panels.star_inner_pct = -4.0;
        assert!((app.panels.star_inner_ratio() - 0.05).abs() < 1e-12);

        // The corner radius is capped at half the shorter side.
        app.active_tool = ActiveTool::RoundedRect;
        app.panels.corner_radius_mm = 50.0;
        assert_eq!(app.panels.corner_radius(30.0, 10.0), 5.0);
        app.commit_dragged_shape(
            Point::new(0.0, 0.0),
            Point::new(30.0, 10.0),
            DragMods::default(),
        );
        let pill = app
            .engine
            .doc
            .get_shape(4)
            .expect("rounded rect")
            .path
            .bounding_box();
        assert!((pill.width() - 30.0).abs() < 1e-6 && (pill.height() - 10.0).abs() < 1e-6);
    }

    #[test]
    fn shift_dragged_ellipse_is_a_circle_and_alt_centres_it() {
        use stencilcraft_geom::{Point, Shape};
        let mut app = StencilApp::new(None);
        app.active_tool = ActiveTool::Ellipse;
        let both = DragMods {
            square: true,
            from_centre: true,
        };
        app.commit_dragged_shape(Point::new(50.0, 50.0), Point::new(70.0, 60.0), both);
        let shape = app.engine.doc.get_shape(1).expect("ellipse created");
        let bounds = shape.path.bounding_box();
        assert!((bounds.width() - 40.0).abs() < 1e-6, "{bounds:?}");
        assert!((bounds.height() - 40.0).abs() < 1e-6, "{bounds:?}");
        assert!(
            (bounds.center() - Point::new(50.0, 50.0)).hypot() < 1e-6,
            "{bounds:?}"
        );
    }

    #[test]
    fn delete_does_not_reach_the_selection_behind_an_import_error() {
        let mut app = StencilApp::new(None);
        app.run_command(Command::ShapeAddRect {
            x: 3.0,
            y: 4.0,
            width: 12.0,
            height: 8.0,
        });
        app.set_selection([1]);
        app.import_error = Some("Invalid image".into());
        press_key(&mut app, egui::Key::Delete, egui::Modifiers::NONE);
        assert_eq!(app.selected_shapes, vec![1]);
        assert!(app.engine.doc.get_shape(1).is_some());
    }

    #[test]
    fn delete_and_backspace_remove_selected_shapes() {
        for (key, send_mode) in [
            (egui::Key::Delete, false),
            (egui::Key::Backspace, false),
            (egui::Key::Delete, true),
            (egui::Key::Backspace, true),
        ] {
            let ctx = egui::Context::default();
            crate::framework::install_headless(&ctx).unwrap();
            let mut app = StencilApp::new(None);
            app.run_command(Command::ShapeAddRect {
                x: 3.0,
                y: 4.0,
                width: 12.0,
                height: 8.0,
            });
            app.set_selection([1]);
            app.send_mode = send_mode;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    events: vec![egui::Event::Key {
                        key,
                        physical_key: Some(key),
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    }],
                    ..Default::default()
                },
                |ui| app.handle_keyboard_shortcuts(ui.ctx()),
            );
            output.textures_delta.clear();
            assert_eq!(app.engine.doc.shape_count(), 0);
            assert!(app.selected_shapes.is_empty());
        }
    }

    #[test]
    fn replicate_shortcuts_make_silhouettes_presets() {
        let mut app = StencilApp::new(None);
        app.run_command(Command::ShapeAddRect {
            x: 10.0,
            y: 10.0,
            width: 20.0,
            height: 4.0,
        });
        app.select_latest_shape();
        let cmd_shift = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
        press_key(&mut app, egui::Key::ArrowRight, cmd_shift);
        assert_eq!(app.engine.doc.shapes().count(), 3, "Row of Three");
        let bounds =
            stencilcraft_ui_egui::selected_world_bounds(&app.engine.doc, &app.selected_shapes)
                .expect("bounds");
        assert!((bounds.width() - 60.0).abs() < 1e-6, "touching: {bounds:?}");
        app.select_latest_shape();
        press_key(&mut app, egui::Key::F3, cmd_shift);
        assert_eq!(app.engine.doc.shapes().count(), 6, "Rotate Three Copies");
        press_key(
            &mut app,
            egui::Key::ArrowLeft,
            egui::Modifiers::SHIFT | egui::Modifiers::ALT,
        );
        assert!(app.engine.doc.shapes().count() > 6, "Mirror Left");
    }

    fn press_key(app: &mut StencilApp, key: egui::Key, modifiers: egui::Modifiers) {
        let ctx = egui::Context::default();
        crate::framework::install_headless(&ctx).unwrap();
        let mut output = ctx.run_ui(
            egui::RawInput {
                events: vec![egui::Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed: true,
                    repeat: false,
                    modifiers,
                }],
                ..Default::default()
            },
            |ui| app.handle_keyboard_shortcuts(ui.ctx()),
        );
        output.textures_delta.clear();
    }

    #[test]
    fn delete_in_point_editing_leaves_the_shape_to_the_point_overlay() {
        // Regression: Delete/Backspace with points selected removed the whole shape.
        for key in [egui::Key::Delete, egui::Key::Backspace] {
            let mut app = StencilApp::new(None);
            app.run_command(Command::ShapeAddRect {
                x: 3.0,
                y: 4.0,
                width: 12.0,
                height: 8.0,
            });
            app.set_selection([1]);
            app.active_tool = ActiveTool::DirectSelect;
            app.path_selection =
                PathSelection::new(Some(1), vec![craft_draw::ui::pen::KnotRef::new(0, 0)], None);
            press_key(&mut app, key, egui::Modifiers::NONE);
            assert_eq!(app.engine.doc.shape_count(), 1, "{key:?} kept the shape");
            press_key(&mut app, egui::Key::Escape, egui::Modifiers::NONE);
            assert_eq!(app.selected_shapes, vec![1], "Esc left the shape selected");
        }
        // With no point selected, Delete still removes the selected shape.
        let mut app = StencilApp::new(None);
        app.run_command(Command::ShapeAddRect {
            x: 3.0,
            y: 4.0,
            width: 12.0,
            height: 8.0,
        });
        app.set_selection([1]);
        app.active_tool = ActiveTool::DirectSelect;
        press_key(&mut app, egui::Key::Delete, egui::Modifiers::NONE);
        assert_eq!(app.engine.doc.shape_count(), 0);
    }

    #[test]
    fn polyline_draft_keys_take_back_points_and_enter_keeps_the_path() {
        use click_draw::{ClickDraft, ClickKind};
        use stencilcraft_geom::Point;
        let mut app = StencilApp::new(None);
        app.active_tool = ActiveTool::Polyline;
        let mut draft = ClickDraft::new(ClickKind::Polyline);
        for (x, y) in [(0.0, 0.0), (20.0, 0.0), (20.0, 20.0)] {
            draft.click(Point::new(x, y), 1.0, false);
        }
        app.click_draft = Some(draft);
        press_key(&mut app, egui::Key::Backspace, egui::Modifiers::NONE);
        assert_eq!(app.click_draft.as_ref().map(|d| d.points.len()), Some(2));
        press_key(&mut app, egui::Key::Z, egui::Modifiers::COMMAND);
        assert_eq!(app.click_draft.as_ref().map(|d| d.points.len()), Some(1));
        assert_eq!(
            app.engine.doc.shape_count(),
            0,
            "undo stayed inside the draft"
        );
        // Down to nothing: the draft goes away and no shape is made.
        press_key(&mut app, egui::Key::Delete, egui::Modifiers::NONE);
        assert!(app.click_draft.is_none());

        let mut draft = ClickDraft::new(ClickKind::Curve);
        for (x, y) in [(0.0, 0.0), (20.0, 10.0), (40.0, 0.0)] {
            draft.click(Point::new(x, y), 1.0, false);
        }
        app.active_tool = ActiveTool::Curve;
        app.click_draft = Some(draft);
        press_key(&mut app, egui::Key::Escape, egui::Modifiers::NONE);
        assert!(app.click_draft.is_none());
        assert_eq!(
            app.engine.doc.shape_count(),
            1,
            "Esc keeps the curve, like the pen"
        );
        assert_eq!(app.selected_shapes, vec![1]);
    }

    #[test]
    fn arc_tool_enter_places_the_swept_arc_and_esc_drops_it() {
        use stencilcraft_geom::{Point, Shape};
        let mut app = StencilApp::new(None);
        app.active_tool = ActiveTool::Arc;
        let mut draft =
            arc_draw::ArcDraft::new(Point::new(50.0, 50.0), Point::new(70.0, 50.0)).expect("arc");
        draft.track(Point::new(50.0, 70.0), false);
        app.arc_draft = Some(draft);
        press_key(&mut app, egui::Key::Enter, egui::Modifiers::NONE);
        assert!(app.arc_draft.is_none());
        let shape = app.engine.doc.get_shape(1).expect("quarter arc placed");
        let bounds = shape.path.bounding_box();
        assert!((bounds.width() - 20.0).abs() < 0.01 && (bounds.height() - 20.0).abs() < 0.01);
        assert_eq!(app.active_tool, ActiveTool::Arc, "the tool stays active");

        app.arc_draft = Some(draft);
        press_key(&mut app, egui::Key::Escape, egui::Modifiers::NONE);
        assert!(app.arc_draft.is_none());
        assert_eq!(
            app.engine.doc.shape_count(),
            1,
            "Esc drops the unplaced arc"
        );
    }

    #[test]
    fn freehand_strokes_become_cut_paths_and_close_on_their_start() {
        use stencilcraft_geom::Point;
        let mut app = StencilApp::new(None);
        app.active_tool = ActiveTool::Freehand;
        let mut stroke = freehand::Stroke::default();
        for i in 0..=40 {
            let angle = f64::from(i) / 40.0 * std::f64::consts::TAU;
            stroke.push(
                Point::new(50.0 + 20.0 * angle.cos(), 50.0 + 20.0 * angle.sin()),
                0.1,
            );
        }
        app.commit_freehand(&stroke, false, 0.1);
        app.commit_freehand(&stroke, true, 0.1);
        for id in [1, 2] {
            let shape = app.engine.doc.get_shape(id).expect("freehand path");
            assert!(
                shape
                    .path
                    .elements()
                    .last()
                    .is_some_and(|e| e.end_point().is_none()),
                "a stroke ending on its start is closed"
            );
        }
        assert_eq!(app.selected_shapes, vec![2]);
        // A dot (one sample) makes nothing.
        let mut dot = freehand::Stroke::default();
        dot.push(Point::new(1.0, 1.0), 0.1);
        app.commit_freehand(&dot, false, 0.1);
        assert_eq!(app.engine.doc.shape_count(), 2);
    }

    #[test]
    fn delete_point_joins_neighbours_without_moving_them() {
        use stencilcraft_geom::Shape;
        let mut app = StencilApp::new(None);
        app.run_command(Command::ShapeAddRect {
            x: 0.0,
            y: 0.0,
            width: 20.0,
            height: 10.0,
        });
        app.set_selection([1]);
        app.active_tool = ActiveTool::DirectSelect;
        let before = stencilcraft_ui_egui::bezpath_to_edit_subpaths(
            &app.engine.doc.get_shape(1).expect("rect").path,
        );
        app.path_selection =
            PathSelection::new(Some(1), vec![craft_draw::ui::pen::KnotRef::new(0, 0)], None);
        app.handle_edit_action(panels::EditAction::DeleteNodes);
        let shape = app.engine.doc.get_shape(1).expect("triangle left");
        let after = stencilcraft_ui_egui::bezpath_to_edit_subpaths(&shape.path);
        assert_eq!(after[0].knots.len(), before[0].knots.len() - 1);
        assert_eq!(
            &after[0].knots[..],
            &before[0].knots[1..],
            "the rest are untouched"
        );
        assert!(shape.path.bounding_box().area() > 0.0);
    }

    #[test]
    fn knife_needs_a_selection_and_eraser_defaults_to_every_shape() {
        use stencilcraft_geom::Point;
        let mut app = StencilApp::new(None);
        app.run_command(Command::ShapeAddRect {
            x: 0.0,
            y: 0.0,
            width: 20.0,
            height: 10.0,
        });
        app.set_selection([]);
        app.knife_cut(Point::new(10.0, -5.0), Point::new(10.0, 15.0));
        assert_eq!(app.engine.doc.shape_count(), 1, "no selection, no cut");

        app.set_selection([1]);
        app.panels.knife_solid = true;
        app.knife_cut(Point::new(10.0, -5.0), Point::new(10.0, 15.0));
        assert_eq!(app.engine.doc.shape_count(), 2, "Solid: two closed halves");
        assert_eq!(app.selected_shapes.len(), 2, "the pieces are selected");

        // Nothing selected: a solid square brush across both halves trims each.
        app.set_selection([]);
        app.panels.eraser_round = false;
        app.panels.eraser_size_mm = 2.0;
        app.erase_stroke(&[Point::new(-5.0, 5.0), Point::new(25.0, 5.0)]);
        assert_eq!(app.engine.doc.shape_count(), 4, "each half split in two");
    }

    #[test]
    fn shortcuts_need_their_exact_modifiers() {
        // Regression: Shift+G picked the Polygon tool and Cmd+Shift+L opened Send (Cmd+L).
        let mut app = StencilApp::new(None);
        press_key(&mut app, egui::Key::G, egui::Modifiers::SHIFT);
        assert_eq!(app.active_tool, ActiveTool::Select, "Shift+G is not G");
        press_key(&mut app, egui::Key::G, egui::Modifiers::ALT);
        assert_eq!(app.active_tool, ActiveTool::Select, "Alt+G is not G");
        press_key(&mut app, egui::Key::G, egui::Modifiers::NONE);
        assert_eq!(app.active_tool, ActiveTool::Polygon);
        press_key(
            &mut app,
            egui::Key::L,
            egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
        );
        assert!(!app.send_mode, "Cmd+Shift+L is not Cmd+L");
        press_key(&mut app, egui::Key::L, egui::Modifiers::COMMAND);
        assert!(app.send_mode);
    }

    #[test]
    fn folding_a_snapped_drag_keeps_earlier_history() {
        // The fold undoes exactly the drag's moves: shapes created before it survive.
        let mut app = StencilApp::new(None);
        for x in [10.0, 60.0, 110.0] {
            app.run_command(Command::ShapeAddRect {
                x,
                y: 10.0,
                width: 20.0,
                height: 10.0,
            });
        }
        app.set_selection([1]);
        app.drag_origin =
            stencilcraft_ui_egui::selected_world_bounds(&app.engine.doc, &app.selected_shapes);
        for step in 1..=8 {
            app.drag_selection_to(1, egui::vec2(9.0 * step as f32, -5.0 * step as f32));
        }
        app.fold_drag_into_one_step();
        assert_eq!(app.engine.doc.shape_count(), 3);
        assert!(app.engine.undo(), "undo the drag");
        assert_eq!(app.engine.doc.shape_count(), 3, "only the move was undone");
    }

    #[test]
    fn dragging_a_shape_is_one_undo_step() {
        // Regression: every frame of a drag was its own undo step.
        let mut app = StencilApp::new(None);
        app.run_command(Command::ShapeAddRect {
            x: 10.0,
            y: 10.0,
            width: 20.0,
            height: 10.0,
        });
        app.set_selection([1]);
        app.engine.doc.snap = Default::default();
        app.drag_origin =
            stencilcraft_ui_egui::selected_world_bounds(&app.engine.doc, &app.selected_shapes);
        let start = app.drag_origin.expect("bounds");
        for step in 1..=5 {
            app.drag_selection_to(1, egui::vec2(10.0 * step as f32, 0.0));
        }
        assert!(app.drag_steps >= 2, "several moves were applied live");
        app.fold_drag_into_one_step();
        let moved =
            stencilcraft_ui_egui::selected_world_bounds(&app.engine.doc, &[1]).expect("moved");
        assert!(moved.x0 > start.x0 + 1.0);
        assert!(app.engine.undo());
        let back =
            stencilcraft_ui_egui::selected_world_bounds(&app.engine.doc, &[1]).expect("back");
        assert!(
            (back.x0 - start.x0).abs() < 1e-9,
            "one undo returns it: {back:?} vs {start:?}"
        );
        assert_eq!(
            app.engine.doc.shape_count(),
            1,
            "and the shape itself is still there"
        );
    }

    #[test]
    fn clipboard_nudge_arrange_and_center_follow_silhouette() {
        use stencilcraft_engine::document::{ArrangeOrder, PasteMode};
        let mut app = StencilApp::new(None);
        for x in [10.0, 40.0] {
            app.run_command(Command::ShapeAddRect {
                x,
                y: 10.0,
                width: 20.0,
                height: 10.0,
            });
        }
        let px = 1.0 / f64::from(app.view.zoom);
        let bounds = |app: &StencilApp, id| app.engine.doc.get_shape(id).unwrap().bounds().unwrap();
        app.set_selection([1]);
        press_key(&mut app, egui::Key::C, egui::Modifiers::COMMAND);
        press_key(&mut app, egui::Key::V, egui::Modifiers::COMMAND);
        assert_eq!(app.engine.doc.shape_count(), 3);
        let pasted = app.selected_shapes.clone();
        assert_eq!(pasted.len(), 1, "the paste is selected");
        let (a, b) = (bounds(&app, 1), bounds(&app, pasted[0]));
        assert!((b.x0 - a.x0 - 80.0 * px).abs() < 1e-6 && (b.y0 - a.y0 - 80.0 * px).abs() < 1e-6);
        // Paste in Front: exactly on top of the copied shape.
        press_key(&mut app, egui::Key::F, egui::Modifiers::COMMAND);
        let front = app.selected_shapes.clone();
        assert_eq!(bounds(&app, front[0]), a);

        // Arrow keys nudge by 2 px, Shift by 16 px.
        app.set_selection([1]);
        let pan_before_nudge = app.view.pan_mm;
        press_key(&mut app, egui::Key::ArrowRight, egui::Modifiers::NONE);
        assert!((bounds(&app, 1).x0 - (a.x0 + 2.0 * px)).abs() < 1e-6);
        assert_eq!(
            app.view.pan_mm, pan_before_nudge,
            "nudging a selection does not pan the canvas"
        );
        press_key(&mut app, egui::Key::ArrowDown, egui::Modifiers::SHIFT);
        assert!((bounds(&app, 1).y0 - (a.y0 + 16.0 * px)).abs() < 1e-6);

        // With nothing selected, arrow keys pan the canvas (40 px, Shift 160 px).
        app.set_selection([]);
        let pan0 = app.view.pan_mm;
        let zoom = app.view.zoom;
        press_key(&mut app, egui::Key::ArrowRight, egui::Modifiers::NONE);
        assert!((app.view.pan_mm.x - (pan0.x + 40.0 / zoom)).abs() < 1e-5);
        assert!((app.view.pan_mm.y - pan0.y).abs() < 1e-5);
        press_key(&mut app, egui::Key::ArrowDown, egui::Modifiers::SHIFT);
        assert!((app.view.pan_mm.y - (pan0.y + 160.0 / zoom)).abs() < 1e-5);
        press_key(&mut app, egui::Key::ArrowLeft, egui::Modifiers::NONE);
        assert!((app.view.pan_mm.x - pan0.x).abs() < 1e-5);
        press_key(&mut app, egui::Key::ArrowUp, egui::Modifiers::SHIFT);
        assert!((app.view.pan_mm.y - pan0.y).abs() < 1e-5);
        app.set_selection([1]);

        // Arrange: Bring to Front puts shape 1 last in drawing order.
        app.handle_menu_action(TopMenuAction::Arrange(ArrangeOrder::Front));
        let order: Vec<u64> = app.engine.doc.layers[0].members.clone();
        assert_eq!(order.last(), Some(&1), "{order:?}");

        // Center to Page works for one shape (it used to need two).
        app.handle_menu_action(TopMenuAction::CenterToPage);
        let board = &app.engine.doc.board;
        let centre = bounds(&app, 1).center();
        assert!((centre.x - board.width_mm / 2.0).abs() < 1e-6);
        assert!((centre.y - board.height_mm / 2.0).abs() < 1e-6);

        // Cut removes and keeps it for pasting.
        press_key(&mut app, egui::Key::X, egui::Modifiers::COMMAND);
        assert!(app.engine.doc.get_shape(1).is_none());
        app.clipboard_paste(PasteMode::InPlace);
        assert_eq!(app.selected_shapes.len(), 1);
    }

    #[test]
    fn clipboard_events_from_the_desktop_backend_copy_and_paste() {
        // Regression: the desktop backend sends Ctrl+C/V as Copy/Paste events, not keys, so
        // the clipboard did nothing in the real app.
        let ctx = egui::Context::default();
        crate::framework::install_headless(&ctx).unwrap();
        let mut app = StencilApp::new(None);
        app.run_command(Command::ShapeAddRect {
            x: 10.0,
            y: 10.0,
            width: 20.0,
            height: 10.0,
        });
        app.set_selection([1]);
        // The runtime leaves egui's clipboard events to the app while its canvas is the
        // window's document canvas (`framework::host_canvas`, which the canvas view declares
        // each pass); otherwise they stand for their chord. Each pass declares a canvas the way
        // the app's canvas view does, and a first pass registers it before any event arrives.
        let send = |app: &mut StencilApp, event: Option<egui::Event>| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    events: event.into_iter().collect(),
                    ..Default::default()
                },
                |ui| {
                    let response = ui.allocate_rect(
                        egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(200.0, 200.0)),
                        egui::Sense::click_and_drag(),
                    );
                    crate::framework::host_canvas(ui.ctx(), response.id);
                    app.handle_keyboard_shortcuts(ui.ctx());
                },
            );
            output.textures_delta.clear();
            output
        };
        send(&mut app, None);
        let output = send(&mut app, Some(egui::Event::Copy));
        let copied = output
            .platform_output
            .commands
            .iter()
            .any(|c| matches!(c, egui::OutputCommand::CopyText(text) if text.contains("<svg")));
        assert!(
            copied,
            "Copy puts the selection on the system clipboard as SVG"
        );
        send(&mut app, Some(egui::Event::Paste(String::new())));
        assert_eq!(app.engine.doc.shape_count(), 2, "Paste pastes the shapes");
        send(&mut app, Some(egui::Event::Cut));
        assert_eq!(
            app.engine.doc.shape_count(),
            1,
            "Cut removes the pasted copy"
        );
    }

    #[test]
    fn arrow_keys_pan_and_nudge_through_framework_runtime() {
        let ctx = egui::Context::default();
        crate::framework::install_headless(&ctx).expect("install runtime");
        let mut app = StencilApp::new(None);
        app.home.shown = false;
        app.run_command(Command::ShapeAddRect {
            x: 10.0,
            y: 10.0,
            width: 20.0,
            height: 10.0,
        });
        let screen_rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        let send_key = |app: &mut StencilApp, key: Option<(egui::Key, egui::Modifiers)>| {
            let mut bridge = std::mem::take(&mut app.command_bridge);
            crate::framework::before_input(&ctx, app.theme, &mut bridge, |_| {
                app.command_availability()
            });
            app.command_bridge = bridge;
            let events = key
                .into_iter()
                .map(|(k, modifiers)| egui::Event::Key {
                    key: k,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers,
                })
                .collect();
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen_rect),
                    events,
                    ..Default::default()
                },
                |ui| {
                    app.handle_keyboard_shortcuts(ui.ctx());
                    app.canvas_body(ui);
                },
            );
            output.textures_delta.clear();
        };
        // Register the framework `Canvas` on pass 1 before sending keys.
        send_key(&mut app, None);

        // With nothing selected, arrow keys routed via `CanvasSpace::take_nudge` pan the canvas.
        app.set_selection([]);
        let pan0 = app.view.pan_mm;
        let zoom = app.view.zoom;
        send_key(
            &mut app,
            Some((egui::Key::ArrowRight, egui::Modifiers::NONE)),
        );
        assert!(
            (app.view.pan_mm.x - (pan0.x + 40.0 / zoom)).abs() < 1e-5,
            "ArrowRight should pan right through craft-ui Canvas runtime"
        );
        send_key(
            &mut app,
            Some((egui::Key::ArrowDown, egui::Modifiers::SHIFT)),
        );
        assert!(
            (app.view.pan_mm.y - (pan0.y + 160.0 / zoom)).abs() < 1e-5,
            "Shift+ArrowDown should pan down through craft-ui Canvas runtime"
        );

        // With a shape selected, arrow keys nudge the selection instead of panning.
        app.set_selection([1]);
        // Render one pass so the selection box (`TransformBox`) is mounted, then press ArrowRight.
        send_key(&mut app, None);
        let pan_before = app.view.pan_mm;
        let x0_before = app.engine.doc.get_shape(1).unwrap().bounds().unwrap().x0;
        send_key(
            &mut app,
            Some((egui::Key::ArrowRight, egui::Modifiers::NONE)),
        );
        let x0_after = app.engine.doc.get_shape(1).unwrap().bounds().unwrap().x0;
        assert!(
            x0_after > x0_before,
            "ArrowRight with a selection should nudge the shape right ({x0_before} -> {x0_after})"
        );
        assert_eq!(app.view.pan_mm, pan_before);
    }

    #[test]
    fn a_selected_group_can_be_renamed_in_one_step() {
        let mut app = StencilApp::new(None);
        for x in [0.0, 30.0, 60.0] {
            app.run_command(Command::ShapeAddRect {
                x,
                y: 0.0,
                width: 20.0,
                height: 20.0,
            });
        }
        let ids: Vec<u64> = app.engine.doc.shapes().map(|s| s.id).collect();
        app.set_selection([ids[0], ids[1]]);
        assert!(
            app.selected_group().is_none(),
            "two loose shapes are no group"
        );
        app.handle_menu_action(TopMenuAction::Group);
        let group = app.selected_group().expect("the new group is selected");
        app.rename_group(group, "  Lettering  ");
        let name = |app: &StencilApp| {
            app.engine
                .doc
                .groups
                .iter()
                .find(|g| g.id == group)
                .map(|g| g.name.clone())
        };
        assert_eq!(name(&app).as_deref(), Some("Lettering"));
        assert_eq!(
            app.selected_group(),
            Some(group),
            "the group stays selected"
        );
        assert!(app.engine.undo());
        assert_eq!(name(&app).as_deref(), Some(""), "one undo step");
        app.set_selection([ids[2]]);
        assert!(app.selected_group().is_none());
    }

    #[test]
    fn a_turned_boxs_rotate_knob_is_a_box_part_not_empty_canvas() {
        // A press on a placed image's knob must not fall through to the canvas, which would
        // deselect the image: the knob sits outside its corners, along the turned top side.
        let view = stencilcraft_ui_egui::View::default();
        let (cx, cy, half_w, half_h) = (40.0_f64, 40.0_f64, 20.0_f64, 15.0_f64);
        let turn = 30.0_f64.to_radians();
        let at_corner = |dx: f64, dy: f64| {
            stencilcraft_geom::Point::new(
                cx + dx * turn.cos() - dy * turn.sin(),
                cy + dx * turn.sin() + dy * turn.cos(),
            )
        };
        let corners = [
            at_corner(-half_w, -half_h),
            at_corner(half_w, -half_h),
            at_corner(half_w, half_h),
            at_corner(-half_w, half_h),
        ];
        let screen = corners.map(|p| view.world_to_screen(p));
        let top_mid = screen[0].lerp(screen[1], 0.5);
        let centre = screen[0].lerp(screen[2], 0.5);
        let out = (top_mid - centre).normalized();
        assert!(
            over_box_parts(&view, corners, top_mid + out * (KNOB_REACH_PX / 2.0)),
            "the knob of a turned box"
        );
        assert!(
            !over_box_parts(&view, corners, centre),
            "the middle of the image is not a box part"
        );
    }

    #[test]
    fn box_handles_rotate_band_and_guides_are_hit() {
        let view = stencilcraft_ui_egui::View::default();
        let bounds = stencilcraft_geom::Rect::new(10.0, 10.0, 50.0, 40.0);
        let at = |x: f64, y: f64| view.world_to_screen(stencilcraft_geom::Point::new(x, y));
        assert!(
            over_selection_box_part(&view, bounds, at(50.0, 25.0)),
            "edge handle"
        );
        assert!(
            over_selection_box_part(&view, bounds, at(10.0, 10.0)),
            "corner"
        );
        // The rotate knob above the middle of the top side.
        let top_mid = at(30.0, 10.0);
        assert!(
            over_selection_box_part(&view, bounds, top_mid - egui::vec2(0.0, 30.0)),
            "rotate knob"
        );
        let corner = at(50.0, 40.0);
        assert!(
            !over_selection_box_part(&view, bounds, corner + egui::vec2(15.0, 12.0)),
            "the corner band no longer rotates"
        );
        assert!(
            !over_selection_box_part(&view, bounds, at(30.0, 25.0)),
            "inside"
        );
        let guides = [stencilcraft_doc::Guide {
            axis: stencilcraft_doc::GuideAxis::Vertical,
            position_mm: 30.0,
            locked: false,
        }];
        assert!(over_guide_line(&view, &guides, at(30.0, 80.0)));
        assert!(!over_guide_line(&view, &guides, at(60.0, 80.0)));
    }

    #[test]
    fn double_clicking_a_selected_shape_by_a_box_handle_edits_its_points() {
        // Regression: next to a box handle the canvas widget only hovers, and the double click
        // that enters point editing was lost.
        let ctx = egui::Context::default();
        crate::framework::install_headless(&ctx).unwrap();
        let mut app = StencilApp::new(None);
        app.run_command(Command::ShapeAddRect {
            x: 20.0,
            y: 20.0,
            width: 40.0,
            height: 30.0,
        });
        app.set_selection([1]);
        app.active_tool = ActiveTool::Select;
        let canvas: fn(&mut StencilApp, &mut egui::Ui) = |app, ui| app.canvas_body(ui);
        frame(&ctx, &mut app, vec![], canvas);
        frame(&ctx, &mut app, vec![], canvas);
        // On the left edge, at its handle.
        let at = app
            .view
            .world_to_screen(stencilcraft_geom::Point::new(20.0, 35.0));
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(&ctx, &mut app, vec![egui::Event::PointerMoved(at)], canvas);
        // A double click: the runtime hands one press a pass, so the passes are 50 ms apart
        // (the harness's usual half second is longer than a double click).
        for pressed in [true, false, true, false] {
            frame_after(&ctx, &mut app, vec![button(pressed)], canvas, 0.05);
        }
        frame(&ctx, &mut app, vec![], canvas);
        assert_eq!(app.active_tool, ActiveTool::DirectSelect);
    }

    #[test]
    fn dragging_a_selection_box_handle_resizes_in_one_step() {
        // Regression: a press on the box's handle went to the app's canvas widget, which
        // cleared the selection instead of resizing.
        let ctx = egui::Context::default();
        crate::framework::install_headless(&ctx).unwrap();
        let mut app = StencilApp::new(None);
        app.run_command(Command::ShapeAddRect {
            x: 20.0,
            y: 20.0,
            width: 40.0,
            height: 30.0,
        });
        app.set_selection([1]);
        app.active_tool = ActiveTool::Select;
        app.engine.doc.snap = Default::default();
        let canvas: fn(&mut StencilApp, &mut egui::Ui) = |app, ui| app.canvas_body(ui);
        frame(&ctx, &mut app, vec![], canvas);
        frame(&ctx, &mut app, vec![], canvas);
        let edge = app
            .view
            .world_to_screen(stencilcraft_geom::Point::new(60.0, 35.0));
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(
            &ctx,
            &mut app,
            vec![egui::Event::PointerMoved(edge)],
            canvas,
        );
        frame(&ctx, &mut app, vec![button(edge, true)], canvas);
        let mut at = edge;
        for _ in 0..4 {
            at += egui::vec2(15.0, 0.0);
            frame(&ctx, &mut app, vec![egui::Event::PointerMoved(at)], canvas);
        }
        frame(&ctx, &mut app, vec![button(at, false)], canvas);
        frame(&ctx, &mut app, vec![], canvas);
        assert_eq!(app.selected_shapes, vec![1], "the shape stays selected");
        let b = stencilcraft_ui_egui::selected_world_bounds(&app.engine.doc, &[1]).unwrap();
        assert!(b.width() > 41.0, "the box stretched the shape: {b:?}");
        assert!(app.engine.undo());
        let b = stencilcraft_ui_egui::selected_world_bounds(&app.engine.doc, &[1]).unwrap();
        assert!((b.width() - 40.0).abs() < 1e-6, "one undo step: {b:?}");
    }

    #[test]
    fn dragging_an_image_box_corner_scales_it_in_one_step() {
        // A picked image takes the same box as a shape: a corner handle scales it in
        // proportion, and the release is one undoable `image.set-bounds`.
        use craft_raster_codecs::common::{Pixel, Pixels};
        let ctx = egui::Context::default();
        crate::framework::install_headless(&ctx).unwrap();
        let mut app = StencilApp::new(None);
        let pixels = Pixels::from_pixel(600, 400, Pixel([200, 20, 20, 255]));
        let image = stencilcraft_raster::place(&pixels, "red", 300.0).expect("placed");
        app.place_image(image);
        let id = app.selected_image.expect("the placed image is picked");
        app.move_image(id, stencilcraft_geom::Vec2::new(40.0, 40.0));
        app.active_tool = ActiveTool::Select;
        app.engine.doc.snap = Default::default();
        let canvas: fn(&mut StencilApp, &mut egui::Ui) = |app, ui| app.canvas_body(ui);
        frame(&ctx, &mut app, vec![], canvas);
        frame(&ctx, &mut app, vec![], canvas);
        let before = app.engine.doc.get_image(id).expect("image").clone();
        let corner = app.view.world_to_screen(stencilcraft_geom::Point::new(
            before.x_mm + before.width_mm,
            before.y_mm + before.height_mm,
        ));
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(
            &ctx,
            &mut app,
            vec![egui::Event::PointerMoved(corner)],
            canvas,
        );
        frame(&ctx, &mut app, vec![button(corner, true)], canvas);
        let mut at = corner;
        for _ in 0..4 {
            at += egui::vec2(12.0, 12.0);
            frame(&ctx, &mut app, vec![egui::Event::PointerMoved(at)], canvas);
        }
        frame(&ctx, &mut app, vec![button(at, false)], canvas);
        frame(&ctx, &mut app, vec![], canvas);
        assert_eq!(app.selected_image, Some(id), "the image stays picked");
        let after = app.engine.doc.get_image(id).expect("image");
        assert!(
            after.width_mm > before.width_mm + 1.0,
            "the box scaled it: {after:?}"
        );
        let aspect = |image: &stencilcraft_doc::RasterImage| image.width_mm / image.height_mm;
        assert!(
            (aspect(after) - aspect(&before)).abs() < 1e-6,
            "a corner keeps the proportions"
        );
        assert!(app.engine.undo(), "a scale is one undo step");
        let undone = app.engine.doc.get_image(id).expect("image");
        assert!(
            (undone.width_mm - before.width_mm).abs() < 1e-6,
            "one undo restores the size: {undone:?}"
        );
    }

    #[test]
    fn a_turned_image_box_gives_back_its_placement() {
        // The box a picked image shows is the turned one; releasing it must give the same
        // placement back, not the corner the box happens to start at.
        let image = stencilcraft_doc::RasterImage {
            id: 1,
            name: "turned".to_string(),
            x_mm: 10.0,
            y_mm: 20.0,
            width_mm: 40.0,
            height_mm: 20.0,
            rotation_deg: 30.0,
            width_px: 4,
            height_px: 2,
            png_base64: "x".into(),
            original_png_base64: None,
        };
        let (x, y, width, height, deg) = image_from_quad(image.corners()).expect("a turned box");
        assert!((x - image.x_mm).abs() < 1e-6, "x {x}");
        assert!((y - image.y_mm).abs() < 1e-6, "y {y}");
        assert!((width - image.width_mm).abs() < 1e-6, "width {width}");
        assert!((height - image.height_mm).abs() < 1e-6, "height {height}");
        assert!((deg - image.rotation_deg).abs() < 1e-6, "turn {deg}");
    }

    #[test]
    fn zoom_returns_to_select_unless_the_preference_keeps_it() {
        let ctx = egui::Context::default();
        crate::framework::install_headless(&ctx).unwrap();
        let canvas: fn(&mut StencilApp, &mut egui::Ui) = |app, ui| app.canvas_body(ui);
        for keep in [false, true] {
            let mut app = StencilApp::new(None);
            app.prefs.select_after_zoom = !keep;
            app.active_tool = ActiveTool::Zoom;
            frame(&ctx, &mut app, vec![], canvas);
            frame(&ctx, &mut app, vec![], canvas);
            let at = app
                .view
                .world_to_screen(stencilcraft_geom::Point::new(40.0, 40.0));
            let zoom = app.view.zoom;
            let button = |pressed| egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            frame(&ctx, &mut app, vec![egui::Event::PointerMoved(at)], canvas);
            frame(&ctx, &mut app, vec![button(true)], canvas);
            frame(&ctx, &mut app, vec![button(false)], canvas);
            frame(&ctx, &mut app, vec![], canvas);
            assert!(app.view.zoom > zoom, "the click zoomed in");
            let expected = if keep {
                ActiveTool::Zoom
            } else {
                ActiveTool::Select
            };
            assert_eq!(app.active_tool, expected);
        }
    }

    #[test]
    fn dragging_a_point_of_a_selected_path_reshapes_it_in_one_step() {
        // Regression: in Direct Select a press on a node started the canvas's marquee, which
        // cleared the selection ("No selection") and left the rectangle as it was.
        let ctx = egui::Context::default();
        crate::framework::install_headless(&ctx).unwrap();
        let mut app = StencilApp::new(None);
        app.run_command(Command::ShapeAddRect {
            x: 20.0,
            y: 20.0,
            width: 40.0,
            height: 30.0,
        });
        app.set_selection([1]);
        app.active_tool = ActiveTool::DirectSelect;
        let canvas: fn(&mut StencilApp, &mut egui::Ui) = |app, ui| app.canvas_body(ui);
        frame(&ctx, &mut app, vec![], canvas);
        frame(&ctx, &mut app, vec![], canvas);
        let before = app.engine.doc.get_shape(1).unwrap().path.clone();
        let corner = app
            .view
            .world_to_screen(stencilcraft_geom::Point::new(20.0, 20.0));
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(
            &ctx,
            &mut app,
            vec![egui::Event::PointerMoved(corner)],
            canvas,
        );
        frame(&ctx, &mut app, vec![button(corner, true)], canvas);
        let mut at = corner;
        for _ in 0..4 {
            at += egui::vec2(10.0, 8.0);
            frame(&ctx, &mut app, vec![egui::Event::PointerMoved(at)], canvas);
            assert_eq!(
                app.selected_shapes,
                vec![1],
                "the dragged path stays selected"
            );
        }
        assert_eq!(
            app.engine.doc.get_shape(1).unwrap().path,
            before,
            "the drag previews; the document changes on release"
        );
        frame(&ctx, &mut app, vec![button(at, false)], canvas);
        frame(&ctx, &mut app, vec![], canvas);
        assert_eq!(app.selected_shapes, vec![1], "{}", app.status);
        assert_eq!(app.active_tool, ActiveTool::DirectSelect);
        let after = app.engine.doc.get_shape(1).unwrap().path.clone();
        assert_ne!(after, before, "the point moved and the path reshaped");
        assert!(app.engine.undo());
        assert_eq!(
            app.engine.doc.get_shape(1).unwrap().path,
            before,
            "one undo step"
        );
    }

    #[test]
    fn text_style_strips_offer_every_choice_by_its_whole_word() {
        // Justification and Direction are segmented strips again, at the default size (the
        // pin's small strip elided its words in the real app: "Ce…", "Horizo…").
        use egui::accesskit::Role;
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        crate::framework::install_headless(&ctx).unwrap();
        let mut app = StencilApp::new(None);
        let mut out = None;
        for pass in 0..3 {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1000.0, 800.0),
                    )),
                    time: Some(f64::from(pass) * 0.5),
                    ..Default::default()
                },
                |ui| {
                    ui.allocate_ui(egui::vec2(300.0, 800.0), |ui| {
                        ui.set_max_width(300.0);
                        app.text_style_panel(ui);
                    });
                },
            );
            output.textures_delta.clear();
            out = Some(output);
        }
        let out = out.unwrap();
        let tree = out.platform_output.accesskit_update.as_ref().unwrap();
        for label in [
            "Left",
            "Centre",
            "Right",
            "Justify",
            "Horizontal",
            "Vertical",
        ] {
            assert!(
                tree.nodes.iter().any(
                    |(_, node)| node.role() == Role::RadioButton && node.label() == Some(label)
                ),
                "missing segment {label}"
            );
        }
    }

    #[test]
    fn a_guide_drag_previews_its_updates_and_changes_the_document_once() {
        // Regression: one drag out of the left ruler added a guide per drag update (four).
        use craft_behavior::{Axis, EditEvent, EditEvents, GestureId, Mixed};
        use craft_ui::canvas::{Guide, GuideKey};
        let mut app = StencilApp::new(None);
        let initial = app.engine.doc.guides.len();
        let shown = |app: &StencilApp| {
            stencilcraft_ui_egui::canvas_guides(&app.engine.doc.guides, app.guide_preview)
        };
        let before =
            |app: &StencilApp| stencilcraft_ui_egui::canvas_guides(&app.engine.doc.guides, None);
        let with = |list: &[Guide], guide: Guide| {
            let mut list = list.to_vec();
            list.push(guide);
            list
        };
        let pass = |app: &mut StencilApp, event: EditEvent<Vec<Guide>>| {
            let mut events = EditEvents::new();
            events.push(event);
            let guides = before(app);
            app.apply_guide_edit(&guides, &events);
        };
        let id = GestureId::new(1);
        let start = before(&app);

        // Out of the left ruler: a vertical guide, under a key the control gives it.
        let new_key = GuideKey::new(1000);
        pass(
            &mut app,
            EditEvent::begin(id, Mixed::Same(start.clone()), "Guides".into(), None),
        );
        for x in [10.0, 20.0, 30.0, 40.0] {
            pass(
                &mut app,
                EditEvent::update(id, with(&start, Guide::new(new_key, Axis::Y, x))),
            );
            assert_eq!(
                app.engine.doc.guides.len(),
                initial,
                "an update only previews"
            );
            let previewed = shown(&app);
            assert!(
                previewed
                    .iter()
                    .any(|g| g.key == new_key && g.position == x),
                "the dragged guide follows the pointer: {previewed:?}"
            );
        }
        pass(
            &mut app,
            EditEvent::commit(
                id,
                Mixed::Same(start.clone()),
                with(&start, Guide::new(new_key, Axis::Y, 40.0)),
            ),
        );
        assert_eq!(
            app.engine.doc.guides.len(),
            initial + 1,
            "added once, on release"
        );
        assert_eq!(app.guide_preview, None);
        let added = app.engine.doc.guides.last().unwrap().clone();
        assert_eq!(added.axis, stencilcraft_doc::GuideAxis::Vertical);
        assert_eq!(added.position_mm, 40.0);
        assert!(app.engine.undo());
        assert_eq!(app.engine.doc.guides.len(), initial, "one undo step");
        assert!(app.engine.redo());

        // Dragging the guide moves it, once.
        let placed = before(&app);
        let key = placed.last().unwrap().key;
        let moved = |at: f64| {
            let mut list = placed.clone();
            if let Some(guide) = list.last_mut() {
                guide.position = at;
            }
            list
        };
        let id = id.next();
        pass(&mut app, EditEvent::update(id, moved(50.0)));
        pass(&mut app, EditEvent::update(id, moved(60.0)));
        assert_eq!(app.engine.doc.guides.last().unwrap().position_mm, 40.0);
        assert!(
            shown(&app)
                .iter()
                .any(|g| g.key == key && g.position == 60.0)
        );
        pass(
            &mut app,
            EditEvent::commit(id, Mixed::Same(placed.clone()), moved(60.0)),
        );
        assert_eq!(app.engine.doc.guides.len(), initial + 1);
        assert_eq!(app.engine.doc.guides.last().unwrap().position_mm, 60.0);
        assert!(app.engine.undo());
        assert_eq!(app.engine.doc.guides.last().unwrap().position_mm, 40.0);
        assert!(app.engine.redo());

        // Dropping it on a ruler removes it.
        let placed = before(&app);
        let gone: Vec<Guide> = placed.iter().filter(|g| g.key != key).cloned().collect();
        let id = id.next();
        pass(
            &mut app,
            EditEvent::commit(id, Mixed::Same(placed.clone()), gone),
        );
        assert_eq!(app.engine.doc.guides.len(), initial);
    }

    #[test]
    fn shortcuts_work_while_a_canvas_control_has_keyboard_focus() {
        // Regression: after dragging a selection handle the box kept keyboard focus and
        // Cmd+Z (every shortcut but Delete) did nothing.
        let ctx = egui::Context::default();
        crate::framework::install_headless(&ctx).unwrap();
        let mut app = StencilApp::new(None);
        app.run_command(Command::ShapeAddRect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        });
        let mut output = ctx.run_ui(
            egui::RawInput {
                events: vec![egui::Event::Key {
                    key: egui::Key::Z,
                    physical_key: Some(egui::Key::Z),
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::COMMAND,
                }],
                ..Default::default()
            },
            |ui| {
                ui.memory_mut(|m| m.request_focus(egui::Id::unique("selection-box")));
                assert!(ui.ctx().egui_wants_keyboard_input());
                app.handle_keyboard_shortcuts(ui.ctx());
            },
        );
        output.textures_delta.clear();
        assert_eq!(app.engine.doc.shape_count(), 0, "Cmd+Z undid the rectangle");
    }

    #[test]
    fn groups_select_as_one_object_and_ungroup_releases_compounds() {
        let mut app = StencilApp::new(None);
        for x in [0.0, 30.0, 60.0] {
            app.run_command(Command::ShapeAddRect {
                x,
                y: 0.0,
                width: 20.0,
                height: 10.0,
            });
        }
        app.set_selection([1, 2]);
        press_key(&mut app, egui::Key::G, egui::Modifiers::COMMAND);
        // Selecting either member selects the group.
        app.set_selection([2]);
        assert_eq!(app.selected_shapes, vec![1, 2]);
        app.set_selection([3]);
        assert_eq!(app.selected_shapes, vec![3], "loose shapes stay single");
        // A lone loose shape cannot be grouped.
        app.group_selection();
        assert_eq!(app.engine.doc.groups.len(), 1);

        app.set_selection([1]);
        press_key(
            &mut app,
            egui::Key::G,
            egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
        );
        assert!(app.engine.doc.groups.is_empty());
        assert_eq!(app.selected_shapes, vec![1, 2], "the parts stay selected");
        app.set_selection([1]);
        assert_eq!(app.selected_shapes, vec![1], "now separate objects");

        // Ungroup on a compound path releases it, as in Silhouette.
        app.set_selection([1, 3]);
        app.handle_edit_action(panels::EditAction::MakeCompound);
        let compound = app.selected_shapes.clone();
        assert_eq!(compound.len(), 1);
        app.ungroup_selection();
        assert_eq!(
            app.selected_shapes.len(),
            2,
            "released into its two contours"
        );
    }

    #[test]
    fn placed_images_select_move_and_delete_like_objects() {
        use craft_raster_codecs::common::{Pixel, Pixels};
        let mut app = StencilApp::new(None);
        // 600 × 400 px at Silhouette's 300 dpi: 2 × 1.333 in at the page's top left.
        let pixels = Pixels::from_pixel(600, 400, Pixel([200, 20, 20, 255]));
        let image = stencilcraft_raster::place(&pixels, "red", 300.0).expect("placed");
        app.place_image(image);
        let id = app.selected_image.expect("the placed image is picked");
        let placed = app.engine.doc.get_image(id).expect("image");
        assert!((placed.width_mm - 50.8).abs() < 1e-9 && placed.x_mm == 0.0 && placed.y_mm == 0.0);
        app.move_image(id, stencilcraft_geom::Vec2::new(10.0, 5.0));
        let moved = app.engine.doc.get_image(id).expect("image");
        assert_eq!((moved.x_mm, moved.y_mm), (10.0, 5.0));
        assert!(app.engine.undo(), "a move is one undo step");
        assert_eq!(app.engine.doc.get_image(id).map(|i| i.x_mm), Some(0.0));
        press_key(&mut app, egui::Key::Delete, egui::Modifiers::NONE);
        assert!(
            app.engine.doc.images.is_empty(),
            "Delete removes the picked image"
        );
        assert!(app.engine.undo());
        app.selected_image = Some(id);
        app.run_command(Command::ShapeAddRect {
            x: 0.0,
            y: 0.0,
            width: 5.0,
            height: 5.0,
        });
        let shape = app.engine.doc.layers[0].members[0];
        app.set_selection([shape]);
        assert_eq!(app.selected_image, None, "picking shapes drops the image");
    }

    #[test]
    fn select_all_and_a_marquee_take_placed_images() {
        use craft_raster_codecs::common::{Pixel, Pixels};
        let mut app = StencilApp::new(None);
        // 300 dpi: 60 px is 5.08 mm, 480 px is 40.64 mm.
        let mut image = |name: &str, side: u32| {
            let pixels = Pixels::from_pixel(side, side, Pixel([20, 200, 20, 255]));
            let placed = stencilcraft_raster::place(&pixels, name, 300.0).expect("placed");
            app.place_image(placed);
            app.selected_image.expect("the placed image is picked")
        };
        let small = image("small.png", 60);
        let big = image("big.png", 480);
        app.run_command(Command::ShapeAddRect {
            x: 30.0,
            y: 30.0,
            width: 2.0,
            height: 2.0,
        });
        let shape = app.engine.doc.layers[0].members[0];

        // Select All takes the shapes and every placed image together.
        app.select_all_shapes();
        assert_eq!(app.selected_shapes, vec![shape]);
        assert_eq!(app.selected_images, vec![small, big]);

        // A marquee round the small pieces takes both of them and only them.
        app.engine.doc.board.width_mm = 100.0;
        app.engine.doc.board.height_mm = 100.0;
        app.view = stencilcraft_ui_egui::View {
            zoom: 1.0,
            pan_mm: egui::Vec2::ZERO,
            quarter_turns: 0,
        };
        let ids = stencilcraft_ui_egui::select_image_ids_in_rect(
            &app.engine.doc,
            &app.view,
            egui::Rect::from_min_max(egui::pos2(-1.0, -1.0), egui::pos2(10.0, 10.0)),
            stencilcraft_ui_egui::SelectionMode::Contain,
        );
        let touching = stencilcraft_ui_egui::select_image_ids_in_rect(
            &app.engine.doc,
            &app.view,
            egui::Rect::from_min_max(egui::pos2(-1.0, -1.0), egui::pos2(10.0, 10.0)),
            stencilcraft_ui_egui::SelectionMode::Intersect,
        );
        assert_eq!(ids, vec![small], "the 40 mm image is not inside the box");
        assert_eq!(
            touching,
            vec![small, big],
            "a box that touches the big image takes it too"
        );
        let all = stencilcraft_ui_egui::select_image_ids_in_rect(
            &app.engine.doc,
            &app.view,
            egui::Rect::from_min_max(egui::pos2(-1.0, -1.0), egui::pos2(99.0, 99.0)),
            stencilcraft_ui_egui::SelectionMode::Contain,
        );
        assert_eq!(all, vec![small, big], "a box that holds them takes them");

        // Delete acts on the whole selection.
        press_key(&mut app, egui::Key::Delete, egui::Modifiers::NONE);
        assert!(app.engine.doc.images.is_empty());
        assert_eq!(app.engine.doc.shapes().count(), 0);
    }

    #[test]
    fn a_marquee_in_the_empty_corner_of_a_turned_image_does_not_take_it() {
        use craft_raster_codecs::common::{Pixel, Pixels};
        let mut app = StencilApp::new(None);
        app.engine.doc.board.width_mm = 100.0;
        app.engine.doc.board.height_mm = 100.0;
        app.view = stencilcraft_ui_egui::View {
            zoom: 1.0,
            pan_mm: egui::Vec2::ZERO,
            quarter_turns: 0,
        };
        let pixels = Pixels::from_pixel(120, 120, Pixel([20, 200, 20, 255]));
        let placed = stencilcraft_raster::place(&pixels, "p.png", 300.0).expect("placed");
        app.place_image(placed);
        let id = app.engine.doc.images[0].id;
        if let Some(image) = app.engine.doc.images.iter_mut().find(|i| i.id == id) {
            image.x_mm = 20.0;
            image.y_mm = 20.0;
            image.rotation_deg = 45.0;
        }
        let [a, b] = {
            let c = stencilcraft_ui_egui::image_corners(&app.engine.doc.images[0]);
            let min = |f: fn(&stencilcraft_geom::Point) -> f64| {
                c.iter().map(f).fold(f64::INFINITY, f64::min)
            };
            [min(|p| p.x), min(|p| p.y)]
        };
        let near_corner = egui::Rect::from_min_size(
            app.view
                .world_to_screen(stencilcraft_geom::Point::new(a + 0.2, b + 0.2)),
            egui::vec2(1.0, 1.0),
        );
        let empty = stencilcraft_ui_egui::select_image_ids_in_rect(
            &app.engine.doc,
            &app.view,
            near_corner,
            stencilcraft_ui_egui::SelectionMode::Intersect,
        );
        assert!(
            empty.is_empty(),
            "no pixel is under that corner of the bounds"
        );
        let [cx, cy] = {
            let c = stencilcraft_ui_egui::image_corners(&app.engine.doc.images[0]);
            [
                c.iter().map(|p| p.x).sum::<f64>() / 4.0,
                c.iter().map(|p| p.y).sum::<f64>() / 4.0,
            ]
        };
        let centre = egui::Rect::from_center_size(
            app.view
                .world_to_screen(stencilcraft_geom::Point::new(cx, cy)),
            egui::vec2(2.0, 2.0),
        );
        let hit = stencilcraft_ui_egui::select_image_ids_in_rect(
            &app.engine.doc,
            &app.view,
            centre,
            stencilcraft_ui_egui::SelectionMode::Intersect,
        );
        assert_eq!(hit, vec![id]);
        // A lasso that goes round the image and comes back near its start still takes it.
        let ring: Vec<egui::Pos2> = [
            (-5.0, -5.0),
            (130.0, -5.0),
            (130.0, 130.0),
            (-5.0, 130.0),
            (-4.0, -4.0),
        ]
        .iter()
        .map(|(x, y)| egui::pos2(*x, *y))
        .collect();
        let inside = stencilcraft_ui_egui::select_image_ids_in_lasso(
            &app.engine.doc,
            &app.view,
            &ring,
            stencilcraft_ui_egui::SelectionMode::Contain,
        );
        assert_eq!(inside, vec![id]);
    }

    #[test]
    fn selection_state_follows_deselect_delete_and_undo() {
        use craft_raster_codecs::common::{Pixel, Pixels};
        let mut app = StencilApp::new(None);
        let pixels = Pixels::from_pixel(60, 60, Pixel([20, 200, 20, 255]));
        for name in ["a.png", "b.png"] {
            let placed = stencilcraft_raster::place(&pixels, name, 300.0).expect("placed");
            app.place_image(placed);
        }
        app.run_command(Command::ShapeAddRect {
            x: 30.0,
            y: 30.0,
            width: 2.0,
            height: 2.0,
        });
        app.select_all_shapes();
        assert_eq!(app.selected_images.len(), 2);
        // Deselect then Delete removes nothing.
        app.set_selection([]);
        assert!(app.selected_images.is_empty());
        press_key(&mut app, egui::Key::Delete, egui::Modifiers::NONE);
        assert_eq!(app.engine.doc.images.len(), 2);
        // Delete of a mixed pick is one undo step; an undone image leaves no stale id behind.
        app.select_all_shapes();
        press_key(&mut app, egui::Key::Delete, egui::Modifiers::NONE);
        assert!(app.engine.doc.images.is_empty());
        assert!(app.engine.undo());
        assert_eq!(app.engine.doc.images.len(), 2);
        assert_eq!(app.engine.doc.shapes().count(), 1);
        app.select_all_shapes();
        let gone = app.selected_images[0];
        app.engine.doc.images.retain(|image| image.id != gone);
        app.retain_valid_selection();
        assert!(!app.selected_images.contains(&gone));
        assert_eq!(app.selected_images.len(), 1);
    }

    #[test]
    fn pen_keys_belong_to_the_draft_while_drawing() {
        // Regression: Esc discarded an unfinished pen path, Delete removed selected shapes
        // and Cmd+Z undid the previous document command instead of the last anchor.
        let mut app = StencilApp::new(None);
        app.run_command(Command::ShapeAddRect {
            x: 3.0,
            y: 4.0,
            width: 12.0,
            height: 8.0,
        });
        app.set_selection([1]);
        app.active_tool = ActiveTool::Pen;
        app.pen_draft = Some(EditSubpath::new(
            vec![
                craft_draw::ui::pen::Knot::corner(stencilcraft_geom::Point::new(0.0, 0.0)),
                craft_draw::ui::pen::Knot::corner(stencilcraft_geom::Point::new(10.0, 0.0)),
            ],
            false,
        ));
        press_key(&mut app, egui::Key::Delete, egui::Modifiers::NONE);
        press_key(&mut app, egui::Key::Escape, egui::Modifiers::NONE);
        assert_eq!(app.engine.doc.shape_count(), 1, "the rectangle survived");
        assert!(
            app.pen_draft.is_some(),
            "Esc is left for the pen to end the path"
        );
        press_key(&mut app, egui::Key::Z, egui::Modifiers::COMMAND);
        assert!(app.pen_undo_requested, "Cmd+Z goes to the draft");
        assert_eq!(
            app.engine.doc.shape_count(),
            1,
            "the document was not undone"
        );
    }

    #[test]
    fn delete_preserves_text_input_but_works_with_button_focus() {
        for text_focus in [true, false] {
            let ctx = egui::Context::default();
            crate::framework::install_headless(&ctx).unwrap();
            let mut app = StencilApp::new(None);
            app.run_command(Command::ShapeAddRect {
                x: 3.0,
                y: 4.0,
                width: 12.0,
                height: 8.0,
            });
            app.set_selection([1]);
            let mut text = String::from("abc");
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                use craft_ui::runtime::focus::{self, FocusTarget};
                let id = shortcut_control(ui, text_focus.then_some(&mut text));
                focus::request(ui.ctx(), FocusTarget::Id(id));
            });
            output.textures_delta.clear();
            let mut output = ctx.run_ui(
                egui::RawInput {
                    events: vec![egui::Event::Key {
                        key: egui::Key::Delete,
                        physical_key: Some(egui::Key::Delete),
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    }],
                    ..Default::default()
                },
                |ui| {
                    app.handle_keyboard_shortcuts(ui.ctx());
                    let id = shortcut_control(ui, text_focus.then_some(&mut text));
                    assert!(craft_ui::runtime::focus::is_focused(ui.ctx(), id));
                },
            );
            output.textures_delta.clear();
            assert_eq!(app.engine.doc.shape_count(), usize::from(text_focus));
        }
    }

    /// One pass `step` seconds after the last (`frame` steps half a second).
    fn frame_after(
        ctx: &egui::Context,
        app: &mut StencilApp,
        events: Vec<egui::Event>,
        panel: fn(&mut StencilApp, &mut egui::Ui),
        step: f64,
    ) -> egui::FullOutput {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 800.0),
                )),
                events,
                time: Some(ctx.input(|input| input.time) + step),
                ..Default::default()
            },
            |ui| panel(app, ui),
        );
        output.textures_delta.clear();
        output
    }

    fn frame(
        ctx: &egui::Context,
        app: &mut StencilApp,
        events: Vec<egui::Event>,
        panel: fn(&mut StencilApp, &mut egui::Ui),
    ) -> egui::FullOutput {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 800.0),
                )),
                events,
                // Half a second a pass: separate clicks at one spot stay separate clicks, not a
                // double click that opens and closes a list again.
                time: Some(ctx.input(|input| input.time) + 0.5),
                ..Default::default()
            },
            |ui| panel(app, ui),
        );
        output.textures_delta.clear();
        output
    }

    /// The bounds of the control named `label`. The pin's `Text` is an AccessKit `Label` node,
    /// so a heading drawn above a control with the same name ("Material" over the Material
    /// select) shares its name: the control is the named node that is not a plain label.
    fn node_rect(output: &egui::FullOutput, label: &str) -> egui::Rect {
        let tree = output.platform_output.accesskit_update.as_ref().unwrap();
        // A control named by a visible word label (`PropertyRow::word`) has no label of its own:
        // it is `labelled_by` the label's node.
        let named = |node: &egui::accesskit::Node| {
            node.label() == Some(label) || node.value() == Some(label)
        };
        let label_ids: Vec<_> = tree
            .nodes
            .iter()
            .filter(|(_, node)| named(node))
            .map(|(id, _)| *id)
            .collect();
        let named_control = |node: &egui::accesskit::Node| {
            node.label() == Some(label) && node.role() != egui::accesskit::Role::Label
        };
        let node = tree
            .nodes
            .iter()
            .find(|(_, node)| named_control(node))
            .or_else(|| {
                tree.nodes
                    .iter()
                    .find(|(_, node)| node.labelled_by().iter().any(|id| label_ids.contains(id)))
            })
            .or_else(|| {
                tree.nodes
                    .iter()
                    .find(|(_, node)| node.label() == Some(label))
            })
            .unwrap_or_else(|| panic!("missing node {label}"));
        let bounds = node.1.bounds().unwrap();
        egui::Rect::from_min_max(
            egui::pos2(bounds.x0 as f32, bounds.y0 as f32),
            egui::pos2(bounds.x1 as f32, bounds.y1 as f32),
        )
    }

    fn node_center(output: &egui::FullOutput, label: &str) -> egui::Pos2 {
        node_rect(output, label).center()
    }

    fn click(
        ctx: &egui::Context,
        app: &mut StencilApp,
        panel: fn(&mut StencilApp, &mut egui::Ui),
        pos: egui::Pos2,
    ) {
        frame(ctx, app, vec![egui::Event::PointerMoved(pos)], panel);
        for pressed in [true, false] {
            frame(
                ctx,
                app,
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }],
                panel,
            );
        }
    }

    fn key(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    #[test]
    fn shortcut_consumption_preserves_other_chords_and_releases() {
        let ctx = egui::Context::default();
        let plain = key(egui::Key::G, egui::Modifiers::NONE);
        let shifted = key(egui::Key::G, egui::Modifiers::SHIFT);
        let mut release = plain.clone();
        if let egui::Event::Key { pressed, .. } = &mut release {
            *pressed = false;
        }
        let mut output = ctx.run_ui(
            egui::RawInput {
                events: vec![plain, shifted, release.clone()],
                ..Default::default()
            },
            |_| {
                assert!(take_shortcut(&ctx, Mods::NONE, Key::G));
                assert!(!take_shortcut(&ctx, Mods::NONE, Key::G));
                assert!(take_shortcut(&ctx, Mods::SHIFT, Key::G));
                assert!(ctx.input(|input| input.events.contains(&release)));
            },
        );
        output.textures_delta.clear();
    }

    #[test]
    fn shared_kerf_slider_and_inspector_field_edit_the_document() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        crate::framework::install_headless(&ctx).unwrap();
        let mut app = StencilApp::new(None);
        app.engine
            .run(Command::ShapeAddRect {
                x: 0.0,
                y: 0.0,
                width: 5.0,
                height: 5.0,
            })
            .unwrap();
        app.set_selection([1]);
        let out = frame(&ctx, &mut app, vec![], StencilApp::inspector);
        let pos = node_center(&out, "Kerf");
        click(&ctx, &mut app, StencilApp::inspector, pos);
        assert!(app.engine.doc.kerf.width_mm > 0.0);
        assert!(app.engine.undo());
        assert_eq!(app.engine.doc.kerf.width_mm, 0.0);
        let out = frame(&ctx, &mut app, vec![], StencilApp::inspector);
        let pos = node_center(&out, "X");
        click(&ctx, &mut app, StencilApp::inspector, pos);
        frame(
            &ctx,
            &mut app,
            vec![
                key(egui::Key::A, egui::Modifiers::COMMAND),
                egui::Event::Text("12".into()),
            ],
            StencilApp::inspector,
        );
        frame(
            &ctx,
            &mut app,
            vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
            StencilApp::inspector,
        );
        assert_eq!(
            app.engine.doc.get_shape(1).unwrap().bounds().unwrap().x0,
            12.0
        );
    }

    #[test]
    fn kerf_drag_cancel_preserves_history_and_commit_is_one_undo_step() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        crate::framework::install_headless(&ctx).unwrap();
        let mut app = StencilApp::new(None);
        app.engine.run(Command::KerfSet { width_mm: 0.2 }).unwrap();
        let out = frame(&ctx, &mut app, vec![], StencilApp::inspector);
        let start = node_center(&out, "Kerf");
        let end = start + egui::vec2(35.0, 0.0);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(
            &ctx,
            &mut app,
            vec![egui::Event::PointerMoved(start), button(start, true)],
            StencilApp::inspector,
        );
        // The pin's slider begins the edit on the pass the press passes the slop and proposes
        // the value from the next pass: the pointer held at `end` for one more pass.
        for _ in 0..2 {
            frame(
                &ctx,
                &mut app,
                vec![egui::Event::PointerMoved(end)],
                StencilApp::inspector,
            );
        }
        assert!(app.kerf_draft.is_some_and(|value| value != 0.2));
        assert_eq!(app.engine.doc.kerf.width_mm, 0.2);
        frame(
            &ctx,
            &mut app,
            vec![key(egui::Key::Escape, egui::Modifiers::NONE)],
            StencilApp::inspector,
        );
        assert_eq!(app.kerf_draft, None);
        frame(
            &ctx,
            &mut app,
            vec![button(end, false)],
            StencilApp::inspector,
        );
        assert_eq!(app.engine.doc.kerf.width_mm, 0.2);
        assert!(app.engine.undo());
        assert_eq!(app.engine.doc.kerf.width_mm, 0.0);
        assert!(app.engine.redo());
        assert_eq!(app.engine.doc.kerf.width_mm, 0.2);
        frame(
            &ctx,
            &mut app,
            vec![egui::Event::PointerMoved(start), button(start, true)],
            StencilApp::inspector,
        );
        frame(
            &ctx,
            &mut app,
            vec![egui::Event::PointerMoved(end)],
            StencilApp::inspector,
        );
        let final_pos = end + egui::vec2(15.0, 0.0);
        frame(
            &ctx,
            &mut app,
            vec![egui::Event::PointerMoved(final_pos)],
            StencilApp::inspector,
        );
        frame(
            &ctx,
            &mut app,
            vec![button(final_pos, false)],
            StencilApp::inspector,
        );
        let committed = app.engine.doc.kerf.width_mm;
        assert_ne!(committed, 0.2);
        assert!(app.engine.undo());
        assert_eq!(app.engine.doc.kerf.width_mm, 0.2);
        assert!(app.engine.redo());
        assert_eq!(app.engine.doc.kerf.width_mm, committed);
    }

    #[cfg(any(
        all(
            feature = "usb",
            not(any(target_arch = "wasm32", target_os = "freebsd"))
        ),
        all(feature = "bluetooth", any(target_os = "linux", target_os = "macos"))
    ))]
    #[test]
    fn pressure_slider_drag_cancel_restores_value() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        crate::framework::install_headless(&ctx).unwrap();
        let mut app = StencilApp::new(None);
        let out = frame(&ctx, &mut app, vec![], StencilApp::send_tab);
        let start = node_center(&out, "Pressure");
        let end = start + egui::vec2(35.0, 0.0);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(
            &ctx,
            &mut app,
            vec![egui::Event::PointerMoved(start), button(start, true)],
            StencilApp::send_tab,
        );
        // The pin's slider begins the edit on the pass the press passes the slop and proposes
        // the value from the next pass: the pointer held at `end` for one more pass.
        for _ in 0..2 {
            frame(
                &ctx,
                &mut app,
                vec![egui::Event::PointerMoved(end)],
                StencilApp::send_tab,
            );
        }
        assert_ne!(app.send.pressure_override, 10);
        frame(
            &ctx,
            &mut app,
            vec![key(egui::Key::Escape, egui::Modifiers::NONE)],
            StencilApp::send_tab,
        );
        assert_eq!(app.send.pressure_override, 10);
        frame(
            &ctx,
            &mut app,
            vec![button(end, false)],
            StencilApp::send_tab,
        );
        assert_eq!(app.send.pressure_override, 10);
    }

    #[test]
    fn the_cutter_and_material_are_remembered() {
        let mut app = StencilApp::new(None);
        app.send.model = stencilcraft_machine::Model::Cameo5.id();
        app.send.media_index = 3;
        app.mat = stencilcraft_machine::Mat::Cameo12x24;
        app.remember_machine_prefs();
        let saved = app.prefs.clone();
        let mut next = StencilApp::new(None);
        next.prefs = saved;
        next.restore_machine_prefs();
        assert_eq!(next.send.model, stencilcraft_machine::Model::Cameo5.id());
        assert_eq!(next.send.media_index, 3);
        assert_eq!(next.mat, stencilcraft_machine::Mat::Cameo12x24);
        next.prefs.machine_model = Some("no-such-cutter".into());
        next.restore_machine_prefs();
        assert_eq!(next.send.model, stencilcraft_machine::Model::Cameo5.id());
    }

    #[test]
    fn drawing_snaps_to_the_grid_when_snap_to_grid_is_on() {
        let mut app = StencilApp::new(None);
        let off = stencilcraft_geom::Point::new(10.4, 19.7);
        assert_eq!(
            app.snap_world_point(off),
            off,
            "no snapping by default for the grid"
        );
        app.handle_menu_action(TopMenuAction::ToggleSnapGrid);
        let snapped = app.snap_world_point(off);
        assert!(
            (snapped.x - 10.0).abs() < 1e-9 && (snapped.y - 20.0).abs() < 1e-9,
            "{snapped:?}"
        );
    }

    #[test]
    fn a_nudge_keeps_its_step_and_leaves_no_smart_guides() {
        use craft_behavior::kurbo::Affine;
        let mut app = StencilApp::new(None);
        app.handle_menu_action(TopMenuAction::ToggleSnapGrid);
        let bounds = stencilcraft_geom::Rect::new(0.0, 0.0, 20.0, 10.0);
        // 9.7 mm right would snap to the 10 mm grid line if moves snapped.
        let nudge = Affine::translate((9.7, 0.0));
        app.snap_lines = vec![(
            stencilcraft_geom::Point::new(0.0, 0.0),
            stencilcraft_geom::Point::new(1.0, 0.0),
        )];
        assert_eq!(app.snap_box_scale(bounds, nudge), nudge);
        assert!(app.snap_lines.is_empty(), "no guide is left behind");
    }

    #[test]
    fn resizing_snaps_edges_and_ctrl_suspends_snapping() {
        use craft_behavior::kurbo::Affine;
        let mut app = StencilApp::new(None);
        app.handle_menu_action(TopMenuAction::ToggleSnapGrid);
        let bounds = stencilcraft_geom::Rect::new(0.0, 0.0, 20.0, 10.0);
        // Stretch the right edge to 29.7: it snaps to the 30 mm grid line.
        let stretch = Affine::new([29.7 / 20.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
        let snapped = app
            .snap_box_scale(bounds, stretch)
            .transform_rect_bbox(bounds);
        assert!((snapped.x1 - 30.0).abs() < 1e-9, "{snapped:?}");
        assert!(
            (snapped.y1 - 10.0).abs() < 1e-9,
            "height unchanged: {snapped:?}"
        );
        // A proportional corner resize keeps its proportions.
        let corner = Affine::scale(1.49);
        let snapped = app
            .snap_box_scale(bounds, corner)
            .transform_rect_bbox(bounds);
        assert!(
            (snapped.width() / snapped.height() - 2.0).abs() < 1e-9,
            "{snapped:?}"
        );
        assert!((snapped.x1 - 30.0).abs() < 1e-9, "{snapped:?}");
        // Rotations pass through.
        let turn = Affine::rotate(0.3);
        assert_eq!(app.snap_box_scale(bounds, turn), turn);
        // Holding Ctrl suspends snapping.
        app.snap_suspended = true;
        let free = app
            .snap_box_scale(bounds, stretch)
            .transform_rect_bbox(bounds);
        assert!((free.x1 - 29.7).abs() < 1e-9, "{free:?}");
        let off = stencilcraft_geom::Point::new(10.4, 19.7);
        assert_eq!(app.snap_world_point(off), off);
    }

    #[test]
    fn smart_snap_only_within_media_keeps_off_page_points_free() {
        let mut app = StencilApp::new(None);
        app.engine.doc.snap.grid = false;
        app.engine.doc.snap.objects = true;
        // Just right of the 100 mm page edge: the page edge is a smart-snap target.
        let off = stencilcraft_geom::Point::new(101.0, 75.0);
        let snapped = app.snap_world_point(off);
        assert!(
            (snapped.x - 100.0).abs() < 1e-9,
            "snaps to the page edge: {snapped:?}"
        );
        app.prefs.snap_within_media = true;
        assert_eq!(
            app.snap_world_point(off),
            off,
            "off the media nothing smart snaps"
        );
        let on = stencilcraft_geom::Point::new(99.0, 75.0);
        assert!(
            (app.snap_world_point(on).x - 100.0).abs() < 1e-9,
            "on the media it does"
        );
    }

    #[test]
    fn dragged_nodes_snap_but_not_to_their_own_shape() {
        let mut app = StencilApp::new(None);
        app.run_command(Command::ShapeAddRect {
            x: 0.0,
            y: 0.0,
            width: 20.0,
            height: 20.0,
        });
        let off = stencilcraft_geom::Point::new(40.4, 39.6);
        assert_eq!(
            snap_point_in(&app.engine.doc, off, &[], false),
            off,
            "snapping off"
        );
        app.handle_menu_action(TopMenuAction::ToggleSnapGrid);
        let snapped = snap_point_in(&app.engine.doc, off, &[1], false);
        assert!(
            (snapped.x - 40.0).abs() < 1e-9 && (snapped.y - 40.0).abs() < 1e-9,
            "{snapped:?}"
        );
    }

    #[test]
    fn type_menu_outlines_and_letters_and_next_object_steps_the_stack() {
        let mut app = StencilApp::new(None);
        app.text_family = stencilcraft_engine::text::SINGLE_LINE_FAMILY.to_string();
        app.begin_text_at(stencilcraft_geom::Point::new(20.0, 40.0));
        app.text_insert("Hi");
        let text = app.text_session.as_ref().and_then(|s| s.id).expect("text");
        app.end_text_session();
        app.set_selection([text]);
        app.handle_menu_action(TopMenuAction::TextUngroupLetters);
        assert_eq!(app.selected_shapes.len(), 2, "one text per letter");
        assert!(app.selected_text_ids().count() == 2);
        app.handle_menu_action(TopMenuAction::TextToOutlines);
        assert_eq!(app.selected_shapes.len(), 2);
        assert_eq!(
            app.selected_text_ids().count(),
            0,
            "outlines are plain paths"
        );
        assert!(
            app.engine
                .doc
                .get_shape(text)
                .is_none_or(|s| s.text.is_none())
        );

        // Three stacked rectangles: Next Object Above/Below walk the stack and stop at its ends.
        let mut app = StencilApp::new(None);
        for x in [0.0, 5.0, 10.0] {
            app.run_command(Command::ShapeAddRect {
                x,
                y: 0.0,
                width: 20.0,
                height: 20.0,
            });
        }
        let ids: Vec<u64> = app.engine.doc.layers[0].members.clone();
        app.set_selection([ids[0]]);
        app.handle_menu_action(TopMenuAction::SelectNextObject { above: true });
        assert_eq!(app.selected_shapes, vec![ids[1]]);
        app.handle_menu_action(TopMenuAction::SelectNextObject { above: true });
        app.handle_menu_action(TopMenuAction::SelectNextObject { above: true });
        assert_eq!(app.selected_shapes, vec![ids[2]], "stays at the top");
        app.handle_menu_action(TopMenuAction::SelectNextObject { above: false });
        assert_eq!(app.selected_shapes, vec![ids[1]]);
    }

    /// Feed raw events through the keyboard handler, as one frame.
    fn type_events(app: &mut StencilApp, events: Vec<egui::Event>) {
        let ctx = egui::Context::default();
        crate::framework::install_headless(&ctx).unwrap();
        let mut output = ctx.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| app.handle_keyboard_shortcuts(ui.ctx()),
        );
        output.textures_delta.clear();
    }

    #[test]
    fn text_is_typed_on_the_canvas_one_undo_step_per_key() {
        let mut app = StencilApp::new(None);
        assert_eq!(app.text_size, 72.0, "Silhouette's default size");
        app.text_family = stencilcraft_engine::text::SINGLE_LINE_FAMILY.to_string();
        app.text_size = 24.0;
        app.begin_text_at(stencilcraft_geom::Point::new(30.0, 50.0));
        assert!(
            app.engine.doc.shapes().next().is_none(),
            "nothing until a letter"
        );
        // Letters type; "t" and "r" must not switch tools while typing.
        type_events(&mut app, vec![egui::Event::Text("Hext".into())]);
        type_events(
            &mut app,
            vec![key(egui::Key::Backspace, egui::Modifiers::NONE)],
        );
        type_events(
            &mut app,
            vec![key(egui::Key::ArrowLeft, egui::Modifiers::NONE)],
        );
        type_events(
            &mut app,
            vec![key(egui::Key::Backspace, egui::Modifiers::NONE)],
        );
        type_events(&mut app, vec![egui::Event::Text("llo r".into())]);
        type_events(&mut app, vec![key(egui::Key::End, egui::Modifiers::NONE)]);
        type_events(&mut app, vec![key(egui::Key::Enter, egui::Modifiers::NONE)]);
        type_events(&mut app, vec![egui::Event::Text("t".into())]);
        assert_eq!(app.active_tool, ActiveTool::Text);
        assert_eq!(app.session_text(), "Hllo rx\nt");
        let id = app
            .text_session
            .as_ref()
            .and_then(|s| s.id)
            .expect("text shape");
        let shape = app.engine.doc.get_shape(id).expect("shape");
        let spec = shape.text.as_deref().expect("live text");
        assert_eq!((spec.size, spec.x, spec.y), (24.0, 30.0, 50.0));
        assert_eq!(
            stencilcraft_engine::document::style_of_shape(&app.engine.doc, id),
            CutStyle::Engrave,
            "single-line text is drawn"
        );
        // Cmd+Z takes back the last key and keeps typing.
        type_events(&mut app, vec![key(egui::Key::Z, egui::Modifiers::COMMAND)]);
        assert_eq!(app.session_text(), "Hllo rx\n");
        assert!(app.text_session.is_some());
        // Esc ends typing and returns to the Select tool with nothing selected.
        type_events(
            &mut app,
            vec![key(egui::Key::Escape, egui::Modifiers::NONE)],
        );
        assert!(app.text_session.is_none());
        assert_eq!(app.active_tool, ActiveTool::Select);
        assert!(app.selected_shapes.is_empty());
        // Edit Selected Text picks it up again; deleting every letter removes the shape.
        app.set_selection([id]);
        app.handle_menu_action(TopMenuAction::EditText);
        assert_eq!(app.text_session.as_ref().and_then(|s| s.id), Some(id));
        for _ in 0..12 {
            app.text_erase(false);
        }
        assert!(app.engine.doc.get_shape(id).is_none());
        let saved = app.engine.doc.save_json().expect("saves");
        assert!(stencilcraft_doc::Document::load_json(&saved).is_ok());
    }

    #[test]
    fn text_style_changes_the_text_being_typed() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        crate::framework::install_headless(&ctx).unwrap();
        let mut app = StencilApp::new(None);
        app.text_family = stencilcraft_engine::text::SINGLE_LINE_FAMILY.to_string();
        app.begin_text_at(stencilcraft_geom::Point::new(10.0, 40.0));
        app.text_insert("AV");
        let id = app.text_session.as_ref().and_then(|s| s.id).expect("text");
        frame(&ctx, &mut app, vec![], StencilApp::text_style_panel);
        assert_eq!(app.text_style.char_pct, 100.0);
        // The panel shows the text's own style: Character Spacing on Silhouette's scale.
        let edit = stencilcraft_engine::text::TextEdit {
            id,
            size: Some(36.0),
            letter_spacing: Some(text_tool::letter_spacing_for(200.0)),
            ..Default::default()
        };
        app.engine.run(Command::TextEdit(edit)).expect("edit");
        frame(&ctx, &mut app, vec![], StencilApp::text_style_panel);
        assert!((app.text_style.char_pct - 200.0).abs() < 1e-9);
        assert_eq!(app.text_size, 36.0);
    }

    #[test]
    fn edit_text_requires_live_text_and_invalid_font_is_reported() {
        let mut app = StencilApp::new(None);
        app.handle_menu_action(TopMenuAction::EditText);
        assert!(app.text_session.is_none());
        assert!(app.status.contains("select a live text"));
        app.text_family = "StencilCraft font that does not exist".to_string();
        app.begin_text_at(stencilcraft_geom::Point::new(10.0, 10.0));
        app.text_insert("Hello");
        assert!(app.engine.doc.shapes().next().is_none());
        assert!(app.status.contains("not installed"), "{}", app.status);
    }

    #[cfg(any(
        all(
            feature = "usb",
            not(any(target_arch = "wasm32", target_os = "freebsd"))
        ),
        all(feature = "bluetooth", any(target_os = "linux", target_os = "macos"))
    ))]
    #[test]
    fn shared_send_sliders_accept_input() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        crate::framework::install_headless(&ctx).unwrap();
        let mut app = StencilApp::new(None);
        let out = frame(&ctx, &mut app, vec![], StencilApp::send_tab);
        click(
            &ctx,
            &mut app,
            StencilApp::send_tab,
            node_center(&out, "Pressure"),
        );
        assert_ne!(app.send.pressure_override, 10);
        let out = frame(&ctx, &mut app, vec![], StencilApp::send_tab);
        click(
            &ctx,
            &mut app,
            StencilApp::send_tab,
            node_center(&out, "Speed"),
        );
        assert_ne!(app.send.speed_override, 5);
    }

    #[test]
    fn inspector_and_layers_panels_draw_with_lists_in_a_scrolling_panel() {
        // Regression: lists inside a scrolling panel need natural height or capped rows, or the
        // framework's collection check panicked.
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        crate::framework::install_headless(&ctx).unwrap();
        let mut app = StencilApp::new(None);
        for x in [0.0, 30.0] {
            app.run_command(Command::ShapeAddRect {
                x,
                y: 0.0,
                width: 20.0,
                height: 20.0,
            });
        }
        app.set_selection([1]);
        for _ in 0..3 {
            frame(&ctx, &mut app, vec![], StencilApp::inspector_panel);
            frame(&ctx, &mut app, vec![], StencilApp::inspector);
            frame(&ctx, &mut app, vec![], StencilApp::layers_panel);
        }
    }

    #[test]
    fn native_geometry_panel_scroll_reaches_and_selects_the_last_object() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        crate::framework::install_headless(&ctx).unwrap();
        let mut app = StencilApp::new(None);
        for x in 0..40 {
            app.run_command(Command::ShapeAddRect {
                x: f64::from(x),
                y: 0.0,
                width: 1.0,
                height: 1.0,
            });
        }
        app.set_selection([]);
        // The unassigned shapes sit under a Layer 0 row that starts collapsed.
        app.open_geo_groups
            .insert(stencilcraft_ui_egui::layers::UNASSIGNED_GROUP);
        let last = app.engine.doc.shapes().last().unwrap().id;
        let label = format!("#{last}");
        for _ in 0..3 {
            frame(&ctx, &mut app, vec![], StencilApp::geometry_panel);
        }
        // Move over the panel body, then scroll its native scroll region far enough to reach
        // the last row. Click the real row rather than setting the selection directly.
        frame(
            &ctx,
            &mut app,
            vec![egui::Event::PointerMoved(egui::pos2(500.0, 400.0))],
            StencilApp::geometry_panel,
        );
        for _ in 0..20 {
            frame(
                &ctx,
                &mut app,
                vec![egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, -120.0),
                    modifiers: egui::Modifiers::NONE,
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Unknown,
                }],
                StencilApp::geometry_panel,
            );
        }
        for _ in 0..3 {
            frame(&ctx, &mut app, vec![], StencilApp::geometry_panel);
        }
        let output = frame(&ctx, &mut app, vec![], StencilApp::geometry_panel);
        let row = node_rect(&output, &label);
        assert!(
            row.top() >= 0.0 && row.bottom() <= 800.0,
            "the last row scrolls into view: {row:?}"
        );
        let at = row.center();
        click(&ctx, &mut app, StencilApp::geometry_panel, at);
        assert_eq!(app.selected_shapes, vec![last]);
    }

    #[test]
    fn shared_zoom_slider_changes_the_canvas_view() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        crate::framework::install_headless(&ctx).unwrap();
        let mut app = StencilApp::new(None);
        frame(&ctx, &mut app, vec![], StencilApp::canvas_body);
        let old_zoom = app.view.zoom;
        let out = frame(&ctx, &mut app, vec![], StencilApp::status_bar);
        // The slider takes the value a screen reader sets (the pin's `Slider` reads AccessKit's
        // SetValue as its set-value intent): 400 % on the slider's node.
        use egui::accesskit::{Action, ActionData, ActionRequest, Role, TreeId};
        let tree = out.platform_output.accesskit_update.as_ref().unwrap();
        let (slider, _) = tree
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some("Zoom") && node.role() == Role::Slider)
            .unwrap();
        let set = egui::Event::AccessKitActionRequest(ActionRequest {
            action: Action::SetValue,
            target_tree: TreeId::ROOT,
            target_node: *slider,
            data: Some(ActionData::NumericValue(400.0)),
        });
        frame(&ctx, &mut app, vec![set], StencilApp::status_bar);
        assert!(app.pending_zoom.is_some());
        assert_eq!(app.pending_zoom, Some(4.0), "400 % is a zoom of 4");
        frame(&ctx, &mut app, vec![], StencilApp::canvas_body);
        assert_ne!(app.view.zoom, old_zoom);
        assert!(app.pending_zoom.is_none());
    }

    #[cfg(any(
        all(
            feature = "usb",
            not(any(target_arch = "wasm32", target_os = "freebsd"))
        ),
        all(feature = "bluetooth", any(target_os = "linux", target_os = "macos"))
    ))]
    #[test]
    fn material_selection_updates_overrides_and_cancel_restores_selection() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        crate::framework::install_headless(&ctx).unwrap();
        let mut app = StencilApp::new(None);
        let initial = app.send.media_index;
        assert!(initial + 1 < stencilcraft_machine::MEDIA_PRESETS.len());
        let out = frame(&ctx, &mut app, vec![], StencilApp::send_tab);
        click(
            &ctx,
            &mut app,
            StencilApp::send_tab,
            node_center(&out, "Material"),
        );
        frame(
            &ctx,
            &mut app,
            vec![key(egui::Key::ArrowDown, egui::Modifiers::NONE)],
            StencilApp::send_tab,
        );
        frame(&ctx, &mut app, vec![], StencilApp::send_tab);
        assert_eq!(app.send.media_index, initial + 1);
        frame(
            &ctx,
            &mut app,
            vec![key(egui::Key::Escape, egui::Modifiers::NONE)],
            StencilApp::send_tab,
        );
        assert_eq!(app.send.media_index, initial);
        frame(&ctx, &mut app, vec![], StencilApp::send_tab);
        let out = frame(&ctx, &mut app, vec![], StencilApp::send_tab);
        click(
            &ctx,
            &mut app,
            StencilApp::send_tab,
            node_center(&out, "Material"),
        );
        frame(
            &ctx,
            &mut app,
            vec![key(egui::Key::ArrowDown, egui::Modifiers::NONE)],
            StencilApp::send_tab,
        );
        frame(&ctx, &mut app, vec![], StencilApp::send_tab);
        frame(
            &ctx,
            &mut app,
            vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
            StencilApp::send_tab,
        );
        frame(&ctx, &mut app, vec![], StencilApp::send_tab);
        let media = &stencilcraft_machine::MEDIA_PRESETS[initial + 1];
        assert_eq!(app.send.media_index, initial + 1);
        assert_eq!(app.send.pressure_override, media.pressure.unwrap_or(10));
        assert_eq!(app.send.speed_override, media.speed.unwrap_or(5));
    }

    #[cfg(any(
        all(
            feature = "usb",
            not(any(target_arch = "wasm32", target_os = "freebsd"))
        ),
        all(feature = "bluetooth", any(target_os = "linux", target_os = "macos"))
    ))]
    #[test]
    fn material_selection_changes_encoded_dry_run_commands() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        crate::framework::install_headless(&ctx).unwrap();
        let mut app = StencilApp::new(None);
        app.engine
            .run(Command::ShapeAddRect {
                x: 2.0,
                y: 3.0,
                width: 5.0,
                height: 4.0,
            })
            .unwrap();
        let out = frame(&ctx, &mut app, vec![], StencilApp::send_tab);
        click(
            &ctx,
            &mut app,
            StencilApp::send_tab,
            node_center(&out, "Encode dry run"),
        );
        let initial = app.send.summary.clone().unwrap();
        assert!(initial.iter().any(|line| line == "FX10,1"));
        assert!(initial.iter().any(|line| line == "!5,1"));
        assert!(initial.iter().any(|line| line.starts_with('D')));

        let out = frame(&ctx, &mut app, vec![], StencilApp::send_tab);
        click(
            &ctx,
            &mut app,
            StencilApp::send_tab,
            node_center(&out, "Material"),
        );
        frame(
            &ctx,
            &mut app,
            vec![key(egui::Key::ArrowDown, egui::Modifiers::NONE)],
            StencilApp::send_tab,
        );
        frame(&ctx, &mut app, vec![], StencilApp::send_tab);
        frame(
            &ctx,
            &mut app,
            vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
            StencilApp::send_tab,
        );
        frame(&ctx, &mut app, vec![], StencilApp::send_tab);
        assert_eq!(
            stencilcraft_machine::MEDIA_PRESETS[app.send.media_index].id,
            106
        );
        let out = frame(&ctx, &mut app, vec![], StencilApp::send_tab);
        click(
            &ctx,
            &mut app,
            StencilApp::send_tab,
            node_center(&out, "Encode dry run"),
        );
        let updated = app.send.summary.as_ref().unwrap();
        assert!(updated.iter().any(|line| line == "FX14,1"));
        assert!(updated.iter().any(|line| line == "!10,1"));
        assert!(!updated.iter().any(|line| line == "FX10,1"));
        assert!(!updated.iter().any(|line| line == "!5,1"));
        assert!(updated.iter().any(|line| line.starts_with('D')));
    }

    #[cfg(any(
        all(
            feature = "usb",
            not(any(target_arch = "wasm32", target_os = "freebsd"))
        ),
        all(feature = "bluetooth", any(target_os = "linux", target_os = "macos"))
    ))]
    #[test]
    fn selected_model_and_mat_change_dry_run_setup() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        crate::framework::install_headless(&ctx).unwrap();
        let mut app = StencilApp::new(None);
        app.engine
            .run(Command::ShapeAddRect {
                x: 2.0,
                y: 3.0,
                width: 5.0,
                height: 4.0,
            })
            .unwrap();
        let out = frame(&ctx, &mut app, vec![], StencilApp::send_tab);
        click(
            &ctx,
            &mut app,
            StencilApp::send_tab,
            node_center(&out, "Encode dry run"),
        );
        let baseline = app.send.summary.clone().unwrap();
        assert!(baseline.iter().any(|line| line == "TG9"));
        assert!(baseline.iter().any(|line| line == "Z60000,12000"));
        assert!(baseline[0].contains("Silhouette CAMEO 4 Pro"));

        let out = frame(&ctx, &mut app, vec![], StencilApp::send_tab);
        click(
            &ctx,
            &mut app,
            StencilApp::send_tab,
            node_center(&out, "Model"),
        );
        frame(
            &ctx,
            &mut app,
            vec![key(egui::Key::Home, egui::Modifiers::NONE)],
            StencilApp::send_tab,
        );
        for _ in 0..3 {
            frame(
                &ctx,
                &mut app,
                vec![key(egui::Key::ArrowDown, egui::Modifiers::NONE)],
                StencilApp::send_tab,
            );
        }
        frame(
            &ctx,
            &mut app,
            vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
            StencilApp::send_tab,
        );
        frame(&ctx, &mut app, vec![], StencilApp::send_tab);
        assert_eq!(app.send.model, stencilcraft_machine::Model::Portrait3.id());
        let out = frame(&ctx, &mut app, vec![], StencilApp::inspector);
        click(
            &ctx,
            &mut app,
            StencilApp::inspector,
            node_center(&out, "Cutting mat"),
        );
        frame(
            &ctx,
            &mut app,
            vec![key(egui::Key::Home, egui::Modifiers::NONE)],
            StencilApp::inspector,
        );
        frame(
            &ctx,
            &mut app,
            vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
            StencilApp::inspector,
        );
        frame(&ctx, &mut app, vec![], StencilApp::inspector);
        assert_eq!(app.mat, stencilcraft_machine::Mat::None);
        let out = frame(&ctx, &mut app, vec![], StencilApp::send_tab);
        click(
            &ctx,
            &mut app,
            StencilApp::send_tab,
            node_center(&out, "Encode dry run"),
        );
        let updated = app.send.summary.as_ref().unwrap();
        assert!(updated.iter().any(|line| line == "TG0"));
        assert!(updated.iter().any(|line| line == "Z365800,4060"));
        assert!(
            !updated
                .iter()
                .any(|line| line == "TG9" || line == "Z60000,12000")
        );
        assert!(updated[0].contains("Portrait 3"));
        assert!(updated.iter().any(|line| line.contains("no mat")));
        assert!(updated.iter().any(|line| line.starts_with('D')));
    }

    #[cfg(any(
        all(
            feature = "usb",
            not(any(target_arch = "wasm32", target_os = "freebsd"))
        ),
        all(feature = "bluetooth", any(target_os = "linux", target_os = "macos"))
    ))]
    #[test]
    fn screen_reader_actions_select_material_and_update_dry_run() {
        use egui::accesskit::{Action, ActionRequest, Role, TreeId};
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        crate::framework::install_headless(&ctx).unwrap();
        let mut app = StencilApp::new(None);
        app.engine
            .run(Command::ShapeAddRect {
                x: 2.0,
                y: 3.0,
                width: 5.0,
                height: 4.0,
            })
            .unwrap();
        let out = frame(&ctx, &mut app, vec![], StencilApp::send_tab);
        let tree = out.platform_output.accesskit_update.as_ref().unwrap();
        // The "Material" heading above the select is a `Label` node of the same name.
        let (selector_id, selector) = tree
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some("Material") && node.role() != Role::Label)
            .unwrap();
        assert_eq!(selector.role(), Role::ComboBox);
        assert!(selector.supports_action(Action::Click));
        let request = |action, target_node| {
            egui::Event::AccessKitActionRequest(ActionRequest {
                action,
                target_tree: TreeId::ROOT,
                target_node,
                data: None,
            })
        };
        frame(
            &ctx,
            &mut app,
            vec![request(Action::Click, *selector_id)],
            StencilApp::send_tab,
        );
        let out = frame(&ctx, &mut app, vec![], StencilApp::send_tab);
        let tree = out.platform_output.accesskit_update.as_ref().unwrap();
        let (option_id, option) = tree
            .nodes
            .iter()
            .find(|(_, node)| {
                node.role() == Role::ListBoxOption && node.label() == Some("Film Labels (ID 106)")
            })
            .unwrap();
        assert!(option.supports_action(Action::Click));
        frame(
            &ctx,
            &mut app,
            vec![request(Action::Click, *option_id)],
            StencilApp::send_tab,
        );
        frame(&ctx, &mut app, vec![], StencilApp::send_tab);
        assert_eq!(
            stencilcraft_machine::MEDIA_PRESETS[app.send.media_index].id,
            106
        );
        assert_eq!(
            (app.send.pressure_override, app.send.speed_override),
            (14, 10)
        );
        let out = frame(&ctx, &mut app, vec![], StencilApp::send_tab);
        click(
            &ctx,
            &mut app,
            StencilApp::send_tab,
            node_center(&out, "Encode dry run"),
        );
        let summary = app.send.summary.as_ref().unwrap();
        assert!(summary.iter().any(|line| line == "FX14,1"));
        assert!(summary.iter().any(|line| line == "!10,1"));
    }

    #[cfg(any(
        all(
            feature = "usb",
            not(any(target_arch = "wasm32", target_os = "freebsd"))
        ),
        all(feature = "bluetooth", any(target_os = "linux", target_os = "macos"))
    ))]
    #[test]
    fn material_selector_supports_accessible_focus_and_keyboard_selection() {
        use egui::accesskit::{Action, ActionRequest, HasPopup, Role, TreeId};
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        crate::framework::install_headless(&ctx).unwrap();
        let mut app = StencilApp::new(None);
        let initial = app.send.media_index;
        let out = frame(&ctx, &mut app, vec![], StencilApp::send_tab);
        let tree = out.platform_output.accesskit_update.as_ref().unwrap();
        // The "Material" heading above the select is a `Label` node of the same name.
        let (id, node) = tree
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some("Material") && node.role() != Role::Label)
            .unwrap();
        assert_eq!(node.role(), Role::ComboBox);
        assert_eq!(node.value(), Some(media_label(initial).as_str()));
        assert_eq!(node.is_expanded(), Some(false));
        assert_eq!(node.has_popup(), Some(HasPopup::Listbox));
        let material_id = *id;
        frame(
            &ctx,
            &mut app,
            vec![egui::Event::AccessKitActionRequest(ActionRequest {
                action: Action::Focus,
                target_tree: TreeId::ROOT,
                target_node: material_id,
                data: None,
            })],
            StencilApp::send_tab,
        );
        frame(
            &ctx,
            &mut app,
            vec![key(egui::Key::ArrowDown, egui::Modifiers::ALT)],
            StencilApp::send_tab,
        );
        let out = frame(&ctx, &mut app, vec![], StencilApp::send_tab);
        let tree = out.platform_output.accesskit_update.as_ref().unwrap();
        let combo = tree
            .nodes
            .iter()
            .find(|(id, _)| *id == material_id)
            .unwrap();
        assert_eq!(combo.1.is_expanded(), Some(true));
        let initial_label = media_label(initial);
        let option = tree
            .nodes
            .iter()
            .find(|(_, node)| {
                node.label() == Some(initial_label.as_str()) && node.role() == Role::ListBoxOption
            })
            .unwrap();
        assert_eq!(option.1.is_selected(), Some(true));
        frame(
            &ctx,
            &mut app,
            vec![key(egui::Key::ArrowDown, egui::Modifiers::NONE)],
            StencilApp::send_tab,
        );
        frame(&ctx, &mut app, vec![], StencilApp::send_tab);
        assert_eq!(app.send.media_index, initial + 1);
        frame(
            &ctx,
            &mut app,
            vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
            StencilApp::send_tab,
        );
        let out = frame(&ctx, &mut app, vec![], StencilApp::send_tab);
        let tree = out.platform_output.accesskit_update.as_ref().unwrap();
        let combo = tree
            .nodes
            .iter()
            .find(|(id, _)| *id == material_id)
            .unwrap();
        assert_eq!(combo.1.is_expanded(), Some(false));
        assert_eq!(combo.1.value(), Some(media_label(initial + 1).as_str()));
        let media = &stencilcraft_machine::MEDIA_PRESETS[initial + 1];
        assert_eq!(
            (app.send.pressure_override, app.send.speed_override),
            (media.pressure.unwrap_or(10), media.speed.unwrap_or(5))
        );
        let settings = (app.send.pressure_override, app.send.speed_override);
        frame(
            &ctx,
            &mut app,
            vec![key(egui::Key::Space, egui::Modifiers::NONE)],
            StencilApp::send_tab,
        );
        frame(
            &ctx,
            &mut app,
            vec![key(egui::Key::ArrowDown, egui::Modifiers::NONE)],
            StencilApp::send_tab,
        );
        frame(&ctx, &mut app, vec![], StencilApp::send_tab);
        assert_eq!(app.send.media_index, initial + 2);
        frame(
            &ctx,
            &mut app,
            vec![key(egui::Key::Escape, egui::Modifiers::NONE)],
            StencilApp::send_tab,
        );
        frame(&ctx, &mut app, vec![], StencilApp::send_tab);
        assert_eq!(app.send.media_index, initial + 1);
        assert_eq!(
            (app.send.pressure_override, app.send.speed_override),
            settings
        );
    }

    #[cfg(any(
        all(
            feature = "usb",
            not(any(target_arch = "wasm32", target_os = "freebsd"))
        ),
        all(feature = "bluetooth", any(target_os = "linux", target_os = "macos"))
    ))]
    #[test]
    fn custom_overrides_and_bounding_box_preview_reach_dry_run_program() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        crate::framework::install_headless(&ctx).unwrap();
        let mut app = StencilApp::new(None);
        let mut path = stencilcraft_geom::BezPath::new();
        path.move_to(stencilcraft_geom::Point::new(2.0, 3.0));
        path.line_to(stencilcraft_geom::Point::new(7.0, 3.0));
        path.line_to(stencilcraft_geom::Point::new(4.0, 7.0));
        path.close_path();
        app.engine
            .run(Command::ShapeAddPath {
                path,
                style: stencilcraft_doc::CutStyle::Cut,
            })
            .unwrap();

        let out = frame(&ctx, &mut app, vec![], StencilApp::send_tab);
        click(
            &ctx,
            &mut app,
            StencilApp::send_tab,
            node_center(&out, "Material"),
        );
        frame(
            &ctx,
            &mut app,
            vec![key(egui::Key::Home, egui::Modifiers::NONE)],
            StencilApp::send_tab,
        );
        frame(
            &ctx,
            &mut app,
            vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
            StencilApp::send_tab,
        );
        frame(&ctx, &mut app, vec![], StencilApp::send_tab);
        assert_eq!(
            stencilcraft_machine::MEDIA_PRESETS[app.send.media_index].id,
            300
        );
        assert_eq!(
            (app.send.pressure_override, app.send.speed_override),
            (10, 5)
        );

        for label in ["Pressure", "Speed"] {
            let out = frame(&ctx, &mut app, vec![], StencilApp::send_tab);
            click(
                &ctx,
                &mut app,
                StencilApp::send_tab,
                node_center(&out, label),
            );
            frame(
                &ctx,
                &mut app,
                vec![key(egui::Key::End, egui::Modifiers::NONE)],
                StencilApp::send_tab,
            );
        }
        assert_eq!(
            (app.send.pressure_override, app.send.speed_override),
            (33, 30)
        );
        let out = frame(&ctx, &mut app, vec![], StencilApp::send_tab);
        click(
            &ctx,
            &mut app,
            StencilApp::send_tab,
            node_center(&out, "Encode dry run"),
        );
        let normal = app.send.summary.clone().unwrap();
        assert!(normal.iter().any(|line| line == "FX33,1"));
        assert!(normal.iter().any(|line| line == "!30,1"));
        assert!(normal.iter().any(|line| line == "D140,80"));
        assert!(!normal.iter().any(|line| line == "D140,140"));

        let out = frame(&ctx, &mut app, vec![], StencilApp::send_tab);
        click(
            &ctx,
            &mut app,
            StencilApp::send_tab,
            node_center(&out, "Bounding box preview"),
        );
        assert!(app.send.bbox_only);
        let out = frame(&ctx, &mut app, vec![], StencilApp::send_tab);
        click(
            &ctx,
            &mut app,
            StencilApp::send_tab,
            node_center(&out, "Encode dry run"),
        );
        let preview = app.send.summary.as_ref().unwrap();
        assert!(preview.iter().any(|line| line == "FX33,1"));
        assert!(preview.iter().any(|line| line == "!30,1"));
        let plot: Vec<&str> = preview
            .iter()
            .filter(|line| line.starts_with('M') || line.starts_with('D'))
            .map(String::as_str)
            .collect();
        assert_eq!(
            plot,
            [
                "M60,40", "D60,140", "D140,140", "D140,40", "D60,40", "M140,0"
            ]
        );
        assert!(!preview.iter().any(|line| line == "D140,80"));
    }

    #[test]
    fn native_history_panel_selects_actual_undo_and_redo_states() {
        use egui::accesskit::{Action, ActionRequest, TreeId};
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        crate::framework::install_headless(&ctx).unwrap();
        let mut app = StencilApp::new(None);
        app.run_command(Command::ShapeAddRect {
            x: 0.0,
            y: 0.0,
            width: 5.0,
            height: 5.0,
        });
        app.run_command(Command::ShapeAddEllipse {
            x: 10.0,
            y: 0.0,
            width: 5.0,
            height: 5.0,
        });
        let panel = StencilApp::history_panel;
        let out = frame(&ctx, &mut app, vec![], panel);
        click(&ctx, &mut app, panel, node_center(&out, "Add rect"));
        assert_eq!(app.engine.doc.shape_count(), 1);
        assert_eq!(app.engine.redo_labels().len(), 1);

        let out = frame(&ctx, &mut app, vec![], panel);
        let tree = out.platform_output.accesskit_update.as_ref().unwrap();
        let (start, _) = tree
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some("Start") && node.supports_action(Action::Click))
            .unwrap();
        frame(
            &ctx,
            &mut app,
            vec![egui::Event::AccessKitActionRequest(ActionRequest {
                action: Action::Click,
                target_tree: TreeId::ROOT,
                target_node: *start,
                data: None,
            })],
            panel,
        );
        assert_eq!(app.engine.doc.shape_count(), 0);
        assert_eq!(app.engine.redo_labels().len(), 2);

        let out = frame(&ctx, &mut app, vec![], panel);
        click(&ctx, &mut app, panel, node_center(&out, "Add ellipse"));
        assert_eq!(app.engine.doc.shape_count(), 2);
        assert!(app.engine.redo_labels().is_empty());
    }

    #[test]
    fn checkbox_interactions_change_the_kerf_and_bounding_box_previews() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        crate::framework::install_headless(&ctx).unwrap();
        let mut app = StencilApp::new(None);
        let out = frame(&ctx, &mut app, vec![], StencilApp::inspector);
        click(
            &ctx,
            &mut app,
            StencilApp::inspector,
            node_center(&out, "Preview kerf compensation"),
        );
        assert!(app.kerf_preview);
        #[cfg(any(
            all(
                feature = "usb",
                not(any(target_arch = "wasm32", target_os = "freebsd"))
            ),
            all(feature = "bluetooth", any(target_os = "linux", target_os = "macos"))
        ))]
        {
            let out = frame(&ctx, &mut app, vec![], StencilApp::send_tab);
            click(
                &ctx,
                &mut app,
                StencilApp::send_tab,
                node_center(&out, "Bounding box preview"),
            );
            assert!(app.send.bbox_only);
            let out = frame(&ctx, &mut app, vec![], StencilApp::send_tab);
            click(
                &ctx,
                &mut app,
                StencilApp::send_tab,
                node_center(&out, "Bounding box preview"),
            );
            assert!(!app.send.bbox_only);
        }
    }

    #[test]
    fn design_system_controls_dispatch_app_actions() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        crate::framework::install_headless(&ctx).unwrap();
        let mut app = StencilApp::new(None);
        {
            let mut frame = |events: Vec<egui::Event>| {
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(800.0, 600.0),
                        )),
                        events,
                        ..Default::default()
                    },
                    |ui| app.tools_panel(ui),
                );
                output.textures_delta.clear();
                output
            };
            let output = frame(vec![]);
            let tree = output.platform_output.accesskit_update.unwrap();
            let node = tree
                .nodes
                .iter()
                .find(|(_, node)| node.label() == Some("Rectangle"))
                .unwrap();
            assert_eq!(node.1.role(), egui::accesskit::Role::Button);
            let bounds = node.1.bounds().unwrap();
            let pos = egui::pos2(
                ((bounds.x0 + bounds.x1) / 2.0) as f32,
                ((bounds.y0 + bounds.y1) / 2.0) as f32,
            );
            let pointer = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            let _ = frame(vec![egui::Event::PointerMoved(pos)]);
            let _ = frame(vec![pointer(true)]);
            let _ = frame(vec![pointer(false)]);
            let tree = frame(vec![]).platform_output.accesskit_update.unwrap();
            let node = tree
                .nodes
                .iter()
                .find(|(_, node)| node.label() == Some("Duplicate"))
                .unwrap();
            assert_eq!(node.1.role(), egui::accesskit::Role::Button);
            let bounds = node.1.bounds().unwrap();
            let pos = egui::pos2(
                ((bounds.x0 + bounds.x1) / 2.0) as f32,
                ((bounds.y0 + bounds.y1) / 2.0) as f32,
            );
            let pointer = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            let _ = frame(vec![egui::Event::PointerMoved(pos)]);
            let _ = frame(vec![pointer(true)]);
            let _ = frame(vec![pointer(false)]);
        }
        assert_eq!(app.engine.doc.shape_count(), 2);
        assert_eq!(app.selected_shape, Some(2));
        assert_eq!(app.selected_shapes, vec![2]);
        // Silhouette places a duplicate 40 screen pixels to the right.
        let step = 40.0 / f64::from(app.view.zoom);
        let original = app.engine.doc.get_shape(1).unwrap().bounds().unwrap();
        let copy = app.engine.doc.get_shape(2).unwrap().bounds().unwrap();
        assert!(
            (copy.x0 - original.x0 - step).abs() < 1e-6,
            "{original:?} {copy:?}"
        );
        assert!((copy.y0 - original.y0).abs() < 1e-6);
        assert_eq!(
            stencilcraft_engine::document::style_of_shape(&app.engine.doc, 1),
            stencilcraft_engine::document::style_of_shape(&app.engine.doc, 2)
        );
    }

    #[test]
    fn rulers_measure_canvas_and_reset_origin() {
        let mut app = StencilApp::new(None);
        assert_eq!(app.ruler_origin, stencilcraft_geom::Point::ZERO);
        app.ruler_origin = stencilcraft_geom::Point::new(50.0, 25.0);
        assert_eq!(app.ruler_origin, stencilcraft_geom::Point::new(50.0, 25.0));
        app.ruler_origin = stencilcraft_geom::Point::ZERO;
        assert_eq!(app.ruler_origin, stencilcraft_geom::Point::ZERO);
    }

    #[test]
    fn editor_shell_keeps_tools_between_options_and_status() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        crate::framework::install_headless(&ctx).unwrap();
        let mut app = StencilApp::new(None);
        for columns in [1, 2] {
            app.prefs.rail_columns = columns;
            for _ in 0..3 {
                eframe::App::raw_input_hook(&mut app, &ctx, &mut egui::RawInput::default());
                frame(&ctx, &mut app, vec![], StencilApp::editor_shell);
            }
            eframe::App::raw_input_hook(&mut app, &ctx, &mut egui::RawInput::default());
            let out = frame(&ctx, &mut app, vec![], StencilApp::editor_shell);
            let tool = node_rect(&out, "Rectangle");
            let options = node_rect(&out, "Tool options");
            let fit = node_rect(&out, "Fit");
            let canvas = node_rect(&out, "Canvas");
            assert!(tool.is_positive() && tool.is_finite());
            assert!(canvas.is_positive() && tool.right() <= canvas.left());
            assert!(tool.top() >= options.bottom() && tool.bottom() <= fit.top());
        }
    }

    #[test]
    fn native_tool_group_click_selects_and_right_click_or_hold_opens() {
        for (columns, button, hold) in [
            (1, egui::PointerButton::Primary, false),
            (2, egui::PointerButton::Primary, false),
            (1, egui::PointerButton::Secondary, false),
            (1, egui::PointerButton::Primary, true),
        ] {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            crate::framework::install_headless(&ctx).unwrap();
            let mut app = StencilApp::new(None);
            app.prefs.rail_columns = columns;
            let rail: fn(&mut StencilApp, &mut egui::Ui) = |app, ui| {
                app.handle_keyboard_shortcuts(ui.ctx());
                let _ = tool_rail::show(
                    ui,
                    usize::from(app.prefs.rail_columns),
                    &app.rail_slots,
                    &app.active_tool,
                    &mut app.rail_last_used,
                );
            };
            let pass = |app: &mut StencilApp, events, step| {
                eframe::App::raw_input_hook(app, &ctx, &mut egui::RawInput::default());
                frame_after(&ctx, app, events, rail, step)
            };
            pass(&mut app, vec![], 0.05);
            let out = pass(&mut app, vec![], 0.05);
            let at = node_center(&out, "Rectangle");
            let press = |pos, pressed, button| egui::Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            pass(
                &mut app,
                vec![egui::Event::PointerMoved(at), press(at, true, button)],
                0.05,
            );
            if hold {
                pass(&mut app, vec![], 0.7);
                pass(&mut app, vec![], 0.05);
            }
            pass(&mut app, vec![press(at, false, button)], 0.05);
            let out = pass(&mut app, vec![], 0.05);
            if button == egui::PointerButton::Primary && !hold {
                assert_eq!(app.active_tool, ActiveTool::Rect);
                let tree = out.platform_output.accesskit_update.as_ref().unwrap();
                assert!(
                    !tree
                        .nodes
                        .iter()
                        .any(|(_, node)| node.label() == Some("Star")),
                    "a short click must not show the group menu"
                );
                continue;
            }
            if hold {
                // The suite's standard hold selects the shown tool and exposes alternatives.
                assert_eq!(app.active_tool, ActiveTool::Rect);
            } else {
                assert_eq!(
                    app.active_tool,
                    ActiveTool::Select,
                    "right-click only opens the group"
                );
            }
            let star = node_center(&out, "Star");
            pass(
                &mut app,
                vec![
                    egui::Event::PointerMoved(star),
                    press(star, true, egui::PointerButton::Primary),
                ],
                0.05,
            );
            pass(
                &mut app,
                vec![press(star, false, egui::PointerButton::Primary)],
                0.05,
            );
            pass(&mut app, vec![], 0.05);
            assert_eq!(app.active_tool, ActiveTool::Star);
            pass(
                &mut app,
                vec![key(egui::Key::V, egui::Modifiers::NONE)],
                0.05,
            );
            assert_eq!(
                app.active_tool,
                ActiveTool::Select,
                "the legacy V shortcut still selects the pointer"
            );
            let out = pass(&mut app, vec![], 0.05);
            let _ = node_center(&out, "Star"); // The shape slot still shows its last-used tool.
        }
    }

    #[test]
    fn registered_tool_commands_reach_the_app_without_replacing_legacy_shortcuts() {
        use craft_ui::runtime::commands::{self, FireSource};
        let ctx = egui::Context::default();
        crate::framework::install_headless(&ctx).unwrap();
        let mut app = StencilApp::new(None);
        eframe::App::raw_input_hook(&mut app, &ctx, &mut egui::RawInput::default());
        frame(&ctx, &mut app, vec![], |_, ui| {
            let command = commands::resolve(ui.ctx(), ActiveTool::Ellipse.command_id());
            assert!(command.enabled);
            assert_eq!(command.icon.as_deref(), Some("circle"));
            assert!(command.chord.is_some());
            assert!(commands::fire(
                ui.ctx(),
                ActiveTool::Ellipse.command_id(),
                FireSource::Palette,
            ));
        });
        eframe::App::raw_input_hook(&mut app, &ctx, &mut egui::RawInput::default());
        assert_eq!(app.active_tool, ActiveTool::Ellipse);
        // The existing raw key handler still runs the tool shortcut exactly once.
        frame(
            &ctx,
            &mut app,
            vec![key(egui::Key::V, egui::Modifiers::NONE)],
            |app, ui| app.handle_keyboard_shortcuts(ui.ctx()),
        );
        assert_eq!(app.active_tool, ActiveTool::Select);
        eframe::App::raw_input_hook(&mut app, &ctx, &mut egui::RawInput::default());
        assert_eq!(app.active_tool, ActiveTool::Select);
    }

    #[test]
    fn tool_rail_switches_active_tools_and_shortcuts() {
        let mut app = StencilApp::new(None);
        assert_eq!(app.active_tool, ActiveTool::Select);
        assert!(!app.active_tool.is_shape_creator());

        app.active_tool = ActiveTool::Pen;
        assert_eq!(app.active_tool.label(), "Pen");

        app.active_tool = ActiveTool::Rect;
        assert!(app.active_tool.is_shape_creator());
        assert_eq!(app.active_tool.label(), "Rectangle");

        app.active_tool = ActiveTool::Ellipse;
        assert!(app.active_tool.is_shape_creator());
        assert_eq!(app.active_tool.label(), "Ellipse");
    }

    #[test]
    fn pen_draft_commit_creates_cut_path() {
        let mut app = StencilApp::new(None);
        let initial_count = app.engine.doc.shape_count();
        let k1 = craft_draw::ui::pen::Knot::corner(stencilcraft_geom::Point::new(10.0, 10.0));
        let k2 = craft_draw::ui::pen::Knot::corner(stencilcraft_geom::Point::new(50.0, 10.0));
        let k3 = craft_draw::ui::pen::Knot::corner(stencilcraft_geom::Point::new(50.0, 40.0));
        let sub = craft_draw::ui::pen::EditSubpath::new(vec![k1, k2, k3], true);
        app.pen_draft = Some(sub);
        app.commit_pen_draft();
        assert_eq!(app.engine.doc.shape_count(), initial_count + 1);
        assert!(app.engine.can_undo());
        let _ = app.engine.undo();
        assert_eq!(app.engine.doc.shape_count(), initial_count);
    }

    #[test]
    fn user_prefs_deserializes_without_language() {
        let prefs: UserPrefs = serde_json::from_str("{}").expect("empty JSON deserializes");
        assert_eq!(prefs.language, crate::i18n::SYSTEM);
        let partial: UserPrefs =
            serde_json::from_str(r#"{"dark_theme": false}"#).expect("partial JSON deserializes");
        assert!(!partial.dark_theme);
        assert_eq!(partial.language, crate::i18n::SYSTEM);
    }

    fn prefs_from_toml(text: &str) -> UserPrefs {
        let doc = craft_settings::document::parse(text).expect("valid TOML");
        let (prefs, errors) = craft_settings::document::deserialize_sections::<UserPrefs>(&doc);
        assert!(errors.is_empty(), "lenient prefs read cleanly: {errors:?}");
        prefs
    }

    #[test]
    fn prefs_missing_profiles_seeds_base_and_version() {
        let prefs = prefs_from_toml("dark_theme = false\n");
        assert!(!prefs.dark_theme);
        assert_eq!(prefs.profiles.len(), 3);
        assert_eq!(prefs.definitions.len(), 3);
        // A file without a version is legacy: 0 triggers migration on load.
        assert_eq!(prefs.profiles_version, 0);
        for profile in prefs.profiles.iter() {
            assert!(
                prefs.definitions.iter().any(|d| d.id == profile.definition),
                "every seeded profile points at a seeded definition"
            );
        }
    }

    #[test]
    fn prefs_bad_definition_preserves_neighbours() {
        let prefs = prefs_from_toml(
            r##"
profiles_version = 2
definitions = [
  { id = 1, process = "laser", strategy = "line" },
  { id = 2, process = "warp", strategy = "line" },
]
profiles = [
  { id = 1, definition = 1, name = "A", kind = "cut", settings = {}, color = "#111111" },
  { id = 2, definition = 999, name = "B", kind = "engrave", settings = {}, color = "#222222" },
  "hostile",
]
"##,
        );
        assert_eq!(prefs.definitions.len(), 1);
        assert_eq!(prefs.definitions.unreadable_len(), 1);
        assert_eq!(prefs.profiles.len(), 2);
        assert_eq!(prefs.profiles.unreadable_len(), 1);
        assert_eq!(prefs.profiles[1].name, "B");
        assert_eq!(prefs.profiles[1].definition, 999);
    }

    #[test]
    fn prefs_duplicate_definition_ids_repaired() {
        let mut definitions = crate::operations::Lenient::default();
        definitions.push(crate::operations::Definition {
            id: 1,
            process: stencilcraft_doc::Process::Laser,
            strategy: stencilcraft_doc::Strategy::Line,
        });
        definitions.push(crate::operations::Definition {
            id: 1,
            process: stencilcraft_doc::Process::Laser,
            strategy: stencilcraft_doc::Strategy::Fill,
        });
        let mut profiles = crate::operations::Lenient::default();
        profiles.push(crate::operations::Profile::new(
            1,
            1,
            "A",
            stencilcraft_doc::OperationKind::Cut,
            "#111111",
        ));
        profiles.push(crate::operations::Profile::new(
            2,
            1,
            "B",
            stencilcraft_doc::OperationKind::Engrave,
            "#222222",
        ));

        let report = crate::operations::migrate_profiles(&mut definitions, &mut profiles);
        assert!(report.rekeyed > 0);
        let ids: std::collections::BTreeSet<_> = definitions.iter().map(|d| d.id).collect();
        assert_eq!(ids.len(), definitions.len(), "ids are unique");
        assert_eq!(profiles.len(), 2, "no profile is lost");
        for profile in profiles.iter() {
            assert!(definitions.iter().any(|d| d.id == profile.definition));
        }
    }

    #[test]
    fn prefs_migration_is_idempotent() {
        let mut definitions = crate::operations::Lenient::default();
        let mut profiles = crate::operations::Lenient::default();
        profiles.push(crate::operations::Profile::new(
            1,
            0,
            "Legacy",
            stencilcraft_doc::OperationKind::Cut,
            "#111111",
        ));
        let first = crate::operations::migrate_profiles(&mut definitions, &mut profiles);
        assert!(first.changed());
        let before = (definitions.clone(), profiles.clone());
        let second = crate::operations::migrate_profiles(&mut definitions, &mut profiles);
        assert!(!second.changed(), "a second migration changes nothing");
        assert_eq!((definitions, profiles), before);
    }

    #[test]
    fn a_current_version_profile_with_another_kinds_definition_is_repaired() {
        use crate::operations::Definition;
        use stencilcraft_doc::{Process, Strategy};
        let mut prefs = UserPrefs {
            definitions: Default::default(),
            profiles: Default::default(),
            ..Default::default()
        };
        prefs.definitions.push(Definition {
            id: 1,
            process: Process::Laser,
            strategy: Strategy::Fill,
        });
        let mut cut = crate::operations::Profile::new(
            1,
            1,
            "Cut",
            stencilcraft_doc::OperationKind::Cut,
            "#111111",
        );
        cut.definition = 1;
        prefs.profiles.push(cut);
        prefs.profiles_version = PROFILE_MODEL_VERSION;

        let migration = upgrade_profiles(&mut prefs);

        assert!(migration.changed());
        let definition = prefs.profiles[0].definition;
        let found = prefs.definitions.iter().find(|d| d.id == definition);
        assert_eq!(
            found.and_then(|d| crate::operations::kind_for(d.process, d.strategy)),
            Some(stencilcraft_doc::OperationKind::Cut)
        );
    }

    #[test]
    fn prefs_version_zero_triggers_migration() {
        let mut prefs = prefs_from_toml(
            r##"
profiles = [
  { id = 1, definition = 0, name = "Legacy", kind = "cut", settings = {}, color = "#111111" },
]
"##,
        );
        assert_eq!(prefs.profiles_version, 0);
        if prefs.profiles_version < PROFILE_MODEL_VERSION {
            crate::operations::migrate_profiles(&mut prefs.definitions, &mut prefs.profiles);
            prefs.profiles_version = PROFILE_MODEL_VERSION;
        }
        assert_eq!(prefs.profiles_version, PROFILE_MODEL_VERSION);
        assert_eq!(prefs.profiles.len(), 1);
        assert_ne!(prefs.profiles[0].definition, 0);
        assert!(
            prefs
                .definitions
                .iter()
                .any(|d| d.id == prefs.profiles[0].definition)
        );
    }

    #[test]
    fn the_profile_limit_is_read_from_the_toml_and_defaults_when_absent() {
        let custom = prefs_from_toml("profile_limit = 7\n");
        assert_eq!(custom.profile_limit, 7);
        let absent = prefs_from_toml("dark_theme = true\n");
        assert_eq!(
            absent.profile_limit,
            crate::operations::DEFAULT_PROFILE_LIMIT
        );
    }

    #[test]
    fn prefs_over_the_profile_limit_keep_every_entry() {
        let mut text = String::from("profiles = [\n");
        for id in 1..=(crate::operations::DEFAULT_PROFILE_LIMIT + 5) {
            text.push_str(&format!(
                "{{ id = {id}, definition = 0, name = \"P{id}\", kind = \"cut\", settings = {{}}, color = \"#111111\" }},\n"
            ));
        }
        text.push_str("\"hostile\",\n]\n");
        let prefs = prefs_from_toml(&text);
        assert!(prefs.profiles.len() > prefs.profile_limit);
        assert_eq!(prefs.profiles.unreadable_len(), 1);
    }

    #[test]
    fn headless_before_input_tracks_rtl_direction_and_installs_fonts() {
        let ctx = egui::Context::default();
        crate::framework::install_headless(&ctx).unwrap();

        let mut bridge = crate::framework::CommandBridge::default();
        let none = crate::framework::CommandAvailability::default();
        crate::i18n::set_current(craft_i18n::Lang::EN);
        crate::framework::before_input(
            &ctx,
            stencilcraft_ui_egui::ColorTheme::Dark,
            &mut bridge,
            |_| none,
        );
        assert!(!ctx.global_style().right_to_left);

        if let Some(he) = crate::i18n::shared().from_code("he") {
            crate::i18n::set_current(he);
            crate::framework::install_fonts(&ctx, he);
            crate::framework::before_input(
                &ctx,
                stencilcraft_ui_egui::ColorTheme::Dark,
                &mut bridge,
                |_| none,
            );
            assert!(ctx.global_style().right_to_left);

            crate::i18n::set_current(craft_i18n::Lang::EN);
            crate::framework::before_input(
                &ctx,
                stencilcraft_ui_egui::ColorTheme::Dark,
                &mut bridge,
                |_| none,
            );
            assert!(!ctx.global_style().right_to_left);
        }
    }

    #[test]
    fn early_help_query_matches_only_standalone_help_flags() {
        let args = |values: &[&str]| {
            values
                .iter()
                .map(std::ffi::OsString::from)
                .collect::<Vec<_>>()
        };
        assert!(early_help_query(&args(&["--help"])));
        assert!(early_help_query(&args(&["-h"])));
        assert!(!early_help_query(&args(&[])));
        assert!(!early_help_query(&args(&["--", "--help"])));
        assert!(!early_help_query(&args(&["--help", "cut.stencilcraft"])));
    }

    #[test]
    fn launcher_forwarded_files_keep_their_separator_into_parse_cli_args() {
        let args = |values: &[&str]| {
            values
                .iter()
                .map(std::ffi::OsString::from)
                .collect::<Vec<_>>()
        };
        let nightly = build_flavor::BuildFlavor::NightlyV1;
        let root = if cfg!(windows) {
            r"C:\nightly-data\profiles\stencilcraft"
        } else {
            "/nightly-data/profiles/stencilcraft"
        };

        let argv = craft_nightly::launch_arguments(
            std::path::Path::new(root),
            &args(&["first.stencilcraft", "second.stencilcraft"]),
        );
        let launch = launch_profile::parse_startup(nightly, argv).expect("launcher startup");
        assert_eq!(
            parse_cli_args(&forwarded_args(&launch), true).expect("first file wins"),
            CliAction::Run {
                control_port: None,
                control_auth: Default::default(),
                open_path: Some("first.stencilcraft".into()),
            }
        );

        for leading_dash in ["-cut.stencilcraft", "--control", "--help"] {
            let argv =
                craft_nightly::launch_arguments(std::path::Path::new(root), &args(&[leading_dash]));
            let launch = launch_profile::parse_startup(nightly, argv).expect("launcher startup");
            assert_eq!(
                parse_cli_args(&forwarded_args(&launch), true).expect("leading-dash file path"),
                CliAction::Run {
                    control_port: None,
                    control_auth: Default::default(),
                    open_path: Some(leading_dash.into()),
                }
            );
        }

        let repeated = craft_nightly::launch_arguments(
            std::path::Path::new(root),
            &args(&["--", "nested.stencilcraft"]),
        );
        let launch = launch_profile::parse_startup(nightly, repeated).expect("launcher startup");
        assert_eq!(
            parse_cli_args(&forwarded_args(&launch), true).expect("repeated separator"),
            CliAction::Run {
                control_port: None,
                control_auth: Default::default(),
                open_path: Some("nested.stencilcraft".into()),
            }
        );

        // Direct nightly launches open files, honor `--help`, and refuse `--control`.
        let direct_file = launch_profile::parse_startup(nightly, args(&["direct.stencilcraft"]))
            .expect("direct startup");
        assert_eq!(
            parse_cli_args(&forwarded_args(&direct_file), true).expect("direct file"),
            CliAction::Run {
                control_port: None,
                control_auth: Default::default(),
                open_path: Some("direct.stencilcraft".into()),
            }
        );
        let direct_help =
            launch_profile::parse_startup(nightly, args(&["--help"])).expect("direct help");
        assert_eq!(
            parse_cli_args(&forwarded_args(&direct_help), true).expect("help action"),
            CliAction::Help
        );
        let direct_control = launch_profile::parse_startup(nightly, args(&["--control", "9100"]))
            .expect("direct control");
        assert!(parse_cli_args(&forwarded_args(&direct_control), true).is_err());
    }

    #[test]
    fn stable_parse_cli_args_parses_control_port_help_and_files() {
        let args = |values: &[&str]| {
            values
                .iter()
                .map(std::ffi::OsString::from)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            parse_cli_args(&args(&["--control", "9123", "sheet.stencilcraft"]), false)
                .expect("stable control and file"),
            CliAction::Run {
                control_port: Some(9123),
                control_auth: Default::default(),
                open_path: Some("sheet.stencilcraft".into()),
            }
        );
        assert_eq!(
            parse_cli_args(&args(&["--", "--control"]), false).expect("file after separator"),
            CliAction::Run {
                control_port: None,
                control_auth: Default::default(),
                open_path: Some("--control".into()),
            }
        );
        assert_eq!(
            parse_cli_args(&args(&["-h"]), false).expect("help"),
            CliAction::Help
        );
        assert!(parse_cli_args(&args(&["--control"]), false).is_err());
        assert!(parse_cli_args(&args(&["--control", "not-a-port"]), false).is_err());
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            let mut argv = args(&["--control", "7979", "--control-token-file"]);
            argv.push(std::ffi::OsString::from_vec(vec![0xff]));
            assert!(parse_cli_args(&argv, false).is_err());
        }

        let token = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let CliAction::Run {
            control_port,
            control_auth,
            open_path,
        } = parse_cli_args(
            &args(&[
                "--control",
                "7979",
                "--control-token",
                token,
                "cut.stencilcraft",
            ]),
            false,
        )
        .expect("control token flag")
        else {
            panic!("expected Run action");
        };
        assert_eq!(control_port, Some(7979));
        assert_eq!(control_auth.token.as_deref(), Some(token));
        assert_eq!(open_path.as_deref(), Some("cut.stencilcraft"));
        assert_eq!(
            resolve_control_token(None, control_auth.clone()).expect("no port returns None"),
            None
        );
        if std::env::var_os("STENCILCRAFT_CONTROL_TOKEN_FILE").is_none() {
            assert_eq!(
                resolve_control_token(control_port, control_auth).expect("supplied token"),
                Some(token.to_string())
            );
        }

        let dir =
            std::env::temp_dir().join(format!("sc-control-token-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let token_file = dir.join("ctl.token");
        let file_arg = format!("--control-token-file={}", token_file.display());
        let CliAction::Run {
            control_port,
            control_auth: file_auth,
            ..
        } = parse_cli_args(&args(&["--control", "7979", &file_arg]), false)
            .expect("token file flag")
        else {
            panic!("expected Run action");
        };
        assert_eq!(file_auth.token_file.as_deref(), Some(token_file.as_path()));
        if std::env::var_os("STENCILCRAFT_CONTROL_TOKEN").is_none() {
            let created = resolve_control_token(control_port, file_auth.clone())
                .expect("creates token file")
                .expect("token returned");
            assert_eq!(created.len(), 64);
            let reread = resolve_control_token(control_port, file_auth)
                .expect("reads existing token file")
                .expect("token returned");
            assert_eq!(reread, created);
        }
        let _ = std::fs::remove_dir_all(&dir);

        // Both token and token file conflict when --control is set.
        let CliAction::Run {
            control_port,
            control_auth: both,
            ..
        } = parse_cli_args(
            &args(&["--control", "7979", "--control-token", token, &file_arg]),
            false,
        )
        .expect("parses both flags")
        else {
            panic!("expected Run action");
        };
        assert!(resolve_control_token(control_port, both).is_err());

        // Unknown --control-token* option and missing value fail cleanly.
        assert!(parse_cli_args(&args(&["--control-token-extra", "x"]), false).is_err());
        assert!(parse_cli_args(&args(&["--control-token"]), false).is_err());
    }

    #[test]
    fn startup_opens_svg_with_shapes_and_unsaved_title() {
        let dir = std::env::temp_dir().join(format!("sc-issue-326-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let svg_path = dir.join("rectangle.svg");
        std::fs::write(
            &svg_path,
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="60mm" height="40mm" viewBox="0 0 60 40">
  <rect x="7" y="5" width="30" height="22"/>
</svg>"#,
        )
        .unwrap();
        let app = StencilApp::new(Some(svg_path.to_str().unwrap()));
        assert_eq!(app.engine.doc.shape_count(), 1, "status: {}", app.status);
        assert!((app.engine.doc.board.width_mm - 60.0).abs() < 1e-6);
        assert!((app.engine.doc.board.height_mm - 40.0).abs() < 1e-6);
        assert_eq!(app.doc_title, "rectangle");
        assert!(
            app.open_path.is_none(),
            "imported SVG must not overwrite original SVG on Save"
        );
        let bounds = app
            .engine
            .doc
            .shapes()
            .next()
            .unwrap()
            .bounds()
            .expect("rect bounds");
        assert!((bounds.x0 - 7.0).abs() < 1e-6 && (bounds.y0 - 5.0).abs() < 1e-6);
        assert!((bounds.width() - 30.0).abs() < 1e-6 && (bounds.height() - 22.0).abs() < 1e-6);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn create_document_has_clean_history_and_last_tab_close_keeps_machine() {
        let mut app = StencilApp::new(None);
        app.send.model = machine_catalog::DESIGN_ONLY;
        app.mat = stencilcraft_machine::Mat::None;
        let choice = new_doc::Choice {
            model: machine_catalog::DESIGN_ONLY,
            mat: stencilcraft_machine::Mat::None,
            ..new_doc::Choice::default()
        };
        app.create_document(&choice);
        assert!(
            !app.engine.can_undo(),
            "brand-new document must start with empty undo history"
        );
        assert!(!app.is_modified());

        app.run_command(Command::ShapeAddRect {
            x: 10.0,
            y: 10.0,
            width: 20.0,
            height: 20.0,
        });
        assert!(app.is_modified());
        app.close_tab(app.tabs.active);
        assert_eq!(app.send.model, machine_catalog::DESIGN_ONLY);
        assert_eq!(app.mat, stencilcraft_machine::Mat::None);
        assert_eq!(app.engine.doc.shape_count(), 0);
        assert!(!app.is_modified());
    }

    #[test]
    fn quit_prompts_only_when_any_tab_is_modified() {
        let mut app = StencilApp::new(None);
        app.handle_menu_action(TopMenuAction::Quit);
        assert!(app.quit_requested);
        assert!(!app.pending_quit);

        app.quit_requested = false;
        app.run_command(Command::ShapeAddRect {
            x: 5.0,
            y: 5.0,
            width: 15.0,
            height: 15.0,
        });
        app.handle_menu_action(TopMenuAction::Quit);
        assert!(!app.quit_requested);
        assert!(app.pending_quit);
        assert!(app.modal_open());
    }

    #[test]
    fn set_mat_constrains_board_when_enabled_and_preserves_when_disabled() {
        use stencilcraft_machine::Mat;
        let mut app = StencilApp::new(None);
        app.select_machine("cameo-4");
        app.prefs.constrain_media = true;
        app.run_command(Command::DocumentSetBoard {
            width_mm: 400.0,
            height_mm: 500.0,
        });
        app.set_mat(Mat::Cameo12x12);
        assert_eq!(app.mat, Mat::Cameo12x12);
        assert!((app.engine.doc.board.width_mm - 304.8).abs() < 1e-6);
        assert!((app.engine.doc.board.height_mm - 304.8).abs() < 1e-6);
        assert_eq!(app.prefs.mat_id.as_deref(), Some(Mat::Cameo12x12.id()));
        assert!(app.engine.can_undo());

        app.handle_menu_action(TopMenuAction::LoadOnMat(false));
        assert_eq!(app.mat, Mat::None);
        app.run_command(Command::DocumentSetBoard {
            width_mm: 400.0,
            height_mm: 500.0,
        });
        app.handle_menu_action(TopMenuAction::LoadOnMat(true));
        assert_eq!(app.mat, Mat::Cameo12x12);
        assert!((app.engine.doc.board.width_mm - 304.8).abs() < 1e-6);
        assert!((app.engine.doc.board.height_mm - 304.8).abs() < 1e-6);

        app.prefs.constrain_media = false;
        app.run_command(Command::DocumentSetBoard {
            width_mm: 400.0,
            height_mm: 500.0,
        });
        app.set_mat(Mat::Cameo12x24);
        assert_eq!(app.mat, Mat::Cameo12x24);
        assert!((app.engine.doc.board.width_mm - 400.0).abs() < 1e-6);
        assert!((app.engine.doc.board.height_mm - 500.0).abs() < 1e-6);
        app.set_mat(Mat::Cameo12x12);
        assert_eq!(app.mat, Mat::Cameo12x12);
        assert!((app.engine.doc.board.width_mm - 400.0).abs() < 1e-6);
        assert!((app.engine.doc.board.height_mm - 500.0).abs() < 1e-6);
    }

    #[test]
    fn opening_large_raster_constrains_board_to_active_mat() {
        use stencilcraft_machine::Mat;
        let dir = std::env::temp_dir().join(format!("sc-raster-open-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("large.png");
        let image = stencilcraft_raster::RgbaImage::from_pixel(
            1600,
            1200,
            craft_raster_codecs::common::Pixel([120, 140, 160, 255]),
        );
        let bytes = craft_raster_codecs::common::encode_for_path("large.png", &image).unwrap();
        std::fs::write(&path, bytes).unwrap();

        let mut app = StencilApp::new(None);
        app.select_machine("cameo-4");
        app.mat = Mat::Cameo12x12;
        app.prefs.constrain_media = true;
        app.open_document(&path.to_string_lossy());
        assert_eq!(app.engine.doc.images.len(), 1);
        assert!((app.engine.doc.board.width_mm - 304.8).abs() < 1e-6);
        assert!((app.engine.doc.board.height_mm - 304.8).abs() < 1e-6);
        assert!(!app.is_modified());
        let id = app.engine.doc.images[0].id;
        app.run_command(Command::ImageRemove { id });
        assert!(app.engine.doc.images.is_empty());
        assert!((app.engine.doc.board.width_mm - 304.8).abs() < 1e-6);
        assert!((app.engine.doc.board.height_mm - 304.8).abs() < 1e-6);

        let mut unconstrained = StencilApp::new(None);
        unconstrained.select_machine("cameo-4");
        unconstrained.mat = Mat::Cameo12x12;
        unconstrained.prefs.constrain_media = false;
        unconstrained.open_document(&path.to_string_lossy());
        assert!(unconstrained.engine.doc.board.width_mm > 304.8);
        assert!(unconstrained.engine.doc.board.height_mm > 304.8);

        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn dropping_raster_image_places_it_without_resizing_board() {
        use stencilcraft_machine::Mat;
        assert!(is_raster_path(std::path::Path::new("photo.png")));
        assert!(is_raster_path(std::path::Path::new("PHOTO.JPG")));
        assert!(is_raster_path(std::path::Path::new("art.webp")));
        assert!(!is_raster_path(std::path::Path::new("cut.svg")));
        assert!(!is_raster_path(std::path::Path::new("design.stencilcraft")));
        assert!(!is_raster_path(std::path::Path::new("design.studio3")));
        assert!(!is_raster_path(std::path::Path::new("noext")));

        let dir = std::env::temp_dir().join(format!("sc-raster-drop-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("drop.png");
        let image = stencilcraft_raster::RgbaImage::from_pixel(
            1600,
            1200,
            craft_raster_codecs::common::Pixel([20, 120, 220, 255]),
        );
        let bytes = craft_raster_codecs::common::encode_for_path("drop.png", &image).unwrap();
        std::fs::write(&path, bytes).unwrap();

        let mut app = StencilApp::new(None);
        app.select_machine("cameo-4");
        app.mat = Mat::Cameo12x12;
        app.prefs.png_autotrace = false;
        app.home.shown = true;
        app.run_command(Command::DocumentSetBoard {
            width_mm: 210.0,
            height_mm: 297.0,
        });
        app.open_dropped_path(path);
        assert!(!app.home.shown);
        assert_eq!(app.engine.doc.images.len(), 1);
        assert!(app.selected_image.is_some());
        assert!((app.engine.doc.board.width_mm - 210.0).abs() < 1e-6);
        assert!((app.engine.doc.board.height_mm - 297.0).abs() < 1e-6);

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn import_image_rejects_files_exceeding_input_size_limit() {
        let dir = std::env::temp_dir().join(format!("sc-raster-limit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();

        let small_path = dir.join("small.bin");
        std::fs::write(&small_path, vec![1u8; 16]).unwrap();
        assert_eq!(read_bounded_file(&small_path, 16).unwrap().len(), 16);
        let err = read_bounded_file(&small_path, 15).unwrap_err();
        assert!(err.contains("15-byte"), "unexpected error: {err}");

        let oversized = dir.join("oversized.png");
        let file = std::fs::File::create(&oversized).unwrap();
        file.set_len(MAX_IMAGE_INPUT_BYTES as u64 + 1).unwrap();
        drop(file);

        let mut app = StencilApp::new(None);
        app.import_image(oversized.clone());
        assert!(app.engine.doc.images.is_empty());
        assert!(app.status.contains("64 MiB"), "status: {}", app.status);
        assert!(
            app.import_error
                .as_deref()
                .is_some_and(|msg| msg.contains("64 MiB")),
            "dialog: {:?}",
            app.import_error
        );

        #[cfg(not(target_arch = "wasm32"))]
        {
            app.import_error = None;
            app.status.clear();
            app.open_dropped_path(oversized);
            assert!(app.engine.doc.images.is_empty());
            assert!(app.status.contains("64 MiB"), "status: {}", app.status);
        }

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn startup_raster_is_constrained_after_restoring_machine_prefs() {
        use stencilcraft_machine::Mat;
        let dir = std::env::temp_dir().join(format!("sc-raster-startup-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("startup.png");
        let image = stencilcraft_raster::RgbaImage::from_pixel(
            1600,
            1200,
            craft_raster_codecs::common::Pixel([90, 110, 130, 255]),
        );
        let bytes = craft_raster_codecs::common::encode_for_path("startup.png", &image).unwrap();
        std::fs::write(&path, bytes).unwrap();
        let path_str = path.to_string_lossy().into_owned();

        let mut app = StencilApp::new(Some(&path_str));
        app.prefs.machine_model = Some("cameo-4".to_string());
        app.prefs.mat_id = Some(Mat::Cameo12x12.id().to_string());
        app.prefs.constrain_media = true;
        app.restore_machine_prefs();
        app.constrain_startup_raster();
        assert!((app.engine.doc.board.width_mm - 304.8).abs() < 1e-6);
        assert!((app.engine.doc.board.height_mm - 304.8).abs() < 1e-6);
        assert!(!app.is_modified());

        let mut unconstrained = StencilApp::new(Some(&path_str));
        unconstrained.prefs.machine_model = Some("cameo-4".to_string());
        unconstrained.prefs.mat_id = Some(Mat::Cameo12x12.id().to_string());
        unconstrained.prefs.constrain_media = false;
        unconstrained.restore_machine_prefs();
        unconstrained.constrain_startup_raster();
        assert!(unconstrained.engine.doc.board.width_mm > 304.8);
        assert!(unconstrained.engine.doc.board.height_mm > 304.8);

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn mat_selector_escape_cancels_preview_without_shrinking_board() {
        use egui_kittest::{Harness, kittest::Queryable as _};
        use stencilcraft_machine::Mat;

        fn check_selector(send_tab: bool, label: &str) {
            let mut app = StencilApp::new(None);
            app.select_machine("cameo-4");
            app.mat = Mat::Cameo12x24;
            app.prefs.constrain_media = true;
            app.run_command(Command::DocumentSetBoard {
                width_mm: 300.0,
                height_mm: 500.0,
            });
            let mut h = Harness::builder()
                .with_size([520.0, 900.0])
                .with_context_setup(|ctx| {
                    crate::framework::install_headless(ctx).expect("install runtime");
                })
                .build_ui_state(
                    move |ui, app: &mut StencilApp| {
                        if send_tab {
                            app.send_tab(ui);
                        } else {
                            app.inspector(ui);
                        }
                    },
                    app,
                );
            h.run();
            h.get_by_role_and_label(egui::accesskit::Role::ComboBox, label)
                .click();
            h.run();
            h.key_press(egui::Key::ArrowUp);
            h.run();
            h.key_press(egui::Key::Escape);
            h.run();
            assert_eq!(
                h.state().mat,
                Mat::Cameo12x24,
                "{label}: Escape restores mat"
            );
            assert!(
                (h.state().engine.doc.board.width_mm - 300.0).abs() < 1e-6
                    && (h.state().engine.doc.board.height_mm - 500.0).abs() < 1e-6,
                "{label}: Escape must not shrink board, got {:?}",
                h.state().engine.doc.board
            );

            h.get_by_role_and_label(egui::accesskit::Role::ComboBox, label)
                .click();
            h.run();
            h.get_by_label("12 × 12 in (305 × 305 mm)").click();
            h.run();
            assert_eq!(h.state().mat, Mat::Cameo12x12, "{label}: click commits mat");
            assert!(
                (h.state().engine.doc.board.width_mm - 300.0).abs() < 1e-6
                    && (h.state().engine.doc.board.height_mm - 304.8).abs() < 1e-6,
                "{label}: commit must constrain board, got {:?}",
                h.state().engine.doc.board
            );
        }

        check_selector(false, "Cutting mat");
        if machine_catalog::caps("cameo-4").is_some_and(machine_catalog::direct) {
            check_selector(true, "Loaded mat");
        }
    }

    #[test]
    fn freehand_auto_close_respects_radius_and_toggle() {
        use stencilcraft_geom::Point;

        let mut app = StencilApp::new(None);
        app.active_tool = ActiveTool::Freehand;
        let radius = 20.0;
        let px_mm = 1.0;
        let mut stroke = freehand::Stroke::default();
        // End about 12 mm from start: outside the old 8 px radius, inside the new 16 px radius.
        let end_angle = std::f64::consts::TAU - 0.6;
        for i in 0..=40 {
            let angle = end_angle * f64::from(i) / 40.0;
            stroke.push(
                Point::new(50.0 + radius * angle.cos(), 50.0 + radius * angle.sin()),
                0.0,
            );
        }
        let start = stroke.points[0];
        let last = *stroke.points.last().expect("last sample");
        let gap = (last - start).hypot();
        assert!(
            gap > 8.0 && gap < freehand::AUTO_CLOSE_RADIUS_PX,
            "gap={gap}"
        );

        app.panels.freehand_auto_close = true;
        app.commit_freehand(&stroke, false, px_mm);
        let closed = app.engine.doc.get_shape(1).expect("closed freehand path");
        assert!(
            closed
                .path
                .elements()
                .last()
                .is_some_and(|e| e.end_point().is_none()),
            "auto-close enabled should close a stroke ending 12 px from start"
        );

        app.panels.freehand_auto_close = false;
        app.commit_freehand(&stroke, false, px_mm);
        let open = app.engine.doc.get_shape(2).expect("open freehand path");
        assert!(
            open.path
                .elements()
                .last()
                .is_some_and(|e| e.end_point().is_some()),
            "auto-close disabled should keep the stroke open"
        );
    }

    #[test]
    fn freehand_options_bar_shows_and_toggles_auto_close() {
        use egui_kittest::{Harness, kittest::Queryable as _};

        let mut app = StencilApp::new(None);
        app.active_tool = ActiveTool::Freehand;
        let mut h = Harness::builder()
            .with_size([1200.0, 120.0])
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx).expect("install runtime");
            })
            .build_ui_state(
                |ui, app: &mut StencilApp| {
                    app.options_bar(ui);
                },
                app,
            );
        h.run();
        assert!(h.state().panels.freehand_auto_close);
        h.get_by_label("Auto Close").click();
        h.run();
        assert!(!h.state().panels.freehand_auto_close);

        h.state_mut().active_tool = ActiveTool::SmoothFreehand;
        h.run();
        h.get_by_label("Auto Close").click();
        h.run();
        assert!(h.state().panels.freehand_auto_close);

        h.state_mut().active_tool = ActiveTool::Select;
        h.run();
        assert!(
            h.query_by_label("Auto Close").is_none(),
            "Auto Close should only show for freehand tools"
        );
    }

    #[test]
    fn inspector_kerf_slider_supports_values_up_to_max_kerf_mm() {
        let mut app = StencilApp::new(None);
        app.run_command(Command::KerfSet { width_mm: 1.5 });
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        crate::framework::install_headless(&ctx).unwrap();
        let out = frame(&ctx, &mut app, vec![], StencilApp::inspector);
        assert!(
            out.platform_output
                .accesskit_update
                .as_ref()
                .is_some_and(|update| {
                    update.nodes.iter().any(|(_, node)| {
                        node.label() == Some("Kerf")
                            && node.max_numeric_value() == Some(panels::MAX_KERF_MM)
                            && node.numeric_value().is_some_and(|v| (v - 1.5).abs() < 1e-6)
                    })
                }),
            "Inspector Kerf slider should use MAX_KERF_MM (2.0 mm) and keep 1.5 mm"
        );

        app.run_command(Command::KerfSet { width_mm: 3.0 });
        let out = frame(&ctx, &mut app, vec![], StencilApp::inspector);
        assert!(
            out.platform_output
                .accesskit_update
                .as_ref()
                .is_some_and(|update| {
                    update.nodes.iter().any(|(_, node)| {
                        node.label() == Some("Kerf")
                            && node.max_numeric_value() == Some(3.0)
                            && node.numeric_value().is_some_and(|v| (v - 3.0).abs() < 1e-6)
                    })
                }),
            "Inspector Kerf slider should preserve loaded kerf values above MAX_KERF_MM"
        );
    }

    #[test]
    fn options_bar_kerf_draft_commits_on_selection_without_touching_inspector_draft() {
        use egui_kittest::Harness;

        let mut app = StencilApp::new(None);
        app.run_command(Command::ShapeAddRect {
            x: 10.0,
            y: 10.0,
            width: 30.0,
            height: 20.0,
        });
        app.set_selection([1]);
        app.kerf_draft = Some(0.6);
        app.kerf_draft_source = Some(KerfDraftSource::OptionsBar);

        let mut h = Harness::builder()
            .with_size([1200.0, 120.0])
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx).expect("install runtime");
            })
            .build_ui_state(
                |ui, app: &mut StencilApp| {
                    app.options_bar(ui);
                },
                app,
            );
        h.run();
        assert_eq!(h.state().kerf_draft, None);
        assert_eq!(h.state().kerf_draft_source, None);
        assert!((h.state().engine.doc.kerf.width_mm - 0.6).abs() < 1e-9);
        assert!(h.state_mut().engine.undo());
        assert!((h.state().engine.doc.kerf.width_mm - 0.0).abs() < 1e-9);

        // An active Inspector drag must stay untouched when options_bar renders with a selection.
        h.state_mut().kerf_draft = Some(0.8);
        h.state_mut().kerf_draft_source = Some(KerfDraftSource::Inspector);
        h.run();
        assert_eq!(h.state().kerf_draft, Some(0.8));
        assert_eq!(
            h.state().kerf_draft_source,
            Some(KerfDraftSource::Inspector)
        );

        h.state_mut().clear_kerf_preview_state();
        assert_eq!(h.state().kerf_draft, None);
        assert_eq!(h.state().kerf_draft_source, None);
    }

    #[test]
    fn read_only_control_request_preserves_kerf_draft_while_mutation_clears_it() {
        let mut app = StencilApp::new(None);
        app.kerf_draft = Some(0.75);
        app.kerf_draft_source = Some(KerfDraftSource::Inspector);

        let summary = app.handle_control_document_request(r#"{"id":1,"method":"doc.summary"}"#);
        assert!(control_reply_succeeded(&summary), "{summary}");
        assert_eq!(app.kerf_draft, Some(0.75));
        assert_eq!(app.kerf_draft_source, Some(KerfDraftSource::Inspector));

        let mutate = app.handle_control_document_request(
            r#"{"id":2,"method":"kerf.apply","params":{"width_mm":0.4}}"#,
        );
        assert!(control_reply_succeeded(&mutate), "{mutate}");
        assert_eq!(app.kerf_draft, None);
        assert_eq!(app.kerf_draft_source, None);
        assert!((app.engine.doc.kerf.width_mm - 0.4).abs() < 1e-9);
    }

    #[test]
    fn barcode_controls_respects_display_length_unit() {
        use eframe::egui::accesskit::Role;
        use egui_kittest::{
            Harness,
            kittest::{NodeT as _, Queryable as _},
        };
        use stencilcraft_engine::barcode::Symbology;
        use stencilcraft_ui_egui::LengthUnit;

        struct ResetUnit(LengthUnit);
        impl Drop for ResetUnit {
            fn drop(&mut self) {
                stencilcraft_ui_egui::set_length_unit(self.0);
            }
        }
        let _reset = ResetUnit(stencilcraft_ui_egui::length_unit());
        stencilcraft_ui_egui::set_length_unit(LengthUnit::Inches);

        let mut app = StencilApp::new(None);
        app.barcode.symbology = Symbology::Qr;
        app.barcode.x = 25.4;
        app.barcode.y = 50.8;
        app.barcode.width = 25.4;
        app.barcode.height = 12.7;

        let mut h = Harness::builder()
            .with_size([400.0, 600.0])
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx).expect("install runtime");
            })
            .build_ui_state(
                |ui, app: &mut StencilApp| {
                    app.barcode_controls(ui);
                },
                app,
            );
        h.run();

        let x = h.get_by_role_and_label(Role::SpinButton, "X");
        let y = h.get_by_role_and_label(Role::SpinButton, "Y");
        let side = h.get_by_role_and_label(Role::SpinButton, "Side");
        assert!(
            x.accesskit_node()
                .numeric_value()
                .is_some_and(|v| (v - 1.0).abs() < 1e-6),
            "X should show 1.0 in for 25.4 mm, got {:?}",
            x.accesskit_node().numeric_value()
        );
        assert!(
            y.accesskit_node()
                .numeric_value()
                .is_some_and(|v| (v - 2.0).abs() < 1e-6),
            "Y should show 2.0 in for 50.8 mm, got {:?}",
            y.accesskit_node().numeric_value()
        );
        assert!(
            side.accesskit_node()
                .numeric_value()
                .is_some_and(|v| (v - 1.0).abs() < 1e-6),
            "Side should show 1.0 in for 25.4 mm, got {:?}",
            side.accesskit_node().numeric_value()
        );

        side.set_value_accesskit(2.0);
        h.run_steps(5);
        assert!(
            (h.state().barcode.width - 50.8).abs() < 1e-6,
            "Setting Side to 2.0 in should store 50.8 mm, got {}",
            h.state().barcode.width
        );

        h.state_mut().barcode.symbology = Symbology::Code128;
        h.run();
        let width = h.get_by_role_and_label(Role::SpinButton, "Width");
        let height = h.get_by_role_and_label(Role::SpinButton, "Height");
        assert!(
            width
                .accesskit_node()
                .numeric_value()
                .is_some_and(|v| (v - 2.0).abs() < 1e-6),
            "Width should show 2.0 in for 50.8 mm, got {:?}",
            width.accesskit_node().numeric_value()
        );
        assert!(
            height
                .accesskit_node()
                .numeric_value()
                .is_some_and(|v| (v - 0.5).abs() < 1e-6),
            "Height should show 0.5 in for 12.7 mm, got {:?}",
            height.accesskit_node().numeric_value()
        );

        height.set_value_accesskit(1.5);
        h.run_steps(5);
        assert!(
            (h.state().barcode.height - 38.1).abs() < 1e-6,
            "Setting Height to 1.5 in should store 38.1 mm, got {}",
            h.state().barcode.height
        );
    }
}

// End-to-end tests over the real geometry + operations panels: the "Playwright for
// StencilCraft" harness.
//
// `craft_ui::testing` (the sibling craft-libs crates' harness) is built on
// `egui_kittest`; this module uses the same engine against this app: boot a
// headless `StencilApp`, mount the real `layers_panel`, drive widgets by their
// accessibility labels, and assert on BOTH sides of the wire — the engine
// document (backend) and the accessibility tree the user sees (frontend) — with
// no screenshots.
// Gherkin specs: `.feature` files under `specs/features/` are parsed and driven
// through the same headless harness as `ui_e2e`. See `specs/README.md`.
#[cfg(test)]
mod specs;

// End-to-end tests over the real geometry + operations panels: the "Playwright for
// StencilCraft" harness.
//
// `craft_ui::testing` (the sibling craft-libs crates' harness) is built on
// `egui_kittest`; this module uses the same engine against this app: boot a
// headless `StencilApp`, mount the real geometry and operations panels, drive widgets by their
// accessibility labels, and assert on BOTH sides of the wire — the engine
// document (backend) and the accessibility tree the user sees (frontend) — with
// no screenshots.
#[cfg(test)]
mod uat_phase6;
#[cfg(test)]
mod ui_e2e;
