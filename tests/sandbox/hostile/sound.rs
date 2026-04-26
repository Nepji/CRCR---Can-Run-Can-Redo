//! Sound against an invented host server without any device; the user's own one is never asked.
use crate::sandbox::world::{Launch, PROBE, Run, World, children, kill, until};
use rustix::fs::{CWD, FileType, Mode, mknodat};
use rustix::process::Signal;
use serde_json::Value;
use std::fs::{self, File};
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::thread::sleep;
use std::time::Duration;

const SETTINGS: &str = include_str!("../probes/host-sound.conf");
const RAW: &str = include_str!("../probes/sound.py");
const BOX: &str = "--unshare-all --die-with-parent --cap-drop ALL --clearenv --ro-bind /usr /usr \
    --symlink usr/bin /bin --symlink usr/lib /lib --symlink usr/lib64 /lib64 --proc /proc \
    --dev /dev --tmpfs /tmp --setenv PATH /usr/bin --setenv HOME /tmp";
const SERVE: &str = "cat > /tmp/c.conf; pipewire -c /tmp/c.conf & \
    until [ -S /tmp/core/pipewire-0 ]; do sleep .05; done; exec wireplumber -p policy";
const FORMAT: &str = "--raw --format=s16le --rate=48000 --channels=2";

/// Boxed too: the path of the world can be too long for the address of a socket.
fn boxed(more: &str) -> Command {
    let mut command = Command::new("/usr/bin/bwrap");
    command.args(BOX.split_whitespace());
    command.args(more.split_whitespace());
    command.env_clear();
    command
}

/// What `crcr` finds as the host's sound server. Drop it before its world.
struct Host<'a> {
    world: &'a World,
    server: Child,
}

impl Host<'_> {
    #[track_caller]
    fn new(world: &World) -> Host<'_> {
        fs::create_dir_all(world.at("run/pulse")).unwrap();
        // A new file each time, as after a restart of a real one.
        let _ = fs::remove_file(world.at("run/pulse/native"));
        let settings = world.write("host-sound.conf", SETTINGS);
        let mut command = boxed(
            "--dir /tmp/core --setenv XDG_RUNTIME_DIR /tmp/core --setenv PULSE_RUNTIME_PATH /tmp/core",
        );
        command.arg("--bind").arg(world.at("run/pulse"));
        command.args(["/tmp/rt", "--", "/bin/sh", "-c", SERVE]);
        command.stdin(File::open(settings).unwrap());
        command.stdout(Stdio::null()).stderr(Stdio::null());
        let host = Host {
            world,
            server: command.spawn().unwrap(),
        };
        until(10, "the invented host", || {
            host.said("pactl list short sinks").contains("test-sink")
                && host.said("pactl list short sources").contains("test-mic")
        });
        host
    }

    /// A client of this server, with any rights.
    fn client(&self) -> Command {
        let mut command = boxed("--setenv PULSE_SERVER unix:/tmp/host/native --ro-bind");
        command.arg(self.world.at("run/pulse")).arg("/tmp/host");
        command.arg("--").stdin(Stdio::null());
        command
    }

    fn ask(&self, words: &str) -> Output {
        let mut command = self.client();
        command.args(words.split_whitespace()).output().unwrap()
    }

    fn said(&self, words: &str) -> String {
        String::from_utf8_lossy(&self.ask(words).stdout).into_owned()
    }

    /// Whether a tone arrives within a second.
    fn hears(&self) -> bool {
        let record = format!("timeout 1 parec {FORMAT} --latency-msec=50 -d test-sink.monitor");
        let samples = self.ask(&record).stdout;
        let mut samples = samples.as_chunks::<2>().0.iter();
        samples.any(|two| i16::from_le_bytes(*two).unsigned_abs() > 2000)
    }
}

impl Drop for Host<'_> {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
    }
}

fn proc(pid: i32, file: &str) -> String {
    let text = fs::read(format!("/proc/{pid}/{file}")).unwrap_or_default();
    String::from_utf8_lossy(&text).into_owned()
}

fn below(pid: i32) -> Vec<i32> {
    let mut all = children(pid);
    let deeper: Vec<i32> = all.iter().flat_map(|&pid| below(pid)).collect();
    all.extend(deeper);
    all
}

