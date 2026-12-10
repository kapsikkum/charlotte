//! Single instance lock file.
//!
//! A lock file in the state directory records the owning process id and the
//! time it started. A second process sees the file, checks whether the pid is
//! still alive, and either fails with [`LockError::AlreadyRunning`] or removes
//! the stale file and takes over.

use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[cfg(unix)]
use std::os::unix::fs::MetadataExt;

/// Information about the process that currently holds a lock file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Holder {
    /// Process id written into the lock file.
    pub pid: u32,
    /// Unix timestamp in seconds written into the lock file.
    pub started_at: u64,
    /// Whether the pid currently exists on this system.
    pub alive: bool,
}

/// Failure while acquiring the single instance lock.
#[derive(Debug)]
pub enum LockError {
    /// Another live process owns the lock.
    AlreadyRunning(Holder),
    /// The lock file could not be read, created or removed.
    Io(io::Error),
}

impl fmt::Display for LockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AlreadyRunning(holder) => {
                write!(f, "another instance is running (pid {})", holder.pid)
            }
            Self::Io(source) => write!(f, "single instance lock failed: {source}"),
        }
    }
}

impl std::error::Error for LockError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::AlreadyRunning(_) => None,
            Self::Io(source) => Some(source),
        }
    }
}

impl From<io::Error> for LockError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

/// An acquired lock that releases its file on drop.
#[derive(Debug)]
pub struct Guard {
    path: PathBuf,
    pid: u32,
    started_at: u64,
}

impl Guard {
    /// Acquire a lock at an explicit path.
    ///
    /// Parent directories are created when missing. A file whose recorded pid
    /// is no longer alive is treated as stale and replaced.
    pub fn acquire(path: impl Into<PathBuf>) -> Result<Self, LockError> {
        let path = path.into();
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }

        let pid = std::process::id();
        let started_at = unix_now();
        for _ in 0..2 {
            match create_lock_file(&path, pid, started_at) {
                Ok(()) => {
                    return Ok(Self {
                        path,
                        pid,
                        started_at,
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    match Self::try_holder(&path) {
                        Some(holder) if holder.alive => {
                            return Err(LockError::AlreadyRunning(holder));
                        }
                        _ => {
                            remove_stale_lock(&path)?;
                        }
                    }
                }
                Err(error) => return Err(LockError::Io(error)),
            }
        }

        Err(LockError::Io(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "could not replace stale lock file",
        )))
    }

    /// Read the holder of a lock file, if the file exists and parses.
    ///
    /// This never modifies the file.
    pub fn try_holder(path: impl AsRef<Path>) -> Option<Holder> {
        let text = fs::read_to_string(path).ok()?;
        parse_holder(&text)
    }

    /// The path this guard owns.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The process id written by this guard.
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// The start timestamp this guard wrote, in Unix seconds.
    pub fn started_at(&self) -> u64 {
        self.started_at
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        // Only delete the file if it still names us. Someone else may have
        // replaced it after a stale takeover.
        let Some(snapshot) = lock_snapshot(&self.path) else {
            return;
        };
        let owns_file = parse_holder(&snapshot.content)
            .is_some_and(|holder| holder.pid == self.pid && holder.started_at == self.started_at);
        if owns_file {
            let _ = remove_if_unchanged(&self.path, &snapshot);
        }
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}

/// Content (and on Unix, inode + mtime) of a lock file at one instant.
struct LockSnapshot {
    content: String,
    #[cfg(unix)]
    inode: u64,
    #[cfg(unix)]
    mtime: SystemTime,
}

fn lock_snapshot(path: &Path) -> Option<LockSnapshot> {
    let content = fs::read_to_string(path).ok()?;
    #[cfg(unix)]
    {
        let metadata = fs::metadata(path).ok()?;
        let mtime = metadata.modified().ok()?;
        Some(LockSnapshot {
            content,
            inode: metadata.ino(),
            mtime,
        })
    }
    #[cfg(not(unix))]
    {
        Some(LockSnapshot { content })
    }
}

fn snapshots_equal(left: &LockSnapshot, right: &LockSnapshot) -> bool {
    if left.content != right.content {
        return false;
    }
    #[cfg(unix)]
    {
        if left.inode != right.inode || left.mtime != right.mtime {
            return false;
        }
    }
    true
}

/// Remove `path` only if it is still exactly what `expected` captured.
/// A missing file is success: the caller proceeds to retry creation.
fn remove_if_unchanged(path: &Path, expected: &LockSnapshot) -> io::Result<()> {
    match lock_snapshot(path) {
        None => Ok(()),
        Some(current) if snapshots_equal(&current, expected) => match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        },
        Some(_) => Ok(()),
    }
}

/// Handle an existing lock file that did not yield a live holder: give a
/// partial write a few chances to settle, fail if a live holder emerges,
/// otherwise unlink only the exact file that was read.
fn remove_stale_lock(path: &Path) -> Result<(), LockError> {
    let mut snapshot = lock_snapshot(path);
    for _ in 0..3 {
        let Some(current) = snapshot.as_ref() else {
            return Ok(());
        };
        match parse_holder(&current.content) {
            Some(holder) if holder.alive => return Err(LockError::AlreadyRunning(holder)),
            Some(_) => break,
            None => {
                std::thread::sleep(Duration::from_millis(10));
                snapshot = lock_snapshot(path);
            }
        }
    }
    if let Some(current) = snapshot.as_ref()
        && let Some(holder) = parse_holder(&current.content)
        && holder.alive
    {
        return Err(LockError::AlreadyRunning(holder));
    }
    if let Some(current) = snapshot {
        remove_if_unchanged(path, &current)?;
    }
    Ok(())
}

