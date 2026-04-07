//! The settings of the user's terminal: normal, stopped, in the background.
use super::*;
use rustix::termios::OutputModes;

/// A line feed also returns to the start of the line.
fn lines(terminal: impl AsFd) -> bool {
    let now = modes(terminal).output_modes;
    now.contains(OutputModes::OPOST | OutputModes::ONLCR)
}

#[test]
fn t24_settings_are_raw_and_come_back() {
    for ending in ["normal", "E", "P", "Z", "ZC"] {
        let (a, theirs) = pair();
        let before = shown(&theirs);
        let mut user = User::at(a, theirs, "cat", &[]);
        assert!(raw(user.a()), "{ending}");
        assert!(!lines(user.a()), "{ending}");
        match ending {
            "normal" => user.presses("\x04"),
            "Z" | "ZC" => {
                user.tell('Z');
                user.stopped();
                assert_eq!(shown(user.a()), before, "{ending}");
                user.wakes();
                user.hears("Z None\n");
                assert!(raw(user.a()));
                if ending == "ZC" {
                    assert_eq!(user.ask('C'), "C None");
                    assert!(raw(user.a()));
                }
                user.tell('E');
            }
            letter => user.tell(letter.chars().next().unwrap()),
        }
        user.hears("end\n");
        assert_eq!(shown(user.a()), before, "{ending}");
    }
}

#[test]
fn t25_settings_changed_while_stopped_are_kept() {
    let mut user = User::start("cat", &[]);
    user.tell('Z');
    user.stopped();
    let mut new = modes(user.a());
    new.local_modes.remove(LocalModes::ECHOK);
    termios::tcsetattr(user.a(), OptionalActions::Now, &new).unwrap();
    user.wakes();
    user.hears("Z None\n");
    user.ask('C');
    assert!(raw(user.a()));
    user.presses("\x04");
    user.ends("Some(0)");
    assert_eq!(shown(user.a()), format!("{new:?}"));
}

#[test]
fn t26_in_the_background_the_terminal_is_left_alone() {
    let (a, theirs) = pair();
    let before = shown(&theirs);
    let settings = [("CRCR_IO_BACKGROUND", "1")];
    let mut user = User::at(a, theirs, "sleep 0.3; echo out", &settings);
    assert_eq!(shown(user.a()), before);
    user.types("typed\n");
    user.sees("out");
    user.ends("Some(0)");
    assert_eq!(shown(user.a()), before);
    let mut line = [0; 20];
    let (_, theirs) = user.a.as_ref().unwrap();
    rustix::io::ioctl_fionbio(theirs, true).unwrap();
    let n = rustix::io::read(theirs, &mut line).unwrap();
    assert_eq!(&line[..n], b"typed\n");
}

#[test]
fn t26_raw_settings_are_forgotten_when_the_shell_has_taken_over() {
    let mut user = User::start("cat", &[]);
    user.ask('F');
    let taken_over = shown(user.a());
    assert!(modes(user.a()).local_modes.contains(LocalModes::ECHONL));
    user.tell('E');
    user.hears("end\n");
    assert_eq!(shown(user.a()), taken_over);
}

#[test]
fn t24_a_client_that_nobody_could_continue_is_not_stopped() {
    let (a, theirs) = pair();
    let before = shown(&theirs);
    let mut user = User::at(a, theirs, "cat", &[("CRCR_IO_LEADER", "1")]);
    assert_eq!(user.ask('Z'), "Z None");
    assert!(raw(user.a()));
    user.tell('E');
    user.hears("end\n");
    assert_eq!(shown(user.a()), before);
}

#[test]
fn t24_after_bg_the_terminal_is_left_alone() {
    let (a, theirs) = pair();
    let before = shown(&theirs);
    let mut user = User::at(a, theirs, "cat", &[("CRCR_IO_BG", "1")]);
    assert!(raw(user.a()));
    for letter in ['Z', 'C'] {
        assert_eq!(user.ask(letter), format!("{letter} None"));
        assert_eq!(shown(user.a()), before);
    }
    user.tell('E');
    user.hears("end\n");
    assert_eq!(shown(user.a()), before);
}

#[test]
fn t24_other_programs_of_a_pipeline_print_whole_lines() {
    let (a, theirs) = pair();
    let before = shown(&theirs);
    let mut user = User::at(a, theirs, "cat", &[("CRCR_IO_OUTPUT", "/dev/null")]);
    assert!(raw(user.a()));
    assert!(lines(user.a()));
    user.tell('E');
    user.hears("end\n");
    assert_eq!(shown(user.a()), before);
}
