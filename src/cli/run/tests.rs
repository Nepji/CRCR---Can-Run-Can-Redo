use super::*;
use crate::cli::tag::tests::{Arg, Cli};
use crate::launch::protocol::Note;
use crate::texts::Lang;
use rustix::net::{AddressFamily, SocketFlags, SocketType, socketpair};
use std::fs::File;
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::Command;

fn exited(code: Option<i32>, signal: Option<i32>, hints: Vec<Note>) -> FromKeeper {
    FromKeeper::Exited {
        code,
        signal,
        hints,
    }
}

/// The client with these answers and signals waiting; and the keeper's end.
fn followed(
    answers: &[FromKeeper],
    raised: &[i32],
    lock: bool,
    open: bool,
) -> (std::result::Result<Ended, &'static str>, Option<OwnedFd>) {
    let (kind, flags) = (SocketType::SEQPACKET, SocketFlags::CLOEXEC);
    let (ours, theirs) = socketpair(AddressFamily::UNIX, kind, flags, None).unwrap();
    for answer in answers {
        send(theirs.as_fd(), answer, &[]).unwrap();
    }
    let theirs = open.then_some(theirs);
    let null = File::options()
        .read(true)
        .write(true)
        .open("/dev/null")
        .unwrap();
    let (given, mut io) = io::prepare([null.as_fd(); 3]).unwrap();
    drop(given);
    // Records of a signalfd.
    let (signals, mut raise) = UnixStream::pair().unwrap();
    signals.set_nonblocking(true).unwrap();
    for signal in raised {
        let mut record = [0; 128];
        record[..4].copy_from_slice(&signal.to_ne_bytes());
        raise.write_all(&record).unwrap();
    }
    let lock = lock.then(|| Lock { file: null.into() });
    let sink = || Box::new(std::io::sink());
    let mut out = Out::new(true, Lang::En, sink(), sink());
    let limit = Duration::from_millis(100);
    let ended = follow(ours, &signals.into(), &mut io, lock, limit, "u", &mut out);
    (ended.map_err(|error| error.code), theirs)
}

const STARTED: FromKeeper = FromKeeper::Started { joined: false };

#[test]
fn the_end_of_the_program_is_the_answer() {
    let hint = Note {
        code: "hint_possible".into(),
        args: [("limit".into(), "no-net".into())].into(),
    };
    let warning = FromKeeper::Warning { note: hint.clone() };
    let answers = [warning, STARTED, exited(Some(3), None, vec![hint])];
    let Ok(Ended::Exited(Some(3), None, hints)) = followed(&answers, &[], false, true).0 else {
        panic!();
    };
    assert_eq!(hints[0].code, "hint_possible");
    // `stopped` alone: it was killed.
    let answers = [STARTED, FromKeeper::Stopped {}];
    let ended = followed(&answers, &[], false, true).0;
    assert!(matches!(ended, Ok(Ended::Exited(None, Some(9), _))));
}

#[test]
fn a_start_without_an_answer_is_an_error() {
    let code = |answers: &[FromKeeper], lock, open| followed(answers, &[], lock, open).0.err();
    assert_eq!(code(&[], true, true), Some("busy"));
    assert_eq!(code(&[], false, true), Some("build_failed"));
    assert_eq!(code(&[], false, false), Some("build_failed"));
    assert_eq!(code(&[STARTED], false, false), Some("build_failed"));
    let stopped = [FromKeeper::Stopped {}];
    assert_eq!(code(&stopped, true, true), Some("busy"));
    assert_eq!(code(&stopped, false, true), Some("busy"));
    let early = exited(Some(0), None, vec![]);
    assert_eq!(code(&[early], false, true), Some("build_failed"));
    assert_eq!(code(&[STARTED, STARTED], false, true), Some("build_failed"));
    let refused = |code: &str| FromKeeper::Refused {
        note: Note {
            code: code.into(),
            args: [("detail".into(), "d".into())].into(),
        },
        exit: 125,
    };
    assert_eq!(code(&[refused("differs")], true, true), Some("differs"));
    assert_eq!(code(&[refused("x")], true, true), Some("build_failed"));
}