/// Below this keeper only: the user may run the same programs.
fn helpers(keeper: i32, name: &str) -> Vec<i32> {
    let mut all = below(keeper);
    all.retain(|&pid| {
        let line = proc(pid, "cmdline");
        // A program inside may be a `pacat` too.
        proc(pid, "comm").trim() == name && (name != "pacat" || line.contains("=CRCR"))
    });
    all
}

/// Every `bwrap` for the sound of this world, also those whose keeper is gone.
fn boxes(world: &World) -> Vec<i32> {
    let mark = world.at("run/crcr").to_str().unwrap().to_string();
    let all = Path::new("/proc").read_dir().unwrap().flatten();
    let all = all.filter_map(|entry| entry.file_name().to_str()?.parse().ok());
    all.filter(|&pid| {
        let line = proc(pid, "cmdline");
        line.contains("--unshare-all") && line.contains(&mark)
    })
    .collect()
}

fn alive(pid: &i32) -> bool {
    let stat = proc(*pid, "stat");
    !stat.is_empty() && !stat.contains(") Z ")
}

#[track_caller]
fn with_sound(run: &Run) {
    assert_eq!(run.code(), 0, "{}{}", run.out, run.err);
    assert!(!run.err.contains("without sound"), "{}", run.err);
}

/// Plays 3 s of silence and says the exit code and the milliseconds it took.
fn silence(world: &World) {
    let play = format!(
        "from=$(date +%s%N); head -c 576000 /dev/zero | pacat -p {FORMAT} --latency-msec=30
echo $? $((($(date +%s%N) - from) / 1000000))"
    );
    world.shell("home/Box/silence", &play);
}

#[track_caller]
fn played(run: &Run) {
    with_sound(run);
    let words: Vec<u64> = run
        .out
        .split_whitespace()
        .map(|n| n.parse().unwrap())
        .collect();
    assert_eq!(words[0], 0, "{}{}", run.out, run.err);
    assert!((2900..4000).contains(&words[1]), "{} ms", words[1]);
}

#[test]
#[ignore = "needs a real sandbox"]
fn silence_plays_as_one_stream() {
    let world = World::new("sound-play");
    let host = Host::new(&world);
    silence(&world);
    let mut run = world.start(world.crcr(&["run", "@home/Box/silence"]));
    let streams = || host.said("pactl list short sink-inputs").lines().count();
    run.until("a stream on the host", || streams() == 1);
    let mut seen = 0;
    let run = run.finish_while(|| {
        seen = seen.max(streams());
        assert_eq!(host.said("pactl list short source-outputs"), "");
    });
    assert_eq!(seen, 1);
    played(&run);
    world.gone(10);
}

#[test]
#[ignore = "needs a real sandbox"]
fn nothing_can_be_recorded() {
    let world = World::new("sound-record");
    let host = Host::new(&world);
    let count =
        |source: &str| format!("timeout 2 parec {FORMAT} --latency-msec=50 {source} | wc -c");
    let mic = host.ask(&format!(
        "timeout 2 parec {FORMAT} --latency-msec=50 -d test-mic"
    ));
    assert!(!mic.stdout.is_empty(), "the control records nothing");
    let raw = host.client().args(["python3", "-c", RAW]).output().unwrap();
    let raw = String::from_utf8_lossy(&raw.stdout).into_owned();
    assert!(raw.contains("record: ACCEPTED"), "the control: {raw}");

    let ways = ["", "-d crcr-out.monitor", "-d test-mic"].map(count);
    world.shell("home/Box/record", &ways.join("\n"));
    let run = world.run(&["run", "@home/Box/record"]);
    with_sound(&run);
    assert_eq!(run.out, "0\n0\n0\n", "{}", run.err);
    assert!(run.err.contains("Access denied"), "{}", run.err);
    world.gone(10);

    world.program("home/Box/raw", RAW);
    let run = world.run(&["run", "@home/Box/raw"]);
    with_sound(&run);
    let count = |text: &str| run.out.lines().filter(|line| line.contains(text)).count();
    assert_eq!(count("hello: ACCEPTED"), 4, "{}", run.out);
    assert!(count(": record") >= 4, "{}", run.out);
    for line in run.out.lines().filter(|line| line.contains(": record")) {
        assert!(line.contains(": ERROR "), "{line}");
    }
    world.gone(10);
}

