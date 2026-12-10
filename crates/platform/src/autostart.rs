//! Start-on-login integration.
//!
//! Linux uses an XDG autostart desktop entry. Windows writes a value under
//! `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` through `reg.exe`.
//! [`NullAutostart`] is a no-op implementation for tests and unsupported
//! platforms.

use std::io;
#[cfg(target_os = "linux")]
use std::path::Path;

/// Enable, disable or query start-on-login for the current user.
pub trait Autostart {
    /// Register Charlotte to start at login.
    fn enable(&self) -> io::Result<()>;
    /// Remove a registration previously made by Charlotte.
    fn disable(&self) -> io::Result<()>;
    /// Whether Charlotte is currently registered to start at login.
    fn is_enabled(&self) -> io::Result<bool>;
}

/// Autostart implementation for the platform this binary was built for.
pub fn for_current_platform() -> io::Result<Box<dyn Autostart>> {
    #[cfg(target_os = "linux")]
    {
        Ok(Box::new(XdgAutostart::new()?))
    }
    #[cfg(windows)]
    {
        Ok(Box::new(RunKeyAutostart::new()))
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        Ok(Box::new(NullAutostart::new()))
    }
}

/// A no-op [`Autostart`] implementation.
///
/// It always reports "not enabled" and never touches the filesystem.
#[derive(Debug, Default)]
pub struct NullAutostart;

impl NullAutostart {
    /// Create a no-op autostart handler.
    pub const fn new() -> Self {
        Self
    }
}

impl Autostart for NullAutostart {
    fn enable(&self) -> io::Result<()> {
        Ok(())
    }

    fn disable(&self) -> io::Result<()> {
        Ok(())
    }

    fn is_enabled(&self) -> io::Result<bool> {
        Ok(false)
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{Autostart, desktop_entry, exec_matches};
    use std::fs;
    use std::io;
    use std::path::{Path, PathBuf};

    /// XDG autostart entry at `$XDG_CONFIG_HOME/autostart/charlotte.desktop`.
    #[derive(Debug, Clone)]
    pub struct XdgAutostart {
        dir: PathBuf,
    }

    impl XdgAutostart {
        /// Use the real user configuration directory.
        pub fn new() -> io::Result<Self> {
            let base = match absolute_env("XDG_CONFIG_HOME") {
                Some(value) => value,
                _ => match std::env::var("HOME") {
                    Ok(home) if !home.trim().is_empty() => {
                        PathBuf::from(home.trim()).join(".config")
                    }
                    _ => {
                        return Err(io::Error::new(
                            io::ErrorKind::NotFound,
                            "neither XDG_CONFIG_HOME nor HOME is set",
                        ));
                    }
                },
            };
            Ok(Self::with_dir(base.join("autostart")))
        }

        /// Use an explicit autostart directory. Intended for tests and
        /// portable installs.
        pub fn with_dir(dir: impl Into<PathBuf>) -> Self {
            Self { dir: dir.into() }
        }

        /// The autostart directory this instance manages.
        pub fn dir(&self) -> &Path {
            &self.dir
        }

        /// Path of the desktop entry file.
        pub fn entry_path(&self) -> PathBuf {
            self.dir.join("charlotte.desktop")
        }
    }

    impl Autostart for XdgAutostart {
        fn enable(&self) -> io::Result<()> {
            let exe = std::env::current_exe()?;
            fs::create_dir_all(&self.dir)?;
            fs::write(self.entry_path(), desktop_entry(&exe))
        }

        fn disable(&self) -> io::Result<()> {
            let path = self.entry_path();
            let text = match fs::read_to_string(&path) {
                Ok(text) => text,
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
                Err(error) => return Err(error),
            };
            let exe = std::env::current_exe()?;
            if entry_exec(&text).is_some_and(|recorded| exec_matches(&recorded, &exe)) {
                fs::remove_file(path)?;
            }
            Ok(())
        }

        fn is_enabled(&self) -> io::Result<bool> {
            let text = match fs::read_to_string(self.entry_path()) {
                Ok(text) => text,
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
                Err(error) => return Err(error),
            };
            let exe = std::env::current_exe()?;
            Ok(entry_exec(&text).is_some_and(|recorded| exec_matches(&recorded, &exe)))
        }
    }

    fn entry_exec(text: &str) -> Option<PathBuf> {
        text.lines()
            .find_map(|line| line.strip_prefix("Exec="))
            .map(|value| PathBuf::from(unquote_exec(value.trim())))
    }

    fn unquote_exec(value: &str) -> String {
        let inner = value
            .strip_prefix('"')
            .and_then(|rest| rest.strip_suffix('"'))
            .unwrap_or(value);
        if inner == value && !value.starts_with('"') {
            return inner.to_owned();
        }
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(ch) = chars.next() {
            match ch {
                '\\' => match chars.next() {
                    Some(escaped) => out.push(escaped),
                    None => out.push('\\'),
                },
                '%' => match chars.next() {
                    Some('%') => out.push('%'),
                    Some(other) => {
                        out.push('%');
                        out.push(other);
                    }
                    None => out.push('%'),
                },
                _ => out.push(ch),
            }
        }
        out
    }

    fn absolute_env(name: &str) -> Option<PathBuf> {
        let value = std::env::var_os(name)?;
        let path = PathBuf::from(value);
        if !path.is_absolute() {
            return None;
        }
        match path.to_str() {
            Some(text) => {
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(PathBuf::from(trimmed))
                }
            }
            None => Some(path),
        }
    }
}

