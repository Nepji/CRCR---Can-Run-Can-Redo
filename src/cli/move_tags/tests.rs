use crate::cli::tag::tests::{Arg, Cli, entry, names, plant, tags, warned};
use crate::policy::forbidden::tests::chmod;
use serde_json::Value;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

#[test]
fn gives_the_entry_to_a_renamed_folder() {
    let cli = Cli::new("move");
    let root = cli.sandbox("Games", &["a/in", "a/lost"]);
    let (a, b) = (root.join("a"), root.join("b"));
    let music = cli.tmp.at("home/Music");
    cli.ok(&[&"tag", &a, &"no-net", &"no-share"]);
    cli.ok(&[&"tag", &a.join("in"), &"no-net"]);
    cli.ok(&[&"tag", &a.join("lost"), &"no-net"]);
    cli.ok(&[&"allow", &a, &music]);
    let id = entry(&root, "a").unwrap().id;
    let args = cli.refused(&[&"move-tags", &a, &b], "move_refused");
    assert!(args["reason"].as_str().unwrap().contains("still"));
    fs::rename(&a, &b).unwrap();
    fs::rename(b.join("lost"), b.join("other")).unwrap();
    let held = cli.play(&root);
    cli.refused(&[&"move-tags", &a, &b], "running");
    drop(held);
    let (code, lines) = cli.json(&[&"move-tags", &a, &b]);
    assert_eq!((code, warned(&lines)), (0, vec!["access_dropped"]));
    assert_eq!(lines[0]["args"]["folder"], b.to_str().unwrap());
    assert_eq!(lines[0]["args"]["path"], music.to_str().unwrap());
    let moved = entry(&root, "b").unwrap();
    assert_eq!((moved.id, moved.tags.len()), (id, 2));
    assert!(entry(&root, "a").is_none());
    assert!(entry(&root, "b/in").is_some() && entry(&root, "a/lost").is_some());
    // The grant stays and matches nothing.
    assert_eq!(cli.access()[0]["folder"].as_str(), a.to_str());
    cli.ok(&[&"move-tags", &a.join("lost"), &b.join("other")]);
    cli.ok(&[&"tag", &b, &"no-net"]);
}

#[test]
fn a_restored_folder_keeps_its_place() {
    let cli = Cli::new("move-same");
    let root = cli.sandbox("Games", &["a"]);
    let a = root.join("a");
    cli.ok(&[&"tag", &a, &"no-net"]);
    fs::rename(&a, cli.tmp.at("home/backup")).unwrap();
    fs::create_dir(&a).unwrap();
    cli.ok(&[&"move-tags", &a, &a]);
    cli.ok(&[&"tag", &a, &"no-net"]);
}

#[test]
fn refusals() {
    let cli = Cli::new("move-bad");
    let root = cli.sandbox("Games", &["a", "b", "c", "n/.crcr"]);
    let other = cli.sandbox("Other", &["x"]);
    let a = root.join("a");
    cli.ok(&[&"tag", &a, &"no-net"]);
    cli.ok(&[&"tag", &root.join("b"), &"no-net"]);
    let c = root.join("c");
    let no = |old: &Path, new: &Path, code: &str| {
        cli.refused(&[&"move-tags", &old, &new], code);
    };
    no(&c, &a, "move_refused");
    no(&root, &c, "move_refused");
    fs::rename(&a, cli.tmp.at("home/away")).unwrap();
    no(&a, &root, "move_refused");
    no(&a, &root.join("b"), "move_refused");
    no(&a, &other.join("x"), "move_refused");
    no(&a, &cli.tmp.at("home/away"), "move_refused");
    no(&a, &root.join("gone"), "not_found");
    no(&a, &root.join("n"), "nested_crcr");
    fs::write(root.join("file"), "").unwrap();
    no(&a, &root.join("file"), "not_a_folder");
    fs::write(cli.tmp.at("config/crcr/access.toml"), "broken").unwrap();
    no(&a, &c, "access_invalid");
}

