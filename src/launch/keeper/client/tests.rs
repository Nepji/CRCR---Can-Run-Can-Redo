use super::super::chain::tests::channel;
use super::super::serve::listen;
use super::*;
use crate::launch::plan::tests::drive_c::{mark, planned_on_c};
use crate::policy::forbidden::tests::Tmp;
use std::fs::{self, File};

fn info(version: &str) -> FromKeeper {
    FromKeeper::Info {
        version: version.into(),
        unit: "u".into(),
        engine: "native".into(),
        once: false,
        limits: vec![],
        access: None,
        programs: vec![],
    }
}

#[test]
fn only_the_same_version_is_a_keeper() {
    let ask = |answer: &dyn Fn(OwnedFd)| {
        let (ours, theirs) = channel();
        answer(theirs);
        ask(ours, Path::new("/r")).map(drop).map_err(|e| e.code)
    };
    let say = |answer: FromKeeper| {
        move |to: OwnedFd| {
            send(to.as_fd(), &answer, &[]).unwrap();
            // Open until the answer is read.
            std::mem::forget(to);
        }
    };
    assert_eq!(ask(&say(info(VERSION.trim()))), Ok(()));
    assert_eq!(ask(&say(info("0"))), Err("busy_version"));
    assert_eq!(ask(&say(FromKeeper::Stopped {})), Err("busy_version"));
    let garbage = |to: OwnedFd| {
        rustix::io::write(&to, b".nonsense").unwrap();
        std::mem::forget(to);
    };
    assert_eq!(ask(&garbage), Err("busy_version"));
    assert_eq!(ask(&drop), Err("busy"));
    let begin = Instant::now();
    assert_eq!(ask(&|to| std::mem::forget(to)), Err("busy"));
    assert!(begin.elapsed() < ANSWER * 2);
}

#[test]
#[ignore = "needs named sockets; run outside any other sandbox"]
fn a_socket_without_a_keeper_is_none() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/tmp");
    let base = base.join(format!("find-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(base.join("u")).unwrap();
    let runtime = File::open(&base).unwrap();
    let dir = File::open(base.join("u")).unwrap();
    let find = |unit| find(runtime.as_fd(), unit, &base).map(|it| it.is_some());
    assert_eq!(find("nowhere"), Ok(false));
    assert_eq!(find("u"), Ok(false));
    let (listener, _) = listen(dir.as_fd(), &base.join("u")).unwrap();
    // Nobody accepts: silence, and at last a full queue.
    let at = stage::address(dir.as_fd(), SOCKET).unwrap();
    assert_eq!(find("u").unwrap_err().code, "busy");
    let flags = SocketFlags::CLOEXEC | SocketFlags::NONBLOCK;
    let open = || {
        let kind = SocketType::SEQPACKET;
        let one = socket_with(AddressFamily::UNIX, kind, flags, None).unwrap();
        connect(&one, &at).map(|()| one)
    };
    let queue: Vec<_> = std::iter::from_fn(|| open().ok()).take(1000).collect();
    assert!(queue.len() < 1000);
    let begin = Instant::now();
    assert_eq!(find("u").unwrap_err().code, "busy");
    assert!(begin.elapsed() < Duration::from_secs(1));
    drop(listener);
    assert_eq!(find("u"), Ok(false));
    fs::remove_dir_all(&base).unwrap();
}

#[test]
fn a_program_on_drive_c_joins_by_its_windows_path() {
    let tmp = Tmp::new("launch-plan", "c-join");
    mark(&tmp, 2);
    let plan = planned_on_c(&tmp, "a/d e", b"C:\\x y\\\xff.exe").unwrap();
    let parts = Parts {
        argv: vec![plan.engine_path().into(), "-x".into()],
        ..Parts::default()
    };
    let FromClient::Join {
        program, argv, cwd, ..
    } = join(&plan, &parts, false)
    else {
        panic!()
    };
    assert_eq!(program, r"C:\x y\%FF.exe");
    assert_eq!(argv, [r"C:\x y\%FF.exe", "-x"]);
    assert_eq!(cwd, "/sandbox/a/d e");
}

#[test]
fn a_window_is_asked_for_from_a_desktop_only() {
    use crate::engines::Engine;
    use crate::launch::plan::tests::{NO, engine, games, planned};
    let window = |plan: &Plan, parts: &Parts, desktop| match join(plan, parts, desktop) {
        FromClient::Join { window, .. } => window,
        other => panic!("{other:?}"),
    };
    let tmp = Tmp::new("launch-client", "window");
    mark(&tmp, 2);
    let exe = planned_on_c(&tmp, "a", b"C:\\x.exe").unwrap();
    let none = Parts::default();
    assert!(window(&exe, &none, true));
    assert!(!window(&exe, &none, false));
    let other = Tmp::new("launch-client", "window-native");
    let native = planned(
        games(&other, &[(".", NO)]),
        ".",
        &[],
        engine(Engine::Native, ""),
    );
    assert!(!window(&native, &none, true));
    let needs = Parts {
        needs_display: true,
        ..Parts::default()
    };
    assert!(window(&native, &needs, true));
}

#[test]
fn a_disposable_run_is_known_to_its_keeper() {
    use crate::engines::Engine;
    use crate::launch::plan::tests::{NO, engine, games, planned};
    let tmp = Tmp::new("launch-client", "once");
    let mut plan = planned(
        games(&tmp, &[(".", NO)]),
        ".",
        &[],
        engine(Engine::Native, ""),
    );
    for once in [false, true] {
        plan.request.once = once;
        let parts = plan.parts(false).unwrap();
        assert_eq!(describe(&plan, &parts, vec![]).0.once, once);
    }
}

#[test]
fn a_bubblewrap_without_the_layer_is_missing_it() {
    let tmp = Tmp::new("launch-client", "overlays");
    let fake = |name: &str, help: &str| {
        let path = tmp.at(name);
        // Written by another process: a copy of our descriptor in another test would make it busy.
        let mut sh = std::process::Command::new("/bin/sh");
        let text = r#"printf '#!/bin/sh\necho "%s"\n' "$1" > "$0"; chmod 755 "$0""#;
        sh.args(["-c", text]).arg(&path).arg(help);
        assert!(sh.status().unwrap().success());
        overlays(&path, ANSWER)
    };
    fake("new", "    --tmp-overlay DEST").unwrap();
    let old = fake("old", "    --overlay-src SRC");
    assert_eq!(old.map_err(|error| error.code), Err("once_missing"));
}
