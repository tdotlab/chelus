//! The Linux base: unpacking it on first run, checking it, and measuring space.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};

use serde_json::{json, Value};

use super::errors::{AppError, Reply};

/// Names of the packages the base came with, so that later ones can be told apart.
pub const BASE_LIST: &str = "etc/chelus-base.list";
const SPARE: u64 = 10 * 1024 * 1024;

pub fn prefix() -> Option<PathBuf> {
    std::env::var_os("PREFIX").filter(|p| !p.is_empty()).map(PathBuf::from)
}

fn existing(path: &Path) -> &Path {
    path.ancestors().find(|p| p.exists()).unwrap_or(Path::new("/"))
}

/// Free and total bytes of the file system a path is (or will be) on.
#[allow(clippy::unnecessary_cast)] // these fields are 32 bits wide on 32-bit phones
pub fn space(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(existing(path).as_os_str().as_bytes()).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return None;
    }
    let unit = st.f_frsize as u64;
    Some((st.f_bavail as u64 * unit, st.f_blocks as u64 * unit))
}

/// Bytes a folder takes on disk. Hard links count once, symlinks aren't followed, and anything
/// inside `skip` is left out.
pub fn size_of(path: &Path, skip: &[&Path]) -> u64 {
    let mut seen = HashSet::new();
    walkdir::WalkDir::new(path)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| !skip.contains(&e.path()))
        .filter_map(Result::ok)
        .filter_map(|e| e.metadata().ok())
        .filter(|m| m.nlink() < 2 || m.is_dir() || seen.insert((m.dev(), m.ino())))
        .map(|m| m.blocks() * 512)
        .sum()
}

pub fn check(prefix: &Path) -> Vec<String> {
    let mut bad = Vec::new();
    for rel in ["bin/sh", "bin/apt-get", "bin/dpkg", "var/lib/dpkg/status"] {
        // exists() follows links, so a link to nowhere counts as missing.
        if !prefix.join(rel).exists() {
            bad.push(format!("{rel} is missing"));
        }
    }
    bad
}

// ---- Reading a zip (stored and deflated entries, as Termux bootstraps have) ----

struct Entry {
    name: String,
    packed: u64,
    size: u64,
    crc: u32,
    method: u16,
    mode: u32,
    at: u64,
}

fn damaged(what: &str) -> AppError {
    AppError::new("base_damaged", format!("The packed Linux tools are damaged: {what}."))
}

fn io_err(what: &str, e: &io::Error) -> AppError {
    AppError::from_text(&format!("{what}: {e}"), "internal")
}

fn u16_at(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}

fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

fn directory(f: &mut File) -> Result<Vec<Entry>, AppError> {
    let cut = |_: io::Error| damaged("it ends too early");
    let len = f.seek(SeekFrom::End(0)).map_err(cut)?;
    let tail = len.min(65_557);
    f.seek(SeekFrom::End(-(tail as i64))).map_err(cut)?;
    let mut buf = vec![0u8; tail as usize];
    f.read_exact(&mut buf).map_err(cut)?;
    let end = (0..=buf.len().saturating_sub(22))
        .rev()
        .find(|&i| buf[i..].starts_with(b"PK\x05\x06") && buf.len() >= i + 22)
        .ok_or_else(|| damaged("it isn't a zip file"))?;
    let (count, size, at) = (u16_at(&buf, end + 10), u32_at(&buf, end + 12), u32_at(&buf, end + 16));
    if u64::from(size) + u64::from(at) > len {
        return Err(damaged("its table of contents is out of place"));
    }
    f.seek(SeekFrom::Start(u64::from(at))).map_err(cut)?;
    let mut dir = vec![0u8; size as usize];
    f.read_exact(&mut dir).map_err(cut)?;
    let mut out = Vec::with_capacity(count as usize);
    let mut i = 0usize;
    for _ in 0..count {
        if dir.len() < i + 46 || !dir[i..].starts_with(b"PK\x01\x02") {
            return Err(damaged("its table of contents is broken"));
        }
        let name_len = u16_at(&dir, i + 28) as usize;
        let next = i + 46 + name_len + u16_at(&dir, i + 30) as usize + u16_at(&dir, i + 32) as usize;
        if dir.len() < next {
            return Err(damaged("its table of contents is broken"));
        }
        out.push(Entry {
            name: String::from_utf8_lossy(&dir[i + 46..i + 46 + name_len]).into_owned(),
            method: u16_at(&dir, i + 10),
            crc: u32_at(&dir, i + 16),
            packed: u64::from(u32_at(&dir, i + 20)),
            size: u64::from(u32_at(&dir, i + 24)),
            mode: (u32_at(&dir, i + 38) >> 16) & 0o777,
            at: u64::from(u32_at(&dir, i + 42)),
        });
        i = next;
    }
    Ok(out)
}

