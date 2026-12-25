//! Document tabs (Silhouette's tabs above the design area): several documents open in one
//! window, each with its own undo history, selection and view. The live document is the
//! app's own fields; the others wait in their tab as a [`DocSlot`]. Shown with the
//! framework's [`DocumentTabs`].

use std::collections::BTreeSet;

use craft_behavior::Selection;
use craft_ui::contract::{Bind, Props as _, Show as _, ShowContainer as _};
use craft_ui::tabs::{DocumentTab, DocumentTabs, DocumentTabsEvent};
use eframe::egui;

use crate::StencilApp;
use crate::rows::{GeoKey, OpKey};

/// The most documents open at once.
pub const MAX_TABS: usize = 32;

/// The Geometry tree state that belongs to one document: the groups left expanded, the
/// group entered with a double-click, and the exact row selection. Kept with the document so
/// switching back to a tab restores it exactly instead of widening a child to its group.
#[derive(Clone, Debug, Default)]
pub(crate) struct GeoState {
    selection: Selection<GeoKey>,
    op_selection: Selection<OpKey>,
    synced: Vec<u64>,
    open_groups: BTreeSet<u64>,
    entered: Option<u64>,
}

/// A document waiting in a background tab.
pub struct DocSlot {
    engine: stencilcraft_engine::Engine,
    saved_document: stencilcraft_doc::Document,
    doc_title: String,
    open_path: Option<String>,
    mat: stencilcraft_machine::Mat,
    selected: Vec<u64>,
    last_selection: Vec<u64>,
    /// The placed images picked with them (Select All and a marquee pick both).
    selected_images: Vec<u64>,
    geo: GeoState,
    view: stencilcraft_ui_egui::View,
    view_initialized: bool,
    last_board: Option<(f64, f64)>,
}

/// One tab: its id, and its document unless it is the live one.
pub struct TabEntry {
    pub id: u64,
    pub slot: Option<DocSlot>,
}

/// The open documents, in tab order.
pub struct DocTabs {
    pub active: u64,
    pub entries: Vec<TabEntry>,
    next_id: u64,
    /// A tab with unsaved changes waiting for Discard or Cancel.
    pub pending_close: Option<u64>,
    /// File › Close All requested while at least one tab has unsaved changes.
    pub pending_close_all: bool,
}

impl Default for DocTabs {
    fn default() -> Self {
        DocTabs {
            active: 1,
            entries: vec![TabEntry { id: 1, slot: None }],
            next_id: 2,
            pending_close: None,
            pending_close_all: false,
        }
    }
}

/// A tab's name: the file's name, else the document's title.
pub(crate) fn tab_name(open_path: Option<&str>, title: &str) -> String {
    open_path
        .and_then(|p| std::path::Path::new(p).file_stem()?.to_str())
        .map_or_else(|| title.to_string(), str::to_string)
}

impl StencilApp {
    /// The recovery snapshot key of tab `id`: the session's own for the first tab.
    pub fn recovery_key(&self, id: u64) -> String {
        if id == 1 {
            self.stores.session_id.clone()
        } else {
            format!("{}-tab{id}", self.stores.session_id)
        }
    }

    /// Whether the live document is untouched and unnamed, so New or Open can use its tab.
    fn tab_is_blank(&self) -> bool {
        self.open_path.is_none()
            && self.engine.doc == self.saved_document
            && self.engine.doc.shapes().next().is_none()
            && self.engine.doc.images.is_empty()
    }

    /// Whether the live document has unsaved changes.
    pub fn is_modified(&self) -> bool {
        self.engine.doc != self.saved_document
    }

    /// Whether any open document tab (active or background) has unsaved changes.
    pub fn any_tab_modified(&self) -> bool {
        self.modified_tab_count() > 0
    }

    /// How many open document tabs currently have unsaved changes.
    pub fn modified_tab_count(&self) -> usize {
        let active = usize::from(self.is_modified());
        let background = self
            .tabs
            .entries
            .iter()
            .filter(|e| {
                e.slot
                    .as_ref()
                    .is_some_and(|s| s.engine.doc != s.saved_document)
            })
            .count();
        active + background
    }

