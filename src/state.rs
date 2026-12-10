//! A small key-value store the MCP maintains across sessions.
//!
//! It is deliberately separate from `config.yml`: config declares what the
//! server may execute and is only edited by the operator, while this file is
//! mutable state written through the `state_*` tools (version ledgers, last
//! check times, notes — anything the caller wants to remember). It is capped
//! in size and never consulted by command rendering.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::Scalar;

pub const FILE_VERSION: u32 = 1;

/// A single value is one short line of text; the whole file is bounded too.
pub const MAX_VALUE_BYTES: usize = 8 * 1024;
pub const MAX_KEY_LEN: usize = 128;
const MAX_BYTES: u64 = 1 << 20;

#[derive(Debug, Clone)]
pub struct StateStore {
    pub path: Option<PathBuf>,
    pub values: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileIn {
    version: u32,
    #[serde(default)]
    values: BTreeMap<String, Scalar>,
}

#[derive(Serialize)]
struct FileOut<'a> {
    version: u32,
    values: BTreeMap<&'a str, &'a str>,
}

impl StateStore {
    pub fn disabled() -> Self {
        Self {
            path: None,
            values: BTreeMap::new(),
        }
    }

    /// Reads the file at `path`. A missing file is an empty store; anything
    /// else (unreadable, too large, bad YAML, unsupported version, invalid
    /// key or value) is an error the caller surfaces instead of silently
    /// starting empty.
    pub fn load(path: Option<PathBuf>) -> Result<Self, String> {
        let Some(path) = path else {
            return Ok(Self::disabled());
        };
        if !path.is_absolute() {
            return Err(format!(
                "state.path must be an absolute path: {}",
                path.display()
            ));
        }
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self {
                    path: Some(path),
                    values: BTreeMap::new(),
                });
            }
            Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
        };
        if text.len() as u64 > MAX_BYTES {
            return Err(format!(
                "state file is larger than {MAX_BYTES} bytes: {}",
                path.display()
            ));
        }
        let file: FileIn = serde_yaml_ng::from_str(&text)
            .map_err(|e| format!("invalid {}: {e}", path.display()))?;
        if file.version != FILE_VERSION {
            return Err(format!(
                "{}: unsupported state file version {} (expected {FILE_VERSION})",
                path.display(),
                file.version
            ));
        }
        let mut values = BTreeMap::new();
        for (key, value) in file.values {
            validate_key(&key).map_err(|e| format!("{}: {e}", path.display()))?;
            validate_value(&value.0)
                .map_err(|e| format!("{}: value for '{key}': {e}", path.display()))?;
            values.insert(key, value.0);
        }
        Ok(Self {
            path: Some(path),
            values,
        })
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.values.get(key).map(String::as_str)
    }

    /// Inserts or replaces `key`, returning the previous value.
    pub fn set(&mut self, key: &str, value: &str) -> Result<Option<String>, String> {
        validate_key(key)?;
        validate_value(value)?;
        Ok(self.values.insert(key.to_string(), value.to_string()))
    }

    /// Removes `key`, returning the value it held.
    pub fn remove(&mut self, key: &str) -> Option<String> {
        self.values.remove(key)
    }

    /// Replaces the whole file with `self.values`. A disabled store is a no-op.
    pub fn save(&self) -> Result<(), String> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let out = FileOut {
            version: FILE_VERSION,
            values: self
                .values
                .iter()
                .map(|(k, v)| (k.as_str(), v.as_str()))
                .collect(),
        };
        let text =
            serde_yaml_ng::to_string(&out).map_err(|e| format!("cannot serialize state: {e}"))?;
        write_atomic(path, &text).map_err(|e| format!("cannot write {}: {e}", path.display()))
    }
}

/// Keys are dotted identifiers: `tag.loki`, `last_check`, `note`.
pub fn validate_key(key: &str) -> Result<(), String> {
    let ok = !key.is_empty()
        && key.len() <= MAX_KEY_LEN
        && key
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.');
    if !ok {
        return Err(format!(
            "key '{key}' must match [A-Za-z0-9][A-Za-z0-9_.-]{{0,{}}}",
            MAX_KEY_LEN - 1
        ));
    }
    Ok(())
}

/// Values are short text; newlines are allowed, NUL is not, and the byte
/// budget keeps the file from growing without bound.
pub fn validate_value(value: &str) -> Result<(), String> {
    if value.contains('\0') {
        return Err("value must not contain NUL".into());
    }
    if value.len() > MAX_VALUE_BYTES {
        return Err(format!(
            "value is longer than {MAX_VALUE_BYTES} bytes ({})",
            value.len()
        ));
    }
    Ok(())
}

