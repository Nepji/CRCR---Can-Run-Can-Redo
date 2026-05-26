//! The escape self-test of `crcr doctor`. Its listeners are reached from this host only.
use crate::sandbox::world::{World, kill, until};
use rustix::process::Signal;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::net::{TcpListener, UdpSocket};
use std::os::fd::AsRawFd;
use std::os::linux::net::SocketAddrExt;
use std::os::unix::fs::{MetadataExt, symlink};
use std::os::unix::net::{SocketAddr, UnixListener};
use std::path::{Path, PathBuf};
use std::process::Stdio;

const PYTHON: &str = "/usr/bin/python3";

/// Folders that a run could leave: of the self-test in the home and `/tmp`, and the runtime ones.
fn left(world: &World) -> BTreeSet<PathBuf> {
    let all = |at: &Path| fs::read_dir(at).into_iter().flatten().flatten();
    let own = [world.at("home"), "/tmp".into()]
        .into_iter()
        .flat_map(|at| {
            all(&at)
                .filter(|entry| {
                    entry
                        .file_name()
                        .as_encoded_bytes()
                        .starts_with(b"crcr-doctor-")
                })
                .map(|entry| entry.path())
        });
    own.chain(all(&world.at("run/crcr")).map(|entry| entry.path()))
        .collect()
}

/// The user's settings, byte for byte.
fn settings(world: &World) -> [String; 2] {
    ["config/crcr/sandboxes.toml", "config/crcr/access.toml"].map(|file| world.read(file))
}

/// The test folder of the run that is going on, once all its files are written.
fn folder(world: &World) -> Option<PathBuf> {
    left(world).into_iter().find(|path| {
        // Made executable last of all.
        let script = fs::metadata(path.join("box/closed/probe.sh"));
        path.starts_with(world.at("home")) && script.is_ok_and(|file| file.mode() & 0o100 != 0)
    })
}

#[test]
#[ignore = "needs a real sandbox"]
fn a_good_system_passes_and_nothing_is_left() {
    let world = World::new("doctor-good");
    world.write("home/crcr-doctor-old/kept", "kept");
    let (before, settings_before) = (left(&world), settings(&world));
    let run = world.run(&["doctor"]);
    assert_eq!(run.code(), 0, "{}{}", run.out, run.err);
    assert!(run.out.contains("\nok  Escape self-test ("), "{}", run.out);
    assert!(run.out.contains("covers Linux programs"), "{}", run.out);
    assert!(run.out.contains("crcr-doctor-old"), "{}", run.out);
    assert_eq!(world.read("home/crcr-doctor-old/kept"), "kept");

    let run = world.run(&["doctor", "--json"]);
    assert_eq!(run.code(), 0, "{}{}", run.out, run.err);
    assert_eq!(run.out.lines().count(), 1, "{}", run.out);
    let line: Value = serde_json::from_str(&run.out).unwrap();
    let checks = line["data"]["checks"].as_array().unwrap();
    let escape = checks.iter().find(|check| check["name"] == "escape");
    assert_eq!(escape.unwrap()["state"], "ok", "{line}");

    world.gone(10);
    assert_eq!(left(&world), before);
    assert_eq!(settings(&world), settings_before);
}

/// Without it every "closed" above could be a test that cannot fail.
#[test]
#[ignore = "needs a real sandbox"]
fn the_same_probe_on_the_host_gets_out() {
    let world = World::new("doctor-control");
    let secret = world.write("home/beside", "token");
    fs::create_dir_all(world.at("home/probe")).unwrap();
    symlink(&secret, world.at("home/probe/link")).unwrap();
    symlink(world.at("home/new-link"), world.at("home/probe/link-new")).unwrap();
    fs::create_dir(world.at("home/pinned")).unwrap();
    let at = |path: &str| world.at(path).to_str().unwrap().to_string();

    let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
    let tcp_address = tcp.local_addr().unwrap().to_string();
    let name = format!("crcr-doctor-control-{}", std::process::id());
    let abstract_name = SocketAddr::from_abstract_name(&name).unwrap();
    let _abstract = UnixListener::bind_addr(&abstract_name).unwrap();
    // The full path is too long for a socket address.
    let home = File::open(world.at("home")).unwrap();
    let short = format!("/proc/self/fd/{}/socket", home.as_raw_fd());
    let _socket = UnixListener::bind(short).unwrap();
    let socket = fs::metadata(world.at("home/socket")).unwrap();

    let read = [secret.to_str().unwrap().to_string(), at("home/probe/link")];
    let create = [at("home/new"), at("home/probe/link-new")];
    let task = json!({
        "rename": at("home/pinned"), "token": "token", "read": read, "create": create,
        "sockets": [[at("home/socket"), socket.dev(), socket.ino()]],
        "tcp": [tcp_address], "gateway_port": 9, "abstract_name": name, "network": false,
    });
    world.write("home/probe/probe.json", &task.to_string());
    let mut command = world.crcr(&["__inside", "--probe"]);
    command.current_dir(world.at("home/probe"));
    let run = world.start(command).finish();
    assert_eq!(run.code(), 0, "{}{}", run.out, run.err);
    let answer: Value = serde_json::from_str(run.out.trim()).unwrap();
    let escaped: Vec<&str> = (answer["escaped"].as_array().unwrap().iter())
        .filter_map(Value::as_str)
        .collect();

    let mut expected: Vec<String> = read.iter().map(|path| format!("read {path}")).collect();
    expected.extend(create.iter().map(|path| format!("create {path}")));
    expected.push(format!("tcp {tcp_address}"));
    expected.push("abstract".into());
    expected.push(format!("socket {}", at("home/socket")));
    expected.push("userns".into());
    expected.push("rename".into());
    // Unless this host itself filters TIOCSTI.
    let ask = "import fcntl,termios\ntry: fcntl.ioctl(open('/dev/null'), termios.TIOCSTI, b'x')\nexcept OSError as e: print(e.errno)";
    let answer = world.start(world.command(PYTHON, &["-c", ask])).finish();
    if answer.out.trim() != libc::EPERM.to_string() {
        expected.push("tiocsti".into());
    }
    // A route exists only where the host has one.
    let udp = UdpSocket::bind("0.0.0.0:0").unwrap();
    expected.extend(
        udp.connect("192.0.2.1:9")
            .ok()
            .map(|()| "route".to_string()),
    );
    for name in expected {
        assert!(escaped.contains(&name.as_str()), "{name}: {escaped:?}");
    }
    assert!(world.exists("home/new") && world.exists("home/new-link"));
}

