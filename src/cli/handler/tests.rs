//! U1-U7. Folders are arguments: nothing here reads or writes the user's own.
use super::entry::program;
use super::*;
use crate::store::grants::Mode;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{PermissionsExt, symlink};

/// A `.desktop` file of another program that is there.
const OTHER_ENTRY: &[u8] = b"[Desktop Entry]\nExec=sh %f\n";

const KINDS: [&str; 2] = ["application/x-msi", "application/x-bat"];

fn on_of(old: &[u8]) -> Vec<u8> {
    lists::edit(old, &KINDS, true, true)
}

fn off_of(old: &[u8]) -> Vec<u8> {
    lists::edit(old, &KINDS, false, true)
}

struct Dir(PathBuf);

impl Dir {
    fn new() -> Dir {
        let id = crate::store::atomic::random().unwrap();
        let path = std::env::temp_dir().join(format!("crcr-handler-{id}"));
        fs::create_dir(&path).unwrap();
        Dir(fs::canonicalize(path).unwrap())
    }

    fn write(&self, path: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        path
    }

    fn places(&self) -> Places {
        Places {
            config: self.0.join("config"),
            data: self.0.join("data"),
            config_dirs: vec![],
            data_dirs: vec![self.0.join("system")],
            desktops: vec!["kde".into()],
            bin_dirs: vec!["/usr/bin".into()],
        }
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn on_then_off_gives_the_same_bytes() {
    let cases: [&[u8]; 11] = [
        b"",
        b"[Added Associations]\nfoo/bar=a.desktop;\n",
        b"[Default Applications]\nfoo/bar=a.desktop",
        b"# c\n[Default Applications]\n# application/x-msi=no\nfoo/bar=a.desktop\n\n[X]\nk=v\n",
        b"[Default Applications]\r\napplication/x-msi=a.desktop;\r\n",
        b"[Default Applications]\nfoo/bar=a\n[X]\n[Default Applications]\napplication/x-bat=b.desktop\n",
        b"[Default Applications]\n application/x-msi = a.desktop;b.desktop;\n",
        b"\xff\n[Default Applications]\napplication/x-msi=\xfe.desktop\n",
        b"no group",
        b"[Default Applications]\napplication/x-msi=\nfoo/bar=a\n",
        b"[Default Applications]\r\napplication/x-msi = \r\n",
    ];
    for old in cases {
        let on = on_of(old);
        let shown = String::from_utf8_lossy(&on);
        for kind in KINDS {
            assert!(shown.contains(kind), "{shown}");
        }
        assert_eq!(off_of(&on), old, "{shown:?}");
    }
    let on = on_of(b"[Default Applications]\napplication/x-msi=a.desktop;\n");
    let line = b"application/x-msi=crcr-exe.desktop;a.desktop;\n";
    assert!(on.windows(line.len()).any(|w| w == line));
}

#[test]
fn twice_is_once_and_a_later_choice_stays() {
    let old = b"[Default Applications]\napplication/x-msi=a.desktop;crcr-exe.desktop;\n";
    let on = on_of(old);
    assert_eq!(on_of(&on), on);
    assert!(String::from_utf8_lossy(&on).contains("x-msi=crcr-exe.desktop;a.desktop;\n"));
    let chosen = b"[Default Applications]\napplication/x-msi=new.desktop;crcr-exe.desktop;\n\
        [Added Associations]\nfoo/bar=crcr-exe.desktop;x.desktop;\n\
        [Removed Associations]\nfoo/bar=crcr-exe.desktop;\n";
    let off = "[Default Applications]\napplication/x-msi=new.desktop;\n\
        [Added Associations]\nfoo/bar=x.desktop;\n[Removed Associations]\n";
    assert_eq!(String::from_utf8_lossy(&off_of(chosen)), off);
}

#[test]
fn a_desktop_file_gets_no_new_lines() {
    let old = b"[Default Applications]\napplication/x-msi=a.desktop\n";
    let on = lists::edit(old, &KINDS, true, false);
    let want = b"[Default Applications]\napplication/x-msi=crcr-exe.desktop;a.desktop\n";
    assert_eq!(on, want);
}

#[test]
fn lists_on_disk() {
    let dir = Dir::new();
    let write = |path: &Path| match lists::prepare(path, on_of)? {
        Some(change) => change.write(),
        None => Ok(()),
    };
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let target = dir.write("dots/list", b"");
    for bits in [0o644, 0o600] {
        fs::write(&target, "").unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(bits)).unwrap();
        let link = dir.0.join("link");
        let _ = fs::remove_file(&link);
        symlink(&target, &link).unwrap();
        write(&link).unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert!(!fs::read(&target).unwrap().is_empty());
        assert_eq!(mode(&target), bits);
    }
    let missing = dir.0.join("new/mimeapps.list");
    write(&missing).unwrap();
    assert_eq!(mode(&missing), 0o600);

    let dangling = dir.0.join("dangling");
    symlink("nowhere", &dangling).unwrap();
    let fifo = dir.0.join("fifo");
    let owner = rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR;
    let kind = rustix::fs::FileType::Fifo;
    rustix::fs::mknodat(rustix::fs::CWD, &fifo, kind, owner, 0).unwrap();
    let large = dir.write("large", &vec![b'#'; (1 << 20) + 1]);
    let locked = dir.write("locked", b"");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o400)).unwrap();
    for path in [dangling, fifo, large, locked, dir.0.join("dots")] {
        assert_eq!(write(&path).unwrap_err().code, "io_failed", "{path:?}");
    }

    let raced = dir.write("raced", b"");
    let change = lists::prepare(&raced, on_of).unwrap().unwrap();
    fs::write(&raced, "[X]\n").unwrap();
    assert_eq!(change.write().unwrap_err().code, "io_failed");
    assert_eq!(fs::read(&raced).unwrap(), b"[X]\n");
    let left = fs::read_dir(&dir.0).unwrap().flatten();
    assert!(
        !left
            .into_iter()
            .any(|e| e.file_name().as_bytes().starts_with(b".crcr"))
    );
}

