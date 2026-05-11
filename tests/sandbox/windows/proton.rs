//! Real Proton from the user's Steam. A new prefix costs about 324 MB, so one covers several criteria.
//! `cmd.exe` is used from drive C: only: by a Linux path it hangs. Without a display a program that
//! prints hangs too if `run` starts it, so what is started from drive C: writes to files.
use crate::sandbox::world::{Compositor, Launch, Run, World, below};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::os::unix::fs::{MetadataExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread::sleep;
use std::time::{Duration, Instant};

const KEY: &str = r"HKCU\Software\crcrtest";
/// `regedit` shows a dialog and waits if the name of the key is short.
const FULL: &str = r"HKEY_CURRENT_USER\Software\crcrtest";
const SHELL: &str = r"C:\windows\system32\cmd.exe";
const STEAM: &str = ".local/share/Steam/steamapps/common";

/// A world whose Steam has one Proton: the user's own. None, with a line, without one.
fn world(name: &str) -> Option<(World, PathBuf)> {
    let common = PathBuf::from(std::env::var_os("HOME")?).join(STEAM);
    let all = fs::read_dir(common).into_iter().flatten().flatten();
    let mut all: Vec<_> = all.map(|entry| entry.path()).collect();
    all.sort();
    let ready = |folder: &PathBuf| {
        let name = folder.file_name().unwrap().to_string_lossy().into_owned();
        name.starts_with("Proton") && folder.join("files/share/default_pfx").is_dir()
    };
    let Some(proton) = all.into_iter().find(ready) else {
        eprintln!("SKIPPED {name}: Steam has no Proton that was used once");
        return None;
    };
    let world = World::new(name);
    let common = world.at("home").join(STEAM);
    fs::create_dir_all(&common).unwrap();
    symlink(&proton, common.join(proton.file_name().unwrap())).unwrap();
    Some((world, proton))
}

/// Copies of Proton's own programs stand for the user's.
fn copy(world: &World, proton: &Path, name: &str, to: &str) {
    let from = format!("files/lib/wine/x86_64-windows/{name}.exe");
    fs::copy(proton.join(from), world.at("home/Box").join(to)).unwrap();
}

fn command(world: &World, file: &str, args: &[&str]) -> Command {
    let mut command = world.crcr(&["run", "--json", "--engine", "proton", file, "--"]);
    command.args(args).current_dir(world.at("home/Box"));
    command
}

fn run(world: &World, file: &str, args: &[&str]) -> Run {
    world.start(command(world, file, args)).finish()
}

#[track_caller]
fn ends(world: &World, file: &str, args: &[&str], code: i32) -> Run {
    let run = run(world, file, args);
    assert_eq!(run.code(), code, "{file} {args:?}: {}{}", run.out, run.err);
    run
}

fn prefix(world: &World) -> Option<PathBuf> {
    let units = fs::read_dir(world.at("home/Box/.crcr/units"));
    let mut all = units.into_iter().flatten().flatten();
    all.find_map(|unit| Some(unit.path().join("proton")).filter(|own| own.is_dir()))
}

fn marked(world: &World) -> bool {
    prefix(world).is_some_and(|own| own.join(".crcr-ready").exists())
}

fn proc(pid: i32, file: &str) -> String {
    let bytes = fs::read(format!("/proc/{pid}/{file}")).unwrap_or_default();
    String::from_utf8_lossy(&bytes).into_owned()
}

fn named(world: &World, name: &str) -> Option<i32> {
    // Without a socket there is no keeper yet.
    world.sockets().first()?;
    let mut all = below(world.keeper()).into_iter();
    all.find(|&pid| proc(pid, "comm").trim() == name)
}

/// `holder.exe`, a copy of `cscript.exe`, runs for longer than any test waits.
#[track_caller]
fn holding(world: &World) -> Launch {
    world.write("home/Box/hold.vbs", "WScript.Sleep 600000\r\n");
    let mut holder = world.start(command(world, "holder.exe", &["hold.vbs"]));
    holder.until("the first program", || named(world, "holder.exe").is_some());
    sleep(Duration::from_secs(2));
    let there = !holder.ended() && named(world, "holder.exe").is_some();
    assert!(there, "the holder has ended by itself: {}", holder.out());
    holder
}

/// The time limit of ADR 0001 section 3.5, with some seconds for a busy computer.
#[track_caller]
fn stop(world: &World, more: &[&str]) {
    let start = Instant::now();
    world.ok(&[&["stop", "@home/Box"], more].concat());
    let time = start.elapsed();
    println!("stop {more:?}: {time:?}");
    assert!(time < Duration::from_secs(14), "{time:?}");
}

/// R1, R2, R7.
#[test]
#[ignore = "needs a real sandbox and a Proton that Steam used once, about 60 s"]
fn programs_run_and_keep_their_registry() {
    let Some((world, proton)) = world("proton-runs") else {
        return;
    };
    let odd = "a dir/-k '$(x)' %PATH% & äöü.exe";
    fs::create_dir(world.at("home/Box/a dir")).unwrap();
    copy(&world, &proton, "reg", odd);
    copy(&world, &proton, "reg", "registry.exe");
    copy(&world, &proton, "regedit", "silent.exe");

    // R7: nothing is prepared for a refusal.
    run(&world, SHELL, &[]).refused(125, "no_drive_c");
    assert!(prefix(&world).is_none());

    // An own error, the text of a console program, the first start and the hint.
    let args = ["query", r"HKCU\Software\none"];
    let first = ends(&world, odd, &args, 1);
    assert!(first.out.contains("wine_first_start"), "{}", first.out);
    assert!(first.out.contains("hint_other_engine"), "{}", first.out);
    assert!(marked(&world));
    let data = r#"a "b"  c\ -d $(e) %PATH% ü"#;
    let args = ["add", KEY, "/v", "kept", "/d", data, "/f"];
    let second = ends(&world, odd, &args, 0);
    assert!(!second.out.contains("wine_first_start"), "{}", second.out);
    assert!(!second.out.contains("hint_other_engine"), "{}", second.out);
    world.gone(60);

    // R2, and a file without a console through `run`.
    let exports = [
        ("registry.exe", &["export", KEY, "text.reg", "/y"][..]),
        ("silent.exe", &["/e", "silent.reg", FULL]),
    ];
    for (file, args) in exports {
        ends(&world, file, args, 0);
        world.gone(60);
    }
    for file in ["text.reg", "silent.reg"] {
        // UTF-16 with a mark, so the console's code page plays no part.
        let bytes = fs::read(world.at("home/Box").join(file)).unwrap();
        let units = bytes.as_chunks::<2>().0.iter();
        let units: Vec<_> = units.map(|two| u16::from_le_bytes(*two)).collect();
        let text = String::from_utf16(&units).unwrap();
        let line = r#""kept"="a \"b\"  c\\ -d $(e) %PATH% ü""#;
        assert!(text.contains(line), "{file}: {text}");
    }
    let shown = ends(&world, "registry.exe", &["query", KEY], 0);
    let shown = format!("{}{}", shown.out, shown.err);
    assert!(shown.contains("kept"), "{shown}");
    world.gone(60);

    // R7.
    let args = ["/c", "echo", "hello", ">", "c.txt", "&", "exit", "7"];
    let on_c = ends(&world, SHELL, &args, 7);
    assert!(!on_c.out.contains("hint_other_engine"), "{}", on_c.out);
    assert_eq!(world.read("home/Box/c.txt").trim(), "hello");
    world.gone(60);

    // A newer Proton was here: nothing is touched.
    let own = prefix(&world).unwrap();
    let registry = || fs::read(own.join("pfx/user.reg")).unwrap();
    let before = registry();
    fs::write(own.join("version"), "99.0-1\n").unwrap();
    let args = ["query", KEY];
    let refused = ends(&world, "registry.exe", &args, 125);
    assert!(refused.err.contains("newer Proton"), "{}", refused.err);
    assert!(!refused.out.contains("hint_other_engine"));
    assert!(registry() == before);
    world.gone(60);
    world.clean();
}

/// R3, R5.
#[test]
#[ignore = "needs a real sandbox and a Proton that Steam used once, about 60 s"]
fn programs_share_a_server_and_stop_keeps_the_registry() {
    let Some((world, proton)) = world("proton-stop") else {
        return;
    };
    copy(&world, &proton, "cscript", "holder.exe");
    copy(&world, &proton, "regedit", "silent.exe");
    copy(&world, &proton, "reg", "registry.exe");
    for now in [false, true] {
        let word = if now { "now" } else { "grace" };
        let holder = holding(&world);
        let keeper = world.keeper();
        let args = ["add", KEY, "/v", "kept", "/d", word, "/f"];
        assert!(ends(&world, "registry.exe", &args, 0).joined());
        let seen = ends(&world, "registry.exe", &["query", KEY], 0);
        assert!(seen.joined());
        let text = format!("{}{}", seen.out, seen.err);
        assert!(text.contains(word), "{text}");
        let all = below(keeper);
        let server = |pid: &&i32| proc(**pid, "comm").starts_with("wineserver");
        assert_eq!(all.iter().filter(server).count(), 1);

        // The server writes by itself only after some time.
        sleep(Duration::from_secs(1));
        stop(&world, if now { &["--now"] } else { &[] });
        let ended = holder.finish();
        println!("after stop: {:?} {}", ended.status, ended.out);
        assert!(!ended.out.contains("hint_other_engine"), "{}", ended.out);
        world.clean();
        for pid in all {
            let exe = format!("/proc/{pid}/exe");
            assert!(!Path::new(&exe).exists(), "{pid} {}", proc(pid, "comm"));
        }
        // With `--now` the value is only written down, not promised.
        let after = run(&world, "registry.exe", &["query", KEY]);
        let text = format!("{}{}", after.out, after.err);
        println!("the registry after it: {text}");
        assert!(now || text.contains(word), "{text}");
        world.gone(60);
    }

    // B7: a program can make a later start hang, but not `stop`. Only `run` takes this lock.
    let lock = File::create(prefix(&world).unwrap().join("pfx.lock")).unwrap();
    lock.lock().unwrap();
    let mut hung = world.start(command(&world, "silent.exe", &["/e", "silent.reg", FULL]));
    hung.until("the sandbox", || !world.sockets().is_empty());
    sleep(Duration::from_secs(5));
    assert!(!hung.ended(), "{}", hung.out());
    assert!(!world.exists("home/Box/silent.reg"));
    stop(&world, &[]);
    hung.finish();
    world.clean();
}

/// R4.
#[test]
#[ignore = "needs a real sandbox and a Proton that Steam used once, about 30 s"]
fn an_interrupted_creation_is_done_again() {
    let Some((world, proton)) = world("proton-interrupted") else {
        return;
    };
    copy(&world, &proton, "reg", "registry.exe");
    let args = ["add", KEY, "/v", "kept", "/d", "x", "/f"];
    let mut first = world.start(command(&world, "registry.exe", &args));
    first.until("the creation", || {
        prefix(&world).is_some_and(|own| own.join("pfx").is_dir())
    });
    world.ok(&["stop", "--now", "@home/Box"]);
    first.finish();
    world.clean();
    assert!(!marked(&world));

    let again = ends(&world, "registry.exe", &args, 0);
    assert!(again.out.contains("wine_first_start"), "{}", again.out);
    assert!(marked(&world));
    world.gone(60);
    world.clean();
}

/// Everything in the folder that a write would change.
fn state(folder: &Path, all: &mut BTreeMap<PathBuf, (u64, i64, i64)>) {
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        let meta = path.symlink_metadata().unwrap();
        if meta.is_dir() {
            state(&path, all);
        }
        all.insert(path, (meta.size(), meta.mtime(), meta.mtime_nsec()));
    }
}

