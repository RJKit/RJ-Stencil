//! Persist the user's dock panel arrangement in `workspace.json` under the profile config dir.
//! Follows `craft-libs/docs/ui-docking.md`: validate before reconciling, and keep an invalid or
//! newer-version file untouched on disk until the user explicitly resets the layout.

use std::path::Path;

use craft_behavior::dock::{Permissions, Workspace};

use crate::WorkspacePanel;

pub const FILE_NAME: &str = "workspace.json";

const MAX_WORKSPACE_BYTES: u64 = 1024 * 1024;

pub enum LoadOutcome {
    Loaded(Workspace<WorkspacePanel>),
    Missing,
    Preserved(String),
}

pub fn load(
    path: &Path,
    default: &Workspace<WorkspacePanel>,
    permissions: impl Fn(&WorkspacePanel) -> Permissions,
) -> LoadOutcome {
    let meta = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return LoadOutcome::Missing,
        Err(error) => return LoadOutcome::Preserved(format!("could not read metadata: {error}")),
    };
    if meta.len() > MAX_WORKSPACE_BYTES {
        return LoadOutcome::Preserved(format!(
            "file exceeds {MAX_WORKSPACE_BYTES} bytes ({} bytes)",
            meta.len()
        ));
    }
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) => return LoadOutcome::Preserved(format!("could not read file: {error}")),
    };
    let mut workspace: Workspace<WorkspacePanel> = match serde_json::from_slice(&bytes) {
        Ok(workspace) => workspace,
        Err(error) => return LoadOutcome::Preserved(format!("invalid JSON: {error}")),
    };
    if let Err(error) = workspace.validate() {
        return LoadOutcome::Preserved(format!("validation failed: {error}"));
    }
    workspace.reconcile(|_| true, permissions, default);
    LoadOutcome::Loaded(workspace)
}

