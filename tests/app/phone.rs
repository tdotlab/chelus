use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;

use serde_json::{json, Value};

use crate::harness::*;

// ---- The Linux base

struct Zip {
    raw: Vec<u8>,
    dir: Vec<u8>,
    n: u16,
}

impl Zip {
    fn new() -> Self {
        Self { raw: Vec::new(), dir: Vec::new(), n: 0 }
    }

    fn add(&mut self, name: &str, body: &[u8], deflate: bool) -> &mut Self {
        let mut crc = flate2::Crc::new();
        crc.update(body);
        let packed = if deflate {
            let mut e = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
            e.write_all(body).unwrap();
            e.finish().unwrap()
        } else {
            body.to_vec()
        };
        let at = self.raw.len() as u32;
        let mut common = Vec::new();
        for v in [20u16, 0, if deflate { 8 } else { 0 }, 0, 0] {
            common.extend(v.to_le_bytes());
        }
        for v in [crc.sum(), packed.len() as u32, body.len() as u32] {
            common.extend(v.to_le_bytes());
        }
        common.extend((name.len() as u16).to_le_bytes());
        common.extend(0u16.to_le_bytes());
        self.raw.extend(b"PK\x03\x04");
        self.raw.extend(&common);
        self.raw.extend(name.as_bytes());
        self.raw.extend(&packed);
        self.dir.extend(b"PK\x01\x02");
        self.dir.extend(20u16.to_le_bytes());
        self.dir.extend(&common);
        self.dir.extend([0u8; 10]);
        self.dir.extend(at.to_le_bytes());
        self.dir.extend(name.as_bytes());
        self.n += 1;
        self
    }

    fn bytes(&self) -> Vec<u8> {
        let mut out = self.raw.clone();
        out.extend(&self.dir);
        out.extend(b"PK\x05\x06\0\0\0\0");
        out.extend(self.n.to_le_bytes());
        out.extend(self.n.to_le_bytes());
        out.extend((self.dir.len() as u32).to_le_bytes());
        out.extend((self.raw.len() as u32).to_le_bytes());
        out.extend(0u16.to_le_bytes());
        out
    }
}

const STATUS: &str = "Package: bash\nStatus: install ok installed\nInstalled-Size: 1000\nVersion: 5.2\n\n\
Package: apt\nStatus: install ok installed\nInstalled-Size: 2000\nVersion: 2.8\n";

fn bootstrap() -> Zip {
    let mut z = Zip::new();
    z.add("bin/", b"", false)
        .add("bin/bash", b"#!/bin/sh\necho base\n", true)
        .add("bin/dpkg", b"#!/bin/sh\n", false)
        .add("bin/apt-get", b"#!/bin/sh\n", true)
        .add("etc/motd", &vec![b'a'; 100_000], true)
        .add("var/lib/dpkg/status", STATUS.as_bytes(), true)
        .add("SYMLINKS.txt", "bash←./bin/sh\n../bash←libexec/link\n".as_bytes(), true);
    z
}

#[test]
fn the_base_is_unpacked_before_anything_else_exists() {
    let phone = Phone::new();
    let (zip, prefix) = (phone.path("bootstrap.zip"), phone.path("usr"));
    fs::write(&zip, bootstrap().bytes()).unwrap();
    let mut c = phone.wake(&[]);
    let p = json!({ "archive": zip, "prefix": prefix });
    let bad = c.ok("base.check", json!({ "prefix": prefix }));
    assert_eq!((bad["ok"].as_bool(), bad["problems"].as_array().unwrap().len()), (Some(false), 4));
    let done = c.ok("base.unpack", p.clone());
    let last = c.events("base.progress").last().unwrap().clone();
    assert_eq!((last["done"].clone(), last["total"].clone()), (done["bytes"].clone(), done["bytes"].clone()));
    assert_eq!(c.ok("base.check", json!({ "prefix": prefix })), json!({ "ok": true, "problems": [] }));
    assert_eq!(fs::read_link(prefix.join("bin/sh")).unwrap().to_str(), Some("bash"));
    let mode = |f: &str| fs::metadata(prefix.join(f)).unwrap().permissions().mode() & 0o777;
    assert_eq!((mode("bin/bash"), mode("etc/motd")), (0o700, 0o600));
    assert_eq!(fs::read_to_string(prefix.join("etc/chelus-base.list")).unwrap(), "bash\napt\n");
    let out = std::process::Command::new(prefix.join("bin/sh")).output().unwrap();
    assert_eq!(out.stdout, b"base\n");
    // A healthy base isn't replaced by accident, only when asked to.
    fs::write(prefix.join("mine"), "x").unwrap();
    assert_eq!(c.fails("base.unpack", p.clone()), "bad_request");
    let mut again = p;
    again["replace"] = json!(true);
    c.ok("base.unpack", again);
    assert!(!prefix.join("mine").exists());
    assert!(!phone.path("usr.old").exists() && !phone.path("usr.unpacking").exists());
}

