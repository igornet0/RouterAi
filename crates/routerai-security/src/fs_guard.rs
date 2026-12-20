//! Filesystem guard for agent tool execution.
//!
//! [`FsGuard`] wraps [`PathGuard`] with two additional protection layers:
//! - **Secret / data protection**: credential files (`.env`, private keys,
//!   credential stores, database files) and the RouterAI data directory are
//!   never readable or writable through tools.
//! - **Git protection**: the `.git` directory is never readable through tools
//!   and never writable unless git writes are explicitly allowed.

use std::path::{Component, Path, PathBuf};

use crate::path::{PathGuard, PathGuardError};

/// Why a path was rejected by [`FsGuard`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FsGuardError {
    /// The path failed canonical containment checks.
    #[error(transparent)]
    Path(#[from] PathGuardError),
    /// The path names a secret / credential file.
    #[error("access to secret path is denied: {0}")]
    SecretPath(String),
    /// The path is inside the RouterAI data directory.
    #[error("access to RouterAI data directory is denied: {0}")]
    DataDir(String),
    /// The path targets `.git` metadata.
    #[error("access to git metadata is denied: {0}")]
    GitProtected(String),
}

/// Canonical filesystem guard with secret and `.git` protection.
#[derive(Debug, Clone)]
pub struct FsGuard {
    paths: PathGuard,
    data_dir: Option<PathBuf>,
    allow_git_writes: bool,
}

impl FsGuard {
    /// Create a guard rooted at `root`.
    ///
    /// The RouterAI data directory is taken from the `ROUTERAI_DATA_DIR`
    /// environment variable when set.
    pub fn new(root: impl AsRef<Path>) -> Result<Self, FsGuardError> {
        let paths = PathGuard::new(root)?;
        let data_dir = std::env::var_os("ROUTERAI_DATA_DIR")
            .filter(|v| !v.is_empty())
            .and_then(|v| std::fs::canonicalize(PathBuf::from(v)).ok());
        Ok(Self {
            paths,
            data_dir,
            allow_git_writes: false,
        })
    }

    /// Protect an additional data directory (e.g. the configured RouterAI
    /// `data_dir`) in addition to the environment default.
    pub fn with_data_dir(mut self, data_dir: impl AsRef<Path>) -> Self {
        let candidate = data_dir.as_ref();
        if !candidate.as_os_str().is_empty() {
            if let Ok(canonical) = std::fs::canonicalize(candidate) {
                self.data_dir = Some(canonical);
            }
        }
        self
    }

    /// Allow writes inside `.git` (e.g. for dedicated git tools). Reads of
    /// `.git` remain denied.
    pub fn allow_git_writes(mut self, allow: bool) -> Self {
        self.allow_git_writes = allow;
        self
    }

    /// Underlying canonical root.
    pub fn root(&self) -> &Path {
        self.paths.root()
    }

    /// Underlying path guard.
    pub fn paths(&self) -> &PathGuard {
        &self.paths
    }

    /// Protected data directory, when configured.
    pub fn data_dir(&self) -> Option<&Path> {
        self.data_dir.as_deref()
    }

    /// True when `.git` writes are permitted.
    pub fn allows_git_writes(&self) -> bool {
        self.allow_git_writes
    }

    /// Resolve a path for reading.
    pub fn resolve_read(&self, candidate: impl AsRef<Path>) -> Result<PathBuf, FsGuardError> {
        self.resolve(candidate.as_ref(), false)
    }

    /// Resolve a path for writing / modifying / deleting.
    pub fn resolve_write(&self, candidate: impl AsRef<Path>) -> Result<PathBuf, FsGuardError> {
        self.resolve(candidate.as_ref(), true)
    }

    /// Resolve a path that must already exist for reading.
    pub fn resolve_existing_read(
        &self,
        candidate: impl AsRef<Path>,
    ) -> Result<PathBuf, FsGuardError> {
        let resolved = self.resolve_read(candidate)?;
        if !resolved.exists() {
            return Err(FsGuardError::Path(PathGuardError::InvalidPath(format!(
                "{} does not exist",
                resolved.display()
            ))));
        }
        Ok(resolved)
    }

    /// Resolve a path that must already exist for writing.
    pub fn resolve_existing_write(
        &self,
        candidate: impl AsRef<Path>,
    ) -> Result<PathBuf, FsGuardError> {
        let resolved = self.resolve_write(candidate)?;
        if !resolved.exists() {
            return Err(FsGuardError::Path(PathGuardError::InvalidPath(format!(
                "{} does not exist",
                resolved.display()
            ))));
        }
        Ok(resolved)
    }

