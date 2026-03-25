//! A link inside a sandbox never chooses a target.

use super::*;

/// `home/Box` is a sandbox whose `result` and `deep/result` are planted links to `home/Other`.
fn planted(name: &str) -> (Tmp, Host) {
    let tmp = Tmp::new("policy-tests", name);
    let host = tmp.host();
    tmp.folder("home/Box/.crcr");
    tmp.folder("home/Box/deep");
    tmp.folder("home/Other/sub");
    tmp.link(tmp.at("home/Other"), "home/Box/result");
    tmp.link("../../Other", "home/Box/deep/result");
    tmp.link("Box/result", "home/first");
    (tmp, host)
}

#[track_caller]
fn refused(tmp: &Tmp, result: Result<PathBuf>, code: &str, link: &str) {
    let error = result.unwrap_err();
    assert_eq!(error.code, code);
    let link = encode_path(&tmp.at(link));
    let reason = format!("a link inside a sandbox leads there: {link}");
    assert_eq!(arg(&error, "reason"), reason);
}

#[test]
fn a_planted_link_is_refused() {
    let (tmp, host) = planted("planted");
    for purpose in [Purpose::TakeOut, Purpose::Read, Purpose::Write] {
        for (path, link) in [
            ("home/Box/result", "home/Box/result"),
            ("home/Box/result/sub", "home/Box/result"),
            ("home/Box/deep/result", "home/Box/deep/result"),
            ("home/first/sub", "home/Box/result"),
        ] {
            let done = go(&tmp.at(path), purpose, None, &host);
            refused(&tmp, done, "target_forbidden", link);
        }
    }
}

#[test]
fn a_planted_link_makes_no_root() {
    let (tmp, host) = planted("planted-init");
    for path in ["home/Box/result", "home/Box/result/new", "home/first/new"] {
        let done = go(&tmp.at(path), Purpose::SandboxRoot, None, &host);
        refused(&tmp, done, "bad_place", "home/Box/result");
    }
}

#[test]
fn a_root_without_its_marker_counts() {
    let tmp = Tmp::new("policy-tests", "planted-known");
    let mut host = tmp.host();
    let root = tmp.folder("home/Box");
    tmp.folder("home/Other");
    tmp.link("../Other", "home/Box/result");
    let path = tmp.at("home/Box/result");
    let done = go(&path, Purpose::TakeOut, Some(&root), &host);
    refused(&tmp, done, "target_forbidden", "home/Box/result");
    host.roots = vec![root];
    let done = go(&path, Purpose::TakeOut, None, &host);
    refused(&tmp, done, "target_forbidden", "home/Box/result");
}

#[test]
fn links_outside_and_dot_dot_still_work() {
    let tmp = Tmp::new("policy-tests", "planted-own");
    let mut host = tmp.host();
    let root = tmp.folder("data/Box");
    tmp.folder("data/Box/.crcr");
    tmp.folder("data/Box/sub");
    tmp.folder("home/Docs");
    tmp.link(&root, "home/Box");
    host.roots = vec![tmp.at("home/Box"), root.clone()];
    let docs = tmp.at("home/Docs");
    for purpose in [Purpose::TakeOut, Purpose::Read, Purpose::Write] {
        // `..` out of the sandbox, typed from inside it.
        let path = tmp.at("data/Box/sub/../../../home/Docs");
        assert_eq!(go(&path, purpose, Some(&root), &host), Ok(docs.clone()));
    }
    let through = tmp.at("home/Box");
    let done = go(&through, Purpose::SandboxRoot, Some(&root), &host);
    assert_eq!(done, Ok(root.clone()));
    tmp.folder("data/plain");
    tmp.link(tmp.at("data/plain"), "home/elsewhere");
    let new = tmp.at("home/elsewhere/new");
    let done = go(&new, Purpose::SandboxRoot, None, &host);
    assert_eq!(done, Ok(tmp.at("data/plain/new")));
}

#[test]
fn a_target_that_changes_is_refused() {
    let tmp = Tmp::new("policy-tests", "changes-target");
    let host = tmp.host();
    tmp.folder("home/a");
    tmp.folder("home/b");
    let link = tmp.link("a", "home/to");
    let done = check_in(&link, Purpose::TakeOut, None, &host, || {
        fs::remove_file(&link).unwrap();
        symlink("b", &link).unwrap();
    });
    assert_eq!(code(done), "io_failed");
}