/// A name from the archive as a path inside the target, or nothing if it points elsewhere.
fn inside(name: &str) -> Option<PathBuf> {
    let p = Path::new(name);
    let ok = !name.contains('\0')
        && p.components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
        && p.components().any(|c| matches!(c, Component::Normal(_)));
    ok.then(|| p.components().filter(|c| matches!(c, Component::Normal(_))).collect())
}

fn copy_entry(f: &mut File, e: &Entry, out: &mut dyn Write, on_bytes: &mut dyn FnMut(u64)) -> Result<(), AppError> {
    let mut head = [0u8; 30];
    f.seek(SeekFrom::Start(e.at))
        .and_then(|_| f.read_exact(&mut head))
        .map_err(|_| damaged("it ends too early"))?;
    if !head.starts_with(b"PK\x03\x04") {
        return Err(damaged("a file in it is out of place"));
    }
    let skip = i64::from(u16_at(&head, 26)) + i64::from(u16_at(&head, 28));
    f.seek(SeekFrom::Current(skip)).map_err(|_| damaged("it ends too early"))?;
    let raw = f.take(e.packed);
    let mut src: Box<dyn Read + '_> = match e.method {
        0 => Box::new(raw),
        8 => Box::new(flate2::read::DeflateDecoder::new(raw)),
        _ => return Err(damaged("it uses a packing Chelus can't read")),
    };
    let mut crc = flate2::Crc::new();
    let mut buf = [0u8; 32_768];
    let mut done = 0u64;
    loop {
        let n = src.read(&mut buf).map_err(|_| damaged(&format!("{} can't be unpacked", e.name)))?;
        if n == 0 {
            break;
        }
        done += n as u64;
        if done > e.size {
            break; // more than it promised
        }
        crc.update(&buf[..n]);
        out.write_all(&buf[..n]).map_err(|err| io_err("cannot write the Linux tools", &err))?;
        on_bytes(n as u64);
    }
    if done != e.size || crc.sum() != e.crc {
        return Err(damaged(&format!("{} doesn't match its checksum", e.name)));
    }
    Ok(())
}

fn must_run(rel: &Path) -> bool {
    ["bin", "libexec", "lib/apt/apt-helper", "lib/apt/methods", "lib/apt/solvers"]
        .iter()
        .any(|p| rel.starts_with(p))
}

/// Unpacks a Termux bootstrap zip beside `prefix` and swaps it in when it is complete.
pub fn unpack(archive: &Path, prefix: &Path, replace: bool, on_progress: &mut dyn FnMut(u64, u64)) -> Reply {
    if !prefix.is_absolute() || prefix.parent().is_none_or(|p| p == Path::new("/")) {
        return Err(AppError::bad("prefix must be a folder inside the app's own storage"));
    }
    if !replace && prefix.exists() && check(prefix).is_empty() {
        return Err(AppError::bad("The Linux tools are already unpacked."));
    }
    let mut f = File::open(archive)
        .map_err(|e| AppError::not_found(format!("cannot open {}: {e}", archive.display())))?;
    let entries = directory(&mut f)?;
    let total: u64 = entries.iter().map(|e| e.size).sum();
    if let Some((free, _)) = space(prefix) {
        if free < total + SPARE {
            return Err(AppError::new("phone_full", "There isn't enough room to unpack the Linux tools.")
                .with("needed", json!(total + SPARE))
                .with("free", json!(free)));
        }
    }
    let beside = |tag: &str| {
        let name = prefix.file_name().unwrap_or_default().to_string_lossy().into_owned();
        prefix.with_file_name(format!("{name}.{tag}"))
    };
    let (fresh, old) = (beside("unpacking"), beside("old"));
    let _ = fs::remove_dir_all(&fresh);
    let _ = fs::remove_dir_all(&old);
    let res = fill(&mut f, &entries, &fresh, total, on_progress);
    if let Err(e) = res {
        let _ = fs::remove_dir_all(&fresh);
        return Err(e);
    }
    let swap = |e: io::Error| io_err("cannot put the Linux tools in place", &e);
    if prefix.exists() {
        fs::rename(prefix, &old).map_err(swap)?;
    }
    if let Err(e) = fs::rename(&fresh, prefix) {
        let _ = fs::rename(&old, prefix);
        return Err(swap(e));
    }
    let _ = fs::remove_dir_all(&old);
    Ok(json!({ "bytes": total }))
}

