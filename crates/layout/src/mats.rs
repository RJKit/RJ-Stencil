//! Mat layout (the Prepare screen): which pieces go on which mat, and where.

use std::collections::BTreeMap;

use craft_nest::Skyline;
use craft_nest::voxel::{self, Part};
use kurbo::{Affine, BezPath, Point, Rect, Shape};
use serde::{Deserialize, Serialize};
use stencilcraft_doc::{Document, GroupKind, OperationKind};

use crate::machines::{MachineProfile, MarkStyle, machine};
use crate::{Result, check_range, invalid};

const IN: f64 = 25.4;
pub const MAX_COPIES: u32 = 100;
pub const MAX_PIECES: usize = 10_000;
pub const MAX_MATS: usize = 500;
/// Rotation candidates tried per piece when nesting (so the effective step is at least 5°).
const MAX_ROTATIONS: usize = 36;

/// The printed page for Print Then Cut mats, and its registration marks. Defaults: US Letter,
/// marks 0.787 in long, 0.020 in thick, inset 0.625 in from the page edge.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PageOptions {
    pub width_mm: f64,
    pub height_mm: f64,
    /// Mark layout; the machine's own style when unset.
    pub marks: Option<MarkStyle>,
    pub mark_length_mm: f64,
    pub mark_thickness_mm: f64,
    pub mark_inset_mm: f64,
    /// Compact marks: the right and bottom marks move in to the artwork, so a small job
    /// takes less of the sheet. Not for Cricut marks, whose layout is fixed.
    pub compact: bool,
}

impl Default for PageOptions {
    fn default() -> Self {
        Self {
            width_mm: 8.5 * IN,
            height_mm: 11.0 * IN,
            marks: None,
            mark_length_mm: 0.787 * IN,
            mark_thickness_mm: 0.020 * IN,
            mark_inset_mm: 0.625 * IN,
            compact: false,
        }
    }
}

impl PageOptions {
    pub(crate) fn validate(&self) -> Result<()> {
        check_range(self.width_mm, 50.0, 1500.0, "page width_mm")?;
        check_range(self.height_mm, 50.0, 1500.0, "page height_mm")?;
        let min_side = self.width_mm.min(self.height_mm);
        check_range(self.mark_thickness_mm, 0.1, 5.0, "mark_thickness_mm")?;
        check_range(self.mark_inset_mm, 0.0, min_side / 3.0, "mark_inset_mm")?;
        let max_len = 100.0_f64.min((min_side - 2.0 * self.mark_inset_mm) / 2.0);
        check_range(self.mark_length_mm, 2.0, max_len, "mark_length_mm")?;
        Ok(())
    }
}

/// Options of the mat layout.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MatOptions {
    /// Machine profile id (`production.machines` lists them).
    pub machine: String,
    /// Mat size name (`12x12`, `12x24`, …); the smallest that fits the largest piece when unset.
    pub mat: Option<String>,
    /// Feed from the roll without a mat (Smart Materials, roll feed).
    pub mat_free: bool,
    /// Project copies: every piece is repeated this many times (1–100).
    pub copies: u32,
    /// Gap kept between pieces and copies, in mm (0–100).
    pub spacing_mm: f64,
    /// Material-saving nesting (skyline packing). Off: pieces go down the mat in columns, in
    /// document order.
    pub nest: bool,
    /// The packer `nest` runs: bounding boxes (the default), or voxel masks so concave pieces
    /// can use one another's gaps. A group voxel packing cannot place falls back to bounding
    /// boxes; each mat reports the packer that placed it. Needs `nest`.
    pub algorithm: NestAlgorithm,
    /// Voxel cell size in mm (0.1–10) for the voxel packer.
    pub voxel_mm: f64,
    /// Rotation step for nesting in degrees: 0 keeps every piece upright; 90 tries quarter
    /// turns; smaller steps (down to 5) try more angles.
    pub rotation_step_deg: f64,
    /// Mats to mirror, and mats not to mirror, overriding the automatic choice (mirrored when
    /// the material is iron-on or Infusible Ink).
    pub mirror_on: Vec<usize>,
    pub mirror_off: Vec<usize>,
    pub page: PageOptions,
}

impl Default for MatOptions {
    fn default() -> Self {
        Self {
            machine: "cricut-maker".to_string(),
            mat: None,
            mat_free: false,
            copies: 1,
            spacing_mm: 3.0,
            nest: false,
            algorithm: NestAlgorithm::BoundingBox,
            voxel_mm: 1.0,
            rotation_step_deg: 90.0,
            mirror_on: Vec::new(),
            mirror_off: Vec::new(),
            page: PageOptions::default(),
        }
    }
}

/// What a mat holds: pieces of one material and colour, cut or printed.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct MatKey {
    pub print_then_cut: bool,
    pub material: Option<String>,
    pub color: Option<String>,
}

/// One piece on a mat: a shape, or an Attach group, in one copy.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Placement {
    pub shape_ids: Vec<u64>,
    pub copy: u32,
    pub rotation_deg: f64,
    /// Document → mat map as kurbo affine coefficients `[a, b, c, d, e, f]`.
    pub transform: [f64; 6],
    /// The piece's box on the mat `[x0, y0, x1, y1]`.
    pub bounds: [f64; 4],
}