/// Writes `text` to `path` through a sibling temp file and a rename, so a
/// reader never sees a half-written file. The file is owner-only, a symlink
/// at the destination is refused, and a directory others can write to
/// (without the sticky bit) is refused.
fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
    let euid = rustix::process::geteuid().as_raw();
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    match std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
    {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let dir_meta = std::fs::metadata(dir)?;
    if !dir_meta.is_dir() {
        return Err(std::io::Error::other(format!(
            "state parent is not a directory: {}",
            dir.display()
        )));
    }
    if dir_meta.mode() & 0o022 != 0 && dir_meta.mode() & 0o1000 == 0 {
        return Err(std::io::Error::other(format!(
            "state directory is writable by others and not sticky: {}",
            dir.display()
        )));
    }
    if let Ok(link) = std::fs::symlink_metadata(path)
        && link.file_type().is_symlink()
    {
        return Err(std::io::Error::other(format!(
            "state file must not be a symlink: {}",
            path.display()
        )));
    }
    if let Ok(meta) = std::fs::metadata(path)
        && meta.is_file()
        && meta.uid() != euid
    {
        return Err(std::io::Error::other(format!(
            "state file is not owned by the running user: {}",
            path.display()
        )));
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "state.yml".to_string());
    let tmp = dir.join(format!(".{name}.tmp-{}", std::process::id()));
    let result = (|| {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn temp_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "mcp-state-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        dir
    }

    #[test]
    fn a_missing_file_is_an_empty_store() {
        let dir = temp_dir();
        let store = StateStore::load(Some(dir.join("state.yml"))).expect("load");
        assert!(store.values.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn roundtrips_and_keeps_short_values_literal() {
        let dir = temp_dir();
        let path = dir.join("state.yml");
        let mut store = StateStore::load(Some(path.clone())).expect("load");
        store.set("tag.loki", "3.7.11").expect("set");
        store.set("note", "1.20").expect("set");
        store.save().expect("save");

        let loaded = StateStore::load(Some(path)).expect("load");
        assert_eq!(loaded.get("tag.loki"), Some("3.7.11"));
        assert_eq!(loaded.get("note"), Some("1.20"));
        let mode = std::fs::metadata(dir.join("state.yml"))
            .expect("meta")
            .permissions()
            .mode();
        assert_eq!(mode & 0o077, 0, "mode {mode:o}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_bad_keys_and_values() {
        let dir = temp_dir();
        let path = dir.join("state.yml");
        std::fs::write(&path, "version: 1\nvalues: {'bad key': x}\n").expect("write");
        assert!(StateStore::load(Some(path.clone())).is_err());
        assert!(validate_key("").is_err());
        assert!(validate_key("a/b").is_err());
        assert!(validate_value(&"x".repeat(MAX_VALUE_BYTES + 1)).is_err());
        assert!(validate_value("a\0b").is_err());
        assert!(validate_value("multi\nline").is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_an_unknown_version_and_unknown_fields() {
        let dir = temp_dir();
        let path = dir.join("state.yml");
        std::fs::write(&path, "version: 2\nvalues: {}\n").expect("write");
        assert!(
            StateStore::load(Some(path.clone()))
                .unwrap_err()
                .contains("unsupported")
        );
        std::fs::write(&path, "version: 1\nvalues: {}\nextra: 1\n").expect("write");
        assert!(StateStore::load(Some(path)).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_a_relative_path() {
        assert!(StateStore::load(Some(PathBuf::from("state.yml"))).is_err());
    }

    #[test]
    fn rejects_a_world_writable_directory() {
        let dir = temp_dir();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).expect("chmod");
        let mut store = StateStore::load(Some(dir.join("state.yml"))).expect("load");
        store.set("a", "1").expect("set");
        let err = store.save().unwrap_err();
        assert!(err.contains("writable by others"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_a_symlinked_destination() {
        let dir = temp_dir();
        let target = dir.join("target.yml");
        std::fs::write(&target, "version: 1\nvalues: {}\n").expect("target");
        let link = dir.join("state.yml");
        std::os::unix::fs::symlink(&target, &link).expect("symlink");

        let mut store = StateStore::load(Some(link)).expect("load");
        store.set("a", "1").expect("set");
        let err = store.save().unwrap_err();
        assert!(err.contains("symlink"), "{err}");
        assert_eq!(
            std::fs::read_to_string(&target).expect("read"),
            "version: 1\nvalues: {}\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
