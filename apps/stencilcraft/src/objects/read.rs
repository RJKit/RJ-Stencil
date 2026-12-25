use super::{Affine, Clip, Document, GroupChild, PT_PER_MM, co, limits, mask};
use crate::i18n::t;
use kurbo::Shape as _;
use stencilcraft_doc::{FillGradient, Group, canvas::format_hex_color};

pub(super) fn decode(data: &[u8]) -> Result<(Clip, bool), String> {
    let decoded = craft_objects::bundle::decode(data, &limits()).map_err(|e| e.to_string())?;
    let mut reader = Reader {
        doc: Document::default(),
        assets: &decoded.payload.assets,
        simplified: !decoded.report.dropped().is_empty(),
        pixels_left: stencilcraft_raster::MAX_PIXELS,
    };
    for node in &decoded.payload.nodes {
        reader.node(node, Affine::scale(1. / PT_PER_MM))?;
    }
    let clip = Clip::artwork(reader.doc).map_err(|e| e.to_string())?;
    Ok((clip, reader.simplified))
}

struct Reader<'a> {
    doc: Document,
    assets: &'a co::Assets,
    simplified: bool,
    pixels_left: u64,
}

impl Reader<'_> {
    fn node(&mut self, node: &co::Node, parent: Affine) -> Result<Option<GroupChild>, String> {
        let xf = parent * node.transform.unwrap_or(Affine::IDENTITY);
        if !xf.is_finite() {
            return Err(t("Invalid clipboard transform."));
        }
        if !node.visible || node.opacity == 0. {
            self.simplified = true;
            return Ok(None);
        }
        self.simplified |= node.opacity != 1. || node.blend != co::BlendMode::default();
        match &node.kind {
            co::NodeKind::Group(group) if group.clip == co::ClipMode::None => {
                self.group(&node.name, &group.children, xf)
            }
            co::NodeKind::Path(path) => self.path(path, xf, node.locked),
            co::NodeKind::Image(image) if representable(xf) => {
                self.simplified |= image.link.is_some() || image.clip.is_some();
                self.image(image.asset, Some(image), xf, &node.name)?;
                Ok(None)
            }
            _ => {
                // Never expose a clipping mask, an unclipped image or a text frame as a cut path.
                self.simplified = true;
                match &node.fallback {
                    Some(co::Fallback::Nodes(children)) => self.group(&node.name, children, xf),
                    Some(co::Fallback::Image { asset, transform }) => {
                        self.image(*asset, None, xf * *transform, &node.name)?;
                        Ok(None)
                    }
                    _ => Ok(None),
                }
            }
        }
    }

    fn group(
        &mut self,
        name: &str,
        nodes: &[co::Node],
        xf: Affine,
    ) -> Result<Option<GroupChild>, String> {
        let mut children = Vec::new();
        let images = self.doc.images.len();
        for node in nodes {
            if let Some(child) = self.node(node, xf)? {
                children.push(child);
            }
        }
        // StencilCraft groups contain shapes and nested groups. Images remain independent.
        self.simplified |= images != self.doc.images.len();
        if children.len() < 2 {
            return Ok(children.pop());
        }
        let id = self.doc.groups.len() as u64 + 1;
        self.doc.groups.push(Group {
            id,
            name: name.into(),
            children,
        });
        Ok(Some(GroupChild::Group(id)))
    }

    fn path(
        &mut self,
        path: &co::Path,
        xf: Affine,
        locked: bool,
    ) -> Result<Option<GroupChild>, String> {
        let curve = xf * co::SubPath::to_geom(&path.subpaths).to_bezpath();
        if curve.segments().next().is_none() {
            self.simplified = true;
            return Ok(None);
        }
        let mut shape = self.doc.push_shape(0, curve).map_err(|e| e.to_string())?;
        shape.locked = locked;
        let style = &mut shape.production;
        self.simplified |= path.fill_rule != co::FillRule::EvenOdd
            || path.fills.len() > 1
            || path.strokes.len() > 1;
        match path.fills.last() {
            Some(co::Paint::Solid(s)) => style.fill_color = self.solid(s),
            Some(co::Paint::Gradient(g)) => {
                let space = xf * g.transform.unwrap_or(Affine::IDENTITY);
                let direction = space * g.end - space * g.start;
                let (start, end) =
                    super::gradient_axis(shape.path.bounding_box(), direction.atan2());
                self.simplified |=
                    start.distance(space * g.start) > 1e-7 || end.distance(space * g.end) > 1e-7;
                if let (Some(first), Some(last)) = (g.stops.first(), g.stops.last())
                    && let (Some(from), Some(to)) =
                        (self.colour(&first.colour), self.colour(&last.colour))
                {
                    self.simplified |= g.shape != co::GradientShape::Linear
                        || g.stops.len() != 2
                        || first.offset != 0.
                        || last.offset != 1.
                        || first.midpoint != 0.5
                        || last.midpoint != 0.5
                        || first.opacity != 1.
                        || last.opacity != 1.;
                    style.fill_gradient = Some(Box::new(FillGradient {
                        from,
                        to,
                        angle_deg: direction.atan2().to_degrees(),
                    }));
                } else {
                    self.simplified = true;
                }
            }
            None | Some(co::Paint::None) => {}
            _ => self.simplified = true,
        }
        if let Some(stroke) = path.strokes.last() {
            self.simplified |= stroke.cap != co::Cap::Butt
                || stroke.join != co::Join::Miter
                || stroke.align != co::Align::Centre
                || stroke.miter != 4.0
                || !stroke.dash.is_empty()
                || stroke.arrowheads != Default::default();
            if let co::Paint::Solid(s) = &stroke.paint {
                style.line_color = self.solid(s);
                let width = stroke.width * xf.determinant().abs().sqrt();
                if width > 0. {
                    style.stroke_width_mm = Some(width);
                }
            } else {
                self.simplified = true;
            }
        }
        let id = shape.id;
        if let Some(slot) = self.doc.shapes.last_mut() {
            *slot = shape;
        }
        Ok(Some(GroupChild::Shape(id)))
    }

    fn solid(&mut self, s: &co::Solid) -> Option<String> {
        self.simplified |= s.opacity != 1. || s.swatch.is_some();
        self.colour(&s.colour)
    }

    fn colour(&mut self, c: &co::Colour) -> Option<String> {
        use co::ColourSpace::*;
        self.simplified |= c.profile.is_some() || c.spot.is_some();
        let rgb = match (c.space, c.components.as_slice()) {
            (Rgb, [r, g, b]) => [*r, *g, *b],
            (Gray, [v]) => [*v; 3],
            (Cmyk, [c, m, y, k]) => {
                self.simplified = true;
                [c, m, y].map(|v| (1. - v) * (1. - k))
            }
            _ => {
                self.simplified = true;
                return None;
            }
        };
        Some(format_hex_color(
            rgb.map(|v| (v.clamp(0., 1.) * 255.).round() as u8),
        ))
    }

    fn image(
        &mut self,
        asset: co::AssetId,
        source: Option<&co::Image>,
        xf: Affine,
        name: &str,
    ) -> Result<(), String> {
        if !representable(xf) {
            return Err(t(
                "The image transform cannot be represented in StencilCraft.",
            ));
        }
        // Only embedded bytes are read. A linked image's URI never grants file or network access.
        let data = self
            .assets
            .get(asset)
            .ok_or_else(|| t("Missing clipboard image."))?;
        let mut pixels = stencilcraft_raster::decode(&data.bytes).map_err(|e| e.to_string())?;
        let (w, h) = pixels.dimensions();
        if source.is_some_and(|image| (image.width, image.height) != (w, h)) {
            return Err(t("Clipboard image dimensions do not match."));
        }
        self.pixels_left = self
            .pixels_left
            .checked_sub(u64::from(w) * u64::from(h))
            .ok_or_else(|| t("Too many clipboard image pixels."))?;
        if let Some(clip) = source.and_then(|image| image.clip.as_ref()) {
            mask::apply(&mut pixels, clip)?;
        }
        let mut image =
            stencilcraft_raster::place(&pixels, name, 72.).map_err(|e| e.to_string())?;
        let [a, b, c, d, _, _] = xf.as_coeffs();
        let (w, h) = (f64::from(w), f64::from(h));
        let center = xf * kurbo::Point::new(w / 2., h / 2.);
        image.width_mm = a.hypot(b) * w;
        image.height_mm = c.hypot(d) * h;
        image.x_mm = center.x - image.width_mm / 2.;
        image.y_mm = center.y - image.height_mm / 2.;
        image.rotation_deg = b.atan2(a).to_degrees();
        self.doc.push_image(image).map_err(|e| e.to_string())?;
        Ok(())
    }
}

