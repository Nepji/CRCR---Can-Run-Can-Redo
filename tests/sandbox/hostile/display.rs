//! A compositor that is broken or offers too much: the program starts, without a display.
use crate::sandbox::world::World;
use std::fs::File;
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixListener;
use std::thread;
use std::time::{Duration, Instant};

/// A registry event with the number 1 and the version 1.
fn offer(name: &str) -> Vec<u8> {
    let mut text = name.as_bytes().to_vec();
    text.resize((name.len() + 1).next_multiple_of(4), 0);
    let length = name.len() as u32 + 1;
    let size = 20 + text.len() as u32;
    let head = [2, size << 16, 1, length].map(u32::to_ne_bytes);
    [head.as_flattened(), &text, &1_u32.to_ne_bytes()].concat()
}

/// Runs a program while a compositor sends `bytes` this often; what `crcr` said.
#[track_caller]
fn started(name: &str, bytes: Vec<u8>, times: usize) -> String {
    let world = World::new(name);
    world.shell("home/Box/env", "echo \"<$WAYLAND_DISPLAY>\" >&2");
    let folder = File::open(world.at("said")).unwrap();
    // The whole path is too long for an address.
    let listener = UnixListener::bind(format!("/proc/self/fd/{}/w", folder.as_raw_fd())).unwrap();
    let (stop, wait) = std::sync::mpsc::channel::<()>();
    let peer = thread::spawn(move || {
        let mut stream = listener.accept().unwrap().0;
        for _ in 0..times {
            if stream.write_all(&bytes).is_err() {
                break;
            }
        }
        let _ = wait.recv();
    });
    let mut command = world.crcr(&["run", "--json", "@home/Box/env"]);
    command.env("WAYLAND_DISPLAY", world.at("said/w"));
    let start = Instant::now();
    let run = world.start(command).finish();
    assert!(start.elapsed() < Duration::from_secs(20));
    drop(stop);
    peer.join().unwrap();
    assert_eq!(run.code(), 0, "{}{}", run.out, run.err);
    assert!(run.err.contains("<>\n"), "{}", run.err);
    world.clean();
    run.out
}

#[test]
#[ignore = "needs a real sandbox"]
fn broken_compositors() {
    let half = offer("wl_shm")[..10].to_vec();
    let cases = [
        ("silent", vec![], 0),
        ("half", half, 1),
        ("size", vec![0; 8], 1),
        ("endless", offer("wl_output"), usize::MAX),
    ];
    for (name, bytes, times) in cases {
        let said = started(&format!("broken-{name}"), bytes, times);
        assert!(said.contains("wayland_failed"), "{name}: {said}");
    }
}

#[test]
#[ignore = "needs a real sandbox"]
fn too_much_without_a_context() {
    // The end of the list: `wl_callback.done` for the number 3.
    let done = [3, 12 << 16, 0].map(u32::to_ne_bytes);
    let bytes = [offer("zwlr_layer_shell_v1"), done.concat()].concat();
    let said = started("open", bytes, 1);
    assert!(
        said.contains("wayland_open") && said.contains("zwlr_layer_shell_v1"),
        "{said}"
    );
}