#[test]
fn never_brings_a_grant_to_life() {
    let cli = Cli::new("move-swap");
    let root = cli.sandbox("Games", &["a", "b"]);
    let (a, b, t) = (root.join("a"), root.join("b"), root.join("t"));
    let music = cli.tmp.at("home/Music");
    cli.ok(&[&"allow", &a, &music]);
    cli.ok(&[&"tag", &b, &"no-net"]);
    // `a` moves to `c` with its entry, then back, while `b` is to take its old place.
    let c = root.join("c");
    fs::rename(&a, &c).unwrap();
    cli.ok(&[&"move-tags", &a, &c]);
    fs::rename(&c, &a).unwrap();
    fs::rename(&b, &t).unwrap();
    let args = cli.refused(&[&"move-tags", &b, &a], "access_exists");
    // `untag c` would not remove it: the grant's folder is back in its place.
    assert_eq!(args["folder"], a.to_str().unwrap());
    // The same with a grant that no entry claims.
    cli.ok(&[&"move-tags", &c, &a]);
    plant(&root, |tags| tags.entries.retain(|e| e.path != "a"));
    cli.refused(&[&"move-tags", &b, &a], "access_exists");
    cli.ok(&[&"untag", &a, &"allow-path"]);
    cli.ok(&[&"move-tags", &b, &a]);
    assert!(cli.access().is_empty());
}

/// `home/Copy` as `cp -a` leaves it, without the folder `gone` and with a link for `link`.
fn copy(cli: &Cli) -> (PathBuf, PathBuf) {
    let root = cli.sandbox("Games", &["a", "gone", "link"]);
    for name in ["a", "gone", "link"] {
        cli.ok(&[&"tag", &root.join(name), &"no-net"]);
    }
    cli.ok(&[&"allow", &root.join("a"), &cli.tmp.at("home/Music")]);
    let copy = cli.tmp.folder("home/Copy");
    chmod(&cli.tmp.folder("home/Copy/.crcr"), 0o700);
    fs::create_dir(copy.join("a")).unwrap();
    symlink("a", copy.join("link")).unwrap();
    let file = ".crcr/tags.toml";
    fs::copy(root.join(file), copy.join(file)).unwrap();
    (root, copy)
}

#[test]
fn binds_a_copy() {
    let cli = Cli::new("copied");
    let (root, copy) = copy(&cli);
    let before = cli.seen();
    let ran = cli.run(&[&"move-tags", &"--copied", &copy]);
    assert!(ran.code == 3 && ran.err.contains("--yes"), "{}", ran.err);
    assert!(ran.out.contains("no internet"), "{}", ran.out);
    cli.refused(&[&"move-tags", &"--copied", &copy], "move_yes");
    cli.refused(
        &[&"move-tags", &"--copied", &copy.join("a"), &"--yes"],
        "move_refused",
    );
    assert!(before == cli.seen());

    let (code, lines) = cli.json(&[&"move-tags", &"--copied", &copy, &"--yes"]);
    assert_eq!(code, 0);
    let result = lines.iter().find(|line| line["type"] == "result").unwrap();
    let units = result["data"]["units"].as_array().unwrap();
    let bind: Vec<_> = units
        .iter()
        .map(|u| (u["folder"].as_str().unwrap(), u["bind"].as_bool().unwrap()))
        .collect();
    assert_eq!(
        bind,
        [(".", true), ("a", true), ("gone", false), ("link", false)]
    );
    assert_eq!(units[2]["problem"], "tags_lost");
    let (old, new) = (tags(&root), tags(&copy));
    for (number, (old, new)) in old.entries.iter().zip(&new.entries).enumerate() {
        assert_eq!((&old.id, &old.path), (&new.id, &new.path));
        assert_eq!(old == new, number > 1);
    }
    assert_eq!(names(&root, "a"), ["no-net"]);
    assert_eq!(cli.access().len(), 1);
    let ran = cli.idle(&[&"move-tags", &"--copied", &copy, &"--yes"]);
    assert!(ran.out.contains("Nothing was changed"), "{}", ran.out);
}

