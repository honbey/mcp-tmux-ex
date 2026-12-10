//! Process-level safety checks: the built-in deny list, executable provenance,
//! config-file integrity, shell escaping and control-character rejection.

use std::path::Path;

/// Programs that can take the host down, escalate privileges or persist.
/// Compiled in on purpose: config can only add to this list, never remove.
pub const HARD_DENY_BINARIES: &[&str] = &[
    // power / kernel
    "shutdown",
    "reboot",
    "poweroff",
    "halt",
    "kexec",
    "init",
    "telinit",
    // privilege escalation / namespaces
    "sudo",
    "su",
    "doas",
    "pkexec",
    "setcap",
    "chroot",
    "unshare",
    "nsenter",
    "systemd-run",
    // storage / partitions
    "dd",
    "fdisk",
    "sfdisk",
    "parted",
    "sgdisk",
    "wipefs",
    "mount",
    "umount",
    "swapoff",
    // kernel modules / networking
    "modprobe",
    "insmod",
    "rmmod",
    "iptables",
    "ip6tables",
    "nft",
    "ufw",
    "firewall-cmd",
    "sysctl",
    // accounts / persistence
    "useradd",
    "userdel",
    "usermod",
    "passwd",
    "chpasswd",
    "crontab",
    "at",
];

/// Leaf `podman` subcommands a template may run. This is an allowlist on
/// purpose: a denylist misses container-creating paths such as `compose up`,
/// and subcommand groups (`image`, `container`, ...) could hide a denied verb
/// behind a placeholder. Everything not listed here is rejected at load time.
pub const PODMAN_ALLOWED_SUBCOMMANDS: &[&str] = &[
    "diff", "events", "history", "images", "info", "inspect", "logs", "port", "ps", "pull", "save",
    "search", "stats", "top", "version", "wait",
];

fn basename(p: &Path) -> String {
    p.file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default()
}

fn matches_deny(name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    if name.starts_with("mkfs.") || name == "mkfs" {
        return true;
    }
    HARD_DENY_BINARIES.contains(&name)
}

/// Returns the matched deny entry, checking both the configured path and its
/// realpath, plus any caller-provided extra names.
pub fn denied_program(program: &str, extra: &[String]) -> Option<String> {
    let path = Path::new(program);
    let mut names = vec![basename(path)];
    if let Ok(real) = std::fs::canonicalize(path) {
        let real_name = basename(&real);
        if !names.contains(&real_name) {
            names.push(real_name);
        }
    }
    for name in &names {
        if matches_deny(name) {
            return Some(name.clone());
        }
        if extra.iter().any(|e| e == name) {
            return Some(name.clone());
        }
    }
    None
}

/// A template program must be an absolute path to a root-owned, non
/// group/other-writable executable. Otherwise a user-writable binary could be
/// swapped under us after validation.
/// Basenames a program is known by: the configured one and, when it is a
/// symlink, the name it resolves to. Program-specific rules (podman,
/// systemctl) must match either, otherwise `podctl -> systemctl` slips through.
pub fn program_names(program: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    if let Some(name) = std::path::Path::new(program).file_name() {
        names.push(name.to_string_lossy().to_string());
    }
    if let Ok(real) = std::fs::canonicalize(program)
        && let Some(name) = real.file_name()
    {
        let name = name.to_string_lossy().to_string();
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

/// True when the configured or resolved name matches `wanted`; the `podman`
/// rule also covers `podman-remote` and similar front ends. Validation and
/// `check_version` share this so they agree on what counts as podman.
pub fn program_matches(program: &str, wanted: &str) -> bool {
    program_names(program)
        .iter()
        .any(|name| name == wanted || (wanted == "podman" && name.starts_with("podman")))
}

pub fn check_program_file(program: &str) -> Result<(), String> {
    let path = Path::new(program);
    if !path.is_absolute() {
        return Err(format!("program must be an absolute path: {program}"));
    }
    let meta =
        std::fs::metadata(path).map_err(|e| format!("program not accessible: {program} ({e})"))?;
    if !meta.is_file() {
        return Err(format!("program is not a file: {program}"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.mode() & 0o111 == 0 {
            return Err(format!("program is not executable: {program}"));
        }
        if meta.uid() != 0 {
            return Err(format!(
                "program must be owned by root: {program} (uid {})",
                meta.uid()
            ));
        }
        if meta.mode() & 0o022 != 0 {
            return Err(format!(
                "program must not be group/other writable: {program} (mode {:o})",
                meta.mode()
            ));
        }
        let real = std::fs::canonicalize(path)
            .map_err(|e| format!("cannot resolve program {program}: {e}"))?;
        check_parent_dirs(&real, program)?;
    }
    Ok(())
}

/// The launch path is the canonical path resolved at load time. If it no
/// longer resolves to itself, a symlink or directory component was swapped.
pub fn check_program_identity(program: &str) -> Result<(), String> {
    let path = Path::new(program);
    let real = std::fs::canonicalize(path)
        .map_err(|e| format!("cannot resolve program {program}: {e}"))?;
    if real.as_path() != path {
        return Err(format!("program path changed since validation: {program}"));
    }
    Ok(())
}

/// The config decides what runs, so the file itself is part of the security
/// boundary: owned by us, not a symlink, not writable by anyone else.
/// A root-owned binary inside a directory that other users can write is not
/// trustworthy: they can replace or remove it between validation and exec.
/// Sticky directories (`/tmp`) are exempt, since only the owner may remove.
fn check_parent_dirs(real: &Path, program: &str) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    let mut dir = real.parent();
    while let Some(current) = dir {
        let meta = std::fs::metadata(current)
            .map_err(|e| format!("cannot stat directory {}: {e}", current.display()))?;
        let mode = meta.mode();
        if mode & 0o022 != 0 && mode & 0o1000 == 0 {
            return Err(format!(
                "program '{program}' is inside a writable-by-others directory: {}",
                current.display()
            ));
        }
        dir = current.parent();
    }
    Ok(())
}

pub fn check_config_not_symlink(path: &Path) -> Result<(), String> {
    let link_meta = std::fs::symlink_metadata(path)
        .map_err(|e| format!("cannot stat {}: {e}", path.display()))?;
    if link_meta.file_type().is_symlink() {
        return Err(format!("config must not be a symlink: {}", path.display()));
    }
    Ok(())
}

/// Checks metadata taken from the *opened* file descriptor, so the bytes that
/// are parsed are the ones whose owner and mode were verified.
pub fn check_config_meta(path: &Path, meta: &std::fs::Metadata) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let euid = rustix::process::geteuid().as_raw();
        if meta.uid() != euid {
            return Err(format!(
                "config must be owned by the running user (uid {}), found uid {}: {}",
                euid,
                meta.uid(),
                path.display()
            ));
        }
        if meta.mode() & 0o022 != 0 {
            return Err(format!(
                "config must not be group/other writable (mode {:o}): {}",
                meta.mode(),
                path.display()
            ));
        }
    }
    Ok(())
}

pub fn check_config_file(path: &Path) -> Result<(), String> {
    check_config_not_symlink(path)?;
    let meta =
        std::fs::metadata(path).map_err(|e| format!("cannot stat {}: {e}", path.display()))?;
    check_config_meta(path, &meta)
}

pub fn ensure_not_root() -> Result<(), String> {
    if rustix::process::geteuid().is_root() {
        return Err("refusing to run as root: commands would execute with full privileges".into());
    }
    Ok(())
}

/// Reject values that would break out of an argv element or turn into an extra
/// Enter keypress inside tmux.
pub fn has_control_chars(s: &str) -> bool {
    s.chars().any(|c| {
        let c = c as u32;
        c < 0x20 || c == 0x7f
    })
}

/// POSIX single-quote escaping. Everything is literal inside single quotes; a
/// quote is closed, escaped, and reopened.
pub fn shell_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for c in s.chars() {
        if c == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(c);
        }
    }
    out.push('\'');
    out
}

