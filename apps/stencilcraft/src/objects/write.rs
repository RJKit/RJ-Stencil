use super::{Affine, Clip, GroupChild, PT_PER_MM, co, limits, t};
use kurbo::Shape as _;
use std::collections::BTreeMap;
use stencilcraft_doc::canvas::parse_hex_color;

fn colour(hex: &str) -> Option<co::Colour> {
    Some(co::Colour {
        components: parse_hex_color(hex)?.map(|v| f64::from(v) / 255.).to_vec(),
        ..Default::default()
    })
}

fn solid(hex: &str) -> Option<co::Paint> {
    Some(co::Paint::Solid(co::Solid {
        colour: colour(hex)?,
        opacity: 1.,
        swatch: None,
        tint: None,
    }))
}

fn gradient(
    g: &stencilcraft_doc::production::FillGradient,
    bounds: kurbo::Rect,
) -> Option<co::Paint> {
    let (start, end) = super::gradient_axis(bounds, g.angle_deg.to_radians());
    let stop = |colour, offset| co::Stop {
        colour,
        offset,
        opacity: 1.,
        midpoint: 0.5,
    };
    Some(co::Paint::Gradient(co::Gradient {
        shape: co::GradientShape::Linear,
        stops: vec![stop(colour(&g.from)?, 0.), stop(colour(&g.to)?, 1.)],
        start,
        end,
        focal: None,
        swatch: None,
        transform: None,
    }))
}

fn path(shape: &stencilcraft_doc::Shape, visible: kurbo::BezPath) -> co::Path {
    // Live text already has outlines. No font files or cutter settings cross the clipboard.
    let geometry = Affine::scale(PT_PER_MM) * visible;
    let style = &shape.production;
    let fill = style
        .fill_gradient
        .as_ref()
        .and_then(|g| gradient(g, geometry.bounding_box()))
        .or_else(|| style.fill_color.as_deref().and_then(solid));
    let line = style.line_color.as_deref().and_then(solid).or_else(|| {
        if fill.is_none() {
            solid("#000000")
        } else {
            None
        }
    });
    co::Path {
        subpaths: co::SubPath::from_geom(&craft_geom::PathData::from_bezpath(&geometry)),
        fill_rule: co::FillRule::EvenOdd,
        fills: fill.into_iter().collect(),
        strokes: line
            .map(|paint| co::Stroke::new(paint, style.stroke_width_mm.unwrap_or(0.3) * PT_PER_MM))
            .into_iter()
            .collect(),
    }
}

pub(super) fn encode(clip: &Clip) -> Result<Vec<u8>, String> {
    let mut payload = co::Payload::new(co::Generator {
        app: "StencilCraft".into(),
        version: env!("CARGO_PKG_VERSION").into(),
    });
    let mut next = 1u32;
    let mut id = || {
        let id = co::NodeId(next);
        next += 1;
        id
    };
    let mut nodes = BTreeMap::new();
    let mut roots = Vec::new();
    let mut bounds: Option<kurbo::Rect> = None;
    for shape in clip.shapes() {
        let key = GroupChild::Shape(shape.id);
        let visible = shape.cut_path();
        if visible.segments().next().is_none() {
            // Resolved but omitted. Parent groups can still be assembled.
            nodes.insert(key, None);
            continue;
        }
        let rect = visible.bounding_box();
        let mut node = co::Node::new(id(), co::NodeKind::Path(path(shape, visible.into_owned())));
        node.visible = !shape.hidden;
        node.locked = shape.locked;
        bounds = Some(bounds.map_or(rect, |b| b.union(rect)));
        nodes.insert(key, Some(node));
        roots.push(key);
    }
    // Resolve child groups first without assuming their storage order or recursing on untrusted data.
    let mut pending: Vec<_> = clip.groups().iter().collect();
    for _ in 0..limits().depth {
        if pending.is_empty() {
            break;
        }
        pending.retain(|group| {
            if !group.children.iter().all(|key| nodes.contains_key(key)) {
                return true;
            }
            let key = GroupChild::Group(group.id);
            let children = group
                .children
                .iter()
                .filter_map(|child| nodes.remove(child).flatten())
                .collect::<Vec<_>>();
            if children.is_empty() {
                nodes.insert(key, None);
                return false;
            }
            let mut node = co::Node::new(
                id(),
                co::NodeKind::Group(co::Group {
                    children,
                    ..Default::default()
                }),
            );
            node.name.clone_from(&group.name);
            nodes.insert(key, Some(node));
            false
        });
    }
    if !pending.is_empty() {
        return Err(crate::i18n::t("The selected groups are too deeply nested."));
    }
    let parents: BTreeMap<_, _> = clip
        .groups()
        .iter()
        .flat_map(|g| {
            g.children
                .iter()
                .map(move |&child| (child, GroupChild::Group(g.id)))
        })
        .collect();
    for mut key in roots {
        while let Some(parent) = parents.get(&key) {
            key = *parent;
        }
        if let Some(Some(node)) = nodes.remove(&key) {
            payload.nodes.push(node);
        }
    }
    for image in clip.images() {
        let pixels = stencilcraft_raster::image_pixels(image).map_err(|e| e.to_string())?;
        let png = craft_raster_codecs::common::encode_png(&pixels).map_err(|e| e.to_string())?;
        let asset = payload.add_asset("image/png", png);
        let mut node = co::Node::new(
            id(),
            co::NodeKind::Image(co::Image::new(asset, image.width_px, image.height_px)),
        );
        node.name.clone_from(&image.name);
        node.transform = Some(
            Affine::scale(PT_PER_MM)
                * Affine::rotate_about(image.rotation_deg.to_radians(), image.centre())
                * Affine::translate((image.x_mm, image.y_mm))
                * Affine::scale_non_uniform(
                    image.width_mm / f64::from(image.width_px),
                    image.height_mm / f64::from(image.height_px),
                ),
        );
        for point in image.corners() {
            bounds = Some(bounds.map_or(kurbo::Rect::from_points(point, point), |b| {
                b.union_pt(point)
            }));
        }
        payload.nodes.push(node);
    }
    if payload.nodes.is_empty() {
        return Err(t("Cannot copy a shape without visible contours."));
    }
    payload.bounds = bounds.map(|r| Affine::scale(PT_PER_MM).transform_rect_bbox(r));
    craft_objects::bundle::encode(&payload, &limits()).map_err(|e| e.to_string())
}
