//! Against an invented compositor on a socket pair or below the test's own folder.
use super::*;
use rustix::net::{RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, recvmsg};
use std::fs::File;
use std::io::{IoSliceMut, Read, Write};
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::thread::{self, JoinHandle};

mod session;

type Request = (u32, u32, Vec<u8>);

struct Peer {
    stream: UnixStream,
    files: Vec<OwnedFd>,
}

impl Peer {
    /// None: the client is gone.
    fn request(&mut self) -> Option<Request> {
        let mut head = [0; 8];
        let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(2))];
        let mut control = RecvAncillaryBuffer::new(&mut space);
        let mut data = [IoSliceMut::new(&mut head)];
        let flags = RecvFlags::WAITALL | RecvFlags::CMSG_CLOEXEC;
        let got = recvmsg(&self.stream, &mut data, &mut control, flags).ok()?;
        for message in control.drain() {
            if let RecvAncillaryMessage::ScmRights(files) = message {
                self.files.extend(files);
            }
        }
        if got.bytes != 8 {
            return None;
        }
        let word = number(&head, 4)?;
        let mut body = vec![0; (word >> 16) as usize - 8];
        self.stream.read_exact(&mut body).ok()?;
        Some((number(&head, 0)?, word & 0xffff, body))
    }

    /// A correct compositor with these globals, numbered from 1; returns what else it was asked.
    fn answer(&mut self, globals: &[&str]) -> Vec<Request> {
        let mut asked = vec![];
        while let Some((object, opcode, body)) = self.request() {
            match (object, opcode) {
                (DISPLAY, 1) => {
                    for (at, name) in globals.iter().enumerate() {
                        let _ = self.stream.write_all(&offer(at as u32 + 1, name));
                    }
                }
                (DISPLAY, 0) => {
                    let done = event(number(&body, 0).unwrap(), 0, &[0; 4]);
                    // `delete_id` comes with it.
                    let _ = (self.stream).write_all(&[done, event(DISPLAY, 1, &[0; 4])].concat());
                }
                _ => asked.push((object, opcode, body)),
            }
        }
        asked
    }
}

fn event(object: u32, opcode: u32, body: &[u8]) -> Vec<u8> {
    let word = (8 + body.len() as u32) << 16 | opcode;
    [&object.to_ne_bytes(), &word.to_ne_bytes(), body].concat()
}

fn offer(number: u32, name: &str) -> Vec<u8> {
    let version = 1_u32.to_ne_bytes();
    let body = [&number.to_ne_bytes(), &*string(name), &version].concat();
    event(REGISTRY, 0, &body)
}

/// The client's side, and a compositor that does `work` in a thread.
fn against<T: Send + 'static>(
    limit: u64,
    work: impl FnOnce(&mut Peer) -> T + Send + 'static,
) -> (Wire, JoinHandle<T>) {
    let (ours, stream) = UnixStream::pair().unwrap();
    ours.set_nonblocking(true).unwrap();
    let files = vec![];
    let peer = thread::spawn(move || work(&mut Peer { stream, files }));
    let until = Instant::now() + Duration::from_millis(limit);
    (Wire::new(ours.into(), until), peer)
}

#[test]
fn requests_have_the_right_bytes() {
    let (mut wire, peer) = against(5000, |peer| {
        let mut bytes = [0; 24];
        peer.stream.read_exact(&mut bytes).unwrap();
        bytes
    });
    let _ = wire.globals();
    let words = [1, 12 << 16 | 1, REGISTRY, 1, 12 << 16, LISTED];
    assert_eq!(
        peer.join().unwrap(),
        words.map(u32::to_ne_bytes).as_flattened()
    );
    let length = |length: u32| length.to_ne_bytes().to_vec();
    assert_eq!(string("abc"), [length(4), b"abc\0".to_vec()].concat());
    assert_eq!(
        string("abcd"),
        [length(5), b"abcd\0\0\0\0".to_vec()].concat()
    );
    assert_eq!(string(""), [length(1), vec![0; 4]].concat());
}