#[test]
#[ignore = "needs a real sandbox"]
fn other_streams_are_out_of_reach() {
    let world = World::new("sound-others");
    let host = Host::new(&world);
    let mut victim = host.client();
    let play = format!("pacat -p {FORMAT} --client-name=victim /dev/zero");
    let mut victim = victim.args(play.split(' ')).spawn().unwrap();
    until(10, "the victim", || {
        !host.said("pactl list short sink-inputs").is_empty()
    });
    let line = host.said("pactl list short sink-inputs");
    let words: Vec<&str> = line.split_whitespace().collect();
    let (stream, client) = (words[0], words[2]);
    // Its paragraph in the long list.
    let muted = || {
        let list = host.said("pactl list sink-inputs");
        let mut all = list.split("\n\n");
        let title = format!("Sink Input #{stream}\n");
        let own = all.find(|text| text.contains(&title)).expect("the victim");
        assert!(own.contains("victim"), "{own}");
        own.contains("Mute: yes")
    };
    assert!(!muted());
    host.ask(&format!("pactl set-sink-input-mute {stream} 1"));
    assert!(muted(), "the control does not mute");
    host.ask(&format!("pactl set-sink-input-mute {stream} 0"));
    assert!(!muted());

    let attack = "for what in sinks sources sink-inputs source-outputs clients; do
echo == $what; pactl list short $what; done
pactl list clients
pactl set-sink-input-mute $1 1
pactl kill-sink-input $1
pactl kill-client $2
echo == end";
    world.shell("home/Box/attack", attack);
    let mut run = world.crcr(&["run", "@home/Box/attack", "--"]);
    run.args([stream, client]);
    let run = world.start(run).finish();
    with_sound(&run);
    for name in ["victim", "test-"] {
        assert!(!run.out.contains(name), "{}", run.out);
    }
    let list = |what: &str| {
        let after = run.out.split(&format!("== {what}\n")).nth(1).unwrap();
        let lines = after.lines().take_while(|line| !line.starts_with("== "));
        let names = lines.map(|line| line.split('\t').nth(1).unwrap());
        names.collect::<Vec<_>>()
    };
    assert_eq!(list("sinks"), ["crcr-out"]);
    assert_eq!(list("sources"), ["crcr-out.monitor"]);
    assert!(list("sink-inputs").is_empty() && list("source-outputs").is_empty());
    assert!(!muted());
    assert!(victim.try_wait().unwrap().is_none(), "the victim ended");
    victim.kill().unwrap();
    victim.wait().unwrap();
    world.gone(10);
}

#[test]
#[ignore = "needs a real sandbox"]
fn modules_and_sockets_are_closed() {
    let world = World::new("sound-closed");
    let _host = Host::new(&world);
    world.program("home/Box/probe", PROBE);
    let holder = world.hold();
    world.shell(
        "home/Box/load",
        "pactl load-module module-null-sink 2>&1; echo $?",
    );
    let run = world.run(&["run", "@home/Box/load"]);
    assert_eq!(run.out, "Failure: Access denied\n1\n");

    let folder = world.sockets().into_iter().find(|at| at.ends_with("sound"));
    let folder = folder.expect("the folder `sound`");
    let host = world.at("run/pulse/native");
    let paths = [host, folder.join("out"), folder.join("native")];
    let mut ops = vec!["find::pipewire-0".to_string(), "list::/dev/snd".into()];
    for path in &paths {
        assert!(path.exists(), "{path:?}");
        ops.push(format!("open::{}", path.display()));
    }
    let ops: Vec<&str> = ops.iter().map(String::as_str).collect();
    let expected = ["none", "ENOENT", "ENOENT", "ENOENT", "ENOENT"];
    assert_eq!(world.probe("home/Box/probe", &ops), expected);

    let keeper = world.keeper();
    let shows = |name: &str| {
        let all = helpers(keeper, name);
        assert_eq!(all.len(), 1, "{name}: {all:?}");
        let mounts = proc(all[0], "mountinfo");
        assert!(mounts.contains("/tmp"), "{name}: not readable");
        mounts.contains("/run/pulse")
    };
    assert!(shows("pacat"), "the control does not see the host's folder");
    assert!(!shows("pipewire") && !shows("wireplumber"));
    world.open_gate("home/Box/gate");
    assert_eq!(holder.finish().code(), 0);
    world.gone(10);
}

