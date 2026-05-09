use super::*;
use crate::error::{Error, Kind};
use crate::texts::{self, Lang};

#[test]
fn a_name_is_the_file_and_stays_harmless() {
    assert_eq!(name("/home/ann/Box/sub/a.exe"), "a.exe");
    for program in [r"C:\Program Files/App/app.exe", r"C:\x%0A/a.exe"] {
        assert_eq!(name(program), program);
    }
    let hostile = name("/b/x%0A%1B[2J\u{202e}%FF%25");
    assert_eq!(hostile, "x%0A%1B[2J\u{202e}%FF%25");
    let programs = list(vec![("u".into(), Ok(vec![hostile]))]).unwrap();
    let text = texts::text(Lang::En, "running", &vec![("programs", programs)]);
    assert!(text.contains(r"x\x0a\x1b[2J\u{202e}\xff%"), "{text}");
}

#[test]
fn every_program_once_or_why_not() {
    let names = |all: &[&str]| Ok(all.iter().map(|name| name.to_string()).collect());
    let silent = || Err(Error::new(Kind::Refused, "busy", vec![]));
    let answers = vec![
        ("a".into(), names(&["b", "a"])),
        ("b".into(), silent()),
        ("c".into(), names(&["a"])),
    ];
    assert_eq!(list(answers).unwrap(), "a, b");
    let none = vec![("a".into(), names(&[])), ("b".into(), silent())];
    assert_eq!(list(none).unwrap_err().code, "busy");
    let ending = vec![("a".into(), names(&[]))];
    assert_eq!(list(ending).unwrap_err().code, "busy");
    assert_eq!(list(vec![]).unwrap(), "crcr");
}
