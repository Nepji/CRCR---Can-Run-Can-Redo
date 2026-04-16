//! A program, or a thief on the host, changes folders that have limits.
use crate::sandbox::world::{PROBE, World};
use rustix::fs::{CWD, RenameFlags, renameat_with};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{scope, sleep};
use std::time::Duration;

#[test]
#[ignore = "needs a real sandbox"]
fn listed_folder_and_its_parents_stay() {
    let world = World::new("pins");
    world.program("home/Box/probe", PROBE);
    for tree in ["home/Box", "home/Docs"] {
        for folder in ["up/mid/listed", "up/mid/other", "up/other", "other", "free"] {
            std::fs::create_dir_all(world.at(tree).join(folder)).unwrap();
        }
    }
    world.ok(&["tag", "@home/Box/up/mid/listed", "no-net"]);
    // Within one folder: between two mounts any rename would fail.
    let ops = |root: &str| {
        [
            "exchange::ROOT/up/mid/listed::ROOT/up/mid/other",
            "exchange::ROOT/up/mid::ROOT/up/other",
            "exchange::ROOT/up::ROOT/other",
            "rename::ROOT/up/mid/listed::ROOT/up/mid/x",
            "rename::ROOT/up/mid::ROOT/up/y",
            "rename::ROOT/up::ROOT/z",
            "rmdir::ROOT/z/y/x",
            "rename::ROOT/free::ROOT/moved",
        ]
        .map(|op| op.replace("ROOT", root))
    };
    // On the host each of them works. An exchange is undone first, as the next one needs the old names.
    let host = ops("@home/Docs");
    for exchange in &host[..3] {
        assert_eq!(world.on_host(&[exchange, exchange]), ["ok", "ok"]);
    }
    let rest: Vec<&str> = host[3..].iter().map(String::as_str).collect();
    assert_eq!(world.on_host(&rest), ["ok"; 5]);

    let inside = ops("/sandbox")
        .map(|op| op.replace("rmdir::/sandbox/z/y/x", "rmdir::/sandbox/up/mid/listed"));
    let inside = world.probe("home/Box/probe", &inside.each_ref().map(String::as_str));
    assert_eq!(inside[..7], ["EBUSY"; 7]);
    assert_eq!(inside[7], "ok");
    assert!(world.exists("home/Box/up/mid/listed") && world.exists("home/Box/moved"));
    world.program("home/Box/up/mid/listed/probe", PROBE);
    world.probe("home/Box/up/mid/listed/probe", &["interfaces"]);
    world.clean();
}

/// Somebody exchanges a public and a hidden folder all the time while the sandbox is built.
#[test]
#[ignore = "needs a real sandbox, about 40 s"]
fn hidden_folder_is_never_shown_while_it_is_swapped() {
    let world = World::new("swap");
    world.write("home/Box/public/file", "open");
    world.write("home/Box/hidden/file", "secret");
    world.shell(
        "home/Box/p",
        "cat public/file hidden/file 2>&1; echo; echo ran",
    );
    assert!(world.ok(&["run", "@home/Box/p"]).out.contains("secret"));
    world.ok(&["tag", "--define", "own", "--in", "@home/Box"]);
    world.ok(&["tag", "@home/Box/public", "own"]);
    world.ok(&["tag", "@home/Box/hidden", "no-share"]);
    let quiet = world.ok(&["run", "@home/Box/p"]).out;
    assert!(
        quiet.contains("open") && !quiet.contains("secret"),
        "{quiet}"
    );

    let (over, swaps) = (AtomicBool::new(false), std::sync::atomic::AtomicU32::new(0));
    let (mut ran, mut refused) = (0, 0);
    scope(|threads| {
        threads.spawn(|| {
            let [public, hidden] = ["public", "hidden"].map(|name| world.at("home/Box").join(name));
            let mut round = 0;
            while !over.load(Ordering::Relaxed) {
                // Right for 0 to 60 ms, so that some launches get past the first look; wrong for 0 to 5 ms.
                sleep(Duration::from_micros(round * 7919 % 60_000));
                for pause in [round * 1301 % 5_000, 0] {
                    renameat_with(CWD, &public, CWD, &hidden, RenameFlags::EXCHANGE).unwrap();
                    sleep(Duration::from_micros(pause));
                }
                swaps.fetch_add(1, Ordering::Relaxed);
                round += 1;
            }
        });
        let end = End(&over);
        for round in 0..200 {
            let run = world.run(&["run", "--json", "@home/Box/p"]);
            assert!(!run.err.contains("secret"), "{round}: shown");
            if run.code() == 0 {
                assert!(run.err.contains("ran\n"), "{round}: {}", run.err);
                ran += 1;
            } else {
                let code = run.json("refused").expect(&run.out)["code"].clone();
                let known = ["tags_lost", "build_failed", "io_failed"];
                assert!(known.contains(&code.as_str().unwrap()), "{}", run.out);
                assert!(!run.err.contains("ran\n"), "{round}");
                refused += 1;
            }
        }
        drop(end);
    });
    let swaps = swaps.into_inner();
    println!("{swaps} swaps, {ran} launches ran, {refused} were refused");
    assert!(ran >= 20 && refused >= 5, "{ran} ran, {refused} refused");
    world.clean();
}

/// Ends the thread also when the test fails.
struct End<'a>(&'a AtomicBool);

impl Drop for End<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}