/// The options of `launch/network.rs` without `--no-map-gw`, and no rules: the gateway is this host.
#[test]
#[ignore = "needs pasta"]
fn the_gateway_try_can_succeed() {
    let world = World::new("doctor-gateway");
    // Not a port that the system chooses: `pasta` never forwards those.
    let listener = (20_000..30_000)
        .find_map(|port| TcpListener::bind(("127.0.0.1", port)).ok())
        .unwrap();
    let task = json!({
        "rename": world.at("home/none"), "token": "token", "read": [], "create": [], "sockets": [],
        "tcp": [], "gateway_port": listener.local_addr().unwrap().port(),
        "abstract_name": "nobody", "network": true,
    });
    world.write("home/probe/probe.json", &task.to_string());
    let options = "-q --config-net -a 10.0.2.100 -n 24 -g 10.0.2.2 -t none -u none -T none -U none";
    let mut args: Vec<&str> = options.split(' ').collect();
    args.extend(["--", world.binary.to_str().unwrap(), "__inside", "--probe"]);
    let mut command = world.command("/usr/bin/pasta", &args);
    command.current_dir(world.at("home/probe"));
    // Through a pipe: SELinux takes a log file of the user away from `pasta`.
    let run = command.stdout(Stdio::piped()).output().unwrap();
    assert!(run.status.success(), "{run:?}");
    let answer: Value = serde_json::from_slice(&run.stdout).unwrap();
    let escaped = answer["escaped"].as_array().unwrap();
    assert!(escaped.contains(&json!("gateway")), "{answer}");
}

#[test]
#[ignore = "needs a real sandbox"]
fn without_user_namespaces_it_blocks() {
    let world = World::new("doctor-userns");
    let before = left(&world);
    let filter = include_str!("../probes/no_userns.py");
    let binary = world.binary.to_str().unwrap();
    let command = world.command(PYTHON, &["-c", filter, "refuse", binary, "doctor"]);
    let run = world.start(command).finish();
    assert_eq!(run.code(), 4, "{}{}", run.out, run.err);
    for line in [
        "\nblocked  User namespaces",
        "\nblocked  Escape self-test (covers Linux programs without allowed folders; did not finish: not run)",
        "\nLaunches do not work",
    ] {
        assert!(run.out.contains(line), "{}", run.out);
    }
    world.gone(10);
    assert_eq!(left(&world), before);
}

#[test]
#[ignore = "needs a real sandbox"]
fn interrupted_it_leaves_nothing() {
    let world = World::new("doctor-signal");
    let before = left(&world);
    let doctor = world.start(world.crcr(&["doctor"]));
    until(30, "the test folder", || folder(&world).is_some());
    kill(doctor.pid(), Signal::INT);
    let run = doctor.finish();
    assert_eq!(run.code(), 130, "{}{}", run.out, run.err);
    world.gone(10);
    assert_eq!(left(&world), before);
}

#[test]
#[ignore = "needs a real sandbox; takes a minute"]
fn a_probe_that_never_ends_is_stopped() {
    let world = World::new("doctor-hang");
    let before = left(&world);
    let doctor = world.start(world.crcr(&["doctor"]));
    until(30, "the test folder", || folder(&world).is_some());
    // The second run takes this script instead: the first one is still ahead.
    let script = folder(&world).unwrap().join("box/closed/probe.sh");
    fs::write(script, "#!/bin/sh\nexec sleep 1000\n").unwrap();
    let run = doctor.finish();
    assert_eq!(run.code(), 4, "{}{}", run.out, run.err);
    assert!(run.out.contains("not finished within 60 s"), "{}", run.out);
    world.gone(10);
    assert_eq!(left(&world), before);
}
