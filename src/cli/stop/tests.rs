use super::*;
use crate::launch::protocol::Note;
use rustix::net::{AddressFamily, SocketFlags, SocketType, socketpair};

#[test]
fn only_stopped_counts_as_stopped() {
    let ask = |answers: &[FromKeeper], open: bool| {
        let (kind, flags) = (SocketType::SEQPACKET, SocketFlags::CLOEXEC);
        let (ours, theirs) = socketpair(AddressFamily::UNIX, kind, flags, None).unwrap();
        for answer in answers {
            send(theirs.as_fd(), answer, &[]).unwrap();
        }
        let theirs = open.then_some(theirs);
        let answer = stopped(&ours, Instant::now() + Duration::from_millis(50));
        drop(theirs);
        answer.map_err(|error| error.map(|error| (error.code, error.exit(false))))
    };
    let refused = FromKeeper::Refused {
        note: Note {
            code: "stop_failed".into(),
            args: Default::default(),
        },
        exit: 125,
    };
    let started = FromKeeper::Started { joined: true };
    assert_eq!(ask(&[started, FromKeeper::Stopped {}], false), Ok(()));
    assert_eq!(ask(&[refused], true), Err(Some(("stop_failed", 5))));
    assert_eq!(ask(&[], false), Err(None));
    assert_eq!(ask(&[], true), Err(None));
}

#[test]
fn without_a_keeper_process_1_must_be_gone() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/tmp");
    let base = base.join(format!("stop-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("u")).unwrap();
    let runtime = File::open(&base).unwrap();
    let check = |unit| or_gone(None, runtime.as_fd(), unit).map(|it| it.is_none());
    assert_eq!(check("nowhere"), Ok(true));
    assert_eq!(check("u"), Ok(true), "no record");
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap();
    let (_, rest) = stat.rsplit_once(") ").unwrap();
    let start: u64 = rest.split(' ').nth(19).unwrap().parse().unwrap();
    let record = |start: u64| {
        let text = format!("{} {start}\n", std::process::id());
        std::fs::write(base.join("u/pid1"), text).unwrap();
    };
    record(start);
    let error = check("u").unwrap_err();
    assert_eq!((error.code, error.kind), ("busy", Kind::Refused));
    record(start + 1);
    assert_eq!(check("u"), Ok(true), "the number was used again");
    std::fs::remove_dir_all(&base).unwrap();
}
