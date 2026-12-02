//! Dated hardware profiles. Every claim carries its evidence level; nothing
//! here is a substitute for a physical test.

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Evidence {
    /// Measured on the physical unit and recorded in TEST_REPORT.md.
    HardwareVerified,
    /// Stated by the manufacturer's published documentation.
    ManufacturerDocumented,
    /// Reported by third parties; not confirmed.
    Reported,
    Unknown,
}

#[derive(Debug, Clone, Serialize)]
pub struct Claim<T> {
    pub value: T,
    pub evidence: Evidence,
    pub source: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub struct HardwareProfile {
    pub id: &'static str,
    pub name: &'static str,
    /// Date the profile was last reviewed.
    pub as_of: &'static str,
    pub reads_device_library: Claim<bool>,
    pub reads_onelibrary: Claim<bool>,
    pub hot_cue_slots: Claim<Option<u8>>,
    pub audio_extensions: Claim<&'static [&'static str]>,
    pub recommended_filesystem: Claim<&'static str>,
    pub status: &'static str,
}

const NOTICE: &str = "https://alphatheta.com/en/information/important-notice-for-customers-using-usb-devices-with-our-dj-equipment/";

pub fn xdj_rr() -> HardwareProfile {
    HardwareProfile {
        id: "xdj-rr",
        name: "Pioneer DJ XDJ-RR",
        as_of: "2026-12-02",
        reads_device_library: Claim {
            value: true,
            evidence: Evidence::ManufacturerDocumented,
            source: NOTICE,
        },
        reads_onelibrary: Claim {
            value: false,
            evidence: Evidence::ManufacturerDocumented,
            source: NOTICE,
        },
        hot_cue_slots: Claim {
            value: None,
            evidence: Evidence::Unknown,
            source: "not measured; check on the unit",
        },
        audio_extensions: Claim {
            value: &["mp3", "m4a", "aac", "wav", "aif", "aiff"],
            evidence: Evidence::Reported,
            source: "XDJ-RR operating instructions (unverified by TwoLibrary)",
        },
        recommended_filesystem: Claim {
            value: "FAT32 (MBR)",
            evidence: Evidence::Reported,
            source: "common practice; verify with the unit",
        },
        status: "experimental: no physical XDJ-RR test recorded",
    }
}

pub fn generic_legacy() -> HardwareProfile {
    HardwareProfile {
        id: "legacy",
        name: "Players that read the Device Library (export.pdb)",
        as_of: "2026-12-02",
        reads_device_library: Claim {
            value: true,
            evidence: Evidence::ManufacturerDocumented,
            source: NOTICE,
        },
        reads_onelibrary: Claim {
            value: false,
            evidence: Evidence::Unknown,
            source: "depends on model and firmware",
        },
        hot_cue_slots: Claim {
            value: None,
            evidence: Evidence::Unknown,
            source: "depends on model",
        },
        audio_extensions: Claim {
            value: &["mp3", "m4a", "wav", "aif", "aiff"],
            evidence: Evidence::Reported,
            source: "varies by model",
        },
        recommended_filesystem: Claim {
            value: "FAT32",
            evidence: Evidence::Reported,
            source: "common practice",
        },
        status: "experimental",
    }
}

pub fn all() -> Vec<HardwareProfile> {
    vec![xdj_rr(), generic_legacy()]
}

pub fn by_id(id: &str) -> Option<HardwareProfile> {
    all().into_iter().find(|p| p.id == id)
}