#[test]
fn what_touches_a_sandbox() {
    let dir = Dir::new();
    let at = |path: &str| dir.0.join(path);
    dir.write("box/.crcr/tags.toml", b"broken");
    dir.write("box/a.exe", b"");
    dir.write("box/.crcr/prefix/p.exe", b"");
    dir.write("odd/.crcr", b"");
    dir.write("odd/a.exe", b"");
    dir.write("out/b.exe", b"");
    fs::create_dir(at("box/sub")).unwrap();
    symlink(at("box/a.exe"), at("out/in.exe")).unwrap();
    symlink(at("out/b.exe"), at("box/out.exe")).unwrap();
    symlink(at("out"), at("box/folder")).unwrap();
    symlink(at("out/loop"), at("out/loop")).unwrap();
    for path in [
        "box/a.exe",
        "odd/a.exe",
        "box/.crcr/prefix/p.exe",
        "out/in.exe",
        "box/out.exe",
        "box/folder/b.exe",
        "box/sub/../../out/b.exe",
        "out/loop",
    ] {
        assert!(touches(&at(path), Ok(vec![])), "{path}");
    }
    assert!(!touches(&at("out/b.exe"), Ok(vec![])));
    assert!(!touches(&at("out/none.exe"), Ok(vec![])));
}

fn grant(path: &Path, mode: Mode) -> Grant {
    Grant {
        folder: "/box".into(),
        id: "0".repeat(32),
        ino: "1".into(),
        btime: "1.000000000".into(),
        fsid: String::new(),
        flag: "allow-path".into(),
        path: encode_path(path),
        mode,
    }
}

#[test]
fn what_a_sandbox_may_write() {
    let dir = Dir::new();
    let at = |path: &str| dir.0.join(path);
    for path in [
        "shared/a.exe",
        "shared/sub/a.exe",
        "one/s.exe",
        "one/t.exe",
        "out/b.exe",
        "out/h.exe",
        "shared2/a.exe",
        "music/a.exe",
        "moved/m.exe",
        "par/x.exe",
    ] {
        dir.write(path, b"");
    }
    fs::create_dir(at("par/shared")).unwrap();
    fs::hard_link(at("out/h.exe"), at("shared/h.exe")).unwrap();
    symlink(at("shared/a.exe"), at("out/in.exe")).unwrap();
    symlink(at("out/b.exe"), at("shared/out.exe")).unwrap();
    symlink(at("out"), at("shared/dir")).unwrap();
    symlink(at("moved"), at("was")).unwrap();
    let grants = || {
        let rw = ["shared", "one/s.exe", "was", "par/shared"];
        let mut all: Vec<Grant> = rw.map(|p| grant(&at(p), Mode::Rw)).into();
        all.push(grant(&at("music"), Mode::Ro));
        Ok(all)
    };
    for path in [
        "shared/a.exe",
        "shared/sub/a.exe",
        "one/s.exe",
        "out/in.exe",
        "shared/out.exe",
        "shared/dir/b.exe",
        "was/m.exe",
        "moved/m.exe",
        "out/h.exe",
        "par/shared/../x.exe",
    ] {
        assert!(touches(&at(path), grants()), "{path}");
    }
    for path in [
        "out/b.exe",
        "shared2/a.exe",
        "one/t.exe",
        "music/a.exe",
        "par/x.exe",
    ] {
        assert!(!touches(&at(path), grants()), "{path}");
    }
    // A second name counts only while some folder can be written.
    for targets in [vec![], vec![grant(&at("gone"), Mode::Rw)]] {
        assert!(!touches(&at("out/h.exe"), Ok(targets)));
    }
    let broken = Error::new(Kind::Refused, "access_invalid", vec![]);
    assert!(touches(&at("out/b.exe"), Err(broken)));
}

