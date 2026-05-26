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
        line(Err(Error::not_built())),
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
