use super::*;
use std::ffi::OsString;
use std::io::{Seek, SeekFrom, Write};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

const MIB: usize = 1 << 20;

fn pattern(length: usize) -> Vec<u8> {
    (0..length).map(|i| (i % 251) as u8).collect()
}

/// A source file outside the destination, `box`.
fn source(tmp: &Tmp, contents: &[u8]) -> File {
    fs::write(tmp.at("source"), contents).unwrap();
    File::open(tmp.at("source")).unwrap()
}

fn copy(from: &File, size: usize, tmp: &Tmp, name: impl AsRef<OsStr>) -> Result<()> {
    copy_new(
        from.as_fd(),
        size as u64,
        tmp.boxed().as_fd(),
        name.as_ref(),
    )
}

fn failed(result: Result<()>) -> Error {
    let error = result.unwrap_err();
    assert_eq!((error.kind, error.code), (Kind::Failed, "io_failed"));
    error
}

#[test]
fn contents_and_mode() {
    let tmp = Tmp::new("copy-contents");
    for length in [0, 1, 3 * MIB] {
        let contents = pattern(length);
        let from = source(&tmp, &contents);
        mode(&tmp.at("source"), 0o755);
        let tool = |name: &str, args: &[&str], path: PathBuf| {
            let status = Command::new(name).args(args).arg(path).output();
            status.is_ok_and(|out| out.status.success())
        };
        let marked = tool(
            "setfattr",
            &["-n", "user.crcr", "-v", "1"],
            tmp.at("source"),
        );
        let name = length.to_string();
        copy(&from, length, &tmp, &name).unwrap();
        let to = tmp.at("box").join(&name);
        assert_eq!(fs::read(&to).unwrap(), contents);
        assert_eq!(mode_of(&to), 0o644);
        if marked {
            assert!(!tool("getfattr", &["-n", "user.crcr"], to));
        } else {
            println!("extended attributes NOT checked: setfattr failed");
        }
    }
    assert_eq!(names(&tmp.at("box")).len(), 3);
    tmp.done();
}

#[test]
fn size_limit() {
    let tmp = Tmp::new("copy-size");
    let from = source(&tmp, b"0123456789");
    copy(&from, 4, &tmp, "less").unwrap();
    copy(&from, 100, &tmp, "more").unwrap();
    assert_eq!(fs::read(tmp.at("box/less")).unwrap(), b"0123");
    assert_eq!(fs::read(tmp.at("box/more")).unwrap(), b"0123456789");
    tmp.done();
}

#[test]
fn growing_source() {
    let tmp = Tmp::new("copy-growing");
    let size = 3 * MIB;
    let from = source(&tmp, &pattern(size));
    let stop = AtomicBool::new(false);
    let (started, first) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut file = File::options().append(true).open(tmp.at("source")).unwrap();
            // Bounded, so that the disk cannot be filled.
            for _ in 0..4096 {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                file.write_all(&[7; 4096]).unwrap();
                let _ = started.send(());
            }
        });
        first.recv().unwrap();
        let result = copy(&from, size, &tmp, "a");
        stop.store(true, Ordering::Relaxed);
        result.unwrap();
    });
    assert_eq!(fs::read(tmp.at("box/a")).unwrap(), pattern(size));
    tmp.done();
}

#[test]
fn from_the_descriptor() {
    let tmp = Tmp::new("copy-descriptor");
    let mut from = source(&tmp, b"old");
    fs::write(tmp.at("new"), "new").unwrap();
    fs::rename(tmp.at("new"), tmp.at("source")).unwrap();
    copy(&from, 3, &tmp, "replaced").unwrap();
    fs::remove_file(tmp.at("source")).unwrap();
    from.seek(SeekFrom::End(0)).unwrap();
    copy(&from, 3, &tmp, "deleted").unwrap();
    assert_eq!(fs::read(tmp.at("box/replaced")).unwrap(), b"old");
    assert_eq!(fs::read(tmp.at("box/deleted")).unwrap(), b"old");
    tmp.done();
}

