//! HP-GL and HP-GL/2 plot files (`.plt`, `.hpgl`), read by `craft-plotter`. Each pen and its
//! colour becomes a layer with its own cut operation. Plotter units (y up) become millimetres
//! (y down) here and nowhere else.

use std::collections::HashMap;

use craft_plotter::hpgl::{self, UNITS_PER_MM, plot::Shape};
use kurbo::{Affine, Shape as _};
use stencilcraft_doc::{Board, CutStyle, Document, Layer};

use crate::{ImportError, ImportOptions, MAX_SHAPES, apply_vector_options, bad, ensure_operation};

/// A plot file's document and what was left out of it or changed.
type Plot = Result<(Document, Vec<String>), ImportError>;

/// Reads `bytes` when they are a plot file that no other reader claims: a `.plt` or `.hpgl`
/// name, or HP-GL under any other name. `None` leaves the file to the other readers.
pub(crate) fn import(bytes: &[u8], name: &str, options: &ImportOptions) -> Option<Plot> {
    // Content another reader knows, such as PostScript or PDF saved as `.plt`, stays with it.
    if craft_file_import::format_for(name, bytes).is_some() {
        return None;
    }
    let named = std::path::Path::new(name)
        .extension()
        .and_then(std::ffi::OsStr::to_str)
        .is_some_and(|e| e.eq_ignore_ascii_case("plt") || e.eq_ignore_ascii_case("hpgl"));
    if !named && !hpgl::is_hpgl(bytes) {
        return None;
    }
    Some(match hpgl::read::read(bytes) {
        Ok(drawing) => document(drawing, name, options),
        Err(_) => Err(bad(
            name,
            "not an HP-GL or HP-GL/2 plot file, and not another format StencilCraft reads",
        )),
    })
}

fn pen_color(shape: &Shape) -> Option<[u8; 3]> {
    shape
        .stroke
        .as_ref()
        .map(|stroke| stroke.color)
        .or_else(|| shape.fill.map(|(rgb, _)| rgb))
}

/// A fill followed by its edge is one cut only when the pen and colour match.
/// HP-GL's PC command can reassign a pen between the two commands.
fn drop_edged_fills(shapes: &mut Vec<Shape>) {
    // Equal outlines have equal bounds, so only those are compared.
    let key = |shape: &Shape| {
        let b = shape.path.bounding_box();
        (
            shape.pen,
            pen_color(shape),
            [b.x0, b.y0, b.x1, b.y1].map(f64::to_bits),
        )
    };
    let mut edges = HashMap::<_, Vec<usize>>::new();
    for (index, shape) in shapes.iter().enumerate() {
        if shape.stroke.is_some() {
            edges.entry(key(shape)).or_default().push(index);
        }
    }
    // A filled outline may end in `ClosePath` where its edge ends in a line back to the start;
    // `segments` reads both as the same lines.
    let edged: Vec<bool> = shapes
        .iter()
        .map(|shape| {
            shape.stroke.is_none()
                && edges.get(&key(shape)).is_some_and(|found| {
                    found.iter().any(|&index| {
                        shapes
                            .get(index)
                            .is_some_and(|edge| edge.path.segments().eq(shape.path.segments()))
                    })
                })
        })
        .collect();
    let mut edged = edged.into_iter();
    shapes.retain(|_| !edged.next().unwrap_or(false));
}