#[test]
fn a_damaged_or_hostile_base_leaves_nothing_behind() {
    let phone = Phone::new();
    let zip = phone.path("b.zip");
    let mut cut = bootstrap().bytes();
    cut.truncate(300);
    let mut flipped = bootstrap().bytes();
    let at = flipped.windows(4).position(|w| w == b"#!/b").unwrap();
    flipped[at] = b'?';
    let mut cases = vec![cut, flipped, b"not a zip at all".to_vec()];
    for name in ["../escape", "/etc/escape", "a/../../escape"] {
        cases.push(bootstrap().add(name, b"x", false).bytes());
    }
    let mut link = Zip::new();
    link.add("a", b"x", false).add("SYMLINKS.txt", "x←../../escape".as_bytes(), false);
    cases.push(link.bytes());
    // A link that a later file would be written through.
    let mut through = Zip::new();
    through.add("SYMLINKS.txt", "/tmp←out".as_bytes(), false).add("out/escape", b"x", false);
    let mut c = phone.wake(&[]);
    for (i, body) in cases.iter().enumerate() {
        fs::write(&zip, body).unwrap();
        let prefix = phone.path(&format!("in/{i}/usr"));
        assert_eq!(c.fails("base.unpack", json!({ "archive": zip, "prefix": prefix })), "base_damaged", "case {i}");
        assert!(!prefix.exists());
        assert!(!prefix.with_file_name("usr.unpacking").exists());
    }
    fs::write(&zip, through.bytes()).unwrap();
    let _ = c.call("base.unpack", json!({ "archive": zip, "prefix": phone.path("in/t/usr") }));
    assert!(!std::path::Path::new("/tmp/escape").exists());
    for f in ["escape", "in/escape", "in/3/escape"] {
        assert!(!phone.path(f).exists());
    }
    assert_eq!(c.fails("base.unpack", json!({ "archive": "/no/such.zip", "prefix": phone.path("usr") })), "not_found");
    assert_eq!(c.fails("base.unpack", json!({ "archive": zip, "prefix": "relative" })), "bad_request");
}

// ---- Packages, with an apt that plays a part

const APT: &str = r#"#!/bin/sh
cd "$PREFIX"
echo "$0 $*" >> apt.log
for last; do :; done
case " $* " in
  *" update "*) mkdir -p var/lib/apt/lists; echo x > var/lib/apt/lists/repo_Packages; exit 0;;
  *" -s "*" install "*)
    [ "$last" = nothere ] && { echo "E: Unable to locate package nothere" >&2; exit 100; }
    echo "NOTE: This is only a simulation!"
    echo "Inst libffi (3.4.6 repo [aarch64])"
    [ -f more ] && echo "Inst openssl (3.3 repo [aarch64])"
    echo "Inst $last (3.13.1 repo [aarch64])"
    echo "Conf $last (3.13.1 repo [aarch64])"; exit 0;;
  *" -s "*"remove "*)
    [ "$last" = absent ] && { echo "Package 'absent' is not installed, so not removed"; exit 0; }
    [ "$last" = bash ] && { echo "Remv bash [5.2]"; exit 0; }
    case " $* " in *" --auto-remove "*) echo "Remv libffi [3.4.6]";; esac
    echo "Remv $last [3.13.1]"; exit 0;;
  *" install "*)
    [ -f nospace ] && { echo "E: You don't have enough free space in var/cache/apt/archives/." >&2; exit 100; }
    echo "Get:1 repo libffi"; sleep 0.2; echo "Setting up $last ..."
    printf '\nPackage: libffi\nStatus: install ok installed\nInstalled-Size: 2048\nVersion: 3.4.6\n\nPackage: %s\nStatus: install ok installed\nInstalled-Size: 45056\nVersion: 3.13.1\n' "$last" >> var/lib/dpkg/status
    exit 0;;
  *" remove "*) echo "Removing $last"; exit 0;;