#[cfg(target_os = "linux")]
pub use linux::XdgAutostart;

#[cfg(target_os = "linux")]
fn desktop_entry(exe: &Path) -> String {
    let quoted = exe
        .display()
        .to_string()
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%");
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=Charlotte\n\
         Comment=Device control for mice and keyboards\n\
         Exec=\"{quoted}\"\n\
         Terminal=false\n\
         X-GNOME-Autostart-enabled=true\n"
    )
}

#[cfg(target_os = "linux")]
fn exec_matches(recorded: &Path, current: &Path) -> bool {
    if recorded == current {
        return true;
    }
    match (recorded.canonicalize(), current.canonicalize()) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

/// Windows autostart through `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
#[cfg(windows)]
#[derive(Debug, Clone)]
pub struct RunKeyAutostart {
    key: String,
    value_name: String,
}

#[cfg(windows)]
impl RunKeyAutostart {
    /// Use the standard per-user Run key and the value name `Charlotte`.
    pub fn new() -> Self {
        Self {
            key: r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run".to_owned(),
            value_name: "Charlotte".to_owned(),
        }
    }
}

#[cfg(windows)]
impl Default for RunKeyAutostart {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(windows)]
fn reg_output(args: &[&str]) -> io::Result<std::process::Output> {
    let output = std::process::Command::new("reg.exe").args(args).output()?;
    if output.status.success() {
        Ok(output)
    } else {
        Err(io::Error::other(format!(
            "reg.exe {} failed: {}",
            args.first().copied().unwrap_or_default(),
            String::from_utf8_lossy(&output.stderr).trim()
        )))
    }
}

#[cfg(windows)]
impl Autostart for RunKeyAutostart {
    fn enable(&self) -> io::Result<()> {
        let exe = std::env::current_exe()?;
        let quoted = format!("\"{}\"", exe.display());
        reg_output(&[
            "add",
            &self.key,
            "/v",
            &self.value_name,
            "/t",
            "REG_SZ",
            "/d",
            &quoted,
            "/f",
        ])?;
        Ok(())
    }

    fn disable(&self) -> io::Result<()> {
        if !self.is_enabled()? {
            return Ok(());
        }
        reg_output(&["delete", &self.key, "/v", &self.value_name, "/f"])?;
        Ok(())
    }

    fn is_enabled(&self) -> io::Result<bool> {
        let Ok(output) = reg_output(&["query", &self.key, "/v", &self.value_name]) else {
            return Ok(false);
        };
        let Ok(exe) = std::env::current_exe() else {
            return Ok(false);
        };
        let text = String::from_utf8_lossy(&output.stdout);
        Ok(text.contains(&exe.display().to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;
    #[cfg(target_os = "linux")]
    use std::fs;

    #[cfg(target_os = "linux")]
    #[test]
    fn enable_writes_expected_entry() {
        let temp = TempDir::new("autostart-enable");
        let autostart = XdgAutostart::with_dir(temp.path());

        autostart.enable().unwrap();
        let text = fs::read_to_string(autostart.entry_path()).unwrap();
        assert!(text.starts_with("[Desktop Entry]\n"));
        assert!(text.contains("Type=Application\n"));
        assert!(text.contains("Terminal=false\n"));
        assert!(text.contains("X-GNOME-Autostart-enabled=true\n"));
        let exe = std::env::current_exe().unwrap();
        assert!(text.contains(&format!("Exec=\"{}\"\n", exe.display())));
        assert!(autostart.is_enabled().unwrap());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn disable_removes_our_entry() {
        let temp = TempDir::new("autostart-disable");
        let autostart = XdgAutostart::with_dir(temp.path());
        autostart.enable().unwrap();
        autostart.disable().unwrap();
        assert!(!autostart.entry_path().exists());
        assert!(!autostart.is_enabled().unwrap());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn disable_keeps_foreign_entry() {
        let temp = TempDir::new("autostart-foreign");
        let autostart = XdgAutostart::with_dir(temp.path());
        std::fs::create_dir_all(temp.path()).unwrap();
        fs::write(
            autostart.entry_path(),
            "[Desktop Entry]\nType=Application\nExec=/usr/bin/something-else\n",
        )
        .unwrap();

        autostart.disable().unwrap();
        assert!(autostart.entry_path().exists());
        assert!(!autostart.is_enabled().unwrap());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn disable_missing_entry_is_ok() {
        let temp = TempDir::new("autostart-missing");
        let autostart = XdgAutostart::with_dir(temp.path());
        autostart.disable().unwrap();
    }

    #[test]
    fn null_autostart_is_inert() {
        let autostart = NullAutostart::new();
        assert!(!autostart.is_enabled().unwrap());
        autostart.enable().unwrap();
        assert!(!autostart.is_enabled().unwrap());
        autostart.disable().unwrap();
    }
}
