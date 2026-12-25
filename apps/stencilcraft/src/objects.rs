//! Desktop object exchange. The native snapshot and the portable bundle are one clipboard write.
mod mask;
mod read;
mod write;

use crate::{StencilApp, i18n::t};
use craft_objects::model as co;
use craft_platform::clipboard::{PNG, SVG, Written};
use craft_ui::runtime::commands::{ClipItem, ClipboardHandle};
use kurbo::Affine;
use std::sync::Arc;
use stencilcraft_doc::{Document, GroupChild};
use stencilcraft_engine::{
    Command, Effect,
    document::{Clip, DocumentCommand, PasteMode},
};

const PT_PER_MM: f64 = 72. / 25.4;

/// Native linear gradients always span the path bounds along their axis.
fn gradient_axis(bounds: kurbo::Rect, radians: f64) -> (kurbo::Point, kurbo::Point) {
    let (sin, cos) = radians.sin_cos();
    let span = (bounds.width() * cos.abs() + bounds.height() * sin.abs()) / 2.;
    let delta = kurbo::Vec2::new(cos, sin) * span;
    (bounds.center() - delta, bounds.center() + delta)
}

fn limits() -> craft_objects::Limits {
    let mut limits = craft_objects::Limits::default();
    limits.nodes = 10_000;
    limits.anchors = 1_000_000;
    limits.decoded_bytes = 128 << 20;
    limits.bundle.expansion_bytes = 128 << 20;
    limits.bundle.compressed_asset_bytes = 64 << 20;
    limits.bundle.json_bytes = 32 << 20;
    limits
}

fn publish(handle: &ClipboardHandle, clip: Clip, svg: Option<String>) -> Result<(), String> {
    let mut items = Vec::new();
    let mut bundle_error = None;
    match write::encode(&clip) {
        Ok(data) => {
            if data.len() as u64 <= craft_platform::clipboard::ClipboardLimits::DEFAULT.app_bytes {
                items.push(ClipItem::custom(craft_objects::MIME, data));
            } else {
                bundle_error = Some(t("The selection is too large for the clipboard."));
            }
        }
        Err(reason) => bundle_error = Some(reason),
    }
    if let Some(svg) = svg {
        items.push(ClipItem::custom(SVG, svg.as_bytes()));
        items.push(ClipItem::Text(svg.into()));
    }
    if let [image] = clip.images() {
        let pixels = stencilcraft_raster::image_pixels(image).map_err(|e| e.to_string())?;
        let png = craft_raster_codecs::common::encode_png(&pixels).map_err(|e| e.to_string())?;
        items.push(ClipItem::custom(PNG, png));
    }
    if items.is_empty() {
        return Err(bundle_error.unwrap_or_else(|| t("Nothing visible to copy.")));
    }
    match handle
        .copy(Some(Arc::new(clip)), &items)
        .map_err(|e| e.to_string())?
    {
        Written::Written => Ok(()),
        Written::Fenced => Err(t("The clipboard is unavailable during synthetic input.")),
    }
}

fn receive(handle: &ClipboardHandle) -> Result<(Clip, bool), String> {
    if let Some(native) = handle.own_copy::<Clip>() {
        return Ok(((*native).clone(), false));
    }
    let mut bundle_error = None;
    if let Some(flavor) = handle
        .read(&[craft_objects::MIME])
        .map_err(|e| e.to_string())?
    {
        match read::decode(&flavor.data) {
            Ok(decoded) => return Ok(decoded),
            Err(reason) => bundle_error = Some(reason),
        }
    }
    if let Some(flavor) = handle.read(&[SVG]).map_err(|e| e.to_string())?
        && let Ok(imported) = stencilcraft_svg::import_bytes_with_warnings_policy(
            &flavor.data,
            "clipboard.svg",
            &stencilcraft_svg::ImportPolicy {
                legacy_style_operations: true,
            },
        )
        && imported.document.validate().is_ok()
        && let Ok(clip) = Clip::artwork(imported.document)
    {
        return Ok((clip, !imported.warnings.is_empty()));
    }
    if let Some(flavor) = handle.read(&[PNG]).map_err(|e| e.to_string())?
        && let Ok(doc) = stencilcraft_import::import_bytes(
            &flavor.data,
            "clipboard.png",
            &stencilcraft_import::ImportOptions::default(),
        )
        && let Ok(clip) = Clip::artwork(doc)
    {
        return Ok((clip, false));
    }
    Err(bundle_error.unwrap_or_else(|| t("No Craft artwork on the clipboard.")))
}