fn document(mut drawing: hpgl::Drawing, name: &str, options: &ImportOptions) -> Plot {
    if drawing.shapes.len() > MAX_SHAPES {
        return Err(bad(name, format!("more than {MAX_SHAPES} paths")));
    }
    let filled = drawing.shapes.iter().any(|shape| shape.fill.is_some());
    drop_edged_fills(&mut drawing.shapes);
    let mut warnings = drawing.warnings;
    let Some(bounds) = drawing
        .shapes
        .iter()
        .map(|shape| shape.path.bounding_box())
        .reduce(|a, b| a.union(b))
    else {
        let mut message = "the plot file draws no paths".to_string();
        if !warnings.is_empty() {
            message = format!("{message} ({})", warnings.join("; "));
        }
        return Err(bad(name, message));
    };
    if filled {
        warnings.push("filled areas are imported as their outlines".to_string());
    }
    if drawing
        .shapes
        .iter()
        .any(|shape| shape.stroke.as_ref().is_some_and(|s| s.dash.is_some()))
    {
        warnings.push("dashed lines are imported as solid lines".to_string());
    }

    // Plotter units, y up, to millimetres from the drawing's top left, y down.
    let mm = UNITS_PER_MM.recip();
    let to_page = Affine::new([mm, 0.0, 0.0, -mm, -bounds.x0 * mm, bounds.y1 * mm]);
    let mut doc = Document {
        board: Board {
            width_mm: (bounds.width() * mm).max(1.0),
            height_mm: (bounds.height() * mm).max(1.0),
        },
        layers: Vec::new(),
        ..Document::default()
    };
    let mut pens = HashMap::<(i64, Option<String>), (usize, u64)>::new();
    for source in drawing.shapes {
        let color =
            pen_color(&source).map(|[red, green, blue]| format!("#{red:02x}{green:02x}{blue:02x}"));
        let key = (source.pen, color.clone());
        let (layer, operation) = if let Some(entry) = pens.get(&key) {
            *entry
        } else {
            let label = format!("Pen {}", source.pen);
            doc.layers.push(Layer::new(label.clone()));
            let entry = (
                doc.layers.len() - 1,
                ensure_operation(&mut doc, &label, CutStyle::Cut, color.clone()),
            );
            pens.insert(key, entry);
            entry
        };
        let id = doc
            .push_shape(layer, to_page * source.path)
            .map_err(|e| bad(name, e))?
            .id;
        if let Some(shape) = doc.get_shape_mut(id) {
            shape.production.line_color = color;
        }
        if let Some(op) = doc.operations.iter_mut().find(|o| o.id == operation) {
            op.members.push(id);
        }
    }
    Ok((apply_vector_options(doc, name, options)?, warnings))
}

#[cfg(test)]
mod tests {
    use kurbo::Shape as _;

    #[test]
    fn hpgl_pens_import_as_operations_the_right_way_up() {
        // Pen 1 draws along the bottom and pen 2 above it (y up, 40 plotter units per mm).
        let plot = b"IN;SP1;PU0,0;PD400,0;SP2;PU0,800;PD400,800;PU;";
        let doc = crate::import_bytes(plot, "two-pens.plt", &Default::default()).unwrap();
        assert_eq!(doc.operations.len(), 2);
        assert_ne!(doc.operations[0].color, doc.operations[1].color);
        let top = |op: usize| {
            let id = doc.operations[op].members[0];
            doc.get_shape(id).unwrap().path.bounding_box().y0
        };
        // Higher on the plot is nearer the top of the page, 20 mm apart.
        assert!((top(0) - top(1) - 20.0).abs() < 1e-6);

        let gnuplot = b"set title 'x'\nplot sin(x)\n";
        let error = crate::import_bytes(gnuplot, "graph.plt", &Default::default()).unwrap_err();
        assert!(error.to_string().contains("HP-GL"), "{error}");

        // PostScript saved as `.plt` is left to its own reader.
        let postscript = b"%!PS-Adobe-3.0\n";
        assert!(super::import(postscript, "drawing.plt", &Default::default()).is_none());

        // A polygon that is filled and then edged is cut once.
        let polygon = b"IN;SP1;PU0,0;PM0;PD400,0,400,400;PM2;FP;EP;";
        let doc = crate::import_bytes(polygon, "polygon.plt", &Default::default()).unwrap();
        assert_eq!(doc.shape_count(), 1);
    }

    #[test]
    fn a_redefined_pen_keeps_both_colours_of_the_same_outline() {
        let plot = b"IN;SP1;PC1,255,0,0;PU0,0;RA400,400;PC1,0,0,255;EA400,400;";
        let doc = crate::import_bytes(plot, "colours.plt", &Default::default()).unwrap();
        let mut colours: Vec<_> = doc
            .operations
            .iter()
            .filter(|op| !op.members.is_empty())
            .filter_map(|op| op.color.as_deref())
            .collect();
        colours.sort_unstable();
        assert_eq!(colours, ["#0000ff", "#ff0000"]);
    }
}
