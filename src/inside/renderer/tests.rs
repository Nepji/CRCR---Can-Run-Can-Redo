use super::*;
use crate::policy::forbidden::tests::Tmp;

const REASON: Option<&str> = Some("the program does not use the graphics card");

/// One card; the names of nodes are invented.
fn tree(name: &str) -> Tmp {
    let tmp = Tmp::new("inside-renderer", name);
    tmp.folder("cards/226:999");
    tmp.folder("proc/self");
    tmp.file("proc/uptime", "");
    tmp
}

fn process(tmp: &Tmp, pid: u32, name: &str, threads: &[&str]) {
    tmp.file(format!("proc/{pid}/comm"), format!("{name}\n"));
    for (number, thread) in [name].iter().chain(threads).enumerate() {
        let id = pid as usize + number;
        tmp.file(format!("proc/{pid}/task/{id}/comm"), format!("{thread}\n"));
    }
}

fn seen(tmp: &Tmp) -> Option<String> {
    software_in(&tmp.at("proc"), &tmp.at("cards"))
}

#[test]
fn this_computer_is_not_searched() {
    assert_eq!(software(), None);
}

#[test]
fn only_threads_of_the_software_renderer_count() {
    for (threads, expected) in [
        (&["vkcube:disk$0", "llvmpipe-0", "llvmpipe-11"][..], REASON),
        (&["amdgpu_cs:0", "radv:gdrv0", "my-llvmpipe-0"], None),
        (&[], None),
    ] {
        let tmp = tree("threads");
        process(&tmp, 20, "sh", &[]);
        process(&tmp, 30, "game", threads);
        assert_eq!(seen(&tmp).as_deref(), expected, "{threads:?}");
    }
}

#[test]
fn the_helper_does_not_count() {
    let tmp = tree("helper");
    process(&tmp, 20, "Xwayland", &["llvmpipe-0"]);
    assert_eq!(seen(&tmp), None);
}

#[test]
fn without_a_card_the_launch_has_told() {
    let tmp = tree("no-card");
    process(&tmp, 20, "game", &["llvmpipe-0"]);
    std::fs::remove_dir(tmp.at("cards/226:999")).unwrap();
    assert_eq!(seen(&tmp), None);
}

#[test]
fn an_ended_process_is_skipped() {
    let tmp = tree("ended");
    tmp.folder("proc/20");
    tmp.folder("proc/21/task/21");
    process(&tmp, 30, "game", &["llvmpipe-0"]);
    assert_eq!(seen(&tmp).as_deref(), REASON);
}

#[test]
fn countless_threads_end_the_check() {
    let tmp = tree("countless");
    for thread in 0..1000 {
        tmp.file(format!("task/{thread}/comm"), "x\n");
    }
    // 2 million in all: without the time limit this takes many seconds.
    for pid in 1000..3000 {
        tmp.link(tmp.at("task"), format!("proc/{pid}/task"));
    }
    let begin = Instant::now();
    assert_eq!(seen(&tmp), None);
    assert!(
        begin.elapsed() < Duration::from_secs(2),
        "{:?}",
        begin.elapsed()
    );
}
