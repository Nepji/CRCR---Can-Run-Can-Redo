use super::*;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::symlink;

#[test]
fn lists_a_folder_and_can_be_repeated() {
    let cli = Cli::new("tag");
    let root = cli.sandbox("Games", &["a/b"]);
    let ran = cli.ok(&[&"tag", &root.join("a/b"), &"no-share", &"no-net", &"no-net"]);
    assert_eq!(ran.out.lines().count(), 1);
    assert!(ran.out.contains("no-share, no-net"), "{}", ran.out);
    assert_eq!(names(&root, "a/b"), ["no-share", "no-net"]);
    cli.idle(&[&"tag", &root.join("a/b"), &"no-net"]);

    let (code, lines) = cli.json(&[&"tag", &root.join("a"), &"no-net"]);
    assert_eq!(code, 0);
    assert_eq!(
        warned(&lines),
        ["new_unit", "replace_risk", "no_net_readable"]
    );
    let args = &lines[0]["args"];
    assert_eq!(args["parent"], root.to_str().unwrap());
    assert_eq!(args["folder"], root.join("a").to_str().unwrap());
    let last = lines.last().unwrap();
    assert_eq!(
        (&last["type"], &last["command"]),
        (&"result".into(), &"tag".into())
    );
    assert_eq!(last["data"], serde_json::json!({}));

    // From inside the folder, and the parent is the nearest listed one.
    fs::create_dir(root.join("a/b/c")).unwrap();
    let mut command = cli.command(&[&"tag", &"c", &"no-net", &"--json"]);
    command.current_dir(root.join("a/b"));
    let ran = finish(command);
    let first: Value = serde_json::from_str(ran.out.lines().next().unwrap()).unwrap();
    assert_eq!(first["args"]["parent"], root.join("a/b").to_str().unwrap());
}

#[test]
fn refuses_bad_names_and_places() {
    let cli = Cli::new("tag-bad");
    let root = cli.sandbox("Games", &["a"]);
    let a = root.join("a");
    let long = "a".repeat(33);
    for name in ["allow-path", "no-foo", "NO-NET", "-x", &long] {
        let args = cli.refused(&[&"tag", &"--", &a, &"no-net", &name], "bad_name");
        assert_eq!(args["tag"], name);
    }
    cli.refused(&[&"tag", &a, &"no-net", &"quiet"], "tag_undefined");
    cli.refused(&[&"tag", &root.join("gone"), &"no-net"], "not_found");
    cli.refused(&[&"tag", &cli.tmp.at("home"), &"no-net"], "not_in_sandbox");
    cli.refused(&[&"tag", &root.join(".crcr"), &"no-net"], "not_in_sandbox");
    fs::write(root.join("file"), "").unwrap();
    cli.refused(&[&"tag", &root.join("file"), &"no-net"], "not_a_folder");
}

#[test]
fn a_blocked_sandbox_refuses() {
    let cli = Cli::new("tag-blocked");
    let root = cli.sandbox("Games", &["a", "b", "c"]);
    cli.ok(&[&"tag", &root.join("a"), &"no-net"]);
    let c = root.join("c");
    let all = |code: &str| {
        cli.refused(&[&"tag", &c, &"no-net"], code);
        cli.refused(&[&"allow", &c, &cli.tmp.at("home/Music")], code);
        cli.refused(&[&"engine", &c, &"wine"], code);
        cli.ok(&[&"status"]);
    };
    fs::rename(root.join("a"), root.join("old")).unwrap();
    all("tags_lost");
    symlink("b", root.join("a")).unwrap();
    all("tags_lost");
    fs::remove_file(root.join("a")).unwrap();
    fs::write(root.join("a"), "").unwrap();
    all("tags_lost");
    fs::remove_file(root.join("a")).unwrap();
    fs::create_dir(root.join("a")).unwrap();
    all("tags_lost");
    fs::remove_dir(root.join("a")).unwrap();
    fs::rename(root.join("old"), root.join("a")).unwrap();
    plant(&root, |tags| tags.entries[1].tags = vec!["odd".into()]);
    all("unknown_tag");
    plant(&root, |tags| tags.entries[1].tags = vec![]);
    cli.ok(&[&"allow", &root.join("a"), &cli.tmp.at("home/Music")]);
    plant(&root, |tags| drop(tags.entries.pop()));
    all("access_unlisted");
    fs::write(cli.tmp.at("config/crcr/access.toml"), "broken").unwrap();
    all("access_invalid");
}

