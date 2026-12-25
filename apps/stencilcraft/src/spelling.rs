//! Type › Spelling… (F7): the framework's Check Spelling dialog over the document's live text,
//! with the bundled English dictionary and the user's own words (kept in the preferences).

use craft_text::spell::{Dictionary, UserWords, words};
use craft_text::ui::spelling::{
    CheckSpellingDialog, SUGGESTION_COUNT, SpellingAction, SpellingItem,
};
use eframe::egui;
use stencilcraft_engine::Command;
use stencilcraft_engine::text::TextEdit;

use crate::StencilApp;

/// The most misspellings listed in one pass.
const MAX_ITEMS: usize = 2_000;

/// `text` with every whole word equal to `word` replaced by `to`.
fn replace_word(text: &str, word: &str, to: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for range in words(text) {
        if text.get(range.clone()) == Some(word) {
            out.push_str(text.get(at..range.start).unwrap_or_default());
            out.push_str(to);
            at = range.end;
        }
    }
    out.push_str(text.get(at..).unwrap_or_default());
    out
}

impl StencilApp {
    /// The live text objects to check: every one with `all_layers`, else the selected ones
    /// (every one when no text is selected).
    fn spelling_targets(&self, all_layers: bool) -> Vec<(u64, String)> {
        let selected: Vec<u64> = self.selected_text_ids().collect();
        self.engine
            .doc
            .shapes()
            .filter_map(|shape| Some((shape.id, shape.text.as_deref()?.text.clone())))
            .filter(|(id, _)| all_layers || selected.is_empty() || selected.contains(id))
            .collect()
    }

    /// Every misspelling in the text to check, skipping the user's words and `ignored`.
    pub fn find_misspellings(&self, all_layers: bool, ignored: &[String]) -> Vec<SpellingItem> {
        let dictionary = Dictionary::english();
        let user = UserWords::from_words(self.prefs.spelling_words.iter().chain(ignored).cloned());
        let mut out = Vec::new();
        for (id, text) in self.spelling_targets(all_layers) {
            for miss in dictionary.misspellings(&text, &user) {
                if out.len() >= MAX_ITEMS {
                    return out;
                }
                let before = text.get(..miss.range.start).unwrap_or_default();
                let after = text.get(miss.range.end..).unwrap_or_default();
                let suggestions = dictionary.suggest(&miss.word, SUGGESTION_COUNT);
                out.push(
                    SpellingItem::new(id, miss.range, miss.word, suggestions)
                        .context(before, after),
                );
            }
        }
        out
    }

    /// Type › Spelling…: open the dialog over the document's text.
    pub fn open_spelling(&mut self) {
        let items = self.find_misspellings(true, &[]);
        self.spelling = Some(CheckSpellingDialog::new(items).all_layers(true));
    }

    fn set_text(&mut self, id: u64, text: String) {
        if let Err(e) = self.engine.run(Command::TextEdit(TextEdit {
            id,
            text: Some(text),
            ..Default::default()
        })) {
            self.status = e.to_string();
        }
    }

    /// Change: `word` at `range` of `object` becomes `to`, while the word is still there.
    pub fn spelling_change(
        &mut self,
        object: u64,
        range: std::ops::Range<usize>,
        word: &str,
        to: &str,
    ) {
        let Some(mut text) = self.text_spec_of(object).map(|s| s.text) else {
            return;
        };
        if text.get(range.clone()) == Some(word) {
            text.replace_range(range, to);
            self.set_text(object, text);
        }
    }

    /// Change All: every whole `word` becomes `to`, in `object` or in all the text.
    pub fn spelling_change_all(&mut self, object: u64, word: &str, to: &str, all_layers: bool) {
        let targets: Vec<u64> = if all_layers {
            self.spelling_targets(true)
                .into_iter()
                .map(|(id, _)| id)
                .collect()
        } else {
            vec![object]
        };
        for id in targets {
            let Some(text) = self.text_spec_of(id).map(|s| s.text) else {
                continue;
            };
            let changed = replace_word(&text, word, to);
            if changed != text {
                self.set_text(id, changed);
            }
        }
    }