impl Placement {
    pub fn affine(&self) -> Affine {
        Affine::new(self.transform)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MatPlan {
    pub index: usize,
    pub key: MatKey,
    /// The manual mat number that made this mat, if any.
    pub manual: Option<u32>,
    /// Mat size name, `roll` for mat-free, or `page` for a Print Then Cut page.
    pub size: String,
    pub width_mm: f64,
    /// Mat length, or for mat-free the material to feed (at least the roll minimum).
    pub length_mm: f64,
    /// Furthest extent of the pieces down the mat.
    pub used_length_mm: f64,
    pub mirror: bool,
    /// The area pieces may occupy `[x0, y0, x1, y1]`.
    pub area: [f64; 4],
    /// The packer that actually placed this mat's pieces; `None` for the column layout
    /// (nesting off).
    pub algorithm: Option<NestAlgorithm>,
    pub placements: Vec<Placement>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MatLayout {
    pub machine: String,
    pub mats: Vec<MatPlan>,
}

struct Piece {
    shape_ids: Vec<u64>,
    copy: u32,
    key: MatKey,
    manual: Option<u32>,
    paths: Vec<BezPath>,
    bounds: Rect,
    /// The placed image this piece stands for, when it is one: an image moves by a centre and a
    /// turn, not by a path transform.
    image: Option<ImagePiece>,
    /// The turn already in `paths`: an image's own rotation (0 for shapes), so a placement can
    /// report the image's absolute angle.
    turn_deg: f64,
}

/// A placed image among the pieces: its rectangle and the centre a turn goes about.
#[derive(Debug, Clone, Copy)]
struct ImagePiece {
    id: u64,
    centre: Point,
    width: f64,
    height: f64,
}

impl Piece {
    fn rotated(&self, deg: f64) -> (Affine, Rect) {
        let rot = Affine::rotate_about(deg.to_radians(), self.bounds.center());
        let mut acc: Option<Rect> = None;
        for p in &self.paths {
            if let Some(b) = stencilcraft_geom::bounds_of_shape(&(rot * p.clone())) {
                acc = Some(acc.map_or(b, |a| a.union(b)));
            }
        }
        (rot, acc.unwrap_or(self.bounds))
    }

    fn label(&self) -> u64 {
        self.shape_ids.first().copied().unwrap_or_default()
    }
}

fn collect_pieces(doc: &Document) -> Vec<Piece> {
    let mut pieces: Vec<Piece> = Vec::new();
    let mut attach_index: BTreeMap<u64, usize> = BTreeMap::new();
    for layer in doc.layers.iter().filter(|l| l.visible) {
        for id in &layer.members {
            let Some(shape) = doc.get_shape(*id) else {
                continue;
            };
            let op = doc.operation_of_shape(*id).map(|o| o.kind);
            if matches!(op, Some(OperationKind::Guide)) {
                continue;
            }
            if shape.hidden {
                continue;
            }
            let path = shape.cut_path().into_owned();
            let Some(bounds) = stencilcraft_geom::bounds_of_shape(&path) else {
                continue;
            };
            if path.elements().is_empty() {
                continue;
            }
            let printed = matches!(op, Some(OperationKind::PrintThenCut))
                || shape
                    .production
                    .group
                    .as_ref()
                    .is_some_and(|g| g.kind == GroupKind::Flatten);
            let leads = !matches!(
                op,
                Some(OperationKind::Draw | OperationKind::Score | OperationKind::Engrave)
            );
            let key = MatKey {
                print_then_cut: printed,
                material: shape.production.material.clone(),
                color: shape
                    .production
                    .fill_color
                    .clone()
                    .or_else(|| shape.production.line_color.clone()),
            };
            let existing = shape
                .production
                .attach
                .and_then(|a| attach_index.get(&a).copied());
            if let Some(piece) = existing.and_then(|i| pieces.get_mut(i)) {
                piece.shape_ids.push(shape.id);
                piece.paths.push(path);
                piece.bounds = piece.bounds.union(bounds);
                piece.manual = piece.manual.or(shape.production.mat);
                // A cut layer decides the mat of the attached draw/score layers; printing wins.
                if printed || leads && !piece.key.print_then_cut {
                    piece.key = MatKey {
                        print_then_cut: printed || piece.key.print_then_cut,
                        ..key
                    };
                }
                continue;
            }
            if let Some(a) = shape.production.attach {
                attach_index.insert(a, pieces.len());
            }
            pieces.push(Piece {
                shape_ids: vec![shape.id],
                copy: 0,
                key,
                manual: shape.production.mat,
                paths: vec![path],
                bounds,
                image: None,
                turn_deg: 0.0,
            });
        }
    }
    pieces
}

/// A packing area and its strategy.
struct Packer {
    area: Rect,
    spacing: f64,
    nest: bool,
    angles: Vec<f64>,
}

#[derive(Clone)]
struct Placed {
    piece: usize,
    /// Top-left of the turned piece's box, from the area's top-left.
    x: f64,
    y: f64,
    deg: f64,
    /// For a voxel placement, the whole map from the piece onto the mat.
    affine: Option<Affine>,
}

struct Bin {
    /// The nested pieces' outline, from the area's origin. Each piece takes `spacing` more
    /// room across and down, and the strip is `spacing` wider and deeper to match.
    skyline: Skyline,
    /// Column cursor for the plain layout: `(x, y, column width)`.
    column: (f64, f64, f64),
    placed: Vec<Placed>,
}

impl Packer {
    fn new_bin(&self) -> Bin {
        Bin {
            skyline: Skyline::new(
                self.area.width() + self.spacing,
                self.area.height() + self.spacing,
            ),
            column: (0.0, 0.0, 0.0),
            placed: Vec::new(),
        }
    }

    /// Orientations that fit an empty mat, as `(degrees, width, height)`.
    fn orientations(&self, piece: &Piece) -> Vec<(f64, f64, f64)> {
        self.angles
            .iter()
            .map(|&deg| {
                let (_, b) = piece.rotated(deg);
                (deg, b.width(), b.height())
            })
            .filter(|(_, w, h)| *w <= self.area.width() + 1e-9 && *h <= self.area.height() + 1e-9)
            .collect()
    }

    fn place(&self, bin: &mut Bin, index: usize, piece: &Piece) -> bool {
        let options = self.orientations(piece);
        if self.nest {
            let mut best: Option<(f64, f64, f64, f64, f64, f64)> = None; // top, x, y, deg, w, h
            for &(deg, w, h) in &options {
                if let Some((x, y)) = bin.skyline.find(w + self.spacing, h + self.spacing) {
                    let better = best.is_none_or(|(top, bx, ..)| {
                        y + h < top - 1e-9 || ((y + h - top).abs() <= 1e-9 && x < bx)
                    });
                    if better {
                        best = Some((y + h, x, y, deg, w, h));
                    }
                }
            }
            let Some((_, x, y, deg, w, h)) = best else {
                return false;
            };
            bin.skyline.place(x, y, w + self.spacing, h + self.spacing);
            bin.placed.push(Placed {
                piece: index,
                x,
                y,
                deg,
                affine: None,
            });
            return true;
        }
        // Plain layout: down the mat, then the next column. Upright unless only a turn fits.
        let Some(&(deg, w, h)) = options.first() else {
            return false;
        };
        let (cx, cy, cw) = bin.column;
        let (x, y) = if cy + h <= self.area.height() + 1e-9 {
            (cx, cy)
        } else {
            let nx = cx + cw + self.spacing;
            if nx + w > self.area.width() + 1e-9 || cw == 0.0 {
                return false;
            }
            bin.column = (nx, 0.0, 0.0);
            (nx, 0.0)
        };
        if x + w > self.area.width() + 1e-9 {
            return false;
        }
        bin.column = (x, y + h + self.spacing, bin.column.2.max(w));
        bin.placed.push(Placed {
            piece: index,
            x,
            y,
            deg,
            affine: None,
        });
        true
    }

    /// Packs `pieces` (indices into `all`) into as many bins as needed.
    fn pack(&self, all: &[Piece], pieces: &[usize]) -> Result<Vec<Bin>> {
        let mut order: Vec<usize> = pieces.to_vec();
        if self.nest {
            // Big pieces first leave the gaps for the small ones.
            order.sort_by(|&a, &b| {
                let area = |i: usize| all.get(i).map_or(0.0, |p| p.bounds.area());
                area(b).total_cmp(&area(a))
            });
        }
        let mut bins: Vec<Bin> = Vec::new();
        for index in order {
            let Some(piece) = all.get(index) else {
                continue;
            };
            if bins.iter_mut().any(|bin| self.place(bin, index, piece)) {
                continue;
            }
            if bins.len() >= MAX_MATS {
                return invalid(format!(
                    "the layout needs more than {MAX_MATS} mats; lower the copies"
                ));
            }
            let mut bin = self.new_bin();
            if !self.place(&mut bin, index, piece) {
                return invalid(format!(
                    "shape {} ({:.1} × {:.1} mm) does not fit the {:.1} × {:.1} mm cut area",
                    piece.label(),
                    piece.bounds.width(),
                    piece.bounds.height(),
                    self.area.width(),
                    self.area.height()
                ));
            }
            bins.push(bin);
        }
        Ok(bins)
    }
}

fn validate(options: &MatOptions) -> Result<&'static MachineProfile> {
    let Some(profile) = machine(&options.machine) else {
        let known: Vec<&str> = crate::MACHINES.iter().map(|m| m.id).collect();
        return invalid(format!(
            "unknown machine {:?}; known: {}",
            options.machine,
            known.join(", ")
        ));
    };
    if !(1..=MAX_COPIES).contains(&options.copies) {
        return invalid(format!(
            "copies must be 1–{MAX_COPIES}, got {}",
            options.copies
        ));
    }
    check_range(options.spacing_mm, 0.0, 100.0, "spacing_mm")?;
    let step = options.rotation_step_deg;
    if step != 0.0 {
        check_range(step, 1.0, 180.0, "rotation_step_deg (0 for none)")?;
    }
    if options.algorithm == NestAlgorithm::Voxel {
        if !options.nest {
            return invalid("algorithm voxel needs nest: the column layout does not pack");
        }
        check_range(options.voxel_mm, 0.1, 10.0, "voxel_mm")?;
    }
    options.page.validate()?;
    Ok(profile)
}

/// The pieces of one mat group, packed into sheets (each sheet the placements on one mat),
/// and the packer that placed them: `None` for the column layout. Voxel packing falls back to
/// the bounding boxes for the whole group when it cannot place every piece, or when `one_sheet`
/// asks for a single sheet and it needs more.
fn pack_group(
    options: &MatOptions,
    packer: &Packer,
    all: &[Piece],
    members: &[usize],
    one_sheet: bool,
) -> Result<(Vec<Vec<Placed>>, Option<NestAlgorithm>)> {
    if options.nest && options.algorithm == NestAlgorithm::Voxel {
        let sheets = voxel_sheets(
            packer,
            options.voxel_mm,
            options.rotation_step_deg,
            all,
            members,
            one_sheet,
        )?;
        if let Some(sheets) = sheets {
            return Ok((sheets, Some(NestAlgorithm::Voxel)));
        }
    }
    let bins = packer.pack(all, members)?;
    let algorithm = options.nest.then_some(NestAlgorithm::BoundingBox);
    Ok((bins.into_iter().map(|bin| bin.placed).collect(), algorithm))
}

/// Voxel packing of `members` onto as many sheets of the packer's area as they need, each sheet
/// taking the pieces the ones before it left. `None` when the voxel packer declines (no usable
/// grid, over its budget) or a fresh sheet places nothing, so the caller falls back. With
/// `one_sheet` it also returns `None` as soon as a sheet leaves pieces over, without packing
/// the remaining sheets.
fn voxel_sheets(
    packer: &Packer,
    cell: f64,
    rotation_step_deg: f64,
    all: &[Piece],
    members: &[usize],
    one_sheet: bool,
) -> Result<Option<Vec<Vec<Placed>>>> {
    // Big pieces first leave the gaps for the small ones, as for the bounding boxes.
    let mut order: Vec<usize> = members.to_vec();
    order.sort_by(|&a, &b| {
        let area = |i: usize| all.get(i).map_or(0.0, |p| p.bounds.area());
        area(b).total_cmp(&area(a))
    });
    let ordered: Vec<(usize, &Piece)> = order
        .iter()
        .filter_map(|&i| all.get(i).map(|p| (i, p)))
        .collect();
    // With spacing, craft-nest keeps `r` clear of every edge of the area it is given; give it
    // the area grown by `r` so pieces reach the edges, as the bounding boxes do. Its affines
    // are in the coordinates of the area passed, so they need no correction.
    let spacing = packer.spacing;
    let r = if spacing > 0.0 {
        (spacing / (2.0 * cell)).ceil() * cell
    } else {
        0.0
    };
    let area = packer.area.inflate(r, r);
    let voxel_options = voxel::Options::new(cell)
        .with_angles(voxel_angles(rotation_step_deg))
        .with_spacing(spacing);
    let mut left: Vec<usize> = (0..ordered.len()).collect();
    let mut sheets: Vec<Vec<Placed>> = Vec::new();
    while !left.is_empty() {
        if sheets.len() >= MAX_MATS {
            return invalid(format!(
                "the layout needs more than {MAX_MATS} mats; lower the copies"
            ));
        }
        let parts: Vec<Part<'_>> = left
            .iter()
            .filter_map(|&k| ordered.get(k))
            .map(|(_, piece)| Part::new(&piece.paths, piece.bounds))
            .collect();
        let Some(outcome) = voxel::pack(&parts, area, &voxel_options) else {
            return Ok(None);
        };
        if outcome.placed.is_empty() || outcome.placed.len() + outcome.unplaced.len() != parts.len()
        {
            return Ok(None);
        }
        let mut sheet = Vec::with_capacity(outcome.placed.len());
        for packed in &outcome.placed {
            let Some((piece, ..)) = left.get(packed.index).and_then(|&k| ordered.get(k)) else {
                return Ok(None);
            };
            sheet.push(Placed {
                piece: *piece,
                x: packed.x - r,
                y: packed.y - r,
                deg: packed.deg,
                affine: Some(packed.affine),
            });
        }
        left = outcome
            .unplaced
            .iter()
            .filter_map(|&u| left.get(u).copied())
            .collect();
        sheets.push(sheet);
        if one_sheet && !left.is_empty() {
            return Ok(None);
        }
    }
    Ok(Some(sheets))
}

fn angles(step: f64, nest: bool) -> Vec<f64> {
    if !nest {
        // The plain layout keeps pieces upright and turns one only when it fits no other way.
        return vec![0.0, 90.0];
    }
    if step == 0.0 {
        return vec![0.0];
    }
    // Stay at or below the candidate cap, but only ever take whole requested steps.
    let skip = (180.0 / (MAX_ROTATIONS as f64 * step)).ceil().max(1.0);
    let step = skip * step;
    let mut out = Vec::new();
    let mut a = 0.0;
    // Box sizes repeat every half turn.
    while a < 180.0 - 1e-9 && out.len() < MAX_ROTATIONS {
        out.push(a);
        a += step;
    }
    out
}

fn voxel_angles(step: f64) -> Vec<f64> {
    if step == 0.0 {
        return vec![0.0];
    }
    // Stay at or below the candidate cap, but only ever take whole requested steps.
    let skip = (360.0 / (MAX_ROTATIONS as f64 * step)).ceil().max(1.0);
    let step = skip * step;
    let mut out = Vec::new();
    let mut a = 0.0;
    // Rasterised masks are not symmetric under a half turn.
    while a < 360.0 - 1e-9 && out.len() < MAX_ROTATIONS {
        out.push(a);
        a += step;
    }
    out
}

/// The mat or roll area for ordinary (cut) mats, and its size name and length.
fn cut_area(
    profile: &MachineProfile,
    options: &MatOptions,
    pieces: &[&Piece],
) -> Result<(String, Rect, f64, f64)> {
    if options.mat_free {
        let Some(roll) = &profile.roll else {
            return invalid(format!("{} cannot cut without a mat", profile.name));
        };
        let usable = roll.max_length_mm - roll.lead_mm - roll.trail_mm;
        let area = Rect::new(0.0, roll.lead_mm, roll.width_mm, roll.lead_mm + usable);
        return Ok(("roll".to_string(), area, roll.min_length_mm, roll.trail_mm));
    }
    if profile.mats.is_empty() {
        return invalid(format!(
            "{} cuts from the roll only; set mat_free",
            profile.name
        ));
    }
    if let Some(name) = &options.mat {
        let Some(mat) = profile.mats.iter().find(|m| m.name == *name) else {
            let names: Vec<&str> = profile.mats.iter().map(|m| m.name.as_str()).collect();
            return invalid(format!(
                "{} has no {name} mat; it takes {}",
                profile.name,
                names.join(", ")
            ));
        };
        return Ok((
            mat.name.to_string(),
            Rect::new(0.0, 0.0, mat.width_mm, mat.length_mm),
            0.0,
            0.0,
        ));
    }
    // Only sizes that fit the largest piece (upright or turned) are offered; take the smallest.
    let fits = |w: f64, l: f64| {
        pieces.iter().all(|p| {
            let (bw, bh) = (p.bounds.width(), p.bounds.height());
            (bw <= w + 1e-9 && bh <= l + 1e-9) || (bh <= w + 1e-9 && bw <= l + 1e-9)
        })
    };
    let mat = profile
        .mats
        .iter()
        .find(|m| fits(m.width_mm, m.length_mm))
        .or_else(|| profile.mats.last());
    let Some(mat) = mat else {
        return invalid(format!("{} has no mats", profile.name));
    };
    Ok((
        mat.name.to_string(),
        Rect::new(0.0, 0.0, mat.width_mm, mat.length_mm),
        0.0,
        0.0,
    ))
}

fn auto_mirror(key: &MatKey) -> bool {
    key.material.as_deref().is_some_and(|m| {
        let m = m.to_ascii_lowercase();
        m.contains("iron-on")
            || m.contains("iron on")
            || m.contains("htv")
            || m.contains("infusible")
    })
}

/// Which packer nests: `nest_on_page`, and the mats when they nest.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum NestAlgorithm {
    /// Rectangular bounding boxes on the skyline; no shape awareness.
    #[default]
    BoundingBox,
    /// Rasterised masks on a voxel grid, so concave pieces can share a gap.
    Voxel,
}

/// Where a placed image went: its unturned origin and its absolute turn, in millimetres and
/// degrees.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct ImageMove {
    pub id: u64,
    pub x_mm: f64,
    pub y_mm: f64,
    pub rotation_deg: f64,
}

