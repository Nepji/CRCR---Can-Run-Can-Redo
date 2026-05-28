//! What the session offers: names of sockets, and what comes of them.
use super::*;
use std::os::unix::net::UnixListener;

struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Folder {
    fn new(name: &str) -> Folder {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/tmp")
            .join(format!("wayland-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(path.join("unit")).unwrap();
        Folder(path)
    }

    fn unit(&self) -> File {
        File::open(self.0.join("unit")).unwrap()
    }

    fn listen(&self, name: &str) -> UnixListener {
        let folder = File::open(&self.0).unwrap();
        // The whole path is too long for an address.
        UnixListener::bind(format!("/proc/self/fd/{}/{name}", folder.as_raw_fd())).unwrap()
    }

    fn found(&self, wayland: Option<&str>, x11: bool) -> Result<Found> {
        let session = Session {
            wayland: wayland.map(OsString::from),
            runtime: Some(self.0.clone()),
            x11,
        };
        connect_in(&session, self.unit().as_fd(), "unit")
    }
}

fn same(open: &OwnedFd, path: &Path) -> bool {
    let id = |file: rustix::fs::Stat| (file.st_dev, file.st_ino);
    id(rustix::fs::fstat(open).unwrap()) == id(rustix::fs::stat(path).unwrap())
}

/// The code of the warning; "shown" or "silent" without one.
fn outcome(found: &Found) -> &'static str {
    match found {
        (Some(_), None) => "shown",
        (None, None) => "silent",
        (_, Some(warning)) => warning.code,
    }
}

#[test]
fn without_a_socket() {
    let folder = Folder::new("none");
    let cases = [
        (None, false, "silent"),
        (None, true, "x11_no_window"),
        (Some("gone"), false, "silent"),
        (Some("gone"), true, "x11_no_window"),
    ];
    for (wayland, x11, code) in cases {
        let found = folder.found(wayland, x11).unwrap();
        assert_eq!(outcome(&found), code, "{wayland:?} {x11}");
    }
    let session = Session {
        wayland: Some("wayland-0".into()),
        runtime: None,
        x11: false,
    };
    let found = connect_in(&session, folder.unit().as_fd(), "unit").unwrap();
    assert_eq!(outcome(&found), "silent");
}

#[test]
fn an_engine_that_needs_a_display_is_refused() {
    let cases = [
        ("x11_no_window", "x11_only"),
        ("wayland_open", "wayland_open"),
        ("wayland_failed", "wayland_failed"),
    ];
    for (code, refused) in cases {
        assert_eq!(
            outcome(&needed(nothing(code, vec![]).unwrap(), false).unwrap()),
            code
        );
        let error = needed(nothing(code, vec![]).unwrap(), true).unwrap_err();
        assert_eq!((error.kind, error.code), (Kind::Refused, refused));
    }
    assert!(needed((None, None), true).is_ok());
}

#[test]
fn a_joiner_is_told_what_the_first_start_was() {
    for (code, refused) in [
        ("x11_no_window", "x11_only"),
        ("wayland_open", "wayland_open"),
        ("wayland_failed", "wayland_failed"),
    ] {
        let args = vec![("name", "n".to_string()), ("reason", "r".to_string())];
        let why = Warning { code, args };
        let error = joiner_refusal(&why);
        assert_eq!((error.kind, error.code), (Kind::Refused, refused));
        assert_eq!(error.args, why.args);
        let cause = "the sandbox is already running without a display";
        assert_eq!(error.detail.as_deref(), Some(cause));
    }
}

#[test]
fn any_variable_makes_a_desktop() {
    for (wayland, x11, any) in [
        (None, false, false),
        (Some("w"), false, true),
        (None, true, true),
        (Some("w"), true, true),
    ] {
        let session = Session {
            wayland: wayland.map(OsString::from),
            runtime: None,
            x11,
        };
        assert_eq!(session.any(), any, "{wayland:?} {x11}");
    }
}

#[test]
fn the_gate_decides_without_a_context() {
    let cases = [
        (&["wl_shm", "wp_viewporter"][..], "shown"),
        (&["wl_shm", "zwlr_layer_shell_v1"], "wayland_open"),
        (
            &["zwp_virtual_keyboard_manager_v1", "wl_shm"],
            "wayland_open",
        ),
    ];
    for (globals, code) in cases {
        let folder = Folder::new("gate");
        let (wire, peer) = against(5000, move |peer| peer.answer(globals));
        let host = File::open("/dev/null").unwrap().into();
        let found = decide(wire, host, folder.unit().as_fd(), "unit").unwrap();
        assert_eq!(outcome(&found), code, "{globals:?}");
        if let Some(display) = found.0 {
            assert!(display.context.is_none());
            assert!(same(&display.socket, Path::new("/dev/null")));
        }
        assert!(peer.join().unwrap().is_empty(), "{globals:?}");
    }
}

/// The second look itself needs a named socket, see `behind_a_context_the_second_look_decides`.
#[test]
fn a_failed_context_never_falls_back_to_the_host() {
    let folder = Folder::new("fallback");
    // Everything else is harmless, so the host's socket would pass the gate.
    let (wire, peer) = against(5000, |peer| {
        while let Some((object, opcode, body)) = peer.request() {
            let answer = match (object, opcode) {
                (DISPLAY, 1) => [offer(1, "wl_shm"), offer(2, MANAGER)].concat(),
                (DISPLAY, 0) => event(number(&body, 0).unwrap(), 0, &[0; 4]),
                (CONTEXTS, 1) => event(DISPLAY, 0, &[0; 12]),
                _ => continue,
            };
            let _ = peer.stream.write_all(&answer);
        }
    });
    let host = File::open("/dev/null").unwrap().into();
    let error = decide(wire, host, folder.unit().as_fd(), "unit").unwrap_err();
    assert_eq!((error.kind, error.code), (Kind::Failed, "build_failed"));
    assert!(!folder.0.join("unit").join(SOCKET).exists());
    peer.join().unwrap();
}

#[test]
#[ignore = "needs named sockets; run outside any other sandbox"]
fn without_a_context_only_harmless_globals() {
    for (extra, code) in [
        ("wp_viewporter", "shown"),
        ("zwlr_layer_shell_v1", "wayland_open"),
    ] {
        let folder = Folder::new("plain");
        let listener = folder.listen("w");
        let peer = thread::spawn(move || {
            let (stream, files) = (listener.accept().unwrap().0, vec![]);
            Peer { stream, files }.answer(&["wl_shm", extra])
        });
        let found = folder.found(Some("w"), true).unwrap();
        assert_eq!(outcome(&found), code);
        if let Some(display) = found.0 {
            assert!(display.context.is_none());
            assert!(same(&display.socket, &folder.0.join("w")));
        }
        assert!(peer.join().unwrap().is_empty());
    }
}

#[test]
#[ignore = "needs named sockets; run outside any other sandbox"]
fn behind_a_context_the_second_look_decides() {
    let cases = [
        // Still listed is no failure.
        (Some(&["wl_shm", MANAGER][..]), "shown"),
        (
            Some(&["wl_shm", "org_kde_kwin_fake_input"][..]),
            "wayland_open",
        ),
        (None, "build_failed"),
    ];
    for (inside, code) in cases {
        let folder = Folder::new("context");
        let listener = folder.listen("w");
        let peer = thread::spawn(move || {
            let (stream, files) = (listener.accept().unwrap().0, vec![]);
            let mut first = Peer { stream, files };
            first.answer(&["wl_shm", MANAGER, "org_kde_kwin_fake_input"]);
            let Some(inside) = inside else { return };
            let inner = UnixListener::from(first.files.remove(0));
            inner.set_nonblocking(false).unwrap();
            let (stream, files) = (inner.accept().unwrap().0, vec![]);
            Peer { stream, files }.answer(inside);
        });
        let found = folder.found(Some("w"), true);
        let name = folder.0.join("unit").join(SOCKET);
        match found {
            Ok(found) => {
                assert_eq!(outcome(&found), code);
                let shown = found.0.is_some_and(|display| {
                    assert!(
                        same(&display.socket, &name),
                        "not the socket of the context"
                    );
                    display.context.is_some()
                });
                assert_eq!((shown, name.exists()), (code == "shown", code == "shown"));
            }
            Err(error) => {
                assert_eq!((error.kind, error.code), (Kind::Failed, code));
                assert!(!name.exists());
            }
        }
        peer.join().unwrap();
    }
}

#[test]
#[ignore = "needs named sockets; run outside any other sandbox"]
fn the_default_name_is_never_used() {
    let folder = Folder::new("ssh");
    let _listener = folder.listen("wayland-0");
    assert_eq!(outcome(&folder.found(None, false).unwrap()), "silent");
    assert_eq!(
        outcome(&folder.found(None, true).unwrap()),
        "wayland_failed"
    );
}
