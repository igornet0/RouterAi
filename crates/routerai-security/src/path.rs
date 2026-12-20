//! Canonical, symlink-aware path containment.
//!
//! A lexical `starts_with` prefix check is not sufficient: `root/../etc`, a
//! symlink inside the root that points outside, or a Windows path that differs
//! only by case can all pass a naive check. [`PathGuard`] canonicalizes the
//! root once and resolves every candidate against the filesystem (including
//! non-existent write targets by walking up to the nearest existing ancestor),
//! so the containment decision is made on the real path.

use std::fmt;
use std::path::{Component, Path, PathBuf};

/// Why a path was rejected by [`PathGuard`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PathGuardError {
    /// The configured root itself is unusable (missing, not a directory, or a
    /// filesystem root / system directory).
    #[error("invalid project root: {0}")]
    InvalidRoot(String),
    /// The candidate path escapes the root.
    #[error("path escapes project root: {0}")]
    OutsideRoot(String),
    /// The candidate path is empty or contains invalid components.
    #[error("invalid path: {0}")]
    InvalidPath(String),
    /// Filesystem error while resolving the path.
    #[error("cannot resolve path: {0}")]
    Io(String),
}

/// Canonical project-root guard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathGuard {
    root: PathBuf,
}

impl PathGuard {
    /// Create a guard for `root`.
    ///
    /// The root is canonicalized and rejected when it is missing, not a
    /// directory, a filesystem root (`/`, `C:\`), or a well-known system
    /// directory. Symlinks in the root are resolved first.
    pub fn new(root: impl AsRef<Path>) -> Result<Self, PathGuardError> {
        let root = root.as_ref();
        if root.as_os_str().is_empty() {
            return Err(PathGuardError::InvalidRoot("empty path".into()));
        }
        let canonical = std::fs::canonicalize(root)
            .map_err(|e| PathGuardError::InvalidRoot(format!("{}: {e}", root.display())))?;
        let meta = std::fs::metadata(&canonical)
            .map_err(|e| PathGuardError::InvalidRoot(format!("{}: {e}", canonical.display())))?;
        if !meta.is_dir() {
            return Err(PathGuardError::InvalidRoot(format!(
                "{} is not a directory",
                canonical.display()
            )));
        }
        if is_forbidden_root(&canonical) {
            return Err(PathGuardError::InvalidRoot(format!(
                "{} is a filesystem root or system directory",
                canonical.display()
            )));
        }
        Ok(Self { root: canonical })
    }

    /// Canonical root directory.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Whether `other` is equal to, inside, or an ancestor of this root.
    ///
    /// Used to reject nested project roots in either direction.
    pub fn overlaps(&self, other: &PathGuard) -> bool {
        self.root.starts_with(&other.root) || other.root.starts_with(&self.root)
    }

    /// Whether `path` (canonical) is this root or inside it.
    pub fn contains(&self, canonical: &Path) -> bool {
        canonical.starts_with(&self.root)
    }

    /// Resolve `candidate` (absolute, or relative to the root) to a real path
    /// and verify that it stays inside the root.
    ///
    /// Resolution is component-by-component from the filesystem root: every
    /// existing component is canonicalized (following symlinks, including
    /// dangling ones via `read_link`), and `..` is applied to the already
    /// resolved path. This makes checks such as `link/../outside` and
    /// non-existent files under a symlinked parent directory resolve to their
    /// real location, so containment is decided on the canonical path.
    pub fn resolve(&self, candidate: impl AsRef<Path>) -> Result<PathBuf, PathGuardError> {
        let candidate = candidate.as_ref();
        if candidate.as_os_str().is_empty() {
            return Err(PathGuardError::InvalidPath("empty path".into()));
        }
        if candidate
            .components()
            .any(|c| matches!(c, Component::Prefix(_)))
        {
            return Err(PathGuardError::InvalidPath(format!(
                "{}: drive-relative or prefixed path",
                candidate.display()
            )));
        }
        let joined = if candidate.is_absolute() {
            candidate.to_path_buf()
        } else {
            self.root.join(candidate)
        };
        let resolved = resolve_canonical(&joined, 0)
            .map_err(|e| PathGuardError::Io(format!("{}: {e}", candidate.display())))?;
        if !self.contains(&resolved) {
            return Err(PathGuardError::OutsideRoot(resolved.display().to_string()));
        }
        Ok(resolved)
    }

