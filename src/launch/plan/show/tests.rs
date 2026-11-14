use super::*;
use crate::launch::plan::tests::drive_c::{mark, planned_on_c};
use crate::launch::plan::tests::{NO, engine, games, grant, planned, viewed};
use crate::policy::forbidden::tests::Tmp;
use serde_json::json;

const UNIT: &str = "Old/100%25 games";

fn example(tmp: &Tmp, mode: Mode) -> Plan {
    let root = games(tmp, &[(".", NO), (UNIT, &["no-net"])]);
    let mut access = grant(&root, 2, Path::new("/home/ann/Music"), mode);
    access.folder = encode_path(&tmp.at("Games/Old/100% games"));
    planned(root, UNIT, &[access], engine(Engine::Wine, "/usr"))
}

#[test]
fn json_of_the_contract() {
    let tmp = Tmp::new("launch-show", "json");
    let root = encode_path(&tmp.at("Games"));
    let expected = json!({
        "file": format!("{root}/{UNIT}/run me"), "root": root, "unit": UNIT, "engine": "wine", "once": false,
        "limits": [{"name": "no-net", "from": UNIT, "via": null}],
        "access": {"path": "/home/ann/Music", "mode": "ro", "inside": "/access/Music"},
        "warnings": [{"code": "clipboard", "args": {}}],
    });
    let plan = example(&tmp, Mode::Ro);
    let mut json = plan.json();
    let expect = json.as_object_mut().unwrap().remove("expect");
    assert_eq!(expect, Some(json!(plan.expect())));
    assert_eq!(json, expected);
}

#[test]
fn json_without_and_with_more() {
    let tmp = Tmp::new("launch-show", "more");
    let root = games(&tmp, &[(".", &["quiet", "no-share"]), ("a", &["no-net"])]);
    let plan = planned(root, "a", &[], engine(Engine::Proton("P 1".into()), "/p"));
    let json = plan.json();
    assert_eq!(json["engine"], "proton:P 1");
    assert_eq!(json["access"], json!(null));
    let limits = json!([
        {"name": "no-net", "from": ".", "via": "quiet"},
        {"name": "no-share", "from": ".", "via": null},
    ]);
    assert_eq!(json["limits"], limits);

    let file = tmp.file("docs/a.pdf", "");
    let json = viewed(&tmp, &file).unwrap().json();
    assert_eq!(json["file"], encode_path(&file));
    assert_eq!((&json["root"], &json["unit"]), (&json!(null), &json!(null)));
    assert_eq!(json["engine"], "native");
    assert_eq!(json["once"], true);
    assert_eq!(json["expect"], json!(null));
}

#[test]
fn text_in_both_languages() {
    let tmp = Tmp::new("launch-show", "text");
    let plan = example(&tmp, Mode::Rw);
    let root = tmp.at("Games").display().to_string();
    let unit = format!("{root}/Old/100% games");
    let expected = [
        format!("File: {unit}/run me"),
        format!("Sandbox: {root}"),
        format!("Folder: {unit}"),
        format!("Limits: no internet, from '{unit}'"),
        "Access outside: /home/ann/Music, read and write, /access/Music".into(),
        "Engine: wine".into(),
        "Mode: ordinary: changes stay".into(),
    ];
    assert_eq!(plan.text(Lang::En), expected);
    let uk = plan.text(Lang::Uk);
    assert_eq!(
        uk[3],
        format!("Обмеження: без інтернету, від теки '{unit}'")
    );
    assert_eq!(uk[6], "Режим: звичайний: зміни лишаються");
}

#[test]
fn hostile_names_are_made_safe() {
    let tmp = Tmp::new("launch-show", "hostile");
    let root = games(&tmp, &[(".", NO), ("%1B[2J%0A", &["quiet", "no-share"])]);
    let plan = planned(root, "%1B[2J%0A", &[], engine(Engine::Native, ""));
    let text = plan.text(Lang::En);
    let all = text.concat();
    assert!(!all.contains(['\x1b', '\n']), "{all}");
    assert!(text[0].ends_with(r"\x1b[2J\x0a/run me"), "{}", text[0]);
    assert!(text[3].contains("through the tag 'quiet' on '"), "{all}");
    assert!(text[4].starts_with("Limits: does not share"), "{all}");
    assert_eq!(text[5], "Access outside: none");

    let file = tmp.file("docs/a\u{202e}b", "");
    let text = viewed(&tmp, &file).unwrap().text(Lang::En);
    assert!(text[0].ends_with(r"a\u{202e}b"));
    let rest = [
        "Limits: no internet",
        "Access outside: none",
        "Engine: native",
        "Mode: disposable: changes vanish when it closes",
    ];
    assert_eq!(text[1..], rest);
}

#[test]
fn a_program_on_drive_c_keeps_its_path() {
    let tmp = Tmp::new("launch-show", "drive-c");
    mark(&tmp, 2);
    let plan = planned_on_c(&tmp, "a", b"C:\\100%\\\x1b\xff.exe").unwrap();
    assert_eq!(plan.text(Lang::En)[0], r"File: C:\100%\\x1b\xff.exe");
    let json = plan.json();
    assert_eq!(json["file"], r"C:\100%25\%1B%FF.exe");
    assert_eq!(
        (&json["unit"], &json["engine"]),
        (&json!("a"), &json!("wine"))
    );
}

#[test]
fn expect_differs_for_each_shown_fact() {
    let tmp = Tmp::new("launch-show", "expect");
    let shown = example(&tmp, Mode::Ro).expect();
    let changes: [fn(&mut Plan); 10] = [
        |plan| plan.request.file = "/other".into(),
        |plan| plan.root.path = "/other".into(),
        |plan| plan.unit.folder = "other".into(),
        |plan| plan.unit.id = "9".into(),
        |plan| plan.unit.limits[0].limit = Limit::NoShare,
        |plan| plan.unit.limits[0].from = ".".into(),
        |plan| plan.unit.access.as_mut().unwrap().path = "/other".into(),
        |plan| plan.unit.access.as_mut().unwrap().mode = Mode::Rw,
        |plan| plan.engine.engine = Engine::Proton("P".into()),
        |plan| plan.request.once = true,
    ];
    for (number, change) in changes.iter().enumerate() {
        let mut plan = example(&tmp, Mode::Ro);
        assert_eq!(plan.expect(), shown);
        change(&mut plan);
        assert_ne!(plan.expect(), shown, "change {number}");
    }
    // Neither is shown by the window.
    let mut plan = example(&tmp, Mode::Ro);
    plan.warnings.clear();
    plan.request.args = vec!["x".into()];
    assert_eq!(plan.expect(), shown);
}