    /// Write recovery snapshots for all modified open documents (defense-in-depth on exit).
    pub fn flush_all_recovery_snapshots(&mut self) {
        let Some(recovery) = self.stores.recovery.as_ref() else {
            return;
        };
        if self.is_modified() {
            let _ = recovery.snapshot(&self.recovery_key(self.tabs.active), &self.engine.doc);
        }
        for entry in &self.tabs.entries {
            if let Some(slot) = &entry.slot
                && slot.engine.doc != slot.saved_document
            {
                let _ = recovery.snapshot(&self.recovery_key(entry.id), &slot.engine.doc);
            }
        }
    }

    /// Discard recovery snapshots for all open tabs after an explicit discard-and-quit.
    pub fn discard_all_recovery_snapshots(&mut self) {
        let Some(recovery) = self.stores.recovery.as_ref() else {
            return;
        };
        let ids: Vec<u64> = self.tabs.entries.iter().map(|e| e.id).collect();
        for id in ids {
            let _ = recovery.discard(&self.recovery_key(id));
        }
    }

    /// Drafts and previews belong to the live document; they end when it changes.
    pub(crate) fn end_live_drafts(&mut self) {
        self.text_session = None;
        self.distort = None;
        self.pen_draft = None;
        self.click_draft = None;
        self.arc_draft = None;
        self.freehand_stroke = None;
        self.measure_line = None;
        self.path_selection = crate::PathSelection::default();
        self.box_preview = None;
        self.image_box_preview = None;
        self.image_drag = None;
        self.bezier_gesture_base = None;
        self.bezier_live_path = None;
        self.effect_preview = None;
        self.panels.trace.picking = false;
        self.panels.trace.area = None;
        self.trace_preview = None;
        self.trace_area_drag = None;
        self.trace_area_grab = None;
        self.erase_colour.picking = false;
        self.pixscan.picking = false;
        self.group_name_draft = None;
        self.op_rename = None;
        self.op_rename_open = false;
        self.pending_profile_link = None;
        self.operation_highlight = None;
        self.clear_kerf_preview_state();
        self.gcode_preview_cache = Default::default();
        self.snap_lines.clear();
    }

    /// The live document moves into a slot; the fields hold a blank document after.
    fn take_live(&mut self) -> DocSlot {
        self.end_live_drafts();
        // A modified document keeps a recovery snapshot while it waits in the background.
        if self.is_modified()
            && let Some(recovery) = &self.stores.recovery
            && let Err(e) =
                recovery.snapshot(&self.recovery_key(self.tabs.active), &self.engine.doc)
        {
            self.status = format!("autosave: {e}");
        }
        let slot = DocSlot {
            engine: std::mem::take(&mut self.engine),
            saved_document: std::mem::take(&mut self.saved_document),
            doc_title: std::mem::take(&mut self.doc_title),
            open_path: self.open_path.take(),
            mat: self.mat,
            selected: self.selected_shapes.clone(),
            last_selection: std::mem::take(&mut self.last_selection),
            selected_images: self.selected_images.clone(),
            geo: self.take_geo_state(),
            view: self.view,
            view_initialized: self.view_initialized,
            last_board: self.last_board,
        };
        self.set_selection([]);
        self.last_selection.clear();
        self.selected_image = None;
        // The operation selection went into the slot with the rest of the tab state.
        self.op_selection = Selection::default();
        slot
    }

    /// Move the Geometry tree state into a tab slot, leaving the live one blank.
    fn take_geo_state(&mut self) -> GeoState {
        GeoState {
            selection: std::mem::take(&mut self.geo_selection),
            op_selection: std::mem::take(&mut self.op_selection),
            synced: std::mem::take(&mut self.geo_synced),
            open_groups: std::mem::take(&mut self.open_geo_groups),
            entered: self.entered_group.take(),
        }
    }

    /// Start a document with no Geometry tree or operation selection carried over.
    pub(crate) fn reset_geo_state(&mut self) {
        self.geo_selection = Selection::default();
        self.op_selection = Selection::default();
        self.geo_synced.clear();
        self.open_geo_groups.clear();
        self.entered_group = None;
    }

