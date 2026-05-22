use super::*;
use crate::engines::Engine;
use crate::launch::args::{Given, build_with, tests as args_tests};
use crate::launch::plan::tests::{NO, engine, games, planned, request};
use crate::policy::forbidden::tests::Tmp;
use std::fs::File;
use std::io::{Read, Seek, Write};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::ExitStatus;
use std::sync::mpsc::channel;

/// Any descriptor may stand for a pidfd: its end counts as the end of the box.
pub(in crate::launch) fn made(boxes: Vec<(Child, OwnedFd)>) -> Sound {
    Sound {
        socket: PathBuf::new(),
        boxes,
        _pipe: File::open("/dev/null").unwrap().into(),
    }
}

fn started(script: &str) -> (Child, OwnedFd) {
    let mut command = Command::new("/bin/sh");
    // In a group of its own, as `sys::spawn` does.
    let child = command
        .args(["-c", script])
        .process_group(0)
        .spawn()
        .unwrap();
    let pidfd = pidfd_open(Pid::from_child(&child), PidfdFlags::empty()).unwrap();
    (child, pidfd)
}

#[test]
fn names_of_sources() {
    let line = "36\tcrcr-out.monitor\tPipeWire\ts16le 2ch 48000Hz\tSUSPENDED\n";
    assert!(sources(b"").is_empty());
    assert_eq!(sources(line.as_bytes()), [SOURCE]);
    assert_eq!(
        sources(format!("{line}7\ta b\tx\n").as_bytes()),
        [SOURCE, "a b"]
    );
    assert_eq!(sources(b"1\t\xff\tx\n"), ["\u{fffd}"]);
    assert_eq!(sources(b"no tab\n"), ["no tab"]);
}

#[test]
fn only_denied_access_counts_as_refused() {
    let denied = "Failure: Access denied\n";
    let other = "Connection failure: Connection refused\n";
    for (code, text, expected) in [(1, denied, true), (1, other, false), (0, denied, false)] {
        let output = Output {
            status: ExitStatus::from_raw(code << 8),
            stdout: vec![],
            stderr: text.into(),
        };
        assert_eq!(refused(&output), expected, "{code} {text}");
    }
}

#[test]
fn versions() {
    const PREFIX: &str = "Linked with libpipewire ";
    let of = |number: &str| {
        let text = format!(
            "pipewire\nCompiled with libpipewire 9.9.9\nLinked with libpipewire {number}\n"
        );
        tools::version(text.as_bytes(), PREFIX)
    };
    for (text, number, enough) in [
        ("1.6.9", (1, 6, 9), true),
        ("1.3.80", (1, 3, 80), false),
        ("1.3.81", (1, 3, 81), true),
        ("0.3.65", (0, 3, 65), false),
    ] {
        assert_eq!(of(text), Some(number));
        assert_eq!(number >= OLDEST, enough, "{text}");
    }
    assert_eq!(of("1.4"), None);
    assert_eq!(tools::version(b"pipewire 1.6.9\n", PREFIX), None);
}

#[test]
fn boxes_get_only_what_they_need() {
    let shared = "--unshare-all --die-with-parent --cap-drop ALL --clearenv --ro-bind /usr /usr \
                  --symlink usr/bin /bin --symlink usr/lib /lib --symlink usr/lib64 /lib64 \
                  --proc /proc --dev /dev --tmpfs /tmp --setenv PATH /usr/bin --setenv HOME /tmp";
    let full = |more: &str| {
        let words = format!("{shared} {more}");
        let words = words.split(' ').filter(|word| !word.is_empty());
        words
            .map(|word| match word {
                "SERVE" => SERVE.to_string(),
                "READ" => READ.to_string(),
                word => word.to_string(),
            })
            .collect::<Vec<_>>()
    };
    let numbers = ["7", "8"].map(String::from);
    assert_eq!(
        server("/r/u/sound", &numbers, "/usr/bin/pw", "/usr/bin/wp"),
        full(
            "--bind /r/u/sound /tmp/rt --dir /tmp/core --setenv XDG_RUNTIME_DIR /tmp/core \
             --setenv PULSE_RUNTIME_PATH /tmp/core --add-seccomp-fd 7 --add-seccomp-fd 8 \
             -- /bin/sh -c SERVE sh /usr/bin/pw /usr/bin/wp"
        )
    );
    assert_eq!(
        reader("/r/u/sound", "/r/pulse", "/usr/bin/pacat"),
        full(
            "--ro-bind /r/u/sound/out /tmp/out --ro-bind /r/pulse /tmp/host \
             --setenv PULSE_SERVER unix:/tmp/host/native -- /bin/sh -c READ /tmp/out \
             /usr/bin/pacat -p --raw --format=s16le --rate=48000 --channels=2 --latency-msec=60 \
             --client-name=CRCR --stream-name=CRCR"
        )
    );
    assert_eq!(
        question("/r/u/sound", "/usr/bin/pactl", &["list", "short"]),
        full(
            "--ro-bind /r/u/sound/native /tmp/pulse --setenv PULSE_SERVER unix:/tmp/pulse \
             -- /usr/bin/pactl list short"
        )
    );
}

