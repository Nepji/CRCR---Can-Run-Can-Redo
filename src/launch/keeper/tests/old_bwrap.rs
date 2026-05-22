//! A `bwrap` that `run` refuses. An outer one puts a file of the test user in its place, as root's.
use super::*;
use crate::launch::protocol::Note;

/// What the keeper says about `file` when `bwrap` answers `version`, and what `bwrap` was asked.
fn refused(world: &World, file: &Path, version: &str, mode: u32) -> (Note, u8, String) {
    let (fake, log) = (world.at("bwrap"), world.at("asked"));
    let script = format!(
        "#!/bin/sh\necho \"$@\" >> '{}'\necho bubblewrap {version}\n",
        log.display()
    );
    let write = r#"printf %s "$1" > "$0""#;
    let done = Command::new("/bin/sh")
        .args(["-c", write])
        .arg(&fake)
        .arg(script)
        .status();
    assert!(done.unwrap().success());
    fs::set_permissions(&fake, Permissions::from_mode(mode)).unwrap();

    let inner = world.command();
    let mut outer = Command::new("/usr/bin/bwrap");
    outer
        .env_clear()
        .envs(
            inner
                .get_envs()
                .filter_map(|(name, value)| Some((name, value?))),
        )
        .args(["--unshare-user", "--uid", "0", "--gid", "0"])
        .args(["--dev-bind", "/", "/", "--ro-bind"])
        .arg(&fake)
        .args(["/usr/bin/bwrap", "--"])
        .arg(inner.get_program());
    let channel = world.start_with(outer, file);
    loop {
        match answer(&channel) {
            FromKeeper::Refused { note, exit } => {
                return (note, exit, fs::read_to_string(&log).unwrap_or_default());
            }
            FromKeeper::Warning { .. } => {}
            other => panic!("{other:?}"),
        }
    }
}

fn reason(note: &Note) -> &str {
    assert_eq!(note.code, "no_system", "{note:?}");
    &note.args["reason"]
}

#[test]
#[ignore = "needs a real bwrap; run outside any other sandbox"]
fn a_setuid_bwrap_is_refused_before_anything_starts() {
    let world = World::new("setuid");
    let file = world.program("home/Box/run.sh");
    let (note, exit, asked) = refused(&world, &file, "0.12.0", 0o4755);
    assert_eq!(reason(&note), "bwrap is setuid or setgid");
    assert_eq!((exit, asked.as_str()), (125, ""));
    world.clean();
}

#[test]
#[ignore = "needs a real bwrap; run outside any other sandbox"]
fn an_old_bwrap_is_refused_before_anything_starts() {
    let world = World::new("old");
    let file = world.program("home/Box/run.sh");
    let (note, exit, asked) = refused(&world, &file, "0.11.9", 0o755);
    assert_eq!(reason(&note), "bwrap 0.11.9 is older than 0.12.0");
    assert_eq!((exit, asked.as_str()), (125, "--version\n"));
    let mut left = world.runtime().read_dir().unwrap();
    assert!(left.all(|entry| !entry.unwrap().path().is_dir()));
    world.clean();
}

/// Control for the two above: the same trick with a good version gets further.
#[test]
#[ignore = "needs a real bwrap; run outside any other sandbox"]
fn a_new_enough_bwrap_passes_the_check() {
    let world = World::new("new");
    let file = world.program("home/Box/run.sh");
    world.crcr(&["tag", "@home/Box", "no-net"]);
    let (note, exit, asked) = refused(&world, &file, "0.12.0", 0o755);
    let bwrap = note.args.get("reason").is_some_and(|r| r.contains("bwrap"));
    assert!(note.code != "no_system" || !bwrap, "{note:?}");
    assert_eq!((exit, asked.as_str()), (125, "--version\n"), "{note:?}");
    world.clean();
}