/// Files of the NVIDIA driver that programs could load. By name only: no library is loaded.
fn driver(name: &str) -> bool {
    let name = name.to_lowercase();
    let other = ["libcuda", "libnvcuvid", "libnvoptix"];
    name.contains("nvidia") || other.iter().any(|start| name.starts_with(start))
}

/// R6.
#[test]
#[ignore = "needs a real sandbox, KWin and a Proton that Steam used once, about 40 s"]
fn a_program_sees_no_steam_and_no_nvidia() {
    let Some((world, proton)) = world("proton-view") else {
        return;
    };
    let all = || {
        let mut all = BTreeMap::new();
        state(&proton, &mut all);
        all
    };
    let before = all();
    copy(&world, &proton, "notepad", "editor.exe");
    copy(&world, &proton, "reg", "registry.exe");
    let compositor = Compositor::new(&world);
    let mut command = command(&world, "editor.exe", &[]);
    command.env("WAYLAND_DISPLAY", &compositor.socket);
    let mut editor = world.start(command);
    editor.until("the editor", || named(&world, "editor.exe").is_some());
    sleep(Duration::from_secs(5));
    assert!(!editor.ended(), "the editor has ended: {}", editor.out());

    // Its own user namespace belongs to this user, so its view can be read from here.
    let pid = named(&world, "editor.exe").unwrap();
    let mounts = proc(pid, "mountinfo");
    let options = |place: &str| {
        let mut lines = mounts
            .lines()
            .map(|line| line.split(' ').collect::<Vec<_>>());
        let line = lines.find(|words| words[4] == place);
        let line = line.unwrap_or_else(|| panic!("{place}: {mounts}"));
        line[5].split(',').next().unwrap().to_string()
    };
    assert_eq!(options("/proton"), "ro");
    assert_eq!(options("/prefix"), "rw");
    let steam = |line: &str| line.split(' ').nth(4).unwrap().contains("Steam");
    assert!(!mounts.lines().any(steam), "{mounts}");
    let inside = |path: &str| PathBuf::from(format!("/proc/{pid}/root/{path}"));
    let names = |path: &str| -> Vec<String> {
        let all = fs::read_dir(inside(path)).into_iter().flatten();
        let all = all.map(|entry| entry.unwrap().file_name());
        all.map(|name| name.to_string_lossy().into_owned())
            .collect()
    };
    assert!(inside("proton/proton").is_file());
    let home = std::env::var("HOME").unwrap();
    assert!(!inside(&home).join(STEAM).exists());
    assert!(!inside("home/user").join(STEAM).exists());

    let nodes = names("dev");
    assert!(nodes.contains(&"null".to_string()));
    assert!(!nodes.iter().any(|name| name.starts_with("nvidia")));
    assert!(names("usr/lib64/nvidia").is_empty());
    assert!(names("usr/lib64").len() > 100);
    for folder in ["usr/lib64", "usr/lib", "usr/lib64/vdpau", "usr/lib64/gbm"] {
        for name in names(folder).iter().filter(|name| driver(name)) {
            let path = inside(folder).join(name);
            let meta = path.symlink_metadata().unwrap();
            // A cover is the null device or an empty folder.
            let empty = || fs::read_dir(&path).unwrap().next().is_none();
            assert!(!meta.is_file() && (!meta.is_dir() || empty()), "{path:?}");
        }
    }
    let mut read = 0;
    for pid in below(world.keeper()) {
        let maps = proc(pid, "maps");
        read += usize::from(!maps.is_empty());
        for file in maps.lines().filter_map(|line| line.rsplit_once('/')) {
            let name = file.1.to_lowercase();
            let bad = ["nvidia", "nvcuda", "nvngx"];
            assert!(!bad.iter().any(|part| name.contains(part)), "{pid} {name}");
        }
        for one in proc(pid, "environ").split('\0') {
            let bad = ["DXVK_ENABLE_NVAPI=", "NVIDIA_WINE_DLL_DIR=", "SteamGameId="];
            assert!(!bad.iter().any(|start| one.starts_with(start)), "{one}");
        }
    }
    assert!(read > 2);
    let own = prefix(&world).unwrap();
    for folder in ["system32", "syswow64"] {
        let folder = own.join("pfx/drive_c/windows").join(folder);
        let files = fs::read_dir(&folder).unwrap();
        let files = files.map(|file| file.unwrap().file_name().to_string_lossy().to_lowercase());
        let files: Vec<_> = files.collect();
        assert!(files.len() > 100, "{folder:?}");
        let bad = ["nvapi", "nvofapi", "nvngx"];
        let bad = |name: &&String| bad.iter().any(|start| name.starts_with(start));
        assert_eq!(files.iter().find(bad), None, "{folder:?}");
    }

    // The same command works in the program's own folder, so only the place is refused.
    let key = r"HKCU\Software";
    ends(
        &world,
        "registry.exe",
        &["export", key, r"Z:\sandbox\a.reg", "/y"],
        0,
    );
    let out = run(
        &world,
        "registry.exe",
        &["export", key, r"Z:\proton\a.reg", "/y"],
    );
    assert_ne!(out.code(), 0, "{}{}", out.out, out.err);
    assert!(before == all(), "the folder of Proton has changed");
    stop(&world, &[]);
    editor.finish();
    world.clean();
}
