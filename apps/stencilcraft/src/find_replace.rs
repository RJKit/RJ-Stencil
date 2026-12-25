//! Edit › Find and Replace… and Edit › Find Next over the document's live text,
//! backed by `craft-text`'s shared [`FindReplaceDialog`] and [`FindPattern`].

use std::ops::Range;

use craft_text::find::{FindOptions, FindPattern};
use craft_text::ui::find::{FindLabels, FindReplaceDialog, FindRequest, FindTab, ReplaceButtons};
use craft_ui::dialog::{DialogStack, StackDialog as _};
use eframe::egui;
use stencilcraft_engine::Command;
use stencilcraft_engine::text::{TextEdit, TextReplaceAll, replace_match_at};

use crate::StencilApp;

/// Maximum matches enumerated per live text object for navigation and counts.
const MAX_MATCHES_PER_SHAPE: usize = 2_000;

/// One match inside a live text shape (character range).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextMatch {
    pub shape_id: u64,
    pub range: Range<usize>,
}

/// Session state for Edit › Find and Replace… and Edit › Find Next.
#[derive(Debug)]
pub struct FindReplaceState {
    pub dialog: Option<FindReplaceDialog>,
    pub last_query: String,
    pub last_replace: String,
    pub last_options: FindOptions,
    pub current: Option<TextMatch>,
}

impl Default for FindReplaceState {
    fn default() -> Self {
        Self {
            dialog: None,
            last_query: String::new(),
            last_replace: String::new(),
            last_options: FindOptions {
                literal: true,
                ..Default::default()
            },
            current: None,
        }
    }
}

impl StencilApp {
    /// Edit › Find and Replace…: open or focus the shared Craft Find and Replace dialog.
    pub fn open_find_replace(&mut self, tab: FindTab) {
        if let Some(dialog) = self.find_replace.dialog.as_mut() {
            dialog.show_tab(tab, None);
            return;
        }
        let mut dialog = FindReplaceDialog::new(self.find_replace.last_query.clone(), tab)
            .key("edit.find-replace".to_string())
            .replace_with(self.find_replace.last_replace.clone())
            .options(self.find_replace.last_options)
            .replace_buttons(ReplaceButtons::Separate)
            .focus_inputs(true);
        dialog.set_matched(self.find_replace.current.is_some());
        self.find_replace.dialog = Some(dialog);
    }

    /// Edit › Find Next: step to the next match of the last query, or open the dialog if none.
    pub fn find_next_action(&mut self) {
        let query = self.find_replace.last_query.clone();
        if query.is_empty() {
            self.open_find_replace(FindTab::Find);
            return;
        }
        let options = self.find_replace.last_options;
        self.run_find_request(FindRequest::find_next(query, options));
    }

    /// All matches across unlocked live text objects in document order.
    pub fn collect_text_matches(&self, pattern: &FindPattern) -> Vec<TextMatch> {
        let mut matches = Vec::new();
        for shape in self.engine.doc.shapes() {
            if self.engine.doc.shape_locked(shape.id) {
                continue;
            }
            let Some(spec) = shape.text.as_deref() else {
                continue;
            };
            for range in pattern.find_all(&spec.text, MAX_MATCHES_PER_SHAPE) {
                matches.push(TextMatch {
                    shape_id: shape.id,
                    range,
                });
            }
        }
        matches
    }

    fn set_find_feedback(&mut self, matched: bool, message: String) {
        if let Some(dialog) = self.find_replace.dialog.as_mut() {
            dialog.set_matched(matched);
            dialog.set_message(message.clone());
        }
        self.status = message;
    }

    /// Find the next match after `current` (or starting at `current` when `include_current`).
    fn step_to_match(&mut self, query: &str, options: FindOptions, include_current: bool) -> bool {
        let labels = FindLabels::default();
        let pattern = match FindPattern::compile(query, &options) {
            Ok(pattern) if !pattern.is_empty() => pattern,
            Ok(_) => {
                self.find_replace.current = None;
                self.set_find_feedback(false, String::new());
                return false;
            }
            Err(err) => {
                self.find_replace.current = None;
                self.set_find_feedback(false, labels.error(&err));
                return false;
            }
        };
        let matches = self.collect_text_matches(&pattern);
        if matches.is_empty() {
            self.find_replace.current = None;
            let msg = labels
                .not_found
                .fill(&[("app", "StencilCraft"), ("text", query)]);
            self.set_find_feedback(false, msg);
            return false;
        }
        let next_index = match self.find_replace.current.as_ref() {
            Some(cur) => {
                let order = self.shape_document_order(cur.shape_id);
                matches
                    .iter()
                    .position(|m| {
                        let m_order = self.shape_document_order(m.shape_id);
                        if m_order != order {
                            m_order > order
                        } else if include_current {
                            m.range.start >= cur.range.start
                        } else {
                            m.range.start > cur.range.start
                        }
                    })
                    .unwrap_or(0)
            }
            None => 0,
        };
        let Some(picked) = matches.get(next_index).cloned() else {
            return false;
        };
        self.set_selection(vec![picked.shape_id]);
        self.find_replace.current = Some(picked);
        let msg = crate::i18n::fill(
            "Match {index} of {total}",
            &[
                ("index", &(next_index + 1).to_string()),
                ("total", &matches.len().to_string()),
            ],
        );
        self.set_find_feedback(true, msg);
        true
    }

