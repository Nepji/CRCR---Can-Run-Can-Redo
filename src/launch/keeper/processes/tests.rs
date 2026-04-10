use super::*;
use std::os::fd::AsFd;
use std::path::Path;
use std::process::{Child, Command, Stdio};

fn folder(name: &str) -> (PathBuf, OwnedFd) {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/tmp")
        .join(format!("processes-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let dir = File::open(&folder).unwrap().into();
    (folder, dir)
}

fn sleeper() -> (Child, String) {
    let child = Command::new("/bin/sleep").arg("60").spawn().unwrap();
    let stat = std::fs::read(format!("/proc/{}/stat", child.id())).unwrap();
    let text = format!("{} {}\n", child.id(), start_time(&stat).unwrap());
    (child, text)
}

#[test]
fn waits_until_the_recorded_process_is_gone() {
    let (path, dir) = folder("gone");
    let wait = |unit, millis| wait_within(dir.as_fd(), unit, Duration::from_millis(millis));
    let put = |unit: &str, text: &str| {
        std::fs::create_dir_all(path.join(unit)).unwrap();
        std::fs::write(path.join(unit).join(RECORD), text).unwrap();
    };
    assert_eq!(wait(Some("a"), 0), Ok(()), "no folder");
    std::fs::create_dir(path.join("a")).unwrap();
    std::fs::write(path.join("lock"), "").unwrap();
    assert_eq!(wait(Some("a"), 0), Ok(()), "no record");
    assert_eq!(wait(None, 0), Ok(()));

    let (mut child, text) = sleeper();
    put("b", &text);
    for unit in [Some("b"), None] {
        let begin = Instant::now();
        assert_eq!(wait(unit, 200).unwrap_err().code, "busy");
        assert!(begin.elapsed() >= Duration::from_millis(200));
    }
    assert_eq!(wait(Some("a"), 0), Ok(()), "only another unit");
    let (pid, start) = recorded(&text).unwrap();
    put("b", &format!("{pid} {}\n", start + 1));
    assert_eq!(wait(None, 0), Ok(()), "the number was used again");

    put("b", &text);
    let killer = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        child.kill().unwrap();
        child.wait().unwrap();
    });
    let begin = Instant::now();
    assert_eq!(wait(None, 10_000), Ok(()));
    assert!(begin.elapsed() >= Duration::from_millis(200));
    killer.join().unwrap();

    for text in [
        "", "1", "1 2", "1 2 3\n", " 1 2\n", "01 2\n", "+1 2\n", "0 2\n", "-1 2\n", "x\n",
    ] {
        put("b", text);
        let error = wait(None, 0).unwrap_err();
        assert_eq!(error.code, "io_failed", "{text:?}");
        assert!(error.args[0].1.ends_with("/b/pid1"), "{:?}", error.args);
    }
    std::fs::remove_dir_all(&path).unwrap();
}

#[test]
fn the_record_can_be_read_again() {
    let (path, dir) = folder("record");
    let (mut child, text) = sleeper();
    let (pid, start) = recorded(&text).unwrap();
    let pidfd = pidfd_open(Pid::from_child(&child), PidfdFlags::empty()).unwrap();
    std::fs::write(path.join(RECORD), "an old one, longer than the new one is").unwrap();
    record(dir.as_fd(), &First { pidfd, pid, start }).unwrap();
    assert_eq!(std::fs::read_to_string(path.join(RECORD)).unwrap(), text);
    child.kill().unwrap();
    child.wait().unwrap();
    std::fs::remove_dir_all(&path).unwrap();
}

#[test]
fn the_start_time_follows_the_last_bracket() {
    let rest = "S 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 4242 23 24";
    for name in ["sh", "a b", ") S 1 (", "a) (b)", "\u{ff}"] {
        let stat = format!("77 ({name}) {rest}");
        assert_eq!(start_time(stat.as_bytes()), Some(4242), "{name}");
    }
    for stat in ["", "77 sh S", "77 (sh) S 3 4"] {
        assert_eq!(start_time(stat.as_bytes()), None);
    }
}

#[test]
fn only_a_single_child_that_is_pid_1_counts() {
    for (line, words) in [
        ("exec sleep 60", "children"),
        ("sleep 60 & sleep 60 & echo; wait", "children"),
        ("sleep 60 & echo; wait", "is not pid 1"),
    ] {
        let line = line.replace("exec", "echo; exec");
        let mut shell = Command::new("/bin/sh");
        shell.args(["-c", &line]).stdout(Stdio::piped());
        let mut shell = shell.spawn().unwrap();
        let mut byte = [0];
        let mut out = shell.stdout.take().unwrap();
        out.read_exact(&mut byte).unwrap();
        let error = first(Pid::from_child(&shell)).err().unwrap();
        assert_eq!(error.code, "build_failed");
        assert_eq!(error.args, [("part", "process 1".to_string())]);
        assert!(error.detail.as_ref().unwrap().contains(words), "{error:?}");
        let id = shell.id();
        let children = std::fs::read_to_string(format!("/proc/{id}/task/{id}/children")).unwrap();
        for pid in children.split_whitespace() {
            let pid = Pid::from_raw(pid.parse().unwrap()).unwrap();
            rustix::process::kill_process(pid, rustix::process::Signal::KILL).unwrap();
        }
        shell.kill().unwrap();
        shell.wait().unwrap();
    }
}
