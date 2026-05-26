use super::*;

fn codes(check: &Check) -> Vec<&str> {
    check.lost.iter().map(|warning| warning.code).collect()
}

fn proton(prepared: bool) -> (String, bool) {
    ("P".into(), prepared)
}

#[test]
fn what_a_launch_would_do() {
    let lines = players(true, &[proton(true)], true);
    assert!(lines.iter().all(|line| line.state == State::Ok));
    assert!(
        lines
            .iter()
            .all(|line| line.detail.as_deref() == Some(FOUND))
    );

    let lines = players(false, &[proton(true)], true);
    assert_eq!(codes(&lines[0]), ["lost_wine"]);

    let lines = players(true, &[proton(false)], true);
    assert_eq!(codes(&lines[1]), ["lost_proton"]);
    assert!(lines[1].detail.as_ref().unwrap().contains("not prepared"));

    let lines = players(true, &[proton(true), proton(false)], true);
    assert_eq!((lines[1].state, lines[1].lost.len()), (State::Warning, 0));
    assert!(lines[1].detail.as_ref().unwrap().contains("must name one"));

    let lines = players(true, &[proton(true)], false);
    assert_eq!(lines[1].fix[0].args[0].1, "python3");
    assert!(players(true, &[], true)[1].fix.is_empty());

    for (protons, python) in [
        (vec![], true),
        (vec![proton(false)], true),
        (vec![proton(true)], false),
    ] {
        for line in players(false, &protons, python) {
            assert_eq!(codes(&line), ["lost_engines"], "{line:?}");
        }
    }
}

#[test]
fn what_steam_has_prepared() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(format!("target/doctor-tests/proton-{}", std::process::id()));
    fs::create_dir_all(base.join("files")).unwrap();
    assert!(!prepared(&base));
    fs::create_dir_all(base.join("files/share/default_pfx")).unwrap();
    assert!(prepared(&base));
    fs::write(base.join("steampipe_fixups.json"), "{}").unwrap();
    assert!(!prepared(&base));
    let at = fs::metadata(base.join("steampipe_fixups.json"))
        .unwrap()
        .mtime();
    fs::write(
        base.join("files/steampipe_fixups_mtime"),
        format!("{at}.5\n"),
    )
    .unwrap();
    assert!(prepared(&base));
    fs::remove_dir_all(&base).unwrap();
}
