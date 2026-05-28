use super::*;
use rustix::net::{
    AddressFamily, SendAncillaryBuffer, SendAncillaryMessage, SendFlags, SocketFlags, SocketType,
    sendmsg, socketpair,
};
use rustix::pipe::{PipeFlags, pipe_with};
use std::fmt::Debug;
use std::fs::File;
use std::io::IoSlice;
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::fs::MetadataExt;
use std::time::{Duration, Instant};

fn pair() -> (OwnedFd, OwnedFd) {
    let (kind, flags) = (SocketType::SEQPACKET, SocketFlags::CLOEXEC);
    socketpair(AddressFamily::UNIX, kind, flags, None).unwrap()
}

fn raw(to: &OwnedFd, bytes: &[u8], files: &[BorrowedFd<'_>]) {
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(201))];
    let mut control = SendAncillaryBuffer::new(&mut space);
    if !files.is_empty() {
        assert!(control.push(SendAncillaryMessage::ScmRights(files)));
    }
    let data = [IoSlice::new(bytes)];
    sendmsg(to, &data, &mut control, SendFlags::empty()).unwrap();
}

fn golden<T: Serialize + DeserializeOwned + Debug + PartialEq>(msg: T, json: &str) {
    let (a, b) = pair();
    send(a.as_fd(), &msg, &[]).unwrap();
    let mut buf = [0u8; 2048];
    let n = rustix::io::read(&b, &mut buf[..]).unwrap();
    let text = format!(r#"{{"v":1,"msg":{json}}}"#);
    assert_eq!(std::str::from_utf8(&buf[..n]).unwrap(), format!(".{text}"));
    raw(&a, format!(".{text}").as_bytes(), &[]);
    assert_eq!(receive::<T>(b.as_fd(), MAX_PACKET).unwrap().unwrap().0, msg);
}

#[test]
fn golden_text() {
    use FromSupervisor as S;
    let s = |t: &str| t.to_string();
    let note = || Note {
        code: s("c"),
        args: BTreeMap::from([(s("k"), s("v"))]),
    };
    let tools = Tools {
        nft: None,
        bwrap: s("/b"),
    };
    golden(
        ToStage::Setup {
            nft: None,
            tools,
            args: vec![s("@0")],
        },
        r#"{"type":"setup","nft":null,"tools":{"nft":null,"bwrap":"/b"},"args":["@0"]}"#,
    );
    golden(FromStage::StageReady {}, r#"{"type":"stage-ready"}"#);
    golden(
        FromStage::StageFailed {
            part: StagePart::Nft,
            errno: 2,
            stderr: s("e"),
        },
        r#"{"type":"stage-failed","part":"nft","errno":2,"stderr":"e"}"#,
    );
    golden(
        ToSupervisor::Check {
            pins: vec![s("/sandbox")],
            masks: vec![],
        },
        r#"{"type":"check","pins":["/sandbox"],"masks":[]}"#,
    );
    golden(
        ToSupervisor::Start {
            job: 1,
            argv: vec![s("a")],
            env: vec![(s("K"), s("V"))],
            cwd: s("/"),
            helper: false,
            xwayland: None,
        },
        r#"{"type":"start","job":1,"argv":["a"],"env":[["K","V"]],"cwd":"/","helper":false,"xwayland":null}"#,
    );
    golden(
        ToSupervisor::Signal { job: 1, signal: 2 },
        r#"{"type":"signal","job":1,"signal":2}"#,
    );
    golden(
        ToSupervisor::Stop {
            grace_ms: 5,
            argv: vec![],
        },
        r#"{"type":"stop","grace_ms":5,"argv":[]}"#,
    );
    let checks = Checks {
        pid: 1,
        no_new_privs: 1,
        seccomp: 2,
        cap_eff: 0,
        cap_prm: 0,
        cap_bnd: 0,
        root_read_only: true,
        etc_read_only: true,
        vsock_refused: true,
        userns_refused: true,
        pins: vec![PinSeen {
            path: s("/p"),
            identity: None,
        }],
        masks: vec![MaskSeen {
            path: s("/m"),
            empty: true,
            read_only: false,
        }],
        interfaces: vec![s("lo")],
        closed_errnos: vec![1],
    };
    golden(
        S::Ready { checks },
        r#"{"type":"ready","checks":{"pid":1,"no_new_privs":1,"seccomp":2,"cap_eff":0,"cap_prm":0,"cap_bnd":0,"root_read_only":true,"etc_read_only":true,"vsock_refused":true,"userns_refused":true,"pins":[{"path":"/p","identity":null}],"masks":[{"path":"/m","empty":true,"read_only":false}],"interfaces":["lo"],"closed_errnos":[1]}}"#,
    );
    golden(S::Started { job: 1 }, r#"{"type":"started","job":1}"#);
    golden(
        S::StartFailed { job: 1, errno: 2 },
        r#"{"type":"start-failed","job":1,"errno":2}"#,
    );
    golden(
        S::Exited {
            job: 1,
            code: Some(0),
            signal: None,
        },
        r#"{"type":"exited","job":1,"code":0,"signal":null}"#,
    );
    golden(
        S::Notice {
            notice: Notice::GpuSoftware,
            reason: s("r"),
        },
        r#"{"type":"notice","notice":"gpu-software","reason":"r"}"#,
    );
    golden(
        S::Notice {
            notice: Notice::XwaylandFailed,
            reason: s("r"),
        },
        r#"{"type":"notice","notice":"xwayland-failed","reason":"r"}"#,
    );
    golden(S::Idle {}, r#"{"type":"idle"}"#);
    golden(
        FromClient::Join {
            program: s("p"),
            argv: vec![],
            cwd: s("/"),
            engine: s("wine"),
            limits: vec![],
            access: Some(Access {
                path: s("/a"),
                mode: s("ro"),
                inside: s("/i"),
            }),
            window: true,
        },
        r#"{"type":"join","program":"p","argv":[],"cwd":"/","engine":"wine","limits":[],"access":{"path":"/a","mode":"ro","inside":"/i"},"window":true}"#,
    );
    golden(
        FromClient::Signal { signal: 2 },
        r#"{"type":"signal","signal":2}"#,
    );
    golden(
        FromClient::Stop { grace_ms: 0 },
        r#"{"type":"stop","grace_ms":0}"#,
    );
    golden(FromClient::Info {}, r#"{"type":"info"}"#);
    golden(
        FromKeeper::Started { joined: true },
        r#"{"type":"started","joined":true}"#,
    );
    golden(
        FromKeeper::Exited {
            code: None,
            signal: Some(9),
            hints: vec![note()],
        },
        r#"{"type":"exited","code":null,"signal":9,"hints":[{"code":"c","args":{"k":"v"}}]}"#,
    );
    golden(
        FromKeeper::Warning { note: note() },
        r#"{"type":"warning","note":{"code":"c","args":{"k":"v"}}}"#,
    );
    golden(
        FromKeeper::Refused {
            note: note(),
            exit: 3,
        },
        r#"{"type":"refused","note":{"code":"c","args":{"k":"v"}},"exit":3}"#,
    );
    golden(FromKeeper::Stopped {}, r#"{"type":"stopped"}"#);
    golden(
        FromKeeper::Info {
            version: s("v"),
            unit: s("u"),
            engine: s("e"),
            once: false,
            limits: vec![],
            access: None,
            programs: vec![],
        },
        r#"{"type":"info","version":"v","unit":"u","engine":"e","once":false,"limits":[],"access":null,"programs":[]}"#,
    );
}

/// A `check` whose text has exactly `len` bytes.
fn sized(len: usize, fill: &str) -> ToSupervisor {
    let check = |mask: String| ToSupervisor::Check {
        pins: vec![],
        masks: vec![mask],
    };
    let empty = serde_json::to_vec(&Envelope {
        v: 1,
        msg: check(String::new()),
    })
    .unwrap();
    let rest = len - empty.len();
    check(fill.repeat(rest / fill.len()) + &"a".repeat(rest % fill.len()))
}

fn round_trip(msg: &ToSupervisor, files: &[BorrowedFd<'_>]) -> Vec<OwnedFd> {
    let (a, b) = pair();
    std::thread::scope(|scope| {
        let sender = scope.spawn(|| send(a.as_fd(), msg, files));
        let got = receive::<ToSupervisor>(b.as_fd(), MAX_MESSAGE)
            .unwrap()
            .unwrap();
        sender.join().unwrap().unwrap();
        assert!(got.0 == *msg);
        got.1
    })
}

#[test]
fn sizes_and_split_characters() {
    for len in [MAX_PACKET - 1, MAX_PACKET, MAX_MESSAGE] {
        round_trip(&sized(len, "a"), &[]);
    }
    // Both parities, so one of them puts the packet border inside a character.
    for fill in ["ї", "aї"] {
        round_trip(&sized(3 * MAX_PACKET, fill), &[]);
        round_trip(&sized(3 * MAX_PACKET + 1, fill), &[]);
    }
    let (a, _b) = pair();
    assert!(send(a.as_fd(), &sized(MAX_MESSAGE + 1, "a"), &[]).is_err());
}

#[test]
fn many_programs_need_more_than_one_packet() {
    let info = FromKeeper::Info {
        version: "1".into(),
        unit: "u".into(),
        engine: "native".into(),
        once: false,
        limits: vec![],
        access: None,
        programs: vec!["/a/b".repeat(1000); 40],
    };
    let (a, b) = pair();
    std::thread::scope(|scope| {
        let sender = scope.spawn(|| send(a.as_fd(), &info, &[]));
        let got = receive::<FromKeeper>(b.as_fd(), MAX_MESSAGE).unwrap();
        sender.join().unwrap().unwrap();
        assert!(got.unwrap().0 == info);
    });
}

#[test]
fn descriptors_keep_their_order() {
    let files: Vec<File> = (0..450)
        .map(|_| File::from(pipe_with(PipeFlags::CLOEXEC).unwrap().0))
        .collect();
    let inode = |fd: &File| fd.metadata().unwrap().ino();
    for count in [0, 3, 200, 201, 450] {
        let lent: Vec<_> = files[..count].iter().map(AsFd::as_fd).collect();
        let got: Vec<File> = round_trip(&sized(100, "a"), &lent)
            .into_iter()
            .map(File::from)
            .collect();
        assert_eq!(got.len(), count);
        for (sent, got) in files.iter().zip(&got) {
            assert_eq!(inode(sent), inode(got));
            let flags = rustix::io::fcntl_getfd(got).unwrap();
            assert!(
                flags.contains(rustix::io::FdFlags::CLOEXEC),
                "{}",
                got.as_raw_fd()
            );
        }
    }
}

#[test]
fn only_three_messages_may_be_split() {
    let start = |arg: usize| ToSupervisor::Start {
        job: 1,
        argv: vec!["a".repeat(arg)],
        env: vec![],
        cwd: "/".into(),
        helper: false,
        xwayland: None,
    };
    let (a, _b) = pair();
    assert!(send(a.as_fd(), &start(MAX_PACKET), &[]).is_err());
    let file = File::open("/dev/null").unwrap();
    assert!(send(a.as_fd(), &start(1), &[file.as_fd(); 201]).is_err());
}

#[test]
fn one_message_a_call_and_end_of_file() {
    let (a, b) = pair();
    for job in 1..=50 {
        send(a.as_fd(), &FromSupervisor::Started { job }, &[]).unwrap();
    }
    drop(a);
    for job in 1..=50 {
        let got = receive::<FromSupervisor>(b.as_fd(), MAX_PACKET)
            .unwrap()
            .unwrap();
        assert_eq!(got.0, FromSupervisor::Started { job });
    }
    assert!(
        receive::<FromSupervisor>(b.as_fd(), MAX_PACKET)
            .unwrap()
            .is_none()
    );
}

#[test]
fn a_stalled_peer_does_not_freeze() {
    let about_a_second = |since: Instant| {
        let took = since.elapsed();
        assert!(
            took >= Duration::from_millis(900) && took < Duration::from_secs(5),
            "{took:?}"
        );
    };
    let (a, b) = pair();
    raw(&a, b"+{", &[]);
    let since = Instant::now();
    assert!(receive::<FromSupervisor>(b.as_fd(), MAX_MESSAGE).is_err());
    about_a_second(since);
    let since = Instant::now();
    assert!(send(a.as_fd(), &sized(MAX_MESSAGE, "a"), &[]).is_err());
    about_a_second(since);
}

#[test]
fn the_other_direction_is_refused() {
    let (a, b) = pair();
    send(a.as_fd(), &FromSupervisor::Started { job: 1 }, &[]).unwrap();
    assert!(receive::<ToSupervisor>(b.as_fd(), MAX_PACKET).is_err());
}

mod hostile;