    fn install(&mut self, slot: DocSlot) {
        self.end_live_drafts();
        self.engine = slot.engine;
        self.saved_document = slot.saved_document;
        self.doc_title = slot.doc_title;
        self.open_path = slot.open_path;
        self.mat = slot.mat;
        self.view = slot.view;
        self.view_initialized = slot.view_initialized;
        self.last_board = slot.last_board;
        self.geo_selection = slot.geo.selection;
        self.op_selection = slot.geo.op_selection;
        self.geo_synced = slot.geo.synced;
        self.open_geo_groups = slot.geo.open_groups;
        self.entered_group = slot.geo.entered;
        // Restore the shapes exactly: a child selected in the tree must not widen to its
        // group when its tab comes back.
        self.select_exact(slot.selected);
        self.last_selection = slot.last_selection;
        self.selected_images = slot.selected_images;
        self.selected_image = if self.selected_shapes.is_empty() {
            self.selected_images.last().copied()
        } else {
            None
        };
    }

    /// Show tab `id`'s document.
    pub fn switch_tab(&mut self, id: u64) {
        if id == self.tabs.active {
            return;
        }
        let Some(at) = self.tabs.entries.iter().position(|e| e.id == id) else {
            return;
        };
        let Some(slot) = self.tabs.entries.get_mut(at).and_then(|e| e.slot.take()) else {
            return;
        };
        let live = self.take_live();
        let active = self.tabs.active;
        if let Some(entry) = self.tabs.entries.iter_mut().find(|e| e.id == active) {
            entry.slot = Some(live);
        }
        self.tabs.active = id;
        self.install(slot);
        // A highlight points at an operation id in the previous document.
        self.operation_highlight = None;
    }

    /// A new tab with a blank document, shown. `false` when the tab limit is reached.
    pub fn open_blank_tab(&mut self) -> bool {
        if self.tabs.entries.len() >= MAX_TABS {
            self.status = format!("at most {MAX_TABS} documents can be open; close one first");
            return false;
        }
        let live = self.take_live();
        let active = self.tabs.active;
        if let Some(entry) = self.tabs.entries.iter_mut().find(|e| e.id == active) {
            entry.slot = Some(live);
        }
        let id = self.tabs.next_id;
        self.tabs.next_id = self.tabs.next_id.saturating_add(1);
        let at = self
            .tabs
            .entries
            .iter()
            .position(|e| e.id == active)
            .map_or(self.tabs.entries.len(), |i| i + 1);
        self.tabs.entries.insert(at, TabEntry { id, slot: None });
        self.tabs.active = id;
        self.saved_document = self.engine.doc.clone();
        self.doc_title = format!("Untitled-{}", self.tabs.entries.len());
        self.view_initialized = false;
        self.last_board = None;
        true
    }

    /// New and Open land in the live tab when it is blank, else in a new one. `false` when
    /// no tab could be opened.
    pub fn tab_for_new_document(&mut self) -> bool {
        self.tab_is_blank() || self.open_blank_tab()
    }

    /// The titles of every open document.
    fn titles(&self) -> Vec<String> {
        std::iter::once(self.doc_title.clone())
            .chain(
                self.tabs
                    .entries
                    .iter()
                    .filter_map(|e| e.slot.as_ref().map(|s| s.doc_title.clone())),
            )
            .collect()
    }

    /// The name New proposes: "Untitled-N", the lowest N no other open document has. The live
    /// document's own name counts only when New will open a new tab.
    pub fn next_untitled(&self) -> String {
        let blank = self.tab_is_blank();
        let titles = self.titles();
        let taken = |name: &str| {
            titles
                .iter()
                .enumerate()
                .any(|(i, t)| t == name && !(i == 0 && blank))
        };
        (1..=MAX_TABS + 1)
            .map(|n| format!("Untitled-{n}"))
            .find(|name| !taken(name))
            .unwrap_or_else(|| "Untitled".to_string())
    }

    /// The tab already showing the file at `path`, if any.
    pub fn tab_with_path(&self, path: &str) -> Option<u64> {
        let same = |p: &str| {
            p == path
                || std::fs::canonicalize(p).ok() == std::fs::canonicalize(path).ok()
                    && std::fs::canonicalize(path).is_ok()
        };
        if self.open_path.as_deref().is_some_and(same) {
            return Some(self.tabs.active);
        }
        self.tabs.entries.iter().find_map(|e| {
            let slot = e.slot.as_ref()?;
            slot.open_path.as_deref().is_some_and(same).then_some(e.id)
        })
    }

