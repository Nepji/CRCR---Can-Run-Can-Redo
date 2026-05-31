use super::*;
use escape::{Launch, Tried};
use std::cell::RefCell;
use std::io::{self, Write};
use std::rc::Rc;

fn done() -> Launch {
    Launch {
        finished: true,
        ..Launch::default()
    }
}

fn tried(online: Launch, closed: Launch) -> Result<Tried> {
    Ok(Tried {
        online,
        closed,
        ..Tried::default()
    })
}

fn refused(code: &'static str) -> Launch {
    let args = vec![("reason", "r".to_string())];
    Launch {
        refused: Some(Warning { code, args }),
        ..Launch::default()
    }
}

#[derive(Clone, Default)]
struct Kept(Rc<RefCell<Vec<u8>>>);

impl Write for Kept {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn system() -> Warning {
    fixes::system("ID=fedora\nVERSION_ID=44\n")
}

fn printed(check: &Check, json: bool) -> (u8, String) {
    let kept = Kept::default();
    let (out, err) = (Box::new(kept.clone()), Box::new(kept.clone()));
    let exit = report(
        &system(),
        std::slice::from_ref(check),
        true,
        texts::Lang::En,
        &mut Out::new(json, texts::Lang::En, out, err),
    );
    let text = String::from_utf8(kept.0.borrow().clone()).unwrap();
    (exit, text)
}

#[test]
fn a_finished_test_with_nothing_out_is_ok() {
    let check = line(tried(done(), done()));
    assert_eq!(check.state, State::Ok);
    assert_eq!(check.detail.as_deref(), Some(REACH));
    let (exit, text) = printed(&check, false);
    assert_eq!(exit, 0);
    let expected = format!(
        "fedora 44 is supported.\nok  Escape self-test ({REACH})\nLaunches work on this system.\n{}\n",
        texts::text(texts::Lang::En, "honest", &vec![])
    );
    assert_eq!(text, expected);

    let check = line(tried(refused("net_failed"), done()));
    assert_eq!(check.state, State::Ok);
    let detail = check.detail.unwrap();
    assert!(
        detail.contains("only without internet: net_failed r"),
        "{detail}"
    );
}

#[test]
fn what_got_out_blocks() {
    let mut online = done();
    online.escaped = vec!["vsock".into(), "userns".into()];
    let mut closed = done();
    closed.escaped = vec!["vsock".into()];
    let check = line(tried(online, closed));
    assert_eq!(check.state, State::Blocked);
    assert_eq!(check.lost[0].code, "escape_failed");
    assert_eq!(
        check.lost[0].args,
        [("reason", "userns, vsock".to_string())]
    );
    let (exit, text) = printed(&check, false);
    assert_eq!(exit, 4);
    assert!(text.contains("\nblocked  "), "{text}");
    assert!(text.contains("\nLaunches do not work"), "{text}");
    assert!(text.contains("\n    A program could get out"), "{text}");
}

#[test]
fn an_unfinished_test_blocks_without_the_claim() {
    for check in [
        line(tried(Launch::default(), done())),
        line(tried(done(), Launch::default())),
        line(tried(refused("net_failed"), refused("build_failed"))),
        line(tried(refused("build_failed"), done())),
        line(Err(Error::new(Kind::Failed, "not_built", vec![]))),
        line(Ok(Tried {
            online: done(),
            closed: done(),
            left: true,
            ..Tried::default()
        })),
    ] {
        assert_eq!(check.state, State::Blocked, "{check:?}");
        assert!(check.lost.is_empty(), "{check:?}");
        assert_eq!(printed(&check, false).0, 4);
    }
}

#[test]
fn json_agrees_with_the_text() {
    let mut check = line(tried(done(), done()));
    let (exit, text) = printed(&check, true);
    assert_eq!(exit, 0);
    let value: Value = serde_json::from_str(text.strip_suffix('\n').unwrap()).unwrap();
    assert_eq!(
        value,
        json!({"v":1,"type":"result","command":"doctor","data":{
            "system":{"code":"system_supported","text":"fedora 44 is supported."},"checks":[
            {"name":"escape","state":"ok","text":"Escape self-test","fix":null,"cause":REACH}]}})
    );

    check.detail = Some("a\x1b".into());
    let text = printed(&check, false).1;
    assert!(text.contains("\nok  Escape self-test (a\\x1b)\n"), "{text}");
}

#[test]
fn after_a_signal_the_line_is_still_said() {
    let mut online = done();
    online.escaped = vec!["vsock".into()];
    let check = line(tried(online, Launch::default()));
    let kept = Kept::default();
    let (out, err) = (Box::new(kept.clone()), Box::new(kept.clone()));
    let mut out = Out::new(false, texts::Lang::En, out, err);
    let exit = finish(&system(), &[check], Some(SIGINT), texts::Lang::En, &mut out);
    assert_eq!(exit, 130);
    let text = String::from_utf8(kept.0.borrow().clone()).unwrap();
    assert!(text.contains("vsock"), "{text}");
    assert!(!text.contains("Launches "), "{text}");
}

fn refusal(code: &'static str, cause: &str) -> Error {
    let args = vec![("file", "f".to_string())];
    Error::new(Kind::Refused, code, args).because(cause)
}

#[test]
fn a_newer_settings_file_is_no_reason_to_stop() {
    let old = || {
        refusal(
            "access_invalid",
            "schema 2 is not supported: written by a newer crcr",
        )
    };
    let damaged = || refusal("access_invalid", "schema is missing");
    let known = || Ok(vec!["/r".into()]);
    let kept = |access, known| copy::settings(access, known).map(|(roots, old)| (roots.len(), old));
    assert_eq!(kept(Ok(()), known()), Ok((1, false)));
    assert_eq!(kept(Err(old()), known()), Ok((0, true)));
    assert_eq!(kept(Ok(()), Err(old())), Ok((0, true)));
    assert_eq!(kept(Err(damaged()), known()), Err(damaged()));
    assert_eq!(kept(Err(old()), Err(damaged())), Err(damaged()));
}

#[test]
fn the_line_of_this_copy() {
    let said = |exe: &str, old, refused| {
        let check = copy::line(Path::new(exe), Path::new("/c/crcr"), old, refused);
        let (exit, text) = printed(&check, false);
        assert_eq!(check.name, "copy");
        assert_eq!(exit == 4, check.state == State::Blocked, "{text}");
        (check.state, text)
    };
    let (state, text) = said("/usr/bin/crcr", false, None);
    assert_eq!(state, State::Ok);
    let version = include_str!("../../VERSION").trim();
    let line = format!("\n    installed, version {version}, /usr/bin/crcr.\n");
    assert!(text.contains(&line), "{text}");

    let (state, text) = said("/d/a%b/crcr", false, None);
    assert_eq!(state, State::Ok);
    assert!(text.contains(", /d/a%b/crcr. All copies"), "{text}");
    assert!(text.contains(" in /c/crcr; "), "{text}");

    let (state, text) = said("/d/crcr", true, None);
    assert_eq!(state, State::Blocked);
    assert!(
        text.contains("\n    portable, ") && text.contains("by a newer crcr"),
        "{text}"
    );

    let args = vec![("path", "/d/crcr".into()), ("folder", "/d".into())];
    let refused = Error::new(Kind::Refused, "own_place", args);
    let (state, text) = said("/d/crcr", false, Some(refused));
    assert_eq!(state, State::Blocked);
    assert!(text.contains("\n    crcr lies in '/d/crcr'"), "{text}");
}
