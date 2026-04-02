use crate::cli::tag::tests::{Cli, entry, names, plant, tags, warned};
use crate::policy::forbidden::tests::chmod;
use std::fs;
use std::os::unix::fs::symlink;

#[test]
fn removes_tags_and_access() {
    let cli = Cli::new("untag");
    let root = cli.sandbox("Games", &["a/b"]);
    let (a, b) = (root.join("a"), root.join("a/b"));
    let args = cli.refused(&[&"untag", &b], "not_listed");
    assert_eq!(args["parents"], "none");
    cli.ok(&[&"tag", &a, &"no-net", &"no-share"]);
    let args = cli.refused(&[&"untag", &b], "not_listed");
    assert_eq!(args["parents"], a.to_str().unwrap());
    cli.ok(&[&"allow", &a, &cli.tmp.at("home/Music")]);

    let (_, lines) = cli.json(&[&"untag", &a, &"no-share"]);
    assert!(warned(&lines).is_empty(), "the access still hides it");
    let (_, lines) = cli.json(&[&"untag", &a, &"allow-path"]);
    assert_eq!(warned(&lines), ["no_net_readable"]);
    assert!(cli.access().is_empty());
    assert_eq!(names(&root, "a"), ["no-net"]);
    cli.idle(&[&"untag", &a, &"no-share"]);
    let ran = cli.ok(&[&"untag", &a]);
    assert!(ran.out.contains("no-net"), "{}", ran.out);
    assert!(names(&root, "a").is_empty());
    cli.idle(&[&"untag", &a]);
    cli.idle(&[&"untag", &root]);
    cli.refused(&[&"untag", &cli.tmp.at("home")], "not_in_sandbox");
    cli.refused(&[&"untag", &cli.tmp.at("home/no/../x")], "not_found");
}

#[test]
fn lost_folders() {
    let cli = Cli::new("untag-lost");
    let root = cli.sandbox("Games", &["deep/a", "b"]);
    let (a, b) = (root.join("deep/a"), root.join("b"));
    cli.ok(&[&"tag", &a, &"no-net", &"no-share"]);
    cli.ok(&[&"tag", &b, &"no-net"]);
    let id = entry(&root, "deep/a").unwrap().id;
    let saved = root.join(".crcr/units").join(&id);
    fs::create_dir_all(&saved).unwrap();
    // Without its parent, then behind a link to another listed folder.
    fs::remove_dir_all(root.join("deep")).unwrap();
    cli.ok(&[&"untag", &a, &"no-share"]);
    assert_eq!(names(&root, "deep/a"), ["no-net"]);
    fs::create_dir(root.join("deep")).unwrap();
    symlink("../b", &a).unwrap();
    let held = cli.play(&root);
    cli.refused(&[&"untag", &a], "list_running");
    drop(held);
    let ran = cli.ok(&[&"untag", &a]);
    assert!(ran.out.contains(&id), "{}", ran.out);
    assert!(entry(&root, "deep/a").is_none() && saved.is_dir());
    assert_eq!(names(&root, "b"), ["no-net"]);
    // Now the link's own name is not listed, so it stands for its target.
    cli.ok(&[&"untag", &a]);
    assert!(names(&root, "b").is_empty());
}

#[test]
fn repairs_an_unknown_tag_and_broken_files() {
    let cli = Cli::new("untag-repair");
    let root = cli.sandbox("Games", &["a"]);
    let a = root.join("a");
    cli.ok(&[&"tag", &a, &"no-net", &"no-share"]);
    plant(&root, |tags| tags.entries[1].tags.push("odd".into()));
    let held = cli.play(&root);
    cli.refused(&[&"untag", &a, &"odd"], "running");
    drop(held);
    cli.ok(&[&"untag", &a, &"odd"]);
    let file = cli.tmp.at("config/crcr/access.toml");
    fs::write(&file, "broken").unwrap();
    cli.refused(&[&"untag", &a], "access_invalid");
    cli.refused(&[&"untag", &a, &"allow-path"], "access_invalid");
    cli.ok(&[&"untag", &a, &"no-net"]);
    assert_eq!(names(&root, "a"), ["no-share"]);
    assert_eq!(fs::read(&file).unwrap(), b"broken");
}

