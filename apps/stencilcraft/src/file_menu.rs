//! File-menu actions beyond open/save: import of the other vector formats (DXF, CDR/CMX, HP-GL, PDF,
//! AI/EPS),
//! export to PDF/PNG/JPEG, Save Selection As and Close Tab.

use crate::StencilApp;

/// A vector format File › Import reads (through `stencilcraft-import`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportKind {
    Dxf,
    Cdr,
    HpGl,
    Pdf,
    AiEps,
}

impl ImportKind {
    fn filter(self) -> (&'static str, &'static [&'static str]) {
        match self {
            Self::Dxf => ("DXF", &["dxf"]),
            Self::Cdr => ("CDR / CMX", &["cdr", "cdt", "cmx"]),
            Self::HpGl => ("PLT / HP-GL", &["plt", "hpgl"]),
            Self::Pdf => ("PDF", &["pdf"]),
            Self::AiEps => ("Illustrator or EPS", &["ai", "eps", "ps"]),
        }
    }
}

/// A format File › Export writes: the artwork SVG with `stencilcraft_svg::export_artwork`, the
/// others with `stencilcraft_import::write_document`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportKind {
    ArtworkSvg,
    Pdf,
    Png,
    Jpeg,
}

impl ExportKind {
    pub fn extension(self) -> &'static str {
        match self {
            Self::ArtworkSvg => "svg",
            Self::Pdf => "pdf",
            Self::Png => "png",
            Self::Jpeg => "jpg",
        }
    }

    /// The suggested file name, without its extension.
    fn file_stem(self) -> &'static str {
        match self {
            Self::ArtworkSvg => "artwork",
            _ => "export",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::ArtworkSvg => "Artwork SVG",
            Self::Pdf => "PDF",
            Self::Png => "PNG",
            Self::Jpeg => "JPEG",
        }
    }
}

/// Raster exports render at this resolution.
pub const EXPORT_DPI: f64 = 300.0;

