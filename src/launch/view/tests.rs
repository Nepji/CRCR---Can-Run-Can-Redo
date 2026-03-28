use super::*;
use crate::policy::forbidden::tests::arg;
use crate::store::tags::{Definition, Entry, Limit};

fn tags(entries: &[(&str, &[&str])]) -> Tags {
    let entries = entries.iter().map(|(path, tags)| Entry {
        id: String::new(),
        path: path.to_string(),
        ino: String::new(),
        btime: String::new(),
        fsid: String::new(),
        tags: tags.iter().map(|tag| tag.to_string()).collect(),
        engine_windows: None,
    });
    let custom = |limits: &[Limit]| Definition {
        limits: limits.to_vec(),
    };
    Tags {
        schema: 1,
        tags: [
            ("quiet".into(), custom(&[Limit::NoNet, Limit::NoShare])),
            ("plain".into(), custom(&[Limit::NoNet])),
        ]
        .into(),
        entries: entries.collect(),
    }
}

/// `+a` pin, `-a` mask, `a>b` own unit `b` in the mask `a`.
fn seen(entries: &[(&str, &[&str])], flagged: &[&str], unit: &str, once: bool) -> String {
    let flagged: Vec<PathBuf> = flagged.iter().map(PathBuf::from).collect();
    let steps = walk(&tags(entries), &flagged, Path::new(unit), once).unwrap();
    let steps = steps.iter().map(|step| match step {
        Step::Pin(folder) => format!("+{}", folder.display()),
        Step::Mask(folder) => format!("-{}", folder.display()),
        Step::Own { mask, unit } => format!("{}>{}", mask.display(), unit.display()),
    });
    steps.collect::<Vec<_>>().join(" ")
}

const NO: &[&str] = &[];
const ALONE: &[&str] = &["no-share"];

#[test]
fn pins_outermost_first() {
    assert_eq!(seen(&[(".", NO)], &[], ".", false), "");
    let deep = [(".", NO), ("a/b/c", NO), ("a", NO)];
    assert_eq!(seen(&deep, &[], ".", false), "+a +a/b +a/b/c");
    assert_eq!(seen(&deep, &[], "", false), "+a +a/b +a/b/c");
    let parts = [(".", NO), ("a-b", NO), ("a/b", NO), ("a", NO)];
    assert_eq!(seen(&parts, &[], ".", false), "+a +a/b +a-b");
    // The unit, its parents and its siblings.
    assert_eq!(seen(&deep, &[], "a/b/c", false), "+a +a/b +a/b/c");
    assert_eq!(seen(&parts, &[], "a/b", false), "+a +a/b +a-b");
}

#[test]
fn hides_siblings() {
    let list = |tags| [(".", NO), ("a", NO), ("b", tags), ("b/c", NO)];
    for unit in [".", "a"] {
        assert_eq!(seen(&list(ALONE), &[], unit, false), "+a -b");
        assert_eq!(seen(&list(&["quiet"]), &[], unit, false), "+a -b");
        assert_eq!(seen(&list(&["plain"]), &[], unit, false), "+a +b +b/c");
        assert_eq!(seen(&list(NO), &["b"], unit, false), "+a -b");
    }
    let way = [(".", NO), ("a/b", ALONE), ("a/c", NO)];
    assert_eq!(seen(&way, &[], ".", false), "+a -a/b +a/c");
}

#[test]
fn no_share_above_and_below() {
    let root = [(".", ALONE), ("a", NO), ("b/c", NO), ("b/c/d", NO)];
    assert_eq!(seen(&root, &[], ".", false), "-a +b -b/c");
    assert_eq!(seen(&root, &[], "a", false), ".>a");
    let parent = [(".", NO), ("a", ALONE), ("a/b", NO), ("a/b/x/y", NO)];
    assert_eq!(seen(&parent, &[], "a/b", false), ".>a/b +a/b/x -a/b/x/y");
    let child = [(".", NO), ("a", NO), ("a/b", ALONE)];
    assert_eq!(seen(&child, &[], "a", false), "+a -a/b");
}

#[test]
fn flagged_parent() {
    let list = [
        (".", NO),
        ("a", NO),
        ("a/b", NO),
        ("a/b/c", NO),
        ("a/b/c/d", ALONE),
        ("a/b/c/e", NO),
        ("a/z", NO),
        ("b", NO),
    ];
    let expected = "a>a/b/c -a/b/c/d +a/b/c/e +b";
    assert_eq!(seen(&list, &["a"], "a/b/c", false), expected);
    assert_eq!(seen(&list, &["a", "a/b"], "a/b/c", false), expected);
    let inner = "+a a/b>a/b/c -a/b/c/d +a/b/c/e +a/z +b";
    assert_eq!(seen(&list, &["a/b"], "a/b/c", false), inner);
    assert_eq!(seen(&list, &["a"], "a/b/c", true), "a>a/b/c -a/b/c/d");
}

#[test]
fn flagged_root_and_unit() {
    let list = [(".", NO), ("a", NO), ("a/b", NO), ("b", NO)];
    for root in [".", ""] {
        assert_eq!(seen(&list, &[root], "a", false), ".>a +a/b");
        assert_eq!(seen(&list, &[root], ".", false), "+a +a/b +b");
    }
    assert_eq!(seen(&list, &["a"], "a", false), "+a +a/b +b");
}

#[test]
fn once_has_no_pins() {
    let list = [(".", NO), ("a", NO), ("b", ALONE)];
    assert_eq!(seen(&list, &[], "a", true), "-b");
    assert_eq!(seen(&list, &[], "b", true), ".>b");
}

#[test]
fn counts_the_whole_root() {
    let list = |n: usize| {
        let names: Vec<String> = (1..n).map(|i| format!("way/{i}")).collect();
        let mut entries = vec![(".", NO), ("way/1", ALONE)];
        entries.extend(names[1..].iter().map(|name| (name.as_str(), NO)));
        tags(&entries)
    };
    for unit in [".", "way/1"] {
        assert!(walk(&list(500), &[], Path::new(unit), false).is_ok());
        let error = walk(&list(501), &[], Path::new(unit), false).unwrap_err();
        assert_eq!(error.code, "too_many_folders");
        assert_eq!((arg(&error, "n"), arg(&error, "max")), ("501", "500"));
    }
}
