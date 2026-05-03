//! The end of the sandbox, and what outlives a client.
use super::*;

#[test]
fn a_join_after_idle_is_not_lost() {
    let mut world = World::new("late");
    let runtime = world.keeper.place.runtime.try_clone().unwrap();
    // Nothing runs, so it wants to end; the joiner holds `lock`.
    let held = lock::take(runtime.as_fd(), "lock", COPY).unwrap();
    assert!(!world.keeper.step(&world.signals));
    let client = world.client();
    say(&client, &join());
    drop(held);
    assert!(!world.keeper.step(&world.signals));
    let start = heard(&world.inside);
    assert!(matches!(start, Some(ToSupervisor::Start { .. })));
    // Free again for the next one.
    lock::take(runtime.as_fd(), "lock", COPY).unwrap();
    // A program that cannot start is refused; its sandbox then ends.
    let failed = FromSupervisor::StartFailed { job: 1, errno: 2 };
    send(world.inside.as_fd(), &failed, &[]).unwrap();
    world.turn();
    assert_eq!(refusal(&client), "build_failed");
    assert!(world.keeper.ending());
}

#[test]
fn at_stopped_the_locks_and_names_are_free() {
    let mut world = World::new("free");
    let (compositor, context) = rustix::pipe::pipe().unwrap();
    world.keeper.place.context = Some(context);
    fs::write(world.folder.join("unit").join(wayland::SOCKET), "").unwrap();
    let program = world.running();
    let runtime = world.keeper.place.runtime.try_clone().unwrap();
    let ended = FromSupervisor::Exited {
        job: 1,
        code: Some(3),
        signal: None,
    };
    send(world.inside.as_fd(), &ended, &[]).unwrap();
    world.turn();
    assert!(!world.keeper.ending(), "a child may still run");
    send(world.inside.as_fd(), &FromSupervisor::Idle {}, &[]).unwrap();
    world.turn();
    assert!(world.keeper.ending());
    let hints = world.keeper.unit.hints.clone();
    let (code, signal) = (Some(3), None);
    let exited = FromKeeper::Exited {
        code,
        signal,
        hints,
    };
    assert_eq!(heard(&program), Some(exited));
    let inside = std::mem::replace(&mut world.inside, channel().0);
    let supervisor = thread::spawn(move || {
        let stop = heard::<ToSupervisor>(&inside);
        assert!(matches!(stop, Some(ToSupervisor::Stop { .. })), "{stop:?}");
        end(&inside);
    });
    pidfd_send_signal(&world.process, Signal::KILL).unwrap();
    assert!(world.keeper.step(&world.signals));
    supervisor.join().unwrap();
    assert_eq!(heard(&program), Some(FromKeeper::Stopped {}));
    lock::take(runtime.as_fd(), "lock", COPY).unwrap();
    assert!(is_free(&runtime));
    assert!(!world.folder.join("unit").join(SOCKET).exists());
    assert!(!world.folder.join("unit").join(wayland::SOCKET).exists());
    assert_eq!(File::from(compositor).read(&mut [0]).unwrap(), 0);
}

#[test]
fn a_failed_end_keeps_the_unit_closed() {
    let mut world = World::new("stuck");
    world.keeper.place.context = Some(channel().0);
    let program = world.running();
    let runtime = world.keeper.place.runtime.try_clone().unwrap();
    let stop = world.client();
    say(&stop, &FromClient::Stop { grace_ms: 0 });
    world.turn();
    // The channel stays open, so something is still there.
    assert!(!world.keeper.step(&world.signals));
    assert_eq!(refusal(&program), "stop_failed");
    assert_eq!(refusal(&stop), "stop_failed");
    lock::take(runtime.as_fd(), "lock", COPY).unwrap();
    assert!(!is_free(&runtime));
    assert!(world.folder.join("unit").join(SOCKET).exists());
    assert!(world.keeper.place.context.is_some());
    assert!(!world.keeper.ending());
    let client = world.client();
    say(&client, &FromClient::Info {});
    say(&client, &join());
    world.turn();
    let info = heard(&client);
    assert!(matches!(info, Some(FromKeeper::Info { .. })), "{info:?}");
    assert_eq!(refusal(&client), "stop_failed");
    let stop = world.client();
    say(&stop, &FromClient::Stop { grace_ms: 0 });
    world.turn();
    end(&world.inside);
    assert!(world.keeper.step(&world.signals));
    assert_eq!(heard(&stop), Some(FromKeeper::Stopped {}));
    assert!(is_free(&runtime));
}