    /// File › Close Tab (Ctrl+W) on tab `id`: asks first when it has unsaved changes.
    pub fn request_close_tab(&mut self, id: u64) {
        let modified = if id == self.tabs.active {
            self.is_modified()
        } else {
            self.tabs
                .entries
                .iter()
                .find(|e| e.id == id)
                .and_then(|e| e.slot.as_ref())
                .is_some_and(|s| s.engine.doc != s.saved_document)
        };
        if modified {
            self.tabs.pending_close = Some(id);
        } else {
            self.close_tab(id);
        }
    }

    /// Close tab `id` without asking. The last tab is replaced by a fresh document.
    pub fn close_tab(&mut self, id: u64) {
        let Some(at) = self.tabs.entries.iter().position(|e| e.id == id) else {
            return;
        };
        if let Some(recovery) = &self.stores.recovery {
            let _ = recovery.discard(&self.recovery_key(id));
        }
        if self.tabs.entries.len() == 1 {
            self.end_live_drafts();
            self.engine = stencilcraft_engine::Engine::default();
            #[cfg(target_arch = "wasm32")]
            self.invalidate_web_imports();
            self.saved_document = self.engine.doc.clone();
            self.doc_title = "Untitled-1".to_string();
            self.open_path = None;
            self.set_selection([]);
            self.selected_image = None;
            self.reset_geo_state();
            self.view_initialized = false;
            self.last_board = None;
            return;
        }
        if id == self.tabs.active {
            // Show the neighbour: the next tab, else the one before.
            let neighbour = self
                .tabs
                .entries
                .get(at + 1)
                .or_else(|| at.checked_sub(1).and_then(|i| self.tabs.entries.get(i)))
                .map(|e| e.id);
            if let Some(next) = neighbour {
                self.switch_tab(next);
            }
        }
        self.tabs.entries.retain(|e| e.id != id);
    }

    /// File › Close All: closes every open tab, asking once when any tab has unsaved changes.
    pub fn request_close_all_tabs(&mut self) {
        if self.any_tab_modified() {
            self.tabs.pending_close_all = true;
        } else {
            self.close_all_tabs();
        }
    }

    /// Close every open tab without asking, leaving a single fresh untitled document.
    pub fn close_all_tabs(&mut self) {
        self.discard_all_recovery_snapshots();
        self.end_live_drafts();
        self.tabs.entries = vec![TabEntry { id: 1, slot: None }];
        self.tabs.active = 1;
        self.tabs.next_id = 2;
        self.tabs.pending_close = None;
        self.tabs.pending_close_all = false;
        self.engine = stencilcraft_engine::Engine::default();
        #[cfg(target_arch = "wasm32")]
        self.invalidate_web_imports();
        self.saved_document = self.engine.doc.clone();
        self.doc_title = "Untitled-1".to_string();
        self.open_path = None;
        self.set_selection([]);
        self.last_selection.clear();
        self.selected_image = None;
        self.reset_geo_state();
        self.view_initialized = false;
        self.last_board = None;
    }

    /// Window menu document entries, using the same titles as the tab strip.
    pub(crate) fn menu_tabs(&self) -> Vec<(u64, String, bool)> {
        self.tabs
            .entries
            .iter()
            .map(|e| {
                let name = match &e.slot {
                    Some(s) => tab_name(s.open_path.as_deref(), &s.doc_title),
                    None => tab_name(self.open_path.as_deref(), &self.doc_title),
                };
                (e.id, name, e.id == self.tabs.active)
            })
            .collect()
    }

