use super::*;
use crate::store::atomic::tests::{Plant, mode, node, open, temp};
use rustix::fs::FileType;
use std::fs;
use std::os::fd::AsFd;
use std::os::unix::fs::{MetadataExt, symlink};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The example of ADR 3.1, word for word.
const EXAMPLE: &str = r#"schema = 1
[tags.quiet]                      # custom tag; limits only; [] is a plain label
limits = ["no-net", "no-share"]
[tags.checked]
limits = []
[[entry]]                         # the root is always listed, path "."
id = "5b0c6f0e9d3a4c718e2f6a1b0c9d8e7f"
path = "."
ino = "256"
btime = "1798370501.120394857"
fsid = "9f3a1c5277e0b412"
tags = []
engine-windows = "wine"           # optional: "wine", "proton" or "proton:<folder name>"
[[entry]]
id = "c41d9a7be0524f6f8a3b5c6d7e8f9012"
path = "Old/100%25 games"
ino = "81724"
btime = "1798371113.004511200"
fsid = "9f3a1c5277e0b412"
tags = ["no-net", "checked"]
"#;

fn root(name: &str) -> (PathBuf, fs::File) {
    let dir = temp(name);
    fs::create_dir(dir.join(".crcr")).unwrap();
    mode(&dir.join(".crcr"), 0o700);
    let file = open(&dir);
    (dir, file)
}

fn put(dir: &Path, bytes: &[u8]) {
    let file = dir.join(".crcr/tags.toml");
    fs::write(&file, bytes).unwrap();
    mode(&file, 0o600);
}

fn code(root: &fs::File) -> (&'static str, String) {
    let error = load(root.as_fd()).unwrap_err();
    assert_eq!(error.kind, Kind::Refused);
    let problem = error.args.iter().find(|(name, _)| *name == "problem");
    (error.code, problem.map(|p| p.1.clone()).unwrap_or_default())
}

#[test]
fn loads_the_example_and_saves_it() {
    let (dir, root) = root("tags-example");
    put(&dir, EXAMPLE.as_bytes());
    let tags = load(root.as_fd()).unwrap();
    assert_eq!(tags.schema, 1);
    assert_eq!(tags.tags["quiet"].limits, [Limit::NoNet, Limit::NoShare]);
    assert_eq!(tags.tags["checked"].limits, []);
    assert_eq!(tags.entries.len(), 2);
    assert_eq!(tags.entries[0].path, ".");
    assert_eq!(tags.entries[0].engine_windows.as_deref(), Some("wine"));
    let second = &tags.entries[1];
    assert_eq!(second.id, "c41d9a7be0524f6f8a3b5c6d7e8f9012");
    assert_eq!(second.path, "Old/100%25 games");
    assert_eq!(second.ino, "81724");
    assert_eq!(second.btime, "1798371113.004511200");
    assert_eq!(second.fsid, "9f3a1c5277e0b412");
    assert_eq!(second.tags, ["no-net", "checked"]);
    assert_eq!(second.engine_windows, None);
    let folder = fs::metadata(dir.join(".crcr")).unwrap().ino();
    save(root.as_fd(), &tags).unwrap();
    assert_eq!(load(root.as_fd()).unwrap(), tags);
    assert_eq!(fs::metadata(dir.join(".crcr")).unwrap().ino(), folder);
}

#[test]
fn hostile_folder() {
    let missing = temp("tags-nofolder");
    assert_eq!(code(&open(&missing)).0, "tags_missing");
    let real = root("tags-realfolder").0;
    put(&real, EXAMPLE.as_bytes());
    let plant: [(&str, Plant); 4] = [
        ("file", &|p| fs::write(p, "").unwrap()),
        ("link", &|p| symlink(real.join(".crcr"), p).unwrap()),
        ("dangling", &|p| symlink("nowhere", p).unwrap()),
        ("fifo", &|p| node(p, FileType::Fifo)),
    ];
    for (name, plant) in plant {
        let dir = temp(&format!("tags-folder-{name}"));
        plant(&dir.join(".crcr"));
        let (code, problem) = code(&open(&dir));
        assert_eq!(code, "tags_invalid", "{name}");
        assert_eq!(problem, ".crcr is not a real folder", "{name}");
    }
}