impl StencilApp {
    pub fn clipboard_copy(&mut self) {
        self.copy_objects(false);
    }
    pub fn clipboard_cut(&mut self) {
        self.copy_objects(true);
    }

    fn copy_objects(&mut self, cut: bool) {
        if let Err(reason) = self.try_copy_objects(cut) {
            self.status = reason;
        }
    }

    fn selected_image_ids(&self) -> Vec<u64> {
        let mut ids = self.selected_images.clone();
        if let Some(id) = self.selected_image
            && !ids.contains(&id)
        {
            ids.push(id);
        }
        ids
    }

    fn try_copy_objects(&mut self, cut: bool) -> Result<(), String> {
        let image_ids = self.selected_image_ids();
        if self.selected_shapes.is_empty() && image_ids.is_empty() {
            return Ok(());
        }
        let clip = self
            .engine
            .clipboard_snapshot_objects(&self.selected_shapes, &image_ids)
            .map_err(|e| e.to_string())?;
        if let Some(handle) = &self.object_clipboard {
            let svg = (!self.selected_shapes.is_empty())
                .then(|| self.selection_svg())
                .flatten();
            publish(handle, clip.clone(), svg)?;
        }
        self.engine.use_clipboard(clip);
        if cut {
            // Do not remove anything until the destination accepted the copy.
            let command = if !image_ids.is_empty() {
                Command::ObjectsRemove {
                    shape_ids: self.selected_shapes.clone(),
                    image_ids,
                }
            } else {
                Command::Document(DocumentCommand::ClipboardCut {
                    ids: self.selected_shapes.clone(),
                })
            };
            self.run_command_result(command)
                .map_err(|e| e.to_string())?;
            self.selected_image = None;
            self.selected_images.clear();
            self.retain_valid_selection();
        } else {
            self.status = "copied".into();
        }
        Ok(())
    }

    pub fn clipboard_paste(&mut self, mode: PasteMode) {
        let mut simplified = false;
        if let Some(handle) = &self.object_clipboard {
            match receive(handle) {
                Ok((clip, loss)) => {
                    self.engine.use_clipboard(clip);
                    simplified = loss;
                }
                Err(reason) => {
                    self.status = reason;
                    return;
                }
            }
        }
        let images_before: std::collections::BTreeSet<u64> =
            self.engine.doc.images.iter().map(|i| i.id).collect();
        let offset_mm = 80. * self.screen_px_mm();
        let pasted_shapes =
            match self.run_command_result(Command::Document(DocumentCommand::ClipboardPaste {
                mode,
                offset_mm,
            })) {
                Ok(Effect::ShapesAdded { ids }) => ids,
                Ok(Effect::ImageAdded { .. }) => Vec::new(),
                _ => return,
            };
        let pasted_images: Vec<u64> = self
            .engine
            .doc
            .images
            .iter()
            .map(|i| i.id)
            .filter(|id| !images_before.contains(id))
            .collect();
        self.path_selection = Default::default();
        if !pasted_shapes.is_empty() {
            self.select_exact(pasted_shapes);
        } else {
            self.set_selection([]);
        }
        self.selected_image = pasted_images.last().copied();
        self.selected_images = pasted_images;
        if simplified {
            self.status =
                t("Pasted compatible artwork. Some objects or styling were simplified or omitted.");
        }
    }
}

#[cfg(test)]
mod tests;
