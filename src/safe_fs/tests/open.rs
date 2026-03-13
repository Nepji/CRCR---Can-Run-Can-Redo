use super::*;
use rustix::fs::{CWD, FileType, Mode, mknodat};
use rustix::io::{FdFlags, fcntl_getfd};
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

fn read(dir: &File, path: impl AsRef<Path>) -> Result<String> {
    let fd = open_below(dir.as_fd(), path.as_ref())?;
    assert!(fcntl_getfd(&fd).unwrap().contains(FdFlags::CLOEXEC));
    let mut text = String::new();
    File::from(fd).read_to_string(&mut text).unwrap();
    Ok(text)
}

fn refused(dir: &File, path: impl AsRef<Path>, code: &str) {
    let path = path.as_ref();
    let error = open_below(dir.as_fd(), path).expect_err(&format!("{path:?}"));
    assert_eq!((error.kind, error.code), (Kind::Refused, code), "{path:?}");
    assert!(error.detail.is_some(), "{path:?}");
}

#[test]
fn ordinary_files() {
    let tmp = Tmp::new("open-ordinary");
    fs::create_dir_all(tmp.at("box/sub/deep")).unwrap();
    for name in [&b"a"[..], b"sub/deep/a", b"line\nbreak", b"byte\xff"] {
        let path = tmp.at("box").join(os(name));
        fs::write(&path, name.escape_ascii().to_string()).unwrap();
        assert_eq!(
            read(&tmp.boxed(), os(name)).unwrap(),
            name.escape_ascii().to_string()
        );
    }
    // Stays below the folder.
    assert_eq!(read(&tmp.boxed(), "sub/../a").unwrap(), "a");
    // Another name of a file inside is an ordinary file.
    fs::hard_link(tmp.at("box/a"), tmp.at("box/sub/hard")).unwrap();
    assert_eq!(read(&tmp.boxed(), "sub/hard").unwrap(), "a");
    tmp.done();
}

#[test]
fn links_and_ways_out() {
    let tmp = Tmp::new("open-links");
    fs::create_dir(tmp.at("box/sub")).unwrap();
    fs::write(tmp.at("box/sub/a"), "a").unwrap();
    symlink(tmp.at("outside/keep"), tmp.at("box/end")).unwrap();
    symlink(tmp.at("outside"), tmp.at("box/middle")).unwrap();
    symlink("sub/a", tmp.at("box/right")).unwrap();
    symlink("sub", tmp.at("box/right-folder")).unwrap();
    symlink("nothing", tmp.at("box/dangling")).unwrap();
    symlink("/proc/self/fd/0", tmp.at("box/magic")).unwrap();
    let dir = tmp.boxed();
    for path in [
        "end",
        "middle/keep",
        "right",
        "right-folder/a",
        "dangling",
        "magic",
    ] {
        refused(&dir, path, "not_a_file");
    }
    refused(&dir, "../outside/keep", "not_a_file");
    refused(&dir, "sub/../../outside/keep", "not_a_file");
    refused(&dir, tmp.at("outside/keep"), "not_a_file");
    tmp.done();
}

#[test]
fn missing_and_not_files() {
    let tmp = Tmp::new("open-missing");
    fs::create_dir(tmp.at("box/sub")).unwrap();
    fs::write(tmp.at("box/a"), "a").unwrap();
    let dir = tmp.boxed();
    for path in ["no", "no/a", "a/b"] {
        refused(&dir, path, "not_found");
    }
    refused(&dir, "", "not_found");
    refused(&dir, ".", "not_a_file");
    refused(&dir, "sub", "not_a_file");

    let error = open_below(dir.as_fd(), Path::new("line\nbreak")).unwrap_err();
    let shown = format!("{}/line%0Abreak", tmp.at("box").display());
    assert_eq!(error.args, [("path", shown)]);
    assert_eq!(error.detail.as_deref(), Some("does not exist"));
    tmp.done();
}

#[test]
fn fifo() {
    let tmp = Tmp::new("open-fifo");
    mknodat(CWD, tmp.at("box/fifo"), FileType::Fifo, Mode::RWXU, 0).unwrap();
    let (send, receive) = std::sync::mpsc::channel();
    let other = tmp.boxed();
    std::thread::spawn(move || {
        refused(&other, "fifo", "not_a_file");
        send.send(()).unwrap();
    });
    receive.recv_timeout(Duration::from_secs(1)).unwrap();
    tmp.done();
}

#[test]
fn socket() {
    let tmp = Tmp::new("open-socket");
    mknodat(CWD, tmp.at("box/socket"), FileType::Socket, Mode::RWXU, 0).unwrap();
    refused(&tmp.boxed(), "socket", "not_a_file");
    tmp.done();
}

#[test]
fn other_file_system_and_device() {
    refused(&File::open("/").unwrap(), "proc/version", "not_a_file");
    refused(&File::open("/dev").unwrap(), "null", "not_a_file");
}

#[test]
fn racing_folder_swap() {
    let tmp = Tmp::new("open-race");
    fs::create_dir(tmp.at("box/sub")).unwrap();
    fs::write(tmp.at("box/sub/keep"), "inside").unwrap();
    symlink(tmp.at("outside"), tmp.at("box/link")).unwrap();
    let (dir, stop) = (tmp.boxed(), AtomicBool::new(false));
    let (mut opened, mut refusals) = (0, 0);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while !stop.load(Ordering::Relaxed) {
                exchange(&tmp.at("box/sub"), &tmp.at("box/link"));
            }
        });
        let start = Instant::now();
        let mut wrong = None;
        while (opened < 100 || refusals < 100) && start.elapsed() < Duration::from_secs(20) {
            match read(&dir, "sub/keep") {
                Ok(text) if text == "inside" => opened += 1,
                Err(error) if error.kind == Kind::Refused => refusals += 1,
                other => {
                    wrong = Some(other);
                    break;
                }
            }
        }
        stop.store(true, Ordering::Relaxed);
        assert_eq!(wrong, None);
    });
    println!("opened {opened}, refused {refusals}");
    assert!(
        opened >= 100 && refusals >= 100,
        "no race: {opened}/{refusals}"
    );
    tmp.done();
}
