//! Path and location normalisation.
//!
//! Apps store the same file differently: rekordbox keeps plain paths
//! (`/Users/a/Music/x.mp3`, `C:/Users/a/Music/x.mp3`), djay keeps `file://`
//! URLs with percent escapes, macOS file systems hand out NFD names. The
//! normalised form is used only to *find candidate matches*; it is never
//! written back into a vendor database.

use percent_encoding::percent_decode_str;
use unicode_normalization::UnicodeNormalization;

/// How the volume that holds a path compares names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaseRule {
    /// Case-sensitive volume (Linux, case-sensitive APFS).
    Sensitive,
    /// Case-insensitive, case-preserving (default APFS/HFS+, NTFS, FAT32).
    Insensitive,
}

/// Normalised local path: forward slashes, NFC, percent escapes decoded,
/// Windows drive letter upper-cased, no trailing slash, `.` and `..` resolved
/// lexically. Returns `None` for non-file URLs (streaming providers) or
/// relative paths.
pub fn normalize_location(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let path: String = if let Some(rest) = strip_prefix_ci(raw, "file://") {
        // file:///Users/x, file://localhost/Users/x, file:///C:/x, file://server/share/x
        let rest = strip_prefix_ci(rest, "localhost").unwrap_or(rest);
        let decoded = percent_decode_str(rest).decode_utf8().ok()?.into_owned();
        if is_drive_path(&decoded) {
            // Non-standard but seen in the wild: file://C:\Music\x.mp3
            decoded
        } else if let Some(tail) = decoded.strip_prefix('/') {
            if is_drive_path(tail) {
                tail.to_string()
            } else {
                decoded
            }
        } else {
            // UNC host form: file://server/share/x
            format!("//{decoded}")
        }
    } else if raw.contains("://") || raw.starts_with("spotify:") || raw.starts_with("tidal:") {
        return None;
    } else {
        raw.to_string()
    };
    let path = path.replace('\\', "/");
    let unc = path.starts_with("//");
    let drive = is_drive_path(&path);
    if !(unc || drive || path.starts_with('/')) {
        return None;
    }
    let (prefix, body) = if unc {
        ("//".to_string(), &path[2..])
    } else if drive {
        (
            format!("{}:/", path[..1].to_ascii_uppercase()),
            path.get(3..).unwrap_or(""),
        )
    } else {
        ("/".to_string(), &path[1..])
    };
    let mut parts: Vec<&str> = Vec::new();
    for seg in body.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    let joined = format!("{prefix}{}", parts.join("/"));
    Some(joined.nfc().collect())
}

fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.get(..prefix.len())
        .is_some_and(|p| p.eq_ignore_ascii_case(prefix))
    {
        Some(&s[prefix.len()..])
    } else {
        None
    }
}

fn is_drive_path(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 2
        && b[0].is_ascii_alphabetic()
        && b[1] == b':'
        && (b.len() == 2 || b[2] == b'/' || b[2] == b'\\')
}

/// Key used to compare two normalised paths on a volume with `rule`.
pub fn compare_key(normalized: &str, rule: CaseRule) -> String {
    match rule {
        CaseRule::Sensitive => normalized.to_string(),
        CaseRule::Insensitive => normalized.to_lowercase(),
    }
}

/// Default case rule for a normalised path on the current platform family.
pub fn default_case_rule(normalized: &str) -> CaseRule {
    if is_drive_path(normalized) || normalized.starts_with("//") {
        CaseRule::Insensitive
    } else if normalized.starts_with("/Users/") || normalized.starts_with("/Volumes/") {
        // macOS default volumes are case-insensitive; a case-sensitive APFS
        // volume only produces fewer exact matches, never wrong merges, since
        // a match additionally needs corroborating metadata.
        CaseRule::Insensitive
    } else {
        CaseRule::Sensitive
    }
}

/// Build a `file://` URL for rekordbox XML `Location` attributes: every byte
/// outside the unreserved set and `/` is percent-escaped.
pub fn to_file_url(normalized: &str) -> String {
    const SET: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
        .remove(b'/')
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'~')
        .remove(b':');
    let enc = percent_encoding::utf8_percent_encode(normalized, SET).to_string();
    if normalized.starts_with("//") {
        format!("file:{enc}")
    } else if is_drive_path(normalized) {
        format!("file://localhost/{enc}")
    } else {
        format!("file://localhost{enc}")
    }
}

