//! Links on the way to a protected place: closed for `Write` and `SandboxRoot` only.

use super::*;

fn expect(tmp: &Tmp, host: &Host, table: &[(&str, &str)]) {
    let got = table.iter().map(|(path, _)| signs(&tmp.at(path), host));
    let got: Vec<String> = got.collect();
    let got: Vec<_> = table
        .iter()
        .zip(&got)
        .map(|(row, got)| (row.0, &**got))
        .collect();
    assert_eq!(got, table);
}

#[test]
fn middle_link_closes_its_folder() {
    let tmp = Tmp::new("policy-tests", "middle");
    let host = tmp.host();
    tmp.file("far/dot/bashrc", "");
    tmp.link("Docs/dot/bashrc", "home/.bashrc");
    tmp.link(tmp.at("far/dot"), "home/Docs/dot");
    tmp.folder("home/Docs/other");
    tmp.folder("home/Music");
    let table = [
        ("home/Docs", "-3-3"),
        ("far", "3333"),
        ("home/Docs/other", "----"),
        ("home/Music", "----"),
    ];
    expect(&tmp, &host, &table);
}

#[test]
fn middle_link_to_programs_and_settings() {
    let tmp = Tmp::new("policy-tests", "middle-more");
    let mut host = tmp.host();
    tmp.folder("far/tool/bin");
    tmp.link(tmp.at("far/tool"), "home/Docs/cur");
    host.path = Some(tmp.link("home/Docs/cur/bin", "tools").into());
    tmp.folder("far/config");
    tmp.link("Set/m/config", "home/.config");
    tmp.link(tmp.at("far"), "home/Set/m");
    let table = [("home/Docs", "-6-6"), ("home/Set", "-1-1")];
    expect(&tmp, &host, &table);
}

#[test]
fn links_to_the_user_dirs_file() {
    let tmp = Tmp::new("policy-tests", "dirs-link");
    let host = tmp.host();
    tmp.file("far/dirs", "");
    tmp.link("../Docs/dirs", "home/.config/user-dirs.dirs");
    tmp.link("../../far/dirs", "home/Docs/dirs");
    tmp.folder("home/Music");
    let table = [("home/Docs", "-3-3"), ("home/Music", "----")];
    expect(&tmp, &host, &table);
}

#[test]
fn every_link_of_a_chain() {
    let tmp = Tmp::new("policy-tests", "chain");
    let host = tmp.host();
    tmp.file("far/zsh", "");
    tmp.link("A/l", "home/.zsh");
    tmp.link("../B/l", "home/A/l");
    tmp.link(tmp.at("home/C/l"), "home/B/l");
    tmp.link("../../far/zsh", "home/C/l");
    tmp.folder("home/D");
    let table = [
        ("home/A", "-3-3"),
        ("home/B", "-3-3"),
        ("home/C", "-3-3"),
        ("home/D", "----"),
    ];
    expect(&tmp, &host, &table);
}

#[test]
fn location_is_the_real_one() {
    let tmp = Tmp::new("policy-tests", "location");
    let host = tmp.host();
    // `..` after a link leaves the folder the link leads to.
    tmp.folder("one/sub");
    tmp.folder("two/vim");
    tmp.link("Docs/up/../cur/vim", "home/.vim");
    tmp.link("../../one/sub", "home/Docs/up");
    tmp.link("../two", "one/cur");
    // A link above the middle link.
    tmp.file("far/a/rc", "");
    tmp.link("Work/dot/a/rc", "home/.rc");
    tmp.link("../Store", "home/Work/dot");
    tmp.link(tmp.at("far/a"), "home/Store/a");
    tmp.folder("home/Docs/cur");
    let table = [
        ("home/Docs", "-3-3"),
        ("one", "-3-3"),
        ("one/sub", "----"),
        ("home/Docs/cur", "----"),
        ("home/Work", "-3-3"),
        ("home/Store", "-3-3"),
    ];
    expect(&tmp, &host, &table);
}

#[test]
fn loops_close_only_their_links() {
    let tmp = Tmp::new("policy-tests", "loops");
    let host = tmp.host();
    tmp.link(".loop", "home/.loop");
    tmp.link(".config", "home/.config");
    tmp.folder("home/Music");
    expect(&tmp, &host, &[("home/Music", "----")]);
    tmp.link("Docs/l", "home/.prof");
    tmp.link("../.prof", "home/Docs/l");
    let table = [("home/Docs", "-3-3"), ("home/Music", "----")];
    expect(&tmp, &host, &table);
}

#[test]
fn step_back_closes_the_folder() {
    let tmp = Tmp::new("policy-tests", "back");
    let mut host = tmp.host();
    tmp.file("safe/rc", "");
    tmp.folder("home/Docs/sub");
    tmp.folder("home/Docs/other");
    tmp.folder("home/Music");
    tmp.link("Docs/sub/../../../safe/rc", "home/.bashrc");
    // The way back starts behind a link.
    tmp.folder("home/work/sub");
    tmp.link("work/sub", "home/up");
    tmp.link("up/../../../safe/rc", "home/.zshrc");
    tmp.folder("far/work/sub");
    tmp.folder("far/work2/bin");
    tmp.link("work", "far/w");
    host.path = Some(tmp.at("far/w/sub/../../work2/bin").into());
    let table = [
        ("home/Docs", "-3-3"),
        ("home/work", "-3-3"),
        ("far/work", "-6-6"),
        ("home/Docs/sub", "----"),
        ("home/Docs/other", "----"),
        ("home/Music", "----"),
    ];
    expect(&tmp, &host, &table);
}

#[test]
fn step_back_before_a_dead_end() {
    let tmp = Tmp::new("policy-tests", "back-dead");
    let host = tmp.host();
    tmp.folder("home/Docs/sub");
    tmp.folder("home/Work/sub");
    let long = "x".repeat(256);
    tmp.link(format!("Docs/sub/../{long}"), "home/.long");
    tmp.link("Work/sub/../../.loop", "home/.loop");
    let table = [("home/Docs", "-3-3"), ("home/Work", "-3-3")];
    expect(&tmp, &host, &table);
}

#[test]
fn many_links_through_a_linked_home() {
    let tmp = Tmp::new("policy-tests", "many");
    let mut host = tmp.host();
    host.home = Some(tmp.link("home", "alias"));
    tmp.folder("home/End/x");
    tmp.link("Long/1", "home/.long");
    let end = |last: usize| {
        for number in 1..last {
            let path = format!("home/Long/{number}");
            let _ = fs::remove_file(tmp.at(&path));
            tmp.link(format!("{}", number + 1), path);
        }
        tmp.link("../End/x", format!("home/Long/{last}"));
    };
    // With `alias` and `.long` 41 links; the kernel follows 40 of them from the real home.
    end(39);
    let table = [("home/Long", "-3-3"), ("home/End", "3333")];
    expect(&tmp, &host, &table);
    end(79);
    let table = [("home/Long", "-3-3"), ("home/End", "----")];
    expect(&tmp, &host, &table);
}

#[test]
fn long_name_leads_nowhere() {
    let tmp = Tmp::new("policy-tests", "long");
    let host = tmp.host();
    tmp.link(format!("Docs/m/{}", "x".repeat(256)), "home/.long");
    tmp.link(tmp.folder("far"), "home/Docs/m");
    tmp.folder("home/Music");
    let table = [
        ("home/Docs", "-3-3"),
        ("far", "----"),
        ("home/Music", "----"),
    ];
    expect(&tmp, &host, &table);
}
