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