#[test]
fn hostile_file() {
    let (dir, root_fd) = root("tags-nofile");
    assert_eq!(code(&root_fd).0, "tags_missing");
    drop((dir, root_fd));
    let real = root("tags-realfile").0;
    put(&real, EXAMPLE.as_bytes());
    let plant: [(&str, Plant); 5] = [
        ("link", &|p| {
            symlink(real.join(".crcr/tags.toml"), p).unwrap()
        }),
        ("dangling", &|p| symlink("nowhere", p).unwrap()),
        ("folder", &|p| fs::create_dir(p).unwrap()),
        ("fifo", &|p| node(p, FileType::Fifo)),
        ("socket", &|p| node(p, FileType::Socket)),
    ];
    for (name, plant) in plant {
        let (dir, root) = root(&format!("tags-file-{name}"));
        plant(&dir.join(".crcr/tags.toml"));
        let start = Instant::now();
        let (code, problem) = code(&root);
        assert!(start.elapsed() < Duration::from_secs(1), "{name}");
        assert_eq!(code, "tags_invalid", "{name}");
        assert_eq!(problem, "tags.toml is not an ordinary file", "{name}");
    }
}

#[test]
fn modes() {
    let (dir, root) = root("tags-modes");
    put(&dir, EXAMPLE.as_bytes());
    let (folder, file) = (dir.join(".crcr"), dir.join(".crcr/tags.toml"));
    mode(&folder, 0o755);
    mode(&file, 0o644);
    load(root.as_fd()).unwrap();
    for bad in [0o620, 0o602] {
        mode(&file, bad);
        assert_eq!(code(&root).1, "tags.toml is writable by others");
    }
    mode(&file, 0o600);
    for bad in [0o720, 0o702] {
        mode(&folder, bad);
        assert_eq!(code(&root).1, ".crcr is writable by others");
        assert_eq!(code(&root).0, "tags_invalid");
    }
}

#[test]
fn foreign_owner() {
    use crate::store::atomic::owned;
    assert_eq!(owned(1000, 0o100600, 1000, "tags.toml"), Ok(()));
    assert_eq!(
        owned(1001, 0o100600, 1000, "tags.toml"),
        Err("tags.toml belongs to another user".to_string())
    );
}

#[test]
fn size_and_encoding() {
    let (dir, root) = root("tags-size");
    let mut text = EXAMPLE.to_string();
    text += "#";
    text += &"x".repeat((1 << 20) - text.len());
    put(&dir, text.as_bytes());
    load(root.as_fd()).unwrap();
    text += "x";
    put(&dir, text.as_bytes());
    assert_eq!(code(&root), ("tags_invalid", "larger than 1 MiB".into()));
    put(&dir, b"schema = 1\n#\xff\n");
    assert_eq!(code(&root), ("tags_invalid", "not UTF-8".into()));
    put(&dir, b"");
    assert_eq!(code(&root), ("tags_invalid", "schema is missing".into()));
}

#[test]
fn bad_toml() {
    let (dir, root) = root("tags-toml");
    let change = |from: &str, to: &str| {
        assert!(EXAMPLE.contains(from), "{from}");
        EXAMPLE.replacen(from, to, 1)
    };
    let cases = [
        change("schema = 1", "schema = 1\nschema = 1"),
        change("[tags.checked]", "[tags.quiet]"),
        change("path = \".\"", "path = \".\"\npath = \".\""),
        change("schema = 1", "schema = 1\nextra = 1"),
        change("limits = []", "limits = []\nextra = 1"),
        change("tags = []", "tags = []\nextra = 1"),
        change("ino = \"256\"", "ino = 256"),
        change("tags = []\n", ""),
        format!(
            "schema = 1\nx = {}{}",
            "[".repeat(100_000),
            "]".repeat(100_000)
        ),
        format!("schema = 1\n{}a = 1", "a.".repeat(100_000)),
        format!("schema = 1\n[{}a]", "a.".repeat(100_000)),
    ];
    for text in cases {
        put(&dir, text.as_bytes());
        assert_eq!(code(&root).0, "tags_invalid", "{:.300}", text);
    }
}