    fn resolve(&self, candidate: &Path, write: bool) -> Result<PathBuf, FsGuardError> {
        let resolved = self.paths.resolve(candidate)?;
        // Check the lexical candidate relative to the root as well as the
        // canonical result so a symlink named after a secret cannot sneak by
        // or a secret symlink cannot be dereferenced.
        let root = self.paths.root();
        let relative_candidate = if candidate.is_absolute() {
            candidate
                .strip_prefix(root)
                .ok()
                .or_else(|| resolved.strip_prefix(root).ok())
                .map(Path::to_path_buf)
        } else {
            Some(candidate.to_path_buf())
        };
        let relative_resolved = resolved.strip_prefix(root).ok().map(Path::to_path_buf);

        for rel in [relative_candidate.as_deref(), relative_resolved.as_deref()]
            .into_iter()
            .flatten()
        {
            self.check_relative(rel, write, &resolved)?;
        }

        if let Some(data_dir) = &self.data_dir {
            if resolved.starts_with(data_dir) {
                return Err(FsGuardError::DataDir(resolved.display().to_string()));
            }
            // If the candidate existed through the root symlinked into the data
            // dir, resolved.starts_with covers it.
        }
        Ok(resolved)
    }

    fn check_relative(&self, rel: &Path, write: bool, resolved: &Path) -> Result<(), FsGuardError> {
        if rel.components().any(|c| is_git_component(&c)) {
            if write && self.allow_git_writes {
                // allowed
            } else {
                return Err(FsGuardError::GitProtected(resolved.display().to_string()));
            }
        }
        if is_secret_relative(rel) {
            return Err(FsGuardError::SecretPath(resolved.display().to_string()));
        }
        Ok(())
    }
}

fn is_git_component(component: &Component<'_>) -> bool {
    match component {
        Component::Normal(part) => part
            .to_str()
            .map(|s| s.eq_ignore_ascii_case(".git"))
            .unwrap_or(false),
        _ => false,
    }
}

