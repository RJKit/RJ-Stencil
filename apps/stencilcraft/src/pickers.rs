//! The file and folder dialogs the app asks for.
//!
//! Every pick goes through [`Picker`] so a test or a headless run can answer it: the
//! desktop app uses the system dialog, a scripted picker returns queued paths and an
//! empty queue cancels, exactly as the user pressing Cancel does.

use std::collections::VecDeque;
use std::path::PathBuf;

/// The environment variable a headless run sets to answer picks without a display:
/// entries separated by `::`, and `-` for Cancel.
pub const SCRIPT_ENV: &str = "STENCILCRAFT_PICKER";

/// One answer a scripted picker gives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pick {
    Path(PathBuf),
    Cancel,
}

/// Where a dialog comes from.
#[derive(Default)]
pub enum Picker {
    /// The platform's file dialog.
    #[default]
    System,
    /// Answers queued by a test or `STENCILCRAFT_PICKER`; an empty queue cancels.
    Scripted(VecDeque<Pick>),
}

impl Picker {
    /// A picker that answers with `picks` in order and then cancels.
    #[cfg(test)]
    pub fn scripted(picks: impl IntoIterator<Item = Pick>) -> Self {
        Self::Scripted(picks.into_iter().collect())
    }

    /// `System`, unless a headless run scripted the picks.
    pub fn from_env() -> Self {
        let Ok(script) = std::env::var(SCRIPT_ENV) else {
            return Self::System;
        };
        Self::Scripted(
            script
                .split("::")
                .filter(|entry| !entry.is_empty())
                .map(|entry| {
                    if entry == "-" {
                        Pick::Cancel
                    } else {
                        Pick::Path(PathBuf::from(entry))
                    }
                })
                .collect(),
        )
    }

    /// How many answers are still queued.
    #[cfg(test)]
    pub fn remaining(&self) -> Option<usize> {
        match self {
            Self::System => None,
            Self::Scripted(picks) => Some(picks.len()),
        }
    }

    /// The next answer, or the system dialog when nothing is scripted.
    fn take(&mut self) -> Option<Pick> {
        match self {
            Self::System => None,
            Self::Scripted(picks) => Some(picks.pop_front().unwrap_or(Pick::Cancel)),
        }
    }

    /// Pick a file to read.
    pub fn open(&mut self, filters: &[(&str, &[&str])]) -> Option<PathBuf> {
        match self.take() {
            Some(Pick::Path(path)) => Some(path),
            Some(Pick::Cancel) => None,
            #[cfg(not(target_arch = "wasm32"))]
            None => {
                let mut dialog = rfd::FileDialog::new();
                for (name, extensions) in filters {
                    dialog = dialog.add_filter(*name, extensions);
                }
                dialog.pick_file()
            }
            #[cfg(target_arch = "wasm32")]
            None => {
                let _ = filters;
                None
            }
        }
    }

    /// Pick a file to write, suggesting `suggested`.
    pub fn save(&mut self, filters: &[(&str, &[&str])], suggested: &str) -> Option<PathBuf> {
        match self.take() {
            Some(Pick::Path(path)) => Some(path),
            Some(Pick::Cancel) => None,
            #[cfg(not(target_arch = "wasm32"))]
            None => {
                let mut dialog = rfd::FileDialog::new();
                for (name, extensions) in filters {
                    dialog = dialog.add_filter(*name, extensions);
                }
                let suggested_path = std::path::Path::new(suggested);
                if let Some(parent) = suggested_path
                    .parent()
                    .filter(|parent| !parent.as_os_str().is_empty())
                {
                    dialog = dialog.set_directory(parent);
                }
                let file_name = suggested_path
                    .file_name()
                    .and_then(std::ffi::OsStr::to_str)
                    .unwrap_or(suggested);
                dialog.set_file_name(file_name).save_file()
            }
            #[cfg(target_arch = "wasm32")]
            None => {
                let _ = (filters, suggested);
                None
            }
        }
    }

    /// Pick a folder to write a set of files into.
    pub fn folder(&mut self) -> Option<PathBuf> {
        match self.take() {
            Some(Pick::Path(path)) => Some(path),
            Some(Pick::Cancel) => None,
            #[cfg(not(target_arch = "wasm32"))]
            None => rfd::FileDialog::new().pick_folder(),
            #[cfg(target_arch = "wasm32")]
            None => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dry_script_cancels_rather_than_opening_a_dialog() {
        let mut picker = Picker::scripted([Pick::Path(PathBuf::from("/tmp/a"))]);
        assert_eq!(
            picker.open(&[("All", &["*"])]),
            Some(PathBuf::from("/tmp/a"))
        );
        assert_eq!(picker.remaining(), Some(0));
        assert_eq!(picker.open(&[("All", &["*"])]), None);
        assert_eq!(picker.save(&[("All", &["*"])], "a"), None);
        assert_eq!(picker.folder(), None);
    }

    #[test]
    fn cancel_answers_like_the_user_pressed_cancel() {
        let mut picker = Picker::scripted([Pick::Cancel, Pick::Path(PathBuf::from("/tmp/b"))]);
        assert_eq!(picker.open(&[]), None);
        assert_eq!(picker.folder(), Some(PathBuf::from("/tmp/b")));
    }
}
