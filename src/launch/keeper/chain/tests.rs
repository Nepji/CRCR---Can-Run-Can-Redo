use super::*;
use rustix::process::{Signal, WaitId, WaitIdOptions, pidfd_send_signal, waitid};
use std::io::{BufRead, BufReader};
use std::os::unix::process::CommandExt;

#[test]
fn the_text_of_bwrap_chooses_the_refusal() {
    let blocked = [
        "bwrap: No permissions to create new namespace, likely because\nmore",
        "bwrap: setting up uid map: Permission denied\n",
        "bwrap: Creating new namespace failed: Operation not permitted\n",
    ];
    for text in blocked {
        let error = ended_with(text.as_bytes());
        assert_eq!((error.code, error.kind), ("no_system", Kind::System));
        assert_eq!(error.args[0].1, text.lines().next().unwrap());
    }
    let error = ended_with(b"bwrap: No new namespace. See 'sysctl'. \n");
    assert_eq!(error.args[0].1, "bwrap: No new namespace. See 'sysctl'");
    let error = ended_with(b"bwrap: Can't mount\x1b[2J\xff\n");
    assert_eq!(error.code, "build_failed");
    assert_eq!(error.args, [("part", "bubblewrap".to_string())]);
    let detail = error.detail.unwrap();
    assert!(detail.contains("Can't mount\\x1b") && !detail.contains('\x1b'));
    assert_eq!(ended_with(b"").detail, None);
}

pub(in crate::launch::keeper) fn channel() -> (OwnedFd, OwnedFd) {
    let (kind, flags) = (SocketType::SEQPACKET, SocketFlags::CLOEXEC);
    rustix::net::socketpair(AddressFamily::UNIX, kind, flags, None).unwrap()
}

/// Before pid 1 is known.
pub(in crate::launch::keeper) fn sandbox(mut bwrap: Child, control: OwnedFd) -> Sandbox {
    Sandbox {
        pidfd: pidfd_open(Pid::from_child(&bwrap), PidfdFlags::empty()).unwrap(),
        errors: bwrap.stderr.take().unwrap().into(),
        bwrap,
        stage: None,
        network: None,
        control: Some(control),
        first: None,
        sound: None,
        last: vec![],
    }
}

fn end(sandbox: &mut Sandbox) -> std::result::Result<(), String> {
    super::super::finish::end(sandbox, 0, &[], &mut vec![])
}

/// Killed at the latest when the test ends, however it ends.
struct Orphan(OwnedFd);

impl Drop for Orphan {
    fn drop(&mut self) {
        let _ = pidfd_send_signal(&self.0, Signal::KILL);
    }
}

fn ended(pidfd: &OwnedFd, limit: Duration) -> bool {
    let mut fds = [PollFd::new(pidfd, PollFlags::IN)];
    poll_until(&mut fds, Instant::now() + limit) == Ok(1)
}

#[test]
fn an_end_reaches_the_child_of_a_bwrap_in_its_set_up() {
    // The child holds the channel. The last one has left the group and waits for a message.
    let cases = [
        ("running", "sleep 60", "sleep\n"),
        ("stopped", "sleep 60", "sleep\n"),
        ("dead", "sleep 60", "sleep\n"),
        ("left", "setsid cat", "cat\n"),
    ];
    for (case, child, name) in cases {
        let (ours, theirs) = channel();
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", &format!("exec 3<&0; {child} <&3 & echo $!; wait")])
            .stdin(theirs)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut bwrap = sys::spawn(&mut command, &[]).unwrap();
        drop(command);
        let mut line = String::new();
        let mut output = BufReader::new(bwrap.stdout.take().unwrap());
        output.read_line(&mut line).unwrap();
        let pid: i32 = line.trim().parse().unwrap();
        let orphan = pidfd_open(Pid::from_raw(pid).unwrap(), PidfdFlags::empty()).unwrap();
        let orphan = Orphan(orphan);
        let mut sandbox = sandbox(bwrap, ours);
        let until = Instant::now() + Duration::from_secs(3);
        while std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap() != name {
            assert!(Instant::now() < until, "{case}: not started");
            std::thread::sleep(Duration::from_millis(1));
        }
        match case {
            "stopped" => {
                pidfd_send_signal(&sandbox.pidfd, Signal::STOP).unwrap();
                let options = WaitIdOptions::STOPPED | WaitIdOptions::NOWAIT;
                waitid(WaitId::PidFd(sandbox.pidfd.as_fd()), options).unwrap();
            }
            "dead" => {
                pidfd_send_signal(&sandbox.pidfd, Signal::KILL).unwrap();
                assert!(ended(&sandbox.pidfd, Duration::from_secs(3)));
            }
            _ => {}
        }
        assert!(!ended(&orphan.0, Duration::ZERO), "{case}: ended early");
        let done = end(&mut sandbox);
        assert!(ended(&orphan.0, Duration::from_secs(1)), "{case}: {done:?}");
        assert_eq!(done, Ok(()), "{case}");
    }
}