fn fill(
    f: &mut File,
    entries: &[Entry],
    root: &Path,
    total: u64,
    on_progress: &mut dyn FnMut(u64, u64),
) -> Result<(), AppError> {
    let mk = |p: &Path| fs::create_dir_all(p).map_err(|e| io_err("cannot make a folder", &e));
    mk(root)?;
    let mut done = 0u64;
    let mut links = Vec::new();
    for e in entries {
        if e.name == "SYMLINKS.txt" {
            copy_entry(f, e, &mut links, &mut |n| done += n)?;
            continue;
        }
        let rel = inside(&e.name).ok_or_else(|| damaged("it names a file outside its folder"))?;
        let to = root.join(&rel);
        if e.name.ends_with('/') {
            mk(&to)?;
            continue;
        }
        if let Some(p) = to.parent() {
            mk(p)?;
        }
        let mode = match e.mode {
            0 if must_run(&rel) => 0o700,
            0 => 0o600,
            m => m | 0o600 | if must_run(&rel) { 0o100 } else { 0 },
        };
        let mut out = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&to)
            .map_err(|err| io_err(&format!("cannot write {}", e.name), &err))?;
        copy_entry(f, e, &mut out, &mut |n| {
            done += n;
            on_progress(done, total);
        })?;
    }
    // Links go in last, so no file can be written through one.
    for line in String::from_utf8_lossy(&links).lines().filter(|l| !l.trim().is_empty()) {
        let (target, name) = line.split_once('←').ok_or_else(|| damaged("its list of links is broken"))?;
        let rel = inside(name).ok_or_else(|| damaged("it names a link outside its folder"))?;
        let to = root.join(rel);
        if let Some(p) = to.parent() {
            mk(p)?;
        }
        std::os::unix::fs::symlink(target, &to)
            .map_err(|err| io_err(&format!("cannot make the link {name}"), &err))?;
    }
    mk(&root.join("tmp"))?;
    let status = fs::read_to_string(root.join("var/lib/dpkg/status")).unwrap_or_default();
    let names: Vec<String> = installed(&status).into_iter().map(|p| p.name).collect();
    if !names.is_empty() {
        mk(&root.join("etc"))?;
        fs::write(root.join(BASE_LIST), format!("{}\n", names.join("\n")))
            .map_err(|e| io_err("cannot write the package list", &e))?;
    }
    on_progress(total, total);
    Ok(())
}

// ---- What dpkg knows ----

#[derive(Debug, Clone)]
pub struct Package {
    pub name: String,
    pub version: String,
    /// Bytes on disk, by the package's own count.
    pub bytes: u64,
    /// Bytes to download; only known for packages that aren't installed yet.
    pub download: u64,
}

/// Reads package records as `dpkg/status` and `apt-cache show` print them.
pub fn records(text: &str) -> Vec<(Package, bool)> {
    let mut out = Vec::new();
    for block in text.split("\n\n") {
        let field = |k: &str| {
            block
                .lines()
                .find_map(|l| l.strip_prefix(k)?.strip_prefix(':'))
                .map(str::trim)
        };
        let Some(name) = field("Package") else {
            continue;
        };
        let num = |k: &str| field(k).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        let here = field("Status").is_some_and(|s| s.ends_with(" installed"));
        out.push((
            Package {
                name: name.to_string(),
                version: field("Version").unwrap_or("").to_string(),
                bytes: num("Installed-Size") * 1024,
                download: num("Size"),
            },
            here,
        ));
    }
    out
}

pub fn installed(status: &str) -> Vec<Package> {
    records(status).into_iter().filter(|(_, here)| *here).map(|(p, _)| p).collect()
}

/// Installed packages, split into those the base came with and those added since.
pub fn packages(prefix: &Path) -> (Vec<Package>, Vec<Package>) {
    let status = fs::read_to_string(prefix.join("var/lib/dpkg/status")).unwrap_or_default();
    let all = installed(&status);
    let Ok(list) = fs::read_to_string(prefix.join(BASE_LIST)) else {
        return (all, Vec::new());
    };
    let base: HashSet<&str> = list.lines().collect();
    all.into_iter().partition(|p| base.contains(p.name.as_str()))
}

pub fn view(p: &Package) -> Value {
    json!({ "name": p.name, "version": p.version, "download": p.download, "installed": p.bytes })
}
