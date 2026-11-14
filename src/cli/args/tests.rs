use super::*;
use crate::error::Kind;
use std::os::unix::ffi::OsStringExt;

/// A command line, split at each space.
fn os(line: &str) -> Vec<OsString> {
    let words = line.split(' ').filter(|_| !line.is_empty());
    words.map(OsString::from).collect()
}

#[test]
fn every_command() {
    // The expected command in its `Debug` form.
    let table = [
        ("init F", r#"Init { folder: "F" }"#),
        ("tag F a b", r#"Tag { folder: "F", names: ["a", "b"] }"#),
        (
            "tag --define n no-net --in F",
            r#"Define { name: "n", limits: ["no-net"], sandbox: Some("F") }"#,
        ),
        (
            "tag --define n",
            r#"Define { name: "n", limits: [], sandbox: None }"#,
        ),
        (
            "tag --undefine n --in F",
            r#"Undefine { name: "n", sandbox: Some("F") }"#,
        ),
        ("untag F", r#"Untag { folder: "F", names: [] }"#),
        ("untag F a", r#"Untag { folder: "F", names: ["a"] }"#),
        (
            "allow F P --rw",
            r#"Allow { folder: "F", path: "P", rw: true }"#,
        ),
        (
            "engine F proton:GE9",
            r#"Engine { folder: "F", engine: "proton:GE9" }"#,
        ),
        ("engine --list", "EngineList"),
        (
            "run a",
            r#"Run { file: "a", args: [], engine: None, once: false, plan: false, expect: None }"#,
        ),
        (
            "run --engine wine --once --plan a",
            r#"Run { file: "a", args: [], engine: Some("wine"), once: true, plan: true, expect: None }"#,
        ),
        (
            "run --engine=proton a --engine wine",
            r#"Run { file: "a", args: [], engine: Some("wine"), once: false, plan: false, expect: None }"#,
        ),
        (
            "run a.exe --once -- --json -x",
            r#"Run { file: "a.exe", args: ["--json", "-x"], engine: None, once: true, plan: false, expect: None }"#,
        ),
        (
            "run -- -x.exe -- -a",
            r#"Run { file: "-x.exe", args: ["-a"], engine: None, once: false, plan: false, expect: None }"#,
        ),
        (
            "run a -- -- ",
            r#"Run { file: "a", args: ["--", ""], engine: None, once: false, plan: false, expect: None }"#,
        ),
        (
            "run --expect X a",
            r#"Run { file: "a", args: [], engine: None, once: false, plan: false, expect: Some("X") }"#,
        ),
        ("run --from-handler a", r#"FromHandler { file: "a" }"#),
        ("open a --plan", r#"Open { file: "a", plan: true }"#),
        (
            "take-out a b --to d",
            r#"TakeOut { files: ["a", "b"], to: "d", from: Sandbox }"#,
        ),
        (
            "take-out --home H a --to d",
            r#"TakeOut { files: ["a"], to: "d", from: Home("H") }"#,
        ),
        (
            "--to d take-out --proton-home H a",
            r#"TakeOut { files: ["a"], to: "d", from: ProtonHome("H") }"#,
        ),
        ("status", "Status { folder: None }"),
        ("status F", r#"Status { folder: Some("F") }"#),
        ("doctor", "Doctor { folder: None }"),
        ("doctor F", r#"Doctor { folder: Some("F") }"#),
        (
            "stop F --all --now",
            r#"Stop { folder: "F", all: true, now: true }"#,
        ),
        ("move-tags O N", r#"MoveTags { old: "O", new: "N" }"#),
        (
            "move-tags --copied R --yes",
            r#"MoveCopied { root: "R", yes: true }"#,
        ),
        ("doctor --exe-handler on", "ExeHandler { on: true }"),
        ("doctor --exe-handler off", "ExeHandler { on: false }"),
        ("__keeper", "Keeper"),
        ("__stage D", r#"Stage { dir: "D" }"#),
        ("__inside 3", "Inside { control: 3 }"),
        ("__inside --probe", "Probe"),
        ("init -- --help", r#"Init { folder: "--help" }"#),
        ("--version", "Version"),
        ("run a --version", "Version"),
        ("--help", r#"Help("help")"#),
        ("tag --help", r#"Help("help_tag")"#),
        ("move-tags --help", r#"Help("help_move_tags")"#),
        ("take-out --help --bogus", r#"Help("help_take_out")"#),
    ];
    for (line, expected) in table {
        let cli = parse(os(line)).unwrap_or_else(|e| panic!("{line}: {e:?}"));
        let expected = format!("Cli {{ json: false, command: {expected} }}");
        assert_eq!(format!("{cli:?}"), expected, "{line}");
    }
}

#[test]
fn json_before_and_after() {
    for line in ["--json status", "status --json"] {
        assert!(parse(os(line)).unwrap().json);
    }
}

#[test]
fn paths_keep_bytes() {
    let file = OsString::from_vec(vec![b'a', 0xFF]);
    let cli = parse(vec!["open".into(), file.clone()]).unwrap();
    let expected = Command::Open {
        file: file.into(),
        plan: false,
    };
    assert_eq!(cli.command, expected);
}

/// `values` are those of the places of `usage_<code>`, joined with `|`.
fn refused(line: Vec<OsString>, code: &str, values: &str) {
    let places: &[&str] = match code {
        "command" => &["name"],
        "option" | "extra" => &["name", "command"],
        "missing" => &["what", "command"],
        "value" => &["value", "name", "command"],
        "conflict" => &["name", "other", "command"],
        _ => &[],
    };
    let error = parse(line.clone()).expect_err(&format!("{line:?}"));
    let got: Vec<(&str, &str)> = error.args.iter().map(|(n, v)| (*n, v.as_str())).collect();
    let expected: Vec<(&str, &str)> = places.iter().copied().zip(values.split('|')).collect();
    assert_eq!(
        (error.code, got, error.kind),
        (&*format!("usage_{code}"), expected, Kind::Usage),
        "{line:?}"
    );
}

#[test]
fn errors() {
    let table = [
        ("", "no_command", ""),
        ("--json", "no_command", ""),
        ("bogus --help", "command", "bogus"),
        ("--bogus init", "command", "--bogus"),
        ("-- run f", "command", "--"),
        ("--json -- status", "command", "--"),
        ("init -x F", "option", "-x|init"),
        ("--rw init F", "option", "--rw|init"),
        ("status --in x", "option", "--in|status"),
        ("tag F a --in x", "option", "--in|tag"),
        ("move-tags A B --yes", "option", "--yes|move-tags"),
        ("init", "missing", "FOLDER|init"),
        ("init ", "missing", "FOLDER|init"),
        ("tag F", "missing", "NAME|tag"),
        ("take-out a", "missing", "--to FOLDER|take-out"),
        ("take-out --to d", "missing", "FILE|take-out"),
        ("run a --engine", "missing", "ENGINE|run"),
        ("run a --engine=", "missing", "ENGINE|run"),
        ("run a --expect", "missing", "PLAN|run"),
        ("run a --expect=", "missing", "PLAN|run"),
        ("open --expect X a", "option", "--expect|open"),
        (
            "run --from-handler a --expect X",
            "conflict",
            "--from-handler|--expect|run",
        ),
        ("run a b", "extra", "b|run"),
        ("run --from-handler a -- b", "extra", "b|run"),
        ("engine --list F", "extra", "F|engine"),
        (
            "doctor --exe-handler maybe",
            "value",
            "maybe|--exe-handler|doctor",
        ),
        ("engine F native", "value", "native|ENGINE|engine"),
        ("engine F proton:", "value", "proton:|ENGINE|engine"),
        (
            "run --engine proton:a/b f",
            "value",
            "proton:a/b|--engine|run",
        ),
        ("run a --once=1", "value", "1|--once|run"),
        ("--json=1 status", "value", "1|--json|status"),
        ("status --help=1", "value", "1|--help|status"),
        (
            "tag --define a --undefine b",
            "conflict",
            "--define|--undefine|tag",
        ),
        (
            "take-out a --home h --proton-home p --to d",
            "conflict",
            "--home|--proton-home|take-out",
        ),
        (
            "run --from-handler a --once",
            "conflict",
            "--from-handler|--once|run",
        ),
        ("__inside x", "internal", ""),
        ("__inside", "internal", ""),
        ("__keeper x", "internal", ""),
        ("__stage d --rw", "internal", ""),
        ("__keeper --help", "internal", ""),
    ];
    for (line, code, values) in table {
        refused(os(line), code, values);
    }
    let name = OsString::from_vec(vec![b'a', 0xFF]);
    let line = vec!["tag".into(), "F".into(), name];
    refused(line, "value", r"a\xff|NAME|tag");
    let text = OsString::from_vec(vec![b'a', 0xFF]);
    let line = vec!["run".into(), "--expect".into(), text, "f".into()];
    refused(line, "value", r"a\xff|--expect|run");
}

#[test]
fn non_utf8_option_names() {
    let option = |bytes: &[u8]| OsString::from_vec(bytes.to_vec());
    let line = vec!["init".into(), option(b"--\xff")];
    refused(line, "option", r"--\xff|init");
    let line = vec!["init".into(), option(b"-\xff")];
    refused(line, "option", r"-\xff|init");
    refused(vec![option(b"--a\xff=1")], "command", r"--a\xff");
}

#[test]
fn modes() {
    for (line, expected) in [
        ("run a --json", (true, true)),
        ("run a -- --json", (false, true)),
        ("--json status", (true, false)),
        ("-- run", (false, false)),
        ("--json open a", (true, true)),
        ("--engine wine run f --bad", (false, true)),
        ("--engine=wine run f", (false, true)),
        ("--engine run status", (false, false)),
        ("--to --json take-out", (false, false)),
    ] {
        assert_eq!(mode(&os(line)), expected, "{line}");
    }
    assert_eq!(parse(os("-- run f")).unwrap_err().exit(false), 2);
    // The line of the first such case: `run` wrong use exits 125.
    let error = parse(os("--engine wine run f --bad")).unwrap_err();
    assert_eq!(error.exit(mode(&os("--engine wine run f --bad")).1), 125);
}