#[test]
fn schema_comes_first() {
    let (dir, root) = root("tags-schema");
    for (schema, want) in [
        ("", "schema is missing"),
        ("schema = \"1\"", "schema is missing"),
        ("schema = 0", "schema 0 is not supported"),
        ("schema = 2", "schema 2 is not supported"),
        ("schema = -1", "schema -1 is not supported"),
        ("schema = 2\nnewer_key = true", "schema 2 is not supported"),
    ] {
        put(&dir, EXAMPLE.replacen("schema = 1", schema, 1).as_bytes());
        assert_eq!(code(&root), ("tags_invalid", want.into()), "{schema}");
    }
}

fn example() -> Tags {
    toml::from_str(EXAMPLE).unwrap()
}

/// Loads the example after one change of its text form.
fn loads(dir: &Path, root: &fs::File, edit: impl FnOnce(&mut Tags)) -> bool {
    let mut tags = example();
    edit(&mut tags);
    put(dir, toml::to_string(&tags).unwrap().as_bytes());
    match load(root.as_fd()) {
        Ok(read) => read == tags,
        Err(error) => {
            assert_eq!(error.code, "tags_invalid");
            false
        }
    }
}

#[test]
fn paths() {
    let (dir, root) = root("tags-paths");
    let ok = |edit: &dyn Fn(&mut Tags)| loads(&dir, &root, edit);
    for bad in [
        "a/../b", "./a", "/a", "a/", "a//b", "", "..", "%41", "%0a", "%", "%00", ".",
    ] {
        assert!(!ok(&|t| t.entries[1].path = bad.into()), "{bad}");
    }
    for good in ["Old/100%25 games", "%FFa", "Ігри", "..a"] {
        assert!(ok(&|t| t.entries[1].path = good.into()), "{good}");
    }
    assert!(!ok(&|t| t.entries[0].path = "a".into()));
    assert!(!ok(&|t| {
        t.entries.push(t.entries[1].clone());
        t.entries[2].id = "1".repeat(32);
    }));
}

#[test]
fn identity_fields() {
    let (dir, root) = root("tags-identity");
    let ok = |edit: &dyn Fn(&mut Tags)| loads(&dir, &root, edit);
    let id = example().entries[0].id.clone();
    for bad in [&"a".repeat(31), &"A".repeat(32), &id] {
        assert!(!ok(&|t| t.entries[1].id = bad.clone()), "{bad}");
    }
    for bad in ["+1", "01", "18446744073709551616", ""] {
        assert!(!ok(&|t| t.entries[1].ino = bad.into()), "{bad}");
    }
    for bad in [
        "1.00000000",
        "1",
        "01.000000000",
        "1.+00000000",
        "-0.000000000",
    ] {
        assert!(!ok(&|t| t.entries[1].btime = bad.into()), "{bad}");
    }
    for bad in [&"a".repeat(15), &"A".repeat(16)] {
        assert!(!ok(&|t| t.entries[1].fsid = bad.clone()), "{bad}");
    }
    assert!(ok(&|t| {
        t.entries[1].fsid = String::new();
        t.entries[1].ino = u64::MAX.to_string();
        t.entries[1].btime = "-5.000000001".into();
    }));
}