#[test]
fn a_signal_cancels_a_start_and_reaches_a_program() {
    let (ended, keeper) = followed(&[], &[SIGINT], false, true);
    assert!(matches!(ended, Ok(Ended::Cancelled(SIGINT))));
    let end = receive::<FromClient>(keeper.unwrap().as_fd(), MAX_PACKET);
    assert!(end.unwrap().is_none());

    let (kind, flags) = (SocketType::SEQPACKET, SocketFlags::CLOEXEC);
    let (ours, theirs) = socketpair(AddressFamily::UNIX, kind, flags, None).unwrap();
    let null = File::open("/dev/null").unwrap();
    let (given, mut io) = io::prepare([null.as_fd(); 3]).unwrap();
    drop(given);
    let (signals, mut raise) = UnixStream::pair().unwrap();
    signals.set_nonblocking(true).unwrap();
    send(theirs.as_fd(), &STARTED, &[]).unwrap();
    let keeper = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        let mut record = [0; 128];
        record[..4].copy_from_slice(&SIGTERM.to_ne_bytes());
        raise.write_all(&record).unwrap();
        let (message, _) = receive::<FromClient>(theirs.as_fd(), MAX_PACKET)
            .unwrap()
            .unwrap();
        send(theirs.as_fd(), &exited(None, Some(SIGTERM), vec![]), &[]).unwrap();
        // An end of the signals would be read as a signal.
        (message, raise)
    });
    let sink = || Box::new(std::io::sink());
    let mut out = Out::new(false, Lang::En, sink(), sink());
    let ended = follow(ours, &signals.into(), &mut io, None, FIRST, "u", &mut out);
    assert_eq!(
        keeper.join().unwrap().0,
        FromClient::Signal { signal: SIGTERM }
    );
    assert!(matches!(ended, Ok(Ended::Exited(None, Some(SIGTERM), _))));
}

#[test]
fn a_signal_does_not_hide_an_answer_that_came_before() {
    let warning = || FromKeeper::Warning {
        note: Note {
            code: "hint_possible".into(),
            args: Default::default(),
        },
    };
    let ended = exited(None, Some(SIGTERM), vec![]);
    for lock in [false, true] {
        let answers = [warning(), STARTED, ended.clone()];
        let (ended, keeper) = followed(&answers, &[SIGTERM], lock, true);
        assert!(matches!(ended, Ok(Ended::Exited(None, Some(SIGTERM), _))));
        let (message, _) = receive::<FromClient>(keeper.unwrap().as_fd(), MAX_PACKET)
            .unwrap()
            .unwrap();
        assert_eq!(message, FromClient::Signal { signal: SIGTERM });
    }
    let ended = followed(&[warning()], &[SIGTERM], true, true).0;
    assert!(matches!(ended, Ok(Ended::Cancelled(SIGTERM))));
    let ended = followed(&[FromKeeper::Stopped {}], &[SIGTERM], true, true).0;
    assert_eq!(ended.err(), Some("busy"));
}

/// Where it does stop, this test never ends.
#[test]
fn a_joiner_with_the_lock_is_not_stopped() {
    let ended = followed(&[], &[SIGTSTP, SIGINT], true, true).0;
    assert!(matches!(ended, Ok(Ended::Cancelled(SIGINT))));
}

/// Exit 125 with this code, in `folder` of the made-up home.
#[track_caller]
fn refused_in(cli: &Cli, folder: &str, args: &[Arg], code: &str) {
    let mut command = cli.command(&[&"run", &"--json"]);
    let done = command.args(args).current_dir(cli.tmp.at(folder)).output();
    let done = done.unwrap();
    let text = String::from_utf8(done.stdout).unwrap();
    let last: serde_json::Value = serde_json::from_str(text.lines().last().unwrap()).unwrap();
    assert_eq!(
        (last["code"].as_str(), &last["exit"]),
        (Some(code), &json!(125)),
        "{last}"
    );
}

#[test]
fn drive_c_is_that_of_the_current_folder() {
    let cli = Cli::new("run-drive-c");
    let root = cli.sandbox("Box", &[]);
    let app = r"C:\x.exe";
    // Planted: a Linux file of that name never counts, also after `--`.
    for folder in ["home", "home/Box"] {
        cli.tmp.file(Path::new(folder).join(app), "MZ");
    }
    let before = cli.seen();
    for folder in ["home", "home/Box/.crcr"] {
        for args in [&[&app as Arg][..], &[&"--plan", &app], &[&"--", &app]] {
            refused_in(&cli, folder, args, "drive_c_where");
        }
        refused_in(&cli, folder, &[&r"c:\x"], "drive_c_where");
    }
    refused_in(&cli, "home", &[&r"./C:\x.exe"], "not_in_sandbox");
    refused_in(&cli, "home", &[&"C:/x.exe"], "not_found");

    // In a sandbox its rules apply; whether this host has an engine must not matter.
    let none: Arg = &"proton:none";
    for args in [
        &[&"--engine", none, &app][..],
        &[&"--plan", &"--engine", none, &app],
    ] {
        refused_in(&cli, "home/Box", args, "engine_missing");
    }
    refused_in(&cli, "home/Box", &[&r"C:\x.lnk"], "engine_wrong");
    assert!(before == cli.seen(), "something was changed");
    assert!(!root.join(".crcr/units").exists());
}