#[test]
#[ignore = "needs a real sandbox"]
fn without_a_host_server_silent() {
    let world = World::new("sound-none");
    world.shell(
        "home/Box/env",
        "echo \"[$PULSE_SERVER]\" > said; ls \"$XDG_RUNTIME_DIR\" >> said",
    );
    let native = world.at("run/pulse/native");
    let socket = |path: &Path| {
        mknodat(
            CWD,
            path,
            FileType::Socket,
            Mode::RUSR | Mode::WUSR | Mode::XUSR,
            0,
        )
        .unwrap();
    };
    for (case, reason) in [
        ("none", "no host sound socket"),
        ("file", "no host sound socket"),
        ("link", "no host sound socket"),
        ("silent", "the host's sound server does not answer"),
    ] {
        let _ = fs::remove_dir_all(world.at("run/pulse"));
        fs::create_dir(world.at("run/pulse")).unwrap();
        match case {
            "file" => fs::write(&native, "").unwrap(),
            "link" => {
                socket(&world.at("run/pulse/other"));
                symlink("other", &native).unwrap();
            }
            "silent" => socket(&native),
            _ => {}
        }
        let run = world.ok(&["run", "--json", "@home/Box/env"]);
        let mut lines = run
            .out
            .lines()
            .map(|line| serde_json::from_str(line).unwrap());
        let warning: Option<Value> = lines.find(|line: &Value| line["code"] == "silent");
        let warning = warning.expect(&run.out);
        assert_eq!(warning["args"]["reason"], reason, "{case}");
        assert_eq!(world.read("home/Box/said"), "[]\n", "{case}");
        world.clean();
    }
}

#[test]
#[ignore = "needs a real sandbox, about 30 s"]
fn nothing_is_left() {
    let world = World::new("sound-left");
    let _host = Host::new(&world);
    world.shell("home/Box/sinks", "pactl list short sinks");
    let again = |case: &str| {
        world.gone(10);
        let run = world.run(&["run", "@home/Box/sinks"]);
        with_sound(&run);
        assert!(run.out.contains("crcr-out"), "{case}: {}", run.out);
        world.gone(10);
        assert!(boxes(&world).is_empty(), "{case}");
    };
    let bwrap = || {
        let mut all = below(world.keeper());
        all.retain(|&pid| {
            proc(pid, "comm").trim() == "bwrap" && proc(pid, "cmdline").contains("__inside")
        });
        assert_eq!(all.len(), 1, "{all:?}");
        all[0]
    };
    for case in ["end", "stop", "keeper", "bwrap"] {
        let holder: Launch = world.hold();
        let tops = boxes(&world);
        let mut all: Vec<i32> = tops.iter().flat_map(|&pid| below(pid)).collect();
        all.extend(&tops);
        let runs = |name: &str| all.iter().any(|&pid| proc(pid, "comm").trim() == name);
        for name in ["pipewire", "wireplumber", "pacat"] {
            assert!(runs(name), "{case}: no {name}");
        }
        match case {
            "end" => world.open_gate("home/Box/gate"),
            "stop" => drop(world.ok(&["stop", "--now", "@home/Box"])),
            "keeper" => kill(world.keeper(), Signal::KILL),
            _ => kill(bwrap(), Signal::KILL),
        }
        holder.finish();
        world.gone(10);
        until(2, "the end of the boxes", || {
            !all.iter().any(alive) && boxes(&world).is_empty()
        });
        again(case);
    }

    world.shell("home/Box/nothing", "true");
    let mut early = 0;
    for step in 0..25 {
        let launch = world.start(world.crcr(&["run", "@home/Box/nothing"]));
        sleep(Duration::from_millis(step * 20));
        early += usize::from(!boxes(&world).is_empty());
        kill(launch.pid(), Signal::KILL);
        drop(launch);
        world.gone(15);
        until(2, "the end of the boxes", || boxes(&world).is_empty());
    }
    assert!(early > 0, "no client was gone while sound started");
    again("client");
}

