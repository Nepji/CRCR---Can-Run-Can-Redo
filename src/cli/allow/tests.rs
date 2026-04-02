use crate::cli::tag::tests::{Cli, entry, tags, warned};
use crate::policy::forbidden::tests::chmod;
use std::fs;

#[test]
fn gives_one_path() {
    let cli = Cli::new("allow");
    let root = cli.sandbox("Games", &["a"]);
    let a = root.join("a");
    let music = cli.tmp.at("home/Music");
    let link = cli.tmp.link("Music", "home/link");
    let (code, lines) = cli.json(&[&"allow", &a, &link]);
    assert_eq!(code, 0);
    let all = ["access_warning", "new_unit", "replace_risk"];
    assert_eq!(warned(&lines), all);
    let grants = cli.access();
    let own = entry(&root, "a").unwrap();
    let text = |name: &str| grants[0][name].as_str().unwrap();
    assert_eq!(grants.len(), 1);
    assert_eq!(text("path"), music.to_str().unwrap());
    assert_eq!(text("folder"), a.to_str().unwrap());
    assert_eq!((text("mode"), text("flag")), ("ro", "allow-path"));
    assert_eq!([text("id"), text("ino")], [&own.id, &own.ino]);
    assert_eq!([text("btime"), text("fsid")], [&own.btime, &own.fsid]);

    cli.idle(&[&"allow", &a, &music]);
    let args = cli.refused(&[&"allow", &a, &music, &"--rw"], "access_exists");
    assert_eq!(args["path"], music.to_str().unwrap());
    cli.refused(
        &[&"allow", &a, &cli.tmp.folder("home/Films")],
        "access_exists",
    );
    cli.ok(&[&"untag", &a, &"allow-path"]);
    let ran = cli.ok(&[&"allow", &a, &music, &"--rw"]);
    assert!(ran.out.contains("read and write"), "{}", ran.out);
    assert_eq!(cli.access()[0]["mode"].as_str(), Some("rw"));
}

#[test]
fn refuses_closed_places() {
    let cli = Cli::new("allow-closed");
    let root = cli.sandbox("Games", &["a"]);
    let other = cli.sandbox("Other", &[]);
    let a = root.join("a");
    cli.tmp.folder("home/.ssh");
    let home = cli.tmp.at("home");
    let closed = [
        home.join(".ssh"),
        cli.tmp.at("config/crcr"),
        "/".into(),
        home.clone(),
        other,
        root.clone(),
    ];
    for (number, target) in closed.iter().enumerate() {
        let link = cli.tmp.link(target, format!("home/link{number}"));
        cli.refused(&[&"allow", &a, target], "target_forbidden");
        cli.refused(&[&"allow", &a, &link], "target_forbidden");
    }
    cli.refused(&[&"allow", &a, &home.join("gone")], "not_found");
    let _held = cli.play(&root);
    cli.refused(&[&"allow", &a, &home.join("Music")], "running");
}

#[test]
fn an_old_grant_is_replaced() {
    let cli = Cli::new("allow-old");
    let root = cli.sandbox("Games", &["a"]);
    let (a, b) = (root.join("a"), root.join("b"));
    let films = cli.tmp.folder("home/Films");
    cli.ok(&[&"allow", &a, &cli.tmp.at("home/Music")]);
    fs::rename(&a, &b).unwrap();
    cli.ok(&[&"move-tags", &a, &b]);
    assert_eq!(cli.access()[0]["folder"].as_str(), a.to_str());
    cli.ok(&[&"allow", &b, &films]);
    let grants = cli.access();
    assert_eq!(grants.len(), 1);
    assert_eq!(grants[0]["folder"].as_str(), b.to_str());
    assert_eq!(grants[0]["path"].as_str(), films.to_str());
}

#[test]
fn a_failure_takes_the_folder_off_the_list() {
    let cli = Cli::new("allow-undo");
    let root = cli.sandbox("Games", &["a"]);
    let config = cli.tmp.at("config/crcr");
    // The root is known already, so only the grant has to be written.
    fs::write(config.join("access.toml"), "schema = 1\n").unwrap();
    chmod(&config, 0o500);
    let ran = cli.run(&[&"allow", &root.join("a"), &cli.tmp.at("home/Music")]);
    chmod(&config, 0o700);
    assert_eq!(ran.code, 5, "{}", ran.err);
    assert_eq!(tags(&root).entries.len(), 1);
    assert!(cli.access().is_empty());
}

#[test]
fn a_planted_file_gives_nothing() {
    let cli = Cli::new("allow-planted");
    let root = cli.sandbox("Games", &["a"]);
    let file = root.join(".crcr/tags.toml");
    let good = fs::read_to_string(&file).unwrap();
    for (line, code) in [
        ("access = \"/\"", "tags_invalid"),
        ("[tags.allow-path]\nlimits = []", "tags_invalid"),
    ] {
        fs::write(&file, format!("{good}\n{line}\n")).unwrap();
        cli.refused(&[&"tag", &root.join("a"), &"no-net"], code);
    }
    let planted = good.replace("tags = []", "tags = [\"allow-path\"]");
    fs::write(&file, planted).unwrap();
    cli.refused(&[&"tag", &root.join("a"), &"no-net"], "unknown_tag");
    cli.ok(&[&"untag", &root, &"allow-path"]);
    cli.ok(&[&"tag", &root.join("a"), &"no-net"]);
    assert!(cli.access().is_empty());
}

#[test]
fn a_folder_is_listed_before_it_gets_access() {
    let cli = Cli::new("allow-order");
    let root = cli.sandbox("Games", &["a"]);
    chmod(&root.join(".crcr"), 0o500);
    let ran = cli.run(&[&"allow", &root.join("a"), &cli.tmp.at("home/Music")]);
    chmod(&root.join(".crcr"), 0o700);
    assert_eq!(ran.code, 5, "{}", ran.err);
    assert!(cli.access().is_empty(), "access without an entry");
}