fn representable(xf: Affine) -> bool {
    let [a, b, c, d, _, _] = xf.as_coeffs();
    xf.is_finite()
        && xf.determinant() > 0.
        && (a * c + b * d).abs() <= 1e-7 * a.hypot(b) * c.hypot(d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_objects::{bundle, fixtures};

    fn paste_path(style: impl FnOnce(&mut co::Path)) -> (Clip, bool) {
        let mut payload = fixtures::minimal();
        let co::NodeKind::Path(path) = &mut payload.nodes[0].kind else {
            panic!("expected a fixture path")
        };
        path.fill_rule = co::FillRule::EvenOdd;
        style(path);
        decode(&bundle::encode(&payload, &limits()).unwrap()).unwrap()
    }

    #[test]
    fn reports_a_nonzero_fill_rule_but_preserves_the_fill_colour() {
        assert!(!paste_path(|_| {}).1);
        let (clip, loss) = paste_path(|path| path.fill_rule = co::FillRule::NonZero);
        assert!(loss);
        let shape = clip.shapes().next().unwrap();
        assert_eq!(shape.production.fill_color.as_deref(), Some("#4080bf"));
    }

    #[test]
    fn reports_nonstandard_gradient_stops_but_keeps_the_endpoint_colours() {
        for (start, end, midpoint, last_midpoint, inset, expected_loss) in [
            (0., 1., 0.5, 0.5, 0., false),
            (0., 1., 0.5, 0.5, 25., true),
            (0.25, 1., 0.5, 0.5, 0., true),
            (0., 0.75, 0.5, 0.5, 0., true),
            (0., 1., 0.3, 0.5, 0., true),
            (0., 1., 0.5, 0.7, 0., true),
        ] {
            let (clip, loss) = paste_path(|path| {
                let mut last = co::Stop {
                    offset: end,
                    midpoint: last_midpoint,
                    ..Default::default()
                };
                last.colour.components = vec![1., 0., 0.];
                path.fills = vec![co::Paint::Gradient(co::Gradient {
                    stops: vec![
                        co::Stop {
                            offset: start,
                            midpoint,
                            ..Default::default()
                        },
                        last,
                    ],
                    start: (inset, 25.).into(),
                    end: (100. - inset, 25.).into(),
                    ..Default::default()
                })];
            });
            assert_eq!(loss, expected_loss);
            let shape = clip.shapes().next().unwrap();
            let gradient = shape.production.fill_gradient.as_ref().unwrap();
            assert_eq!(gradient.from, "#000000");
            assert_eq!(gradient.to, "#ff0000");
        }
    }

    #[test]
    fn reports_dropped_caps_and_joins_but_keeps_the_stroke() {
        for (cap, join, align, expected_loss) in [
            (co::Cap::Butt, co::Join::Miter, co::Align::Centre, false),
            (co::Cap::Round, co::Join::Miter, co::Align::Centre, true),
            (co::Cap::Butt, co::Join::Bevel, co::Align::Centre, true),
            (co::Cap::Butt, co::Join::Miter, co::Align::Inside, true),
        ] {
            let (clip, loss) = paste_path(|path| {
                let mut stroke = co::Stroke::new(path.fills.remove(0), PT_PER_MM);
                stroke.cap = cap;
                stroke.join = join;
                stroke.align = align;
                path.strokes.push(stroke);
            });
            assert_eq!(loss, expected_loss);
            let shape = clip.shapes().next().unwrap();
            assert_eq!(shape.production.line_color.as_deref(), Some("#4080bf"));
            assert!((shape.production.stroke_width_mm.unwrap() - 1.).abs() < 1e-8);
        }
    }
}
