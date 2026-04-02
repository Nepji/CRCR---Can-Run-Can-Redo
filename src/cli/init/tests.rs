use crate::cli::tag::tests::{Cli, entry, tags, warned};
use crate::policy::forbidden::tests::chmod;
use std::fs;
use std::process::Stdio;

#[test]
fn makes_a_sandbox_and_can_be_repeated() {
    let cli = Cli::new("init");
    let root = cli.tmp.at("home/Games");
    let (code, lines) = cli.json(&[&"init", &root]);
    assert_eq!((code, warned(&lines)), (0, vec!["visible_folder"]));
    let all = tags(&root);
    assert_eq!((all.entries.len(), all.tags.len()), (1, 0));
    assert!(all.entries[0].path == "." && all.entries[0].tags.is_empty());
    let inside: Vec<_> = fs::read_dir(root.join(".crcr")).unwrap().collect();
    assert_eq!(inside.len(), 1);
    let known = cli.tmp.at("config/crcr/sandboxes.toml");
    assert!(fs::read_to_string(&known).unwrap().contains("/home/Games"));
    let ran = cli.idle(&[&"init", &root]);
    assert!(ran.out.contains("already") && ran.err.is_empty());
    // As after a kill between the last two writes.
    fs::remove_file(&known).unwrap();
    cli.ok(&[&"init", &root]);
    assert!(fs::read_to_string(&known).unwrap().contains("/home/Games"));
    assert!(cli.access().is_empty());

    let own = cli.tmp.file("home/Old/file", "x");
    assert!(
        cli.ok(&[&"init", &cli.tmp.at("home/Old")])
            .out
            .contains("Old")
    );
    assert_eq!(fs::read(own).unwrap(), b"x");
}

#[test]
fn refuses_places() {
    let cli = Cli::new("init-places");
    let root = cli.sandbox("In/Games", &["a"]);
    cli.refused(&[&"init", &cli.tmp.at("home/x/y")], "not_found");
    let args = cli.refused(&[&"init", &root.join("a")], "nested_root");
    assert_eq!(args["root"], root.to_str().unwrap());
    cli.refused(&[&"init", &cli.tmp.at("home/In")], "nested_root");
    for folder in ["/tmp", "/usr/bin"] {
        cli.refused(&[&"init", &folder], "bad_place");
    }
    cli.refused(&[&"init", &cli.tmp.at("home")], "bad_place");
    cli.tmp.folder("home/In/Games/a/.crcr");
    cli.refused(&[&"init", &root.join("a")], "nested_crcr");
    let file = cli.tmp.file("home/file", "");
    cli.refused(&[&"init", &file], "not_a_folder");
}

#[test]
fn never_writes_into_an_existing_marker() {
    let cli = Cli::new("init-marker");
    let at = |name: &str| cli.tmp.at("home").join(name);
    chmod(&cli.tmp.folder("home/empty/.crcr"), 0o700);
    cli.refused(&[&"init", &at("empty")], "tags_missing");
    cli.tmp.file("home/file/.crcr", "");
    cli.refused(&[&"init", &at("file")], "tags_invalid");
    cli.tmp.link("nowhere", "home/dangling/.crcr");
    cli.refused(&[&"init", &at("dangling")], "tags_invalid");
    let good = cli.sandbox("good", &[]);
    cli.tmp.link(good.join(".crcr"), "home/link/.crcr");
    cli.refused(&[&"init", &at("link")], "tags_invalid");
    fs::write(good.join(".crcr/tags.toml"), "broken").unwrap();
    cli.refused(&[&"init", &good], "tags_invalid");
}

#[test]
fn a_failure_leaves_nothing() {
    let cli = Cli::new("init-undo");
    let own = cli.tmp.file("home/Old/file", "x");
    cli.tmp
        .file("config/crcr/sandboxes.toml", "schema = 1\nroots = []\n");
    chmod(&cli.tmp.at("config/crcr"), 0o500);
    let before = cli.seen();
    for name in ["Old", "New"] {
        let ran = cli.run(&[&"init", &cli.tmp.at("home").join(name)]);
        assert_eq!(ran.code, 5, "{}", ran.err);
        assert!(before == cli.seen());
    }
    chmod(&cli.tmp.at("config/crcr"), 0o700);
    chmod(own.parent().unwrap(), 0o500);
    let before = cli.seen();
    assert_eq!(cli.run(&[&"init", &cli.tmp.at("home/Old")]).code, 5);
    assert_eq!(cli.run(&[&"init", &cli.tmp.at("home/Old/New")]).code, 5);
    assert!(before == cli.seen());
    chmod(own.parent().unwrap(), 0o700);
}

#[test]
fn a_new_root_takes_over_no_grant() {
    let cli = Cli::new("init-grant");
    let root = cli.sandbox("Games", &[]);
    cli.ok(&[&"allow", &root, &cli.tmp.at("home/Music")]);
    fs::rename(root.join(".crcr"), root.join("old")).unwrap();
    fs::remove_file(cli.tmp.at("config/crcr/sandboxes.toml")).unwrap();
    cli.refused(&[&"init", &root], "access_exists");
    cli.ok(&[&"untag", &root, &"allow-path"]);
    cli.ok(&[&"init", &root]);
    assert!(cli.access().is_empty());
}

#[test]
fn two_at_once() {
    let cli = Cli::new("init-two");
    for round in 0..20 {
        let root = cli.tmp.at("home").join(format!("r{round}"));
        let start = || {
            let mut command = cli.command(&[&"init", &root]);
            command
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap()
        };
        let both = [start(), start()];
        for mut child in both {
            assert!(child.wait().unwrap().success(), "round {round}");
        }
        assert!(entry(&root, ".").is_some() && tags(&root).entries.len() == 1);
    }
}

#[test]
fn starts_again_as_the_text_says() {
    let cli = Cli::new("init-anew");
    let root = cli.sandbox("Games", &["a"]);
    let a = root.join("a");
    cli.ok(&[&"allow", &a, &cli.tmp.at("home/Music")]);
    fs::remove_file(root.join(".crcr/tags.toml")).unwrap();
    let ran = cli.run(&[&"init", &root]);
    assert!(
        ran.code == 3 && ran.err.contains("sandboxes.toml"),
        "{}",
        ran.err
    );
    fs::rename(root.join(".crcr"), root.join("crcr-old")).unwrap();
    // It may be a disk that is not mounted.
    cli.refused(&[&"init", &root], "nested_root");
    let known = cli.tmp.at("config/crcr/sandboxes.toml");
    fs::write(known, "schema = 1\nroots = []\n").unwrap();
    cli.ok(&[&"init", &root]);
    // The old access is not valid; it is reported until it is removed.
    cli.refused(&[&"tag", &a, &"no-net"], "access_unlisted");
    cli.ok(&[&"untag", &a]);
    let (_, lines) = cli.json(&[&"tag", &a, &"no-net"]);
    assert_eq!(lines.last().unwrap()["type"], "result");
    assert!(cli.access().is_empty());
}
