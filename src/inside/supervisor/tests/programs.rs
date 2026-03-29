//! Without a sandbox.
use super::*;

#[test]
fn codes_signals_and_failed_starts() {
    let (mut sup, checks) = Sup::ready("");
    assert_eq!((checks.pins.len(), checks.masks.len()), (0, 0));
    sup.start(&start(1, &["true"]));
    sup.expect(FromSupervisor::Started { job: 1 });
    sup.ended(1, Some(0), None);
    for (job, script, code, signal) in [
        (2, "exit 7", Some(7), None),
        (3, "kill -9 $$", None, Some(9)),
    ] {
        sup.start(&sh(job, script));
        sup.expect(FromSupervisor::Started { job });
        sup.ended(job, code, signal);
    }
    let mut no_folder = start(6, &["true"]);
    if let ToSupervisor::Start { cwd, .. } = &mut no_folder {
        *cwd = "/no/such/folder".into();
    }
    for (job, msg, errno) in [
        (4, start(4, &["/no/such/program"]), libc::ENOENT),
        (5, start(5, &["/etc/hostname"]), libc::EACCES),
        (6, no_folder, libc::ENOENT),
    ] {
        sup.start(&msg);
        sup.expect(FromSupervisor::StartFailed { job, errno });
    }
    assert_eq!(sup.output(7, start(7, &["echo", "next"])), b"next\n");
    sup.control = None;
    assert_eq!(sup.end(), Some(0));
}

#[test]
fn a_child_starts_clean() {
    let (mut sup, _) = Sup::ready("trap '' INT; ulimit -n $(ulimit -Hn); exec 9</dev/null;");
    assert_eq!(sup.output(1, sh(1, "ls /proc/$$/fd; true")), b"0\n1\n2\n");
    let stat = String::from_utf8(sup.output(2, start(2, &["cat", "/proc/self/stat"]))).unwrap();
    let fields: Vec<&str> = stat.split_whitespace().collect();
    assert_eq!(fields[0], fields[5], "own session");
    let status = String::from_utf8(sup.output(3, start(3, &["cat", "/proc/self/status"]))).unwrap();
    for name in ["SigBlk", "SigIgn"] {
        let line = status.lines().find(|line| line.starts_with(name)).unwrap();
        assert!(line.ends_with("0000000000000000"), "{line}");
    }
    let limit = String::from_utf8(sup.output(4, sh(4, "ulimit -n"))).unwrap();
    assert!(limit.trim().parse::<u32>().unwrap() <= 1024, "{limit}");

    let base = folder("bytes").join(OsString::from_vec(b"a\xff".to_vec()));
    std::fs::create_dir(&base).unwrap();
    let mut msg = start(5, &["/usr/bin/env"]);
    if let ToSupervisor::Start { env, cwd, .. } = &mut msg {
        *env = vec![("ONLY".into(), "a%FF".into())];
        *cwd = encode_path(&base);
    }
    assert_eq!(sup.output(5, msg), b"ONLY=a\xff\n");
}

/// Reads up to `until`, or to the end if it is empty; fails after 5 s.
fn within(read: &mut std::fs::File, until: &str) -> String {
    let limit = Instant::now() + Duration::from_secs(5);
    let mut text = Vec::new();
    let mut byte = [0u8; 1];
    while until.is_empty() || !text.ends_with(until.as_bytes()) {
        let left = Timespec::try_from(limit.saturating_duration_since(Instant::now())).unwrap();
        let mut fds = [PollFd::new(&*read, PollFlags::IN)];
        let seen = String::from_utf8_lossy(&text).into_owned();
        assert_eq!(
            poll(&mut fds, Some(&left)),
            Ok(1),
            "nothing more after {seen:?}"
        );
        if read.read(&mut byte).unwrap() == 0 {
            break;
        }
        text.push(byte[0]);
    }
    String::from_utf8(text).unwrap()
}

