//! Config file watching.
//!
//! Lives in the library so the "only the configured file triggers a reload"
//! rule stays testable — hardcoding `config.yml` once broke `-c custom.yml`.

use std::path::Path;

use notify::{Event, RecursiveMode, Watcher};

pub type WatcherHandle = notify::RecommendedWatcher;

/// Watches the directory holding `path` and emits `()` when that exact file
/// changes. Events for other files in the directory are ignored.
pub fn watch_config(
    path: &Path,
    tx: tokio::sync::mpsc::UnboundedSender<()>,
) -> Result<Option<WatcherHandle>, String> {
    let dir = path
        .parent()
        .ok_or_else(|| "config path has no parent directory".to_string())?
        .to_path_buf();
    let target = path.file_name().map(|n| n.to_owned());
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
        if let Ok(event) = res
            && event
                .paths
                .iter()
                .any(|p| p.file_name() == target.as_deref())
        {
            let _ = tx.send(());
        }
    })
    .map_err(|e| e.to_string())?;
    watcher
        .watch(&dir, RecursiveMode::NonRecursive)
        .map_err(|e| e.to_string())?;
    Ok(Some(watcher))
}
