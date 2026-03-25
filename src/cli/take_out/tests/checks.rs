//! Refusals: links, ways out, odd files, names.

use super::*;
use rustix::fs::{CWD, FileType, Mode, mknodat};

#[test]
fn copies_the_named_files() {
    let tmp = Tmp::new("copies");
    tmp.file("a", "one");
    tmp.file(".local/b", "two");
    tmp.file("empty", "");
    assert_eq!(tmp.take(&["a", ".local/b", "empty"]), Ok(0));
    assert_eq!(tmp.listed("dest"), ["a", "b", "empty"]);
    assert_eq!(tmp.got("a"), "one");
    assert_eq!(tmp.got("b"), "two");
    assert_eq!(tmp.got("empty"), "");
    tmp.done();
}

#[test]
fn links_are_not_followed() {
    let tmp = Tmp::new("links");
    let inside = tmp.at("box");
    tmp.file("sub/file", "x");
    let links: [(&str, PathBuf); 9] = [
        ("end", "sub/file".into()),
        ("middle", "sub".into()),
        ("chain", "end".into()),
        ("dangling", "nothing".into()),
        ("proc", "/proc/self/fd/0".into()),
        ("absolute", tmp.at("outside/secret")),
        ("relative", "../outside/secret".into()),
        ("folder", tmp.at("outside")),
        ("up", "..".into()),
    ];
    for (name, target) in &links {
        symlink(target, inside.join(name)).unwrap();
    }
    for file in [
        "end",
        "middle/file",
        "chain",
        "dangling",
        "proc",
        "absolute",
        "relative",
        "folder/secret",
        "up/outside/secret",
    ] {
        let error = refused(tmp.take(&[file]), "a link is on the way");
        assert!(arg(&error, "file").ends_with(file), "{file}");
        assert_eq!(tmp.listed("dest"), [""; 0], "{file}");
    }
    tmp.done();
}

#[test]
fn dot_dot_stays_inside() {
    let tmp = Tmp::new("dotdot");
    tmp.file("a/file", "x");
    tmp.file("top", "y");
    assert_eq!(tmp.take(&["a/../top"]), Ok(0));
    let secret = tmp.at("outside/secret");
    for file in [
        "../outside/secret",
        "a/../../outside/secret",
        secret.to_str().unwrap(),
    ] {
        refused(tmp.take(&[file]), "leads out of the folder");
    }
    assert_eq!(tmp.listed("dest"), ["top"]);
    tmp.done();
}

/// Step 3 only: it must refuse before the destination is asked for, and at once.
fn open_one(folder: PathBuf, file: &'static str) -> Result<u8> {
    quickly(move || {
        let item = Item {
            folder: Rc::new(File::open(folder).unwrap().into()),
            path: file.into(),
            file: file.into(),
            name: file.into(),
        };
        let mut out = Out::new(false, Lang::En, Box::new(io::sink()), Box::new(io::sink()));
        transfer(&[item], || unreachable!(), |_| {}, &mut out)
    })
}

#[test]
fn only_regular_files() {
    let tmp = Tmp::new("special");
    let inside = tmp.at("box");
    for (name, kind) in [("fifo", FileType::Fifo), ("socket", FileType::Socket)] {
        mknodat(CWD, inside.join(name), kind, Mode::RWXU, 0).unwrap();
    }
    fs::create_dir(inside.join("folder")).unwrap();
    for file in ["fifo", "socket", "folder"] {
        refused(open_one(inside.clone(), file), "not an ordinary file");
    }
    // A device below the real `/dev`; nothing is read from it.
    let dev = |path: &str| fs::metadata(path).unwrap().dev();
    if dev("/dev") == dev("/dev/null") {
        refused(open_one("/dev".into(), "null"), "not an ordinary file");
    } else {
        println!("NOT checked: a device, /dev/null is a mount of its own here");
    }
    tmp.done();
}

