//! Durable file operations.

use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

/// Flush a directory entry so a rename inside it survives power loss.
/// A no-op where the platform has no directory handles (Windows).
pub fn fsync_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        File::open(dir)?.sync_all()
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        Ok(())
    }
}

/// Write `data` to `path` atomically: temp file in the same directory, fsync,
/// rename, fsync directory.
pub fn atomic_write(path: &Path, data: &[u8]) -> io::Result<()> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    let mut tmp = tempfile::Builder::new()
        .prefix(".twolibrary-")
        .suffix(".tmp")
        .tempfile_in(dir)?;
    tmp.write_all(data)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path).map_err(|e| e.error)?;
    fsync_dir(dir)
}

/// Copy a file and fsync the copy. Refuses to follow a symlinked source.
pub fn copy_synced(src: &Path, dst: &Path) -> io::Result<u64> {
    let meta = fs::symlink_metadata(src)?;
    if !meta.file_type().is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} is not a regular file", src.display()),
        ));
    }
    if let Some(d) = dst.parent() {
        fs::create_dir_all(d)?;
    }
    let mut input = File::open(src)?;
    let mut out = OpenOptions::new().write(true).create_new(true).open(dst)?;
    let n = io::copy(&mut input, &mut out)?;
    out.sync_all()?;
    Ok(n)
}

pub fn sha256_file(path: &Path) -> io::Result<String> {
    let mut f = File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex::encode(h.finalize()))
}

/// Bytes available to an unprivileged user on the volume holding `path`.
pub fn available_space(path: &Path) -> io::Result<u64> {
    let mut p = path.to_path_buf();
    while !p.exists() {
        if !p.pop() {
            break;
        }
    }
    fs4::available_space(&p)
}

/// `path` with `suffix` appended to the file name (`db` -> `db-wal`).
pub fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

/// Resolve `rel` under `root` and make sure the result does not escape it,
/// including through symlinks on the way.
pub fn contained(root: &Path, rel: &str) -> io::Result<PathBuf> {
    let candidate = root.join(rel);
    let root_c = root.canonicalize()?;
    // Canonicalise the deepest existing ancestor.
    let mut probe = candidate.clone();
    let mut tail = Vec::new();
    while !probe.exists() {
        match probe.file_name() {
            Some(n) => tail.push(n.to_owned()),
            None => break,
        }
        if !probe.pop() {
            break;
        }
    }
    let mut resolved = probe.canonicalize()?;
    for t in tail.into_iter().rev() {
        resolved.push(t);
    }
    if resolved.starts_with(&root_c) {
        Ok(candidate)
    } else {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{rel} escapes {}", root.display()),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_and_copy() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a/b.txt");
        atomic_write(&p, b"hello").unwrap();
        atomic_write(&p, b"world").unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"world");
        let q = d.path().join("c.txt");
        copy_synced(&p, &q).unwrap();
        assert!(copy_synced(&p, &q).is_err(), "never overwrites");
        assert_eq!(sha256_file(&q).unwrap(), sha256_file(&p).unwrap());
        assert!(available_space(d.path()).unwrap() > 0);
    }

    #[test]
    fn containment() {
        let d = tempfile::tempdir().unwrap();
        assert!(contained(d.path(), "x/y.mp3").is_ok());
        assert!(contained(d.path(), "../y.mp3").is_err());
        #[cfg(unix)]
        {
            let out = tempfile::tempdir().unwrap();
            std::os::unix::fs::symlink(out.path(), d.path().join("link")).unwrap();
            assert!(contained(d.path(), "link/z").is_err());
        }
    }
}
