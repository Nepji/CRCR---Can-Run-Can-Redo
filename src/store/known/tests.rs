use super::*;
use crate::store::atomic::tests::temp;
use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;

fn sandbox(dir: &Path, name: &[u8]) -> PathBuf {
    let root = dir.join(OsStr::from_bytes(name));
    fs::create_dir_all(root.join(".crcr")).unwrap();
    root
}

#[test]
fn adds_sorts_and_keeps_every_root() {
    let dir = temp("known-add");
    let config = dir.join("crcr");
    let deleted = sandbox(&dir, b"deleted");
    let bare = sandbox(&dir, b"bare");
    let away = sandbox(&dir, b"disk/away");
    // Sorts before "%..." as a path but after it in `%XX` form.
    let odd = sandbox(&dir, b"\xff%\n");
    let plain = sandbox(&dir, b"a");
    for root in [&deleted, &bare, &away, &odd, &plain, &plain] {
        add_in(&config, root).unwrap();
    }
    fs::remove_dir_all(&deleted).unwrap();
    fs::remove_dir(bare.join(".crcr")).unwrap();
    // An unmounted disk leaves its mount point as an empty folder.
    fs::remove_dir_all(&away).unwrap();
    let last = sandbox(&dir, b"z");
    add_in(&config, &last).unwrap();
    let mut want = [deleted, bare, away, odd, plain, last.clone()];
    want.sort_by_key(|root| encode_path(root));
    assert_eq!(load_in(&config).unwrap(), want);

    let file = config.join("sandboxes.toml");
    let before = fs::metadata(&file).unwrap().ino();
    add_in(&config, &last).unwrap();
    assert_eq!(fs::metadata(&file).unwrap().ino(), before);
}