#[test]
fn signals_reach_the_group() {
    let (mut sup, _) = Sup::ready("");
    let script = "trap 'echo parent' INT TERM WINCH
sh -c 'trap \"echo child; exit 0\" INT TERM WINCH; echo ready; i=0; while [ $i -lt 100 ]; do sleep 0.1; i=$((i+1)); done'
exit 0";
    for (job, signal) in [(1, 2), (2, 15), (3, 28)] {
        let (read, write) = rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC).unwrap();
        sup.start_to(&sh(job, script), write.as_fd());
        drop(write);
        sup.expect(FromSupervisor::Started { job });
        let mut read = std::fs::File::from(read);
        assert_eq!(within(&mut read, "ready\n"), "ready\n");
        send(sup.fd(), &ToSupervisor::Signal { job, signal }, &[]).unwrap();
        let rest = within(&mut read, "");
        assert!(
            rest.contains("child") && rest.contains("parent"),
            "{signal}: {rest}"
        );
        sup.ended(job, Some(0), None);
    }
    send(sup.fd(), &ToSupervisor::Signal { job: 1, signal: 9 }, &[]).unwrap();
    assert_eq!(sup.output(4, start(4, &["echo"])), b"\n");
}

#[test]
fn wrong_order_and_content_end_it() {
    let marker = folder("wrong").join("started");
    let touch = |job| start(job, &["touch", &encode_path(&marker)]);
    let changed = |change: fn(&mut Vec<String>)| {
        let mut msg = touch(1);
        if let ToSupervisor::Start { argv, .. } = &mut msg {
            change(argv);
        }
        msg
    };
    let signal = |signal| ToSupervisor::Signal { job: 1, signal };
    // (check first, message, number of descriptors)
    let cases = [
        (false, touch(1), 3),
        (false, check(&[], &[]), 1),
        (true, check(&[], &[]), 0),
        (true, touch(1), 0),
        (true, touch(1), 2),
        (true, signal(15), 1),
        (true, signal(0), 0),
        (true, signal(65), 0),
        (true, changed(|argv| argv[0] = "%41".into()), 3),
        (true, changed(Vec::clear), 3),
    ];
    let null = null();
    for (number, (checked, msg, files)) in cases.into_iter().enumerate() {
        let sup = if checked {
            Sup::ready("").0
        } else {
            raw_sup("")
        };
        send(sup.fd(), &msg, &vec![null.as_fd(); files]).unwrap();
        assert_eq!(sup.end(), Some(5), "case {number}");
        assert!(!marker.exists(), "case {number}");
    }
    let (mut sup, _) = Sup::ready("");
    sup.start(&start(1, &["true"]));
    sup.expect(FromSupervisor::Started { job: 1 });
    sup.ended(1, Some(0), None);
    sup.start(&touch(1));
    assert_eq!(sup.end(), Some(5), "a job number used before");
    assert!(!marker.exists());
}

#[test]
fn descriptor_3_must_be_the_channel() {
    for line in [
        r#"exec "$0" __inside 3 3</dev/null"#,
        r#"true | { exec "$0" __inside 3 3<&0; }"#,
    ] {
        assert_eq!(launch(line, &[binary().into()]).end(), Some(2), "{line}");
    }
}

#[test]
fn stop_waits_only_as_long_as_needed() {
    let forced = folder("stop").join("forced");
    let script = format!("echo x >> '{}'", forced.display());
    let argv = ["/bin/sh", "-c", &script];
    // (program, grace, expected time, is the forced stop run)
    for (program, grace_ms, from_ms, to_ms, run) in [
        ("sleep 8", 5000, 0, 2000, false),
        ("trap '' TERM; sleep 8", 500, 500, 1600, true),
        ("trap '' TERM; sleep 8", 60_000, 5000, 6200, true),
    ] {
        let _ = std::fs::remove_file(&forced);
        let (mut sup, _) = Sup::ready("");
        sup.start(&sh(1, program));
        sup.expect(FromSupervisor::Started { job: 1 });
        // Time for the shell to set its trap.
        std::thread::sleep(Duration::from_millis(200));
        let since = Instant::now();
        sup.stop(grace_ms, &argv);
        if run {
            // Without a forced stop the supervisor may be gone by now.
            sup.stop(60_000, &argv);
            sup.start(&start(2, &["true"]));
            let errno = libc::ECANCELED;
            sup.expect(FromSupervisor::StartFailed { job: 2, errno });
        }
        assert_eq!(sup.end(), Some(0), "{program}");
        let took = since.elapsed().as_millis();
        assert!(
            (from_ms..to_ms).contains(&took),
            "{program} {grace_ms}: {took} ms"
        );
        let lines = std::fs::read_to_string(&forced).unwrap_or_default();
        assert_eq!(lines, if run { "x\n" } else { "" }, "{program}");
    }
}

