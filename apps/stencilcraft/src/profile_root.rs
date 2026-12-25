//! StencilCraft-specific nightly profile specification for `craft-nightly`.

use std::ffi::OsString;
use std::path::PathBuf;

use craft_nightly::AppProfileSpec;

use crate::build_flavor::{APP_ID as STABLE_PACKAGE_ID, NIGHTLY_PACKAGE_ID};
use crate::profile::PORTABLE_MARKER;

/// Canonical lowercase app identifier shared with ArtCraft Launcher.
pub const APP_ID: &str = "stencilcraft";

const PROFILE_FOLDERS: &[&str] = &["recovery", "library", "logs"];

/// Returns StencilCraft's [`AppProfileSpec`] populated from the current process environment.
pub fn spec() -> AppProfileSpec {
    spec_with_env(&|key| std::env::var_os(key))
}

fn spec_with_env(env: &impl Fn(&str) -> Option<OsString>) -> AppProfileSpec {
    AppProfileSpec {
        app_id: APP_ID,
        display_name: "StencilCraft",
        stable_dir_names: &["stencilcraft", "StencilCraft"],
        stable_package_id: STABLE_PACKAGE_ID,
        nightly_package_id: NIGHTLY_PACKAGE_ID,
        profile_root_env: None,
        forbidden_env_vars: &["STENCILCRAFT_CONFIG_DIR"],
        portable_markers: &[PORTABLE_MARKER],
        folder_only_entries: PROFILE_FOLDERS,
        extra_forbidden_roots: extra_forbidden_roots(env),
    }
}

fn non_empty_abs(env: &impl Fn(&str) -> Option<OsString>, key: &str) -> Option<PathBuf> {
    let value = env(key)?;
    if value.is_empty() {
        return None;
    }
    let path = PathBuf::from(value);
    if path.is_absolute() { Some(path) } else { None }
}

#[cfg(not(any(target_os = "windows", unix)))]
fn extra_forbidden_roots(_env: &impl Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    Vec::new()
}