#[test]
fn one_bad_file_copies_nothing() {
    let tmp = Tmp::new("all-or-nothing");
    tmp.file("good", "x");
    tmp.file("locked", "x");
    tmp.file(".hidden", "x");
    chmod(tmp.at("box/locked"), 0);
    fs::create_dir(tmp.at("box/folder")).unwrap();
    mknodat(CWD, tmp.at("box/fifo"), FileType::Fifo, Mode::RWXU, 0).unwrap();
    symlink(tmp.at("outside/secret"), tmp.at("box/link")).unwrap();
    for bad in [
        "link",
        "../outside/secret",
        "fifo",
        "folder",
        "missing",
        "locked",
        ".hidden",
    ] {
        if bad == "locked" && rustix::process::geteuid().is_root() {
            println!("NOT checked: mode 0000 as root");
            continue;
        }
        for files in [["good", bad], [bad, "good"]] {
            let error = tmp.take(&files).unwrap_err();
            assert_eq!(error.code, "out_refused", "{bad}");
            assert_eq!(tmp.listed("dest"), [""; 0], "{bad}");
        }
    }
    refused(tmp.take(&["missing"]), "does not exist");
    tmp.done();
}

#[test]
fn refused_names() {
    let dot = "its name starts with a dot";
    let desktop = "a .desktop file can start programs";
    let marked = "its name holds control or text-direction characters";
    let check = |file: String| {
        let files = [PathBuf::from(file)];
        names(&files, &files).map(|_| 0)
    };
    for (file, reason) in [
        ("..", "it has no file name"),
        ("a/..", "it has no file name"),
        ("/", "it has no file name"),
        ("", "it has no file name"),
        (".a", dot),
        (".desktop", dot),
        ("a.desktop", desktop),
        ("A.DeskTop", desktop),
    ] {
        refused(check(file.into()), reason);
    }
    for c in "\n\x1b\x7f\u{85}\u{61c}\u{200e}\u{202e}\u{2066}\u{2028}".chars() {
        refused(check(format!("a{c}b")), marked);
    }
}

#[test]
fn odd_names_are_allowed() {
    let tmp = Tmp::new("odd-names");
    let mut files: Vec<OsString> = [
        "-rf",
        "--to",
        " a ",
        "a.desktop.txt",
        "desktop",
        "Ігри.txt",
        "it's",
        "A",
        "a",
    ]
    .map(OsString::from)
    .into();
    files.push(OsString::from_vec(b"byte\xff".to_vec()));
    for file in &files {
        fs::write(tmp.at("box").join(file), file.as_bytes()).unwrap();
    }
    let files: Vec<PathBuf> = files.into_iter().map(PathBuf::from).collect();
    let items = tmp.items(&files).unwrap();
    let mut out = Out::new(false, Lang::En, Box::new(io::sink()), Box::new(io::sink()));
    let to = tmp.at("dest");
    let dest = || Ok((to.clone(), open_dest(&to)?));
    assert_eq!(transfer(&items, dest, |_| {}, &mut out), Ok(0));
    for file in &files {
        assert_eq!(
            fs::read(to.join(file)).unwrap(),
            file.as_os_str().as_bytes()
        );
    }
    tmp.done();
}

#[test]
fn equal_and_taken_names() {
    let tmp = Tmp::new("taken");
    tmp.file("a/same", "1");
    tmp.file("b/same", "2");
    let twice = "another file in this command has the same name";
    refused(tmp.take(&["a/same", "b/same"]), twice);
    assert_eq!(tmp.listed("dest"), [""; 0]);

    for name in ["file", "folder", "link", "dangling"] {
        tmp.file(name, "new");
    }
    tmp.file("free", "x");
    fs::write(tmp.at("dest/file"), "old").unwrap();
    fs::create_dir(tmp.at("dest/folder")).unwrap();
    symlink(tmp.at("dest/file"), tmp.at("dest/link")).unwrap();
    symlink(tmp.at("nowhere"), tmp.at("dest/dangling")).unwrap();
    for name in ["file", "folder", "link", "dangling"] {
        let taken = "this name is already taken in the destination";
        refused(tmp.take(&["free", name]), taken);
    }
    assert_eq!(tmp.listed("dest"), ["dangling", "file", "folder", "link"]);
    assert_eq!(tmp.got("file"), "old");
    assert!(!tmp.at("nowhere").exists());
    tmp.done();
}
