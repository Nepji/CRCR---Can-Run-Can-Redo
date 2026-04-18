//! While a program runs and swaps folders, and on a full disk.

use super::*;
use rustix::fs::{CWD, FlockOperation, RenameFlags, flock, renameat_with};
use std::os::unix::fs::MetadataExt;
use std::sync::atomic::{AtomicBool, Ordering};

#[test]
#[ignore]
fn a_running_program() {
    let tmp = Tmp::new("running");
    tmp.file("home/Box/sub/secret", "inside");
    let root = fs::metadata(tmp.at("home/Box")).unwrap();
    let runtime = tmp.at(format!("run/crcr/{:x}-{:x}", root.dev(), root.ino()));
    fs::create_dir_all(&runtime).unwrap();
    let held = [
        ("lock", FlockOperation::LockExclusive),
        ("running", FlockOperation::LockShared),
    ]
    .map(|(name, operation)| {
        let file = fs::File::create(runtime.join(name)).unwrap();
        flock(&file, operation).unwrap();
        file
    });
    let take = |tmp: &Tmp| {
        let mut command = tmp.command(env!("CARGO_BIN_EXE_crcr"), "home");
        command.env("XDG_RUNTIME_DIR", tmp.at("run"));
        command
            .arg("take-out")
            .args(tmp.args(&["@home/Box/sub/secret", "--to", "@home/Docs"]));
        finish(command)
    };
    let start = Instant::now();
    let run = take(&tmp);
    assert_eq!(run.exit, 0, "{}", run.err);
    assert!(start.elapsed() < Duration::from_secs(5));
    tmp.clear();

    symlink(tmp.at("outside"), tmp.at("home/Box/link")).unwrap();
    let stop = AtomicBool::new(false);
    let (mut copied, mut refused) = (0, 0);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let (a, b) = (tmp.at("home/Box/sub"), tmp.at("home/Box/link"));
            let end = Instant::now() + Duration::from_secs(10);
            while !stop.load(Ordering::Relaxed) && Instant::now() < end {
                renameat_with(CWD, &a, CWD, &b, RenameFlags::EXCHANGE).unwrap();
                std::thread::sleep(Duration::from_micros(200));
            }
        });
        let end = Instant::now() + Duration::from_secs(10);
        for _ in 0..100 {
            if Instant::now() > end {
                break;
            }
            let run = take(&tmp);
            match run.exit {
                0 => {
                    assert_eq!(tmp.got("secret"), "inside");
                    copied += 1;
                    tmp.clear();
                }
                3 => {
                    assert!(tmp.listed("home/Docs").is_empty());
                    refused += 1;
                }
                other => {
                    stop.store(true, Ordering::Relaxed);
                    panic!("exit {other}: {}", run.err);
                }
            }
        }
        stop.store(true, Ordering::Relaxed);
    });
    println!("swapped folders: {copied} copied, {refused} refused");
    drop(held);
    tmp.done();
}

#[test]
#[ignore]
fn full_disk() {
    let tmp = Tmp::new("full");
    for (name, size) in [("small", 256 << 10), ("big", 2 << 20), ("one", 1)] {
        fs::write(tmp.at("home/Box").join(name), vec![b'x'; size]).unwrap();
    }
    fs::create_dir(tmp.at("small")).unwrap();
    let in_small_disk = |files: [&str; 3]| {
        let mut command = tmp.command("/usr/bin/bwrap", "home");
        let all = tmp.args(&["@", "@small"]);
        let (base, small) = (all[0].trim_end_matches('/'), &all[1]);
        command.args(["--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc"]);
        command.args(["--bind", base, base, "--size", "1048576", "--tmpfs", small]);
        command.args([
            "sh",
            "-c",
            "\"$@\"; code=$?; echo ---; ls -A -l \"$0\"; exit $code",
        ]);
        command.args([small, env!("CARGO_BIN_EXE_crcr"), "take-out", "--json"]);
        command.args(files.map(|f| tmp.at("home/Box").join(f)));
        command.args(["--to", small]);
        finish(command)
    };
    let run = in_small_disk(["small", "big", "one"]);
    assert_eq!(run.exit, 5, "bwrap must work here: {}{}", run.out, run.err);
    let (json, list) = run.out.split_once("---\n").unwrap();
    assert!(json.contains("\"code\":\"out_partial\""), "{json}");
    let first = tmp.at("small/small");
    let first = first.to_str().unwrap();
    assert!(json.contains(&format!("\"files\":\"{first}\"")), "{json}");
    assert!(
        json.contains(&format!("\"copied\":[\"{first}\"]")),
        "{json}"
    );
    assert!(list.contains("262144") && list.contains(" small"), "{list}");
    assert!(
        !list.contains(".part") && !list.contains(" one") && !list.contains(" big"),
        "{list}"
    );

    let run = in_small_disk(["big", "small", "one"]);
    assert_eq!(run.exit, 5, "{}{}", run.out, run.err);
    let (json, list) = run.out.split_once("---\n").unwrap();
    assert!(json.contains("\"code\":\"io_failed\""), "{json}");
    assert_eq!(list.trim(), "total 0", "{list}");
    tmp.done();
}

#[test]
#[ignore = "needs a real sandbox, about 5 s"]
fn a_real_program_that_swaps_folders() {
    use crate::sandbox::world::World;
    let world = World::new("swaps");
    world.write("home/Box/sub/secret", "inside");
    world.write("outside/secret", "outside");
    let text = format!(
        "ln -s '{}' link; echo > up
         while [ ! -e stop ]; do mv -T sub held; mv -T link sub; mv -T sub link; mv -T held sub; done",
        world.at("outside").display()
    );
    world.shell("home/Box/swap", &text);
    let mut program = world.start(world.crcr(&["run", "@home/Box/swap"]));
    program.until("the program", || world.exists("home/Box/up"));
    let (mut copied, mut refused) = (0, 0);
    for _ in 0..200 {
        let take = ["take-out", "@home/Box/sub/secret", "--to", "@home/Docs"];
        let run = world.run(&take);
        match run.code() {
            0 => {
                assert_eq!(world.read("home/Docs/secret"), "inside");
                std::fs::remove_file(world.at("home/Docs/secret")).unwrap();
                copied += 1;
            }
            3 => {
                assert!(!world.exists("home/Docs/secret"), "{}", run.err);
                refused += 1;
            }
            other => panic!("exit {other}: {}", run.err),
        }
    }
    println!("swapped folders: {copied} copied, {refused} refused");
    assert!(
        copied > 0 && refused > 0,
        "{copied} copied, {refused} refused"
    );
    world.write("home/Box/stop", "");
    assert_eq!(program.finish().code(), 0);
    world.clean();
}
