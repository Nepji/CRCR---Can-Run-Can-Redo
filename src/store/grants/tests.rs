use super::*;
use crate::store::atomic::tests::{finish, mode, node, spawn, temp};
use crate::store::known;
use rustix::fs::FileType;
use std::ffi::OsString;
use std::fs;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::{MetadataExt, symlink};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The examples of ADR 3.2.
const ACCESS: &str = r#"# access.toml
schema = 1
[[grant]]
folder = "/home/ann/Sandboxes/Games/Old/100%25 games"   # resolved real path, %XX as above
id = "c41d9a7be0524f6f8a3b5c6d7e8f9012"      # label only
ino = "81724"
btime = "1798371113.004511200"
fsid = "9f3a1c5277e0b412"
flag = "allow-path"
path = "/home/ann/Music"                     # resolved real path
mode = "ro"                                  # or "rw"
"#;
const SANDBOXES: &str = "schema = 1\nroots = [\"/home/ann/Sandboxes/Games\"]\n";

#[test]
fn child() {
    let Ok(config) = std::env::var("STORE_GRANTS_CONFIG") else {
        return;
    };
    let config = PathBuf::from(config);
    let who = std::env::var("STORE_GRANTS_WHO").unwrap();
    for n in 0..25 {
        change_in(&config, |all| all.push(grant(&format!("/g/{who}-{n}")))).unwrap();
        let root = config.parent().unwrap().join(format!("{who}-{n}"));
        fs::create_dir_all(root.join(".crcr")).unwrap();
        known::add_in(&config, &root).unwrap();
    }
}

fn grant(folder: &str) -> Grant {
    Grant {
        folder: folder.into(),
        id: "0".repeat(32),
        ino: "1".into(),
        btime: "1.000000000".into(),
        fsid: String::new(),
        flag: "allow-path".into(),
        path: "/srv".into(),
        mode: Mode::Rw,
    }
}

fn put(config: &Path, name: &str, bytes: &[u8]) {
    fs::create_dir_all(config).unwrap();
    mode(config, 0o700);
    fs::write(config.join(name), bytes).unwrap();
    mode(&config.join(name), 0o600);
}

#[test]
fn only_what_may_be_written() {
    let mut ro = grant("/g/ro");
    ro.mode = Mode::Ro;
    let mut rw = grant("/g/rw");
    rw.path = "/srv/100%25/%FF".into();
    let want = OsString::from_vec(b"/srv/100%/\xff".to_vec());
    assert_eq!(writable(&[ro, rw]), [PathBuf::from(want)]);
}

#[test]
fn config_folder() {
    let home = || Some(PathBuf::from("/home/ann"));
    let folder = |xdg: Option<&str>, home| folder_in(xdg.map(Into::into), home);
    assert_eq!(folder(Some("/x"), home()), Some("/x/crcr".into()));
    for xdg in [None, Some(""), Some("relative")] {
        let want = Some("/home/ann/.config/crcr".into());
        assert_eq!(folder(xdg, home()), want);
        assert_eq!(folder(xdg, None), None);
        assert_eq!(folder(xdg, Some("relative".into())), None);
    }
}

#[test]
fn examples_and_new_files() {
    let dir = temp("grants-example");
    let config = dir.join("a/crcr");
    assert_eq!(load_in(&config).unwrap(), []);
    assert_eq!(known::load_in(&config).unwrap(), Vec::<PathBuf>::new());
    assert!(!dir.join("a").exists());
    change_in(&config, |all| all.push(grant("/g"))).unwrap();
    assert_eq!(load_in(&config).unwrap(), [grant("/g")]);
    for (path, want) in [(&config, 0o700), (&config.join("access.toml"), 0o600)] {
        assert_eq!(fs::metadata(path).unwrap().mode() & 0o7777, want);
    }
    change_in(&config, Vec::clear).unwrap();
    assert_eq!(load_in(&config).unwrap(), []);

    put(&config, "access.toml", ACCESS.as_bytes());
    let loaded = load_in(&config).unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(
        loaded[0].folder,
        "/home/ann/Sandboxes/Games/Old/100%25 games"
    );
    assert_eq!(
        (loaded[0].path.as_str(), loaded[0].mode),
        ("/home/ann/Music", Mode::Ro)
    );
    put(&config, "sandboxes.toml", SANDBOXES.as_bytes());
    let roots = known::load_in(&config).unwrap();
    assert_eq!(roots, [PathBuf::from("/home/ann/Sandboxes/Games")]);
}

