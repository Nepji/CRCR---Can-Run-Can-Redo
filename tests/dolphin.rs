//! Tripwire for the Dolphin action; what KDE does with it is measured by hand, not here.
use std::os::unix::fs::PermissionsExt;

const PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/data/dolphin/crcr.desktop");

#[test]
fn menu_file() {
    // The whole file, so that an added or changed key (a second Exec, a shell) is noticed.
    let lines: Vec<&str> = include_str!("../data/dolphin/crcr.desktop")
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .collect();
    assert_eq!(
        lines,
        [
            "[Desktop Entry]",
            "Type=Service",
            "MimeType=application/octet-stream;",
            "X-KDE-Protocols=file",
            "X-KDE-MaxNumberOfUrls=1",
            "X-KDE-Priority=TopLevel",
            "Actions=crcr;",
            "[Desktop Action crcr]",
            "Name=Open with CRCR",
            "Name[uk]=Відкрити через CRCR",
            "Exec=crcr-gui %f",
        ]
    );
    // In a user's folder KDE lists a file without this bit but refuses the click.
    let mode = std::fs::metadata(PATH).unwrap().permissions().mode();
    assert_ne!(mode & 0o100, 0, "not executable: {mode:o}");
}