/// Where each piece went, and the packer that actually placed them (voxel can fall back).
pub struct NestOutcome {
    pub moves: Vec<(Vec<u64>, Affine)>,
    pub images: Vec<ImageMove>,
    pub algorithm: NestAlgorithm,
}

/// Nesting on the design page (Silhouette's Nesting panel): the visible pieces made of the
/// shapes `ids` (an attach group moves as one) packed into `page` with `spacing_mm` between
/// them, turned in `rotation_step_deg` steps (0 keeps them upright). Returns each piece's
/// shapes and the document → document map that moves it; an error when they do not fit on
/// one page. The page is y down, like the document, so no flip.
pub fn nest_on_page(
    doc: &Document,
    ids: &[u64],
    page: Rect,
    spacing_mm: f64,
    rotation_step_deg: f64,
    algorithm: NestAlgorithm,
    voxel_mm: f64,
) -> Result<NestOutcome> {
    check_range(spacing_mm, 0.0, 100.0, "spacing_mm")?;
    if rotation_step_deg != 0.0 {
        check_range(
            rotation_step_deg,
            1.0,
            180.0,
            "rotation_step_deg (0 for none)",
        )?;
    }
    if algorithm == NestAlgorithm::Voxel {
        check_range(voxel_mm, 0.1, 10.0, "voxel_mm")?;
    }
    if !(page.width() > 0.0
        && page.height() > 0.0
        && page.width().is_finite()
        && page.height().is_finite())
    {
        return invalid("the page has no area".to_string());
    }
    let mut pieces: Vec<Piece> = collect_pieces(doc)
        .into_iter()
        .filter(|p| p.shape_ids.iter().any(|id| ids.contains(id)))
        .collect();
    // A placed image in `ids` is a piece too: its alpha is the outline the packer reserves, so
    // the margin around a cutout stops taking material.
    for id in ids {
        if pieces.iter().any(|p| p.shape_ids.contains(id)) {
            continue;
        }
        let Some(image) = doc.get_image(*id) else {
            continue;
        };
        if !(image.width_mm > 0.0 && image.height_mm > 0.0) {
            continue;
        }
        let cell = if algorithm == NestAlgorithm::Voxel {
            voxel_mm
        } else {
            1.0
        };
        pieces.push(image_piece(image, cell));
    }
    if pieces.is_empty() {
        return invalid("no visible shapes or images to nest".to_string());
    }
    if pieces.len() > MAX_PIECES {
        return invalid(format!("more than {MAX_PIECES} pieces to nest"));
    }
    let angles = angles(rotation_step_deg, true);
    if algorithm == NestAlgorithm::Voxel {
        // craft-nest packs in the order it is given: big pieces first leave the gaps for the
        // small ones, the same policy the box packer applies below.
        let mut order: Vec<usize> = (0..pieces.len()).collect();
        order.sort_by(|&a, &b| {
            let area = |i: usize| pieces.get(i).map_or(0.0, |p| p.bounds.area());
            area(b).total_cmp(&area(a))
        });
        let parts: Vec<Part<'_>> = order
            .iter()
            .filter_map(|&i| pieces.get(i))
            .map(|p| Part::new(&p.paths, p.bounds))
            .collect();
        let voxel_options = voxel::Options::new(voxel_mm)
            .with_angles(voxel_angles(rotation_step_deg))
            .with_spacing(spacing_mm);
        if let Some(packed) = voxel::pack(&parts, page, &voxel_options)
            && packed.unplaced.is_empty()
            && packed.placed.len() == pieces.len()
        {
            let (moves, images) = placement(pieces.as_slice(), page, |i| {
                order
                    .iter()
                    .position(|&piece| piece == i)
                    .and_then(|at| packed.placed.iter().find(|p| p.index == at))
                    .map(|p| (p.x, p.y, p.deg))
            });
            return Ok(NestOutcome {
                moves,
                images,
                algorithm: NestAlgorithm::Voxel,
            });
        }
        // The voxel grid can be too large or lose a thin feature; the bounding-box skyline is
        // the reliable fallback.
    }
    let packer = Packer {
        area: page,
        spacing: spacing_mm,
        nest: true,
        angles,
    };
    let all: Vec<usize> = (0..pieces.len()).collect();
    let bins = packer.pack(&pieces, &all)?;
    let [bin] = bins.as_slice() else {
        return invalid(
            "the shapes and images do not all fit on the page; make the page larger".to_string(),
        );
    };
    let (moves, images) = placement(pieces.as_slice(), page, |i| {
        bin.placed
            .iter()
            .find(|p| p.piece == i)
            .map(|p| (p.x, p.y, p.deg))
    });
    Ok(NestOutcome {
        moves,
        images,
        algorithm: NestAlgorithm::BoundingBox,
    })
}

/// A mat before it is laid out.
struct MatDraft {
    key: MatKey,
    /// The manual mat number that made it, if any.
    manual: Option<u32>,
    members: Vec<usize>,
    /// The placements and the packer that made them, kept from the automatic pass; `None`
    /// once manual pieces join (or for a manual mat), so the mat is laid out again.
    packed: Option<(Vec<Placed>, Option<NestAlgorithm>)>,
}