#[test]
fn an_end_names_what_is_left() {
    let mut command = Command::new("/bin/sleep");
    let bwrap = command.arg("60").stderr(Stdio::piped()).spawn().unwrap();
    let id = bwrap.id();
    let (ours, theirs) = channel();
    let mut sandbox = sandbox(bwrap, ours);
    // `sleep` is killed, but something still holds the channel as only a sandbox does.
    assert_eq!(end(&mut sandbox), Err(format!("process {id}")));
    drop(theirs);
    assert_eq!(end(&mut sandbox), Ok(()));
    assert!(!Path::new(&format!("/proc/{id}")).exists(), "not reaped");
}

#[test]
fn an_end_includes_the_boxes_for_sound() {
    use crate::launch::sound::tests::made;
    let sleep = |kill: bool| {
        let mut child = Command::new("/bin/sleep")
            .arg("60")
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()
            .unwrap();
        if kill {
            child.kill().unwrap();
        }
        child
    };
    let (ours, theirs) = channel();
    drop(theirs);
    let mut sandbox = sandbox(sleep(false), ours);
    let id = sandbox.bwrap.id();
    let server = sleep(false);
    let pidfd = pidfd_open(Pid::from_child(&server), PidfdFlags::empty()).unwrap();
    pidfd_send_signal(&pidfd, Signal::STOP).unwrap();
    // The reader is not seen to end as long as `open` lives.
    let (pipe, open) = std::io::pipe().unwrap();
    sandbox.sound = Some(made(vec![(server, pidfd), (sleep(true), pipe.into())]));
    let begin = Instant::now();
    assert_eq!(end(&mut sandbox), Err("the sound server".into()));
    assert!((2.9..5.0).contains(&begin.elapsed().as_secs_f32()));
    assert!(Path::new(&format!("/proc/{id}")).exists(), "reaped");
    assert_eq!(super::super::finish::left(&sandbox).len(), 1);
    drop(open);
    assert_eq!(end(&mut sandbox), Ok(()));
    assert!(sandbox.sound.is_none());
}

#[test]
fn a_full_error_pipe_stops_nobody() {
    let mut command = Command::new("/bin/sh");
    command.args(["-c", "head -c 200000 /dev/zero >&2; exit 7"]);
    let errors = errors_of(&mut command).unwrap();
    let mut child = command.spawn().unwrap();
    let pidfd = pidfd_open(Pid::from_child(&child), PidfdFlags::empty()).unwrap();
    let done = ended(&pidfd, Duration::from_secs(5));
    let _ = child.kill();
    assert_eq!((child.wait().unwrap().code(), done), (Some(7), true));
    // It was full, not closed.
    assert_eq!(rustix::io::read(&errors, &mut [1; 100]), Ok(100));
}

#[test]
fn a_warning_of_pasta_does_not_hide_the_error() {
    let cases = [
        ("", "net_failed", "pasta ended", None),
        ("no tap", "net_failed", "no tap", None),
        (
            "a warning\nno tap",
            "net_failed",
            "a warning",
            Some("no tap"),
        ),
        (
            "a warning\nno namespace",
            "no_system",
            "a warning",
            Some("no namespace"),
        ),
    ];
    for (text, code, reason, detail) in cases {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", r#"printf %s "$0" >&2"#, text]);
        let mut bwrap = command.stderr(Stdio::piped()).spawn().unwrap();
        bwrap.wait().unwrap();
        let (ours, _theirs) = channel();
        let pidfd = pidfd_open(rustix::process::getpid(), PidfdFlags::empty()).unwrap();
        let mut sandbox = Sandbox {
            pidfd,
            errors: bwrap.stderr.take().unwrap().into(),
            bwrap,
            stage: None,
            network: Some(Network::default()),
            control: Some(ours),
            first: None,
            sound: None,
            last: vec![],
        };
        let error = sandbox.ended();
        assert_eq!((error.code, error.args[0].1.as_str()), (code, reason));
        match detail {
            Some(line) => assert!(error.detail.unwrap().contains(line), "{text}"),
            None => assert_eq!(error.detail, None),
        }
    }
}
