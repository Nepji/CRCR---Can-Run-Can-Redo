use crate::cli::tag::tests::{Cli, entry, warned};
use std::path::PathBuf;

const TOOLS: &str = "home/.steam/root/compatibilitytools.d";

fn proton(cli: &Cli, name: &str) -> PathBuf {
    let folder = cli.tmp.at(TOOLS).join(name);
    cli.tmp.file(folder.join("toolmanifest.vdf"), "");
    cli.tmp.file(folder.join("proton"), "")
}

#[test]
fn sets_an_engine() {
    let cli = Cli::new("engine");
    let root = cli.sandbox("Games", &["a"]);
    let a = root.join("a");
    proton(&cli, "Fake A");
    proton(&cli, "Fake B");
    let own = |path: &str| entry(&root, path).unwrap().engine_windows;
    let (code, lines) = cli.json(&[&"engine", &a, &"proton:Fake A"]);
    assert_eq!(code, 0);
    assert_eq!(warned(&lines), ["new_unit", "replace_risk"]);
    assert_eq!(own("a").as_deref(), Some("proton:Fake A"));
    let ran = cli.idle(&[&"engine", &a, &"proton:Fake A"]);
    assert!(ran.out.contains("proton:Fake A"), "{}", ran.out);
    let args = cli.refused(&[&"engine", &a, &"proton"], "engine_choice");
    assert_eq!(args["folder"], a.to_str().unwrap());
    let names = args["names"].as_str().unwrap();
    assert!(
        names.contains("Fake A") && names.contains("Fake B"),
        "{names}"
    );
    let args = cli.refused(&[&"engine", &a, &"proton:Nope"], "engine_missing");
    assert_eq!(args["engine"], "proton:Nope");

    let _held = cli.play(&root);
    let (code, lines) = cli.json(&[&"engine", &a, &"proton:Fake B"]);
    assert_eq!((code, warned(&lines)), (0, vec!["applies_next"]));
    cli.tmp.folder("home/Games/b");
    cli.refused(
        &[&"engine", &root.join("b"), &"proton:Fake B"],
        "list_running",
    );
    assert!(cli.access().is_empty());
}

#[test]
fn lists_engines() {
    let cli = Cli::new("engine-list");
    proton(&cli, "A\x1b\nB");
    let before = cli.seen();
    let ran = cli.ok(&[&"engine", &"--list"]);
    assert!(ran.out.lines().any(|line| line == r"proton:A\x1b\x0aB"));
    let (_, lines) = cli.json(&[&"engine", &"--list"]);
    let engines = lines[0]["data"]["engines"].as_array().unwrap();
    assert!(engines.contains(&"proton:A\x1b\nB".into()));
    assert!(before == cli.seen());
}
