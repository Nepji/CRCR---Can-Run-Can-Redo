//! A started command and what it said.
use super::{LONGEST, until};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, ExitStatus};

/// A started command. It is killed if the test ends before it.
pub struct Launch {
    pub child: Child,
    pub(super) out: PathBuf,
    pub(super) err: PathBuf,
}

pub struct Run {
    pub status: ExitStatus,
    pub out: String,
    pub err: String,
}

impl Launch {
    pub fn pid(&self) -> i32 {
        self.child.id() as i32
    }

    pub fn out(&self) -> String {
        text(&self.out)
    }

    pub fn ended(&mut self) -> bool {
        self.child.try_wait().unwrap().is_some()
    }

    /// Fails with what the command said if it ends before it is `there`.
    #[track_caller]
    pub fn until(&mut self, what: &str, mut there: impl FnMut() -> bool) {
        until(LONGEST, what, || {
            // First the end: what was there before it is seen below.
            let ended = self.ended();
            let there = there();
            assert!(there || !ended, "ended before {what}: {}", text(&self.err));
            there
        });
    }

    #[track_caller]
    pub fn finish(self) -> Run {
        self.finish_while(|| ())
    }

    #[track_caller]
    pub fn finish_while(mut self, mut check: impl FnMut()) -> Run {
        until(LONGEST, "the end of a command", || {
            check();
            self.ended()
        });
        Run {
            status: self.child.wait().unwrap(),
            out: self.out(),
            err: text(&self.err),
        }
    }
}

impl Drop for Launch {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Run {
    /// The exit code; a command killed by a signal fails the test.
    #[track_caller]
    pub fn code(&self) -> i32 {
        let code = self.status.code();
        code.unwrap_or_else(|| panic!("{}: {}{}", self.status, self.out, self.err))
    }

    /// The object of this type, with `--json`.
    pub fn json(&self, kind: &str) -> Option<Value> {
        let lines = self.out.lines();
        let mut all = lines.map(|line| serde_json::from_str::<Value>(line).unwrap());
        all.find(|value| value["type"] == kind)
    }

    #[track_caller]
    pub fn joined(&self) -> bool {
        let started = self.json("started").expect(&self.out);
        started["joined"].as_bool().unwrap()
    }

    #[track_caller]
    pub fn refused(&self, exit: i32, code: &str) -> Value {
        assert_eq!(self.code(), exit, "{}{}", self.out, self.err);
        let refused = self.json("refused").expect(&self.out);
        assert_eq!(refused["code"], code, "{refused}");
        assert_eq!(refused["exit"], exit, "{refused}");
        refused
    }
}

/// Windows programs may print in the code page of their console.
fn text(path: &Path) -> String {
    String::from_utf8_lossy(&fs::read(path).unwrap()).into_owned()
}
