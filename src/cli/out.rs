use crate::error::{Args, Error, Warning};
use crate::names::{is_unsafe, show};
use crate::texts::{self, Lang};
use serde::Serialize;
use serde_json::ser::{CharEscape, Formatter, Serializer};
use serde_json::{Value, json};
use std::io::{self, Write};
/// The only place that prints. Text: results to `out`, the rest to `err`. JSON: one object per line to `out`.
pub struct Out {
    json: bool,
    lang: Lang,
    out: Box<dyn Write>,
    err: Box<dyn Write>,
}
impl Out {
    pub fn new(json: bool, lang: Lang, out: Box<dyn Write>, err: Box<dyn Write>) -> Self {
        Out {
            json,
            lang,
            out,
            err,
        }
    }
    pub fn json(&self) -> bool {
        self.json
    }
    /// A line of the answer; nothing in JSON mode.
    pub fn line(&mut self, code: &str, args: &Args) {
        debug_assert!(texts::known(code).is_some(), "{code}");
        let text = texts::text(self.lang, code, args);
        self.plain(&text);
    }
    /// Fixed text without a key, such as the version; nothing in JSON mode.
    pub fn plain(&mut self, text: &str) {
        // A closed pipe must neither panic nor change the exit code, here and below.
        if !self.json {
            let _ = writeln!(self.out, "{text}");
        }
    }
    pub fn warning(&mut self, warning: &Warning) {
        debug_assert!(texts::known(warning.code).is_some(), "{}", warning.code);
        let text = texts::text(self.lang, warning.code, &warning.args);
        if self.json {
            let fields =
                json!({ "code": warning.code, "args": object(&warning.args), "text": text });
            self.event("warning", fields);
        } else {
            let _ = writeln!(self.err, "crcr: {text}");
        }
    }
    /// `type` is `plan`, `started` or `exited`; `fields` is an object. Nothing in text mode.
    pub fn event(&mut self, kind: &str, mut fields: Value) {
        if self.json {
            fields["v"] = 1.into();
            fields["type"] = kind.into();
            let mut line = Vec::new();
            let mut json = Serializer::with_formatter(&mut line, Escaped);
            if fields.serialize(&mut json).is_ok() {
                line.push(b'\n');
                let _ = self.out.write_all(&line);
            }
        }
    }
    /// The `result` object; nothing in text mode.
    pub fn result(&mut self, command: &str, data: Value) {
        self.event("result", json!({ "command": command, "data": data }));
    }
    pub fn refused(&mut self, error: &Error, exit: u8) {
        debug_assert!(texts::known(error.code).is_some(), "{}", error.code);
        let text = texts::text(self.lang, error.code, &error.args);
        if self.json {
            let args = object(&error.args);
            let mut fields =
                json!({ "code": error.code, "args": args, "text": text, "exit": exit });
            if let Some(detail) = &error.detail {
                fields["cause"] = detail.clone().into();
            }
            self.event("refused", fields);
        } else {
            let detail = error.detail.as_ref();
            let detail = detail.map_or_else(String::new, |d| format!(" ({})", show(d.as_bytes())));
            let _ = writeln!(self.err, "crcr: {text}{detail}");
        }
    }
}

/// JSON in which no control or direction character reaches a terminal: each is `\uXXXX`.
struct Escaped;

impl Formatter for Escaped {
    fn write_string_fragment<W: ?Sized + Write>(
        &mut self,
        w: &mut W,
        text: &str,
    ) -> io::Result<()> {
        for c in text.chars() {
            if is_unsafe(c) {
                write!(w, "\\u{:04x}", u32::from(c))?;
            } else {
                write!(w, "{c}")?;
            }
        }
        Ok(())
    }

    fn write_char_escape<W: ?Sized + Write>(
        &mut self,
        w: &mut W,
        escape: CharEscape,
    ) -> io::Result<()> {
        let byte = match escape {
            CharEscape::Quote => return w.write_all(b"\\\""),
            CharEscape::ReverseSolidus => return w.write_all(b"\\\\"),
            CharEscape::Solidus => return w.write_all(b"\\/"),
            CharEscape::Backspace => 0x08,
            CharEscape::Tab => 0x09,
            CharEscape::LineFeed => 0x0a,
            CharEscape::FormFeed => 0x0c,
            CharEscape::CarriageReturn => 0x0d,
            CharEscape::AsciiControl(byte) => byte,
        };
        write!(w, "\\u{byte:04x}")
    }
}