#[test]
fn definitions_and_engines() {
    let (dir, root) = root("tags-names");
    let ok = |edit: &dyn Fn(&mut Tags)| loads(&dir, &root, edit);
    let define = |t: &mut Tags, name: &str| {
        t.tags.insert(name.into(), Definition { limits: vec![] });
    };
    for bad in ["no-x", "allow-x", "A", "-a", "", "a_b", &"a".repeat(33)] {
        assert!(!ok(&|t| define(t, bad)), "{bad}");
    }
    assert!(ok(&|t| define(t, &"a".repeat(32))));
    for bad in ["allow-path", "checked"] {
        let text = EXAMPLE.replacen("limits = []", &format!("limits = [\"{bad}\"]"), 1);
        put(&dir, text.as_bytes());
        assert_eq!(code(&root).0, "tags_invalid", "{bad}");
    }
    for bad in ["proton:", "proton:a/b", "steam", ""] {
        assert!(
            !ok(&|t| t.entries[0].engine_windows = Some(bad.into())),
            "{bad}"
        );
    }
    for good in ["wine", "proton", "proton:Proton - Experimental"] {
        assert!(
            ok(&|t| t.entries[0].engine_windows = Some(good.into())),
            "{good}"
        );
    }
}

#[test]
fn what_the_rules_judge_later_still_loads() {
    let (dir, root) = root("tags-later");
    assert!(loads(&dir, &root, |t| {
        t.entries[1].path = "no/such/folder".into();
        t.entries[1].ino = "1".into();
        t.entries[1].tags = vec!["foo".into(), "Not A Name".into()];
    }));
}

#[test]
fn nested_crcr_is_ignored() {
    let (dir, root) = root("tags-nested");
    put(&dir, EXAMPLE.as_bytes());
    for (name, content) in [
        ("valid", Some(EXAMPLE)),
        ("invalid", Some("x")),
        ("empty", None),
    ] {
        let nested = dir.join(name).join(".crcr");
        fs::create_dir_all(&nested).unwrap();
        if let Some(content) = content {
            fs::write(nested.join("tags.toml"), content).unwrap();
        }
    }
    let mut tags = load(root.as_fd()).unwrap();
    assert_eq!(tags, example());
    tags.entries.pop();
    save(root.as_fd(), &tags).unwrap();
    assert_eq!(load(root.as_fd()).unwrap(), tags);
    let read = |name: &str| fs::read_to_string(dir.join(name).join(".crcr/tags.toml"));
    assert_eq!(read("valid").unwrap(), EXAMPLE);
    assert_eq!(read("invalid").unwrap(), "x");
    assert!(read("empty").is_err());
}

#[test]
fn save_refuses_and_writes_nothing() {
    let (dir, root) = root("tags-save");
    put(&dir, EXAMPLE.as_bytes());
    let mut invalid = example();
    invalid.entries[1].path = "..".into();
    let mut newer = example();
    newer.schema = 2;
    let mut large = example();
    large.entries[1].tags = vec!["x".repeat(1 << 20)];
    for tags in [invalid, newer, large] {
        assert_eq!(save(root.as_fd(), &tags).unwrap_err().code, "tags_invalid");
        assert_eq!(
            fs::read_to_string(dir.join(".crcr/tags.toml")).unwrap(),
            EXAMPLE
        );
    }
    let bare = temp("tags-save-bare");
    let error = save(open(&bare).as_fd(), &example()).unwrap_err();
    assert_eq!(error.code, "tags_missing");
    assert!(!bare.join(".crcr").exists());
}

#[test]
fn problem_is_cut() {
    let (dir, root) = root("tags-long");
    put(
        &dir,
        format!("schema = 1\n{} = 1", "k".repeat(10_000)).as_bytes(),
    );
    let (code, problem) = code(&root);
    assert_eq!(code, "tags_invalid");
    assert!(problem.chars().count() <= 200 && !problem.is_empty());
    let shown = load(root.as_fd()).unwrap_err().args[0].1.clone();
    assert_eq!(shown, crate::names::encode_path(&dir));
}
