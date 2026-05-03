//! Processes, as `/proc` shows them.
use rustix::process::{Pid, Signal, kill_process};
use std::fs;
use std::path::Path;
use std::thread::sleep;
use std::time::{Duration, Instant};

#[track_caller]
pub fn until(seconds: u64, what: &str, mut there: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(seconds);
    while !there() {
        assert!(Instant::now() < end, "not within {seconds} s: {what}");
        sleep(Duration::from_millis(2));
    }
}

pub fn kill(pid: i32, signal: Signal) {
    kill_process(Pid::from_raw(pid).unwrap(), signal).unwrap();
}

/// None if it is gone or is not ours to read.
pub(super) fn proc(pid: i32, file: &str) -> Option<String> {
    let text = fs::read(format!("/proc/{pid}/{file}")).ok()?;
    Some(String::from_utf8_lossy(&text).into_owned())
}

pub fn children(pid: i32) -> Vec<i32> {
    let list = proc(pid, &format!("task/{pid}/children")).unwrap_or_default();
    list.split_whitespace()
        .map(|pid| pid.parse().unwrap())
        .collect()
}

pub fn below(pid: i32) -> Vec<i32> {
    let mut all = children(pid);
    let deeper: Vec<i32> = all.iter().flat_map(|&pid| below(pid)).collect();
    all.extend(deeper);
    all
}

/// Every process with its arguments; one that is ending has none.
pub(super) fn processes() -> Vec<(i32, Vec<String>)> {
    let all = Path::new("/proc").read_dir().unwrap().flatten();
    all.filter_map(|entry| {
        let pid = entry.file_name().to_str()?.parse().ok()?;
        let line = proc(pid, "cmdline")?;
        Some((pid, line.split('\0').map(String::from).collect()))
    })
    .collect()
}

/// Processes 1 of all sandboxes, those of others too, as they do not show whose they are.
pub fn supervisors() -> Vec<i32> {
    let mut all = processes();
    // A child looks the same until it becomes its program, but it has another number inside.
    let first = |pid| {
        let status = proc(pid, "status").unwrap_or_default();
        let inside = status.lines().find(|line| line.starts_with("NSpid:"));
        inside.is_some_and(|line| line.split_whitespace().last() == Some("1"))
    };
    all.retain(|(pid, args)| args[0] == "/run/crcr" && first(*pid));
    all.into_iter().map(|(pid, _)| pid).collect()
}

#[track_caller]
pub fn one_sandbox_at_most() {
    let all = supervisors();
    assert!(all.len() < 2, "two sandboxes at once: {all:?}");
}

/// The private Xwayland servers of a keeper, without the copies that a server forks for a moment.
pub fn xwaylands(keeper: i32) -> Vec<i32> {
    let mut all = below(keeper);
    all.retain(|&pid| proc(pid, "comm").is_some_and(|name| name == "Xwayland\n"));
    let copies: Vec<i32> = all.iter().flat_map(|&pid| children(pid)).collect();
    all.retain(|pid| !copies.contains(pid));
    all
}
