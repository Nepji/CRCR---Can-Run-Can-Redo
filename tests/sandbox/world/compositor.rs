//! An invisible compositor of the test's own, never the one of the user.
use super::{PYTHON, World, below, kill, until};
use rustix::process::Signal;
use std::fs::{self, File};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Child;

const BOX: &str = include_str!("../probes/compositor.py");

pub struct Compositor {
    child: Child,
    /// For `WAYLAND_DISPLAY`.
    pub socket: PathBuf,
}

impl Compositor {
    #[track_caller]
    pub fn new(world: &World) -> Compositor {
        let kwin = Path::new("/usr/bin/kwin_wayland");
        assert!(kwin.exists(), "this test needs {}", kwin.display());
        fs::create_dir_all(world.at("compositor")).unwrap();
        let log = world.at("said/compositor");
        let mut command = world.command(PYTHON, &["-I", "-c", BOX, "@compositor"]);
        command.stdout(File::create(&log).unwrap());
        command.stderr(File::options().append(true).open(&log).unwrap());
        let mut compositor = Compositor {
            child: command.spawn().unwrap(),
            socket: world.at("compositor/wayland-0"),
        };
        until(30, "the compositor", || {
            let ended = compositor.child.try_wait().unwrap();
            assert!(ended.is_none(), "{}", world.read("said/compositor"));
            reach(&compositor.socket).is_ok()
        });
        compositor
    }

    /// From now on it answers nobody; it still ends with this value.
    pub fn freeze(&self) {
        for pid in below(self.child.id().try_into().unwrap()) {
            kill(pid, Signal::STOP);
        }
    }
}

impl Drop for Compositor {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The whole path may be too long for an address.
pub fn reach(socket: &Path) -> std::io::Result<UnixStream> {
    use std::os::fd::AsRawFd;
    let folder = File::open(socket.parent().unwrap())?;
    let name = socket.file_name().unwrap().display();
    UnixStream::connect(format!("/proc/self/fd/{}/{name}", folder.as_raw_fd()))
}