esac
"#;

const APT_CACHE: &str = r#"#!/bin/sh
printf 'Package: python\nVersion: 3.13.1\nInstalled-Size: 45056\nSize: 8912896\n\nPackage: libffi\nVersion: 3.4.6\nInstalled-Size: 2048\nSize: 524288\n\nPackage: openssl\nVersion: 3.3\nInstalled-Size: 1024\nSize: 1000\n\n'
"#;

fn with_base(phone: &Phone) -> std::path::PathBuf {
    let prefix = phone.path("usr");
    let status = prefix.join("var/lib/dpkg/status");
    fs::create_dir_all(status.parent().unwrap()).unwrap();
    fs::create_dir_all(prefix.join("bin")).unwrap();
    fs::create_dir_all(prefix.join("etc")).unwrap();
    fs::write(&status, STATUS).unwrap();
    fs::write(prefix.join("etc/chelus-base.list"), "bash\napt\n").unwrap();
    for (name, text) in [("apt-get", APT), ("apt-cache", APT_CACHE)] {
        let f = prefix.join("bin").join(name);
        fs::write(&f, text).unwrap();
        fs::set_permissions(&f, fs::Permissions::from_mode(0o755)).unwrap();
    }
    prefix
}

#[test]
fn a_package_shows_its_cost_first_and_installs_only_what_was_shown() {
    let phone = Phone::new();
    let prefix = with_base(&phone);
    let mut c = phone.wake(&[("PREFIX", prefix.to_str().unwrap())]);
    c.ok("hello", json!({ "protocol": 1 }));
    let ask = json!({ "action": "install", "names": ["python"] });
    let plan = c.ok("package.plan", ask.clone());
    assert_eq!((plan["download"].as_i64(), plan["installed"].as_i64()), (Some(9_437_184), Some(48_234_496)));
    assert_eq!((plan["fits"].as_bool(), plan["lean"].as_bool()), (Some(true), Some(true)));
    let names: Vec<&Value> = plan["adds"].as_array().unwrap().iter().map(|a| &a["name"]).collect();
    assert_eq!(names, ["libffi", "python"]);
    assert_eq!(plan["free"].as_i64().unwrap() - plan["free_after"].as_i64().unwrap(), 48_234_496);
    let log = || fs::read_to_string(prefix.join("apt.log")).unwrap();
    assert!(log().contains("--no-install-recommends"));
    assert!(log().lines().all(|l| l.contains(" -s ") || l.contains(" update")), "a plan installs nothing");
    assert!(c.ok("package.list", json!({}))["packages"].as_array().unwrap().is_empty());

    // The repository changed between looking and tapping.
    fs::write(prefix.join("more"), "").unwrap();
    let e = c.call("package.apply", json!({ "plan": plan["plan"] })).unwrap_err();
    assert_eq!(e["type"], "plan_changed");
    assert_eq!(e["plan"]["adds"].as_array().unwrap().len(), 3);
    assert!(c.ok("package.list", json!({}))["packages"].as_array().unwrap().is_empty());
    let id = e["plan"]["plan"].clone();
    let (a, b) = (c.ask("package.apply", json!({ "plan": id })), c.ask("package.apply", json!({ "plan": id })));
    let (a, b) = (c.answer(a), c.answer(b));
    assert_eq!([&a, &b].iter().filter(|r| r.is_ok()).count(), 1, "a double tap installs once: {a:?} {b:?}");
    let said: String = c.events("package.output").iter().map(|e| e["text"].as_str().unwrap().to_string()).collect();
    assert!(said.contains("Setting up python"));
    let list = c.ok("package.list", json!({}))["packages"].clone();
    assert_eq!(list.as_array().unwrap().len(), 2);

    // Removing takes what came along with it, but never the base.
    let plan = c.ok("package.plan", json!({ "action": "remove", "names": ["python"] }));
    assert_eq!((plan["installed"].as_i64(), plan["removes"].as_array().unwrap().len()), (Some(-48_234_496), 2));
    assert_eq!(c.fails("package.plan", json!({ "action": "remove", "names": ["bash"] })), "bad_request");
    assert_eq!(c.fails("package.plan", json!({ "action": "remove", "names": ["absent"] })), "not_found");
    assert_eq!(c.fails("package.plan", json!({ "names": ["nothere"] })), "not_found");
    for bad in ["-oDebug=1", "a b", "$(id)", "", "../x", "python=1"] {
        assert_eq!(c.fails("package.plan", json!({ "names": [bad] })), "bad_request", "{bad}");
    }
    fs::write(prefix.join("nospace"), "").unwrap();
    let plan = c.ok("package.plan", ask);
    assert_eq!(c.fails("package.apply", json!({ "plan": plan["plan"] })), "phone_full");
}

