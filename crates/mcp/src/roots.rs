//! Folder confinement for agent sessions (AGENTS.md rule 18).
//!
//! `stencilcraft-cli mcp` is started with `--automation-read-root` and
//! `--automation-write-root`. Every path a request names is resolved against
//! those folders: relative paths start in the root, absolute paths must already
//! lie inside it, and the result is canonicalised (links followed) before the
//! containment check, so `..` and a symlink that leaves the root both fail.
//! The path handed back is the canonical one, which is what gets opened.

use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};

use crate::ProtocolError;

/// The folders an agent session may read from and write to.
#[derive(Debug, Clone)]
pub struct Roots {
    read: PathBuf,
    write: PathBuf,
}

fn bad(message: String) -> ProtocolError {
    ProtocolError::Bad(message)
}

fn open_root(path: &Path, what: &str) -> Result<PathBuf, String> {
    if path.as_os_str().is_empty() {
        return Err(format!("the automation {what} root is empty"));
    }
    let canonical = std::fs::canonicalize(path).map_err(|e| {
        format!(
            "cannot open the automation {what} root `{}`: {e}",
            path.display()
        )
    })?;
    if !canonical.is_dir() {
        return Err(format!(
            "the automation {what} root `{}` is not a folder",
            path.display()
        ));
    }
    Ok(canonical)
}

impl Roots {
    /// Both roots must exist and be folders.
    pub fn new(read: &Path, write: &Path) -> Result<Self, String> {
        Ok(Self {
            read: open_root(read, "read")?,
            write: open_root(write, "write")?,
        })
    }

    /// The canonical read root.
    pub fn read_root(&self) -> &Path {
        &self.read
    }

    /// The canonical write root.
    pub fn write_root(&self) -> &Path {
        &self.write
    }

    /// An existing file or folder below the read root; returns the canonical path.
    pub fn read_path(&self, requested: &str) -> Result<String, ProtocolError> {
        let full = self.join(&self.read, requested, "read")?;
        let canonical =
            std::fs::canonicalize(&full).map_err(|e| bad(format!("{requested}: {e}")))?;
        self.inside(&self.read, &canonical, requested, "read")?;
        Ok(to_string(&canonical))
    }

    /// A file to create or replace below the write root; returns the path to write.
    /// The folder must exist, and an existing link at the file's own name is refused.
    pub fn write_path(&self, requested: &str) -> Result<String, ProtocolError> {
        let full = self.join(&self.write, requested, "write")?;
        let leaf = full
            .file_name()
            .map(OsStr::to_os_string)
            .filter(|n| n != ".." && n != ".")
            .ok_or_else(|| bad(format!("`{requested}` does not name a file")))?;
        let parent = full.parent().unwrap_or(&self.write);
        let parent = std::fs::canonicalize(parent).map_err(|e| bad(format!("{requested}: {e}")))?;
        self.inside(&self.write, &parent, requested, "write")?;
        let target = parent.join(leaf);
        if let Ok(meta) = std::fs::symlink_metadata(&target)
            && meta.file_type().is_symlink()
        {
            return Err(bad(format!(
                "`{requested}` is a link; agents can't write through links"
            )));
        }
        Ok(to_string(&target))
    }

    fn join(&self, root: &Path, requested: &str, what: &str) -> Result<PathBuf, ProtocolError> {
        if requested.is_empty() || requested.contains('\0') {
            return Err(bad(format!("`{requested}` is not a usable {what} path")));
        }
        let path = Path::new(requested);
        if path.is_absolute() {
            return Ok(path.to_path_buf());
        }
        // A drive prefix or a rooted path without a drive is not relative to the root either.
        if path
            .components()
            .any(|c| matches!(c, Component::Prefix(_) | Component::RootDir))
        {
            return Err(bad(format!("`{requested}` is outside the {what} root")));
        }
        Ok(root.join(path))
    }

    fn inside(
        &self,
        root: &Path,
        canonical: &Path,
        requested: &str,
        what: &str,
    ) -> Result<(), ProtocolError> {
        if canonical.starts_with(root) {
            Ok(())
        } else {
            Err(bad(format!(
                "`{requested}` is outside the {what} root `{}`",
                root.display()
            )))
        }
    }
}

fn to_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dirs(name: &str) -> (PathBuf, PathBuf, PathBuf) {
        let base =
            std::env::temp_dir().join(format!("stencilcraft-roots-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let read = base.join("read");
        let write = base.join("write");
        let outside = base.join("outside");
        for d in [&read, &write, &outside] {
            std::fs::create_dir_all(d).unwrap();
        }
        (read, write, outside)
    }

    #[test]
    fn relative_and_absolute_inside_are_allowed() {
        let (read, write, _) = dirs("inside");
        std::fs::write(read.join("a.svg"), "x").unwrap();
        let roots = Roots::new(&read, &write).unwrap();
        assert!(roots.read_path("a.svg").unwrap().ends_with("a.svg"));
        assert!(
            roots
                .read_path(read.join("a.svg").to_str().unwrap())
                .is_ok()
        );
        assert!(roots.write_path("out.svg").unwrap().ends_with("out.svg"));
    }

    #[test]
    fn dotdot_and_absolute_escapes_are_refused() {
        let (read, write, outside) = dirs("escape");
        std::fs::write(outside.join("secret.svg"), "x").unwrap();
        let roots = Roots::new(&read, &write).unwrap();
        assert!(roots.read_path("../outside/secret.svg").is_err());
        assert!(
            roots
                .read_path(outside.join("secret.svg").to_str().unwrap())
                .is_err()
        );
        assert!(roots.write_path("../outside/new.svg").is_err());
        assert!(
            roots
                .write_path(outside.join("new.svg").to_str().unwrap())
                .is_err()
        );
        assert!(roots.write_path("..").is_err());
        assert!(roots.write_path("").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_out_of_the_roots_are_refused() {
        let (read, write, outside) = dirs("symlink");
        std::fs::write(outside.join("secret.svg"), "x").unwrap();
        std::os::unix::fs::symlink(outside.join("secret.svg"), read.join("link.svg")).unwrap();
        std::os::unix::fs::symlink(&outside, read.join("dir")).unwrap();
        std::os::unix::fs::symlink(&outside, write.join("dir")).unwrap();
        std::os::unix::fs::symlink(outside.join("secret.svg"), write.join("leaf.svg")).unwrap();
        let roots = Roots::new(&read, &write).unwrap();
        assert!(roots.read_path("link.svg").is_err());
        assert!(roots.read_path("dir/secret.svg").is_err());
        assert!(roots.write_path("dir/new.svg").is_err());
        assert!(roots.write_path("leaf.svg").is_err());
    }

    #[test]
    fn roots_must_be_folders() {
        let (read, write, _) = dirs("bad-roots");
        std::fs::write(read.join("f"), "x").unwrap();
        assert!(Roots::new(&read.join("f"), &write).is_err());
        assert!(Roots::new(&read.join("missing"), &write).is_err());
        assert!(Roots::new(Path::new(""), &write).is_err());
    }
}