#[test]
fn many_programs_give_one_idle() {
    let (mut sup, _) = Sup::ready("");
    let mut ended = HashSet::new();
    let mut started = 0;
    for job in 1..=200 {
        sup.start(&start(job, &["sleep", "3"]));
        sup.expect(FromSupervisor::Started { job });
        started += 1;
    }
    while ended.len() < started {
        match sup.next() {
            FromSupervisor::Exited {
                job,
                code: Some(0),
                signal: None,
            } => assert!(ended.insert(job)),
            other => panic!("{other:?}"),
        }
    }
    sup.expect(FromSupervisor::Idle {});
    sup.control = None;
    assert_eq!(sup.end(), Some(0));
}

/// Processor time in clock ticks.
fn ticks(pid: u32) -> u64 {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
    let fields = stat.rsplit(')').next().unwrap().split_whitespace();
    fields
        .skip(11)
        .take(2)
        .map(|field| field.parse::<u64>().unwrap())
        .sum()
}

#[test]
fn no_display_without_a_listener() {
    let (mut sup, _) = Sup::ready("");
    let mut msg = start(1, &["true"]);
    if let ToSupervisor::Start { xwayland, .. } = &mut msg {
        *xwayland = Some(vec!["-terminate".into()]);
    }
    sup.start(&msg);
    // The stub gives no listener: no notice between these.
    sup.expect(FromSupervisor::Started { job: 1 });
    sup.ended(1, Some(0), None);
    let before = ticks(sup.child.id());
    std::thread::sleep(Duration::from_secs(1));
    assert!(ticks(sup.child.id()) - before <= 5, "busy loop");
}

#[test]
fn xwayland_states() {
    use {XAction as A, XEvent as E, XState as S};
    let now = Instant::now();
    let mut x = XStatus::default();
    let mut step = |event, after: u64, action, state: Option<XState>| {
        assert_eq!(
            x.step(event, now + Duration::from_secs(after)),
            action,
            "{event:?}"
        );
        if let Some(state) = state {
            assert_eq!(x.state, state, "{event:?}");
        }
    };
    let starting = Some(S::Starting(now + XWAYLAND_TIME));
    // A number, then its end.
    step(E::Spawned, 0, A::Nothing, starting);
    step(E::Tick, 4, A::Nothing, starting);
    step(E::Number, 4, A::Nothing, Some(S::Running));
    step(E::Tick, 60, A::Nothing, Some(S::Running));
    step(E::Ended, 60, A::Nothing, Some(S::Listening));
    // No number, early death, then a success that resets the count.
    for event in [E::Failed, E::Ended] {
        step(E::Spawned, 0, A::Nothing, starting);
        step(event, 1, A::Refuse, Some(S::Listening));
    }
    step(E::Spawned, 0, A::Nothing, starting);
    step(E::Number, 1, A::Nothing, Some(S::Running));
    step(E::Ended, 2, A::Nothing, Some(S::Listening));
    // Three in a row: spawn error, timeout, early death.
    step(E::Failed, 0, A::Refuse, Some(S::Listening));
    step(E::Spawned, 0, A::Nothing, starting);
    step(E::Tick, 5, A::Refuse, Some(S::Listening));
    step(E::Spawned, 0, A::Nothing, starting);
    step(E::Ended, 1, A::Close, Some(S::Off));
    step(E::Failed, 1, A::Nothing, Some(S::Off));

    let mut x = XStatus::default();
    assert_eq!(x.step(E::Unavailable, now), A::Nothing);
    assert_eq!(x.state, S::Off);
}

#[test]
fn a_ptrace_stop_is_not_the_end() {
    let (mut sup, _) = Sup::ready("");
    let exe = encode_path(&std::env::current_exe().unwrap());
    let mut msg = start(
        1,
        &[&exe, "--exact", "sys::tests::helper", "--test-threads=1"],
    );
    if let ToSupervisor::Start { env, .. } = &mut msg {
        env.push(("CRCR_TEST_CASE".into(), "traced".into()));
    }
    sup.start(&msg);
    sup.expect(FromSupervisor::Started { job: 1 });
    let mut fds = [PollFd::new(sup.control.as_ref().unwrap(), PollFlags::IN)];
    let quiet = Timespec::try_from(Duration::from_secs(1)).unwrap();
    assert_eq!(poll(&mut fds, Some(&quiet)), Ok(0), "{:?}", sup.next());
    send(sup.fd(), &ToSupervisor::Signal { job: 1, signal: 9 }, &[]).unwrap();
    sup.ended(1, None, Some(9));
}
