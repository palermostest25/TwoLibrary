//! Removable volume identity and filesystem type.

use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VolumeInfo {
    /// Stable-ish identity used to detect a different stick being inserted at
    /// the same mount point between planning and writing.
    pub identity: String,
    /// `msdos`/`FAT32`, `exfat`, `apfs`, `NTFS`, ... as the OS reports it.
    pub filesystem: Option<String>,
    pub total_bytes: Option<u64>,
    pub available_bytes: Option<u64>,
}

impl VolumeInfo {
    pub fn is_fat32(&self) -> bool {
        self.filesystem.as_deref().is_some_and(|f| {
            let f = f.to_ascii_lowercase();
            f == "fat32" || f == "msdos" || f == "vfat" || f == "fat"
        })
    }
}

pub fn probe(root: &Path) -> std::io::Result<VolumeInfo> {
    let available = fs4::available_space(root).ok();
    let total = fs4::total_space(root).ok();
    // Some drive mappings (subst, network shares) refuse the OS volume query;
    // fall back to a path-based identity instead of failing.
    let (identity, fs) = match os_probe(root) {
        Ok(v) => v,
        Err(_) if root.exists() => (
            format!("path:{}:{}", root.display(), total.unwrap_or(0)),
            None,
        ),
        Err(e) => return Err(e),
    };
    Ok(VolumeInfo {
        identity,
        filesystem: fs,
        total_bytes: total,
        available_bytes: available,
    })
}

#[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd"))]
fn os_probe(root: &Path) -> std::io::Result<(String, Option<String>)> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let c = CString::new(root.as_os_str().as_bytes())
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    let mut st: libc::statfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statfs(c.as_ptr(), &mut st) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let name: Vec<u8> = st
        .f_fstypename
        .iter()
        .take_while(|c| **c != 0)
        .map(|c| *c as u8)
        .collect();
    let fsid: [i32; 2] = unsafe { std::mem::transmute(st.f_fsid) };
    Ok((
        format!("fsid:{:x}:{:x}:{}", fsid[0], fsid[1], st.f_blocks),
        Some(String::from_utf8_lossy(&name).into_owned()),
    ))
}

#[cfg(target_os = "linux")]
fn os_probe(root: &Path) -> std::io::Result<(String, Option<String>)> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;
    let c = CString::new(root.as_os_str().as_bytes())
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    let mut st: libc::statfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statfs(c.as_ptr(), &mut st) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let fs = match st.f_type as i64 {
        0x4d44 => "vfat",
        0x2011_BAB0 => "exfat",
        0xEF53 => "ext4",
        0x5346_544e => "ntfs",
        0x9123_683E => "btrfs",
        0x0102_1994 => "tmpfs",
        0x5846_5342 => "xfs",
        0x794c_7630 => "overlay",
        _ => "unknown",
    };
    let dev = std::fs::metadata(root)?.dev();
    Ok((format!("dev:{dev:x}:{}", st.f_blocks), Some(fs.to_string())))
}

#[cfg(windows)]
fn os_probe(root: &Path) -> std::io::Result<(String, Option<String>)> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{GetVolumeInformationW, GetVolumePathNameW};
    let wide: Vec<u16> = root.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut vol = [0u16; 261];
    if unsafe { GetVolumePathNameW(wide.as_ptr(), vol.as_mut_ptr(), vol.len() as u32) } == 0 {
        // Use the drive root itself ("E:\\").
        let s = root.to_string_lossy();
        let drive: String = s.chars().take(2).collect();
        let r: Vec<u16> = format!("{drive}\\").encode_utf16().chain(Some(0)).collect();
        vol[..r.len()].copy_from_slice(&r);
    }
    let mut serial: u32 = 0;
    let mut fsname = [0u16; 64];
    let ok = unsafe {
        GetVolumeInformationW(
            vol.as_ptr(),
            std::ptr::null_mut(),
            0,
            &mut serial,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            fsname.as_mut_ptr(),
            fsname.len() as u32,
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    let end = fsname.iter().position(|c| *c == 0).unwrap_or(fsname.len());
    Ok((
        format!("serial:{serial:08x}"),
        Some(String::from_utf16_lossy(&fsname[..end])),
    ))
}

#[cfg(not(any(unix, windows)))]
fn os_probe(_root: &Path) -> std::io::Result<(String, Option<String>)> {
    Ok(("unknown".into(), None))
}

#[cfg(test)]
mod tests {
    #[test]
    fn probes_temp() {
        let d = tempfile::tempdir().unwrap();
        let v = super::probe(d.path()).unwrap();
        assert!(!v.identity.is_empty());
        assert_eq!(v.identity, super::probe(d.path()).unwrap().identity);
    }
}
