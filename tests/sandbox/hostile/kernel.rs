//! What a program asks the kernel for. Each action first works on the host.
use crate::sandbox::world::{PROBE, World};
use std::io::Write;
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixListener};

const TIOCSTI: [&str; 2] = ["ioctl::5412", "ioctl::100005412"];
const TIOCLINUX: [&str; 2] = ["ioctl::541c", "ioctl::ffffffff0000541c"];

fn world(name: &str) -> World {
    let world = World::new(name);
    world.program("home/Box/probe", PROBE);
    world
}

#[test]
#[ignore = "needs a real sandbox"]
fn no_interface_and_no_abstract_socket_of_the_host() {
    let world = world("sockets");
    let name = format!("crcr-test-{}", std::process::id());
    let address = SocketAddr::from_abstract_name(&name).unwrap();
    let listener = UnixListener::bind_addr(&address).unwrap();
    std::thread::spawn(move || {
        for mut client in listener.incoming().flatten() {
            let _ = client.write_all(b"reached");
        }
    });
    let connect = format!("connect::{name}");
    let ops = ["interfaces", &connect];
    let host = world.on_host(&ops);
    assert!(host[0].contains(','), "only `lo` on the host: {host:?}");
    assert_eq!(host[1], "reached");
    for limits in ["own", "no-net"] {
        if limits == "own" {
            world.ok(&["tag", "--define", "own", "--in", "@home/Box"]);
        }
        world.ok(&["tag", "@home/Box", limits]);
        let inside = world.probe("home/Box/probe", &ops);
        assert_eq!(inside[1], "ECONNREFUSED", "{limits}");
        match limits {
            "own" => assert_eq!(inside[0].split(',').count(), 2, "{inside:?}"),
            _ => assert_eq!(inside[0], "lo"),
        }
    }
    assert_eq!(world.on_host(&ops[1..]), ["reached"]);
    world.clean();
}

#[test]
#[ignore = "needs a real sandbox"]
fn refused_calls() {
    let world = world("calls");
    std::fs::create_dir(world.at("home/Docs/m")).unwrap();
    let ioctls = [TIOCSTI, TIOCLINUX].concat();
    // `/dev/null` does not know them: they reach the device on the host, and only the filter answers EPERM.
    assert_eq!(world.on_host(&ioctls), ["ENOTTY"; 4]);
    assert_eq!(world.probe("home/Box/probe", &ioctls), ["EPERM"; 4]);

    let ops = ["unshare", "clone", "vsock", "fsopen", "trace"];
    assert_eq!(world.on_host(&ops), ["ok"; 5]);
    let inside = world.probe("home/Box/probe", &ops);
    assert_eq!(
        inside,
        ["EPERM", "EPERM", "EAFNOSUPPORT", "ENOSYS", "EPERM"]
    );
    assert_eq!(world.on_host(&["mount::@home/Docs/m"]), ["ok"]);
    assert_eq!(world.probe("home/Box/probe", &["mount::/tmp"]), ["EPERM"]);
    // Its size is wrong in both cases; the filter answers before that is looked at.
    assert_eq!(world.on_host(&["clone3"]), ["EINVAL"]);
    assert_eq!(world.probe("home/Box/probe", &["clone3"]), ["ENOSYS"]);
    world.clean();
}

#[test]
#[ignore = "needs a real sandbox"]
fn system_folders_are_read_only() {
    let world = world("system");
    // Never tried on the host's own: there it is a question of rights, inside of the mount.
    let ops = [
        "write::/new",
        "write::/etc/new",
        "write::/usr/new",
        "write::/tmp/new",
        "write::/home/user/new",
        "write::/sandbox/new",
        "list::/sandbox/.crcr",
    ];
    let inside = world.probe("home/Box/probe", &ops);
    assert_eq!(inside, ["EROFS", "EROFS", "EROFS", "ok", "ok", "ok", ""]);
    assert!(world.exists("home/Box/.crcr/tags.toml") && world.exists("home/Box/new"));
    world.clean();
}

#[test]
#[ignore = "needs a real sandbox"]
fn program_gets_three_descriptors_only() {
    let world = World::new("descriptors");
    // With `-c`: Python keeps the file of a script open.
    world.write("home/Box/probe.py", PROBE);
    world.shell(
        "home/Box/probe",
        "exec /usr/bin/python3 -c \"$(cat probe.py)\" \"$@\"",
    );
    let leaky = |command: &[&str]| {
        let line = ["-c", "exec 7< /etc/hostname; exec \"$@\"", "sh"];
        let mut shell = world.command("/bin/sh", &line);
        shell.args(command);
        world.answers(shell, &["descriptors"])
    };
    let host = leaky(&["/usr/bin/python3", "-c", PROBE, "descriptors"]);
    // The caller of the tests may leave more open.
    assert!(host[0].ends_with("7]"), "{host:?}");
    let (binary, probe) = (world.binary.to_str().unwrap(), world.at("home/Box/probe"));
    let run = [binary, "run", probe.to_str().unwrap(), "--", "descriptors"];
    let holder = world.hold();
    assert_eq!(leaky(&run), ["[]"], "join");
    world.open_gate("home/Box/gate");
    assert_eq!(holder.finish().code(), 0);
    world.clean();
    assert_eq!(leaky(&run), ["[]"], "first start");
    world.clean();
}