#[test]
fn a_context_is_built_in_order_and_lives_with_its_pipe() {
    let globals = ["wl_compositor", MANAGER];
    let (mut wire, peer) = against(5000, move |peer| {
        (peer.answer(&globals), std::mem::take(&mut peer.files))
    });
    let expected = [(1, globals[0].into()), (2, globals[1].into())];
    assert_eq!(wire.globals().unwrap(), expected);
    let listener = File::open("/dev/null").unwrap();
    let context = wire.context(2, listener.as_fd(), "unit").unwrap();
    drop(wire);
    let (asked, files) = peer.join().unwrap();
    let word = |value: u32| value.to_ne_bytes().to_vec();
    let bound = [word(2), string(MANAGER), word(1), word(CONTEXTS)].concat();
    let order = [
        (REGISTRY, 0, bound),
        (CONTEXTS, 1, word(CONTEXT)),
        (CONTEXT, 1, string("org.crcr")),
        (CONTEXT, 2, string("org.crcr")),
        (CONTEXT, 3, string("unit")),
        (CONTEXT, 4, vec![]),
    ];
    assert_eq!(asked, order);

    let inode = |fd: &OwnedFd| rustix::fs::fstat(fd).unwrap().st_ino;
    assert_eq!(files.len(), 2);
    assert_eq!(inode(&files[0]), inode(&listener.into()));
    assert_eq!(inode(&files[1]), inode(&context));
    let closed = |limit| {
        let mut fds = [PollFd::new(&files[1], PollFlags::IN)];
        poll_until(&mut fds, Instant::now() + Duration::from_millis(limit)).unwrap() == 1
    };
    assert!(!closed(0));

    // No child gets it, however it is started: a program with it could outlive its sandbox's display.
    let pipe = format!("pipe:[{}]", inode(&context));
    // A new command each time: `sys::spawn` leaves its closing of descriptors on the one it gets.
    let list = || {
        let mut command = Command::new("/bin/ls");
        command.args(["-l", "/proc/self/fd"]).stdout(Stdio::piped());
        command
    };
    let own = crate::sys::spawn(&mut list(), &[]).unwrap();
    for child in [own, list().spawn().unwrap()] {
        let text = String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap();
        assert!(text.contains("pipe:[") && !text.contains(&pipe), "{text}");
    }
    drop(context);
    assert!(closed(5000));
}

/// What `globals` says to a compositor that sends `bytes` and then waits or is gone.
fn told(bytes: Vec<u8>, stays: bool) -> io::Error {
    let (mut wire, peer) = against(300, move |peer| {
        let _ = peer.stream.write_all(&bytes);
        while stays && peer.request().is_some() {}
    });
    let start = Instant::now();
    let error = wire.globals().unwrap_err();
    assert!(start.elapsed() < Duration::from_secs(3), "{error}");
    drop(wire);
    peer.join().unwrap();
    error
}

#[test]
fn wrong_answers_are_errors() {
    let word = |value: u32| value.to_ne_bytes().to_vec();
    let head = |size: u32| [word(REGISTRY), word(size << 16)].concat();
    let named = |length: u32, rest: &[u8]| {
        let body = [word(1), word(length), rest.to_vec()].concat();
        event(REGISTRY, 0, &body)
    };
    let cases = [
        head(0),
        head(7),
        head(10),
        head(4100),
        head(65532),
        event(REGISTRY, 0, &[]),
        named(400, b"abc\0\x01\0\0\0"),
        named(u32::MAX, b"abc\0\x01\0\0\0"),
        named(0, b"\x01\0\0\0"),
        named(4, b"abcd\x01\0\0\0"),
        named(4, b"a\0c\0\x01\0\0\0"),
        named(4, b"a\x1bc\0\x01\0\0\0"),
        named(4, b"a\xffc\0\x01\0\0\0"),
        named(4, b"abc\0"),
        named(4, b"abc\0\x01\0\0\0\0\0\0\0"),
    ];
    for bytes in cases {
        let error = told(bytes.clone(), true).to_string();
        assert_eq!(error, wrong().to_string(), "{bytes:?}");
    }
    let refused = event(DISPLAY, 0, &[word(1), word(0), string("no")].concat());
    assert!(told(refused, true).to_string().contains("refused"));
}

