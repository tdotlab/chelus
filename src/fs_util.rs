use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::io::AsRawFd;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn next_nonce() -> u64 {
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let r: u32 = rand::random();
    ((r as u64) << 32) ^ seq ^ (std::process::id() as u64)
}

/// Ensure a directory exists with private mode 0700 (best-effort chmod if already exists).
pub fn ensure_dir_0700(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

/// Write bytes atomically with fsync on file and parent directory.
/// If `allow_non_hidden_fallback` is true and replacing a dot-prefixed temp file fails with
/// EACCES/EPERM (as seen on Android 11 shared storage), retries with a non-hidden temp name.
pub fn atomic_write_bytes(
    path: &Path,
    bytes: &[u8],
    mode: u32,
    allow_non_hidden_fallback: bool,
) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    let nonce = next_nonce();
    let hidden_tmp = parent.join(format!(".{name}.tmp.{nonce:x}"));
    match write_and_replace(&hidden_tmp, path, bytes, mode, parent) {
        Ok(()) => Ok(()),
        Err(e)
            if allow_non_hidden_fallback
                && matches!(e.raw_os_error(), Some(libc::EACCES) | Some(libc::EPERM)) =>
        {
            let plain_tmp = parent.join(format!("{name}.chelus-tmp-{nonce:x}"));
            write_and_replace(&plain_tmp, path, bytes, mode, parent)
        }
        Err(e) => Err(e),
    }
}

fn write_and_replace(
    tmp: &Path,
    dest: &Path,
    bytes: &[u8],
    mode: u32,
    parent: &Path,
) -> io::Result<()> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true).mode(mode);
    let mut file = opts.open(tmp)?;
    let res = (|| -> io::Result<()> {
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();
    drop(file);
    if let Err(e) = res {
        let _ = fs::remove_file(tmp);
        return Err(e);
    }
    if let Err(e) = fs::rename(tmp, dest) {
        let _ = fs::remove_file(tmp);
        return Err(e);
    }
    // Best-effort directory fsync for crash durability on flash storage.
    if let Ok(dir_file) = File::open(parent) {
        let _ = dir_file.sync_all();
    }
    Ok(())
}

pub fn atomic_write_str(
    path: &Path,
    text: &str,
    mode: u32,
    allow_non_hidden_fallback: bool,
) -> io::Result<()> {
    atomic_write_bytes(path, text.as_bytes(), mode, allow_non_hidden_fallback)
}

/// Exclusive POSIX flock RAII guard.
pub struct FileLock {
    _file: File,
}

impl FileLock {
    pub fn acquire(path: &Path) -> io::Result<Self> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .mode(0o600)
            .open(path)?;
        loop {
            let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) };
            if rc == 0 {
                return Ok(Self { _file: file });
            }
            let err = io::Error::last_os_error();
            if err.kind() != io::ErrorKind::Interrupted {
                return Err(err);
            }
        }
    }

    pub fn try_acquire(path: &Path) -> io::Result<Option<Self>> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .mode(0o600)
            .open(path)?;
        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if rc == 0 {
            return Ok(Some(Self { _file: file }));
        }
        let err = io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::EWOULDBLOCK) {
            return Ok(None);
        }
        Err(err)
    }

    pub fn is_locked(path: &Path) -> bool {
        let Ok(file) = OpenOptions::new().read(true).open(path) else {
            return false;
        };
        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if rc == 0 {
            let _ = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_UN) };
            false
        } else {
            io::Error::last_os_error().raw_os_error() == Some(libc::EWOULDBLOCK)
        }
    }
}