fn object(args: &Args) -> Value {
    let pairs = args.iter().map(|(n, v)| (n.to_string(), v.clone().into()));
    Value::Object(pairs.collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::Kind;
    use std::cell::RefCell;
    use std::rc::Rc;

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

    impl Kept {
        fn take(&self) -> String {
            String::from_utf8(std::mem::take(&mut *self.0.borrow_mut())).unwrap()
        }
    }

    fn kept(json: bool) -> (Out, Kept, Kept) {
        let (out, err) = (Kept::default(), Kept::default());
        let new = Out::new(json, Lang::En, Box::new(out.clone()), Box::new(err.clone()));
        (new, out, err)
    }

    fn every_call(out: &mut Out) {
        let args = vec![("reason", "r".to_string())];
        out.line("not_built", &vec![]);
        out.plain("plain");
        out.warning(&Warning {
            code: "silent",
            args: args.clone(),
        });
        out.event("started", json!({ "unit": "u" }));
        out.result("status", json!({ "roots": [] }));
        out.refused(&Error::new(Kind::Failed, "not_built", vec![]), 5);
    }

    #[test]
    fn text_mode() {
        let (mut new, out, err) = kept(false);
        every_call(&mut new);
        let not_built = texts::text(Lang::En, "not_built", &vec![]);
        let silent = texts::text(Lang::En, "silent", &vec![("reason", "r".into())]);
        assert_eq!(out.take(), format!("{not_built}\nplain\n"));
        assert_eq!(err.take(), format!("crcr: {silent}\ncrcr: {not_built}\n"));
    }

    #[test]
    fn json_mode() {
        let (mut new, out, err) = kept(true);
        every_call(&mut new);
        let lines: Vec<Value> = out
            .take()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let not_built = texts::text(Lang::En, "not_built", &vec![]);
        let silent = texts::text(Lang::En, "silent", &vec![("reason", "r".into())]);
        assert_eq!(
            lines,
            [
                json!({"v":1,"type":"warning","code":"silent","args":{"reason":"r"},"text":silent}),
                json!({"v":1,"type":"started","unit":"u"}),
                json!({"v":1,"type":"result","command":"status","data":{"roots":[]}}),
                json!({"v":1,"type":"refused","code":"not_built","args":{},"text":not_built,"exit":5}),
            ]
        );
        assert_eq!(err.take(), "");
    }

    #[test]
    fn json_hides_no_character() {
        let hostile: String = ('\0'..='\u{9f}')
            .chain(
                "\u{61c}\u{200e}\u{200f}\u{2028}\u{2029}\u{202a}\u{202e}\u{2066}\u{2069}".chars(),
            )
            .collect();
        let (mut new, out, _) = kept(true);
        let args = vec![("name", hostile.clone()), ("path", hostile.clone())];
        new.refused(&Error::new(Kind::Usage, "usage_extra", args), 2);
        new.result("status", json!({ &hostile: [&hostile, "\"\\/ Ігри"] }));
        let raw = out.take();
        for line in raw.strip_suffix('\n').unwrap().split('\n') {
            assert!(!line.chars().any(crate::names::is_unsafe), "{line:?}");
            for short in ["\\b", "\\t", "\\f", "\\r"] {
                assert!(!line.contains(short), "{short}");
            }
        }
        assert!(raw.contains("\\u000a") && raw.contains("\\u007f") && raw.contains("\\u202e"));
        let lines: Vec<Value> = raw
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines[0]["args"]["name"], hostile.as_str());
        assert_eq!(lines[0]["args"]["path"], hostile.as_str());
        assert_eq!(lines[1]["data"][&hostile], json!([hostile, "\"\\/ Ігри"]));
    }

    #[test]
    fn detail_is_escaped() {
        let (mut new, _, err) = kept(false);
        new.refused(
            &Error::new(Kind::Failed, "not_built", vec![]).because("a\x1b"),
            5,
        );
        assert!(err.take().ends_with(" (a\\x1b)\n"));
    }

    #[test]
    fn failed_writes_are_ignored() {
        struct Broken;
        impl Write for Broken {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> io::Result<()> {
                Err(io::ErrorKind::BrokenPipe.into())
            }
        }
        for json in [false, true] {
            every_call(&mut Out::new(
                json,
                Lang::En,
                Box::new(Broken),
                Box::new(Broken),
            ));
        }
    }
}
