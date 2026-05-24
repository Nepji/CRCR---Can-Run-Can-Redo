//! `crcr run --once`: everything may change inside, and nothing of it reaches the host.
use crate::sandbox::world::{Launch, PROBE, World, kill, until};
use rustix::fs::{XattrFlags, setxattr};
use rustix::process::Signal;
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;

/// Kind and mode, size, time of change and contents of everything below the sandbox. Links and
/// special files are not followed; of a big file, one of a Windows prefix, the contents are left.
fn tree(world: &World) -> BTreeMap<PathBuf, (u32, u64, i64, i64, Vec<u8>)> {
    let mut all = BTreeMap::new();
    let mut left = vec![world.at("home/Box")];
    while let Some(path) = left.pop() {
        let meta = path.symlink_metadata().unwrap();
        let bytes = if meta.is_file() && meta.len() < 1 << 20 {
            fs::read(&path).unwrap()
        } else {
            vec![]
        };
        if meta.is_dir() {
            let entries = fs::read_dir(&path).unwrap();
            left.extend(entries.map(|entry| entry.unwrap().path()));
        }
        let stat = (
            meta.mode(),
            meta.size(),
            meta.mtime(),
            meta.mtime_nsec(),
            bytes,
        );
        all.insert(path, stat);
    }
    all
}

/// Every kind of change in its own folder, each seen at once.
const CHANGES: &str = r#"#!/usr/bin/python3
import mmap, os
os.chdir(os.path.dirname(os.path.abspath(__file__)))
read = lambda name: open(name).read()
open("new", "w").write("new")
open("appended", "a").write("more")
open("truncated", "w").close()
os.remove("deleted")
os.chmod("moded", 0o700)
os.rename("renamed", "other")
os.mkdir("made")
with open("mapped", "r+b") as file:
    mmap.mmap(file.fileno(), 0)[:3] = b"new"
assert read("new") == "new" and read("appended") == "oldmore" and read("truncated") == ""
assert not os.path.exists("deleted") and os.stat("moded").st_mode & 0o777 == 0o700
assert read("other") == "old" and os.path.isdir("made") and read("mapped") == "new"
print("changed")
"#;

/// The program and the files it changes.
fn changes(world: &World, folder: &str) -> String {
    for name in [
        "appended",
        "truncated",
        "deleted",
        "moded",
        "renamed",
        "mapped",
    ] {
        world.write(&format!("{folder}/{name}"), "old");
    }
    world.program(&format!("{folder}/changes"), CHANGES);
    format!("@{folder}/changes")
}

#[track_caller]
fn unchanged_by(world: &World, program: &str) {
    let before = tree(world);
    let run = world.ok(&["run", "--once", program]);
    assert_eq!(run.out, "changed\n", "{}", run.err);
    assert!(run.err.contains("disappear"), "{}", run.err);
    world.clean();
    assert_eq!(tree(world), before);
}

#[test]
#[ignore = "needs a real sandbox"]
fn nothing_of_a_disposable_run_stays() {
    let world = World::new("once-tree");
    let root = changes(&world, "home/Box");
    let child = changes(&world, "home/Box/kid");
    let alone = changes(&world, "home/Box/alone");
    world.ok(&["tag", "--define", "own", "--in", "@home/Box"]);
    world.ok(&["tag", "@home/Box/kid", "own"]);
    world.ok(&["tag", "@home/Box/alone", "no-share"]);
    for program in [&root, &child, &alone] {
        unchanged_by(&world, program);
    }
    // The same without internet.
    world.ok(&["tag", "@home/Box", "no-net"]);
    unchanged_by(&world, &root);
    // The control: without the option the changes stay.
    let before = tree(&world);
    world.ok(&["run", &root]);
    assert_ne!(tree(&world), before);
}

#[test]
#[ignore = "needs a real sandbox"]
fn an_allowed_folder_is_read_only() {
    let world = World::new("once-grant");
    world.program("home/Box/rw/probe", PROBE);
    world.write("home/Pics/file", "picture");
    world.ok(&["allow", "@home/Box/rw", "@home/Pics", "--rw"]);
    let ops = ["read::/access/Pics/file", "write::/access/Pics/new"];
    let mut command = world.crcr(&["run", "--once", "@home/Box/rw/probe", "--"]);
    command.args(ops);
    assert_eq!(world.answers(command, &ops), ["picture", "EROFS"]);
    assert!(!world.exists("home/Pics/new"));
    world.clean();
    assert_eq!(world.probe("home/Box/rw/probe", &ops), ["picture", "ok"]);
}