/// The document changes the packer's answer implies: shapes get a path map, images their
/// unturned origin and absolute turn. `spot` is a piece's `(x, y, degrees)` from its packer.
fn placement(
    pieces: &[Piece],
    page: Rect,
    spot: impl Fn(usize) -> Option<(f64, f64, f64)>,
) -> (Vec<(Vec<u64>, Affine)>, Vec<ImageMove>) {
    let mut moves = Vec::with_capacity(pieces.len());
    let mut images = Vec::new();
    for (index, piece) in pieces.iter().enumerate() {
        let Some((x, y, deg)) = spot(index) else {
            continue;
        };
        let (rot, rb) = piece.rotated(deg);
        let (px, py) = (page.x0 + x, page.y0 + y);
        let map = Affine::translate((px - rb.x0, py - rb.y0)) * rot;
        match piece.image {
            Some(image) => {
                // The packer turned the silhouette about its bounds; the image turns it by drawing
                // it at an angle about its own centre, so the centre follows the same map and the
                // angle is the packer's plus the turn the image already carried.
                let centre = map * image.centre;
                images.push(ImageMove {
                    id: image.id,
                    x_mm: centre.x - image.width / 2.0,
                    y_mm: centre.y - image.height / 2.0,
                    rotation_deg: piece.turn_deg + deg,
                });
            }
            None => moves.push((piece.shape_ids.clone(), map)),
        }
    }
    (moves, images)
}

/// A placed image as a nestable piece: its alpha silhouette in document millimetres, turned by
/// the placement it already carries. Pixels that do not decode leave the rectangle.
fn image_piece(image: &stencilcraft_doc::RasterImage, cell_mm: f64) -> Piece {
    let mut paths = silhouette(image, cell_mm);
    if paths.is_empty() {
        paths.push(rectangle(image));
    }
    let turn = Affine::rotate_about(image.rotation_deg.to_radians(), image.centre());
    let paths: Vec<BezPath> = paths.iter().map(|path| turn * path.clone()).collect();
    let bounds = paths
        .iter()
        .filter_map(stencilcraft_geom::bounds_of_shape)
        .reduce(|a, b| a.union(b))
        .unwrap_or_else(|| rectangle(image).bounding_box());
    Piece {
        shape_ids: vec![image.id],
        copy: 0,
        key: MatKey {
            print_then_cut: false,
            material: None,
            color: None,
        },
        manual: None,
        paths,
        bounds,
        image: Some(ImagePiece {
            id: image.id,
            centre: image.centre(),
            width: image.width_mm,
            height: image.height_mm,
        }),
        turn_deg: image.rotation_deg,
    }
}

/// The image's placement as a closed rectangle, for an image whose pixels leave no silhouette.
fn rectangle(image: &stencilcraft_doc::RasterImage) -> BezPath {
    let rect = Rect::new(
        image.x_mm,
        image.y_mm,
        image.x_mm + image.width_mm,
        image.y_mm + image.height_mm,
    );
    let mut path = BezPath::new();
    path.move_to(rect.origin());
    path.line_to((rect.x1, rect.y0));
    path.line_to((rect.x1, rect.y1));
    path.line_to((rect.x0, rect.y1));
    path.close_path();
    path
}

/// The image's opaque area as closed paths in document millimetres, traced at about one sample
/// per `cell_mm`: a photograph costs no more detail than the packer can use.
fn silhouette(image: &stencilcraft_doc::RasterImage, cell_mm: f64) -> Vec<BezPath> {
    let Ok(pixels) = stencilcraft_raster::image_pixels(image) else {
        return Vec::new();
    };
    let (w, h) = (pixels.width(), pixels.height());
    if w < 2 || h < 2 || cell_mm <= 0.0 {
        return Vec::new();
    }
    let per_pixel = image.width_mm / f64::from(w);
    let step = if per_pixel > 0.0 {
        (cell_mm / per_pixel).ceil().max(1.0) as u32
    } else {
        1
    };
    let (sw, sh) = (w.div_ceil(step), h.div_ceil(step));
    if sw < 2 || sh < 2 {
        return Vec::new();
    }
    // Each sample keeps the most opaque pixel of its `step` × `step` block, so the outline
    // never falls inside the artwork: an edge block or a line thinner than a block is reserved
    // rather than lost between samples, and packed images cannot overlap where they print.
    let mut small = stencilcraft_raster::RgbaImage::new(sw, sh);
    for y in 0..sh {
        for x in 0..sw {
            let mut alpha = 0u8;
            for py in (y * step)..((y + 1) * step).min(h) {
                for px in (x * step)..((x + 1) * step).min(w) {
                    alpha = alpha.max(pixels.get_pixel(px, py)[3]);
                }
            }
            small.put_pixel(
                x,
                y,
                craft_raster_codecs::common::Pixel::from([0, 0, 0, alpha]),
            );
        }
    }
    let options = stencilcraft_raster::TraceOptions {
        alpha: true,
        despeckle: 1,
        smoothing: 0.0,
        ..stencilcraft_raster::TraceOptions::default()
    };
    let Ok(traced) = stencilcraft_raster::trace(&small, &options) else {
        return Vec::new();
    };
    // One sample is a whole block of the source, so it maps back at the block's true size; the
    // last, partial block reaches a little past the image, which only reserves more.
    let (sx, sy) = (
        image.width_mm * f64::from(step) / f64::from(w),
        image.height_mm * f64::from(step) / f64::from(h),
    );
    let map = |p: Point| Point::new(image.x_mm + p.x * sx, image.y_mm + p.y * sy);
    traced
        .contours
        .iter()
        .map(|contour| stencilcraft_raster::contour_path(contour, options.corner_threshold, map))
        .filter(|path| !path.elements().is_empty())
        .collect()
}