/// Build an RFC 8089 / macOS `NSURL` `file:///` URL (no `localhost` host) as
/// djay Pro stores in `localMediaItemLocations.sourceURIs`.
pub fn to_djay_file_url(normalized: &str) -> String {
    const SET: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
        .remove(b'/')
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'~')
        .remove(b':');
    let enc = percent_encoding::utf8_percent_encode(normalized, SET).to_string();
    if normalized.starts_with("//") {
        format!("file:{enc}")
    } else if is_drive_path(normalized) {
        format!("file:///{enc}")
    } else {
        format!("file://{enc}")
    }
}

/// Reject relative components, absolute paths and NUL bytes in a path that
/// must stay inside a root (USB-relative paths read from a database).
pub fn safe_relative(rel: &str) -> Option<String> {
    let rel = rel.replace('\\', "/");
    let rel = rel.trim_start_matches('/');
    if rel.is_empty() || rel.contains('\0') {
        return None;
    }
    let mut out = Vec::new();
    for seg in rel.split('/') {
        match seg {
            "" | "." => continue,
            ".." => return None,
            s if s.len() >= 2 && s.as_bytes()[1] == b':' => return None,
            s => out.push(s),
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(out.join("/"))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn multibyte_inputs_do_not_panic() {
        for raw in [
            "日本語",
            "é",
            "fïle://x",
            "ローカル/パス.mp3",
            "/Users/ü/ß.mp3",
            "file://ö",
        ] {
            let _ = super::normalize_location(raw);
        }
        assert_eq!(
            super::normalize_location("/Users/dj/日本語.mp3").as_deref(),
            Some("/Users/dj/日本語.mp3")
        );
    }

    use super::*;

    #[test]
    fn urls_and_paths() {
        assert_eq!(
            normalize_location("file:///Users/a/Music/A%20B.mp3").unwrap(),
            "/Users/a/Music/A B.mp3"
        );
        assert_eq!(
            normalize_location("file://localhost/C:/Music/x.mp3").unwrap(),
            "C:/Music/x.mp3"
        );
        assert_eq!(
            normalize_location("c:\\Music\\x.mp3").unwrap(),
            "C:/Music/x.mp3"
        );
        assert_eq!(
            normalize_location("file://server/share/x.mp3").unwrap(),
            "//server/share/x.mp3"
        );
        assert_eq!(
            normalize_location("\\\\server\\share\\x.mp3").unwrap(),
            "//server/share/x.mp3"
        );
        // djay Pro for Windows (published djay-connect fixture): escaped backslashes.
        assert_eq!(
            normalize_location(
                "file:///D:%5CNP3-TEST-MP3%5C14187302_Voodoo_People_(Pendulum_Mix).mp3"
            )
            .unwrap(),
            "D:/NP3-TEST-MP3/14187302_Voodoo_People_(Pendulum_Mix).mp3"
        );
        assert_eq!(
            normalize_location("file://C:\\Music\\x.mp3").unwrap(),
            "C:/Music/x.mp3"
        );
        assert_eq!(normalize_location("/a/./b/../c.mp3").unwrap(), "/a/c.mp3");
        assert!(normalize_location("spotify:track:123").is_none());
        assert!(normalize_location("https://x/y").is_none());
        assert!(normalize_location("relative/x.mp3").is_none());
    }

    #[test]
    fn unicode_nfc() {
        let nfd = "/Music/Beyonce\u{301}.mp3";
        let nfc = "/Music/Beyonc\u{e9}.mp3";
        assert_eq!(normalize_location(nfd).unwrap(), nfc);
        assert_eq!(
            normalize_location("file:///Music/Beyonce%CC%81.mp3").unwrap(),
            nfc
        );
    }

    #[test]
    fn file_url_round_trip() {
        for p in [
            "/Users/a/Music/A B #1 (x).mp3",
            "C:/Music/Ünïcode.flac",
            "//nas/share/x y.wav",
        ] {
            let url = to_file_url(p);
            assert_eq!(normalize_location(&url).unwrap(), p, "{url}");
            let durl = to_djay_file_url(p);
            assert_eq!(normalize_location(&durl).unwrap(), p, "{durl}");
            assert!(!durl.contains("localhost"), "{durl}");
        }
        assert_eq!(
            to_djay_file_url("/Users/a/Music/A B.mp3"),
            "file:///Users/a/Music/A%20B.mp3"
        );
    }

    #[test]
    fn relative_safety() {
        assert_eq!(
            safe_relative("/Contents/a/b.mp3").unwrap(),
            "Contents/a/b.mp3"
        );
        assert!(safe_relative("../etc/passwd").is_none());
        assert!(safe_relative("Contents/../../x").is_none());
        assert!(safe_relative("C:/x").is_none());
        assert!(safe_relative("").is_none());
    }
}
