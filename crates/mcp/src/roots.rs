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
    if canonical.to_str().is_none() {
        return Err(format!(
            "the automation {what} root `{}` is not valid UTF-8",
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
        let canonical = self.canonicalize_checked(&self.read, &full, requested, "read")?;
        to_utf8(&canonical, requested)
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
        let parent = self.canonicalize_checked(&self.write, parent, requested, "write")?;
        let target = parent.join(leaf);
        if let Ok(meta) = std::fs::symlink_metadata(&target)
            && meta.file_type().is_symlink()
        {
            return Err(bad(format!(
                "`{requested}` is a link; agents can't write through links"
            )));
        }
        to_utf8(&target, requested)
    }

    fn canonicalize_checked(
        &self,
        root: &Path,
        path: &Path,
        requested: &str,
        what: &str,
    ) -> Result<PathBuf, ProtocolError> {
        // Never probe successively shorter prefixes or expose the OS error.
        // A dangling link must give the same reply as an existing outside target.
        let canonical = std::fs::canonicalize(path).map_err(|_| denied(root, requested, what))?;
        self.inside(root, &canonical, requested, what)?;
        Ok(canonical)
    }

    /// A document may retain an unavailable font. Only accept a missing suffix
    /// after verifying its existing prefix, without following dangling links.
    pub(crate) fn stored_font(&self, requested: &str) -> Result<String, ProtocolError> {
        let full = self.join(&self.read, requested, "read")?;
        let refuse = || denied(&self.read, requested, "read");
        match std::fs::canonicalize(&full) {
            Ok(path) => {
                self.inside(&self.read, &path, requested, "read")?;
                return to_utf8(&path, requested);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(refuse()),
        }
        // Without parent traversal, missing prefixes form a contiguous suffix.
        // Binary search keeps the number of filesystem probes logarithmic even
        // for long missing paths. A dangling link itself still has metadata.
        if full
            .components()
            .any(|part| matches!(part, Component::ParentDir))
        {
            return Err(refuse());
        }
        let ancestors: Vec<_> = full.ancestors().collect();
        let (mut low, mut high) = (0, ancestors.len());
        while low < high {
            let mid = low + (high - low) / 2;
            match std::fs::symlink_metadata(ancestors.get(mid).ok_or_else(refuse)?) {
                Ok(_) => high = mid,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => low = mid + 1,
                Err(_) => return Err(refuse()),
            }
        }
        let ancestor = ancestors.get(low).ok_or_else(refuse)?;
        let parent = self.canonicalize_checked(&self.read, ancestor, requested, "read")?;
        let suffix = full.strip_prefix(ancestor).map_err(|_| refuse())?;
        if !parent.is_dir()
            || suffix
                .components()
                .any(|c| !matches!(c, Component::Normal(_)))
        {
            return Err(refuse());
        }
        to_utf8(&parent.join(suffix), requested)
    }

    fn join(&self, root: &Path, requested: &str, what: &str) -> Result<PathBuf, ProtocolError> {
        if requested.len() > 32768 || requested.is_empty() || requested.contains('\0') {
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
            Err(denied(root, requested, what))
        }
    }
}

fn denied(root: &Path, requested: &str, what: &str) -> ProtocolError {
    bad(format!(
        "`{requested}` is outside the {what} root `{}` or unavailable",
        root.display()
    ))
}

fn to_utf8(path: &Path, requested: &str) -> Result<String, ProtocolError> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| bad(format!("`{requested}` resolves to a non-UTF-8 path")))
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
    fn stored_fonts_allow_only_missing_normal_suffixes() {
        let (read, write, _) = dirs("missing-font");
        let roots = Roots::new(&read, &write).unwrap();
        assert_eq!(
            Path::new(&roots.stored_font("fonts/missing.ttf").unwrap()),
            roots.read_root().join("fonts/missing.ttf")
        );
        assert!(roots.stored_font("fonts/../../outside.ttf").is_err());
        assert!(roots.read_path("fonts/missing.ttf").is_err());
        let deep = format!("{}missing.ttf", "a/".repeat(160));
        assert_eq!(
            Path::new(&roots.stored_font(&deep).unwrap()),
            roots.read_root().join(deep)
        );
        assert!(roots.stored_font(&"a/".repeat(32768)).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn missing_font_accepts_an_absolute_root_alias() {
        let (read, write, outside) = dirs("font-alias");
        let alias = outside.join("alias");
        std::os::unix::fs::symlink(&read, &alias).unwrap();
        let roots = Roots::new(&alias, &write).unwrap();
        let requested = alias.join("fonts/missing.ttf");
        assert_eq!(
            Path::new(&roots.stored_font(requested.to_str().unwrap()).unwrap()),
            roots.read_root().join("fonts/missing.ttf")
        );
    }

    #[cfg(unix)]
    #[test]
    fn dangling_intermediate_links_are_refused_consistently() {
        let (read, write, outside) = dirs("dangling");
        let roots = Roots::new(&read, &write).unwrap();
        let target = outside.join("fonts");
        std::os::unix::fs::symlink(&target, read.join("link")).unwrap();
        let path = "link/a.ttf";
        let before = roots.read_path(path).unwrap_err().to_string();
        assert!(roots.stored_font(path).is_err());
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("a.ttf"), "x").unwrap();
        assert_eq!(before, roots.read_path(path).unwrap_err().to_string());
        assert!(roots.stored_font(path).is_err());
    }

    #[test]
    fn roots_must_be_folders() {
        let (read, write, _) = dirs("bad-roots");
        std::fs::write(read.join("f"), "x").unwrap();
        assert!(Roots::new(&read.join("f"), &write).is_err());
        assert!(Roots::new(&read.join("missing"), &write).is_err());
        assert!(Roots::new(Path::new(""), &write).is_err());
    }

    #[test]
    fn missing_paths_outside_roots_report_outside_not_missing() {
        let (read, write, outside) = dirs("missing-outside");
        let roots = Roots::new(&read, &write).unwrap();
        let read_err = roots
            .read_path("../outside/does-not-exist.svg")
            .unwrap_err()
            .to_string();
        assert!(read_err.contains("outside the read root"), "{read_err}");
        let abs_read_err = roots
            .read_path(outside.join("no-dir/no-file.svg").to_str().unwrap())
            .unwrap_err()
            .to_string();
        assert!(
            abs_read_err.contains("outside the read root"),
            "{abs_read_err}"
        );
        let write_err = roots
            .write_path("../outside/no-dir/out.svg")
            .unwrap_err()
            .to_string();
        assert!(write_err.contains("outside the write root"), "{write_err}");
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_canonical_paths_are_rejected_without_lossy_substitution() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt as _;
        let (read, write, _) = dirs("non-utf8");
        let raw = OsStr::from_bytes(b"bad-\xff.svg");
        let target = read.join(raw);
        if std::fs::write(&target, "x").is_ok() {
            std::os::unix::fs::symlink(&target, read.join("alias.svg")).unwrap();
            let roots = Roots::new(&read, &write).unwrap();
            let err = roots.read_path("alias.svg").unwrap_err().to_string();
            assert!(err.contains("non-UTF-8"), "{err}");
        }
    }
}