#[test]
fn a_terminal_without_its_client_is_read_on() {
    let mut world = World::new("terminal");
    let flags = OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC;
    let other_end = openpt(flags).unwrap();
    unlockpt(&other_end).unwrap();
    let mut program = File::from(ioctl_tiocgptpeer(&other_end, flags).unwrap());
    let client = world.client();
    let null = File::open("/dev/null").unwrap();
    let null = null.as_fd();
    let files = [null, null, null, other_end.as_fd()];
    send(client.as_fd(), &join(), &files).unwrap();
    drop(other_end);
    world.turn();
    assert!(world.keeper.abandoned.is_empty());
    end(&client);
    let mut writer = program.try_clone().unwrap();
    let writer = thread::spawn(move || writer.write_all(&[b'a'; 300_000]).unwrap());
    let until = Instant::now() + Duration::from_secs(10);
    while !writer.is_finished() {
        assert!(Instant::now() < until, "the program is held up");
        let step = Duration::from_millis(20);
        world.keeper.turn(&world.signals, step);
    }
    writer.join().unwrap();
    // The end of the input has come too.
    assert_eq!(program.read(&mut [0; 8]).unwrap(), 0);
    assert_eq!(world.keeper.abandoned.len(), 1);
    drop(program);
    let until = Instant::now() + COPY;
    while !world.keeper.abandoned.is_empty() {
        assert!(Instant::now() < until);
        world.keeper.turn(&world.signals, LOCK_STEP);
    }
}

#[test]
fn clients_hear_why_a_broken_sandbox_ended() {
    let mut world = World::new("broken");
    let (program, stop) = (world.running(), world.client());
    end(&world.inside);
    world.turn();
    assert!(world.keeper.step(&world.signals));
    assert_eq!(refusal(&program), "build_failed");
    assert_eq!(heard(&stop), Some(FromKeeper::Stopped {}));
}

#[test]
fn a_program_that_ends_when_asked_reports_its_code() {
    let mut world = World::new("asked");
    let (program, stop) = (world.running(), world.client());
    say(&stop, &FromClient::Stop { grace_ms: 5000 });
    world.turn();
    let inside = std::mem::replace(&mut world.inside, channel().0);
    let process = world.process.try_clone().unwrap();
    let supervisor = thread::spawn(move || {
        let asked = heard::<ToSupervisor>(&inside);
        assert!(matches!(asked, Some(ToSupervisor::Stop { .. })));
        let (code, signal) = (Some(3), None);
        let exited = FromSupervisor::Exited {
            job: 1,
            code,
            signal,
        };
        send(inside.as_fd(), &exited, &[]).unwrap();
        end(&inside);
        pidfd_send_signal(&process, Signal::KILL).unwrap();
    });
    assert!(world.keeper.step(&world.signals));
    supervisor.join().unwrap();
    let exited = heard(&program);
    assert!(matches!(
        exited,
        Some(FromKeeper::Exited { code: Some(3), .. })
    ));
    assert_eq!(heard(&program), Some(FromKeeper::Stopped {}));
    assert_eq!(heard(&stop), Some(FromKeeper::Stopped {}));
}

#[test]
fn a_stuck_keeper_ends_with_what_was_left() {
    let mut world = World::new("left");
    let program = world.running();
    let runtime = world.keeper.place.runtime.try_clone().unwrap();
    world.keeper.failed = Some(build_failed("self-check"));
    world.keeper.stop = Some(0);
    // The channel stays open, so something is still there.
    assert!(!world.keeper.step(&world.signals));
    let Some(FromKeeper::Refused { note, .. }) = heard(&program) else {
        panic!();
    };
    assert_eq!(note.code, "stop_failed");
    assert_eq!(note.args["detail"], "build_failed");
    // Now only process 1 is left, and `bwrap` has ended.
    let mut other = Command::new("/bin/sleep").arg("60").spawn().unwrap();
    let pid = Pid::from_child(&other);
    world.keeper.sandbox.first = Some(First {
        pidfd: pidfd_open(pid, PidfdFlags::empty()).unwrap(),
        pid: pid.as_raw_pid(),
        start: 0,
    });
    end(&world.inside);
    world.turn();
    assert!(world.keeper.sandbox.control.is_none());
    assert!(!world.keeper.turn(&world.signals, LOCK_STEP), "it spins");
    assert!(!world.keeper.ending() && !is_free(&runtime));
    let killer = thread::spawn(move || {
        thread::sleep(LOCK_STEP);
        other.kill().unwrap();
        other.wait().unwrap();
    });
    assert!(!world.keeper.step(&world.signals), "it waits for the end");
    assert!(world.keeper.step(&world.signals));
    killer.join().unwrap();
    assert!(is_free(&runtime));
}

#[test]
fn every_start_carries_the_xwayland_arguments() {
    let mut world = World::new("xwayland");
    let args = Some(vec!["-terminate".to_string()]);
    world.keeper.xwayland.clone_from(&args);
    // The first one joins too: both go through `start`. Both stay: one that leaves is signalled.
    let clients = [world.client(), world.client()];
    for client in &clients {
        say(client, &join());
        world.turn();
        let Some(ToSupervisor::Start { xwayland, .. }) = heard(&world.inside) else {
            panic!("no start");
        };
        assert_eq!(xwayland, args);
    }
}
