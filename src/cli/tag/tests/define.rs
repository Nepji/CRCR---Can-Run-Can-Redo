use super::*;
use crate::store::tags::Limit;

fn limits(root: &Path, name: &str) -> Vec<Limit> {
    tags(root).tags[name].limits.clone()
}

#[test]
fn defines_a_union_and_undefines() {
    let cli = Cli::new("define");
    let root = cli.sandbox("Games", &["a"]);
    let ran = cli.ok(&[&"tag", &"--define", &"quiet"]);
    assert!(ran.out.contains("none"), "{}", ran.out);
    cli.ok(&[&"tag", &"--define", &"quiet", &"no-net", &"--in", &root]);
    cli.idle(&[&"tag", &"--define", &"quiet", &"no-net"]);
    cli.idle(&[&"tag", &"--define", &"quiet"]);
    let ran = cli.ok(&[&"tag", &"--define", &"quiet", &"no-share"]);
    assert!(ran.out.contains("no-net, no-share"), "{}", ran.out);
    assert_eq!(limits(&root, "quiet"), [Limit::NoNet, Limit::NoShare]);

    cli.ok(&[&"tag", &root.join("a"), &"quiet"]);
    let args = cli.refused(&[&"tag", &"--undefine", &"quiet"], "tag_in_use");
    assert_eq!(args["folders"], root.join("a").to_str().unwrap());
    cli.ok(&[&"untag", &root.join("a")]);
    cli.ok(&[&"tag", &"--undefine", &"quiet"]);
    assert!(tags(&root).tags.is_empty());
    cli.refused(&[&"tag", &"--undefine", &"quiet"], "tag_undefined");
}

#[test]
fn refuses_names_and_limits() {
    let cli = Cli::new("define-bad");
    cli.sandbox("Games", &[]);
    for name in ["no-net", "allow-path", "Quiet"] {
        cli.refused(&[&"tag", &"--define", &name], "bad_name");
        cli.refused(&[&"tag", &"--undefine", &name], "bad_name");
    }
    let args = cli.refused(&[&"tag", &"--define", &"q", &"no-net", &"x"], "not_a_limit");
    assert_eq!(args["name"], "x");
}

#[test]
fn finds_the_sandbox() {
    let cli = Cli::new("define-where");
    cli.refused(&[&"tag", &"--define", &"q"], "which_sandbox");
    let one = cli.sandbox("One", &["a"]);
    let two = cli.sandbox("Two", &[]);
    cli.refused(&[&"tag", &"--define", &"q"], "which_sandbox");
    let mut command = cli.command(&[&"tag", &"--define", &"q"]);
    command.current_dir(one.join("a"));
    assert_eq!(finish(command).code, 0);
    assert!(tags(&two).tags.is_empty() && tags(&one).tags.contains_key("q"));

    // A broken sandbox around the current folder is not skipped for the only known one.
    let known = cli.tmp.at("config/crcr/sandboxes.toml");
    let text = format!("schema = 1\nroots = [{:?}]\n", two.to_str().unwrap());
    fs::write(known, text).unwrap();
    cli.ok(&[&"tag", &"--define", &"q"]);
    assert!(tags(&two).tags.contains_key("q"));
    fs::write(one.join(".crcr/tags.toml"), "broken").unwrap();
    let mut command = cli.command(&[&"tag", &"--define", &"z", &"--json"]);
    command.current_dir(one.join("a"));
    let ran = finish(command);
    assert!(
        ran.code == 3 && ran.out.contains("tags_invalid"),
        "{}",
        ran.out
    );
    assert!(!tags(&two).tags.contains_key("z"));
}

#[test]
fn repairs_and_asks_for_closed_programs() {
    let cli = Cli::new("define-repair");
    let root = cli.sandbox("Games", &["a"]);
    cli.ok(&[&"tag", &"--define", &"q"]);
    cli.ok(&[&"tag", &root.join("a"), &"q"]);
    let held = cli.play(&root);
    cli.refused(&[&"tag", &"--define", &"q", &"no-share"], "running");
    let (_, lines) = cli.json(&[&"tag", &"--define", &"q", &"no-net"]);
    assert_eq!(warned(&lines), ["no_net_readable", "applies_next"]);
    plant(&root, |tags| tags.tags.clear());
    // What is hidden cannot be known now.
    cli.refused(&[&"tag", &"--define", &"q", &"no-net"], "running");
    drop(held);
    fs::write(cli.tmp.at("config/crcr/access.toml"), "broken").unwrap();
    cli.ok(&[&"tag", &"--define", &"q", &"no-net"]);
    assert_eq!(limits(&root, "q"), [Limit::NoNet]);
}