    fn shape_document_order(&self, id: u64) -> usize {
        self.engine
            .doc
            .shapes()
            .position(|shape| shape.id == id)
            .unwrap_or(usize::MAX)
    }

    /// Execute one request from [`FindReplaceDialog`] or `Edit › Find Next`.
    pub fn run_find_request(&mut self, request: FindRequest) {
        let labels = FindLabels::default();
        match request {
            FindRequest::FindNext { query, options, .. } => {
                let options = FindOptions {
                    literal: !options.regex && !options.wildcards,
                    ..options
                };
                self.find_replace.last_query = query.clone();
                self.find_replace.last_options = options;
                self.step_to_match(&query, options, false);
            }
            FindRequest::Replace {
                query,
                with,
                options,
                find_next,
                ..
            } => {
                let options = FindOptions {
                    literal: !options.regex && !options.wildcards,
                    ..options
                };
                self.find_replace.last_query = query.clone();
                self.find_replace.last_replace = with.clone();
                self.find_replace.last_options = options;
                let pattern = match FindPattern::compile(&query, &options) {
                    Ok(pattern) if !pattern.is_empty() => pattern,
                    Ok(_) => return,
                    Err(err) => {
                        self.find_replace.current = None;
                        self.set_find_feedback(false, labels.error(&err));
                        return;
                    }
                };
                // Ensure we have a live current match before replacing.
                let valid_current = self.find_replace.current.clone().filter(|cur| {
                    self.text_spec_of(cur.shape_id).is_some_and(|spec| {
                        pattern
                            .find_all(&spec.text, MAX_MATCHES_PER_SHAPE)
                            .contains(&cur.range)
                    })
                });
                let Some(cur) = valid_current else {
                    self.step_to_match(&query, options, false);
                    return;
                };
                let Some(spec) = self.text_spec_of(cur.shape_id) else {
                    return;
                };
                let Some(replaced) = replace_match_at(&spec.text, &pattern, &cur.range, &with)
                else {
                    return;
                };
                let delta_end = cur.range.start + with.chars().count();
                if let Err(err) = self.engine.run(Command::TextEdit(TextEdit {
                    id: cur.shape_id,
                    text: Some(replaced),
                    ..Default::default()
                })) {
                    self.set_find_feedback(false, err.to_string());
                    return;
                }
                self.find_replace.current = Some(TextMatch {
                    shape_id: cur.shape_id,
                    range: cur.range.start..delta_end,
                });
                if find_next {
                    // Advance past the inserted replacement text.
                    self.find_replace.current = Some(TextMatch {
                        shape_id: cur.shape_id,
                        range: delta_end..delta_end,
                    });
                    self.step_to_match(&query, options, true);
                } else {
                    self.set_find_feedback(true, labels.replaced.fill(&[("n", "1")]));
                }
            }
            FindRequest::ReplaceAll {
                query,
                with,
                options,
                ..
            } => {
                let options = FindOptions {
                    literal: !options.regex && !options.wildcards,
                    ..options
                };
                self.find_replace.last_query = query.clone();
                self.find_replace.last_replace = with.clone();
                self.find_replace.last_options = options;
                let pattern = match FindPattern::compile(&query, &options) {
                    Ok(pattern) if !pattern.is_empty() => pattern,
                    Ok(_) => return,
                    Err(err) => {
                        self.find_replace.current = None;
                        self.set_find_feedback(false, labels.error(&err));
                        return;
                    }
                };
                let total_matches = self.collect_text_matches(&pattern).len();
                if total_matches == 0 {
                    self.find_replace.current = None;
                    let msg = labels
                        .not_found
                        .fill(&[("app", "StencilCraft"), ("text", &query)]);
                    self.set_find_feedback(false, msg);
                    return;
                }
                match self.engine.run(Command::TextReplaceAll(TextReplaceAll {
                    find: query,
                    replace: with,
                    options,
                    ids: Vec::new(),
                })) {
                    Ok(_) => {
                        self.find_replace.current = None;
                        let msg = labels.replaced.fill(&[("n", &total_matches.to_string())]);
                        self.set_find_feedback(false, msg);
                    }
                    Err(err) => {
                        self.set_find_feedback(false, err.to_string());
                    }
                }
            }
            _ => {}
        }
    }