#[test]
fn hostile_user_files() {
    type Plant<'a> = &'a dyn Fn(&Path, &str);
    let files = [("access.toml", ACCESS), ("sandboxes.toml", SANDBOXES)];
    for (file, good) in files {
        let real = temp(&format!("grants-real-{file}")).join("crcr");
        put(&real, file, good.as_bytes());
        let large = format!("{good}#{}", "x".repeat(1 << 20));
        let text = |t: String| move |p: &Path, _: &str| fs::write(p, &t).unwrap();
        let cases: &[(&str, Plant)] = &[
            ("link", &|p, f| symlink(real.join(f), p).unwrap()),
            ("dangling", &|p, _| symlink("nowhere", p).unwrap()),
            ("folder", &|p, _| fs::create_dir(p).unwrap()),
            ("fifo", &|p, _| node(p, FileType::Fifo)),
            ("socket", &|p, _| node(p, FileType::Socket)),
            ("mode620", &|p, _| {
                fs::write(p, good).unwrap();
                mode(p, 0o620);
            }),
            ("mode602", &|p, _| {
                fs::write(p, good).unwrap();
                mode(p, 0o602);
            }),
            ("large", &text(large)),
            ("empty", &text(String::new())),
            ("duplicate", &text(format!("schema = 1\n{good}"))),
            ("unknown", &text(format!("extra = 1\n{good}"))),
            ("newer", &text(good.replace("schema = 1", "schema = 2"))),
            ("zero", &text(good.replace("schema = 1", "schema = 0"))),
            ("negative", &text(good.replace("schema = 1", "schema = -1"))),
            (
                "textual",
                &text(good.replace("schema = 1", "schema = \"1\"")),
            ),
            ("unversioned", &text(good.replace("schema = 1", ""))),
            // The last key again, then a wrong type in place of the list.
            (
                "twice",
                &text(format!("{good}{}\n", good.lines().last().unwrap())),
            ),
            ("type", &text("schema = 1\ngrant = 1\nroots = 1\n".into())),
        ];
        for (name, plant) in cases {
            let config = temp(&format!("grants-{name}-{file}")).join("crcr");
            fs::create_dir(&config).unwrap();
            mode(&config, 0o700);
            plant(&config.join(file), file);
            refused(&config, file, name);
        }
        put(
            &temp(&format!("grants-utf8-{file}")).join("crcr"),
            file,
            good.as_bytes(),
        );
        let config = temp(&format!("grants-utf8-{file}")).join("crcr");
        put(&config, file, b"schema = 1\n#\xff\n");
        refused(&config, file, "not UTF-8");
        // The folder itself.
        put(&config, file, good.as_bytes());
        for bad in [0o702, 0o720] {
            mode(&config, bad);
            refused(&config, file, "open folder");
        }
        let linked = temp(&format!("grants-linked-{file}")).join("crcr");
        symlink(&real, &linked).unwrap();
        refused(&linked, file, "linked folder");
    }
}

fn refused(config: &Path, file: &str, name: &str) {
    let start = Instant::now();
    let errors = if file == "access.toml" {
        [
            load_in(config).unwrap_err(),
            change_in(config, |_| {}).unwrap_err(),
        ]
    } else {
        [
            known::load_in(config).unwrap_err(),
            known::add_in(config, Path::new("/r")).unwrap_err(),
        ]
    };
    assert!(start.elapsed() < Duration::from_secs(1), "{name}");
    for error in errors {
        assert_eq!(
            (error.code, error.kind),
            ("access_invalid", Kind::Refused),
            "{file} {name}"
        );
        let want = encode_path(&config.join(file));
        assert_eq!(error.args, [("file", want)], "{file} {name}");
        assert!(error.detail.is_some(), "{file} {name}");
    }
}

#[test]
fn bad_grants_and_roots() {
    let config = temp("grants-bad").join("crcr");
    put(&config, "access.toml", ACCESS.as_bytes());
    let change = |from: &str, to: &str| {
        assert!(ACCESS.contains(from), "{from}");
        ACCESS.replacen(from, to, 1)
    };
    let second = &ACCESS[ACCESS.find("[[grant]]").unwrap()..];
    let folder = "/home/ann/Sandboxes/Games/Old/100%25 games";
    let cases = [
        change(folder, "home/ann"),
        change(folder, "/"),
        change(folder, "/home/%41"),
        change("/home/ann/Music", "/home/ann/.."),
        change("/home/ann/Music", "/home//ann"),
        change("allow-path", "allow-mic"),
        change("\"ro\"", "\"RW\""),
        change("81724", "081724"),
        change("c41d9a7b", "C41D9A7B"),
        format!("{ACCESS}{second}"),
    ];
    for text in cases {
        put(&config, "access.toml", text.as_bytes());
        assert_eq!(
            load_in(&config).unwrap_err().code,
            "access_invalid",
            "{text}"
        );
    }
    put(&config, "access.toml", ACCESS.as_bytes());
    for edit in [
        (|all| all.push(all[0].clone())) as fn(&mut Vec<Grant>),
        |all| all[0].path = "relative".into(),
        |all| all[0].path = format!("/{}", "x".repeat(1 << 20)),
    ] {
        assert_eq!(change_in(&config, edit).unwrap_err().code, "access_invalid");
        assert_eq!(
            fs::read_to_string(config.join("access.toml")).unwrap(),
            ACCESS
        );
    }
    for root in ["relative", "/a/../b", "/", "/a/", ""] {
        let text = format!("schema = 1\nroots = [{root:?}]\n");
        put(&config, "sandboxes.toml", text.as_bytes());
        let error = known::load_in(&config).unwrap_err();
        assert_eq!(error.code, "access_invalid", "{root}");
    }
}

#[test]
fn two_processes_lose_nothing() {
    let dir = temp("grants-two");
    let config = dir.join("crcr");
    let _ = ["a", "b"]
        .map(|who| {
            spawn(
                "grants",
                &[
                    ("STORE_GRANTS_CONFIG", config.to_str().unwrap()),
                    ("STORE_GRANTS_WHO", who),
                ],
            )
        })
        .map(finish);
    assert_eq!(load_in(&config).unwrap().len(), 50);
    assert_eq!(known::load_in(&config).unwrap().len(), 50);
}

#[test]
fn only_a_newer_schema_is_newer() {
    let config = temp("grants-newer").join("crcr");
    for (text, expected) in [
        ("schema = 2", true),
        ("schema = 2\nnewer_key = 1", true),
        ("schema = 0", false),
        ("", false),
        ("schema =", false),
    ] {
        put(&config, "access.toml", text.as_bytes());
        put(&config, "sandboxes.toml", text.as_bytes());
        let access = load_in(&config).unwrap_err();
        let known = crate::store::known::load_in(&config).unwrap_err();
        assert_eq!([newer(&access), newer(&known)], [expected; 2], "{text}");
    }
}