    /// The tab strip above the design area, and the discard question of a closing tab.
    pub fn tab_strip(&mut self, ui: &mut egui::Ui) {
        let active = self.tabs.active;
        let tabs: Vec<DocumentTab<u64>> = self
            .tabs
            .entries
            .iter()
            .map(|e| {
                let (name, modified) = match &e.slot {
                    Some(s) => (
                        tab_name(s.open_path.as_deref(), &s.doc_title),
                        s.engine.doc != s.saved_document,
                    ),
                    None => (
                        tab_name(self.open_path.as_deref(), &self.doc_title),
                        self.is_modified(),
                    ),
                };
                let mut tab = DocumentTab::new(e.id, name);
                tab.modified = modified;
                tab
            })
            .collect();
        let mut add = false;
        let out = DocumentTabs::new("Documents", &tabs)
            .selected(active)
            .reorderable(true)
            .trailing(|ui| {
                if craft_ui::buttons::IconButton::new(craft_behavior::IconId::new("plus"))
                    .label("New Document")
                    .show(ui)
                    .clicked()
                {
                    add = true;
                }
            })
            .show(ui);
        for event in out.events {
            match event {
                DocumentTabsEvent::Selected(id)
                | DocumentTabsEvent::Activated(id)
                | DocumentTabsEvent::Picked(id) => self.switch_tab(id),
                DocumentTabsEvent::CloseRequested(id) => self.request_close_tab(id),
                DocumentTabsEvent::Reordered {
                    documents, before, ..
                } => {
                    let moved: Vec<TabEntry> = documents
                        .iter()
                        .filter_map(|d| {
                            let i = self.tabs.entries.iter().position(|e| e.id == *d)?;
                            Some(self.tabs.entries.remove(i))
                        })
                        .collect();
                    let at = before
                        .and_then(|b| self.tabs.entries.iter().position(|e| e.id == b))
                        .unwrap_or(self.tabs.entries.len());
                    for (n, entry) in moved.into_iter().enumerate() {
                        self.tabs
                            .entries
                            .insert(at.saturating_add(n).min(self.tabs.entries.len()), entry);
                    }
                }
                DocumentTabsEvent::EmptyDoubleClick => add = true,
                _ => {}
            }
        }
        if add {
            self.open_new_document(0);
        }
        self.close_question(ui);
    }

    pub(crate) fn close_question(&mut self, ui: &mut egui::Ui) {
        use craft_ui::dialog::Dialog;
        use craft_ui::sections::{DialogRole, FooterButton};
        if let Some(id) = self.tabs.pending_close {
            let mut open = true;
            let shown = Dialog::new("Discard unsaved changes?")
                .id_salt("discard-before-close")
                .opened(Bind::bound(&mut open))
                .buttons([
                    FooterButton::new("Discard changes", DialogRole::Accept),
                    FooterButton::new("Cancel", DialogRole::Cancel),
                ])
                .show(ui, |ui, _| {
                    let message = if cfg!(target_arch = "wasm32") {
                        "This document has changes that may not be saved. Check your downloads before discarding, or cancel to download a copy."
                    } else {
                        "This document has changes that are not saved. Cancel to save it first."
                    };
                    let _ = craft_ui::display::Text::new(message).show(ui);
                });
            if shown.output.picked == Some(0) {
                self.tabs.pending_close = None;
                self.close_tab(id);
            } else if !open || shown.output.closed.is_some() {
                self.tabs.pending_close = None;
            }
            return;
        }
        if !self.tabs.pending_close_all {
            return;
        }
        let dirty_count = self.modified_tab_count();
        let mut open = true;
        let shown = Dialog::new("Discard unsaved changes?")
            .id_salt("discard-before-close-all")
            .opened(Bind::bound(&mut open))
            .buttons([
                FooterButton::new("Discard all", DialogRole::Accept),
                FooterButton::new("Cancel", DialogRole::Cancel),
            ])
            .show(ui, |ui, _| {
                let message = if dirty_count == 1 {
                    "One open document has unsaved changes. Cancel to save it first.".to_string()
                } else {
                    format!(
                        "{dirty_count} open documents have unsaved changes. Cancel to save them first."
                    )
                };
                let _ = craft_ui::display::Text::new(message).show(ui);
            });
        if shown.output.picked == Some(0) {
            self.close_all_tabs();
        } else if !open || shown.output.closed.is_some() {
            self.tabs.pending_close_all = false;
        }
    }

