//! DesignCraft frames include an image clip even when the frame fits the image exactly.
//! Flatten the mask in pixel space before placing the raster. It is never a cut path.
use super::co;
use crate::i18n::t;
use stencilcraft_raster::RgbaImage;
use tiny_skia::{FillRule, Mask, PathBuilder, Transform};

pub(super) fn apply(pixels: &mut RgbaImage, clip: &co::ClipPath) -> Result<(), String> {
    let invalid = || t("Cannot apply the clipboard image clipping path.");
    let rule = match clip.fill_rule {
        co::FillRule::EvenOdd => FillRule::EvenOdd,
        co::FillRule::NonZero => FillRule::Winding,
        _ => return Err(invalid()),
    };
    // Limit work and keep even off-image handles within the rasterizer's coordinate range.
    let mut remaining = 16_384usize;
    for subpath in &clip.subpaths {
        remaining = remaining
            .checked_sub(subpath.anchors.len())
            .ok_or_else(invalid)?;
        for point in subpath.anchors.iter().flat_map(|a| [a.p, a.h_in, a.h_out]) {
            if !point.is_finite() || point.x.abs().max(point.y.abs()) > 1_000_000. {
                return Err(invalid());
            }
        }
    }
    let mut builder = PathBuilder::new();
    for element in co::SubPath::to_geom(&clip.subpaths).to_bezpath().elements() {
        use kurbo::PathEl::*;
        match *element {
            MoveTo(p) => builder.move_to(p.x as f32, p.y as f32),
            LineTo(p) => builder.line_to(p.x as f32, p.y as f32),
            QuadTo(a, p) => builder.quad_to(a.x as f32, a.y as f32, p.x as f32, p.y as f32),
            CurveTo(a, b, p) => builder.cubic_to(
                a.x as f32, a.y as f32, b.x as f32, b.y as f32, p.x as f32, p.y as f32,
            ),
            ClosePath => builder.close(),
        }
    }
    let path = builder.finish().ok_or_else(invalid)?;
    let mut mask = Mask::new(pixels.width(), pixels.height()).ok_or_else(invalid)?;
    mask.fill_path(&path, rule, true, Transform::identity());
    // The document stores straight RGBA. Erase hidden RGB too so tracing and export
    // cannot recover the parts outside the original frame.
    for (pixel, &coverage) in pixels.pixels_mut().zip(mask.data()) {
        let [r, g, b, a] = pixel.0;
        let alpha = ((u16::from(a) * u16::from(coverage) + 127) / 255) as u8;
        pixel.0 = if alpha == 0 { [0; 4] } else { [r, g, b, alpha] };
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::objects::{limits, read};
    use craft_raster_codecs::common::{Pixel, encode_png};

    fn frame(left: f64, right: f64) -> co::SubPath {
        let anchors = [(left, 0.), (right, 0.), (right, 2.), (left, 2.)]
            .map(|p| co::Anchor::corner(p.into()));
        co::SubPath::new(anchors.to_vec(), true)
    }

    #[test]
    fn designcraft_frame_clips_pixels_before_placement_without_creating_a_cut_path() {
        let ink = Pixel([29, 54, 90, 177]);
        let pixels = RgbaImage::from_pixel(4, 2, ink);
        let mut payload = co::Payload::new(co::Generator {
            app: "DesignCraft".into(),
            version: "1".into(),
        });
        let asset = payload.add_asset("image/png", encode_png(&pixels).unwrap());
        let mut image = co::Image::new(asset, 4, 2);
        image.clip = Some(co::ClipPath {
            subpaths: vec![frame(0., 4.), frame(1., 3.)],
            fill_rule: co::FillRule::EvenOdd,
        });
        let mut node = co::Node::new(co::NodeId(1), co::NodeKind::Image(image));
        node.transform = Some(kurbo::Affine::translate((30., 40.)) * kurbo::Affine::scale(2.));
        payload.nodes.push(node);
        let data = craft_objects::bundle::encode(&payload, &limits()).unwrap();
        let (clip, _) = read::decode(&data).unwrap();
        assert!(clip.shapes().next().is_none());
        let raster = stencilcraft_raster::image_pixels(&clip.images()[0]).unwrap();
        for (x, _, pixel) in raster.enumerate_pixels() {
            assert_eq!(*pixel, if x == 0 || x == 3 { ink } else { Pixel([0; 4]) });
        }
    }

    #[test]
    fn nonzero_frame_keeps_overlapping_pixels_and_invalid_clips_fail_closed() {
        let original = RgbaImage::from_pixel(4, 2, Pixel([13, 51, 6, 135]));
        let mut pixels = original.clone();
        let mut clip = co::ClipPath {
            subpaths: vec![frame(0., 4.), frame(1., 3.)],
            fill_rule: co::FillRule::NonZero,
        };
        apply(&mut pixels, &clip).unwrap();
        assert_eq!(pixels, original);
        clip.subpaths.push(frame(0., f64::MAX));
        assert!(apply(&mut pixels, &clip).is_err());
    }
}