#[test]
fn programs_that_run() {
    let cli = Cli::new("tag-running");
    let root = cli.sandbox("Games", &["a", "b"]);
    let a = root.join("a");
    cli.ok(&[&"tag", &a, &"no-share"]);
    let _held = cli.play(&root);
    let args = cli.refused(&[&"tag", &root.join("b"), &"no-net"], "list_running");
    assert_eq!(args["programs"], "crcr");
    // Hides nothing new.
    let (code, lines) = cli.json(&[&"tag", &a, &"no-net"]);
    assert_eq!((code, warned(&lines)), (0, vec!["applies_next"]));
    cli.refused(&[&"tag", &root, &"no-share"], "running");
    cli.refused(&[&"untag", &a, &"no-share"], "running");
    // A repeat changes nothing, so nobody has to close anything.
    cli.idle(&[&"tag", &a, &"no-share"]);
}

#[test]
fn hostile_names_stay_one_argument() {
    let cli = Cli::new("tag-hostile");
    let root = cli.sandbox("Games", &[]);
    let all: [&[u8]; 9] = [
        b"a\nb",
        b"\x1b[2J",
        b"t\tb",
        b"it's",
        b"\"q\"",
        b"100%25",
        b"$(id)",
        "x\u{202e}y".as_bytes(),
        b"\xff\xfe",
    ];
    for name in all {
        let folder = root.join(OsStr::from_bytes(name));
        fs::create_dir(&folder).unwrap();
        let (code, lines) = cli.json(&[&"tag", &folder, &"no-net"]);
        assert_eq!(code, 0);
        let shown = crate::names::encode_path(&folder);
        assert_eq!(lines[0]["args"]["folder"], shown.as_str());
        cli.ok(&[&"status", &folder]);
        cli.ok(&[&"untag", &folder]);
        cli.ok(&[&"tag", &folder, &"no-net"]);
    }
    let dash = root.join("-d");
    fs::create_dir(&dash).unwrap();
    let mut command = cli.command(&[&"tag", &"--", &"-d", &"no-net"]);
    command.current_dir(&root);
    assert_eq!(finish(command).code, 0);

    // The command of a text, pasted into a shell with a `crcr` that prints its arguments.
    for name in ["it's", "\"q\"", "100%25", "$(id)"] {
        cli.ok(&[&"tag", &root.join(name), &"no-share"]);
        cli.ok(&[&"untag", &root.join(name), &"no-share", &"no-net"]);
        let ran = cli.ok(&[&"tag", &root.join(name), &"no-net"]);
        let line = ran.err.split("prevent that: ").nth(1).unwrap();
        let script = format!("crcr() {{ printf '%s\\n' \"$@\"; }}; {line}");
        let shell = Command::new("/bin/sh").arg("-c").arg(script).output();
        let want = format!("tag\n{}\nno-share\n", root.join(name).to_str().unwrap());
        assert_eq!(String::from_utf8(shell.unwrap().stdout).unwrap(), want);
    }
}