    /// Verify that `candidate` exists and is inside the root.
    pub fn resolve_existing(&self, candidate: impl AsRef<Path>) -> Result<PathBuf, PathGuardError> {
        let resolved = self.resolve(candidate)?;
        if !resolved.exists() {
            return Err(PathGuardError::InvalidPath(format!(
                "{} does not exist",
                resolved.display()
            )));
        }
        Ok(resolved)
    }
}

/// Maximum number of symlink hops followed while resolving one path.
const MAX_SYMLINK_DEPTH: usize = 40;

/// Resolve `path` component-by-component into a canonical absolute path.
///
/// Existing components are canonicalized (resolving symlinks); non-existent
/// trailing components are appended lexically. `..` is applied to the already
/// resolved path, so `symlink_to_outside/../x` escapes like the OS would.
/// Symlinks to non-existent targets are followed via `read_link` so a dangling
/// link cannot hide an escape.
fn resolve_canonical(path: &Path, depth: usize) -> std::io::Result<PathBuf> {
    if depth > MAX_SYMLINK_DEPTH {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "too many levels of symbolic links",
        ));
    }
    let mut resolved = PathBuf::new();
    let mut queue: std::collections::VecDeque<std::ffi::OsString> = path
        .components()
        .map(|c| c.as_os_str().to_os_string())
        .collect();
    let mut missing = false;
    while let Some(part) = queue.pop_front() {
        let component = Path::new(&part);
        match component.components().next() {
            Some(Component::CurDir) => continue,
            Some(Component::ParentDir) => {
                resolved.pop();
                continue;
            }
            Some(Component::RootDir) => {
                resolved.push(Component::RootDir);
                continue;
            }
            _ => {}
        }
        let next = resolved.join(&part);
        if missing {
            resolved = next;
            continue;
        }
        match std::fs::symlink_metadata(&next) {
            Ok(meta) if meta.file_type().is_symlink() => {
                let target = std::fs::read_link(&next)?;
                let mut target_parts: Vec<std::ffi::OsString> = if target.is_absolute() {
                    resolved = PathBuf::new();
                    target
                        .components()
                        .map(|c| c.as_os_str().to_os_string())
                        .collect()
                } else {
                    target
                        .components()
                        .map(|c| c.as_os_str().to_os_string())
                        .collect()
                };
                target_parts.extend(queue);
                queue = target_parts.into();
                if depth + 1 > MAX_SYMLINK_DEPTH {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "too many levels of symbolic links",
                    ));
                }
            }
            Ok(_) => {
                resolved = next;
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                resolved = next;
                missing = true;
            }
            Err(err) => return Err(err),
        }
    }
    Ok(resolved)
}

/// Filesystem roots and well-known system directories that must never be
/// registered as a project root.
fn is_forbidden_root(canonical: &Path) -> bool {
    // Filesystem root (`/` on Unix, `C:\` on Windows).
    if canonical.parent().is_none() {
        return true;
    }
    #[cfg(unix)]
    {
        const SYSTEM_DIRS: &[&str] = &[
            "/bin",
            "/boot",
            "/dev",
            "/etc",
            "/lib",
            "/lib64",
            "/proc",
            "/root",
            "/run",
            "/sbin",
            "/sys",
            "/usr",
            "/var",
            "/private",
            "/System",
            "/Library",
            "/Applications",
            "/Users",
            "/Volumes",
            "/opt",
            "/home",
            "/srv",
        ];
        for dir in SYSTEM_DIRS {
            let Ok(sys) = std::fs::canonicalize(dir) else {
                continue;
            };
            // Reject the system directory itself (or an ancestor such as `/`),
            // not a user subfolder like `/Users/alice/project`.
            if canonical == sys || sys.starts_with(canonical) {
                return true;
            }
        }
        false
    }
    #[cfg(windows)]
    {
        let text = canonical
            .to_string_lossy()
            .replace('/', "\\")
            .to_ascii_lowercase();
        let trimmed = text.trim_end_matches('\\');
        const SYSTEM_DIRS: &[&str] = &[
            "c:\\windows",
            "c:\\program files",
            "c:\\program files (x86)",
            "c:\\programdata",
            "c:\\users",
        ];
        if SYSTEM_DIRS.iter().any(|d| trimmed == *d) {
            return true;
        }
        // Drive root like `c:` after trimming the separator.
        if trimmed.len() == 2 && trimmed.ends_with(':') {
            return true;
        }
        false
    }
    #[cfg(not(any(unix, windows)))]
    {
        false
    }
}