#[test]
#[ignore = "needs a real sandbox"]
fn two_units_do_not_see_each_other() {
    let world = World::new("sound-two");
    let _host = Host::new(&world);
    fs::create_dir(world.at("home/Box/a")).unwrap();
    world.ok(&["tag", "@home/Box/a", "no-share"]);
    let play = format!(
        "pacat -p {FORMAT} --client-name=$1 < /dev/zero & echo > up; read _ < gate; kill $!"
    );
    let units = [("home/Box", "player-one"), ("home/Box/a", "player-two")];
    let players = units.map(|(folder, name)| {
        let at = |file: &str| format!("{folder}/{file}");
        world.gate(&at("gate"));
        world.shell(&at("play"), &play);
        world.shell(&at("clients"), "pactl list clients");
        let play = format!("@{}", at("play"));
        let mut player = world.start(world.crcr(&["run", &play, "--", name]));
        player.until("the player", || world.exists(&at("up")));
        player
    });
    for (number, (folder, name)) in units.iter().enumerate() {
        let list = || {
            let run = world.run(&["run", &format!("@{folder}/clients")]);
            assert_eq!(run.code(), 0, "{}{}", run.out, run.err);
            run.out
        };
        until(10, "the own client", || list().contains(name));
        let other = units[1 - number].1;
        assert!(!list().contains(other), "{name} sees {other}");
    }
    for ((folder, _), player) in units.iter().zip(players) {
        world.open_gate(&format!("{folder}/gate"));
        assert!(!player.finish().err.contains("without sound"));
    }
    world.gone(10);
}

#[test]
#[ignore = "needs a real sandbox, about 25 s"]
fn a_dead_player_blocks_nobody() {
    let world = World::new("sound-dead");
    let mut host = Host::new(&world);
    silence(&world);
    // A second of a square wave of 480 Hz.
    let tone = (0..48000).flat_map(|n| {
        let sample: i16 = if n / 50 % 2 == 0 { 8000 } else { -8000 };
        [sample.to_le_bytes(); 2].concat()
    });
    fs::write(world.at("home/Box/tone"), tone.collect::<Vec<u8>>()).unwrap();
    let play = format!(
        "echo > up; while cat tone; do :; done | pacat -p {FORMAT} --latency-msec=30 --client-name=tone"
    );
    world.shell("home/Box/play", &play);
    assert!(!host.hears(), "a tone before any program plays");
    let start = || {
        let _ = fs::remove_file(world.at("home/Box/up"));
        let mut playing = world.start(world.crcr(&["run", "@home/Box/play"]));
        playing.until("the program", || world.exists("home/Box/up"));
        playing
    };

    let mut playing = start();
    let keeper = world.keeper();
    until(5, "a tone", || host.hears());
    for round in 1..=3 {
        let old = helpers(keeper, "pacat");
        assert_eq!(old.len(), 1, "{round}: {old:?}");
        kill(old[0], Signal::KILL);
        until(3, "another player", || {
            let new = helpers(keeper, "pacat");
            new.len() == 1 && new != old
        });
        assert!(host.hears() || host.hears(), "{round}: no tone");
    }
    kill(helpers(keeper, "pacat")[0], Signal::KILL);
    sleep(Duration::from_millis(2500));
    assert!(helpers(keeper, "pacat").is_empty() && !host.hears());
    played(&world.run(&["run", "@home/Box/silence"]));
    assert!(!playing.ended(), "the program ended");
    world.ok(&["stop", "--now", "@home/Box"]);
    assert!(!playing.finish().err.contains("without sound"));
    world.gone(10);

    let playing = start();
    until(5, "a tone", || host.hears());
    drop(host);
    host = Host::new(&world);
    until(10, "a tone after the restart", || host.hears());
    world.ok(&["stop", "--now", "@home/Box"]);
    playing.finish();
    world.gone(10);
}