#[test]
fn at_most_500_folders() {
    let cli = Cli::new("tag-many");
    let root = cli.sandbox("Games", &["a", "b"]);
    let own = entry(&root, ".").unwrap();
    let many = |count: usize| {
        let entry = |n: usize| Entry {
            id: format!("{n:032x}"),
            path: format!("way/{n}"),
            ..own.clone()
        };
        let mut tags = tags(&root);
        tags.entries.extend((1..count).map(entry));
        tags
    };
    use crate::cli::tag::edit::fits;
    assert!(fits(&root, &many(500)).is_ok());
    let error = fits(&root, &many(501)).unwrap_err();
    assert_eq!(error.code, "too_many_folders");
    assert_eq!(
        error.args[1..],
        [("n", "501".into()), ("max", "500".into())]
    );

    // The command itself: move-tags is the one that works beside lost entries.
    cli.ok(&[&"tag", &root.join("a"), &"no-net"]);
    let full = many(499);
    plant(&root, |tags| {
        tags.entries.extend(full.entries[2..].to_vec())
    });
    fs::rename(root.join("a"), root.join("c")).unwrap();
    fs::create_dir_all(root.join("x/y/z")).unwrap();
    let args = cli.refused(
        &[&"move-tags", &root.join("a"), &root.join("x/y/z")],
        "too_many_folders",
    );
    assert_eq!(args["max"], "500");
    cli.ok(&[&"move-tags", &root.join("a"), &root.join("c")]);
}

#[test]
fn two_at_once_lose_nothing() {
    let cli = Cli::new("tag-two");
    let folders: Vec<String> = (0..10).map(|n| format!("f{n}")).collect();
    let folders: Vec<&str> = folders.iter().map(String::as_str).collect();
    let one = cli.sandbox("One", &folders);
    let two = cli.sandbox("Two", &folders);
    let music = cli.tmp.at("home/Music");
    for pair in folders.chunks(2) {
        let (a, b) = (one.join(pair[0]), one.join(pair[1]));
        let commands = [
            cli.command(&[&"tag", &a, &"no-net"]),
            cli.command(&[&"allow", &b, &music]),
            cli.command(&[&"allow", &two.join(pair[0]), &music]),
        ];
        let children: Vec<_> = commands
            .into_iter()
            .map(|mut command| command.stdout(Stdio::null()).stderr(Stdio::null()).spawn())
            .collect();
        for child in children {
            assert!(child.unwrap().wait().unwrap().success());
        }
    }
    assert_eq!(tags(&one).entries.len(), 11);
    assert_eq!(tags(&two).entries.len(), 6);
    assert_eq!(cli.access().len(), 10);
}

#[test]
fn an_unknown_root_is_only_a_warning() {
    let cli = Cli::new("tag-known");
    let root = cli.sandbox("Games", &["a"]);
    fs::write(cli.tmp.at("config/crcr/sandboxes.toml"), "broken").unwrap();
    let (code, lines) = cli.json(&[&"tag", &root.join("a"), &"no-net", &"no-share"]);
    assert_eq!(code, 0);
    assert!(warned(&lines).contains(&"access_invalid"));
    assert_eq!(names(&root, "a").len(), 2);
    let text = fs::read_to_string(cli.tmp.at("config/crcr/sandboxes.toml"));
    assert_eq!(text.unwrap(), "broken");
}

#[test]
#[ignore = "waits 20 s"]
fn busy() {
    let cli = Cli::new("tag-busy");
    let root = cli.sandbox("Games", &["a"]);
    let meta = fs::metadata(&root).unwrap();
    let name = format!("run/crcr/{:x}-{:x}", meta.dev(), meta.ino());
    let folder = fs::File::open(cli.tmp.at(name)).unwrap();
    let _lock = lock::lock(folder.as_fd()).unwrap();
    cli.refused(&[&"tag", &root.join("a"), &"no-net"], "busy");
}

#[test]
fn another_sandbox_in_the_same_place_is_left_alone() {
    let cli = Cli::new("tag-swapped");
    let root = cli.sandbox("Games", &["a"]);
    let other = cli.sandbox("Other", &["a"]);
    let (code, last) = cli.meanwhile(&root, &[&"tag", &root.join("a"), &"no-net"], || {
        fs::rename(&root, cli.tmp.at("home/Old")).unwrap();
        fs::rename(&other, &root).unwrap();
    });
    assert_eq!((code, &last["code"]), (3, &"busy".into()));
    assert_eq!(tags(&root).entries.len(), 1);
}
