//! The copy itself: bits, changes after the check, failures and output.

use super::*;
use rustix::fs::{CWD, FileType, Mode, XattrFlags, getxattr, mknodat, setxattr};
use serde_json::{Value, json};

#[test]
fn copies_are_plain_new_files() {
    let tmp = Tmp::new("bits");
    for (name, mode) in [("x", 0o755), ("u", 0o4755), ("g", 0o2755), ("t", 0o1777)] {
        tmp.file(name, "data");
        chmod(tmp.at("box").join(name), mode);
    }
    let marked = setxattr(tmp.at("box/x"), "user.test", b"1", XattrFlags::empty()).is_ok();
    assert_eq!(tmp.take(&["x", "u", "g", "t"]), Ok(0));
    for name in ["x", "u", "g", "t"] {
        let copy = fs::metadata(tmp.at("dest").join(name)).unwrap();
        let source = fs::metadata(tmp.at("box").join(name)).unwrap();
        assert_eq!(copy.mode() & 0o7777, 0o644, "{name}");
        assert_ne!(copy.ino(), source.ino());
        assert_eq!(copy.nlink(), 1);
    }
    if marked {
        let mut value = [0; 8];
        assert!(getxattr(tmp.at("dest/x"), "user.test", &mut value).is_err());
    } else {
        println!("NOT checked: extended attributes");
    }
    tmp.done();
}

fn append(path: &Path, bytes: &[u8]) {
    let file = fs::OpenOptions::new().append(true).open(path);
    file.unwrap().write_all(bytes).unwrap();
}

fn linked(tmp: &Tmp) {
    fs::remove_file(tmp.at("box/sub/f")).unwrap();
    symlink(tmp.at("outside/secret"), tmp.at("box/sub/f")).unwrap();
}

fn replaced_by_fifo(tmp: &Tmp) {
    fs::remove_file(tmp.at("box/sub/f")).unwrap();
    mknodat(CWD, tmp.at("box/sub/f"), FileType::Fifo, Mode::RWXU, 0).unwrap();
}

fn renamed_over(tmp: &Tmp) {
    fs::write(tmp.at("box/new"), "other").unwrap();
    fs::rename(tmp.at("box/new"), tmp.at("box/sub/f")).unwrap();
}

fn folder_linked(tmp: &Tmp) {
    fs::rename(tmp.at("box/sub"), tmp.at("box/old")).unwrap();
    symlink(tmp.at("outside"), tmp.at("box/sub")).unwrap();
}

#[test]
fn changes_after_the_check() {
    type Change = fn(&Tmp);
    let changes: [(&str, Change, &str); 7] = [
        ("grows", |t| append(&t.at("box/sub/f"), b"more"), "content"),
        (
            "shrinks",
            |t| fs::write(t.at("box/sub/f"), "con").unwrap(),
            "con",
        ),
        ("renamed", renamed_over, "content"),
        ("linked", linked, "content"),
        ("fifo", replaced_by_fifo, "content"),
        (
            "deleted",
            |t| fs::remove_file(t.at("box/sub/f")).unwrap(),
            "content",
        ),
        ("folder", folder_linked, "content"),
    ];
    for (name, change, expected) in changes {
        let tmp = Tmp::new(&format!("changes-{name}"));
        tmp.file("sub/f", "content");
        let taken = tmp.take_with(&["sub/f"], false, |step| {
            if step == 3 {
                change(&tmp);
            }
        });
        assert_eq!(taken.done, Ok(0), "{name}");
        assert_eq!(tmp.got("f"), expected, "{name}");
        tmp.done();
    }
}

#[test]
fn a_file_that_keeps_growing() {
    let tmp = Tmp::new("growing");
    tmp.file("f", &"a".repeat(4096));
    let path = tmp.at("box/f");
    let writer = std::thread::spawn(move || {
        for _ in 0..256 {
            append(&path, &[b'b'; 4096]);
        }
    });
    let mut checked = 0;
    let taken = tmp.take_with(&["f"], false, |step| {
        if step == 3 {
            checked = fs::metadata(tmp.at("box/f")).unwrap().len();
        }
    });
    writer.join().unwrap();
    assert_eq!(taken.done, Ok(0));
    let size = fs::metadata(tmp.at("dest/f")).unwrap().len();
    assert!((4096..=checked).contains(&size), "{size} {checked}");
    tmp.done();
}

#[test]
fn destination_swapped() {
    let tmp = Tmp::new("dest-swapped");
    fs::create_dir_all(tmp.at("real/last")).unwrap();
    symlink(tmp.at("outside"), tmp.at("end")).unwrap();
    symlink(tmp.at("real"), tmp.at("middle")).unwrap();
    for path in ["end", "middle/last"] {
        let error = open_dest(&tmp.at(path)).unwrap_err();
        assert_eq!((error.code, error.kind), ("io_failed", Kind::Failed));
    }
    tmp.file("f", "x");
    let taken = tmp.take_with(&["f"], false, |step| {
        if step == 5 {
            fs::rename(tmp.at("dest"), tmp.at("moved")).unwrap();
            symlink(tmp.at("outside"), tmp.at("dest")).unwrap();
        }
    });
    assert_eq!(taken.done, Ok(0));
    assert_eq!(fs::read_to_string(tmp.at("moved/f")).unwrap(), "x");
    assert_eq!(tmp.listed("outside"), ["secret"]);
    fs::remove_file(tmp.at("dest")).unwrap();
    fs::rename(tmp.at("moved"), tmp.at("dest")).unwrap();
    tmp.done();
}

fn line(taken: &Taken) -> Value {
    serde_json::from_str(taken.out.trim_end()).unwrap()
}

