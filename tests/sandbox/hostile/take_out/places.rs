//! The hidden homes and the destinations.

use super::*;

const HOME: &str = "home/Box/.crcr/units/5b0c6f0e9d3a4c718e2f6a1b0c9d8e7f/home";
const OLD: &str = "home/Box/.crcr/units/c41d9a7be0524f6f8a3b5c6d7e8f9012/home";
const PROTON: &str =
    "home/Box/.crcr/units/5b0c6f0e9d3a4c718e2f6a1b0c9d8e7f/proton/pfx/drive_c/users/steamuser";

#[test]
#[ignore]
fn unit_home() {
    let tmp = Tmp::new("home");
    let to = "@home/Docs";
    let gone = ["--home", "@home/Box", "save", "--to", to];
    tmp.refuses(
        &gone,
        3,
        "not_found",
        "units/5b0c6f0e9d3a4c718e2f6a1b0c9d8e7f/home",
    );
    tmp.file(&format!("{HOME}/save"), "root");
    tmp.file(&format!("{OLD}/save"), "old");
    tmp.file(&format!("{HOME}/.local/share/x/save.dat"), "deep");
    tmp.file(&format!("{HOME}/.bashrc"), "rc");
    fs::create_dir(tmp.at("home/Box/Old/sub")).unwrap();
    symlink(tmp.at("home/Box"), tmp.at("home/short")).unwrap();
    for (folder, text) in [
        ("@home/Box", "root"),
        ("@home/short", "root"),
        ("@home/Box/Old", "old"),
        ("@home/Box/Old/sub", "old"),
    ] {
        tmp.copies(&["--home", folder, "save", "--to", to]);
        assert_eq!(tmp.got("save"), text, "{folder}");
        tmp.clear();
    }
    tmp.copies(&["--home", "@home/Box", ".local/share/x/save.dat", "--to", to]);
    assert_eq!(tmp.got("save.dat"), "deep");
    tmp.clear();
    let home = |file: &str, words: &str| {
        tmp.refuses(
            &["--home", "@home/Box", file, "--to", to],
            3,
            "out_refused",
            words,
        );
    };
    home(".bashrc", "its name starts with a dot");
    home("../../../tags.toml", "leads out of the folder");
    home("../home/save", "leads out of the folder");
    let absolute = format!("@{HOME}/save");
    home(&absolute, "leads out of the folder");

    tmp.file("home/Box/file", "x");
    let file = ["--home", "@home/Box/file", "save", "--to", to];
    tmp.refuses(&file, 3, "not_a_folder", "");
    // A planted link leads nowhere, to another unit's home too.
    symlink(tmp.at("home/Box/Old"), tmp.at("home/Box/planted")).unwrap();
    let planted = ["--home", "@home/Box/planted", "save", "--to", to];
    tmp.refuses(&planted, 3, "out_refused", "a link is on the way");

    fs::rename(tmp.at(HOME), tmp.at("home/Box/kept")).unwrap();
    symlink(tmp.at("outside"), tmp.at(HOME)).unwrap();
    let linked = ["--home", "@home/Box", "secret", "--to", to];
    tmp.refuses(&linked, 5, "io_failed", "");

    let tags = tmp.at("home/Box/.crcr/tags.toml");
    let text = fs::read_to_string(&tags).unwrap();
    fs::write(&tags, text.replacen("tags = []", "tags = [\"nope\"]", 1)).unwrap();
    tmp.refuses(&linked, 3, "unknown_tag", "");
    tmp.done();
}

#[test]
#[ignore]
fn proton_home() {
    let tmp = Tmp::new("proton");
    let to = "@home/Docs";
    let wine = "home/Box/.crcr/units/5b0c6f0e9d3a4c718e2f6a1b0c9d8e7f/wine/drive_c";
    fs::create_dir_all(tmp.at(wine)).unwrap();
    let args = ["--proton-home", "@home/Box", "Saved/save", "--to", to];
    tmp.refuses(&args, 3, "not_found", "drive_c/users/steamuser");
    tmp.file(&format!("{PROTON}/Saved/save"), "proton");
    tmp.copies(&args);
    assert_eq!(tmp.got("save"), "proton");
    tmp.clear();
    symlink(tmp.at("outside"), tmp.at(PROTON).join("My Documents")).unwrap();
    let linked = [
        "--proton-home",
        "@home/Box",
        "My Documents/secret",
        "--to",
        to,
    ];
    tmp.refuses(&linked, 3, "out_refused", "a link is on the way");
    tmp.done();
}

#[test]
#[ignore]
fn destinations() {
    let tmp = Tmp::new("destinations");
    tmp.file("home/Box/a", "a");
    for folder in [
        "home/.ssh",
        "home/.config/autostart",
        "home/Desktop",
        "home/bin",
    ] {
        fs::create_dir_all(tmp.at(folder)).unwrap();
    }
    symlink(tmp.at("home/.ssh"), tmp.at("home/Docs/ssh")).unwrap();
    tmp.file("home/plain", "x");
    for to in [
        "@home",
        "@home/.ssh",
        "@home/.config/autostart",
        "@home/Docs/ssh",
        "@home/Box/Old",
        "/etc",
    ] {
        tmp.refuses(&["@home/Box/a", "--to", to], 3, "target_forbidden", "");
    }
    tmp.refuses(&["@home/Box/a", "--to", "@home/none"], 3, "not_found", "");
    assert!(!tmp.at("home/none").exists());
    tmp.refuses(
        &["@home/Box/a", "--to", "@home/plain"],
        3,
        "not_a_folder",
        "",
    );
    assert!(tmp.listed("home/.ssh").is_empty());
    for to in ["@home/Desktop", "@home/bin"] {
        tmp.copies(&["@home/Box/a", "--to", to]);
    }

    tmp.sandbox("home/Second");
    tmp.file("home/Second/b", "b");
    tmp.copies(&["@home/Box/a", "@home/Second/b", "--to", "@home/Docs"]);
    assert_eq!(tmp.listed("home/Docs"), ["a", "b", "ssh"]);
    for name in ["a", "b", "ssh"] {
        fs::remove_file(tmp.at("home/Docs").join(name)).unwrap();
    }
    let args = ["@home/Box/a", "@home/Second/b", "--to", "@home/Second/Old"];
    tmp.refuses(&args, 3, "target_forbidden", "");
    assert!(tmp.listed("home/Second/Old").is_empty());

    // Around the second sandbox: only the check against that root sees it.
    tmp.sandbox("home/Outer/Second");
    tmp.file("home/Outer/Second/c", "c");
    let args = ["@home/Box/a", "@home/Outer/Second/c", "--to", "@home/Outer"];
    tmp.refuses(&args, 3, "target_forbidden", "it contains a sandbox");
    assert_eq!(tmp.listed("home/Outer"), ["Second"]);

    // A planted link must not choose the destination.
    fs::create_dir(tmp.at("home/Elsewhere")).unwrap();
    symlink(tmp.at("home/Elsewhere"), tmp.at("home/Box/result")).unwrap();
    let args = ["@home/Box/a", "--to", "@home/Box/result"];
    tmp.refuses(
        &args,
        3,
        "target_forbidden",
        "a link inside a sandbox leads there",
    );
    assert!(tmp.listed("home/Elsewhere").is_empty());
    tmp.done();
}