    /// Add: `word` joins the person's dictionary.
    pub fn spelling_add(&mut self, word: &str) {
        let mut user = UserWords::from_words(self.prefs.spelling_words.clone());
        if user.add(word) {
            self.prefs.spelling_words = user.words().to_vec();
            self.save_prefs();
        }
    }

    /// Remove `word` from the person's custom dictionary.
    pub fn spelling_remove(&mut self, word: &str) {
        let before = self.prefs.spelling_words.len();
        self.prefs.spelling_words.retain(|w| w != word);
        if self.prefs.spelling_words.len() != before {
            self.save_prefs();
        }
    }

    /// Edit › Edit Custom Dictionary…: view, add and remove learned spelling words.
    pub fn custom_dictionary_dialog(&mut self, ui: &mut egui::Ui) {
        use craft_ui::contract::{Bind, Props as _, Scroll, Show as _, ShowContainer as _};
        use craft_ui::dialog::Dialog;
        use craft_ui::display::Text;
        use craft_ui::layout_components::{Row, Stack};
        use craft_ui::sections::{DialogRole, FooterButton};
        use craft_ui::text::TextField;
        if !self.custom_dictionary_open {
            return;
        }
        let mut open = true;
        let mut draft = self.custom_dictionary_draft.clone();
        let mut add_word = false;
        let mut remove_word: Option<String> = None;
        let words = self.prefs.spelling_words.clone();
        let shown = Dialog::new(crate::i18n::t("Custom Dictionary"))
            .id_salt("custom-dictionary-dialog")
            .opened(Bind::bound(&mut open))
            .buttons([FooterButton::new(
                crate::i18n::t("Close"),
                DialogRole::Cancel,
            )])
            .show(ui, |ui, _| {
                Row::new().show(ui, |ui, _| {
                    let edit = TextField::new(
                        crate::i18n::t("Word"),
                        Bind::bound(&mut draft),
                    )
                    .id_salt("custom-dictionary-word")
                    .show(ui);
                    if draft.chars().count() > 80 {
                        draft = draft.chars().take(80).collect();
                    }
                    let trimmed = draft.trim();
                    let can_add = !trimmed.is_empty()
                        && !words.iter().any(|w| w.eq_ignore_ascii_case(trimmed));
                    if crate::panels::button(ui, &crate::i18n::t("Add"), can_add)
                        || (edit.events.committed().is_some() && can_add)
                    {
                        add_word = true;
                    }
                });
                let env = craft_ui::runtime::env::Env::of(ui);
                let height = craft_ui::style::StyleCx::of_env(ui.ctx(), &env).button_height();
                Stack::new()
                    .scroll(Scroll::vertical())
                    .room_height(height * 8.0)
                    .show(ui, |ui, _| {
                        if words.is_empty() {
                            crate::panels::hint(
                                ui,
                                &crate::i18n::t("No custom words yet. Add words above to ignore them during spell check."),
                            );
                        }
                        for word in &words {
                            Row::new().show(ui, |ui, _| {
                                let _ = Text::new(word.clone()).show(ui);
                                if crate::panels::button(ui, &crate::i18n::t("Remove"), true) {
                                    remove_word = Some(word.clone());
                                }
                            });
                        }
                    });
            });
        self.custom_dictionary_draft = draft;
        if add_word {
            let word = self.custom_dictionary_draft.trim().to_string();
            if !word.is_empty() {
                self.spelling_add(&word);
                self.custom_dictionary_draft.clear();
            }
        }
        if let Some(word) = remove_word {
            self.spelling_remove(&word);
        }
        if !open || shown.output.closed.is_some() || shown.output.picked.is_some() {
            self.custom_dictionary_open = false;
        }
    }

    /// Run one of the dialog's buttons on the document.
    pub fn spelling_action(&mut self, action: SpellingAction) {
        match action {
            SpellingAction::Change { item, to, .. } => {
                self.spelling_change(item.object, item.range, &item.word, &to);
            }
            SpellingAction::ChangeAll {
                item,
                to,
                all_layers,
                ..
            } => self.spelling_change_all(item.object, &item.word, &to, all_layers),
            SpellingAction::Add(word) => self.spelling_add(&word),
            _ => {}
        }
    }