impl fmt::Display for PathGuard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.root.display())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("routerai-guard-{tag}-{}", uuid_like()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::canonicalize(dir).unwrap()
    }

    fn uuid_like() -> String {
        use std::time::{SystemTime, UNIX_EPOCH};
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        format!("{}-{}", std::process::id(), nanos)
    }

    #[test]
    fn rejects_missing_and_file_roots() {
        let dir = temp_dir("root");
        assert!(matches!(
            PathGuard::new(dir.join("missing")),
            Err(PathGuardError::InvalidRoot(_))
        ));
        let file = dir.join("file.txt");
        std::fs::write(&file, "x").unwrap();
        assert!(matches!(
            PathGuard::new(&file),
            Err(PathGuardError::InvalidRoot(_))
        ));
        assert!(PathGuard::new(&dir).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_filesystem_root_and_system_dirs() {
        #[cfg(unix)]
        {
            assert!(PathGuard::new("/").is_err());
            assert!(PathGuard::new("/etc").is_err());
            assert!(PathGuard::new("/usr").is_err());
        }
    }

    #[test]
    fn rejects_traversal() {
        let dir = temp_dir("trav");
        let project = dir.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let guard = PathGuard::new(&project).unwrap();
        assert!(guard.resolve("src/main.rs").is_ok());
        assert!(matches!(
            guard.resolve("../outside.txt"),
            Err(PathGuardError::OutsideRoot(_))
        ));
        assert!(matches!(
            guard.resolve("/etc/passwd"),
            Err(PathGuardError::OutsideRoot(_))
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_symlink_escape() {
        let dir = temp_dir("symlink");
        let project = dir.join("project");
        let outside = dir.join("outside");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret.txt"), "secret").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, project.join("link")).unwrap();
            std::os::unix::fs::symlink(outside.join("secret.txt"), project.join("secret-link"))
                .unwrap();
            let guard = PathGuard::new(&project).unwrap();
            assert!(matches!(
                guard.resolve("link/secret.txt"),
                Err(PathGuardError::OutsideRoot(_))
            ));
            assert!(matches!(
                guard.resolve("link/new-file.txt"),
                Err(PathGuardError::OutsideRoot(_))
            ));
            assert!(matches!(
                guard.resolve_existing("secret-link"),
                Err(PathGuardError::OutsideRoot(_))
            ));
            // A symlink that stays inside is fine.
            std::fs::create_dir_all(project.join("src")).unwrap();
            std::fs::write(project.join("src/lib.rs"), "//").unwrap();
            std::os::unix::fs::symlink(project.join("src"), project.join("src-link")).unwrap();
            assert!(guard.resolve("src-link/lib.rs").is_ok());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_dotdot_after_symlink_and_dangling_escape() {
        let dir = temp_dir("dotdot");
        let project = dir.join("project");
        let outside = dir.join("outside");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret.txt"), "secret").unwrap();
        std::os::unix::fs::symlink(&outside, project.join("link")).unwrap();
        // Dangling symlink whose parent is outside.
        std::os::unix::fs::symlink(outside.join("not-yet.txt"), project.join("dangling")).unwrap();
        let guard = PathGuard::new(&project).unwrap();
        // `link/..` resolves to the parent of `outside` (i.e. `dir`), outside the project.
        assert!(matches!(
            guard.resolve("link/../x.txt"),
            Err(PathGuardError::OutsideRoot(_))
        ));
        assert!(guard.resolve("link/../outside/secret.txt").is_err());
        assert!(matches!(
            guard.resolve("dangling"),
            Err(PathGuardError::OutsideRoot(_))
        ));
        // `src/../lib.rs` stays inside.
        std::fs::create_dir_all(project.join("src")).unwrap();
        std::fs::write(project.join("lib.rs"), "").unwrap();
        assert!(guard.resolve("src/../lib.rs").is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn overlaps_detects_nested_roots() {
        let dir = temp_dir("nested");
        let outer = dir.join("outer");
        let inner = outer.join("inner");
        std::fs::create_dir_all(&inner).unwrap();
        let a = PathGuard::new(&outer).unwrap();
        let b = PathGuard::new(&inner).unwrap();
        assert!(a.overlaps(&b));
        assert!(b.overlaps(&a));
        let sibling = dir.join("sibling");
        std::fs::create_dir_all(&sibling).unwrap();
        let c = PathGuard::new(&sibling).unwrap();
        assert!(!a.overlaps(&c));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
