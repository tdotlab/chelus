//! What Chelus runs on, as far as a few files say: for the system prompt, and for the battery.

use std::fs;
use std::path::Path;

use serde_json::{json, Map, Value};

/// The first line of a file, short and printable: these texts end up in the prompt.
fn line(path: &Path) -> Option<String> {
    let raw = crate::fs_util::read_file_bounded(path, 64 * 1024).ok()?;
    let text = String::from_utf8_lossy(&raw);
    let first = text.lines().next()?;
    let clean: String = first.chars().filter(|c| !c.is_control()).take(80).collect();
    let clean = clean.trim();
    (!clean.is_empty()).then(|| clean.to_string())
}

fn os_name(root: &Path) -> Option<String> {
    let raw = crate::fs_util::read_file_bounded(&root.join("etc/os-release"), 64 * 1024).ok()?;
    let text = String::from_utf8_lossy(&raw);
    let name = text.lines().find_map(|l| l.strip_prefix("PRETTY_NAME="))?;
    let clean: String = name.chars().filter(|c| !c.is_control() && *c != '"').take(80).collect();
    (!clean.trim().is_empty()).then(|| clean.trim().to_string())
}

/// Finishes the sentence "You ...".
fn place_in(root: &Path, in_app: bool, termux: bool) -> String {
    if in_app {
        return "live in the Chelus app on an Android device, on a small Linux base where pkg and apt work".to_string();
    }
    if termux {
        return "run inside Termux on an Android device, where pkg installs packages".to_string();
    }
    if root.join("system/build.prop").exists() {
        return "run on an Android device, outside Termux".to_string();
    }
    if let Some(firmware) = line(&root.join("etc/prettyversion.txt")) {
        return format!("run on a Kindle e-reader ({firmware}), a small Linux system without a package manager");
    }
    let os = os_name(root);
    match (line(&root.join("proc/device-tree/model")), os) {
        (Some(board), Some(os)) => format!("run on a {board} with {os}"),
        (Some(board), None) => format!("run on a {board}, a small Linux system"),
        (None, Some(os)) => format!("run on a computer with {os}"),
        (None, None) => format!("run on a {} system", std::env::consts::OS),
    }
}

pub fn place(in_app: bool) -> String {
    let set = |name: &str, holds: &str| std::env::var(name).is_ok_and(|v| v.contains(holds));
    let termux = set("TERMUX_VERSION", "") || set("PREFIX", "com.termux");
    let mut place = place_in(Path::new("/"), in_app, termux);
    if unsafe { libc::geteuid() } == 0 {
        place.push_str(". You are root here, so a command can change or break anything");
    }
    place
}

/// The battery as Linux itself reports it, in the words Termux uses. None without a battery.
pub fn battery(supplies: &Path) -> Option<Value> {
    let mut dirs: Vec<_> = fs::read_dir(supplies).ok()?.flatten().map(|e| e.path()).collect();
    dirs.sort();
    dirs.iter().find_map(|d| {
        if line(&d.join("type")).as_deref() != Some("Battery") || line(&d.join("scope")).as_deref() == Some("Device") {
            return None; // Not a battery, or that of a mouse.
        }
        let percent: i64 = line(&d.join("capacity"))?.parse().ok()?;
        let mut v = Map::new();
        v.insert("percentage".to_string(), json!(percent));
        for (file, name) in [("status", "status"), ("health", "health")] {
            if let Some(s) = line(&d.join(file)) {
                v.insert(name.to_string(), json!(s.to_uppercase().replace(' ', "_")));
            }
        }
        if let Some(t) = line(&d.join("temp")).and_then(|t| t.parse::<f64>().ok()) {
            v.insert("temperature".to_string(), json!(t / 10.0));
        }
        Some(Value::Object(v))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn put(root: &Path, file: &str, text: &str) {
        let p = root.join(file);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    #[test]
    fn the_place_is_what_the_files_say() {
        let t = TempDir::new().unwrap();
        let r = t.path();
        assert_eq!(place_in(r, false, false), format!("run on a {} system", std::env::consts::OS));
        put(r, "etc/os-release", "ID=debian\nPRETTY_NAME=\"Debian GNU/Linux 12 (bookworm)\"\n");
        assert_eq!(place_in(r, false, false), "run on a computer with Debian GNU/Linux 12 (bookworm)");
        put(r, "proc/device-tree/model", "Raspberry Pi Zero W Rev 1.1\0");
        assert_eq!(place_in(r, false, false), "run on a Raspberry Pi Zero W Rev 1.1 with Debian GNU/Linux 12 (bookworm)");
        put(r, "etc/prettyversion.txt", "Kindle 5.16.2\u{1b}[31m\nmore\n");
        let kindle = place_in(r, false, false);
        assert!(kindle.contains("Kindle e-reader (Kindle 5.16.2[31m)"), "{kindle}");
        assert!(place_in(r, false, true).contains("Termux"));
        assert!(place_in(r, true, true).contains("Chelus app"));
        put(r, "system/build.prop", "");
        assert!(place_in(r, false, false).contains("Android"));
    }

    #[test]
    fn the_battery_is_read_where_linux_keeps_it() {
        let t = TempDir::new().unwrap();
        let r = t.path();
        assert_eq!(battery(&r.join("nowhere")), None);
        put(r, "ac/type", "Mains\n");
        put(r, "hidpp/type", "Battery\n");
        put(r, "hidpp/scope", "Device\n");
        put(r, "hidpp/capacity", "5\n");
        assert_eq!(battery(r), None);
        put(r, "main_bat/type", "Battery\n");
        put(r, "main_bat/capacity", "81\n");
        put(r, "main_bat/status", "Not charging\n");
        put(r, "main_bat/temp", "253\n");
        assert_eq!(battery(r), Some(json!({ "percentage": 81, "status": "NOT_CHARGING", "temperature": 25.3 })));
    }
}
