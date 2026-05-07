//! The cards of this computer: names, links and `stat` only. Nothing is drawn, no device is opened.
//! Only the main session runs these.
use super::*;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStringExt;
use std::process::Command;

/// Runs `script` in a sandbox with what `find` gives, without a network and without other devices.
fn inside(script: &str) -> String {
    let gpu = find_in(Path::new("/"), super::super::usable).unwrap();
    assert_eq!(gpu.warnings, [], "needs an allowed card");
    let mut command = Command::new("bwrap");
    command.args(["--unshare-all", "--die-with-parent", "--clearenv"]);
    command.args(["--ro-bind", "/usr", "/usr"]);
    for name in ["bin", "sbin", "lib", "lib32", "lib64"] {
        let path = Path::new("/").join(name);
        if let Ok(to) = fs::read_link(&path) {
            command.args([OsStr::new("--symlink"), to.as_os_str(), path.as_os_str()]);
        } else if path.is_dir() {
            command.args([OsStr::new("--ro-bind"), path.as_os_str(), path.as_os_str()]);
        }
    }
    command.args(["--proc", "/proc", "--dev", "/dev"]);
    let args = gpu.args.iter().map(|arg| decode(arg).unwrap());
    command.args(args.map(OsString::from_vec));
    command.args(["--remount-ro", "/", "--", "/usr/bin/sh", "-c", script]);
    let done = command.output().unwrap();
    let errors = String::from_utf8_lossy(&done.stderr);
    assert!(done.status.success(), "{errors}");
    String::from_utf8(done.stdout).unwrap()
}

#[test]
#[ignore = "looks for this computer's cards; only the main session runs it"]
fn one_node_and_no_nvidia_file() {
    let script = r#"
ls /dev/dri | sed 's/renderD[0-9][0-9]*$/node/'
ls /dev | grep -i nvidia
for top in /usr/lib64 /usr/lib /usr/lib32 /lib64 /lib /lib32; do
  for system in "" /x86_64-linux-gnu /i386-linux-gnu; do
    ls -d $top$system/* $top$system/vdpau/* $top$system/gbm/* $top$system/dri/* 2>/dev/null
  done
done > /dev/shm/all
ls -d /usr/share/vulkan/*/* /usr/share/glvnd/*/* /usr/share/egl/*/* >> /dev/shm/all 2>/dev/null
grep -iE '/([^/]*nvidia|libcuda|libnvcuvid|libnvoptix)[^/]*$' /dev/shm/all | while read -r file; do
  find -L "$file" -type f -size +0 2>/dev/null | sed 's/^/full: /'
done
grep -c . /dev/shm/all | grep -qx 0 && echo "nothing listed"
sed -n 's/^DRIVER=//p' /sys/dev/char/*/device/uevent
"#;
    let seen = inside(script);
    let driver = seen.strip_prefix("node\n").expect(&seen).trim_end();
    assert!(
        ["amdgpu", "radeon", "i915", "xe"].contains(&driver),
        "{seen}"
    );
}

#[test]
#[ignore = "looks for this computer's cards; only the main session runs it"]
fn other_cards_are_absent() {
    let script = r#"
for path in /sys/class /sys/bus /proc/bus/*; do [ ! -e "$path" ] || echo "$path"; done
ls /sys/dev/char | grep -c .
find /sys/devices -path '*/drm/*' -prune | grep -c .
"#;
    assert_eq!(inside(script), "1\n1\n");
}