impl StencilApp {
    /// Keep both desktop image pickers in sync with the shared raster capability registry.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn import_image_dialog(&mut self) {
        let extensions: Vec<_> = stencilcraft_import::FORMAT_CAPABILITIES
            .iter()
            .filter(|capability| capability.raster)
            .flat_map(|capability| capability.extensions.iter().copied())
            .collect();
        if let Some(path) = self.picker.open(&[("Raster images", &extensions)]) {
            self.import_image(path);
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn import_vector_dialog(&mut self, kind: ImportKind) {
        let (name, extensions) = kind.filter();
        if let Some(path) = self.picker.open(&[(name, extensions)]) {
            self.import_svg(path);
        }
    }

    /// The document as `kind`'s bytes.
    pub fn export_bytes(&self, kind: ExportKind) -> Result<Vec<u8>, String> {
        if kind == ExportKind::ArtworkSvg {
            return stencilcraft_svg::export_artwork(&self.engine.doc)
                .map(String::into_bytes)
                .map_err(|e| e.to_string());
        }
        stencilcraft_import::write_document(&self.engine.doc, kind.extension(), EXPORT_DPI)
            .map_err(|e| e.to_string())
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn export_dialog(&mut self, kind: ExportKind) {
        let suggested = format!("{}.{}", kind.file_stem(), kind.extension());
        let Some(path) = self
            .picker
            .save(&[(kind.label(), &[kind.extension()])], &suggested)
        else {
            return;
        };
        self.status = match self
            .export_bytes(kind)
            .and_then(|bytes| std::fs::write(&path, bytes).map_err(|e| e.to_string()))
        {
            Ok(()) => format!("exported {} to {}", kind.label(), path.display()),
            Err(e) => format!("{} export failed: {e}", kind.label()),
        };
    }

    /// Save the current artwork as another file without changing the open tab, save point,
    /// history, recent documents or recovery state. An already-open document must be saved
    /// through its own tab instead.
    pub fn save_copy_to(&self, path: &str) -> Result<(), String> {
        if self.tab_with_path(path).is_some() {
            return Err("Choose a different file; this document is already open".to_owned());
        }
        stencilcraft_doc::save_to(&self.engine.doc, path).map_err(|e| e.to_string())
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn save_copy_dialog(&mut self) {
        let suggested_name = format!(
            "{} copy.{}",
            self.doc_title,
            stencilcraft_doc::FORMAT_EXTENSION
        );
        let Some(path) = self.picker.save(
            &[("StencilCraft", &[stencilcraft_doc::FORMAT_EXTENSION])],
            &suggested_name,
        ) else {
            return;
        };
        let Some(path) = path.to_str() else {
            self.status = "File name is not valid Unicode".to_owned();
            return;
        };
        self.status = match self.save_copy_to(path) {
            Ok(()) => format!("saved a copy to {path}"),
            Err(error) => error,
        };
    }

    /// A copy of the document holding only the selected shapes and images (intact groups and
    /// operations kept).
    pub fn selection_document(&self) -> Option<stencilcraft_doc::Document> {
        let mut selected_images = self.selected_images.clone();
        if let Some(id) = self.selected_image
            && !selected_images.contains(&id)
        {
            selected_images.push(id);
        }
        if self.selected_shapes.is_empty() && selected_images.is_empty() {
            return None;
        }
        let mut doc = self.engine.doc.clone();
        doc.shapes
            .retain(|shape| self.selected_shapes.contains(&shape.id));
        for layer in &mut doc.layers {
            layer.members.retain(|id| self.selected_shapes.contains(id));
        }
        doc.images.retain(|img| selected_images.contains(&img.id));
        for op in &mut doc.operations {
            op.members
                .retain(|id| self.selected_shapes.contains(id) || selected_images.contains(id));
        }
        let whole_groups: std::collections::BTreeSet<u64> = doc
            .groups
            .iter()
            .filter(|g| {
                let members = self.engine.doc.group_shapes(g.id);
                !members.is_empty() && members.iter().all(|s| self.selected_shapes.contains(s))
            })
            .map(|g| g.id)
            .collect();
        doc.groups.retain(|g| whole_groups.contains(&g.id));
        for group in &mut doc.groups {
            group.children.retain(|child| match child {
                stencilcraft_doc::GroupChild::Shape(id) => self.selected_shapes.contains(id),
                stencilcraft_doc::GroupChild::Group(id) => whole_groups.contains(id),
            });
        }
        Some(doc)
    }

    /// Export only the selected shapes and images in the format named by `extension`.
    pub fn export_selection_bytes(&self, extension: &str) -> Result<Vec<u8>, String> {
        let doc = self
            .selection_document()
            .ok_or_else(|| "select shapes or images to export".to_string())?;
        stencilcraft_import::write_document(&doc, extension, EXPORT_DPI).map_err(|e| e.to_string())
    }

    /// File › Export Selection…: export only the current selection without modifying the open
    /// document.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn export_selection_dialog(&mut self) {
        if self.selection_document().is_none() {
            self.status = "select shapes or images to export".to_string();
            return;
        }
        let Some(path) = self.picker.save(
            &[
                ("SVG", &["svg"]),
                ("PDF", &["pdf"]),
                ("PNG", &["png"]),
                ("JPEG", &["jpg", "jpeg"]),
                ("DXF (R2000 ASCII)", &["dxf"]),
            ],
            "selection.svg",
        ) else {
            return;
        };
        let ext = path
            .extension()
            .and_then(std::ffi::OsStr::to_str)
            .map(str::to_ascii_lowercase)
            .unwrap_or_else(|| "svg".to_string());
        self.status = match self
            .export_selection_bytes(&ext)
            .and_then(|bytes| std::fs::write(&path, bytes).map_err(|e| e.to_string()))
        {
            Ok(()) => format!("exported the selection to {}", path.display()),
            Err(e) => format!("selection export failed: {e}"),
        };
    }

    /// File › Revert: reload the open file from disk, asking first when there are unsaved changes.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn request_revert_document(&mut self) {
        if self.open_path.is_none() {
            return;
        }
        if self.is_modified() {
            self.pending_revert = true;
        } else {
            self.revert_document_now();
        }
    }

    /// Reload the active document from `self.open_path` immediately, discarding unsaved edits.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn revert_document_now(&mut self) {
        let Some(path) = self.open_path.clone() else {
            return;
        };
        let options = self.import_options_for(std::path::Path::new(&path));
        match crate::load_document_from_path(&path, &options) {
            Ok(opened) => {
                if let Some(recovery) = &self.stores.recovery {
                    let _ = recovery.discard(&self.recovery_key(self.tabs.active));
                }
                self.end_live_drafts();
                self.engine = stencilcraft_engine::Engine::new(opened.doc);
                self.saved_document = self.engine.doc.clone();
                self.set_selection([]);
                self.last_selection.clear();
                self.selected_image = None;
                self.reset_geo_state();
                self.view_initialized = false;
                self.last_board = None;
                self.status = crate::with_warnings(format!("reverted {path}"), &opened.warnings);
            }
            Err(error) => self.status = format!("revert: {error}"),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn revert_question(&mut self, ui: &mut eframe::egui::Ui) {
        use craft_ui::contract::{Bind, Props as _, Show as _, ShowContainer as _};
        use craft_ui::dialog::Dialog;
        use craft_ui::sections::{DialogRole, FooterButton};
        if !self.pending_revert {
            return;
        }
        let mut open = true;
        let shown = Dialog::new("Revert to saved version?")
            .id_salt("confirm-revert")
            .opened(Bind::bound(&mut open))
            .buttons([
                FooterButton::new("Revert", DialogRole::Accept),
                FooterButton::new("Cancel", DialogRole::Cancel),
            ])
            .show(ui, |ui, _| {
                let _ =
                    craft_ui::display::Text::new("Unsaved changes to this document will be lost.")
                        .show(ui);
            });
        if shown.output.picked == Some(0) {
            self.pending_revert = false;
            self.revert_document_now();
        } else if !open || shown.output.closed.is_some() {
            self.pending_revert = false;
        }
    }

    /// File › Save Selection As: save just the selection as its own document; the open
    /// document and its file are unchanged.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn save_selection_dialog(&mut self) {
        let Some(doc) = self.selection_document() else {
            self.status = "select shapes to save".to_string();
            return;
        };
        let suggested = format!("selection.{}", stencilcraft_doc::FORMAT_EXTENSION);
        let Some(path) = self.picker.save(
            &[("StencilCraft", &[stencilcraft_doc::FORMAT_EXTENSION])],
            &suggested,
        ) else {
            return;
        };
        let path = path.to_string_lossy().into_owned();
        if self.tab_with_path(&path).is_some() {
            self.status = "Choose a different file; this document is already open".to_owned();
            return;
        }
        self.status = match stencilcraft_doc::save_to(&doc, &path) {
            Ok(()) => format!("saved the selection to {path}"),
            Err(e) => e.to_string(),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stencilcraft_engine::Command;

    #[test]
    fn save_copy_keeps_original_save_point_and_undo_history() {
        let dir = std::env::temp_dir().join(format!(
            "sc-save-copy-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&dir).unwrap();
        let original = dir
            .join("original.stencilcraft")
            .to_string_lossy()
            .into_owned();
        let copy = dir.join("copy.stencilcraft").to_string_lossy().into_owned();
        let mut app = StencilApp::new(None);
        let saved = app.engine.doc.clone();
        stencilcraft_doc::save_to(&saved, &original).unwrap();
        app.open_path = Some(original.clone());
        app.saved_document = saved.clone();
        let recents = app.recent_files.clone();
        app.run_command(Command::ShapeAddRect {
            x: 10.0,
            y: 10.0,
            width: 20.0,
            height: 20.0,
        });
        let edited = app.engine.doc.clone();
        assert!(app.is_modified() && app.engine.can_undo());
        app.save_copy_to(&copy).unwrap();
        assert_eq!(stencilcraft_doc::load_from(&copy).unwrap(), edited);
        assert_eq!(stencilcraft_doc::load_from(&original).unwrap(), saved);
        assert_eq!(app.open_path.as_deref(), Some(original.as_str()));
        assert_eq!(app.recent_files, recents);
        assert!(app.is_modified() && app.engine.can_undo());
        assert!(app.save_copy_to(&original).is_err());
        assert_eq!(stencilcraft_doc::load_from(&original).unwrap(), saved);
        assert!(app.engine.undo());
        assert!(!app.is_modified());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn exports_and_selection_copy() {
        let mut app = StencilApp::new(None);
        for x in [10.0, 40.0] {
            app.run_command(Command::ShapeAddRect {
                x,
                y: 10.0,
                width: 20.0,
                height: 20.0,
            });
        }
        for kind in [ExportKind::Pdf, ExportKind::Png, ExportKind::Jpeg] {
            let bytes = app.export_bytes(kind).expect("exports");
            assert!(bytes.len() > 16, "{kind:?}");
        }
        assert!(
            app.export_bytes(ExportKind::Pdf)
                .expect("pdf")
                .starts_with(b"%PDF")
        );
        assert!(app.selection_document().is_none());
        let first = app.engine.doc.shapes().map(|s| s.id).next().expect("shape");
        app.set_selection([first]);
        let doc = app.selection_document().expect("selection");
        assert_eq!(doc.shapes().count(), 1);
        assert_eq!(
            app.engine.doc.shapes().count(),
            2,
            "the document is unchanged"
        );
        for ext in ["svg", "pdf", "png", "dxf"] {
            let bytes = app.export_selection_bytes(ext).expect("selection export");
            assert!(bytes.len() > 16, "{ext}");
        }
        let back = stencilcraft_import::import_bytes(
            &app.export_selection_bytes("svg").unwrap(),
            "selection.svg",
            &Default::default(),
        )
        .unwrap();
        assert_eq!(back.shape_count(), 1);
    }

    #[test]
    fn revert_prompts_when_modified_and_reloads_saved_file() {
        let dir = std::env::temp_dir().join(format!(
            "sc-revert-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&dir).unwrap();
        let file = dir
            .join("sample.stencilcraft")
            .to_string_lossy()
            .into_owned();
        let mut app = StencilApp::new(None);
        app.run_command(Command::ShapeAddRect {
            x: 5.0,
            y: 5.0,
            width: 15.0,
            height: 15.0,
        });
        let saved = app.engine.doc.clone();
        stencilcraft_doc::save_to(&saved, &file).unwrap();
        app.open_path = Some(file.clone());
        app.saved_document = saved.clone();
        assert!(!app.is_modified());

        // Edit the document, then request Revert.
        app.run_command(Command::ShapeAddRect {
            x: 40.0,
            y: 40.0,
            width: 10.0,
            height: 10.0,
        });
        assert!(app.is_modified());
        assert_eq!(app.engine.doc.shape_count(), 2);

        app.request_revert_document();
        assert!(app.pending_revert, "unsaved edits ask before reverting");
        assert_eq!(app.engine.doc.shape_count(), 2);

        // Confirming reloads from disk and clears modified state.
        app.pending_revert = false;
        app.revert_document_now();
        assert!(!app.is_modified());
        assert_eq!(app.engine.doc, saved);
        assert_eq!(app.open_path.as_deref(), Some(file.as_str()));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
