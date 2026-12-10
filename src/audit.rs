//! Append-only JSONL audit log, one line per state-changing call. Refusals and
//! cancellations never reach `execute`, so this file is their only trace.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

#[derive(Debug, Clone)]
pub struct AuditLog {
    path: Option<PathBuf>,
}

#[derive(Debug, Serialize)]
pub struct AuditRecord {
    pub ts: String,
    pub id: String,
    pub command: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub params: Option<std::collections::BTreeMap<String, String>>,
    pub argv: Vec<String>,
    pub session: String,
    pub window: String,
    pub result: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub ms: u128,
    pub bytes: usize,
    pub config: String,
    pub peer: String,
}

impl AuditLog {
    pub fn new(path: Option<PathBuf>) -> Self {
        Self { path }
    }

    pub fn disabled() -> Self {
        Self { path: None }
    }

    pub async fn write(&self, record: AuditRecord) {
        let Some(path) = self.path.clone() else {
            return;
        };
        let res = tokio::task::spawn_blocking(move || write_line(&path, &record)).await;
        match res {
            Ok(Ok(())) => {}
            Ok(Err(e)) => eprintln!("audit: write failed: {e}"),
            Err(e) => eprintln!("audit: writer task failed: {e}"),
        }
    }

    pub fn write_blocking(&self, record: AuditRecord) {
        let Some(path) = &self.path else {
            return;
        };
        if let Err(e) = write_line(path, &record) {
            eprintln!("audit: write failed: {e}");
        }
    }
}

/// RFC3339 in UTC without pulling in a date library.
pub fn rfc3339_now() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    let (hh, mm, ss) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}Z")
}

/// Howard Hinnant's `civil_from_days`.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn write_line(path: &std::path::Path, record: &AuditRecord) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
    let line = serde_json::to_string(record).map_err(|e| std::io::Error::other(e.to_string()))?;
    let euid = rustix::process::geteuid().as_raw();
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        // Params can name internal hosts or images; the log is not public.
        // `mode` only applies to directories created here, so the directory we
        // end up with is checked instead of chmod'ed (a shared directory such
        // as `/tmp` is fine because of the sticky bit).
        match std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
        {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
        let meta = std::fs::metadata(dir)?;
        if !meta.is_dir() {
            return Err(std::io::Error::other(format!(
                "audit path parent is not a directory: {}",
                dir.display()
            )));
        }
        if meta.mode() & 0o022 != 0 && meta.mode() & 0o1000 == 0 {
            return Err(std::io::Error::other(format!(
                "audit directory is writable by others and not sticky: {}",
                dir.display()
            )));
        }
    }
    // `open` follows symlinks; reject a pre-planted one before it can redirect
    // the records. (A fully atomic guard needs O_NOFOLLOW, which std does not
    // expose; the directory check above makes the remaining race impractical.)
    if let Ok(link) = std::fs::symlink_metadata(path)
        && link.file_type().is_symlink()
    {
        return Err(std::io::Error::other(format!(
            "audit log must not be a symlink: {}",
            path.display()
        )));
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(std::io::Error::other(format!(
            "audit path is not a regular file: {}",
            path.display()
        )));
    }
    // A file pre-created by someone else would hand them every record we
    // append, so refuse it even if its mode happens to be 0600.
    if meta.uid() != euid {
        return Err(std::io::Error::other(format!(
            "audit log is not owned by the running user: {}",
            path.display()
        )));
    }
    if meta.mode() & 0o077 != 0 {
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    file.write_all(format!("{line}\n").as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn record() -> AuditRecord {
        AuditRecord {
            ts: "2026-01-01T00:00:00Z".into(),
            id: "inv_test".into(),
            command: "x".into(),
            params: None,
            argv: vec!["x".into()],
            session: "s".into(),
            window: "cmd-x".into(),
            result: "ok".into(),
            exit: Some(0),
            reason: None,
            ms: 1,
            bytes: 0,
            config: "sha256:0".into(),
            peer: "stdio".into(),
        }
    }

    #[test]
    fn formats_epoch() {
        let (y, m, d) = civil_from_days(0);
        assert_eq!((y, m, d), (1970, 1, 1));
        let (y, m, d) = civil_from_days(20_000);
        assert_eq!((y, m, d), (2024, 10, 4));
    }

    #[test]
    fn tightens_an_existing_log_file_to_owner_only() {
        let dir = std::env::temp_dir().join(format!("mcp-audit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("audit.jsonl");
        std::fs::write(&path, "").expect("create");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).expect("chmod");

        write_line(&path, &record()).expect("write");

        let mode = std::fs::metadata(&path).expect("meta").permissions().mode();
        assert_eq!(mode & 0o077, 0, "mode {mode:o}");
        let text = std::fs::read_to_string(&path).expect("read");
        assert!(text.contains("\"result\":\"ok\""), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_a_world_writable_audit_directory() {
        let dir = std::env::temp_dir().join(format!("mcp-audit-loose-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).expect("chmod");

        let err = write_line(&dir.join("audit.jsonl"), &record()).unwrap_err();
        assert!(err.to_string().contains("writable by others"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_a_symlinked_log_file() {
        let dir = std::env::temp_dir().join(format!("mcp-audit-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let target = dir.join("target.jsonl");
        std::fs::write(&target, "").expect("target");
        let link = dir.join("audit.jsonl");
        std::os::unix::fs::symlink(&target, &link).expect("symlink");

        let err = write_line(&link, &record()).unwrap_err();
        assert!(err.to_string().contains("symlink"), "{err}");
        assert_eq!(std::fs::read_to_string(&target).expect("read"), "");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