#[test]
fn settings_of_the_server() {
    let count = |text: &str| SETTINGS.matches(text).count();
    assert_eq!(count("pulse.allow-module-loading = false"), 1);
    assert_eq!(count("quirks = [ block-record-stream ]"), 1);
    assert_eq!(count("libpipewire-module-pipe-tunnel"), 1);
    assert_eq!(count("tunnel.mode ="), 1);
    assert_eq!(count("tunnel.mode = sink"), 1);
    assert_eq!(count("pipe.filename = \"/tmp/rt/out\""), 1);
    for text in ["pulse-tunnel", "alsa", "module-rt", "/tmp/host"] {
        assert_eq!(count(text), 0, "{text}");
    }
}

#[test]
fn a_dead_player_starts_again_and_nobody_waits() {
    let tmp = Tmp::new("launch-sound", "read");
    let dir = File::open(tmp.at("")).unwrap();
    std::fs::set_permissions(
        tmp.at(""),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    let _pipe = pipe(dir.as_fd()).unwrap();
    let (fifo, notes) = (tmp.at("sound/out"), tmp.at("notes"));
    // As the server's module holds it.
    let held = File::options().read(true).write(true).open(&fifo).unwrap();
    let write = || {
        let (mut out, (done, wait)) = (held.try_clone().unwrap(), channel());
        std::thread::spawn(move || {
            out.write_all(&vec![1; 1 << 20]).unwrap();
            let _ = done.send(());
        });
        wait.recv_timeout(Duration::from_secs(10))
            .expect("the writer waits");
    };
    let mut command = Command::new("/bin/sh");
    command.args(["-c", READ]).arg(&fifo);
    // The player gets the name of the FIFO as its last argument.
    command.args(["/bin/sh", "-c", r#"[ -p "$1" ] && date +%s%N >> "$0""#]);
    let mut reader = made(vec![]);
    let child = command.arg(&notes).spawn().unwrap();
    let pidfd = pidfd_open(Pid::from_child(&child), PidfdFlags::empty()).unwrap();
    reader.boxes.push((child, pidfd));

    let begin = Instant::now();
    write();
    assert!(begin.elapsed() < Duration::from_secs(3), "not during it");
    std::thread::sleep(Duration::from_millis(5500).saturating_sub(begin.elapsed()));
    write();
    let notes = std::fs::read_to_string(&notes).unwrap();
    let times: Vec<u64> = notes
        .lines()
        .map(|line| line.parse::<u64>().unwrap() / 1_000_000)
        .collect();
    assert_eq!(times.len(), 4, "{times:?}");
    for two in times.windows(2) {
        assert!((950..1900).contains(&(two[1] - two[0])), "{times:?}");
    }
}

#[test]
fn a_new_fifo_replaces_what_is_there() {
    let tmp = Tmp::new("launch-sound", "pipe");
    let dir = File::open(tmp.at("")).unwrap();
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o700);
    std::fs::create_dir(tmp.at("sound")).unwrap();
    std::fs::set_permissions(tmp.at("sound"), mode).unwrap();
    let victim = tmp.file("victim", "kept");
    for name in ["out", "native"] {
        std::os::unix::fs::symlink(&victim, tmp.at("sound").join(name)).unwrap();
    }
    pipe(dir.as_fd()).unwrap();
    let kind = tmp.at("sound/out").symlink_metadata().unwrap().file_type();
    assert!(std::os::unix::fs::FileTypeExt::is_fifo(&kind));
    assert!(tmp.at("sound/native").symlink_metadata().is_err());
    assert_eq!(std::fs::read_to_string(&victim).unwrap(), "kept");
}

#[test]
fn both_boxes_end_and_are_reaped() {
    let sound = made(vec![
        started("exec sleep 60"),
        started("kill -STOP $$; sleep 60"),
    ]);
    let pids: Vec<u32> = sound.boxes.iter().map(|(child, _)| child.id()).collect();
    assert!(sound.end() && sound.end());
    assert_eq!(sound.pidfds().count(), 2);
    let there = |pid: &u32| Path::new(&format!("/proc/{pid}")).exists();
    assert!(pids.iter().all(there), "reaped too early");
    drop(sound);
    assert!(!pids.iter().any(there), "not reaped");

    let sound = made(vec![started("exec sleep 60")]);
    let pid = sound.boxes[0].0.id();
    drop(sound);
    assert!(!there(&pid), "not ended");
}

/// As a `bwrap` that has just started: its child does not end with it.
#[test]
fn the_child_of_a_box_ends_too() {
    let (mut mine, theirs) = std::io::pipe().unwrap();
    let mut command = Command::new("/bin/sh");
    command
        .args(["-c", "sleep 60 & echo; wait"])
        .process_group(0);
    let child = command.stdout(theirs).spawn().unwrap();
    drop(command);
    mine.read_exact(&mut [0]).unwrap();
    let pidfd = pidfd_open(Pid::from_child(&child), PidfdFlags::empty()).unwrap();
    assert!(made(vec![(child, pidfd)]).end());
    // The end of the pipe comes when nobody holds it any more.
    let mut fds = [PollFd::new(&mine, PollFlags::IN)];
    let until = Instant::now() + Duration::from_secs(5);
    assert_eq!(poll_until(&mut fds, until), Ok(1), "the child still runs");
}

#[test]
fn a_server_that_ends_is_noticed_at_once() {
    let begin = Instant::now();
    let until = begin + READY;
    let (mut child, pidfd) = started("exit 1");
    assert_eq!(
        ready(&pidfd, until, Vec::new),
        Err("the sound server ended")
    );
    assert!(begin.elapsed() < Duration::from_secs(2));
    child.wait().unwrap();
}

#[test]
fn ready_means_only_the_own_source() {
    let server = made(vec![started("exec sleep 60")]);
    let asked = |answers: &[&[&str]]| {
        let mut answers = answers.iter();
        let until = Instant::now() + Duration::from_millis(400);
        ready(&server.boxes[0].1, until, || {
            let names = answers.next().copied().unwrap_or_default();
            names.iter().map(|name| name.to_string()).collect()
        })
    };
    assert_eq!(asked(&[&[], &["stand-in"], &[SOURCE]]), Ok(()));
    assert_eq!(asked(&[]), Err("the sound server is not ready"));
    let more = asked(&[&[SOURCE, "mic"]]);
    assert_eq!(more, Err("the sound server shows other sources"));
}

#[test]
fn hosts_without_a_server() {
    let tmp = Tmp::new("launch-sound", "host");
    let none = Err("no host sound socket");
    assert_eq!(answering(Path::new("")), none);
    assert_eq!(answering(&tmp.at("")), none);
    let native = tmp.at("pulse/native");
    tmp.folder("pulse");
    assert_eq!(answering(&tmp.at("")), none);
    tmp.file("pulse/native", "");
    assert_eq!(answering(&tmp.at("")), none);
    std::fs::remove_file(&native).unwrap();
    tmp.node("pulse/socket", FileType::Socket);
    tmp.link("socket", "pulse/native");
    assert_eq!(answering(&tmp.at("")), none);
    std::fs::remove_file(&native).unwrap();
    // Nobody listens.
    tmp.node("pulse/native", FileType::Socket);
    let silent = Err("the host's sound server does not answer");
    assert_eq!(answering(&tmp.at("")), silent);
}

#[test]
fn alsa_programs_use_the_same_socket() {
    let tmp = Tmp::new("launch-sound", "alsa");
    let mut plan = planned(
        games(&tmp, &[(".", NO)]),
        ".",
        &[],
        engine(Engine::Native, ""),
    );
    let host = args_tests::host(&tmp);
    let given = Given {
        sound: Some(Path::new("/r/s")),
        ..Given::default()
    };
    let text = |plan: &_, given: &Given| {
        let mut bwrap = build_with(plan, given, &host).unwrap();
        let at = bwrap
            .args
            .iter()
            .position(|arg| arg == "/etc/asound.conf")?;
        assert_eq!(
            bwrap.args[at - 4..at - 1],
            ["--perms", "0444", "--ro-bind-data"]
        );
        let closed = (bwrap.args.windows(2)).position(|two| two == ["--remount-ro", "/etc"]);
        assert!(closed.unwrap() > at);
        let number: usize = bwrap.args[at - 1][1..].parse().unwrap();
        let mut file = File::from(bwrap.files.remove(number));
        let mut text = String::new();
        file.rewind().unwrap();
        file.read_to_string(&mut text).unwrap();
        Some(text)
    };
    assert_eq!(text(&plan, &given), None);
    let folders = ["lib64", "lib/x86_64-linux-gnu", "lib"];
    for folder in folders {
        let name = format!("sys/usr/{folder}/alsa-lib/libasound_module_pcm_pulse.so");
        let plugin = tmp.file(name, "");
        let expected = "pcm.!default { type pulse }\nctl.!default { type pulse }\n";
        assert_eq!(text(&plan, &given).as_deref(), Some(expected), "{folder}");
        assert_eq!(text(&plan, &Given::default()), None);
        if folder != "lib" {
            std::fs::remove_file(plugin).unwrap();
        }
    }
    plan.request = request(&plan.request.file);
    plan.request.viewer = true;
    assert_eq!(text(&plan, &given), None);
}