#[test]
fn silence_and_half_messages_end_in_time() {
    let whole = offer(1, "wl_compositor");
    for bytes in [vec![], whole[..6].to_vec(), whole[..20].to_vec(), whole] {
        let error = told(bytes.clone(), true);
        assert_eq!(error.raw_os_error(), Some(Errno::TIMEDOUT.raw_os_error()));
        let kind = told(bytes, false).kind();
        let gone = [io::ErrorKind::UnexpectedEof, io::ErrorKind::BrokenPipe];
        assert!(gone.contains(&kind) || kind == io::ErrorKind::ConnectionReset);
    }
}

#[test]
fn endless_answers_end() {
    for bytes in [offer(1, "wl_output"), event(9, 9, &[0; 4000])] {
        let (mut wire, peer) = against(5000, move |peer| {
            let mut sent = 0;
            while peer.stream.write_all(&bytes).is_ok() {
                sent += bytes.len();
            }
            sent
        });
        let error = wire.globals().unwrap_err();
        assert_eq!(error.to_string(), wrong().to_string());
        assert!(wire.received <= MAX_BYTES + MAX_ANSWER);
        drop(wire);
        peer.join().unwrap();
    }
    // Slow, but never silent.
    let (mut wire, peer) = against(300, |peer| {
        while peer.stream.write_all(&event(9, 9, &[])).is_ok() {
            thread::sleep(Duration::from_millis(5));
        }
    });
    let error = wire.globals().unwrap_err();
    assert_eq!(error.raw_os_error(), Some(Errno::TIMEDOUT.raw_os_error()));
    drop(wire);
    peer.join().unwrap();
}

#[test]
fn a_refused_context_is_an_error() {
    let (mut wire, peer) = against(5000, |peer| {
        while let Some((object, _, _)) = peer.request() {
            if object == CONTEXT {
                let refused = event(DISPLAY, 0, &[0; 12]);
                let _ = peer.stream.write_all(&refused);
            }
        }
    });
    let null = File::open("/dev/null").unwrap();
    assert!(wire.context(1, null.as_fd(), "unit").is_err());
    drop(wire);
    peer.join().unwrap();
}

#[test]
fn gate() {
    let open = |names: &[&str], context| {
        let globals: Vec<_> = names.iter().map(|name| (1, name.to_string())).collect();
        too_open(&globals, context)
    };
    for name in BLOCKED {
        for context in [true, false] {
            assert_eq!(open(&["wl_shm", name], context).as_deref(), Some(name));
        }
    }
    // Offered behind a context too, and harmless there; the last two are the known limit.
    let known = [
        "org_kde_kwin_blur_manager",
        "kde_output_device_v2",
        MANAGER,
        "ext_data_control_manager_v1",
        "zwlr_layer_shell_v1",
    ];
    for name in known {
        assert_eq!(open(&[name], true), None);
        assert_eq!(open(&[name], false).is_some(), name != MANAGER, "{name}");
    }
    let usual = [
        "wl_compositor",
        "xdg_wm_base",
        "wp_viewporter",
        "zxdg_decoration_manager_v1",
        "gtk_shell1",
        "gtk_primary_selection_device_manager",
        "zwp_linux_dmabuf_v1",
    ];
    assert_eq!(open(&usual, false), None);
    for name in ["zwp_input_panel_v1", "gtk_shell12", "new_thing", ""] {
        assert_eq!(open(&[name], false).as_deref(), Some(name));
    }
}