#[test]
fn exec_line() {
    for path in [r#"/a b/"q"/$x/`y`/\z/pc%t/crcr"#, "/usr/bin/crcr"] {
        let text = desktop(Path::new(path)).unwrap();
        assert_eq!(program(text.as_bytes()), Some(path.into()), "{text}");
    }
    let text = desktop(Path::new(r#"/"$\%/crcr"#)).unwrap();
    let line = r#"Exec=/usr/bin/env "/\\"\\$\\\\%%/crcr" run --from-handler %f"#;
    assert!(text.lines().any(|l| l == line), "{text}");
    let bytes = std::ffi::OsStr::from_bytes(b"/\xff/crcr");
    for path in [
        Path::new("/a\nb"),
        Path::new("/a\u{202e}b"),
        Path::new("/a=b"),
        bytes.as_ref(),
    ] {
        assert_eq!(
            desktop(path).unwrap_err().code,
            "target_forbidden",
            "{path:?}"
        );
    }
}

#[test]
fn kinds_and_names() {
    let dir = Dir::new();
    let mut handler = Handler {
        schema: 1,
        ..Handler::default()
    };
    for (kind, name) in [
        (EXE[0], "exe.desktop"),
        ("application/x-msi", "msi.desktop"),
        ("application/bat", "bat.desktop"),
        ("application/x-win-lnk", "lnk.desktop"),
        ("application/x-mswinurl", "url.desktop"),
    ] {
        handler.previous.insert(kind.into(), name.into());
        dir.write(&format!("system/applications/{name}"), OTHER_ENTRY);
    }
    let places = dir.places();
    record::save(&places.crcr(), handler.clone()).unwrap();
    for (file, name) in [
        ("A.EXE", "exe"),
        ("a.msi", "msi"),
        ("a.bat", "bat"),
        ("a.lnk", "lnk"),
        ("a.url", "url"),
        ("a.scr", "exe"),
        ("a", "exe"),
    ] {
        let found = earlier(&places, Path::new(file)).unwrap();
        assert!(
            found.ends_with(format!("{name}.desktop")),
            "{file}: {found:?}"
        );
    }
    for name in [ENTRY, "../a.desktop", "a\n.desktop", "a.sh"] {
        handler.previous.insert(EXE[0].into(), name.into());
        let refused = record::save(&places.crcr(), handler.clone());
        assert_eq!(refused.unwrap_err().code, "io_failed", "{name:?}");
    }
}

#[test]
fn on_off_and_state() {
    let dir = Dir::new();
    let places = dir.places();
    let program = dir.write("bin/crcr", b"");
    assert_eq!(on(&places, &program).err().unwrap().code, "not_found");
    dir.write("bin/crcr-gui", b"");
    off(&places).unwrap();
    assert!(!places.config.exists() && !places.data.exists());
    assert_eq!(state(&places), State::Off);

    dir.write("system/applications/old.desktop", OTHER_ENTRY);
    let list = b"[Default Applications]\napplication/x-msi=missing.desktop;old.desktop\n";
    let list_path = dir.write("config/mimeapps.list", list);
    for _ in 0..2 {
        let done = on(&places, &program).unwrap();
        assert_eq!(done.previous, ["old.desktop"]);
        assert_eq!(done.missing, ["exe", "bat", "lnk", "url"]);
        assert!(done.replaced.is_none());
        assert_eq!(state(&places), State::On);
    }
    let kde = dir.write(
        "config/kde-mimeapps.list",
        b"[Default Applications]\napplication/x-bat=old.desktop\n",
    );
    assert_eq!(state(&places), State::NotFirst("application/x-bat"));
    fs::remove_file(kde).unwrap();
    // A name without any file before ours.
    let on_list = fs::read(&list_path).unwrap();
    let stale = String::from_utf8(on_list.clone()).unwrap().replace(
        "x-msi=crcr-exe.desktop;",
        "x-msi=gone.desktop;crcr-exe.desktop;",
    );
    fs::write(&list_path, stale).unwrap();
    assert_eq!(state(&places), State::NotFirst("application/x-msi"));
    fs::write(&list_path, on_list).unwrap();
    let gui = dir.0.join("bin/crcr-gui");
    fs::remove_file(&gui).unwrap();
    assert_eq!(state(&places), State::NoGui(gui));
    dir.write("bin/crcr-gui", b"");
    fs::remove_file(&program).unwrap();
    assert_eq!(state(&places), State::Gone(program.clone()));
    fs::remove_file(places.entry()).unwrap();
    assert_eq!(state(&places), State::Gone(places.entry()));

    off(&places).unwrap();
    assert_eq!(fs::read(&list_path).unwrap(), list);
    // `applications` was made by `on`, so it goes; the settings of crcr stay.
    assert!(!places.data.exists());
    assert_eq!(state(&places), State::Off);
}

#[test]
fn one_file_under_two_names() {
    let dir = Dir::new();
    let places = dir.places();
    let program = dir.write("bin/crcr", b"");
    dir.write("bin/crcr-gui", b"");
    let list = dir.write("config/mimeapps.list", b"");
    let kde = dir.0.join("config/kde-mimeapps.list");
    symlink("mimeapps.list", &kde).unwrap();
    on(&places, &program).unwrap();
    assert_eq!(state(&places), State::On);
    off(&places).unwrap();
    assert_eq!(fs::read(&list).unwrap(), b"");
    assert!(fs::symlink_metadata(&kde).unwrap().is_symlink());
}

#[test]
fn off_cleans_before_it_reports_a_broken_record() {
    for record in ["broken", "schema = 2\n"] {
        let dir = Dir::new();
        let places = dir.places();
        let program = dir.write("bin/crcr", b"");
        dir.write("bin/crcr-gui", b"");
        on(&places, &program).unwrap();
        dir.write("config/crcr/handler.toml", record.as_bytes());
        assert_eq!(on(&places, &program).err().unwrap().code, "io_failed");
        assert_eq!(off(&places).unwrap_err().code, "io_failed");
        assert_eq!(state(&places), State::Off);
        let kept = fs::read_to_string(dir.0.join("config/crcr/handler.toml")).unwrap();
        assert_eq!(kept, record);
    }
}

#[test]
fn a_choice_made_later_is_recorded_by_the_next_on() {
    let dir = Dir::new();
    let places = dir.places();
    let program = dir.write("bin/crcr", b"");
    dir.write("bin/crcr-gui", b"");
    assert_eq!(on(&places, &program).unwrap().missing.len(), 5);
    dir.write("system/applications/old.desktop", OTHER_ENTRY);
    let list = dir.0.join("config/mimeapps.list");
    let chosen = fs::read_to_string(&list).unwrap().replace(
        "x-bat=crcr-exe.desktop;",
        "x-bat=old.desktop;crcr-exe.desktop;",
    );
    fs::write(&list, chosen).unwrap();
    let done = on(&places, &program).unwrap();
    assert_eq!(done.missing, ["exe", "msi", "lnk", "url"]);
    assert!(earlier(&places, Path::new("a.bat")).is_some());
    assert_eq!(state(&places), State::On);
}

#[test]
fn an_earlier_handler_without_its_program_is_not_used() {
    let dir = Dir::new();
    let places = dir.places();
    let program = dir.write("bin/my prog", b"");
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let exec = format!("[Desktop Entry]\nExec=\"{}\" %f\n", program.display());
    dir.write("system/applications/old.desktop", exec.as_bytes());
    let mut handler = Handler {
        schema: 1,
        ..Handler::default()
    };
    handler.previous.insert(EXE[0].into(), "old.desktop".into());
    record::save(&places.crcr(), handler).unwrap();
    let file = Path::new("a.exe");
    assert!(earlier(&places, file).is_some());
    fs::remove_file(program).unwrap();
    assert!(earlier(&places, file).is_none());
}