/// Session/socket/window names go straight into tmux targets: conservative
/// alphabet, 64 chars max.
pub fn is_safe_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.')
}

/// Same as [`is_safe_name`], minus `.`: tmux reads it as a pane separator
/// (`-t session:cmd-pull.0` means "pane 0 of `cmd-pull`").
pub fn is_safe_command_name(s: &str) -> bool {
    is_safe_name(s) && !s.contains('.')
}

/// `/**` = recursive, plain prefix match otherwise.
pub fn path_in_folders(real: &Path, folders: &[String]) -> bool {
    let real = real.to_string_lossy();
    folders.iter().any(|f| {
        let f = f.trim_end_matches('/');
        if let Some(base) = f.strip_suffix("/**") {
            real == base || real.starts_with(&format!("{base}/"))
        } else {
            real == f
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_single_quotes() {
        assert_eq!(shell_escape("a b"), "'a b'");
        assert_eq!(shell_escape("it's"), "'it'\\''s'");
    }

    #[test]
    fn denies_prefix_family() {
        assert!(denied_program("/usr/sbin/mkfs.ext4", &[]).is_some());
        assert!(denied_program("/bin/reboot", &[]).is_some());
        assert!(denied_program("/usr/bin/podman", &[]).is_none());
    }

    #[test]
    fn program_names_follow_symlinks() {
        let dir = std::env::temp_dir().join(format!("mcp-names-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let link = dir.join("podctl");
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink("/usr/bin/systemctl", &link).expect("symlink");
        let names = program_names(&link.to_string_lossy());
        assert!(names.iter().any(|n| n == "podctl"), "{names:?}");
        assert!(names.iter().any(|n| n == "systemctl"), "{names:?}");
    }

    #[test]
    fn program_matches_accepts_podman_front_ends_only() {
        assert!(program_matches("/usr/bin/podman", "podman"));
        assert!(program_matches("/usr/bin/podman-remote", "podman"));
        assert!(!program_matches("/usr/bin/systemctl", "podman"));
        assert!(program_matches("/usr/bin/systemctl", "systemctl"));
        assert!(!program_matches("/usr/bin/podman-remote", "systemctl"));
    }

    #[test]
    fn control_chars_are_rejected() {
        assert!(has_control_chars("a\nb"));
        assert!(has_control_chars("a\tb"));
        assert!(!has_control_chars("a b-1.2.3"));
    }

    #[test]
    fn identity_rejects_a_symlinked_path() {
        let dir = std::env::temp_dir().join(format!("mcp-id-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let link = dir.join("tool");
        let _ = std::fs::remove_file(&link);
        let target = std::fs::canonicalize("/bin/echo").expect("echo");
        std::os::unix::fs::symlink(&target, &link).expect("symlink");
        let link = link.to_string_lossy().to_string();
        let target = target.to_string_lossy().to_string();
        assert!(check_program_identity(&link).is_err());
        assert!(check_program_identity(&target).is_ok());
        let _ = std::fs::remove_file(&link);
        let _ = std::fs::remove_dir(&dir);
    }
}
