use super::*;
use std::io::Read;

fn filled(arg: &str) -> Option<Vec<u8>> {
    let numbers: Vec<i32> = (20..33).collect();
    fill(&[arg.to_string()], &numbers).map(|mut all| all.remove(0))
}

#[test]
fn only_a_whole_number_after_the_sign_is_a_descriptor() {
    for (arg, bytes) in [
        ("@0", &b"20"[..]),
        ("@12", b"32"),
        ("--bind-fd", b"--bind-fd"),
        ("a@0", b"a@0"),
        ("%2500", b"%00"),
        ("%0A", b"\n"),
        ("", b""),
    ] {
        assert_eq!(filled(arg).as_deref(), Some(bytes), "{arg}");
    }
    // `%400` is not the canonical form of `@0`, so it cannot become a descriptor either.
    for arg in [
        "%400", "@x", "@", "@13", "@-1", "@+1", "@01", "@0 ", "%", "%4", "%zz", "%00", "%0a",
    ] {
        assert_eq!(filled(arg), None, "{arg}");
    }
}

#[test]
fn a_descriptor_may_be_named_by_its_link() {
    for (arg, bytes) in [
        ("/proc/self/fd/@0", &b"/proc/self/fd/20"[..]),
        ("/proc/self/fd/@12", b"/proc/self/fd/32"),
        ("/proc/self/fd/0", b"/proc/self/fd/0"),
        ("a/proc/self/fd/@0", b"a/proc/self/fd/@0"),
    ] {
        assert_eq!(filled(arg).as_deref(), Some(bytes), "{arg}");
    }
    // `%400` stays text behind the link too, and is not the canonical form of `@0`.
    for end in ["@", "@13", "@01", "@0/x", "@x", "%400"] {
        assert_eq!(filled(&format!("/proc/self/fd/{end}")), None, "{end}");
    }
}

#[test]
fn options_file_starts_at_the_first_option() {
    let control = File::open("/dev/null").unwrap();
    let options = [b"--dir".to_vec(), vec![], b"a b".to_vec()];
    let mut file = options_file(&options, &[], control.as_fd()).unwrap();
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, b"--dir\0\0a b\0");
    for fd in [file.as_fd(), control.as_fd()] {
        assert_eq!(rustix::io::fcntl_getfd(fd), Ok(FdFlags::empty()));
    }
}

/// Written by another process: a copy of our descriptor in a child of another test would make it busy.
fn script(path: &Path, text: &str) {
    let mut sh = Command::new("/bin/sh");
    sh.args([
        "-c",
        r#"printf '#!/bin/sh\n%s\n' "$1" > "$0"; chmod 755 "$0""#,
    ]);
    assert!(sh.arg(path).arg(text).status().unwrap().success());
}

#[test]
fn only_an_nft_that_loads_the_rules_is_right() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/tmp")
        .join(format!("load-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let nft = |name: &str, text: &str| {
        let path = folder.join(name);
        script(&path, text);
        names::encode_path(&path)
    };
    let right = nft(
        "right",
        r#"[ "$*" = "-f -" ] && [ "$(cat)" = "the rules" ]"#,
    );
    let refuses = nft("refuses", "echo bad >&2; exit 1");
    let hangs = nft("hangs", "exec sleep 60");
    let said = |rules, nft: Option<&String>| {
        load(rules, nft.map(String::as_str)).map_err(|error| error.to_string())
    };
    assert_eq!(said(None, None), Ok(()));
    assert_eq!(said(Some("the rules"), Some(&right)), Ok(()));
    assert!(said(Some("others"), Some(&right)).is_err());
    let refused = said(Some("the rules"), Some(&refuses));
    assert_eq!(refused, Err("exit status: 1: bad\n".into()));
    let missing = names::encode_path(&folder.join("missing"));
    assert!(said(Some("the rules"), Some(&missing)).is_err());
    let begin = std::time::Instant::now();
    assert!(said(Some("the rules"), Some(&hangs)).is_err());
    // The keeper waits 5 s for the stage.
    assert!(begin.elapsed() < Duration::from_millis(4500));
    for (rules, nft) in [(Some("the rules"), None), (None, Some(&right))] {
        assert!(said(rules, nft).is_err());
    }
    std::fs::remove_dir_all(&folder).unwrap();
}

/// A script instead of `bwrap` shows what it is started with.
#[test]
#[ignore = "needs named Unix sockets; run outside any other sandbox"]
fn becomes_the_tool_with_the_options_and_an_empty_mask() {
    let own = std::env::current_exe().unwrap();
    let mut found = own.ancestors().map(|folder| folder.join("crcr"));
    let binary = found
        .find(|path| path.is_file())
        .expect("target/debug/crcr");
    let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/tmp")
        .join(format!("stage-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let script = folder.join("tool");
    let line = "#!/bin/sh\ntr '\\0' '\\n' <\"/proc/self/fd/$2\"\nshift 2\necho \"$1 $2 $3\"\n\
                grep SigBlk /proc/self/status\n";
    std::fs::write(&script, line).unwrap();
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(&script, mode).unwrap();

    let mut command = Command::new(binary);
    command.arg("__stage").arg(&folder);
    let child = command
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let dir = File::open(&folder).unwrap();
    let at = address(dir.as_fd(), SOCKET).unwrap();
    let kind = SocketType::SEQPACKET;
    let control = socket_with(AddressFamily::UNIX, kind, SocketFlags::CLOEXEC, None).unwrap();
    let begin = std::time::Instant::now();
    while rustix::net::connect(&control, &at).is_err() {
        assert!(begin.elapsed().as_secs() < 5, "no socket");
        std::thread::yield_now();
    }
    let setup = ToStage::Setup {
        nft: None,
        tools: crate::launch::protocol::Tools {
            nft: None,
            bwrap: names::encode_path(&script),
        },
        args: vec!["--file".into(), "@0".into(), "a%0Ab".into()],
    };
    send(control.as_fd(), &setup, &[dir.as_fd()]).unwrap();
    let (answer, _) = receive::<FromStage>(control.as_fd(), MAX_MESSAGE)
        .unwrap()
        .unwrap();
    assert_eq!(answer, FromStage::StageReady {});
    let out = child.wait_with_output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        (lines[0], &lines[2..5]),
        ("--file", &["a", "b", "-- /run/crcr __inside"][..])
    );
    assert!(lines[1].parse::<i32>().unwrap() > 2, "{text}");
    assert_eq!(lines[5], "SigBlk:\t0000000000000000");
    assert!(!folder.join(SOCKET).exists());
    std::fs::remove_dir_all(&folder).unwrap();
}