/// Lays the document's pieces onto mats.
pub fn layout_mats(doc: &Document, options: &MatOptions) -> Result<MatLayout> {
    let profile = validate(options)?;
    let base = collect_pieces(doc);
    if base.len().saturating_mul(options.copies as usize) > MAX_PIECES {
        return invalid(format!(
            "{} pieces × {} copies is more than {MAX_PIECES}",
            base.len(),
            options.copies
        ));
    }
    let mut pieces: Vec<Piece> = Vec::new();
    for copy in 0..options.copies {
        for p in &base {
            pieces.push(Piece {
                shape_ids: p.shape_ids.clone(),
                copy,
                key: p.key.clone(),
                manual: p.manual,
                paths: p.paths.clone(),
                bounds: p.bounds,
                image: p.image,
                turn_deg: p.turn_deg,
            });
        }
    }
    let cut_pieces: Vec<&Piece> = pieces.iter().filter(|p| !p.key.print_then_cut).collect();
    let (size, area, min_len, trail) = cut_area(profile, options, &cut_pieces)?;
    let print_area = crate::print::art_area(&options.page, profile);
    let packer = |print: bool| Packer {
        area: if print { print_area } else { area },
        spacing: options.spacing_mm,
        nest: options.nest,
        angles: angles(options.rotation_step_deg, options.nest),
    };

    // Automatic mats, one run per key in order of first appearance; manual pieces wait.
    let mut keys: Vec<MatKey> = Vec::new();
    for p in pieces.iter().filter(|p| p.manual.is_none()) {
        if !keys.contains(&p.key) {
            keys.push(p.key.clone());
        }
    }
    let mut mats: Vec<MatDraft> = Vec::new();
    for key in keys {
        let members: Vec<usize> = (0..pieces.len())
            .filter(|&i| {
                pieces
                    .get(i)
                    .is_some_and(|p| p.manual.is_none() && p.key == key)
            })
            .collect();
        let packer = packer(key.print_then_cut);
        let (sheets, algorithm) = pack_group(options, &packer, &pieces, &members, false)?;
        for sheet in sheets {
            mats.push(MatDraft {
                key: key.clone(),
                manual: None,
                members: sheet.iter().map(|p| p.piece).collect(),
                packed: Some((sheet, algorithm)),
            });
        }
    }
    // Manual moves: onto an existing mat (re-laid with the newcomers) or a new one.
    let mut manual: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
    for (i, p) in pieces.iter().enumerate() {
        if let Some(m) = p.manual {
            manual.entry(m).or_default().push(i);
        }
    }
    let auto_count = mats.len();
    for (number, moved) in manual {
        let target = usize::try_from(number).ok().filter(|&n| n < auto_count);
        match target.and_then(|n| mats.get_mut(n)) {
            Some(mat) => {
                mat.members.extend(moved);
                mat.manual = Some(number);
                mat.packed = None;
            }
            None => {
                let key = moved
                    .first()
                    .and_then(|&i| pieces.get(i))
                    .map(|p| p.key.clone())
                    .unwrap_or(MatKey {
                        print_then_cut: false,
                        material: None,
                        color: None,
                    });
                mats.push(MatDraft {
                    key,
                    manual: Some(number),
                    members: moved,
                    packed: None,
                });
            }
        }
    }

    let mut out: Vec<MatPlan> = Vec::new();
    for MatDraft {
        key,
        manual,
        members,
        packed,
    } in mats
    {
        let packer = packer(key.print_then_cut);
        let (sheets, algorithm) = match packed {
            Some((sheet, algorithm)) => (vec![sheet], algorithm),
            None => pack_group(options, &packer, &pieces, &members, manual.is_some())?,
        };
        if manual.is_some() && sheets.len() > 1 {
            return invalid(format!(
                "the pieces moved to mat {} do not fit on one mat",
                manual.unwrap_or_default()
            ));
        }
        for sheet in sheets {
            let index = out.len();
            let mirror = if options.mirror_on.contains(&index) {
                true
            } else if options.mirror_off.contains(&index) {
                false
            } else {
                auto_mirror(&key)
            };
            let region = packer.area;
            let mut placements = Vec::new();
            let mut used: f64 = 0.0;
            for placed in &sheet {
                let Some(piece) = pieces.get(placed.piece) else {
                    continue;
                };
                // The mat is y down, like the document, so a piece only moves and turns.
                let (mut map, mut bounds) = if let Some(map) = placed.affine {
                    let b = piece
                        .paths
                        .iter()
                        .filter_map(|p| stencilcraft_geom::bounds_of_shape(&(map * p.clone())))
                        .reduce(|a, b| a.union(b))
                        .unwrap_or_else(|| map.transform_rect_bbox(piece.bounds));
                    (map, [b.x0, b.y0, b.x1, b.y1])
                } else {
                    let (rot, rb) = piece.rotated(placed.deg);
                    let (px, py) = (region.x0 + placed.x, region.y0 + placed.y);
                    (
                        Affine::translate((px - rb.x0, py - rb.y0)) * rot,
                        [px, py, px + rb.width(), py + rb.height()],
                    )
                };
                if mirror {
                    let flip = Affine::new([-1.0, 0.0, 0.0, 1.0, region.x0 + region.x1, 0.0]);
                    map = flip * map;
                    bounds = [
                        region.x0 + region.x1 - bounds[2],
                        bounds[1],
                        region.x0 + region.x1 - bounds[0],
                        bounds[3],
                    ];
                }
                used = used.max(bounds[3]);
                placements.push(Placement {
                    shape_ids: piece.shape_ids.clone(),
                    copy: piece.copy,
                    rotation_deg: placed.deg,
                    transform: map.as_coeffs(),
                    bounds,
                });
            }
            placements.sort_by(|a, b| a.bounds[1].total_cmp(&b.bounds[1]));
            let (size, width, length) = if key.print_then_cut {
                (
                    "page".to_string(),
                    options.page.width_mm,
                    options.page.height_mm,
                )
            } else if options.mat_free {
                (size.clone(), area.x1, (used + trail).max(min_len))
            } else {
                (size.clone(), area.width(), area.height())
            };
            out.push(MatPlan {
                index,
                key: key.clone(),
                manual,
                size,
                width_mm: width,
                length_mm: length,
                used_length_mm: used,
                mirror,
                area: [region.x0, region.y0, region.x1, region.y1],
                algorithm,
                placements,
            });
        }
    }
    Ok(MatLayout {
        machine: profile.id.to_string(),
        mats: out,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::rect;

    #[test]
    fn mat_groups_file_parses() {
        let groups = crate::machines::mat_groups();
        assert!(groups.is_ok(), "{:?}", groups.as_ref().err());
    }

    #[test]
    fn every_machine_mat_group_is_declared() {
        for profile in crate::MACHINES.iter() {
            assert!(!profile.mats.is_empty(), "{} has no mats", profile.id);
        }
    }

    fn doc_with(rects: &[(f64, f64, f64, f64)]) -> Document {
        let mut doc = Document::default();
        for &(x, y, w, h) in rects {
            doc.push_shape(0, rect(x, y, w, h)).unwrap();
        }
        doc
    }

    fn overlaps(a: &[f64; 4], b: &[f64; 4]) -> bool {
        a[0] < b[2] - 1e-6 && b[0] < a[2] - 1e-6 && a[1] < b[3] - 1e-6 && b[1] < a[3] - 1e-6
    }

    fn check_inside_and_apart(layout: &MatLayout) {
        for mat in &layout.mats {
            for (i, p) in mat.placements.iter().enumerate() {
                assert!(p.bounds[0] >= mat.area[0] - 1e-6 && p.bounds[2] <= mat.area[2] + 1e-6);
                assert!(p.bounds[1] >= mat.area[1] - 1e-6 && p.bounds[3] <= mat.area[3] + 1e-6);
                for q in &mat.placements[i + 1..] {
                    assert!(!overlaps(&p.bounds, &q.bounds), "{p:?} overlaps {q:?}");
                }
            }
        }
    }

    #[test]
    fn layout_keeps_pieces_on_the_mat_and_apart() {
        let doc = doc_with(&[
            (0.0, 0.0, 100.0, 50.0),
            (10.0, 10.0, 80.0, 120.0),
            (0.0, 0.0, 30.0, 30.0),
        ]);
        for nest in [false, true] {
            let options = MatOptions {
                copies: 6,
                nest,
                ..MatOptions::default()
            };
            let layout = layout_mats(&doc, &options).unwrap();
            let total: usize = layout.mats.iter().map(|m| m.placements.len()).sum();
            assert_eq!(total, 18);
            check_inside_and_apart(&layout);
        }
    }

    #[test]
    fn placements_map_shapes_onto_their_boxes() {
        let doc = doc_with(&[(500.0, 500.0, 40.0, 20.0)]);
        let layout = layout_mats(&doc, &MatOptions::default()).unwrap();
        let p = &layout.mats[0].placements[0];
        let mapped = p.affine() * crate::tests::member(&doc, 0, 0).path.clone();
        let b = stencilcraft_geom::bounds_of_shape(&mapped).unwrap();
        assert!((b.x0 - p.bounds[0]).abs() < 1e-6 && (b.y1 - p.bounds[3]).abs() < 1e-6);
        assert_eq!(p.bounds, [0.0, 0.0, 40.0, 20.0]);
    }

    #[test]
    fn nesting_on_the_page_packs_the_selection_inside_it() {
        // Three 40 × 40 squares spread far apart, and one left out of the selection.
        let doc = doc_with(&[
            (0.0, 500.0, 40.0, 40.0),
            (300.0, 500.0, 40.0, 40.0),
            (600.0, 500.0, 40.0, 40.0),
            (900.0, 500.0, 40.0, 40.0),
        ]);
        let all: Vec<u64> = doc.shapes().map(|s| s.id).collect();
        let ids = all[..3].to_vec();
        let page = Rect::new(0.0, 0.0, 100.0, 100.0);
        let outcome =
            nest_on_page(&doc, &ids, page, 2.0, 0.0, NestAlgorithm::BoundingBox, 0.0).unwrap();
        assert_eq!(outcome.algorithm, NestAlgorithm::BoundingBox);
        let moves = outcome.moves;
        assert_eq!(moves.len(), 3, "only the selection");
        for (shape_ids, map) in &moves {
            let path = &doc.get_shape(shape_ids[0]).unwrap().path;
            let b = stencilcraft_geom::bounds_of_shape(&(*map * path.clone())).unwrap();
            assert!(
                b.x0 >= -1e-6 && b.y0 >= -1e-6 && b.x1 <= 100.0 + 1e-6 && b.y1 <= 100.0 + 1e-6,
                "{b:?}"
            );
        }
        // Too many for the page is an error, not an overflow.
        let tiny = Rect::new(0.0, 0.0, 50.0, 50.0);
        assert!(nest_on_page(&doc, &ids, tiny, 2.0, 0.0, NestAlgorithm::BoundingBox, 0.0).is_err());
        assert!(
            nest_on_page(
                &doc,
                &ids,
                page,
                f64::NAN,
                0.0,
                NestAlgorithm::BoundingBox,
                0.0
            )
            .is_err()
        );
    }

    #[test]
    fn voxel_angles_cover_a_full_turn() {
        assert_eq!(voxel_angles(0.0), vec![0.0]);
        assert_eq!(voxel_angles(180.0), vec![0.0, 180.0]);
        assert_eq!(voxel_angles(90.0), vec![0.0, 90.0, 180.0, 270.0]);
        let fine = voxel_angles(5.0);
        assert_eq!(fine.len(), MAX_ROTATIONS);
        assert_eq!(fine.first(), Some(&0.0));
        assert!(fine.last().is_some_and(|last| *last < 360.0));
    }

    #[test]
    fn voxel_angles_keep_a_step_that_does_not_divide_the_cap() {
        let rotations = voxel_angles(7.0);
        assert!(rotations.len() <= MAX_ROTATIONS);
        for deg in &rotations {
            let steps = deg / 7.0;
            assert!(
                (steps - steps.round()).abs() < 1e-9,
                "{deg} is not a multiple of 7"
            );
        }
        for pair in rotations.windows(2) {
            let delta = pair[1] - pair[0];
            let steps = delta / 7.0;
            assert!(
                delta > 0.0 && (steps - steps.round()).abs() < 1e-9,
                "{delta} is not a positive multiple of 7"
            );
        }
    }

    #[test]
    fn box_angles_keep_a_step_that_does_not_divide_the_cap() {
        let rotations = angles(7.0, true);
        assert!(!rotations.is_empty() && rotations.len() <= MAX_ROTATIONS);
        for deg in &rotations {
            let steps = deg / 7.0;
            assert!(
                (steps - steps.round()).abs() < 1e-9,
                "{deg} is not a multiple of 7"
            );
            assert!(*deg < 180.0);
        }
        for pair in rotations.windows(2) {
            let delta = pair[1] - pair[0];
            let steps = delta / 7.0;
            assert!(
                delta > 0.0 && (steps - steps.round()).abs() < 1e-9,
                "{delta} is not a positive multiple of 7"
            );
        }
    }

    #[test]
    fn voxel_nesting_uses_a_concave_gap_the_boxes_cannot() {
        // Two L pieces: the bounding boxes overlap, but the Ls can share the concavity.
        let mut l = BezPath::new();
        l.move_to((0.0, 0.0));
        l.line_to((60.0, 0.0));
        l.line_to((60.0, 20.0));
        l.line_to((20.0, 20.0));
        l.line_to((20.0, 60.0));
        l.line_to((0.0, 60.0));
        l.close_path();
        let mut doc = Document::default();
        doc.push_shape(0, l.clone()).unwrap();
        doc.push_shape(0, l).unwrap();
        let ids: Vec<u64> = doc.shapes().map(|s| s.id).collect();
        let page = Rect::new(0.0, 0.0, 80.0, 100.0);
        assert!(
            nest_on_page(&doc, &ids, page, 0.0, 0.0, NestAlgorithm::BoundingBox, 0.0).is_err(),
            "bounding boxes do not fit"
        );
        assert!(
            nest_on_page(&doc, &ids, page, 0.0, 0.0, NestAlgorithm::Voxel, 0.0).is_err(),
            "0 mm is not a voxel cell"
        );
        let outcome = nest_on_page(&doc, &ids, page, 0.0, 0.0, NestAlgorithm::Voxel, 1.0).unwrap();
        assert_eq!(outcome.algorithm, NestAlgorithm::Voxel);
        let moves = outcome.moves;
        assert_eq!(moves.len(), 2);
        for (shape_ids, map) in &moves {
            let path = &doc.get_shape(shape_ids[0]).unwrap().path;
            let b = stencilcraft_geom::bounds_of_shape(&(*map * path.clone())).unwrap();
            assert!(
                b.x0 >= -1e-6 && b.y0 >= -1e-6 && b.x1 <= 80.0 + 1e-6 && b.y1 <= 100.0 + 1e-6,
                "{b:?}"
            );
        }
    }

    #[test]
    fn voxel_nesting_places_the_big_piece_first_whatever_the_document_order() {
        // Same raster area, different bounding boxes: the rectangle and the L cover 2000 mm²
        // each, but the L's box is 60 × 60. An area sort cannot tell them apart, so only this
        // layer's sort by bounds puts the L first. The rectangle is first in the document.
        let rect = |w: f64, h: f64| {
            let mut p = BezPath::new();
            p.move_to((0.0, 0.0));
            p.line_to((w, 0.0));
            p.line_to((w, h));
            p.line_to((0.0, h));
            p.close_path();
            p
        };
        let mut doc = Document::default();
        doc.push_shape(0, rect(40.0, 50.0)).unwrap();
        let mut l = BezPath::new();
        l.move_to((0.0, 0.0));
        l.line_to((60.0, 0.0));
        l.line_to((60.0, 20.0));
        l.line_to((20.0, 20.0));
        l.line_to((20.0, 60.0));
        l.line_to((0.0, 60.0));
        l.close_path();
        doc.push_shape(0, l).unwrap();
        let ids: Vec<u64> = doc.shapes().map(|s| s.id).collect();
        let [rect_id, l_id] = ids[..] else {
            panic!("two shapes");
        };
        let page = Rect::new(0.0, 0.0, 100.0, 60.0);
        let outcome = nest_on_page(&doc, &ids, page, 0.0, 0.0, NestAlgorithm::Voxel, 1.0).unwrap();
        assert_eq!(outcome.algorithm, NestAlgorithm::Voxel);
        // Both pieces move, each transform under its own shape id.
        assert_eq!(outcome.moves.len(), 2);
        let (_, l_map) = outcome
            .moves
            .iter()
            .find(|(ids, _)| ids == &[l_id])
            .expect("the L is moved");
        let (_, rect_map) = outcome
            .moves
            .iter()
            .find(|(ids, _)| ids == &[rect_id])
            .expect("the rectangle is moved");
        let corner = |id: u64, map: &Affine| {
            let path = &doc.get_shape(id).unwrap().path;
            stencilcraft_geom::bounds_of_shape(&(*map * path.clone())).unwrap()
        };
        let l = corner(l_id, l_map);
        let r = corner(rect_id, rect_map);
        assert!(l.x0.abs() < 1e-6 && l.y0.abs() < 1e-6, "{l:?}");
        assert!(r.x0 > 1.0 || r.y0 > 1.0, "{r:?}");
    }

    #[test]
    fn a_silhouette_keeps_a_line_thinner_than_one_sample() {
        use craft_raster_codecs::common::{Pixel, Pixels};
        // 120 px over 40 mm with a 1 mm cell samples blocks of 3 × 3 px. A one-pixel column at
        // x = 61 falls between the blocks' first pixels (60, 63), yet it prints and is reserved.
        let mut pixels = Pixels::from_pixel(120, 120, Pixel([0, 0, 0, 0]));
        for y in 30..90 {
            pixels.put_pixel(61, y, Pixel([0, 0, 0, 255]));
        }
        let image = stencilcraft_doc::RasterImage {
            id: 1,
            name: "line.png".into(),
            x_mm: 0.0,
            y_mm: 0.0,
            width_mm: 40.0,
            height_mm: 40.0,
            rotation_deg: 0.0,
            width_px: 120,
            height_px: 120,
            png_base64: stencilcraft_raster::encode_png_base64(&pixels)
                .unwrap()
                .into(),
            original_png_base64: None,
        };
        let paths = silhouette(&image, 1.0);
        let bounds = paths
            .iter()
            .map(Shape::bounding_box)
            .reduce(|a, b| a.union(b))
            .expect("the line is traced");
        // The line covers 20.33–20.67 mm across and 10–30 mm down.
        assert!(
            bounds.x0 <= 61.0 / 3.0 + 1e-6 && bounds.x1 >= 62.0 / 3.0 - 1e-6,
            "{bounds:?}"
        );
        assert!(
            bounds.y0 <= 10.0 + 1e-6 && bounds.y1 >= 30.0 - 1e-6,
            "{bounds:?}"
        );
    }

    #[test]
    fn nesting_packs_an_image_by_its_alpha_silhouette() {
        use craft_raster_codecs::common::{Pixel, Pixels};
        // Two 40 × 40 placements whose pixels only cover the middle 20 × 20: the frames
        // cannot sit side by side on a 60 × 40 page, but their silhouettes can.
        let mut pixels = Pixels::from_pixel(40, 40, Pixel([0, 0, 0, 0]));
        for y in 10..30 {
            for x in 10..30 {
                pixels.put_pixel(x, y, Pixel([0, 0, 0, 255]));
            }
        }
        let png = stencilcraft_raster::encode_png_base64(&pixels).unwrap();
        let mut doc = Document::default();
        let mut ids = Vec::new();
        for i in 0..2 {
            ids.push(
                doc.push_image(stencilcraft_doc::RasterImage {
                    id: 0,
                    name: format!("block-{i}.png"),
                    x_mm: 0.0,
                    y_mm: 0.0,
                    width_mm: 40.0,
                    height_mm: 40.0,
                    rotation_deg: 0.0,
                    width_px: 40,
                    height_px: 40,
                    png_base64: png.clone().into(),
                    original_png_base64: None,
                })
                .unwrap(),
            );
        }
        let page = Rect::new(0.0, 0.0, 60.0, 40.0);
        for algorithm in [NestAlgorithm::BoundingBox, NestAlgorithm::Voxel] {
            let outcome = nest_on_page(&doc, &ids, page, 0.0, 0.0, algorithm, 1.0).unwrap();
            assert!(outcome.moves.is_empty(), "images move as placements");
            assert_eq!(outcome.images.len(), 2, "{algorithm:?}");
            // The solid centres are on the page and the frames overlap: the transparent
            // margin was not reserved.
            let mut centres: Vec<f64> = Vec::new();
            for image in &outcome.images {
                let (cx, cy) = (image.x_mm + 20.0, image.y_mm + 20.0);
                assert!(
                    cx - 10.0 >= -1e-6
                        && cy - 10.0 >= -1e-6
                        && cx + 10.0 <= 60.0 + 1e-6
                        && cy + 10.0 <= 40.0 + 1e-6,
                    "{image:?} puts its pixels off the page"
                );
                centres.push(cx);
            }
            centres.sort_by(f64::total_cmp);
            assert!(
                (centres[1] - centres[0] - 20.0).abs() < 1e-6,
                "{algorithm:?}: {centres:?}"
            );
        }
    }

    #[test]
    fn nest_reports_the_packer_that_actually_placed_the_pieces() {
        // A 10 mm cell on an 8 mm page leaves no columns, so voxel packing declines and
        // the bounding boxes place both squares.
        let mut doc = Document::default();
        for x in [0.0, 4.0] {
            let mut square = BezPath::new();
            square.move_to((x, 0.0));
            square.line_to((x + 4.0, 0.0));
            square.line_to((x + 4.0, 4.0));
            square.line_to((x, 4.0));
            square.close_path();
            doc.push_shape(0, square).unwrap();
        }
        let ids: Vec<u64> = doc.shapes().map(|s| s.id).collect();
        let page = Rect::new(0.0, 0.0, 8.0, 8.0);
        let outcome = nest_on_page(&doc, &ids, page, 0.0, 0.0, NestAlgorithm::Voxel, 10.0).unwrap();
        assert_eq!(outcome.algorithm, NestAlgorithm::BoundingBox);
        assert_eq!(outcome.moves.len(), 2);
    }

    #[test]
    fn nesting_uses_less_roll_than_the_plain_layout() {
        // Tall thin strips and small squares: columns waste the width, nesting fills it.
        let mut rects = Vec::new();
        for i in 0..6 {
            rects.push((i as f64 * 50.0, 0.0, 20.0, 150.0));
            rects.push((i as f64 * 50.0, 200.0, 40.0, 40.0));
        }
        let doc = doc_with(&rects);
        let plain = MatOptions {
            mat_free: true,
            ..MatOptions::default()
        };
        let nested = MatOptions {
            nest: true,
            ..plain.clone()
        };
        let a = layout_mats(&doc, &plain).unwrap();
        let b = layout_mats(&doc, &nested).unwrap();
        check_inside_and_apart(&b);
        assert_eq!(a.mats.len(), 1);
        assert_eq!(b.mats.len(), 1);
        assert!(
            b.mats[0].used_length_mm < a.mats[0].used_length_mm,
            "nested {} vs plain {}",
            b.mats[0].used_length_mm,
            a.mats[0].used_length_mm
        );
    }

    #[test]
    fn rotation_steps_fit_a_diagonal_strip() {
        // A 45° strip only fits a narrow roll when nesting may turn it.
        let mut p = BezPath::new();
        p.move_to((0.0, 0.0));
        p.line_to((150.0, 150.0));
        p.line_to((145.0, 155.0));
        p.line_to((-5.0, 5.0));
        p.close_path();
        let mut doc = Document::default();
        doc.push_shape(0, p).unwrap();
        let options = MatOptions {
            machine: "cricut-joy".to_string(),
            mat_free: true,
            nest: true,
            rotation_step_deg: 45.0,
            ..MatOptions::default()
        };
        let layout = layout_mats(&doc, &options).unwrap();
        assert_eq!(layout.mats[0].placements[0].rotation_deg, 45.0);
        let upright = MatOptions {
            rotation_step_deg: 0.0,
            ..options
        };
        assert!(layout_mats(&doc, &upright).is_err());
    }

    #[test]
    fn mats_split_by_material_and_attach_stays_together() {
        let mut doc = doc_with(&[
            (0.0, 0.0, 10.0, 10.0),
            (50.0, 50.0, 10.0, 10.0),
            (0.0, 0.0, 5.0, 5.0),
        ]);
        doc.get_shape_mut(doc.layers[0].members[0])
            .unwrap()
            .production
            .attach = Some(1);
        doc.get_shape_mut(doc.layers[0].members[1])
            .unwrap()
            .production
            .attach = Some(1);
        doc.get_shape_mut(doc.layers[0].members[2])
            .unwrap()
            .production
            .material = Some("Everyday Iron-On".to_string());
        let layout = layout_mats(&doc, &MatOptions::default()).unwrap();
        assert_eq!(layout.mats.len(), 2);
        assert_eq!(layout.mats[0].placements.len(), 1);
        assert_eq!(layout.mats[0].placements[0].shape_ids, vec![1, 2]);
        // Attached shapes keep their relative offset (60 mm box).
        let b = layout.mats[0].placements[0].bounds;
        assert!((b[2] - b[0] - 60.0).abs() < 1e-6);
        assert!(!layout.mats[0].mirror);
        assert!(layout.mats[1].mirror, "iron-on mirrors automatically");
        let off = MatOptions {
            mirror_off: vec![1],
            mirror_on: vec![0],
            ..MatOptions::default()
        };
        let layout = layout_mats(&doc, &off).unwrap();
        assert!(layout.mats[0].mirror && !layout.mats[1].mirror);
    }

    #[test]
    fn manual_mat_and_size_limits() {
        let mut doc = doc_with(&[(0.0, 0.0, 10.0, 10.0), (0.0, 0.0, 20.0, 20.0)]);
        doc.get_shape_mut(doc.layers[0].members[1])
            .unwrap()
            .production
            .mat = Some(5);
        let layout = layout_mats(&doc, &MatOptions::default()).unwrap();
        assert_eq!(layout.mats.len(), 2);
        assert_eq!(layout.mats[1].manual, Some(5));
        doc.get_shape_mut(doc.layers[0].members[1])
            .unwrap()
            .production
            .mat = Some(0);
        let layout = layout_mats(&doc, &MatOptions::default()).unwrap();
        assert_eq!(layout.mats.len(), 1);
        assert_eq!(layout.mats[0].placements.len(), 2);

        let big = doc_with(&[(0.0, 0.0, 400.0, 400.0)]);
        let err = layout_mats(&big, &MatOptions::default()).unwrap_err();
        assert!(err.to_string().contains("does not fit"), "{err}");
        let joy = MatOptions {
            machine: "cricut-joy".to_string(),
            ..MatOptions::default()
        };
        let small = doc_with(&[(0.0, 0.0, 100.0, 200.0)]);
        let layout = layout_mats(&small, &joy).unwrap();
        assert_eq!(layout.mats[0].size, "4.5x12");
        assert!(
            layout_mats(
                &small,
                &MatOptions {
                    copies: 0,
                    ..MatOptions::default()
                }
            )
            .is_err()
        );
        assert!(
            layout_mats(
                &small,
                &MatOptions {
                    machine: "x".into(),
                    ..MatOptions::default()
                }
            )
            .is_err()
        );
    }

    #[test]
    fn mat_free_reports_feed_length_with_roller_margins() {
        let doc = doc_with(&[(0.0, 0.0, 50.0, 30.0)]);
        let options = MatOptions {
            machine: "cricut-joy".to_string(),
            mat_free: true,
            ..MatOptions::default()
        };
        let layout = layout_mats(&doc, &options).unwrap();
        let mat = &layout.mats[0];
        assert_eq!(mat.size, "roll");
        assert!(
            (mat.placements[0].bounds[1] - 25.4).abs() < 1e-9,
            "1 in lead"
        );
        // 25.4 + 30 + 12.7 trail is under the 4 in minimum.
        assert!((mat.length_mm - 101.6).abs() < 1e-9);
    }

    /// An L: a `size` square box with arms `arm` thick along its top and left edges.
    fn l_path(x: f64, y: f64, size: f64, arm: f64) -> BezPath {
        let mut l = BezPath::new();
        l.move_to((x, y));
        l.line_to((x + size, y));
        l.line_to((x + size, y + arm));
        l.line_to((x + arm, y + arm));
        l.line_to((x + arm, y + size));
        l.line_to((x, y + size));
        l.close_path();
        l
    }

    /// The placement's shapes mapped onto the mat, flattened to closed polylines.
    fn outlines_on_mat(doc: &Document, p: &Placement) -> (Vec<BezPath>, Vec<Vec<kurbo::Point>>) {
        let mut paths = Vec::new();
        let mut lines = Vec::new();
        for id in &p.shape_ids {
            let path = p.affine() * doc.get_shape(*id).unwrap().cut_path().into_owned();
            let mut current: Vec<kurbo::Point> = Vec::new();
            kurbo::flatten(path.iter(), 0.01, |el| match el {
                kurbo::PathEl::MoveTo(q) => {
                    if current.len() > 1 {
                        lines.push(std::mem::take(&mut current));
                    }
                    current = vec![q];
                }
                kurbo::PathEl::LineTo(q) => current.push(q),
                kurbo::PathEl::ClosePath => {
                    if let Some(&first) = current.first() {
                        current.push(first);
                    }
                }
                _ => {}
            });
            if current.len() > 1 {
                lines.push(current);
            }
            paths.push(path);
        }
        (paths, lines)
    }

    fn cross(o: kurbo::Point, a: kurbo::Point, b: kurbo::Point) -> f64 {
        (a - o).cross(b - o)
    }

    fn segment_distance(a: kurbo::Line, b: kurbo::Line) -> f64 {
        use kurbo::ParamCurveNearest;
        let (d1, d2) = (cross(b.p0, b.p1, a.p0), cross(b.p0, b.p1, a.p1));
        let (d3, d4) = (cross(a.p0, a.p1, b.p0), cross(a.p0, a.p1, b.p1));
        if d1 * d2 < 0.0 && d3 * d4 < 0.0 {
            return 0.0;
        }
        [
            b.nearest(a.p0, 1e-9).distance_sq,
            b.nearest(a.p1, 1e-9).distance_sq,
            a.nearest(b.p0, 1e-9).distance_sq,
            a.nearest(b.p1, 1e-9).distance_sq,
        ]
        .into_iter()
        .fold(f64::INFINITY, f64::min)
        .sqrt()
    }

    /// Checks the real geometry on every mat: each piece inside the mat's area and inside its
    /// reported box, no piece inside or across another, and `spacing` between every two.
    fn check_geometry(doc: &Document, layout: &MatLayout, spacing: f64) {
        for mat in &layout.mats {
            let pieces: Vec<_> = mat
                .placements
                .iter()
                .map(|p| outlines_on_mat(doc, p))
                .collect();
            for (p, (paths, _)) in mat.placements.iter().zip(&pieces) {
                let b = paths
                    .iter()
                    .filter_map(stencilcraft_geom::bounds_of_shape)
                    .reduce(|a, b| a.union(b))
                    .unwrap();
                let a = mat.area;
                assert!(
                    b.x0 >= a[0] - 1e-6
                        && b.y0 >= a[1] - 1e-6
                        && b.x1 <= a[2] + 1e-6
                        && b.y1 <= a[3] + 1e-6,
                    "mat {}: {b:?} outside {a:?}",
                    mat.index
                );
                for (got, want) in [b.x0, b.y0, b.x1, b.y1].iter().zip(p.bounds) {
                    assert!((got - want).abs() < 1e-6, "{b:?} vs {:?}", p.bounds);
                }
            }
            for (i, (paths_a, lines_a)) in pieces.iter().enumerate() {
                for (paths_b, lines_b) in pieces.iter().skip(i + 1) {
                    for (lines, paths) in [(lines_a, paths_b), (lines_b, paths_a)] {
                        for point in lines.iter().flatten() {
                            assert!(
                                !paths.iter().any(|path| crate::contains(path, *point)),
                                "mat {}: {point:?} lies inside another piece",
                                mat.index
                            );
                        }
                    }
                    let mut nearest = f64::INFINITY;
                    for la in lines_a {
                        for lb in lines_b {
                            for sa in la.windows(2) {
                                for sb in lb.windows(2) {
                                    let d = segment_distance(
                                        kurbo::Line::new(sa[0], sa[1]),
                                        kurbo::Line::new(sb[0], sb[1]),
                                    );
                                    nearest = nearest.min(d);
                                }
                            }
                        }
                    }
                    assert!(
                        nearest >= spacing - 1e-6,
                        "mat {}: pieces {nearest} mm apart, want {spacing}",
                        mat.index
                    );
                }
            }
        }
    }

    fn voxel_options() -> MatOptions {
        MatOptions {
            mat: Some("12x12".to_string()),
            nest: true,
            algorithm: NestAlgorithm::Voxel,
            ..MatOptions::default()
        }
    }

    #[test]
    fn pieces_keep_their_way_up_on_the_mat() {
        let mut doc = Document::default();
        doc.push_shape(0, l_path(10.0, 10.0, 60.0, 20.0)).unwrap();
        let column = MatOptions::default();
        let boxes = MatOptions {
            nest: true,
            algorithm: NestAlgorithm::BoundingBox,
            ..MatOptions::default()
        };
        for base in [column, boxes, voxel_options()] {
            for mirror in [false, true] {
                let options = MatOptions {
                    rotation_step_deg: 0.0,
                    mirror_on: if mirror { vec![0] } else { Vec::new() },
                    ..base.clone()
                };
                let layout = layout_mats(&doc, &options).unwrap();
                let p = &layout.mats[0].placements[0];
                let [x0, y0, x1, _] = p.bounds;
                // The top edge of the piece stays its top edge; Mirror swaps left and right.
                let (left, right) = if mirror { (x1, x0) } else { (x0, x1) };
                for (corner, x) in [((10.0, 10.0), left), ((70.0, 10.0), right)] {
                    let on_mat = p.affine() * kurbo::Point::from(corner);
                    let off = on_mat.distance(kurbo::Point::new(x, y0));
                    assert!(off < 1e-6, "{corner:?} at {on_mat:?} in {p:?}");
                }
            }
        }
        // Turned pieces are turned, not flipped over. This strip is too long for the mat unless
        // it lies on the diagonal.
        let mut doc = Document::default();
        let strip = kurbo::Rect::new(0.0, 0.0, 330.0, 10.0).to_path(0.1);
        doc.push_shape(0, strip).unwrap();
        for base in [MatOptions::default(), voxel_options()] {
            let options = MatOptions {
                nest: true,
                rotation_step_deg: 45.0,
                ..base
            };
            let layout = layout_mats(&doc, &options).unwrap();
            let p = &layout.mats[0].placements[0];
            assert_ne!(p.rotation_deg % 180.0, 0.0, "{p:?}");
            let turn = Affine::rotate(p.rotation_deg.to_radians()).as_coeffs();
            for (got, want) in p.transform.iter().zip(turn).take(4) {
                assert!((got - want).abs() < 1e-9, "{p:?}");
            }
        }
    }

    #[test]
    fn voxel_mats_share_a_concave_gap_the_boxes_cannot() {
        // Two 200 mm Ls: their boxes cannot share a 292 mm mat, the Ls can.
        let mut doc = Document::default();
        doc.push_shape(0, l_path(0.0, 0.0, 200.0, 60.0)).unwrap();
        doc.push_shape(0, l_path(300.0, 0.0, 200.0, 60.0)).unwrap();
        let voxel = voxel_options();
        let boxes = MatOptions {
            algorithm: NestAlgorithm::BoundingBox,
            ..voxel.clone()
        };
        let by_box = layout_mats(&doc, &boxes).unwrap();
        let by_voxel = layout_mats(&doc, &voxel).unwrap();
        assert!(
            by_voxel.mats.len() < by_box.mats.len(),
            "voxel {} mats, boxes {}",
            by_voxel.mats.len(),
            by_box.mats.len()
        );
        assert!(
            by_box
                .mats
                .iter()
                .all(|m| m.algorithm == Some(NestAlgorithm::BoundingBox))
        );
        assert!(
            by_voxel
                .mats
                .iter()
                .all(|m| m.algorithm == Some(NestAlgorithm::Voxel))
        );
        check_geometry(&doc, &by_voxel, voxel.spacing_mm);
        check_geometry(&doc, &by_box, boxes.spacing_mm);
    }

    #[test]
    fn voxel_mats_keep_a_thin_arm_clear_of_other_pieces() {
        // A square with an arm 0.3 mm thick, under a third of a cell.
        let mut piece = BezPath::new();
        piece.move_to((0.0, 0.0));
        piece.line_to((30.0, 0.0));
        piece.line_to((30.0, 14.85));
        piece.line_to((80.0, 14.85));
        piece.line_to((80.0, 15.15));
        piece.line_to((30.0, 15.15));
        piece.line_to((30.0, 30.0));
        piece.line_to((0.0, 30.0));
        piece.close_path();
        let mut doc = Document::default();
        doc.push_shape(0, piece).unwrap();
        let options = MatOptions {
            copies: 24,
            spacing_mm: 2.0,
            ..voxel_options()
        };
        let layout = layout_mats(&doc, &options).unwrap();
        assert!(
            layout
                .mats
                .iter()
                .all(|m| m.algorithm == Some(NestAlgorithm::Voxel))
        );
        let placed: usize = layout.mats.iter().map(|m| m.placements.len()).sum();
        assert_eq!(placed, 24);
        check_geometry(&doc, &layout, options.spacing_mm);
    }

    #[test]
    fn voxel_mats_need_more_than_one_sheet() {
        let mut doc = Document::default();
        doc.push_shape(0, l_path(0.0, 0.0, 100.0, 30.0)).unwrap();
        let options = MatOptions {
            copies: 20,
            rotation_step_deg: 0.0,
            ..voxel_options()
        };
        let layout = layout_mats(&doc, &options).unwrap();
        assert!(layout.mats.len() > 1, "{} mats", layout.mats.len());
        let mut copies: Vec<u32> = layout
            .mats
            .iter()
            .flat_map(|m| m.placements.iter().map(|p| p.copy))
            .collect();
        copies.sort_unstable();
        assert_eq!(copies, (0..20).collect::<Vec<u32>>(), "each copy once");
        for mat in &layout.mats {
            assert_eq!(mat.algorithm, Some(NestAlgorithm::Voxel));
            assert!(mat.placements.iter().all(|p| p.rotation_deg == 0.0));
        }
        check_geometry(&doc, &layout, options.spacing_mm);
    }

    #[test]
    fn voxel_sheets_stop_after_the_first_sheet_when_one_sheet_is_asked() {
        // Two 60 mm squares do not share a 100 mm area, so they need two sheets.
        let mut doc = Document::default();
        for _ in 0..2 {
            let mut square = BezPath::new();
            square.move_to((0.0, 0.0));
            square.line_to((60.0, 0.0));
            square.line_to((60.0, 60.0));
            square.line_to((0.0, 60.0));
            square.close_path();
            doc.push_shape(0, square).unwrap();
        }
        let pieces = collect_pieces(&doc);
        let members: Vec<usize> = (0..pieces.len()).collect();
        let packer = Packer {
            area: Rect::new(0.0, 0.0, 100.0, 100.0),
            spacing: 0.0,
            nest: true,
            angles: vec![0.0],
        };
        let many = voxel_sheets(&packer, 1.0, 0.0, &pieces, &members, false).unwrap();
        assert_eq!(many.map(|sheets| sheets.len()), Some(2));
        let one = voxel_sheets(&packer, 1.0, 0.0, &pieces, &members, true).unwrap();
        assert!(one.is_none());
    }

    #[test]
    fn voxel_mats_keep_materials_and_manual_mats_apart() {
        let mut doc = Document::default();
        doc.push_shape(0, l_path(0.0, 0.0, 120.0, 40.0)).unwrap();
        doc.push_shape(0, l_path(0.0, 0.0, 120.0, 40.0)).unwrap();
        doc.push_shape(0, l_path(0.0, 0.0, 120.0, 40.0)).unwrap();
        doc.push_shape(0, l_path(0.0, 0.0, 60.0, 20.0)).unwrap();
        doc.push_shape(0, rect(0.0, 0.0, 30.0, 30.0)).unwrap();
        let ids = doc.layers[0].members.clone();
        let [plain, _, iron_on, printed, moved] = ids[..] else {
            panic!("five shapes");
        };
        doc.get_shape_mut(iron_on).unwrap().production.material =
            Some("Everyday Iron-On".to_string());
        doc.operations.push(stencilcraft_doc::Operation {
            id: doc.next_operation_id(),
            name: "print-then-cut".to_string(),
            kind: OperationKind::PrintThenCut,
            settings: Default::default(),
            color: None,
            visible: true,
            locked: false,
            members: vec![printed],
            icon: None,
        });
        doc.get_shape_mut(moved).unwrap().production.mat = Some(0);
        let options = voxel_options();
        let layout = layout_mats(&doc, &options).unwrap();
        assert_eq!(layout.mats.len(), 3, "{:?}", layout.mats);
        let holding = |id: u64| {
            layout
                .mats
                .iter()
                .find(|m| m.placements.iter().any(|p| p.shape_ids.contains(&id)))
                .unwrap()
        };
        let first = holding(plain);
        assert_eq!(first.index, 0);
        assert_eq!(first.manual, Some(0));
        assert_eq!(holding(moved).index, 0, "the moved piece joins mat 0");
        assert_eq!(first.placements.len(), 3);
        let iron = holding(iron_on);
        assert!(iron.mirror && iron.placements.len() == 1);
        let print = holding(printed);
        assert!(print.key.print_then_cut && print.placements.len() == 1);
        assert_ne!(
            print.area, first.area,
            "printed pieces stay inside the marks"
        );
        for mat in &layout.mats {
            assert_eq!(mat.algorithm, Some(NestAlgorithm::Voxel));
        }
        check_geometry(&doc, &layout, options.spacing_mm);
    }

    #[test]
    fn voxel_mats_report_the_bounding_box_fallback() {
        // A piece the size of the 12x12 cut area: on a 10 mm grid it needs 30 cells across
        // the 29 the area holds, so voxel packing places nothing and the boxes take over.
        let doc = doc_with(&[(0.0, 0.0, 292.1, 292.1)]);
        let options = MatOptions {
            voxel_mm: 10.0,
            spacing_mm: 0.0,
            ..voxel_options()
        };
        let layout = layout_mats(&doc, &options).unwrap();
        assert_eq!(layout.mats.len(), 1);
        assert_eq!(layout.mats[0].algorithm, Some(NestAlgorithm::BoundingBox));
        check_geometry(&doc, &layout, 0.0);
        let columns = layout_mats(&doc, &MatOptions::default()).unwrap();
        assert_eq!(
            columns.mats[0].algorithm, None,
            "the column layout packs nothing"
        );
        let without_nest = MatOptions {
            nest: false,
            ..options.clone()
        };
        assert!(layout_mats(&doc, &without_nest).is_err());
        for voxel_mm in [0.05, 11.0, f64::NAN] {
            let bad = MatOptions {
                voxel_mm,
                ..options.clone()
            };
            assert!(layout_mats(&doc, &bad).is_err(), "{voxel_mm}");
        }
    }
}
