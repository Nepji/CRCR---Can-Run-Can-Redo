//! Packets a peer must not get through.
use super::*;

/// Sends the packets, each with a pipe's write end, and expects a refusal that closes every copy.
fn refused<T: DeserializeOwned + Debug>(max: usize, packets: &[&[u8]], then_close: bool) {
    let (a, b) = pair();
    let (read, write) = pipe_with(PipeFlags::CLOEXEC | PipeFlags::NONBLOCK).unwrap();
    for packet in packets {
        raw(&a, packet, &[write.as_fd()]);
    }
    drop(write);
    let a = (!then_close).then_some(a);
    let shown = packets
        .first()
        .map(|p| String::from_utf8_lossy(&p[..p.len().min(80)]).into_owned());
    let error = receive::<T>(b.as_fd(), max).expect_err(&format!("{shown:?}"));
    assert_eq!(
        (error.code, error.kind),
        ("build_failed", Kind::Failed),
        "{shown:?}"
    );
    assert_eq!(error.args, vec![("part", "control channel".to_string())]);
    assert!(error.detail.unwrap().chars().count() <= 200);
    // Another test's child can hold a copy from its fork to its exec; a leaked one stays.
    let since = Instant::now();
    while rustix::io::read(&read, &mut [0u8; 1][..]) != Ok(0) {
        assert!(since.elapsed() < Duration::from_secs(2), "leak: {shown:?}");
        std::thread::yield_now();
    }
    drop(a);
}

#[test]
fn hostile_packets() {
    type S = FromSupervisor;
    let one = |packet: &[u8]| refused::<S>(MAX_PACKET, &[packet], false);
    one(br#"x{"v":1,"msg":{"type":"idle"}}"#);
    one(b".\xff\xfe");
    one(b".not json");
    one(br#".{"v":1,"msg":{"type":"idle"}} {}"#);
    one(br#".{"v":1,"msg":{"type":"nope"}}"#);
    one(br#".{"v":1,"msg":{"type":"idle","x":1}}"#);
    one(br#".{"v":1,"x":1,"msg":{"type":"idle"}}"#);
    one(br#".{"v":1,"msg":{"type":"started"}}"#);
    one(br#".{"v":1,"msg":{"type":"exited","job":1,"code":0}}"#);
    one(br#".{"v":1,"msg":{"type":"started","job":1,"job":2}}"#);
    one(br#".{"v":1,"msg":{"type":"idle","type":"idle"}}"#);
    one(br#".{"v":1,"v":1,"msg":{"type":"idle"}}"#);
    one(br#".{"v":2,"msg":{"type":"idle"}}"#);
    one(br#".[1,{"type":"idle"}]"#);
    one(br#".{"v":1,"msg":["idle"]}"#);
    one(format!(r#".{{"v":1,"msg":{{"type":"{}"}}}}"#, "n".repeat(1000)).as_bytes());
    // Cut off bytes, then cut off descriptors.
    one(&vec![b'.'; MAX_PACKET + 1]);
    // Descriptors without a byte.
    one(b"");
    refused::<S>(MAX_MESSAGE, &[b"+"], true);
    refused::<S>(MAX_MESSAGE, &[br#"+{"v":1,"#], true);

    let (a, b) = pair();
    let null = File::open("/dev/null").unwrap();
    raw(
        &a,
        br#".{"v":1,"msg":{"type":"idle"}}"#,
        &[null.as_fd(); 201],
    );
    assert!(receive::<S>(b.as_fd(), MAX_PACKET).is_err());
}

#[test]
fn a_join_says_whether_it_needs_a_window() {
    let join = |end: &str| {
        let fields =
            r#""program":"p","argv":[],"cwd":"/","engine":"wine","limits":[],"access":null"#;
        format!(r#".{{"v":1,"msg":{{"type":"join",{fields}{end}}}}}"#)
    };
    let (a, b) = pair();
    raw(&a, join(r#","window":false"#).as_bytes(), &[]);
    assert!(receive::<FromClient>(b.as_fd(), MAX_PACKET).is_ok());
    refused::<FromClient>(MAX_PACKET, &[join("").as_bytes()], false);
}

#[test]
fn limits_of_the_reader() {
    type S = FromSupervisor;
    // Valid content, but split.
    let parts: [&[u8]; 2] = [br#"+{"v":1,"msg":"#, br#".{"type":"idle"}}"#];
    refused::<S>(MAX_PACKET, &parts[..1], false);
    let long = format!(
        r#".{{"v":1,"msg":{{"type":"idle"}}}}{}"#,
        " ".repeat(MAX_HOSTILE)
    );
    refused::<S>(MAX_HOSTILE, &[long.as_bytes()], false);
    let (a, b) = pair();
    for part in parts {
        raw(&a, part, &[]);
    }
    assert_eq!(
        receive::<S>(b.as_fd(), MAX_MESSAGE).unwrap().unwrap().0,
        S::Idle {}
    );
}
