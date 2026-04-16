//! The user's terminal: a pseudo-terminal of the test, with `probes/leader.py` as its shell.
use super::world::{Launch, World, children, until};
use rustix::pty::{OpenptFlags, ioctl_tiocgptpeer, openpt, unlockpt};
use rustix::termios::{LocalModes, Winsize, tcgetattr, tcsetwinsize};
use std::os::fd::OwnedFd;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const LEADER: &str = include_str!("probes/leader.py");

pub struct Terminal {
    ours: Arc<OwnedFd>,
    seen: Arc<Mutex<Vec<u8>>>,
    events: PathBuf,
    gate: PathBuf,
    shell: Launch,
}

fn size(rows: u16, columns: u16) -> Winsize {
    Winsize {
        ws_row: rows,
        ws_col: columns,
        ws_xpixel: 0,
        ws_ypixel: 0,
    }
}

impl Terminal {
    /// The command is a job in the foreground.
    pub fn new(world: &World, command: &Command) -> Terminal {
        Terminal::with(world, "job", command)
    }

    /// `background`: as `COMMAND &` in a shell without job control; `plain`: that shell waits for the command.
    pub fn with(world: &World, mode: &str, command: &Command) -> Terminal {
        let flags = OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC;
        let ours = openpt(flags).unwrap();
        unlockpt(&ours).unwrap();
        let theirs = ioctl_tiocgptpeer(&ours, flags).unwrap();
        tcsetwinsize(&ours, size(24, 80)).unwrap();

        let name = format!("{:?}", rustix::termios::ttyname(&theirs, vec![]).unwrap());
        let name = name.replace(['/', '"'], "_");
        let (events, gate) = (
            world.at(&format!("said/{name}.events")),
            world.at(&format!("said/{name}.gate")),
        );
        // The number of a terminal comes back.
        for file in [&events, &gate] {
            let _ = std::fs::remove_file(file);
        }
        let mut shell = world.command("/usr/bin/python3", &["-c", LEADER, mode]);
        shell.args([&events, &gate]).arg(command.get_program());
        shell.args(command.get_args());
        let shell = world.start_on_terminal(theirs, shell);
        let (ours, seen) = (Arc::new(ours), Arc::new(Mutex::new(Vec::new())));
        let (from, to) = (ours.clone(), seen.clone());
        // It ends when nobody holds the other side.
        std::thread::spawn(move || {
            let mut bytes = [0; 4096];
            while let Ok(n) = rustix::io::read(&*from, &mut bytes) {
                to.lock().unwrap().extend(&bytes[..n]);
            }
        });
        Terminal {
            ours,
            seen,
            events,
            gate,
            shell,
        }
    }

    pub fn write(&self, bytes: &[u8]) {
        assert_eq!(rustix::io::write(&*self.ours, bytes), Ok(bytes.len()));
    }

    pub fn resize(&self, rows: u16, columns: u16) {
        tcsetwinsize(&*self.ours, size(rows, columns)).unwrap();
    }

    pub fn seen(&self) -> String {
        String::from_utf8_lossy(&self.seen.lock().unwrap()).into_owned()
    }

    fn events(&self) -> String {
        std::fs::read_to_string(&self.events).unwrap_or_default()
    }

    /// Fails at once if the command ends before; `there` gets the events.
    #[track_caller]
    pub fn until(&self, what: &str, there: impl Fn(&str) -> bool) {
        let end = Instant::now() + Duration::from_secs(40);
        loop {
            let events = self.events();
            if there(&events) {
                return;
            }
            let over = events.contains("code") || Instant::now() > end;
            // What came with the end is read a moment later.
            if over {
                std::thread::sleep(Duration::from_millis(200));
                let (events, seen) = (self.events(), self.seen());
                assert!(there(&events), "no {what:?}: {events}, {seen:?}");
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[track_caller]
    pub fn until_seen(&self, text: &str) {
        self.until(text, |_| self.seen().contains(text));
    }

    /// `stopped`, or `code N` with the exit code of the command, negative for a signal.
    #[track_caller]
    pub fn until_event(&self, event: &str) {
        self.until(event, |events| events.lines().any(|line| line == event));
    }

    /// After `stopped`: the command comes back to the foreground.
    pub fn go_on(&self) {
        std::fs::write(&self.gate, "").unwrap();
    }

    /// All settings of the user's side.
    pub fn settings(&self) -> String {
        let all = tcgetattr(&*self.ours).unwrap();
        let modes = (
            all.input_modes,
            all.output_modes,
            all.control_modes,
            all.local_modes,
        );
        format!("{modes:?} {:?}", all.special_codes)
    }

    #[track_caller]
    pub fn until_raw(&self) {
        until(40, "raw input", || {
            let modes = tcgetattr(&*self.ours).unwrap().local_modes;
            !modes.intersects(LocalModes::ICANON | LocalModes::ECHO)
        });
    }

    /// The command itself.
    #[track_caller]
    pub fn client(&self) -> i32 {
        let all = children(self.shell.pid());
        assert_eq!(all.len(), 1, "{all:?}");
        all[0]
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        // The shell itself is killed by `Launch`.
        for pid in children(self.shell.pid()) {
            let pid = rustix::process::Pid::from_raw(pid).unwrap();
            let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
        }
    }
}
