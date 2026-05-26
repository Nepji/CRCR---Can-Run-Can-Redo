use super::*;
use crate::error::Warning;

fn codes(warnings: &[Warning]) -> Vec<&str> {
    warnings.iter().map(|warning| warning.code).collect()
}

#[test]
fn the_desktop() {
    let names = |all: &[Check]| all.iter().map(|c| c.name).collect::<Vec<_>>();
    let absent = NoDisplay::Absent("no graphical session".into());
    let none = windows(Err(absent), true);
    assert_eq!(names(&none), ["wayland", "xwayland"]);
    assert_eq!(codes(&none[0].lost), ["lost_windows"]);
    assert_eq!(codes(&none[1].lost), ["lost_xwayland"]);
    assert!(none[1].fix.is_empty());

    let broken = windows(Err(NoDisplay::Broken("context".into())), true);
    assert_eq!(names(&broken), ["wayland", "xwayland"]);
    assert_eq!((broken[0].state, broken[0].lost.len()), (State::Blocked, 0));

    let globals = |all: &[&str]| Ok((true, Ok(all.iter().map(|s| s.to_string()).collect())));
    let clean = windows(globals(&["wl_seat"]), true);
    assert_eq!(
        names(&clean),
        ["wayland", "context", "clipboard", "xwayland"]
    );
    assert!(clean.iter().all(|c| c.state == State::Ok), "{clean:?}");
    for (global, code) in [
        ("ext_data_control_manager_v1", "clipboard"),
        ("zwlr_data_control_manager_v1", "clipboard"),
        ("zwlr_layer_shell_v1", "lost_overlay"),
    ] {
        let found = &windows(globals(&[global]), true)[2];
        assert_eq!(found.state, State::Warning);
        assert_eq!(codes(&found.lost), [code], "{global}");
    }
    let open = windows(Ok((false, Err("e".into()))), false);
    assert_eq!(codes(&open[1].lost), ["lost_context"]);
    assert_eq!((open[2].state, open[2].lost.len()), (State::Warning, 0));
    assert_eq!(codes(&open[3].fix), ["fix_missing"]);
}