#[test]
#[ignore = "needs a real sandbox"]
fn home_is_empty_and_thrown_away() {
    let world = World::new("once-home");
    world.shell("home/Box/mark", "echo > \"$HOME/$1\"; ls -A \"$HOME\"");
    let home = |args: &[&str]| {
        let mut command = world.crcr(&["run"]);
        command.args(args);
        let run = world.start(command).finish();
        assert_eq!(run.code(), 0, "{}{}", run.out, run.err);
        world.clean();
        run.out
    };
    let program = world.at("home/Box/mark");
    let program = program.to_str().unwrap();
    assert_eq!(home(&[program, "--", "lasting"]), "lasting\n");
    let before = tree(&world);
    assert_eq!(home(&["--once", program, "--", "gone"]), "gone\n");
    assert_eq!(tree(&world), before);
    assert_eq!(home(&[program, "--", "next"]), "lasting\nnext\n");
}

/// A program that says `up` and waits for a line. A FIFO of the root would not do: below the
/// layer it is another pipe than the host's.
#[track_caller]
fn holding(world: &World, args: &[&str]) -> Launch {
    world.shell("home/Box/wait", "echo x > written; echo up; read _");
    let mut command = world.crcr(&["run"]);
    command.args(args).arg(world.at("home/Box/wait"));
    command.stdin(Stdio::piped());
    let holder = world.start(command);
    until(65, "the program", || holder.out().contains("up"));
    holder
}

#[track_caller]
fn release(mut holder: Launch) {
    let mut input = holder.child.stdin.take().unwrap();
    input.write_all(b"\n").unwrap();
    drop(input);
    let run = holder.finish();
    assert_eq!(run.code(), 0, "{}{}", run.out, run.err);
}

#[test]
#[ignore = "needs a real sandbox"]
fn a_disposable_run_is_alone_in_its_root() {
    let world = World::new("once-alone");
    world.shell("home/Box/end", "exit 0");
    world.shell("home/Box/unit/end", "exit 0");
    world.ok(&["tag", "@home/Box/unit", "no-net"]);
    for (first, second) in [
        (&[][..], &["--once"][..]),
        (&["--once"], &[]),
        (&["--once"], &["--once"]),
    ] {
        let holder = holding(&world, first);
        for program in ["@home/Box/end", "@home/Box/unit/end"] {
            let mut args = vec!["run", "--json"];
            args.extend(second);
            args.push(program);
            let refused = world.run(&args).refused(125, "running");
            assert!(refused.to_string().contains("wait"), "{refused}");
        }
        release(holder);
        // At once, and without `busy`.
        let mut args = vec!["run"];
        args.extend(second);
        args.push("@home/Box/unit/end");
        world.ok(&args);
        world.clean();
    }
}

#[test]
#[ignore = "needs a real sandbox"]
fn no_descriptor_leads_around_the_layer() {
    let world = World::new("once-fds");
    // Prints `real` if a folder it can reach is the host's own root.
    world.program(
        "home/Box/look",
        r#"#!/usr/bin/python3
import os, sys
real = (int(sys.argv[1]), int(sys.argv[2]))
def same(path):
    try:
        found = os.stat(path)
    except OSError:
        return False
    return (found.st_dev, found.st_ino) == real
for who in ["self", "1"]:
    try:
        names = os.listdir(f"/proc/{who}/fd")
    except PermissionError:
        print(who, "closed")
        continue
    print(who, "real" if any(same(f"/proc/{who}/fd/{n}") for n in names) else "none")
print("sandbox", "real" if same("/sandbox") else "other")
"#,
    );
    let root = world.at("home/Box").metadata().unwrap();
    let (dev, ino) = (root.dev().to_string(), root.ino().to_string());
    let program = world.at("home/Box/look");
    let look = |once: &[&str]| {
        let mut command = world.crcr(&["run"]);
        command
            .args(once)
            .arg(&program)
            .arg("--")
            .args([&dev, &ino]);
        let run = world.start(command).finish();
        assert_eq!(run.code(), 0, "{}{}", run.out, run.err);
        world.clean();
        run.out
    };
    // The control: without the option the folder inside is the host's.
    assert!(look(&[]).contains("sandbox real"));
    let out = look(&["--once"]);
    assert!(
        out.contains("sandbox other") && out.contains("self none"),
        "{out}"
    );
    assert!(out.contains("1 closed") || out.contains("1 none"), "{out}");
}

