//! SQLCipher passphrases.
//!
//! TwoLibrary ships no vendor secrets. The user supplies them, either through
//! an environment variable or as a key file in TwoLibrary's data directory
//! (created with owner-only permissions). The native apps may keep them in
//! the system keychain and hand them over at runtime.

use crate::config::Paths;
use std::path::PathBuf;
use twolibrary_platform::sqlite::Passphrase;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyName {
    /// rekordbox `master.db`.
    Rekordbox,
    /// OneLibrary `exportLibrary.db` on sticks.
    OneLibrary,
}

impl KeyName {
    pub fn env(self) -> &'static str {
        match self {
            KeyName::Rekordbox => "TWOLIBRARY_REKORDBOX_KEY",
            KeyName::OneLibrary => "TWOLIBRARY_ONELIBRARY_KEY",
        }
    }
    pub fn file(self) -> &'static str {
        match self {
            KeyName::Rekordbox => "rekordbox.key",
            KeyName::OneLibrary => "onelibrary.key",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "rekordbox" | "master" => Some(KeyName::Rekordbox),
            "onelibrary" | "usb" | "export" => Some(KeyName::OneLibrary),
            _ => None,
        }
    }
}

pub fn key_path(paths: &Paths, name: KeyName) -> PathBuf {
    paths.keys_dir().join(name.file())
}

/// Resolve a passphrase: environment variable first, then key file.
pub fn get(paths: &Paths, name: KeyName) -> Option<Passphrase> {
    if let Ok(v) = std::env::var(name.env()) {
        if !v.is_empty() {
            return Some(Passphrase(v));
        }
    }
    if let Some(k) = std::fs::read_to_string(key_path(paths, name))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    {
        return Some(Passphrase(k));
    }
    Some(Passphrase(builtin(name).to_string()))
}

/// The community-published default for each database format.
pub fn builtin(name: KeyName) -> &'static str {
    match name {
        KeyName::Rekordbox => twolibrary_platform::known_keys::REKORDBOX_MASTER_DB,
        KeyName::OneLibrary => twolibrary_platform::known_keys::ONELIBRARY_EXPORT_DB,
    }
}

/// Whether the user overrode the built-in passphrase.
pub fn is_custom(paths: &Paths, name: KeyName) -> bool {
    std::env::var(name.env())
        .map(|v| !v.is_empty())
        .unwrap_or(false)
        || key_path(paths, name).is_file()
}

pub fn set(paths: &Paths, name: KeyName, value: &str) -> std::io::Result<PathBuf> {
    let p = key_path(paths, name);
    std::fs::create_dir_all(p.parent().unwrap())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(p.parent().unwrap(), std::fs::Permissions::from_mode(0o700))?;
    }
    twolibrary_platform::fsio::atomic_write(&p, value.trim().as_bytes())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(p)
}

pub fn remove(paths: &Paths, name: KeyName) -> std::io::Result<()> {
    match std::fs::remove_file(key_path(paths, name)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        r => r,
    }
}
