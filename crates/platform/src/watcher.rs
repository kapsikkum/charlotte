//! Hotplug detection.
//!
//! v1 polls. [`HidrawWatcher`] diffs the `hidraw*` entries of a directory and
//! returns what appeared or vanished since the previous poll. A future
//! implementation can use udev netlink on Linux and `WM_DEVICECHANGE` on
//! Windows without changing the [`DeviceWatcher`] trait.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// One device appearing or disappearing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HotplugEvent {
    /// A node was added.
    Added(String),
    /// A node was removed.
    Removed(String),
}

/// A source of device add/remove events.
pub trait DeviceWatcher {
    /// Return the events accumulated since the previous call.
    ///
    /// The first call after construction normally returns nothing, because the
    /// initial device set is the baseline.
    fn poll(&mut self) -> Vec<HotplugEvent>;
}

/// Polling watcher over the `hidraw*` nodes in one directory.
#[derive(Debug, Clone)]
pub struct HidrawWatcher {
    root: PathBuf,
    known: BTreeSet<String>,
}

impl HidrawWatcher {
    /// Watch a directory, taking its current contents as the baseline.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        let known = scan_hidraw(&root);
        Self { root, known }
    }

    /// Watch the system `/dev` directory.
    pub fn system() -> Self {
        Self::new("/dev")
    }

    /// Watch a directory but start from an explicit known set.
    ///
    /// Names are joined to `root`; useful for tests that want the next poll to
    /// report an immediate difference.
    pub fn with_known<I>(root: impl Into<PathBuf>, names: I) -> Self
    where
        I: IntoIterator<Item = String>,
    {
        let root = root.into();
        let known = names
            .into_iter()
            .map(|name| root.join(name).display().to_string())
            .collect();
        Self { root, known }
    }

    /// The directory being watched.
    pub fn root(&self) -> &Path {
        &self.root
    }
}

impl DeviceWatcher for HidrawWatcher {
    fn poll(&mut self) -> Vec<HotplugEvent> {
        let current = scan_hidraw(&self.root);
        let events = diff(&self.known, &current);
        self.known = current;
        events
    }
}

/// Compare two node sets and describe the difference.
///
/// Removals are reported before additions. Within each group the order is the
/// sorted order of the node strings, which makes tests deterministic.
#[must_use]
pub fn diff(previous: &BTreeSet<String>, current: &BTreeSet<String>) -> Vec<HotplugEvent> {
    let mut events = Vec::with_capacity(previous.len() + current.len());
    for node in previous.difference(current) {
        events.push(HotplugEvent::Removed(node.clone()));
    }
    for node in current.difference(previous) {
        events.push(HotplugEvent::Added(node.clone()));
    }
    events
}

fn scan_hidraw(root: &Path) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let Ok(entries) = fs::read_dir(root) else {
        return found;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("hidraw") {
            found.insert(entry.path().display().to_string());
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;
    use std::fs;

    fn set(items: &[&str]) -> BTreeSet<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    #[test]
    fn diff_reports_additions_and_removals() {
        let previous = set(&["/dev/hidraw0", "/dev/hidraw1"]);
        let current = set(&["/dev/hidraw1", "/dev/hidraw2"]);

        assert_eq!(
            diff(&previous, &current),
            vec![
                HotplugEvent::Removed("/dev/hidraw0".to_owned()),
                HotplugEvent::Added("/dev/hidraw2".to_owned()),
            ]
        );
    }

    #[test]
    fn diff_of_identical_sets_is_empty() {
        let nodes = set(&["/dev/hidraw0"]);
        assert!(diff(&nodes, &nodes).is_empty());
    }

    #[test]
    fn diff_ignores_unrelated_keys() {
        let previous = set(&["/dev/hidraw0", "/dev/hidraw1"]);
        let current = set(&["/dev/hidraw0", "/dev/hidraw1"]);
        assert!(diff(&previous, &current).is_empty());
    }

    #[test]
    fn watcher_reports_created_node() {
        let temp = TempDir::new("watcher-add");
        let mut watcher = HidrawWatcher::new(temp.path());

        assert!(watcher.poll().is_empty(), "initial baseline must be quiet");

        let node = temp.path().join("hidraw5");
        fs::write(&node, b"").unwrap();
        assert_eq!(
            watcher.poll(),
            vec![HotplugEvent::Added(node.display().to_string())]
        );

        assert!(watcher.poll().is_empty(), "events must not repeat");
    }

    #[test]
    fn watcher_reports_removed_node() {
        let temp = TempDir::new("watcher-remove");
        let node = temp.path().join("hidraw2");
        fs::write(&node, b"").unwrap();
        let mut watcher = HidrawWatcher::new(temp.path());
        assert!(watcher.poll().is_empty());

        fs::remove_file(&node).unwrap();
        assert_eq!(
            watcher.poll(),
            vec![HotplugEvent::Removed(node.display().to_string())]
        );
    }

    #[test]
    fn watcher_ignores_other_entries() {
        let temp = TempDir::new("watcher-other");
        fs::write(temp.path().join("hidraw0"), b"").unwrap();
        fs::write(temp.path().join("null"), b"").unwrap();
        let mut watcher = HidrawWatcher::new(temp.path());

        fs::write(temp.path().join("tty1"), b"").unwrap();
        assert!(watcher.poll().is_empty());
    }

    #[test]
    fn with_known_reports_preexisting_node_as_added() {
        let temp = TempDir::new("watcher-known");
        fs::write(temp.path().join("hidraw9"), b"").unwrap();
        let mut watcher = HidrawWatcher::with_known(temp.path(), std::iter::empty());

        assert_eq!(
            watcher.poll(),
            vec![HotplugEvent::Added(
                temp.path().join("hidraw9").display().to_string()
            )]
        );
    }

    #[test]
    fn missing_directory_is_not_an_error() {
        let temp = TempDir::new("watcher-missing");
        let mut watcher = HidrawWatcher::new(temp.path().join("absent"));
        assert!(watcher.poll().is_empty());
    }
}