#[test]
#[ignore = "needs a real sandbox"]
fn planted_attributes_show_nothing_hidden() {
    let world = World::new("once-xattr");
    world.write("home/Box/Old/secret/s", "SECRET");
    world.write("home/Box/.crcr/k", "KEY");
    world.ok(&["tag", "@home/Box/Old/secret", "no-share"]);
    world.shell("home/Box/look", "cat x/s x/k y/s y/k f 2>&1; echo ran");
    world.write("home/Box/x/own", "1");
    world.write("home/Box/y/own", "1");
    world.write("home/Box/f", "");
    for (name, key, value) in [
        ("x", "redirect", "/Old/secret"),
        ("y", "redirect", "/.crcr"),
        ("x", "opaque", "n"),
        ("f", "redirect", "/.crcr/k"),
        ("f", "metacopy", ""),
    ] {
        let path: &Path = &world.at(&format!("home/Box/{name}"));
        let key = format!("user.overlay.{key}");
        setxattr(path, &key, value.as_bytes(), XattrFlags::empty()).unwrap();
    }
    // It may fail to read them; it must not show them.
    let out = world.ok(&["run", "--once", "@home/Box/look"]).out;
    assert!(out.ends_with("ran\n"), "{out}");
    assert!(!out.contains("SECRET") && !out.contains("KEY"), "{out}");
    world.clean();
}

#[test]
#[ignore = "needs a real sandbox"]
fn killed_or_stopped_leaves_the_folder_as_it_was() {
    let world = World::new("once-killed");
    world.shell(
        "home/Box/writer",
        "echo x >> log; echo up; while :; do echo x >> log; sleep 0.01; done",
    );
    world.shell("home/Box/end", "exit 0");
    // Makes the unit's folders, so that later runs add nothing.
    world.ok(&["run", "@home/Box/end"]);
    world.clean();
    let before = tree(&world);
    let start = || {
        let launch = world.start(world.crcr(&["run", "--once", "@home/Box/writer"]));
        until(65, "the writer", || launch.out().contains("up"));
        launch
    };
    for victim in [World::keeper, World::bwrap] {
        let launch = start();
        kill(victim(&world), Signal::KILL);
        assert_eq!(launch.finish().code(), 125);
        world.gone(10);
        assert_eq!(tree(&world), before);
        world.ok(&["run", "@home/Box/end"]);
        world.clean();
    }
    for client_dies in [true, false] {
        let launch = start();
        if client_dies {
            kill(launch.pid(), Signal::KILL);
        }
        world.ok(&["stop", "@home/Box"]);
        drop(launch);
        world.clean();
        assert_eq!(tree(&world), before);
        assert!(!world.exists("home/Box/log"));
    }
}

#[test]
#[ignore = "needs a real sandbox and Wine, about 30 s"]
fn a_disposable_run_keeps_nothing_of_windows() {
    const KEY: &str = r"HKCU\Software\crcrtest";
    let world = World::new("once-wine");
    // Copies of Wine's own programs stand for the user's.
    for (to, name) in [("shell", "cmd"), ("registry", "reg")] {
        let from = format!("/usr/lib64/wine-wow64/wine/x86_64-windows/{name}.exe");
        fs::copy(from, world.at(&format!("home/Box/{to}.exe"))).unwrap();
    }
    let run = |first: &[&str], program: &str, args: &[&str], code: i32| {
        let mut command = world.crcr(&["run"]);
        command
            .args(first)
            .arg(world.at(program))
            .arg("--")
            .args(args);
        let run = world.start(command).finish();
        assert_eq!(run.code(), code, "{}{}", run.out, run.err);
        world.gone(60);
        world.clean();
        run
    };
    let once = |args: &[&str], code: i32| {
        let before = tree(&world);
        let run = run(&["--once"], "home/Box/shell.exe", args, code);
        assert_eq!(tree(&world), before);
        run
    };

    // Without a prefix: Windows is prepared in memory, and the host gets nothing.
    let first = once(&["/c", "exit", "4"], 4);
    assert!(first.err.contains("thrown away"), "{}", first.err);
    assert!(!world.exists("home/Box/.crcr/units"));

    let add = |word| ["add", KEY, "/v", "kept", "/d", word, "/f"];
    run(&[], "home/Box/registry.exe", &add("lasting"), 0);
    // With one: the value is seen, and a change of it vanishes.
    let mut change = vec!["/c", "reg", "query", KEY, "&", "reg"];
    change.extend(add("disposable"));
    let second = once(&change, 0);
    assert!(second.out.contains("lasting"), "{}", second.out);
    assert!(!second.err.contains("thrown away"), "{}", second.err);
    let query = ["query", KEY, "/v", "kept"];
    let value = run(&[], "home/Box/registry.exe", &query, 0).out;
    assert!(
        value.contains("lasting") && !value.contains("disposable"),
        "{value}"
    );
}