/// True when a workspace-relative path names a secret or credential file that
/// tools must never read or write.
///
/// The check is intentionally conservative and name-based:
/// - `.env` and `.env.*` except `.env.example`, `.env.sample`, `.env.template`
/// - private key and certificate stores (`*.pem`, `*.key`, `*.p12`, `*.pfx`,
///   `*.jks`, `*.keystore`, `*.kdbx`)
/// - SSH private keys (`id_rsa*`, `id_ed25519*`, `id_ecdsa*`, `id_dsa*` except
///   `*.pub` and `*.example`)
/// - credential stores (`credentials*`, `secrets.*`, `.netrc`, `.npmrc`,
///   `.pypirc`)
/// - RouterAI / universal-ai databases (`routerai.db*`, `universal-ai.db*`)
/// - directories `.ssh`, `.aws`, `.gnupg`
pub fn is_secret_relative(path: &Path) -> bool {
    let mut components: Vec<String> = Vec::new();
    for component in path.components() {
        if let Component::Normal(part) = component {
            let Some(text) = part.to_str() else {
                return false;
            };
            components.push(text.to_ascii_lowercase());
        }
    }
    let Some((file_name, dirs)) = components.split_last() else {
        return false;
    };
    if dirs
        .iter()
        .any(|d| matches!(d.as_str(), ".ssh" | ".aws" | ".gnupg"))
    {
        return true;
    }
    let name = file_name.as_str();

    // `.env` family, keeping checked-in templates readable.
    if name == ".env" || name.starts_with(".env.") {
        let template = name == ".env.example"
            || name == ".env.sample"
            || name == ".env.template"
            || name.ends_with(".example")
            || name.ends_with(".sample")
            || name.ends_with(".template");
        return !template;
    }

    // RouterAI databases and their WAL/SHM sidecars.
    if name.starts_with("routerai.db") || name.starts_with("universal-ai.db") {
        return true;
    }

    // Key material.
    const EXTENSIONS: &[&str] = &[".pem", ".key", ".p12", ".pfx", ".jks", ".keystore", ".kdbx"];
    if EXTENSIONS.iter().any(|ext| name.ends_with(ext)) {
        return true;
    }

    // SSH private keys: `id_rsa`, `id_rsa.pub`, `id_rsa_work`, ...
    const KEY_PREFIXES: &[&str] = &["id_rsa", "id_ed25519", "id_ecdsa", "id_dsa"];
    if KEY_PREFIXES.iter().any(|prefix| name.starts_with(prefix)) {
        let public_or_example =
            name.ends_with(".pub") || name.ends_with(".example") || name.ends_with(".sample");
        return !public_or_example;
    }

    (name.starts_with("credentials") && name != "credentials.rs")
        || name.starts_with("secrets.")
        || name == "secrets"
        || name == ".netrc"
        || name == ".npmrc"
        || name == ".pypirc"
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "routerai-fsguard-{tag}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::canonicalize(dir).unwrap()
    }

    #[test]
    fn secret_name_detection() {
        for secret in [
            ".env",
            ".env.local",
            ".env.production",
            "certs/server.pem",
            "certs/tls.key",
            "id_rsa",
            "home/id_ed25519",
            "id_rsa_work",
            ".ssh/config",
            ".aws/credentials",
            ".gnupg/secring.gpg",
            "credentials.json",
            "secrets.yaml",
            "routerai.db",
            "routerai.db-wal",
            "universal-ai.db",
            ".netrc",
            ".npmrc",
            ".pypirc",
            "store.kdbx",
            "a/b/c.p12",
        ] {
            assert!(
                is_secret_relative(Path::new(secret)),
                "{secret} should be secret"
            );
        }
        for public in [
            ".env.example",
            "README.md",
            "src/main.rs",
            "id_rsa.pub",
            "id_ed25519.pub",
            "credentials.rs",
            "key.txt",
            "src/lib.rs",
        ] {
            assert!(
                !is_secret_relative(Path::new(public)),
                "{public} should not be secret"
            );
        }
    }

    #[test]
    fn blocks_secret_reads_and_writes() {
        let dir = temp_dir("secrets");
        std::fs::write(dir.join(".env"), "API_KEY=1").unwrap();
        std::fs::write(dir.join(".env.example"), "API_KEY=").unwrap();
        let guard = FsGuard::new(&dir).unwrap();
        assert!(matches!(
            guard.resolve_read(".env"),
            Err(FsGuardError::SecretPath(_))
        ));
        assert!(matches!(
            guard.resolve_write(".env"),
            Err(FsGuardError::SecretPath(_))
        ));
        assert!(guard.resolve_read(".env.example").is_ok());
        assert!(guard.resolve_write("new-secret.pem").is_err());
        assert!(guard.resolve_write("src/app.rs").is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn blocks_data_dir() {
        let dir = temp_dir("data");
        let ws = dir.join("ws");
        let data = dir.join("data");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("routerai.db"), "db").unwrap();
        let guard = FsGuard::new(&ws).unwrap().with_data_dir(&data);
        let outside = guard.resolve_read(data.join("routerai.db"));
        assert!(matches!(
            outside,
            Err(FsGuardError::Path(_))
                | Err(FsGuardError::DataDir(_))
                | Err(FsGuardError::SecretPath(_))
        ));
        // Data dir inside the workspace is blocked by the data-dir check.
        std::fs::create_dir_all(dir.join("store")).unwrap();
        std::fs::write(dir.join("store/state.json"), "{}").unwrap();
        let inner_guard = FsGuard::new(&dir).unwrap().with_data_dir(dir.join("store"));
        assert!(matches!(
            inner_guard.resolve_read("store/state.json"),
            Err(FsGuardError::DataDir(_))
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn blocks_git_metadata() {
        let dir = temp_dir("git");
        std::fs::create_dir_all(dir.join(".git/objects")).unwrap();
        std::fs::write(dir.join(".git/config"), "[core]").unwrap();
        let guard = FsGuard::new(&dir).unwrap();
        assert!(matches!(
            guard.resolve_read(".git/config"),
            Err(FsGuardError::GitProtected(_))
        ));
        assert!(matches!(
            guard.resolve_write(".git/config"),
            Err(FsGuardError::GitProtected(_))
        ));
        assert!(matches!(
            guard.resolve_read(".git"),
            Err(FsGuardError::GitProtected(_))
        ));
        let git_write_guard = FsGuard::new(&dir).unwrap().allow_git_writes(true);
        assert!(matches!(
            git_write_guard.resolve_read(".git/config"),
            Err(FsGuardError::GitProtected(_))
        ));
        assert!(git_write_guard.resolve_write(".git/config").is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn blocks_symlink_to_secret() {
        let dir = temp_dir("symsecret");
        let ws = dir.join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(ws.join(".env"), "SECRET=1").unwrap();
        std::os::unix::fs::symlink(ws.join(".env"), ws.join("innocent.txt")).unwrap();
        let guard = FsGuard::new(&ws).unwrap();
        // The resolved target is `.env` → secret.
        assert!(matches!(
            guard.resolve_read("innocent.txt"),
            Err(FsGuardError::SecretPath(_))
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn blocks_outside_and_traversal() {
        let dir = temp_dir("outside");
        let ws = dir.join("ws");
        let outside = dir.join("outside.txt");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(&outside, "x").unwrap();
        let guard = FsGuard::new(&ws).unwrap();
        assert!(matches!(
            guard.resolve_write("../outside.txt"),
            Err(FsGuardError::Path(PathGuardError::OutsideRoot(_)))
        ));
        assert!(guard.resolve_write("sub/new.txt").is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