    /// F7 opens Spelling… (not while typing).
    pub fn handle_spelling_key(&mut self, ctx: &egui::Context) -> bool {
        if crate::framework::editing_text(ctx) || self.text_session.is_some() {
            return false;
        }
        let pressed =
            crate::framework::take_shortcut(ctx, craft_keymap::Mods::NONE, craft_keymap::Key::F7);
        if pressed {
            self.open_spelling();
        }
        pressed
    }

    /// The dialog, while open: its buttons change the text, then it lists again.
    pub fn spelling_dialog(&mut self, ui: &mut egui::Ui) {
        let Some(mut dialog) = self.spelling.take() else {
            return;
        };
        let shown = dialog.show(ui);
        if let Some(action) = dialog.take_action() {
            self.spelling_action(action);
            dialog.set_items(self.find_misspellings(dialog.all_layers_checked(), dialog.ignored()));
        }
        if shown.closed.is_none() {
            self.spelling = Some(dialog);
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
        app.prefs.spelling_words.clear();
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
    fn replace_word_changes_whole_words_only() {
        assert_eq!(
            replace_word("teh cat, teh hat", "teh", "the"),
            "the cat, the hat"
        );
        assert_eq!(replace_word("tehran teh", "teh", "the"), "tehran the");
    }

    #[test]
    fn spelling_finds_changes_and_learns_words() {
        let (mut app, ids) = app_with(&["Happy birthdy Stencilcrafty", "birthdy wishes"]);
        let items = app.find_misspellings(true, &[]);
        let words: Vec<&str> = items.iter().map(|i| i.word.as_str()).collect();
        assert_eq!(words, ["birthdy", "Stencilcrafty", "birthdy"]);
        assert!(
            items[0].suggestions.iter().any(|s| s == "birthday"),
            "{:?}",
            items[0].suggestions
        );
        let first = &items[0];
        app.spelling_change(first.object, first.range.clone(), &first.word, "birthday");
        assert_eq!(text(&app, ids[0]), "Happy birthday Stencilcrafty");
        assert_eq!(
            text(&app, ids[1]),
            "birthdy wishes",
            "Change is one occurrence"
        );
        // A stale item (the text moved on) changes nothing.
        app.spelling_change(first.object, first.range.clone(), &first.word, "x");
        assert_eq!(text(&app, ids[0]), "Happy birthday Stencilcrafty");
        app.spelling_change_all(ids[1], "birthdy", "birthday", true);
        assert_eq!(text(&app, ids[1]), "birthday wishes");
        assert_eq!(
            app.find_misspellings(true, &["Stencilcrafty".to_string()])
                .len(),
            0,
            "ignored"
        );
        app.spelling_add("Stencilcrafty");
        assert!(app.find_misspellings(true, &[]).is_empty());
        app.spelling_remove("Stencilcrafty");
        assert_eq!(app.find_misspellings(true, &[]).len(), 1);
    }

    #[test]
    fn custom_dictionary_dialog_opens_and_closes() {
        use crate::ui_e2e::settle;
        use egui_kittest::Harness;
        use egui_kittest::kittest::Queryable as _;

        let mut app = StencilApp::new(None);
        app.prefs.spelling_words = vec!["Kerf".to_string()];
        app.handle_menu_action(crate::TopMenuAction::EditCustomDictionary);
        assert!(app.custom_dictionary_open);
        assert!(app.modal_open());

        let mut h = Harness::builder()
            .with_step_dt(0.05)
            .with_max_steps(crate::ui_e2e::MAX_SETTLE_STEPS)
            .with_context_setup(|ctx| {
                crate::framework::install_headless(ctx).expect("install runtime");
            })
            .build_ui_state(
                |ui, app: &mut StencilApp| app.custom_dictionary_dialog(ui),
                app,
            );
        settle(&mut h);
        let dialog = h.get_by_role_and_label(egui::accesskit::Role::Dialog, "Custom Dictionary");
        assert!(dialog.rect().width() > 0.0);
        let close = dialog
            .get_all_by_label("Close")
            .last()
            .expect("Close button");
        close.click();
        settle(&mut h);
        assert!(!h.state().custom_dictionary_open);
    }
}
