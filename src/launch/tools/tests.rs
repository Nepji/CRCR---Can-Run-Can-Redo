use super::*;
use std::fs::{self, Permissions};
use std::os::unix::fs::{PermissionsExt, symlink};

#[test]
fn only_files_of_the_owner_that_others_cannot_write() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/tmp")
        .join(format!("tools-{}", std::process::id()));
    let (first, second) = (base.join("first"), base.join("second"));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&first).unwrap();
    fs::create_dir_all(&second).unwrap();
    for (name, mode) in [
        ("good", 0o755),
        ("group", 0o775),
        ("others", 0o757),
        ("plain", 0o644),
    ] {
        fs::write(first.join(name), "").unwrap();
        fs::set_permissions(first.join(name), Permissions::from_mode(mode)).unwrap();
    }
    symlink("good", first.join("to-good")).unwrap();
    symlink("group", first.join("to-group")).unwrap();
    fs::create_dir(first.join("folder")).unwrap();
    let me = rustix::process::geteuid().as_raw();
    let folders = [&second, &first];
    for name in ["good", "to-good"] {
        assert_eq!(find_in(&folders, name, me), Some(first.join(name)));
        assert_eq!(find_in(&folders, name, me + 1), None, "{name}");
    }
    for name in ["group", "others", "plain", "to-group", "folder", "none"] {
        assert_eq!(find_in(&folders, name, me), None, "{name}");
    }
    fs::remove_dir_all(&base).unwrap();
}

fn sh(script: &str, limit: u64) -> Result<Output> {
    ask(
        Path::new("/bin/sh"),
        &["-c", script],
        Duration::from_millis(limit),
    )
}

/// A killed process may stay a zombie until its new parent reaps it.
fn ends(pid: &str) -> bool {
    let until = Instant::now() + Duration::from_secs(2);
    while Instant::now() < until {
        let stat = fs::read_to_string(format!("/proc/{}/stat", pid.trim()));
        if stat.map_or(true, |stat| stat.contains(") Z ")) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

#[test]
fn output_and_exit_code_arrive_and_children_left_behind_die() {
    let output = sh("pwd; echo bad >&2; exit 3", 5000).unwrap();
    assert_eq!(output.status.code(), Some(3));
    assert_eq!(output.stdout, b"/\n");
    assert_eq!(output.stderr, b"bad\n");
    let output = sh("sleep 30 & echo $!", 5000).unwrap();
    assert!(ends(&String::from_utf8(output.stdout).unwrap()));
}

#[test]
fn a_tool_that_hangs_is_killed_with_its_child() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/tmp")
        .join(format!("ask-{}", std::process::id()));
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    let start = Instant::now();
    let script = format!("sleep 30 & echo $! > '{}'; sleep 30", file.display());
    let error = sh(&script, 500).unwrap_err();
    assert!(start.elapsed() < Duration::from_secs(5));
    assert_eq!(
        error.detail,
        Some(io::Error::from(Errno::TIMEDOUT).to_string())
    );
    assert!(ends(&fs::read_to_string(&file).unwrap()));
    fs::remove_file(&file).unwrap();
}

#[test]
fn a_child_outside_the_group_does_not_hold_up_the_answer() {
    let start = Instant::now();
    let output = sh("echo out; setsid sleep 4 & sleep 0.5", 2000).unwrap();
    assert!(start.elapsed() < Duration::from_secs(3));
    assert_eq!(output.stdout, b"out\n");
}

#[test]
fn the_environment_is_empty() {
    let output = ask(Path::new("/usr/bin/env"), &[], Duration::from_secs(5)).unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, b"");
}