#[cfg(any(target_os = "windows", unix))]
fn extra_forbidden_roots(env: &impl Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    #[cfg(target_os = "windows")]
    {
        if let Some(local) = non_empty_abs(env, "LOCALAPPDATA") {
            roots.push(local.join("Programs").join("ArtCraft").join("StencilCraft"));
        }
        for key in ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(base) = non_empty_abs(env, key) {
                roots.push(base.join("ArtCraft").join("StencilCraft"));
            }
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        roots.extend(
            [
                "/usr/bin/stencilcraft",
                "/usr/local/bin/stencilcraft",
                "/opt/stencilcraft",
            ]
            .map(PathBuf::from),
        );
        if let Some(home) = non_empty_abs(env, "HOME") {
            roots.push(home.join(".var/app/ai.storyteller.stencilcraft"));
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = non_empty_abs(env, "HOME") {
            let library = home.join("Library");
            roots.push(library.join("Preferences/StencilCraft.plist"));
            roots.push(library.join("Preferences/ai.storyteller.stencilcraft.plist"));
            roots.push(
                library.join("Saved Application State/ai.storyteller.stencilcraft.savedState"),
            );
            roots.push(home.join("Applications/StencilCraft.app"));
        }
        roots.push(PathBuf::from("/Applications/StencilCraft.app"));
    }
    roots
}

#[cfg(test)]
mod tests {
    use super::{APP_ID, PROFILE_FOLDERS, non_empty_abs, spec, spec_with_env};
    use craft_nightly::{BuildFlavor, ProfileError, validate_and_prepare_root};
    use std::collections::BTreeMap;
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    struct Fixture {
        root: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let root = loop {
                let candidate = std::env::temp_dir().join(format!(
                    "stencilcraft-profile-policy-{}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
                ));
                match std::fs::create_dir(&candidate) {
                    Ok(()) => break std::fs::canonicalize(candidate).unwrap(),
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(error) => panic!("cannot create owned fixture: {error}"),
                }
            };
            Self { root }
        }

        fn path(&self) -> &Path {
            &self.root
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn failed_profile_preparation_does_not_start_with_stable() {
        let tmp = Fixture::new();
        let root = tmp.path().join("not-a-directory");
        std::fs::write(&root, b"an ordinary file").unwrap();
        let argv = craft_nightly::launch_arguments(&root, &[]);
        let result = crate::launch_profile::prepare_launch(BuildFlavor::NightlyV1, argv);
        assert!(matches!(result, Err(ProfileError::NotADirectory(_))));
        assert_eq!(std::fs::read(&root).unwrap(), b"an ordinary file");
    }

    #[test]
    fn stencilcraft_profile_spec_preserves_fencing_configuration() {
        let spec = spec();
        assert_eq!(spec.app_id, APP_ID);
        assert_eq!(spec.display_name, "StencilCraft");
        assert_eq!(spec.stable_dir_names, &["stencilcraft", "StencilCraft"]);
        assert_eq!(spec.stable_package_id, "ai.storyteller.stencilcraft");
        assert_eq!(
            spec.nightly_package_id,
            "ai.storyteller.stencilcraft.nightly"
        );
        assert_eq!(spec.profile_root_env, None);
        assert_eq!(spec.forbidden_env_vars, &["STENCILCRAFT_CONFIG_DIR"]);
        assert_eq!(spec.portable_markers, &["portable.txt"]);
        assert_eq!(spec.folder_only_entries, PROFILE_FOLDERS);
    }

    #[test]
    fn extra_forbidden_roots_include_platform_boundaries() {
        let fixture = Fixture::new();
        let home = fixture.path().join("home");
        let mut env = BTreeMap::<String, OsString>::new();
        env.insert("HOME".into(), home.clone().into_os_string());
        #[cfg(target_os = "windows")]
        {
            env.insert(
                "LOCALAPPDATA".into(),
                fixture.path().join("local").into_os_string(),
            );
            env.insert(
                "ProgramFiles".into(),
                fixture.path().join("ProgramFiles").into_os_string(),
            );
        }
        let spec = spec_with_env(&|key| env.get(key).cloned());
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            assert!(
                spec.extra_forbidden_roots
                    .contains(&PathBuf::from("/usr/bin/stencilcraft"))
            );
            assert!(
                spec.extra_forbidden_roots
                    .contains(&PathBuf::from("/usr/local/bin/stencilcraft"))
            );
            assert!(
                spec.extra_forbidden_roots
                    .contains(&PathBuf::from("/opt/stencilcraft"))
            );
            assert!(
                spec.extra_forbidden_roots
                    .contains(&home.join(".var/app/ai.storyteller.stencilcraft"))
            );
        }
        #[cfg(target_os = "macos")]
        {
            assert!(
                spec.extra_forbidden_roots
                    .contains(&home.join("Library/Preferences/StencilCraft.plist"))
            );
            assert!(
                spec.extra_forbidden_roots
                    .contains(&home.join("Library/Preferences/ai.storyteller.stencilcraft.plist"))
            );
            assert!(
                spec.extra_forbidden_roots.contains(&home.join(
                    "Library/Saved Application State/ai.storyteller.stencilcraft.savedState"
                ))
            );
            assert!(
                spec.extra_forbidden_roots
                    .contains(&home.join("Applications/StencilCraft.app"))
            );
            assert!(
                spec.extra_forbidden_roots
                    .contains(&PathBuf::from("/Applications/StencilCraft.app"))
            );
        }
        #[cfg(target_os = "windows")]
        {
            assert!(
                spec.extra_forbidden_roots.contains(
                    &fixture
                        .path()
                        .join("local")
                        .join("Programs")
                        .join("ArtCraft")
                        .join("StencilCraft")
                )
            );
            assert!(
                spec.extra_forbidden_roots.contains(
                    &fixture
                        .path()
                        .join("ProgramFiles")
                        .join("ArtCraft")
                        .join("StencilCraft")
                )
            );
        }
    }

    #[test]
    fn nightly_profile_creates_reopens_and_enforces_folder_only_entries() {
        let fixture = Fixture::new();
        let spec = spec();
        let private = fixture.path().join("nightly-reopen");

        assert_eq!(validate_and_prepare_root(&private, &spec).unwrap(), private);
        for name in [
            "ui.json",
            "prefs.json",
            "nightly-session.lock",
            "nightly-session.json",
        ] {
            std::fs::write(private.join(name), b"saved profile data").unwrap();
        }
        for name in PROFILE_FOLDERS {
            std::fs::create_dir(private.join(name)).unwrap();
        }
        assert_eq!(validate_and_prepare_root(&private, &spec).unwrap(), private);
        assert_eq!(
            std::fs::read(private.join("ui.json")).unwrap(),
            b"saved profile data"
        );

        for name in PROFILE_FOLDERS {
            let path = private.join(name);
            std::fs::remove_dir(&path).unwrap();
            std::fs::write(&path, b"not a directory").unwrap();
            assert!(
                matches!(
                    validate_and_prepare_root(&private, &spec),
                    Err(ProfileError::ExpectedDirectoryEntry(_))
                ),
                "{name} must stay a directory"
            );
            std::fs::remove_file(&path).unwrap();
            std::fs::create_dir(&path).unwrap();
        }
    }

    #[test]
    fn non_empty_abs_accepts_only_non_empty_absolute_paths() {
        let mut env = BTreeMap::<String, OsString>::new();
        let abs = if cfg!(windows) {
            r"C:\Program Files"
        } else {
            "/opt/stencilcraft"
        };
        env.insert("EMPTY".into(), OsString::new());
        env.insert("REL".into(), OsString::from("relative/path"));
        env.insert("ABS".into(), OsString::from(abs));
        let lookup = |key: &str| env.get(key).cloned();

        assert_eq!(non_empty_abs(&lookup, "MISSING"), None);
        assert_eq!(non_empty_abs(&lookup, "EMPTY"), None);
        assert_eq!(non_empty_abs(&lookup, "REL"), None);
        assert_eq!(non_empty_abs(&lookup, "ABS"), Some(PathBuf::from(abs)));
    }

    #[test]
    fn relative_and_parent_traversal_roots_are_refused() {
        let spec = spec();
        assert!(matches!(
            validate_and_prepare_root(Path::new("relative/nightly"), &spec),
            Err(ProfileError::RelativeProfileRoot(_))
        ));
        let traversal = if cfg!(windows) {
            Path::new(r"C:\nightly\..\escape")
        } else {
            Path::new("/nightly/../escape")
        };
        assert!(matches!(
            validate_and_prepare_root(traversal, &spec),
            Err(ProfileError::ParentTraversalInProfileRoot(_))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn symlink_and_hardlink_entries_inside_profile_are_refused() {
        use std::os::unix::fs::symlink;

        let fixture = Fixture::new();
        let spec = spec();
        let outside = fixture.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        let outside_file = outside.join("stable.json");
        std::fs::write(&outside_file, b"stable bytes").unwrap();

        let with_symlink = fixture.path().join("nightly-symlink");
        std::fs::create_dir(&with_symlink).unwrap();
        symlink(&outside_file, with_symlink.join("ui.json")).unwrap();
        assert!(matches!(
            validate_and_prepare_root(&with_symlink, &spec),
            Err(ProfileError::SymlinkEntry(_))
        ));

        let with_hardlink = fixture.path().join("nightly-hardlink");
        std::fs::create_dir(&with_hardlink).unwrap();
        std::fs::hard_link(&outside_file, with_hardlink.join("ui.json")).unwrap();
        assert!(matches!(
            validate_and_prepare_root(&with_hardlink, &spec),
            Err(ProfileError::HardlinkedEntry { nlink: 2, .. })
        ));
        assert_eq!(std::fs::read(&outside_file).unwrap(), b"stable bytes");
    }
}
