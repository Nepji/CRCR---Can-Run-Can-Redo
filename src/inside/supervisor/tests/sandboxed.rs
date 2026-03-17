//! As pid 1 in a real `bwrap`.
use super::*;

/// The supervisor as pid 1, on the lines of ADR 3.7 without filters.
fn boxed(name: &str) -> (Sup, PathBuf) {
    let inside = folder(name);
    let line = r#"exec bwrap --unshare-user --disable-userns --unshare-pid --unshare-ipc --unshare-uts \
--unshare-cgroup-try --unshare-net --hostname crcr --cap-drop ALL --new-session --die-with-parent \
--as-pid-1 --clearenv --ro-bind /usr /usr --symlink usr/bin /bin --symlink usr/sbin /sbin \
--symlink usr/lib /lib --symlink usr/lib64 /lib64 --tmpfs /etc --proc /proc --dev /dev \
--perms 1777 --tmpfs /tmp --tmpfs /run --ro-bind "$0" /run/crcr --bind "$1" /sandbox \
--tmpfs /sandbox/.crcr --remount-ro /sandbox/.crcr --remount-ro /etc --remount-ro / --chdir / \
-- /run/crcr __inside 3 3<&0 </dev/null"#;
    let sup = launch(line, &[binary().into(), inside.clone().into()]);
    (sup, inside)
}

fn boxed_ready(name: &str) -> (Sup, Checks) {
    let (mut sup, _) = boxed(name);
    let checks = sup.check(&[], &[]);
    (sup, checks)
}

#[test]
#[ignore = "needs a real bwrap; run outside any other sandbox"]
fn bwrap_checks() {
    let (mut sup, inside) = boxed("checks");
    let pins = ["/sandbox".to_string(), "/sandbox/missing".to_string()];
    let masks = ["/sandbox/.crcr".to_string()];
    let checks = sup.check(&pins, &masks);
    assert_eq!((checks.pid, checks.no_new_privs, checks.seccomp), (1, 1, 0));
    assert_eq!((checks.cap_eff, checks.cap_prm, checks.cap_bnd), (0, 0, 0));
    assert!(checks.root_read_only && checks.etc_read_only && checks.userns_refused);
    assert_eq!(checks.interfaces, ["lo"]);
    let outside = Identity::read(std::fs::File::open(&inside).unwrap().as_fd()).unwrap();
    let seen: Vec<_> = checks
        .pins
        .iter()
        .map(|p| (p.path.as_str(), p.identity.clone()))
        .collect();
    assert_eq!(
        seen,
        [("/sandbox", Some(outside)), ("/sandbox/missing", None)]
    );
    let mask = &checks.masks[0];
    assert!(mask.path == masks[0] && mask.empty && mask.read_only);
}

#[test]
#[ignore = "needs a real bwrap; run outside any other sandbox"]
fn bwrap_reaps_orphans() {
    let (mut sup, _) = boxed_ready("orphans");
    let script = r#"i=0; while [ $i -lt 50 ]; do sh -c 'sleep 0.2 &'; i=$((i+1)); done; sleep 1
grep -l '^State:.Z' /proc/[0-9]*/status | wc -l"#;
    // `ended` in `output` allows no `exited` for an orphan.
    assert_eq!(sup.output(1, sh(1, script)), b"0\n");
}

#[test]
#[ignore = "needs a real bwrap; run outside any other sandbox"]
fn bwrap_idle_waits_for_orphans() {
    let (mut sup, _) = boxed_ready("launcher");
    let since = Instant::now();
    sup.start(&sh(1, "sleep 2 & exit 0"));
    sup.expect(FromSupervisor::Started { job: 1 });
    let (job, code, signal) = (1, Some(0), None);
    sup.expect(FromSupervisor::Exited { job, code, signal });
    assert!(since.elapsed() < Duration::from_millis(1500));
    sup.expect(FromSupervisor::Idle {});
    assert!(since.elapsed() >= Duration::from_secs(2));
}

#[test]
#[ignore = "needs a real bwrap; run outside any other sandbox"]
fn bwrap_hides_the_descriptors_of_pid_1() {
    let (mut sup, _) = boxed_ready("fds");
    let script = "ls /proc/1/fd >/dev/null 2>&1 && echo open || echo closed";
    assert_eq!(sup.output(1, sh(1, script)), b"closed\n");
}

/// Is any process on the host running with this argument?
fn alive(argument: &str) -> bool {
    std::fs::read_dir("/proc").unwrap().flatten().any(|entry| {
        let line = std::fs::read(entry.path().join("cmdline")).unwrap_or_default();
        line.split(|&byte| byte == 0)
            .any(|part| part == argument.as_bytes())
    })
}

#[test]
#[ignore = "needs a real bwrap; run outside any other sandbox"]
fn bwrap_leaves_nothing_behind() {
    for (job, kill) in [(1, false), (2, true)] {
        let (mut sup, _) = boxed_ready("leftover");
        let mark = format!("30.{}{job}", std::process::id());
        sup.start(&start(1, &["sleep", &mark]));
        sup.expect(FromSupervisor::Started { job: 1 });
        assert!(alive(&mark));
        if kill {
            sup.child.kill().unwrap();
        } else {
            sup.control = None;
        }
        let since = Instant::now();
        while alive(&mark) {
            assert!(
                since.elapsed() < Duration::from_secs(5),
                "left behind, kill: {kill}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