#[test]
fn a_name_appears_after_the_check() {
    for link in [false, true] {
        let tmp = Tmp::new(&format!("appears-{link}"));
        for name in ["a", "b", "c"] {
            tmp.file(name, name);
        }
        let plant = |name: &str| {
            let path = tmp.at("dest").join(name);
            if link {
                symlink(tmp.at("nowhere"), path).unwrap();
            } else {
                fs::write(path, "theirs").unwrap();
            }
        };
        let taken = tmp.take_with(&["a", "b", "c"], true, |step| {
            if step == 6 {
                plant("b");
            }
        });
        let error = taken.done.as_ref().unwrap_err();
        assert_eq!((error.code, error.kind), ("out_partial", Kind::Failed));
        assert_eq!(arg(error, "files"), names::encode_path(&tmp.at("dest/a")));
        assert_eq!(arg(error, "file"), names::encode_path(&tmp.at("box/b")));
        assert_eq!(tmp.listed("dest"), ["a", "b"]);
        if link {
            assert!(!tmp.at("nowhere").exists());
        } else {
            assert_eq!(tmp.got("b"), "theirs");
        }
        let copied = [tmp.at("dest/a").to_str().unwrap().to_owned()];
        assert_eq!(line(&taken)["data"], json!({ "copied": copied }));
        fs::remove_file(tmp.at("dest/a")).unwrap();
        fs::remove_file(tmp.at("dest/b")).unwrap();

        let taken = tmp.take_with(&["a", "b"], true, |step| {
            if step == 6 {
                plant("a");
            }
        });
        assert_eq!(taken.done.as_ref().unwrap_err().code, "io_failed");
        assert_eq!(tmp.listed("dest"), ["a"]);
        assert_eq!(line(&taken)["data"], json!({ "copied": [] }));
        tmp.done();
    }
}

#[test]
fn destination_loses_its_write_right() {
    if rustix::process::geteuid().is_root() {
        println!("NOT checked: rights as root");
        return;
    }
    let tmp = Tmp::new("read-only");
    tmp.file("a", "a");
    tmp.file("b", "b");
    let foreign = format!(".crcr-{}.part", "0".repeat(32));
    fs::write(tmp.at("dest").join(&foreign), "foreign").unwrap();
    for (at, code, left) in [(6, "io_failed", 1), (7, "out_partial", 2)] {
        let taken = tmp.take_with(&["a", "b"], false, |step| {
            if step == at {
                chmod(tmp.at("dest"), 0o500);
            }
        });
        chmod(tmp.at("dest"), 0o700);
        assert_eq!(taken.done.unwrap_err().code, code);
        assert_eq!(tmp.listed("dest").len(), left);
        assert_eq!(tmp.got(&foreign), "foreign");
    }
    tmp.done();
}

#[test]
fn a_deleted_folder_has_no_path() {
    let tmp = Tmp::new("deleted-folder");
    fs::create_dir(tmp.at("box/sub")).unwrap();
    let folder = OwnedFd::from(File::open(tmp.at("box/sub")).unwrap());
    let typed = tmp.at("box/sub");
    assert_eq!(path_of(&folder, &typed), Ok(typed.clone()));
    fs::remove_dir(&typed).unwrap();
    let gone = "it was changed while it was checked";
    refused(path_of(&folder, &typed).map(|_| 0), gone);
    // Another folder that has the name `/proc` answers with.
    fs::create_dir(tmp.at("box/sub (deleted)")).unwrap();
    refused(path_of(&folder, &typed).map(|_| 0), gone);
    tmp.done();
}

#[test]
fn output() {
    let tmp = Tmp::new("output");
    tmp.file("a", "a");
    tmp.file("b", "b");
    let clear = || {
        fs::remove_file(tmp.at("dest/a")).unwrap();
        fs::remove_file(tmp.at("dest/b")).unwrap();
    };
    let taken = tmp.take_with(&["a", "b"], false, |_| {});
    let dest = tmp.at("dest");
    let said = format!(
        "Copied to '{}': 2. These files are still untrusted.\n",
        dest.display()
    );
    assert_eq!(taken.out, said);
    assert_eq!(taken.err, "");
    clear();
    let taken = tmp.take_with(&["a", "b"], true, |_| {});
    let copied = ["dest/a", "dest/b"].map(|p| tmp.at(p).to_str().unwrap().to_owned());
    assert_eq!(
        line(&taken),
        json!({"v":1,"type":"result","command":"take-out","data":{"copied":copied}})
    );
    // A refusal prints nothing here: `main` does.
    for json in [false, true] {
        let taken = tmp.take_with(&["a"], json, |_| {});
        assert!(taken.done.is_err());
        assert_eq!((taken.out.as_str(), taken.err.as_str()), ("", ""));
    }
    clear();
    let taken = tmp.take_with(&["a", "b"], false, |step| {
        if step == 6 {
            fs::write(tmp.at("dest/b"), "theirs").unwrap();
        }
    });
    let partial = taken.done.unwrap_err();
    assert_eq!(partial.code, "out_partial");
    assert_eq!((taken.out.as_str(), taken.err.as_str()), ("", ""));

    let file = [tmp.at("box").join("a\n\u{202e}'")];
    let named = names(&file, &file).unwrap_err();
    for lang in [Lang::En, Lang::Uk] {
        for error in [&named, &partial] {
            let text = texts::text(lang, error.code, &error.args);
            // The escape of a shown character has braces too.
            for place in ["{file}", "{reason}", "{files}"] {
                assert!(!text.contains(place), "{text}");
            }
            assert!(!text.chars().any(crate::names::is_unsafe), "{text:?}");
        }
    }
    tmp.done();
}