#[test]
fn a_rollback_drops_access() {
    let cli = Cli::new("copied-back");
    let root = cli.sandbox("Games", &["a"]);
    let a = root.join("a");
    cli.ok(&[&"allow", &a, &cli.tmp.at("home/Music")]);
    fs::rename(&a, cli.tmp.at("home/away")).unwrap();
    fs::create_dir(&a).unwrap();
    let held = cli.play(&root);
    // The list is shown before the refusal, so `refused` compares the files only.
    cli.refused(&[&"move-tags", &"--copied", &root, &"--yes"], "running");
    drop(held);
    let (code, lines) = cli.json(&[&"move-tags", &"--copied", &root, &"--yes"]);
    assert_eq!((code, warned(&lines)), (0, vec!["access_dropped"]));
    assert_eq!(cli.access().len(), 1);
    let (_, lines) = cli.json(&[&"status", &root]);
    let unit = &lines.last().unwrap()["data"]["roots"][0]["units"][1];
    assert!(
        unit["problem"].is_null() && unit["access"].is_null(),
        "{unit}"
    );
}

/// `Games/a` with access to `home/Music`, and another folder in its place; the original is `away`.
fn replaced(cli: &Cli) -> (PathBuf, PathBuf, PathBuf) {
    let root = cli.sandbox("Games", &["a"]);
    let (a, away) = (root.join("a"), cli.tmp.at("home/away"));
    cli.ok(&[&"allow", &a, &cli.tmp.at("home/Music")]);
    fs::rename(&a, &away).unwrap();
    fs::create_dir(&a).unwrap();
    (root, a, away)
}

fn result(lines: &[Value]) -> &Value {
    let mut results = lines.iter().filter(|line| line["type"] == "result");
    let result = results.next().unwrap();
    assert!(results.next().is_none());
    &result["data"]
}

#[test]
fn says_before_the_question_that_access_comes_back() {
    let cli = Cli::new("copied-revive");
    let (root, a, away) = replaced(&cli);
    let music = cli.tmp.at("home/Music");
    cli.ok(&[&"move-tags", &"--copied", &root, &"--yes"]);
    fs::remove_dir(&a).unwrap();
    fs::rename(&away, &a).unwrap();
    let ran = cli.run(&[&"move-tags", &"--copied", &root]);
    assert_eq!(ran.code, 3);
    assert!(ran.out.contains("/access/Music"), "{}", ran.out);
    assert!(ran.err.contains("gains access"), "{}", ran.err);
    let (code, lines) = cli.json(&[&"move-tags", &"--copied", &root, &"--yes"]);
    assert_eq!((code, warned(&lines)), (0, vec!["access_warning"]));
    assert_eq!(lines[0]["args"]["folder"], a.to_str().unwrap());
    assert_eq!(lines[0]["args"]["path"], music.to_str().unwrap());
    let access = &result(&lines)["units"][1]["access"];
    assert_eq!(access["path"], music.to_str().unwrap());
    let (_, lines) = cli.json(&[&"status", &root]);
    assert_eq!(&result(&lines)["roots"][0]["units"][1]["access"], access);
}

#[test]
fn says_that_access_comes_back_with_the_old_place() {
    let cli = Cli::new("move-revive");
    let root = cli.sandbox("Games", &["a"]);
    let (a, b) = (root.join("a"), root.join("b"));
    cli.ok(&[&"allow", &a, &cli.tmp.at("home/Music")]);
    fs::rename(&a, &b).unwrap();
    cli.ok(&[&"move-tags", &a, &b]);
    fs::rename(&b, &a).unwrap();
    let (code, lines) = cli.json(&[&"move-tags", &b, &a]);
    assert_eq!((code, warned(&lines)), (0, vec!["access_warning"]));
    assert_eq!(lines[0]["args"]["folder"], a.to_str().unwrap());
    let music = cli.tmp.at("home/Music");
    assert_eq!(lines[0]["args"]["path"], music.to_str().unwrap());
}

