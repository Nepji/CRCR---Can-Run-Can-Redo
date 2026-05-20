use super::*;
use crate::policy::forbidden::tests::Tmp;
use std::cell::Cell;
use std::fs::{self, Permissions};
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};

fn no_runtime(_: BorrowedFd<'_>) -> Result<PathBuf> {
    Err(Error::new(Kind::System, "no_runtime_dir", vec![]))
}

/// As `lock::runtime`, below `tmp`.
fn runtime_of(tmp: &Tmp) -> impl Fn(BorrowedFd<'_>) -> Result<PathBuf> {
    let base = tmp.at("run/crcr");
    move |dir: BorrowedFd<'_>| {
        let stat = fstat(dir).unwrap();
        let path = base.join(format!("{:x}-{:x}", stat.st_dev, stat.st_ino));
        fs::create_dir_all(&path).unwrap();
        Ok(path)
    }
}

fn made(tmp: &Tmp, from: &Path) -> Result<Copy> {
    make_in(&tmp.at("data"), &runtime_of(tmp), from)
}

fn sweep_all(tmp: &Tmp) {
    sweep_in(&tmp.at("data"), &runtime_of(tmp));
}

/// Without the lock file.
fn names(folder: &Path) -> Vec<String> {
    let all = fs::read_dir(folder).into_iter().flatten().flatten();
    let mut all: Vec<String> = all
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name != ONE)
        .collect();
    all.sort();
    all
}

/// `<data>/crcr/open/<id>`.
fn unit(copy: &Copy) -> PathBuf {
    copy.file.ancestors().nth(2).unwrap().into()
}

fn mode(path: &Path) -> u32 {
    path.metadata().unwrap().mode() & 0o7777
}

#[test]
fn only_an_ordinary_file_is_copied() {
    let tmp = Tmp::new("launch-copies", "kinds");
    let file = tmp.file("docs/a", "text");
    let link = tmp.link("a", "docs/link");
    fs::create_dir_all(tmp.at("docs/folder")).unwrap();
    let pipe = tmp.at("docs/pipe");
    rustix::fs::mknodat(CWD, &pipe, rustix::fs::FileType::Fifo, Mode::RWXU, 0).unwrap();
    let socket = tmp.at("docs/socket");
    // Not bound: the whole path is too long for an address.
    rustix::fs::mknodat(CWD, &socket, rustix::fs::FileType::Socket, Mode::RWXU, 0).unwrap();
    for other in [tmp.at("docs/folder"), pipe, socket, link.clone()] {
        let error = made(&tmp, &other).map(|_| ()).unwrap_err();
        assert_eq!(error.code, "not_a_file", "{other:?}");
    }
    assert!(!tmp.at("data").exists() && !tmp.at("run").exists());
    // The command resolves a link before; the copy has the target's name.
    let copy = made(&tmp, &link.canonicalize().unwrap()).unwrap();
    assert_eq!(copy.file.file_name(), file.file_name());
}

#[test]
fn a_copy_is_private_and_the_original_stays() {
    let tmp = Tmp::new("launch-copies", "copy");
    let file = tmp.file("docs/a b.txt", "text");
    fs::set_permissions(&file, Permissions::from_mode(0o751)).unwrap();
    let before = file.metadata().unwrap().modified().unwrap();
    let copy = made(&tmp, &file).unwrap();
    assert_eq!(fs::read_to_string(&copy.file).unwrap(), "text");
    assert_eq!(mode(&copy.file), 0o644);
    let folders = [
        tmp.at("data/crcr/open"),
        unit(&copy),
        unit(&copy).join("file"),
    ];
    for folder in folders {
        assert_eq!(mode(&folder), 0o700, "{folder:?}");
    }
    assert_eq!(fs::read_to_string(&file).unwrap(), "text");
    assert_eq!(mode(&file), 0o751);
    assert_eq!(file.metadata().unwrap().modified().unwrap(), before);
}

#[test]
fn a_copy_in_use_stays() {
    let tmp = Tmp::new("launch-copies", "held");
    let copy = made(&tmp, &tmp.file("docs/a", "x")).unwrap();
    let Copy {
        file,
        runtime,
        lock,
    } = copy;
    let id = file.ancestors().nth(2).unwrap().to_path_buf();
    sweep_all(&tmp);
    assert!(file.exists(), "`lock` is held");
    let running = lock::running(runtime.as_fd(), Hold::Shared)
        .unwrap()
        .unwrap();
    drop(lock);
    sweep_all(&tmp);
    assert!(file.exists(), "`running` is held");
    drop(running);
    sweep_all(&tmp);
    assert!(!id.exists());
    assert_eq!(names(&tmp.at("run/crcr")), [""; 0]);
}

#[test]
fn without_a_runtime_folder_nothing_is_deleted() {
    let tmp = Tmp::new("launch-copies", "runtime");
    let file = made(&tmp, &tmp.file("docs/a", "x")).unwrap().file;
    sweep_in(&tmp.at("data"), &no_runtime);
    assert!(file.exists());
}

#[test]
fn only_copies_are_deleted() {
    let tmp = Tmp::new("launch-copies", "foreign");
    let open = "data/crcr/open";
    let capitals = "ABCDEF0123456789".repeat(2);
    let [a, b, c] = ["a", "b", "c"].map(|digit| digit.repeat(32));
    tmp.file(format!("{open}/notes"), "");
    tmp.file(format!("{open}/{capitals}/file/x"), "");
    tmp.file(format!("{open}/{a}"), "");
    tmp.file("elsewhere/file/x", "");
    symlink(tmp.at("elsewhere"), tmp.at(format!("{open}/{b}"))).unwrap();
    fs::create_dir_all(tmp.at(format!("{open}/{c}"))).unwrap();
    sweep_all(&tmp);
    assert_eq!(names(&tmp.at(open)), [capitals, a, b, "notes".into()]);
    assert!(tmp.at("elsewhere/file/x").exists());
}

#[test]
fn a_folder_without_rights_and_its_runtime_folder_go() {
    let tmp = Tmp::new("launch-copies", "rights");
    let copy = made(&tmp, &tmp.file("docs/a", "x")).unwrap();
    let file = copy.file.parent().unwrap().to_path_buf();
    fs::create_dir(file.join("rubbish")).unwrap();
    for folder in [file.join("rubbish"), file] {
        fs::set_permissions(folder, Permissions::from_mode(0o000)).unwrap();
    }
    drop(copy);
    sweep_all(&tmp);
    assert_eq!(names(&tmp.at("data/crcr/open")), [""; 0]);
    assert_eq!(names(&tmp.at("run/crcr")), [""; 0]);
}

#[test]
fn a_sweep_does_not_meet_a_copy_being_made() {
    let tmp = Tmp::new("launch-copies", "race");
    let file = tmp.file("docs/a", "x");
    let runtime = runtime_of(&tmp);
    let swept = Cell::new(false);
    std::thread::scope(|scope| {
        let data = tmp.at("data");
        let tmp = &tmp;
        let other = Cell::new(None);
        // Called between the new folder and its lock.
        let slow = |dir: BorrowedFd<'_>| {
            let sweep = scope.spawn(move || sweep_all(tmp));
            std::thread::sleep(Duration::from_millis(200));
            swept.set(sweep.is_finished());
            other.set(Some(sweep));
            runtime(dir)
        };
        let copy = make_in(&data, &slow, &file).unwrap();
        other.take().unwrap().join().unwrap();
        assert!(!swept.get(), "the sweep did not wait");
        assert!(copy.file.exists());
    });
}