    /// Render the modeless Find and Replace dialog while open.
    pub fn find_replace_dialog(&mut self, ui: &mut egui::Ui) {
        let Some(mut dialog) = self.find_replace.dialog.take() else {
            return;
        };
        let stack = DialogStack::default();
        let closed = dialog.show(ui, &stack).is_some();
        let request = dialog.take_request();
        if !closed {
            self.find_replace.dialog = Some(dialog);
        }
        if let Some(request) = request {
            self.run_find_request(request);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stencilcraft_engine::text::{SINGLE_LINE_FAMILY, TextAdd};
    use stencilcraft_geom::Point;

    fn app_with(texts: &[&str]) -> (StencilApp, Vec<u64>) {
        let mut app = StencilApp::new(None);
        for text in texts {
            let mut spec = app.new_text_spec((*text).to_string(), Point::new(10.0, 10.0));
            spec.font.family = SINGLE_LINE_FAMILY.to_string();
            spec.font.file = None;
            app.run_command(Command::TextAdd(TextAdd { spec, style: None }));
        }
        let ids = app
            .engine
            .doc
            .shapes()
            .filter(|s| s.text.is_some())
            .map(|s| s.id)
            .collect();
        (app, ids)
    }

    fn text(app: &StencilApp, id: u64) -> String {
        app.text_spec_of(id).map(|s| s.text).unwrap_or_default()
    }

    #[test]
    fn find_next_replace_and_replace_all_step_and_undo_cleanly() {
        let (mut app, ids) = app_with(&["Hello world, hello", "HELLO again"]);
        app.open_find_replace(FindTab::Replace);
        assert!(app.find_replace.dialog.is_some());

        let opts = FindOptions {
            literal: true,
            ..Default::default()
        };
        app.run_find_request(FindRequest::find_next("hello", opts));
        assert_eq!(app.selected_shapes, vec![ids[0]]);
        assert_eq!(
            app.find_replace.current,
            Some(TextMatch {
                shape_id: ids[0],
                range: 0..5,
            })
        );

        // Replace one occurrence and advance to the next match in the same shape.
        app.run_find_request(FindRequest::replace("hello", "Hi", opts));
        assert_eq!(text(&app, ids[0]), "Hi world, hello");
        assert_eq!(
            app.find_replace.current,
            Some(TextMatch {
                shape_id: ids[0],
                range: 10..15,
            })
        );

        // Find Next via the menu action moves into the second text object.
        app.find_next_action();
        assert_eq!(app.selected_shapes, vec![ids[1]]);

        // Replace All across all remaining matches in a single undo step.
        let undo_before = app.engine.undo_labels().len();
        app.run_find_request(FindRequest::replace_all("hello", "Hey", opts));
        assert_eq!(text(&app, ids[0]), "Hi world, Hey");
        assert_eq!(text(&app, ids[1]), "Hey again");
        assert_eq!(app.engine.undo_labels().len(), undo_before + 1);

        // One undo reverts both text shapes together.
        assert!(app.engine.undo());
        assert_eq!(text(&app, ids[0]), "Hi world, hello");
        assert_eq!(text(&app, ids[1]), "HELLO again");
    }

    #[test]
    fn find_replace_dialog_renders_and_closes() {
        use crate::ui_e2e::settle;
        use egui_kittest::Harness;
        use egui_kittest::kittest::Queryable as _;

        let (mut app, _) = app_with(&["Cut line"]);
        app.open_find_replace(FindTab::Replace);
        let mut h = Harness::builder()
            .with_step_dt(0.05)
            .with_max_steps(crate::ui_e2e::MAX_SETTLE_STEPS)
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx).expect("install runtime");
            })
            .build_ui_state(|ui, app: &mut StencilApp| app.find_replace_dialog(ui), app);
        settle(&mut h);
        let dialog = h.get_by_role_and_label(egui::accesskit::Role::Dialog, "Find and Replace");
        assert!(dialog.rect().width() > 0.0);
        let close = dialog
            .get_all_by_label("Close")
            .last()
            .expect("Close button");
        close.click();
        settle(&mut h);
        assert!(h.state().find_replace.dialog.is_none());
    }
}