/// Follows the printed remedies until the command works.
fn repaired(cli: &Cli, args: &[Arg]) {
    for _ in 0..3 {
        let (code, lines) = cli.json(args);
        if code == 0 {
            return;
        }
        let last = lines.last().unwrap();
        let folder = last["args"]["folder"].as_str().unwrap();
        match last["code"].as_str().unwrap() {
            "access_unlisted" => repaired(cli, &[&"untag", &folder]),
            "access_exists" => repaired(cli, &[&"untag", &folder, &"allow-path"]),
            other => panic!("{other}"),
        }
    }
    panic!("the remedies do not help");
}

#[test]
fn the_remedy_works_when_the_original_comes_back() {
    let cli = Cli::new("move-remedy");
    let (root, a, away) = replaced(&cli);
    let b = root.join("b");
    fs::rename(&a, &b).unwrap();
    cli.ok(&[&"move-tags", &a, &b]);
    fs::rename(&away, &a).unwrap();
    cli.refused(&[&"tag", &b, &"no-net"], "access_unlisted");
    repaired(&cli, &[&"tag", &b, &"no-net"]);
    assert!(cli.access().is_empty());
    let (_, lines) = cli.json(&[&"status", &root]);
    assert!(result(&lines)["roots"][0]["problem"].is_null());
}

#[test]
fn the_remedy_works_for_a_listed_folder() {
    let cli = Cli::new("move-remedy-listed");
    let (root, a, away) = replaced(&cli);
    let b = root.join("b");
    fs::rename(&a, &b).unwrap();
    cli.ok(&[&"move-tags", &a, &b]);
    fs::create_dir(&a).unwrap();
    cli.ok(&[&"tag", &a, &"no-net"]);
    fs::remove_dir(&a).unwrap();
    fs::rename(&away, &a).unwrap();
    let args = cli.refused(&[&"move-tags", &a, &a], "access_exists");
    assert_eq!(args["folder"], a.to_str().unwrap());
    cli.refused(
        &[&"move-tags", &"--copied", &root, &"--yes"],
        "access_exists",
    );
    repaired(&cli, &[&"move-tags", &a, &a]);
    assert!(cli.access().is_empty());
    assert_eq!(names(&root, "a"), ["no-net"]);
}

#[test]
fn the_list_hides_no_other_problem() {
    let cli = Cli::new("copied-problem");
    let (root, ..) = replaced(&cli);
    plant(&root, |tags| tags.entries[1].tags.push("odd".into()));
    let ran = cli.run(&[&"move-tags", &"--copied", &root]);
    assert!(ran.out.contains("'odd'"), "{}", ran.out);
    let file = cli.tmp.at("config/crcr/access.toml");
    fs::write(&file, "broken").unwrap();
    for yes in [&[&"--yes" as Arg] as &[Arg], &[]] {
        let args = [&[&"move-tags" as Arg, &"--copied", &root], yes].concat();
        let (code, lines) = cli.json(&args);
        assert_eq!((code, lines.len()), (3, 1), "{lines:?}");
        assert_eq!(lines[0]["code"], "access_invalid");
        assert!(!lines[0]["cause"].as_str().unwrap().is_empty());
    }
}

#[test]
fn binds_only_what_the_list_showed() {
    let cli = Cli::new("copied-changed");
    let (root, a, away) = replaced(&cli);
    let args: [Arg; 4] = [&"move-tags", &"--copied", &root, &"--yes"];
    let before = tags(&root);
    let swap = || {
        fs::rename(&a, cli.tmp.at("home/first")).unwrap();
        fs::create_dir(&a).unwrap();
    };
    let access = || {
        let file = cli.tmp.at("config/crcr/access.toml");
        let text = fs::read_to_string(&file).unwrap();
        fs::write(file, text.replace("home/Music", "home/Films")).unwrap();
    };
    for change in [&swap as &dyn Fn(), &access] {
        let (code, last) = cli.meanwhile(&root, &args, change);
        assert_eq!((code, &last["code"]), (3, &"move_refused".into()));
        assert!(before == tags(&root));
    }
    assert!(away.is_dir());
}