#[test]
fn a_deleted_current_folder_is_an_error() {
    let cli = Cli::new("run-deleted");
    let root = cli.sandbox("Box", &["gone"]);
    for more in [&[][..], &[&"--plan" as Arg]] {
        let mut args: Vec<Arg> = vec![&"run", &"--json"];
        args.extend(more);
        args.push(&r"C:\x.exe");
        let own = cli.command(&args);
        let folder = root.join("gone");
        std::fs::create_dir_all(&folder).unwrap();
        let mut command = Command::new("/bin/sh");
        command.env_clear().current_dir(&folder);
        command.envs(
            own.get_envs()
                .filter_map(|(name, value)| Some((name, value?))),
        );
        command.args(["-c", r#"rmdir "$PWD"; exec "$0" "$@""#]);
        let done = command.arg(own.get_program()).args(own.get_args()).output();
        let done = done.unwrap();
        let text = String::from_utf8(done.stdout).unwrap();
        assert!(!folder.exists());
        assert!(text.contains(r#""code":"not_found""#), "{text}");
        assert_eq!(done.status.code(), Some(125));
    }
}

#[test]
fn the_other_engine_is_named_after_an_own_error() {
    let of = |engine| Installed {
        engine,
        folder: "/e".into(),
    };
    let (wine, proton) = (of(Engine::Wine), of(Engine::Proton("P 1".into())));
    let native = of(Engine::Native);
    let both = [wine.clone(), proton.clone(), proton.clone()];
    let exe = "/home/a b/x.Exe";
    let hint = |engine: &Installed, file: &str, limited, code, all: &[Installed]| {
        let hint = other_engine(engine, Path::new(file), limited, code, || all.to_vec())?;
        assert_eq!(hint.code, "hint_other_engine");
        assert_eq!(hint.args[1], ("file", encode_path(Path::new(file))));
        Some(hint.args[0].1.clone())
    };
    let failed = Some(1);
    assert_eq!(hint(&wine, exe, false, failed, &both).unwrap(), "proton");
    assert_eq!(hint(&proton, exe, false, Some(3), &both).unwrap(), "wine");
    let quote = "/home/a\"b.exe";
    assert_eq!(hint(&proton, quote, false, failed, &both).unwrap(), "wine");
    for (case, engine, file, limited, code, all) in [
        ("limit", &wine, exe, true, failed, &both[..]),
        ("success", &wine, exe, false, Some(0), &both),
        ("script", &proton, exe, false, Some(125), &both),
        ("ctrl+c", &proton, exe, false, Some(130), &both),
        ("signal", &wine, exe, false, None, &both),
        ("only wine", &wine, exe, false, failed, &both[..1]),
        ("only proton", &proton, exe, false, failed, &both[1..]),
        ("linux", &native, exe, false, failed, &both),
        ("drive", &proton, r"C:\x.exe", false, failed, &both),
        ("package", &wine, "/home/x.msi", false, failed, &both),
        ("batch", &wine, "/home/x.bat", false, failed, &both),
        ("quote", &wine, quote, false, failed, &both),
    ] {
        assert_eq!(hint(engine, file, limited, code, all), None, "{case}");
    }
}

#[test]
fn a_disposable_run_shares_the_root_with_nothing() {
    let tmp = crate::policy::forbidden::tests::Tmp::new("cli-run", "free");
    let runtime: OwnedFd = File::open(tmp.folder("runtime")).unwrap().into();
    let free = |once| free(&runtime, Path::new("/root"), once).map_err(|error| error.code);
    // A process that another test starts keeps a copy of a lock until its `exec`: what must be free is asked again.
    let again = || std::thread::sleep(std::time::Duration::from_millis(10));
    let held = |hold| {
        let taken = || lock::running(runtime.as_fd(), hold).unwrap();
        (0..500)
            .find_map(|_| taken().or_else(|| (again(), None).1))
            .unwrap()
    };
    let is_free = |once| (0..500).any(|_| free(once).is_ok() || (again(), false).1);
    assert!(is_free(false) && is_free(true));
    let other = held(Hold::Shared);
    assert_eq!((free(false), free(true)), (Ok(()), Err("running")));
    drop(other);
    let other = held(Hold::Exclusive);
    assert_eq!((free(false), free(true)), (Err("running"), Err("running")));
    drop(other);
    // Given back at once: the keeper takes it again.
    assert!(is_free(true));
    held(Hold::Exclusive);
}