    pub(crate) fn quit_question(&mut self, ui: &mut egui::Ui) {
        use craft_ui::dialog::Dialog;
        use craft_ui::sections::{DialogRole, FooterButton};
        if !self.pending_quit {
            return;
        }
        let dirty_count = self.modified_tab_count();
        let mut open = true;
        let shown = Dialog::new("Discard unsaved changes?")
            .id_salt("discard-before-quit")
            .opened(Bind::bound(&mut open))
            .buttons([
                FooterButton::new("Discard and Quit", DialogRole::Accept),
                FooterButton::new("Cancel", DialogRole::Cancel),
            ])
            .show(ui, |ui, _| {
                let message = if dirty_count == 1 {
                    "One open document has unsaved changes. Cancel to save it first.".to_string()
                } else {
                    format!(
                        "{dirty_count} open documents have unsaved changes. Cancel to save them first."
                    )
                };
                let _ = craft_ui::display::Text::new(message).show(ui);
            });
        if shown.output.picked == Some(0) {
            self.pending_quit = false;
            self.discard_all_recovery_snapshots();
            self.quit_confirmed = true;
            self.quit_requested = true;
        } else if !open || shown.output.closed.is_some() {
            self.pending_quit = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stencilcraft_engine::Command;
    use stencilcraft_engine::document::DocumentCommand;

    fn add_rect(app: &mut StencilApp) {
        app.run_command(Command::ShapeAddRect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        });
    }

    #[test]
    fn tabs_keep_their_own_document_undo_and_selection() {
        let mut app = StencilApp::new(None);
        add_rect(&mut app);
        let first = app.tabs.active;
        let ids: Vec<u64> = app.engine.doc.shapes().map(|s| s.id).collect();
        app.set_selection(ids.clone());
        assert!(app.tab_for_new_document(), "a changed tab is not reused");
        let second = app.tabs.active;
        assert_ne!(first, second);
        assert_eq!(app.tabs.entries.len(), 2);
        assert!(
            app.engine.doc.shapes().next().is_none(),
            "the new tab is blank"
        );
        assert!(app.selected_shapes.is_empty());
        assert!(!app.engine.can_undo(), "its own history");
        // A blank tab is reused.
        assert!(app.tab_for_new_document());
        assert_eq!(app.tabs.entries.len(), 2);
        app.switch_tab(first);
        assert_eq!(app.engine.doc.shapes().count(), 1);
        assert_eq!(app.selected_shapes, ids);
        assert!(app.engine.undo(), "the first tab's history came back");
        // A tab that is not there changes nothing.
        app.switch_tab(999);
        assert_eq!(app.tabs.active, first);
    }

    #[test]
    fn a_tab_keeps_its_picked_placed_images() {
        use craft_raster_codecs::common::{Pixel, Pixels};
        let mut app = StencilApp::new(None);
        let pixels = Pixels::from_pixel(60, 60, Pixel([20, 200, 20, 255]));
        for name in ["a.png", "b.png"] {
            let placed = stencilcraft_raster::place(&pixels, name, 300.0).expect("placed");
            app.place_image(placed);
        }
        add_rect(&mut app);
        app.select_all_shapes();
        let picked = app.selected_images.clone();
        assert_eq!(picked.len(), 2);
        let first = app.tabs.active;
        assert!(app.tab_for_new_document());
        assert!(
            app.selected_images.is_empty(),
            "the new tab starts with no pick"
        );
        app.switch_tab(first);
        assert_eq!(
            app.selected_images, picked,
            "the mixed pick came back with its tab"
        );
    }

    #[test]
    fn closing_asks_for_changes_and_the_last_tab_becomes_fresh() {
        let mut app = StencilApp::new(None);
        add_rect(&mut app);
        let first = app.tabs.active;
        app.open_blank_tab();
        let second = app.tabs.active;
        app.request_close_tab(first);
        assert_eq!(
            app.tabs.pending_close,
            Some(first),
            "unsaved changes ask first"
        );
        app.tabs.pending_close = None;
        app.request_close_tab(second);
        assert_eq!(app.tabs.entries.len(), 1, "an unchanged tab closes at once");
        assert_eq!(app.tabs.active, first);
        assert_eq!(app.engine.doc.shapes().count(), 1);
        app.close_tab(first);
        assert_eq!(app.tabs.entries.len(), 1);
        assert!(app.engine.doc.shapes().next().is_none(), "a fresh document");
        assert!(!app.is_modified());
    }

    #[test]
    fn discard_dialog_preserves_edits_on_cancel_and_closes_only_the_requested_tab() {
        use egui_kittest::kittest::Queryable as _;

        let mut app = StencilApp::new(None);
        add_rect(&mut app);
        let dirty = app.tabs.active;
        assert!(app.open_blank_tab());
        let other = app.tabs.active;
        app.switch_tab(dirty);
        let edited = app.engine.doc.clone();
        app.request_close_tab(dirty);

        let mut h = egui_kittest::Harness::builder()
            .with_size([800.0, 600.0])
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx).expect("install runtime");
            })
            .build_ui_state(|ui, app: &mut StencilApp| app.tab_strip(ui), app);
        h.run_steps(6);
        let label = if cfg!(target_arch = "wasm32") {
            "This document has changes that may not be saved. Check your downloads before discarding, or cancel to download a copy."
        } else {
            "This document has changes that are not saved. Cancel to save it first."
        };
        h.get_by_label(label);
        h.get_by_label("Cancel").click();
        h.run_steps(6);
        assert_eq!(h.state().tabs.pending_close, None);
        assert_eq!(h.state().tabs.active, dirty);
        assert_eq!(h.state().tabs.entries.len(), 2);
        assert_eq!(h.state().engine.doc, edited);
        assert!(h.state().engine.can_undo());

        h.state_mut().request_close_tab(dirty);
        h.run_steps(6);
        h.get_by_label("Discard changes").click();
        h.run_steps(6);
        assert_eq!(h.state().tabs.pending_close, None);
        assert_eq!(h.state().tabs.active, other);
        assert_eq!(h.state().tabs.entries.len(), 1);
        assert_eq!(h.state().tabs.entries[0].id, other);
        assert!(!h.state().is_modified());
    }

    #[test]
    fn new_documents_count_up_their_untitled_names() {
        let mut app = StencilApp::new(None);
        assert_eq!(app.next_untitled(), "Untitled-1", "a blank tab is reused");
        app.doc_title = "Untitled-1".to_string();
        add_rect(&mut app);
        assert_eq!(app.next_untitled(), "Untitled-2");
        app.open_blank_tab();
        app.doc_title = "Untitled-2".to_string();
        add_rect(&mut app);
        assert_eq!(app.next_untitled(), "Untitled-3");
    }

    #[test]
    fn the_tab_limit_holds() {
        let mut app = StencilApp::new(None);
        for _ in 0..MAX_TABS + 3 {
            app.open_blank_tab();
        }
        assert_eq!(app.tabs.entries.len(), MAX_TABS);
    }

    #[test]
    fn a_tab_keeps_an_exact_child_selection_in_the_geometry_tree() {
        let mut app = StencilApp::new(None);
        add_rect(&mut app);
        add_rect(&mut app);
        app.run_command(Command::Document(DocumentCommand::GroupCreate {
            ids: vec![1, 2],
            groups: Vec::new(),
            name: "G".to_string(),
        }));
        let group = app.engine.doc.groups[0].id;
        let first = app.tabs.active;
        // Select one child through the tree, not the whole group.
        app.select_exact([1]);
        app.geo_selection = Selection::new(
            vec![GeoKey::Shape(1)],
            Some(GeoKey::Shape(1)),
            Some(GeoKey::Shape(1)),
        );
        app.geo_synced = vec![1];
        app.open_geo_groups.insert(group);

        assert!(app.tab_for_new_document());
        let second = app.tabs.active;
        assert_ne!(first, second);
        app.switch_tab(first);

        assert_eq!(
            app.selected_shapes,
            vec![1],
            "a child selection must not widen to its group when its tab returns"
        );
        assert_eq!(app.geo_selection.items, vec![GeoKey::Shape(1)]);
        assert_eq!(
            app.geo_synced,
            vec![1],
            "the tree is not resynced to the group"
        );
    }

    #[test]
    fn geometry_tree_state_is_scoped_to_its_tab() {
        let mut app = StencilApp::new(None);
        add_rect(&mut app);
        add_rect(&mut app);
        app.run_command(Command::Document(DocumentCommand::GroupCreate {
            ids: vec![1, 2],
            groups: Vec::new(),
            name: "First".to_string(),
        }));
        let group = app.engine.doc.groups[0].id;
        let first = app.tabs.active;
        app.entered_group = Some(group);
        app.open_geo_groups.insert(group);
        app.select_exact([1]);
        app.geo_selection = Selection::new(
            vec![GeoKey::Shape(1)],
            Some(GeoKey::Shape(1)),
            Some(GeoKey::Shape(1)),
        );
        app.geo_synced = vec![1];

        // A second tab starts with its own state: nothing carries over.
        assert!(app.tab_for_new_document());
        let second = app.tabs.active;
        assert_ne!(first, second);
        assert_eq!(app.entered_group, None);
        assert!(app.open_geo_groups.is_empty());
        assert!(app.geo_selection.items.is_empty());

        // Rebuild a document with the same ids, so a leak would match by accident.
        add_rect(&mut app);
        add_rect(&mut app);
        app.run_command(Command::Document(DocumentCommand::GroupCreate {
            ids: vec![1, 2],
            groups: Vec::new(),
            name: "Second".to_string(),
        }));
        let other_group = app.engine.doc.groups[0].id;
        assert_eq!(other_group, group, "both documents reuse group id {group}");
        assert_eq!(
            app.entered_group, None,
            "the second tab must not enter the first tab's group"
        );

        app.switch_tab(first);
        assert_eq!(app.entered_group, Some(group));
        assert!(app.open_geo_groups.contains(&group));
        assert_eq!(app.geo_selection.items, vec![GeoKey::Shape(1)]);
        assert_eq!(app.selected_shapes, vec![1]);
    }

    #[test]
    fn operation_selection_is_scoped_to_its_tab() {
        let mut app = StencilApp::new(None);
        add_rect(&mut app);
        app.run_command(Command::Document(DocumentCommand::OperationCreate {
            name: "second".to_string(),
            kind: stencilcraft_doc::OperationKind::Cut,
            settings: Default::default(),
            color: None,
            icon: None,
            members: vec![1],
        }));
        let first = app.tabs.active;
        let first_op = app.engine.doc.operations.last().map_or(0, |op| op.id);
        app.op_selection = Selection::new(
            vec![OpKey::Op(first_op)],
            Some(OpKey::Op(first_op)),
            Some(OpKey::Op(first_op)),
        );

        // A second tab starts with its own, empty operation selection.
        assert!(app.tab_for_new_document());
        let second = app.tabs.active;
        assert_ne!(first, second);
        assert!(
            app.op_selection.items.is_empty(),
            "a new tab starts with no operation selection"
        );

        // Select a different operation id in the second tab, so a leak would show.
        add_rect(&mut app);
        let second_op = app.engine.doc.operations[0].id;
        assert_ne!(second_op, first_op, "the tabs use different operation ids");
        app.op_selection = Selection::new(
            vec![OpKey::Op(second_op)],
            Some(OpKey::Op(second_op)),
            Some(OpKey::Op(second_op)),
        );

        app.switch_tab(first);
        assert_eq!(
            app.op_selection.items,
            vec![OpKey::Op(first_op)],
            "the first tab's operation selection came back"
        );
        assert_eq!(app.op_selection.lead, Some(OpKey::Op(first_op)));
    }

    #[test]
    fn close_all_tabs_prompts_when_modified_and_resets_when_clean() {
        let mut app = StencilApp::new(None);
        assert!(app.open_blank_tab());
        assert!(app.open_blank_tab());
        assert_eq!(app.tabs.entries.len(), 3);
        app.request_close_all_tabs();
        assert!(!app.tabs.pending_close_all);
        assert_eq!(app.tabs.entries.len(), 1);

        // Now dirty one tab and open another: Close All asks first.
        add_rect(&mut app);
        assert!(app.open_blank_tab());
        assert_eq!(app.tabs.entries.len(), 2);
        app.request_close_all_tabs();
        assert!(app.tabs.pending_close_all);
        assert_eq!(app.tabs.entries.len(), 2);

        app.close_all_tabs();
        assert!(!app.tabs.pending_close_all);
        assert_eq!(app.tabs.entries.len(), 1);
        assert_eq!(app.engine.doc.shape_count(), 0);
        assert!(!app.is_modified());
    }
}
