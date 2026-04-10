use super::*;
use std::fs::{self, Permissions};
use std::os::unix::fs::{PermissionsExt, symlink};

#[test]
fn only_files_of_the_owner_that_others_cannot_write() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/tmp")
        .join(format!("tools-{}", std::process::id()));
    let (first, second) = (base.join("first"), base.join("second"));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&first).unwrap();
    fs::create_dir_all(&second).unwrap();
    for (name, mode) in [
        ("good", 0o755),
        ("group", 0o775),
        ("others", 0o757),
        ("plain", 0o644),
    ] {
        fs::write(first.join(name), "").unwrap();
        fs::set_permissions(first.join(name), Permissions::from_mode(mode)).unwrap();
    }
    symlink("good", first.join("to-good")).unwrap();
    symlink("group", first.join("to-group")).unwrap();
    fs::create_dir(first.join("folder")).unwrap();
    let me = rustix::process::geteuid().as_raw();
    let folders = [&second, &first];
    for name in ["good", "to-good"] {
        assert_eq!(find_in(&folders, name, me), Some(first.join(name)));
        assert_eq!(find_in(&folders, name, me + 1), None, "{name}");
    }
    for name in ["group", "others", "plain", "to-group", "folder", "none"] {
        assert_eq!(find_in(&folders, name, me), None, "{name}");
    }
    fs::remove_dir_all(&base).unwrap();
}
