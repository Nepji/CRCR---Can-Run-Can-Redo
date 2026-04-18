use crate::cli::tag::tests::{Cli, plant, warned};
use crate::policy::forbidden::tests::chmod;
use serde_json::{Value, json};
use std::fs;

fn roots(cli: &Cli) -> Vec<Value> {
    let before = cli.seen();
    let (code, lines) = cli.json(&[&"status"]);
    assert_eq!(code, 0);
    assert!(before == cli.seen(), "status changed something");
    let last = lines.last().unwrap();
    last["data"]["roots"].as_array().unwrap().clone()
}

#[test]
fn shows_what_applies() {
    let cli = Cli::new("status");
    assert!(cli.idle(&[&"status"]).out.contains("No sandbox"));
    assert!(roots(&cli).is_empty());
    let root = cli.sandbox("Games", &["a%/b"]);
    let (a, b) = (root.join("a%"), root.join("a%/b"));
    cli.ok(&[&"tag", &"--define", &"quiet", &"no-net"]);
    cli.ok(&[&"tag", &a, &"quiet"]);
    cli.ok(&[&"tag", &b, &"no-share"]);
    cli.ok(&[&"allow", &b, &cli.tmp.at("home/Music")]);
    plant(&root, |tags| {
        tags.entries[1].engine_windows = Some("wine".into())
    });
    let quiet = json!({ "name": "no-net", "from": "a%25", "via": "quiet" });
    let own = json!({ "name": "no-share", "from": "a%25/b", "via": null });
    let music = cli.tmp.at("home/Music");
    let access = json!({ "path": music.to_str(), "mode": "ro", "inside": "/access/Music" });
    let want = json!([{ "root": root.to_str(), "problem": null, "units": [
        { "folder": ".", "tags": [], "limits": [], "access": null, "engine": null,
          "running": [], "problem": null },
        { "folder": "a%25", "tags": ["quiet"], "limits": [&quiet], "access": null,
          "engine": "wine", "running": [], "problem": null },
        { "folder": "a%25/b", "tags": ["no-share"], "limits": [&quiet, own], "access": access,
          "engine": "wine", "running": [], "problem": null },
    ]}]);
    assert_eq!(Value::from(roots(&cli)), want);
    let ran = cli.idle(&[&"status", &b]);
    for text in [
        "through the tag 'quiet' on 'a%'",
        "read only",
        "/access/Music",
        "Running: none",
    ] {
        assert!(ran.out.contains(text), "{text}: {}", ran.out);
    }
    cli.refused(&[&"status", &cli.tmp.at("home/Music")], "not_in_sandbox");
}

#[test]
fn one_bad_root_hides_no_other() {
    let cli = Cli::new("status-bad");
    let all = ["Broken", "Dead", "Empty", "Good", "High/Low", "Lost", "Odd"];
    let all = all.map(|name| cli.sandbox(name, &["a"]));
    let [broken, dead, empty, good, low, lost, odd] = &all;
    fs::write(broken.join(".crcr/tags.toml"), "broken").unwrap();
    fs::remove_dir_all(dead).unwrap();
    fs::remove_file(empty.join(".crcr/tags.toml")).unwrap();
    fs::rename(low.join(".crcr"), low.parent().unwrap().join(".crcr")).unwrap();
    cli.ok(&[&"tag", &lost.join("a"), &"no-net"]);
    fs::remove_dir(lost.join("a")).unwrap();
    plant(odd, |tags| tags.entries[0].tags.push("odd".into()));
    cli.ok(&[&"tag", &good.join("a"), &"no-net"]);
    // A folder that cannot be written changes nothing for `status`.
    chmod(&cli.tmp.at("config/crcr"), 0o500);
    let got = roots(&cli);
    chmod(&cli.tmp.at("config/crcr"), 0o700);
    let row = |v: &Value| {
        let units = v["units"].as_array().unwrap().len();
        (v["problem"].as_str().unwrap_or("-").to_string(), units)
    };
    let want = [
        ("tags_invalid", 0),
        ("not_found", 0),
        ("tags_missing", 0),
        ("-", 2),
        ("not_in_sandbox", 0),
        ("tags_lost", 2),
        ("unknown_tag", 1),
    ];
    let got_rows: Vec<_> = got.iter().map(row).collect();
    assert_eq!(got_rows, want.map(|(code, n)| (code.to_string(), n)));
    let unit = &got[5]["units"][1];
    assert_eq!(
        (&unit["problem"], &unit["limits"][0]["name"]),
        (&"tags_lost".into(), &"no-net".into())
    );
    let unit = &got[6]["units"][0];
    assert_eq!(
        (&unit["problem"], &unit["limits"]),
        (&"unknown_tag".into(), &Value::Null)
    );
    let ran = cli.idle(&[&"status"]);
    assert!(ran.out.contains("crcr move-tags --copied"), "{}", ran.out);

    // By name: the problem is in the output, exit 0.
    let (code, lines) = cli.json(&[&"status", broken]);
    assert_eq!(code, 0);
    assert_eq!(lines[0]["data"]["roots"][0]["problem"], "tags_invalid");
    cli.ok(&[&"status", &lost.join("a")]);

    fs::write(cli.tmp.at("config/crcr/access.toml"), "broken").unwrap();
    assert_eq!(roots(&cli)[3]["problem"], "access_invalid");
    assert_eq!(roots(&cli)[3]["units"][1]["access"], Value::Null);
    fs::write(cli.tmp.at("config/crcr/sandboxes.toml"), "broken").unwrap();
    cli.refused(&[&"status"], "access_invalid");
}

#[test]
fn a_renamed_root_says_that_access_is_off() {
    let cli = Cli::new("status-renamed");
    let root = cli.sandbox("Games", &["a"]);
    cli.ok(&[&"allow", &root.join("a"), &cli.tmp.at("home/Music")]);
    let new = cli.tmp.at("home/New");
    fs::rename(&root, &new).unwrap();
    let (code, lines) = cli.json(&[&"status", &new]);
    assert_eq!((code, warned(&lines)), (0, vec!["access_dropped"]));
    let root = &lines.last().unwrap()["data"]["roots"][0];
    assert!(root["problem"].is_null() && root["units"][1]["access"].is_null());
}