fn create_lock_file(path: &Path, pid: u32, started_at: u64) -> io::Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    if let Err(error) = writeln!(file, "{pid}").and_then(|()| writeln!(file, "{started_at}")) {
        drop(file);
        let _ = fs::remove_file(path);
        return Err(error);
    }
    Ok(())
}

fn parse_holder(text: &str) -> Option<Holder> {
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    let pid = lines.next()?.parse::<u32>().ok()?;
    let started_at = lines.next().and_then(|line| line.parse().ok()).unwrap_or(0);
    Some(Holder {
        pid,
        started_at,
        alive: pid_alive(pid),
    })
}

#[cfg(target_os = "linux")]
fn pid_alive(pid: u32) -> bool {
    let proc_dir = Path::new("/proc").join(pid.to_string());
    match fs::read_to_string(proc_dir.join("stat")) {
        Ok(text) => match text.rfind(')') {
            Some(close) => text[close + 1..]
                .trim_start()
                .chars()
                .next()
                .is_some_and(|state| state != 'Z'),
            None => true,
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(_) => proc_dir.exists(),
    }
}

#[cfg(windows)]
fn pid_alive(pid: u32) -> bool {
    let filter = format!("PID eq {pid}");
    let output = std::process::Command::new("tasklist")
        .args(["/FO", "CSV", "/FI", &filter])
        .output();
    let Ok(output) = output else {
        return true;
    };
    if !output.status.success() {
        return true;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let expected = pid.to_string();
    let mut saw_row = false;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with("INFO") {
            continue;
        }
        let fields: Vec<&str> = line
            .trim_matches('"')
            .split("\",\"")
            .map(|field| field.trim_matches('"'))
            .collect();
        if fields.len() < 2 {
            continue;
        }
        saw_row = true;
        if fields[1] == expected {
            return true;
        }
    }
    if saw_row { false } else { true }
}

#[cfg(not(any(target_os = "linux", windows)))]
fn pid_alive(_pid: u32) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    #[test]
    fn acquire_twice_reports_already_running() {
        let temp = TempDir::new("lock-twice");
        let path = temp.path().join("charlotte.lock");

        let guard = Guard::acquire(&path).expect("first acquire");
        assert!(path.exists());

        match Guard::acquire(&path) {
            Err(LockError::AlreadyRunning(holder)) => {
                assert_eq!(holder.pid, std::process::id());
                assert!(holder.alive);
            }
            other => panic!("expected AlreadyRunning, got {other:?}"),
        }

        drop(guard);
        assert!(!path.exists());
    }

    #[test]
    fn stale_dead_pid_is_recovered() {
        let temp = TempDir::new("lock-stale");
        let path = temp.path().join("charlotte.lock");
        // Pid 999999 is extremely unlikely to exist.
        fs::write(&path, "999999\n1234\n").unwrap();

        let guard = Guard::acquire(&path).expect("stale lock should be replaced");
        let holder = Guard::try_holder(&path).expect("holder should parse");
        assert_eq!(holder.pid, std::process::id());
        assert!(holder.started_at > 0);
        assert_eq!(holder.started_at, guard.started_at());
    }

    #[test]
    fn garbage_lock_file_is_recovered() {
        let temp = TempDir::new("lock-garbage");
        let path = temp.path().join("charlotte.lock");
        fs::write(&path, "not a pid\n").unwrap();

        let guard = Guard::acquire(&path).expect("garbage lock should be replaced");
        assert_eq!(guard.pid(), std::process::id());
    }

    #[test]
    fn drop_releases_lock() {
        let temp = TempDir::new("lock-drop");
        let path = temp.path().join("charlotte.lock");
        {
            let _guard = Guard::acquire(&path).unwrap();
            assert!(path.exists());
        }
        assert!(!path.exists());
    }

    #[test]
    fn drop_does_not_remove_foreign_lock() {
        let temp = TempDir::new("lock-foreign");
        let path = temp.path().join("charlotte.lock");
        let guard = Guard::acquire(&path).unwrap();
        // Simulate a takeover by another process.
        fs::write(&path, "999999\n42\n").unwrap();
        drop(guard);
        assert!(path.exists());
    }

    #[test]
    fn holder_is_none_for_missing_file() {
        let temp = TempDir::new("lock-missing");
        assert!(Guard::try_holder(temp.path().join("nope")).is_none());
    }

    #[test]
    fn pid_alive_matches_current_process() {
        assert!(pid_alive(std::process::id()));
        assert!(!pid_alive(999_999));
    }

    #[test]
    fn creates_parent_directories() {
        let temp = TempDir::new("lock-parents");
        let path = temp.path().join("a/b/charlotte.lock");
        let guard = Guard::acquire(&path).unwrap();
        assert!(path.exists());
        drop(guard);
    }
}