pub fn save(path: &Path, workspace: &Workspace<WorkspacePanel>) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "workspace path has no parent directory".to_owned())?;
    std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let bytes = serde_json::to_vec_pretty(workspace).map_err(|error| error.to_string())?;
    craft_atomic::atomic_write(path, &bytes).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use craft_behavior::dock::{Action, DockPlacement, SplitSize};

    use super::{FILE_NAME, LoadOutcome, MAX_WORKSPACE_BYTES, load, save};
    use crate::WorkspacePanel;

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "stencilcraft-workspace-store-{label}-{}-{n}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn file(&self) -> PathBuf {
            self.0.join(FILE_NAME)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn roundtrip_preserves_opened_panel() {
        let dir = TempDir::new("roundtrip");
        let path = dir.file();
        let default = crate::default_workspace();
        let mut ws = (*default).clone();
        ws.apply(
            Action::open(WorkspacePanel::Trace, None),
            false,
            crate::panel_permissions,
        )
        .unwrap();
        assert!(ws.layout().contains(&WorkspacePanel::Trace));

        save(&path, &ws).unwrap();
        match load(&path, &default, crate::panel_permissions) {
            LoadOutcome::Loaded(loaded) => {
                assert!(loaded.layout().contains(&WorkspacePanel::Trace));
            }
            LoadOutcome::Missing => panic!("expected saved workspace"),
            LoadOutcome::Preserved(reason) => panic!("expected valid workspace: {reason}"),
        }
    }

    #[test]
    fn corrupt_file_is_preserved_and_not_overwritten() {
        let dir = TempDir::new("corrupt");
        let path = dir.file();
        let raw = b"{ not valid json";
        std::fs::write(&path, raw).unwrap();

        let default = crate::default_workspace();
        match load(&path, &default, crate::panel_permissions) {
            LoadOutcome::Preserved(_) => {}
            _ => panic!("expected Preserved for corrupt file"),
        }
        assert_eq!(std::fs::read(&path).unwrap(), raw);
    }

    #[test]
    fn future_version_file_is_preserved() {
        let dir = TempDir::new("future");
        let path = dir.file();
        let default = crate::default_workspace();
        let mut value = serde_json::to_value(&*default).unwrap();
        value["version"] = serde_json::json!(999);
        let raw = serde_json::to_vec(&value).unwrap();
        std::fs::write(&path, &raw).unwrap();

        match load(&path, &default, crate::panel_permissions) {
            LoadOutcome::Preserved(_) => {}
            _ => panic!("expected Preserved for future version"),
        }
        assert_eq!(std::fs::read(&path).unwrap(), raw);
    }

    #[test]
    fn missing_file_returns_missing() {
        let dir = TempDir::new("missing");
        let default = crate::default_workspace();
        assert!(matches!(
            load(&dir.file(), &default, crate::panel_permissions),
            LoadOutcome::Missing
        ));
    }

    #[test]
    fn oversized_file_is_preserved() {
        let dir = TempDir::new("oversized");
        let path = dir.file();
        let raw = vec![b' '; (MAX_WORKSPACE_BYTES + 1) as usize];
        std::fs::write(&path, &raw).unwrap();

        let default = crate::default_workspace();
        assert!(matches!(
            load(&path, &default, crate::panel_permissions),
            LoadOutcome::Preserved(_)
        ));
        assert_eq!(std::fs::read(&path).unwrap().len(), raw.len());
    }

    #[test]
    fn reset_workspace_clears_preserved_flag_and_saves_default() {
        let dir = TempDir::new("reset");
        let path = dir.file();
        std::fs::write(&path, b"corrupt").unwrap();

        let mut app = crate::StencilApp::new(None);
        app.workspace_path = Some(path.clone());
        app.workspace_file_preserved = true;
        app.save_workspace();
        assert_eq!(std::fs::read(&path).unwrap(), b"corrupt");

        app.reset_workspace();
        assert!(!app.workspace_file_preserved);
        let default = crate::default_workspace();
        assert!(matches!(
            load(&path, &default, crate::panel_permissions),
            LoadOutcome::Loaded(_)
        ));
    }

    #[test]
    fn failed_save_keeps_workspace_dirty_until_retry_succeeds() {
        let dir = TempDir::new("failed-save");
        let path = dir.file();
        // A directory at the target path makes rename fail reliably.
        std::fs::create_dir(&path).unwrap();

        let mut app = crate::StencilApp::new(None);
        app.workspace_path = Some(path.clone());
        assert!(!app.workspace_dirty);

        app.show_panel(WorkspacePanel::Trace);
        assert!(app.workspace_dirty);

        std::fs::remove_dir(&path).unwrap();

        let before = std::sync::Arc::clone(&app.workspace);
        let dock_ws = app.begin_dock_pass();
        app.finish_dock_pass(&before, dock_ws, Vec::new(), false);
        assert!(!path.exists());
        assert!(app.workspace_dirty);

        app.save_workspace();
        assert!(!app.workspace_dirty);

        let default = crate::default_workspace();
        match load(&path, &default, crate::panel_permissions) {
            LoadOutcome::Loaded(loaded) => {
                assert!(loaded.layout().contains(&WorkspacePanel::Trace));
            }
            LoadOutcome::Missing => panic!("expected saved workspace after retry"),
            LoadOutcome::Preserved(reason) => panic!("expected valid workspace: {reason}"),
        }
    }

    #[test]
    fn starter_mode_toggle_preserves_unreadable_workspace_file() {
        let dir = TempDir::new("starter-preserved");
        let path = dir.file();
        std::fs::write(&path, b"corrupt").unwrap();

        let mut app = crate::StencilApp::new(None);
        app.workspace_path = Some(path.clone());
        app.workspace_file_preserved = true;

        app.prefs.starter_mode = true;
        app.apply_default_workspace(false);
        assert_eq!(app.workspace, crate::starter_workspace());
        assert!(app.workspace_file_preserved);
        assert_eq!(std::fs::read(&path).unwrap(), b"corrupt");

        app.reset_workspace();
        assert!(!app.workspace_file_preserved);
        let default = crate::default_workspace();
        assert!(matches!(
            load(&path, &default, crate::panel_permissions),
            LoadOutcome::Loaded(_)
        ));
    }

    fn root_split_size(ws: &craft_behavior::dock::Workspace<WorkspacePanel>) -> Option<SplitSize> {
        match &ws.layout().root {
            Some(craft_behavior::dock::Node::Split { size, .. }) => Some(*size),
            _ => None,
        }
    }

    #[test]
    fn dock_pass_reconciles_body_panel_changes_with_dock_edits() {
        let dir = TempDir::new("dock-reconcile");
        let path = dir.file();

        let mut app = crate::StencilApp::new(None);
        app.workspace_path = Some(path.clone());
        assert!(!app.workspace.layout().contains(&WorkspacePanel::Trace));
        assert_ne!(
            root_split_size(&app.workspace),
            Some(SplitSize::Ratio(0.65))
        );

        let before = std::sync::Arc::clone(&app.workspace);
        let mut dock_ws = app.begin_dock_pass();
        std::sync::Arc::make_mut(&mut dock_ws)
            .apply(
                Action::resize_split(Vec::new(), SplitSize::Ratio(0.65)),
                false,
                crate::panel_permissions,
            )
            .unwrap();

        app.show_panel(WorkspacePanel::Trace);
        assert!(!path.exists());
        assert!(app.workspace_dirty);

        app.finish_dock_pass(&before, dock_ws, Vec::new(), false);
        assert!(!app.workspace_dirty);
        assert!(app.workspace.layout().contains(&WorkspacePanel::Trace));
        assert_eq!(
            root_split_size(&app.workspace),
            Some(SplitSize::Ratio(0.65))
        );

        let default = crate::default_workspace();
        match load(&path, &default, crate::panel_permissions) {
            LoadOutcome::Loaded(loaded) => {
                assert_eq!(loaded, *app.workspace);
                assert!(loaded.layout().contains(&WorkspacePanel::Trace));
                assert_eq!(root_split_size(&loaded), Some(SplitSize::Ratio(0.65)));
            }
            LoadOutcome::Missing => panic!("expected saved workspace"),
            LoadOutcome::Preserved(reason) => panic!("expected valid workspace: {reason}"),
        }
    }

    #[test]
    fn roundtrip_preserves_repositioned_floated_resized_and_closed_panels() {
        let dir = TempDir::new("reposition");
        let path = dir.file();
        let default = crate::default_workspace();
        let mut ws = (*default).clone();

        ws.apply(
            Action::open_at(
                WorkspacePanel::Trace,
                WorkspacePanel::Inspector,
                DockPlacement::tab(None),
            ),
            false,
            crate::panel_permissions,
        )
        .unwrap();
        let float_rect = eframe::egui::Rect::from_min_size(
            eframe::egui::pos2(120.0, 90.0),
            eframe::egui::vec2(280.0, 360.0),
        );
        ws.apply(
            Action::float(WorkspacePanel::Offset, float_rect),
            false,
            crate::panel_permissions,
        )
        .unwrap();
        ws.apply(
            Action::resize_split(Vec::new(), SplitSize::Ratio(0.65)),
            false,
            crate::panel_permissions,
        )
        .unwrap();
        ws.apply(
            Action::close(WorkspacePanel::Replicate),
            false,
            crate::panel_permissions,
        )
        .unwrap();

        save(&path, &ws).unwrap();
        match load(&path, &default, crate::panel_permissions) {
            LoadOutcome::Loaded(loaded) => {
                assert_eq!(loaded, ws);
                assert!(loaded.layout().contains(&WorkspacePanel::Trace));
                assert!(!loaded.layout().contains(&WorkspacePanel::Replicate));
                assert!(
                    loaded
                        .layout()
                        .floating
                        .iter()
                        .any(|w| w.contains(&WorkspacePanel::Offset))
                );
            }
            LoadOutcome::Missing => panic!("expected saved workspace"),
            LoadOutcome::Preserved(reason) => panic!("expected valid workspace: {reason}"),
        }
    }
}