#[test]
fn storage_is_counted_by_layer_and_downloads_can_go() {
    let phone = Phone::new();
    let prefix = with_base(&phone);
    let archives = prefix.join("var/cache/apt/archives");
    fs::create_dir_all(archives.join("partial")).unwrap();
    fs::write(archives.join("a.deb"), vec![1u8; 300_000]).unwrap();
    fs::write(phone.path("home/film.mp4"), vec![1u8; 500_000]).unwrap();
    let mut c = phone.wake(&[("PREFIX", prefix.to_str().unwrap())]);
    c.ok("hello", json!({ "protocol": 1 }));
    let sizes = c.ok("storage.sizes", json!({ "app": 12345 }));
    let of = |v: &Value, id: &str| {
        v["layers"].as_array().unwrap().iter().find(|l| l["id"] == id).unwrap()["bytes"].as_i64().unwrap()
    };
    let ids: Vec<&Value> = sizes["layers"].as_array().unwrap().iter().map(|l| &l["id"]).collect();
    assert_eq!(ids, ["downloads", "packages", "base", "app", "yours"]);
    assert!(of(&sizes, "downloads") >= 300_000);
    assert_eq!((of(&sizes, "app"), of(&sizes, "packages")), (12345, 0));
    assert!(of(&sizes, "yours") > 0 && of(&sizes, "base") > 0);
    assert!((500_000..600_000).contains(&sizes["home_files"].as_i64().unwrap()), "{sizes}");
    assert!(sizes["free"].as_u64().unwrap() > 0 && sizes["total"].as_u64() >= sizes["free"].as_u64());
    assert!(c.ok("storage.clear", json!({ "what": "downloads" }))["freed"].as_i64().unwrap() >= 300_000);
    assert!(!archives.join("a.deb").exists() && archives.join("partial").is_dir());
    assert_eq!(c.fails("storage.clear", json!({ "what": "everything" })), "bad_request");
    assert!(phone.path("home/film.mp4").exists());
}

#[test]
fn without_a_base_packages_are_unsupported() {
    let phone = Phone::new();
    let mut c = phone.hello();
    assert_eq!(c.fails("package.plan", json!({ "names": ["python"] })), "unsupported");
    assert_eq!(c.fails("package.list", json!({})), "unsupported");
    c.ok("storage.sizes", json!({}));
}

#[test]
fn the_battery_comes_from_the_app() {
    let mock = Mock::new(|r, n| {
        if n == 0 {
            call(&[("battery_status", json!({}))])
        } else {
            say(&[&r.tool_results()[0]])
        }
    });
    let phone = Phone::with(&mock, "");
    let mut c = phone.hello();
    c.ok("device.battery", json!({ "percent": 81, "charging": false, "temperature": 29.5 }));
    let s = c.session();
    let reply: Value = serde_json::from_str(c.talk(s, "Battery?")["reply"].as_str().unwrap()).unwrap();
    assert_eq!((reply["percentage"].as_f64(), reply["status"].as_str()), (Some(81.0), Some("DISCHARGING")));
}
