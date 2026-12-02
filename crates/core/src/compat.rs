//! Compatibility registry.
//!
//! A write capability is enabled only for an *exact* (app, version, build,
//! platform, schema fingerprint) tuple recorded with evidence from a real
//! application round trip. There are no wildcards, version ranges or
//! production overrides. An unknown tuple, a failed probe or a missing field
//! means read-only.

use crate::model::SourceInfo;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    WriteHotCues,
    WriteMemoryCues,
    WriteLoops,
    WriteCueLabels,
    WriteCueColors,
    WritePlaylistEntries,
    RenamePlaylist,
    CreatePlaylist,
    DeletePlaylist,
    MovePlaylist,
    CreateFolder,
    RegisterTrack,
}

impl Capability {
    pub const ALL: [Capability; 12] = [
        Capability::WriteHotCues,
        Capability::WriteMemoryCues,
        Capability::WriteLoops,
        Capability::WriteCueLabels,
        Capability::WriteCueColors,
        Capability::WritePlaylistEntries,
        Capability::RenamePlaylist,
        Capability::CreatePlaylist,
        Capability::DeletePlaylist,
        Capability::MovePlaylist,
        Capability::CreateFolder,
        Capability::RegisterTrack,
    ];
}

pub type CapabilitySet = BTreeSet<Capability>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistryEntry {
    pub app: String,
    pub app_version: String,
    pub app_build: Option<String>,
    pub platform: String,
    pub schema_fingerprint: String,
    pub capabilities: Vec<Capability>,
    /// Pointer to the recorded evidence (test report section, capture id).
    pub evidence: String,
    /// ISO date of the real-app validation.
    pub validated_on: String,
    #[serde(default)]
    pub notes: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct CompatRegistry {
    pub registry_version: u32,
    pub entries: Vec<RegistryEntry>,
}

/// The registry shipped with this build.
pub const EMBEDDED_REGISTRY: &str = include_str!("../../../compat/registry.json");

#[derive(Debug, thiserror::Error)]
pub enum RegistryError {
    #[error("compatibility registry is malformed: {0}")]
    Malformed(String),
    #[error("registry entry {0} is invalid: {1}")]
    Invalid(usize, String),
}

impl CompatRegistry {
    pub fn embedded() -> Result<Self, RegistryError> {
        Self::parse(EMBEDDED_REGISTRY)
    }

    pub fn parse(text: &str) -> Result<Self, RegistryError> {
        let reg: CompatRegistry =
            serde_json::from_str(text).map_err(|e| RegistryError::Malformed(e.to_string()))?;
        for (i, e) in reg.entries.iter().enumerate() {
            for (name, v) in [
                ("app", &e.app),
                ("app_version", &e.app_version),
                ("platform", &e.platform),
                ("schema_fingerprint", &e.schema_fingerprint),
                ("evidence", &e.evidence),
                ("validated_on", &e.validated_on),
            ] {
                if v.trim().is_empty() || v.contains('*') {
                    return Err(RegistryError::Invalid(
                        i,
                        format!("{name} must be an exact, non-empty value"),
                    ));
                }
            }
        }
        Ok(reg)
    }

    /// Capabilities validated for exactly this source. Empty when any field is
    /// unknown.
    pub fn capabilities_for(&self, src: &SourceInfo) -> CapabilitySet {
        let Some(version) = src.app_version.as_deref() else {
            return CapabilitySet::new();
        };
        if src.schema_fingerprint.is_empty() || src.platform.is_empty() {
            return CapabilitySet::new();
        }
        self.entries
            .iter()
            .filter(|e| {
                e.app == src.app
                    && e.app_version == version
                    && e.app_build.as_deref() == src.app_build.as_deref()
                    && e.platform == src.platform
                    && e.schema_fingerprint == src.schema_fingerprint
            })
            .flat_map(|e| e.capabilities.iter().copied())
            .collect()
    }

    /// Why a source has no write capability, for user-facing messages.
    pub fn explain(&self, src: &SourceInfo) -> String {
        if src.app_version.is_none() {
            return format!(
                "{} version could not be determined, so writes stay disabled",
                src.app
            );
        }
        if self.capabilities_for(src).is_empty() {
            return format!(
                "{} {} ({}{}, schema {}) has not been validated with a real-app round trip; it is read-only",
                src.app,
                src.app_version.as_deref().unwrap_or("?"),
                src.platform,
                src.app_build.as_deref().map(|b| format!(", build {b}")).unwrap_or_default(),
                src.schema_fingerprint.get(..12).unwrap_or(&src.schema_fingerprint)
            );
        }
        "validated".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_registry_is_valid_and_grants_nothing() {
        let reg = CompatRegistry::embedded().unwrap();
        let src = SourceInfo {
            app: "djay".into(),
            app_version: Some("6.0".into()),
            platform: "macos-aarch64".into(),
            schema_fingerprint: "x".into(),
            ..Default::default()
        };
        assert!(reg.capabilities_for(&src).is_empty());
    }

    #[test]
    fn exact_match_only() {
        let reg = CompatRegistry {
            registry_version: 1,
            entries: vec![RegistryEntry {
                app: "djay".into(),
                app_version: "6.0.1".into(),
                app_build: Some("100".into()),
                platform: "macos-aarch64".into(),
                schema_fingerprint: "abc".into(),
                capabilities: vec![Capability::WriteHotCues],
                evidence: "TEST".into(),
                validated_on: "2026-12-01".into(),
                notes: String::new(),
            }],
        };
        let mut src = SourceInfo {
            app: "djay".into(),
            app_version: Some("6.0.1".into()),
            app_build: Some("100".into()),
            platform: "macos-aarch64".into(),
            schema_fingerprint: "abc".into(),
            ..Default::default()
        };
        assert!(reg
            .capabilities_for(&src)
            .contains(&Capability::WriteHotCues));
        src.app_build = Some("101".into());
        assert!(reg.capabilities_for(&src).is_empty());
        src.app_build = Some("100".into());
        src.schema_fingerprint = "abd".into();
        assert!(reg.capabilities_for(&src).is_empty());
    }

    #[test]
    fn wildcards_rejected() {
        let text = r#"{"registry_version":1,"entries":[{"app":"djay","app_version":"6.*","app_build":null,"platform":"macos-aarch64","schema_fingerprint":"x","capabilities":[],"evidence":"e","validated_on":"d"}]}"#;
        assert!(CompatRegistry::parse(text).is_err());
    }
}