#[test]
fn grants_without_an_entry() {
    let cli = Cli::new("untag-grant");
    let root = cli.sandbox("Games", &["a"]);
    let a = root.join("a");
    let music = cli.tmp.at("home/Music");
    cli.ok(&[&"allow", &a, &music]);
    plant(&root, |tags| drop(tags.entries.pop()));
    cli.ok(&[&"untag", &a]);
    assert!(cli.access().is_empty());
    // The sandbox itself is gone.
    cli.ok(&[&"allow", &a, &music]);
    fs::rename(&root, cli.tmp.at("home/Moved")).unwrap();
    cli.ok(&[&"untag", &a]);
    assert!(cli.access().is_empty());
    cli.refused(&[&"untag", &a], "not_in_sandbox");
}

#[test]
fn a_moved_folder_keeps_its_grant() {
    let cli = Cli::new("untag-moved");
    let root = cli.sandbox("Games", &["a"]);
    let (a, b) = (root.join("a"), root.join("b"));
    let music = cli.tmp.at("home/Music");
    cli.ok(&[&"allow", &a, &music]);
    fs::rename(&a, &b).unwrap();
    cli.ok(&[&"move-tags", &a, &b]);
    fs::create_dir(&a).unwrap();
    // The grant at the old path belongs to `b`.
    let args = cli.refused(&[&"untag", &a], "access_exists");
    assert_eq!(args["folder"], b.to_str().unwrap());
    let args = cli.refused(&[&"allow", &a, &music], "access_exists");
    assert_eq!(args["folder"], b.to_str().unwrap());
    cli.ok(&[&"untag", &b]);
    assert!(cli.access().is_empty());
}

#[test]
fn a_copy_leaves_the_original_alone() {
    let cli = Cli::new("untag-copy");
    let root = cli.sandbox("Games", &["a"]);
    cli.ok(&[&"allow", &root.join("a"), &cli.tmp.at("home/Music")]);
    let copy = cli.tmp.folder("home/Copy");
    fs::create_dir(copy.join("a")).unwrap();
    chmod(&cli.tmp.folder("home/Copy/.crcr"), 0o700);
    let file = ".crcr/tags.toml";
    fs::copy(root.join(file), copy.join(file)).unwrap();
    cli.ok(&[&"untag", &copy.join("a")]);
    assert_eq!(cli.access().len(), 1);
    assert_eq!(
        (tags(&copy).entries.len(), tags(&root).entries.len()),
        (1, 2)
    );
}

#[test]
fn a_stop_between_the_writes_leaves_less_access() {
    let cli = Cli::new("untag-stop");
    let root = cli.sandbox("Games", &["a"]);
    let a = root.join("a");
    cli.ok(&[&"tag", &a, &"no-net"]);
    cli.ok(&[&"allow", &a, &cli.tmp.at("home/Music")]);
    chmod(&root.join(".crcr"), 0o500);
    assert_eq!(cli.run(&[&"untag", &a]).code, 5);
    assert!(cli.access().is_empty());
    assert_eq!(names(&root, "a"), ["no-net"]);
    chmod(&root.join(".crcr"), 0o700);
    cli.ok(&[&"untag", &a]);
    assert!(names(&root, "a").is_empty());
}

#[test]
fn access_is_not_taken_from_a_running_program() {
    let cli = Cli::new("untag-running");
    let root = cli.sandbox("Games", &["a"]);
    let a = root.join("a");
    cli.ok(&[&"tag", &a, &"no-share", &"no-net"]);
    cli.ok(&[&"allow", &a, &cli.tmp.at("home/Music")]);
    let _held = cli.play(&root);
    cli.refused(&[&"untag", &a, &"allow-path"], "running");
    let (code, lines) = cli.json(&[&"untag", &a, &"no-net"]);
    assert_eq!((code, warned(&lines)), (0, vec!["applies_next"]));
}