/// Resolve symlinks on the deepest existing ancestor and lexically normalize remaining
/// components without failing on nonexistent target files. Rejects embedded NUL bytes.
pub fn realpath_lexically(path: &Path) -> io::Result<PathBuf> {
    let raw = path.as_os_str().to_string_lossy();
    if raw.contains('\0') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "path contains NUL byte",
        ));
    }
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    let mut existing = abs.as_path();
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let base = loop {
        match fs::canonicalize(existing) {
            Ok(c) => break c,
            Err(_) => {
                if let Some(name) = existing.file_name() {
                    tail.push(name.to_os_string());
                    match existing.parent() {
                        Some(p) if p != existing => existing = p,
                        _ => break PathBuf::from("/"),
                    }
                } else {
                    break PathBuf::from("/");
                }
            }
        }
    };
    let mut out = base;
    for part in tail.into_iter().rev() {
        let p = Path::new(&part);
        for comp in p.components() {
            match comp {
                Component::CurDir => {}
                Component::ParentDir => {
                    out.pop();
                }
                Component::Normal(s) => out.push(s),
                _ => {}
            }
        }
    }
    Ok(normalize_lexical(&out))
}

pub fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(s) => out.push(s),
        }
    }
    if out.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        out
    }
}

/// Expand leading `~` or `~/...` using `$HOME`.
pub fn expand_user(raw: &str) -> PathBuf {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"));
    if raw == "~" {
        home
    } else if let Some(rest) = raw.strip_prefix("~/") {
        home.join(rest)
    } else {
        PathBuf::from(raw)
    }
}

/// Return true if `path` looks like Android shared storage (case-insensitive mount).
pub fn is_android_shared_storage(path: &Path) -> bool {
    let s = path.to_string_lossy();
    s.starts_with("/sdcard")
        || s.starts_with("/storage/emulated")
        || s.starts_with("/storage/self")
}

/// Return true if `child` is equal to or inside `parent`.
/// Uses case-insensitive matching on Android shared storage paths.
pub fn path_inside(child: &Path, parent: &Path) -> bool {
    if is_android_shared_storage(child) || is_android_shared_storage(parent) {
        let c = child.to_string_lossy().to_lowercase();
        let p = parent.to_string_lossy().to_lowercase();
        let p = p.trim_end_matches('/');
        if p.is_empty() {
            return c.starts_with('/');
        }
        c == p || c.starts_with(&format!("{p}/"))
    } else {
        child == parent || child.starts_with(parent)
    }
}

/// Read a file bounded to `max_bytes`, failing with InvalidData if exceeded.
pub fn read_file_bounded(path: &Path, max_bytes: usize) -> io::Result<Vec<u8>> {
    use std::io::Read;
    let file = File::open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} is not a regular file", path.display()),
        ));
    }
    if meta.len() > max_bytes as u64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "{} is too large ({} bytes, max {})",
                path.display(),
                meta.len(),
                max_bytes
            ),
        ));
    }
    let mut buf = Vec::with_capacity((meta.len() as usize).min(max_bytes));
    let mut take = file.take((max_bytes as u64) + 1);
    take.read_to_end(&mut buf)?;
    if buf.len() > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{} exceeds {} bytes", path.display(), max_bytes),
        ));
    }
    Ok(buf)
}

/// Read process start time (field 22 of `/proc/<pid>/stat`) on Linux to detect PID reuse.
pub fn proc_start_time(pid: u32) -> Option<u64> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rparen = stat.rfind(')')?;
    let rest = stat.get(rparen + 2..)?;
    let mut fields = rest.split_whitespace();
    // After `(comm) `, state is field 3 (index 0); starttime is field 22 (index 19).
    fields.nth(19)?.parse::<u64>().ok()
}

/// Check if a POSIX process is alive, optionally verifying its `/proc/<pid>/stat` start time.
pub fn pid_alive(pid: u32, expected_start: Option<u64>) -> bool {
    if pid == 0 {
        return false;
    }
    let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
    let exists = if rc == 0 {
        true
    } else {
        io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    };
    if !exists {
        return false;
    }
    if let Some(exp) = expected_start {
        if let Some(actual) = proc_start_time(pid) {
            return actual == exp;
        }
    }
    true
}
