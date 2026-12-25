//! File › Mail Merge…: pick a CSV file and fill the document from it (`text.mail-merge`).

use stencilcraft_engine::text::mail_merge::{MailMerge, MailMergeReport, read_csv_file};
use stencilcraft_engine::{Command, Effect};

use crate::{StencilApp, i18n};

impl StencilApp {
    /// Whether the document has live text, which is where placeholders live.
    pub fn has_live_text(&self) -> bool {
        self.engine.doc.shapes().any(|shape| shape.text.is_some())
    }

    /// Ask for a CSV file and merge it into the document. The outcome, with the
    /// placeholders and columns that matched nothing, goes to the status line.
    pub fn mail_merge_dialog(&mut self) {
        let Some(path) = self.picker.open(&[("CSV", &["csv", "tsv", "txt"])]) else {
            return;
        };
        let file = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        let merge = read_csv_file(&path)
            .map_err(|error| error.to_string())
            .and_then(|csv| {
                // The command's own defaults: as many copies to a row as fit the board.
                serde_json::from_value::<MailMerge>(serde_json::json!({ "csv": csv }))
                    .map_err(|error| error.to_string())
            });
        // Typing into a text object ends before its text is replaced.
        self.end_text_session();
        let result = merge.and_then(|merge| {
            self.engine
                .run(Command::TextMailMerge(merge))
                .map_err(|error| error.to_string())
        });
        match result {
            Ok(Effect::MailMerged(report)) => {
                self.status = merge_status(&report, &file);
                // The report already lists every copy, including group members.
                self.select_exact(report.ids);
                self.selected_images.clear();
                self.selected_image = None;
            }
            Ok(_) => {}
            Err(error) => {
                self.status = i18n::fill("mail merge failed: {error}", &[("error", &error)]);
            }
        }
    }
}

fn merge_status(report: &MailMergeReport, file: &str) -> String {
    let mut status = i18n::fill(
        "mail merge: {rows} copies from {file}",
        &[("rows", &report.rows.to_string()), ("file", file)],
    );
    if !report.unmatched_placeholders.is_empty() {
        status.push_str("; ");
        status.push_str(&i18n::fill(
            "placeholders with no column: {names}",
            &[("names", &report.unmatched_placeholders.join(", "))],
        ));
    }
    if !report.unused_columns.is_empty() {
        status.push_str("; ");
        status.push_str(&i18n::fill(
            "columns not used: {names}",
            &[("names", &report.unused_columns.join(", "))],
        ));
    }
    status
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TopMenuAction;
    use crate::pickers::{Pick, Picker};

    fn template() -> StencilApp {
        let mut app = StencilApp::new(None);
        let add: Command = serde_json::from_value(serde_json::json!({
            "command": "text.add",
            "params": {"text": "{name} {team}", "font": {"family": "StencilCraft Single Line"},
                       "size": 24, "x": 10, "y": 20},
        }))
        .expect("command parses");
        app.engine.run(add).expect("text added");
        app
    }

    fn csv(name: &str, text: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("stencilcraft-mail-merge-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join(name);
        std::fs::write(&path, text).expect("csv written");
        path
    }

    #[test]
    fn the_menu_entry_merges_the_picked_file_and_reports_what_did_not_match() {
        let mut app = template();
        let before = app.engine.doc.shape_count();
        let path = csv("guests.csv", "name,notes\nAda,x\nGrace,y\nEdsger,z\n");
        app.picker = Picker::scripted([Pick::Path(path)]);
        app.handle_menu_action(TopMenuAction::MailMerge);

        assert_eq!(app.engine.doc.shape_count(), before + 2);
        assert_eq!(app.selected_shapes.len(), 3, "the copies are selected");
        for part in ["3", "guests.csv", "team", "notes"] {
            assert!(app.status.contains(part), "{part}: {}", app.status);
        }
        // One undo brings the template back.
        app.engine.run(Command::Undo).expect("undo");
        assert_eq!(app.engine.doc.shape_count(), before);
    }

    #[test]
    fn a_cancelled_pick_or_a_bad_file_changes_nothing_and_a_failure_says_why() {
        let mut app = template();
        let before = app.engine.doc.clone();
        app.status = "ready".to_string();
        app.picker = Picker::scripted([Pick::Cancel]);
        app.handle_menu_action(TopMenuAction::MailMerge);
        assert_eq!(app.status, "ready");

        let path = csv("empty.csv", "name,notes\n");
        app.picker = Picker::scripted([Pick::Path(path)]);
        app.handle_menu_action(TopMenuAction::MailMerge);
        assert!(app.status.contains("no data rows"), "{}", app.status);
        assert_eq!(app.engine.doc, before);
    }
}
