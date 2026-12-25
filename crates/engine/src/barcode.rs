//! Place a machine-readable symbol as one ordinary, filled cut path.
use std::collections::BTreeSet;

use craft_barcode::{Correction, MatrixSymbol};
use kurbo::{Affine, BezPath, Rect, Shape as _};
use serde::{Deserialize, Serialize};

use super::{CutStyle, Effect, Engine, EngineError, validate_shape_bounds};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Symbology {
    Code128,
    Qr,
}

/// Millimetres, measured from the upper left of the quiet zone.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Barcode {
    pub symbology: Symbology,
    pub text: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Engine {
    pub(super) fn add_barcode(&mut self, args: Barcode) -> Result<Effect, EngineError> {
        let path = args.path()?;
        let ids = self.vector_add_paths(vec![(path, CutStyle::Cut)], "generate.barcode")?;
        let &id = ids
            .first()
            .ok_or_else(|| EngineError::Internal("Missing barcode shape".into()))?;
        if let Some(shape) = self.doc.get_shape_mut(id) {
            shape.production.fill_color = Some("#000000".into());
            // The default artwork stroke would widen bars and close narrow white gaps.
            shape.production.stroke_width_mm = Some(0.0);
        }
        Ok(Effect::ShapeAdded { id })
    }
}

impl Barcode {
    fn path(&self) -> Result<BezPath, EngineError> {
        validate_shape_bounds(self.x, self.y, self.width, self.height, "generate.barcode")?;
        let invalid = |e: craft_barcode::Error| EngineError::Invalid(e.to_string());
        let mut path = BezPath::new();
        match self.symbology {
            Symbology::Code128 => {
                let code = craft_barcode::code128(&self.text).map_err(invalid)?;
                let unit = self.width / f64::from(code.width());
                for bar in code.bars() {
                    let left = unit * f64::from(bar.x);
                    let right = unit * f64::from(bar.x + bar.width);
                    path.extend(Rect::new(left, 0., right, self.height).path_elements(0.));
                }
            }
            Symbology::Qr => {
                if self.width != self.height {
                    return Err(EngineError::Invalid(
                        "A QR code needs equal width and height".into(),
                    ));
                }
                let code = craft_barcode::qr(&self.text, Correction::Medium).map_err(invalid)?;
                path = Affine::scale(self.width / f64::from(code.size())) * contours(&code)?;
            }
        }
        Ok(Affine::translate((self.x, self.y)) * path)
    }
}

// Walk only the edges between light and dark modules. Keep dark on the right so
// holes wind opposite to islands. At a diagonal contact turn right to keep the
// two islands separate. Work on the integer grid until all contours are closed.
fn contours(code: &MatrixSymbol) -> Result<BezPath, EngineError> {
    let steps = [(1, 0), (0, 1), (-1, 0), (0, -1)];
    let mut edges = BTreeSet::new();
    for run in code.runs() {
        let y = run.y;
        let end = run.x + run.width;
        edges.insert((run.x, y + 1, 3usize));
        edges.insert((end, y, 1));
        for x in run.x..end {
            if !code.is_dark(x, y.saturating_sub(1)) {
                edges.insert((x, y, 0));
            }
            if !code.is_dark(x, y + 1) {
                edges.insert((x + 1, y + 1, 2));
            }
        }
    }
    let mut path = BezPath::new();
    while let Some((x, y, mut dir)) = edges.pop_first() {
        let start = (x, y);
        let mut at = start;
        path.move_to((f64::from(x), f64::from(y)));
        loop {
            let &(dx, dy) = steps
                .get(dir)
                .ok_or_else(|| EngineError::Internal("Invalid QR direction".into()))?;
            at = (at.0.wrapping_add_signed(dx), at.1.wrapping_add_signed(dy));
            if at == start {
                path.close_path();
                break;
            }
            let next = [(dir + 1) % 4, dir, (dir + 3) % 4]
                .into_iter()
                .find(|&d| edges.remove(&(at.0, at.1, d)))
                .ok_or_else(|| EngineError::Internal("Open QR contour".into()))?;
            if next != dir {
                path.line_to((f64::from(at.0), f64::from(at.1)));
                dir = next;
            }
        }
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Command, Document};

    #[test]
    fn qr_matches_every_module_and_has_no_internal_cut_edges() {
        let text = "https://example.org/labels/42";
        let code = craft_barcode::qr(text, Correction::Medium).unwrap();
        let path = contours(&code).unwrap();
        let mut perimeter = 0;
        for y in 0..code.size() {
            for x in 0..code.size() {
                let dark = code.is_dark(x, y);
                assert_eq!(
                    path.contains((f64::from(x) + 0.5, f64::from(y) + 0.5).into()),
                    dark
                );
                if dark {
                    for (i, j) in [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)] {
                        if !code.is_dark(i, j) {
                            perimeter += 1;
                        }
                    }
                }
            }
        }
        assert_eq!(path.perimeter(0.01), f64::from(perimeter));
    }

    #[test]
    fn barcode_is_one_undoable_cut_with_room_for_the_margin() {
        let mut engine = Engine::new(Document::default());
        let mut args = Barcode {
            symbology: Symbology::Code128,
            text: "lot 12".into(),
            x: 7.,
            y: 8.,
            width: 80.,
            height: 16.,
        };
        let Effect::ShapeAdded { id } = engine.run(Command::GenerateBarcode(args.clone())).unwrap()
        else {
            panic!("expected a shape")
        };
        let shape = engine.doc.get_shape(id).unwrap();
        let bounds = shape.path.bounding_box();
        assert!(bounds.x0 > args.x && bounds.x1 < args.x + args.width);
        assert_eq!((bounds.y0, bounds.y1), (args.y, args.y + args.height));
        assert!(shape.production.fill_color.is_some());
        let svg = stencilcraft_svg::export_artwork(&engine.doc).unwrap();
        assert!(svg.contains(r#"stroke-width="0""#));
        assert!(engine.doc.operation_of_shape(id).is_some());
        assert!(engine.undo());
        assert_eq!(engine.doc.shape_count(), 0);
        assert!(engine.redo());
        engine.doc.validate().unwrap();
        assert_eq!(engine.doc.shape_count(), 1);
        args.text = "é".into();
        assert!(engine.run(Command::GenerateBarcode(args.clone())).is_err());
        args.symbology = Symbology::Qr;
        assert!(engine.run(Command::GenerateBarcode(args)).is_err());
        assert!(engine.undo());
        assert_eq!(engine.doc.shape_count(), 0);
    }
}