#[test]
fn never_overwrites() {
    let tmp = Tmp::new("copy-overwrite");
    let from = source(&tmp, b"new");
    fs::write(tmp.at("box/file"), "old").unwrap();
    fs::create_dir(tmp.at("box/folder")).unwrap();
    symlink(tmp.at("outside/keep"), tmp.at("box/link")).unwrap();
    symlink(tmp.at("outside/nothing"), tmp.at("box/dangling")).unwrap();
    let before = names(&tmp.at("box"));
    for name in &before {
        failed(copy(&from, 3, &tmp, name));
    }
    assert_eq!(names(&tmp.at("box")), before);
    assert_eq!(fs::read(tmp.at("box/file")).unwrap(), b"old");
    assert!(names(&tmp.at("box/folder")).is_empty());
    assert_eq!(
        fs::read_link(tmp.at("box/link")).unwrap(),
        tmp.at("outside/keep")
    );
    assert_eq!(names(&tmp.at("outside")), ["keep"]);
    tmp.done();
}

#[test]
fn removes_only_its_own_part() {
    let tmp = Tmp::new("copy-part");
    let foreign = format!(".crcr-{}.part", "0".repeat(32));
    fs::write(tmp.at("box").join(&foreign), "foreign").unwrap();
    // Reading a folder fails after the `.part` was made.
    let from = File::open(tmp.at("outside")).unwrap();
    let error = failed(copy(&from, 10, &tmp, "a"));
    assert!(error.args[1].1.contains("directory"), "{error:?}");
    assert_eq!(names(&tmp.at("box")), [foreign.as_str()]);
    tmp.done();
}

#[test]
fn plain_names_only() {
    let tmp = Tmp::new("copy-names");
    let from = source(&tmp, b"new");
    let absolute = tmp.at("x").into_os_string();
    for name in ["", ".", "..", "a/b", "../x"]
        .map(OsString::from)
        .iter()
        .chain([&absolute])
    {
        let error = failed(copy(&from, 3, &tmp, name));
        assert_eq!(error.args[1], ("reason", "not a plain name".into()));
    }
    assert!(names(&tmp.at("box")).is_empty());
    assert_eq!(names(&tmp.0), ["box", "outside", "source"]);
    for name in [&b"byte\xff"[..], b"line\nbreak"] {
        copy(&from, 3, &tmp, os(name)).unwrap();
        assert_eq!(fs::read(tmp.at("box").join(os(name))).unwrap(), b"new");
    }
    tmp.done();
}

#[test]
fn two_at_once() {
    let tmp = Tmp::new("copy-parallel");
    let sources: Vec<File> = (0..8u8)
        .map(|i| {
            let path = tmp.at(i.to_string());
            fs::write(&path, vec![i; MIB]).unwrap();
            File::open(path).unwrap()
        })
        .collect();
    let results: Vec<bool> = std::thread::scope(|scope| {
        let threads: Vec<_> = sources
            .iter()
            .map(|from| scope.spawn(|| copy(from, MIB, &tmp, "a").is_ok()))
            .collect();
        threads.into_iter().map(|t| t.join().unwrap()).collect()
    });
    assert_eq!(results.iter().filter(|ok| **ok).count(), 1);
    let winner = results.iter().position(|ok| *ok).unwrap() as u8;
    assert_eq!(fs::read(tmp.at("box/a")).unwrap(), vec![winner; MIB]);
    assert_eq!(names(&tmp.at("box")), [OsString::from("a")]);
    tmp.done();
}

#[test]
fn folder_without_write_right() {
    let tmp = Tmp::new("copy-readonly");
    let from = source(&tmp, b"new");
    mode(&tmp.at("box"), 0o500);
    let result = copy(&from, 3, &tmp, "a");
    mode(&tmp.at("box"), 0o700);
    failed(result);
    assert!(names(&tmp.at("box")).is_empty());
    tmp.done();
}
