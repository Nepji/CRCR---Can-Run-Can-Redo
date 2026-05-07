//! The graphics card of a launch, and the NVIDIA files that no sandbox shows (ADR 3.7).

use super::etc;
use crate::error::{Result, Warning};
use crate::names::encode_path;
use crate::policy::forbidden::io_failed;
use rustix::fs::{Access, access, major, minor};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};

const NVIDIA: &str = "NVIDIA cards are not supported yet";
/// What Mesa reads about a card.
const FILES: [&str; 6] = [
    "vendor",
    "device",
    "subsystem_vendor",
    "subsystem_device",
    "revision",
    "uevent",
];
const LIBRARIES: [&str; 6] = ["usr/lib64", "usr/lib", "usr/lib32", "lib64", "lib", "lib32"];
const ICD: &str = "usr/share/vulkan/icd.d";
const EGL: &str = "usr/share/glvnd/egl_vendor.d";

#[derive(Debug, Default)]
pub struct Gpu {
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub warnings: Vec<Warning>,
}

/// Looks at files only; never opens a device. Without a card: software rendering and a warning.
pub fn find() -> Result<Gpu> {
    // Unit tests call `args::build`; they must never look at the cards of the computer they run on.
    if cfg!(test) {
        return Ok(Gpu::default());
    }
    find_in(Path::new("/"), usable)
}

/// `base` stands for `/`. All paths in this file are relative to it.
fn find_in(base: &Path, usable: impl Fn(&Path, &str) -> bool) -> Result<Gpu> {
    let mut gpu = Gpu::default();
    let mut add = |words: &[&str]| gpu.args.extend(words.iter().map(|word| word.to_string()));
    for path in covered(base)? {
        let place = shown(&path);
        if base.join(path).is_dir() {
            add(&["--tmpfs", &place, "--remount-ro", &place]);
        } else {
            add(&["--ro-bind", "/dev/null", &place]);
        }
    }
    // Reading a file of `/proc/bus/pci` wakes the card behind it.
    if base.join("proc/bus").try_exists().unwrap_or(true) {
        add(&["--tmpfs", "/proc/bus"]);
    }
    match first_card(base, usable) {
        Ok(args) => gpu.args.extend(args),
        Err(reason) => gpu.warnings.push(Warning {
            code: "gpu_software",
            args: vec![("reason", reason)],
        }),
    }
    gpu.env = variables(base)?;
    Ok(gpu)
}

/// The options for the allowed card with the lowest number, or why there is none. Asks for the
/// kernel's names one by one: a list would show the cards behind the usable one.
fn first_card(
    base: &Path,
    usable: impl Fn(&Path, &str) -> bool,
) -> std::result::Result<Vec<String>, String> {
    let mut skipped: Option<String> = None;
    for number in 128..=191 {
        let name = format!("renderD{number}");
        let entry = base.join("sys/class/drm").join(&name);
        if entry
            .symlink_metadata()
            .is_err_and(|error| etc::missing(&error))
        {
            continue;
        }
        match card(base, &name, &usable) {
            Ok(args) => return Ok(args),
            Err(reason) if skipped.as_deref().is_none_or(|old| old == NVIDIA) => {
                skipped = Some(reason);
            }
            Err(_) => {}
        }
    }
    Err(skipped.unwrap_or_else(|| "no graphics card found".into()))
}

fn card(
    base: &Path,
    name: &str,
    usable: &impl Fn(&Path, &str) -> bool,
) -> std::result::Result<Vec<String>, String> {
    let class = Path::new("sys/class/drm").join(name);
    let link = |file: &str| {
        let text = fs::read_link(base.join(&class).join(file)).ok()?;
        Some(text.file_name()?.to_string_lossy().into_owned())
    };
    // First, and for a card that is not allowed the only thing read: other files can wake it.
    match link("device/driver").as_deref() {
        Some("amdgpu" | "radeon" | "i915" | "xe") => {}
        Some("nvidia" | "nouveau") => return Err(NVIDIA.into()),
        Some(other) => return Err(format!("the driver {other} of {name} is not supported")),
        None => return Err(format!("{name} has no driver")),
    }
    if link("device/subsystem").as_deref() != Some("pci") {
        return Err(format!("{name} is not a PCI card"));
    }
    let unreadable = || format!("{name} cannot be read");
    let found = |path: &Path| real(base, path).ok().flatten().ok_or_else(unreadable);
    let pci = found(&class.join("device"))?;
    let own = found(&class)?;
    let number = fs::read_to_string(base.join(&own).join("dev")).map_err(|_| unreadable())?;
    let number = number.trim_end();
    let numbers = number.split_once(':');
    if !numbers.is_some_and(|(major, minor)| digits(major) && digits(minor))
        || !pci.starts_with("sys/devices")
        || own != pci.join("drm").join(name)
        || !FILES
            .iter()
            .all(|file| base.join(&pci).join(file).is_file())
    {
        return Err(unreadable());
    }
    let node = format!("dev/dri/{name}");
    if !usable(&base.join(&node), number) {
        return Err(format!("no access to /{node}"));
    }
    let node = format!("/{node}");
    let mut args = vec!["--dev-bind".into(), node.clone(), node];
    let back = format!("../..{}", shown(own.strip_prefix("sys").unwrap_or(&own)));
    args.extend(["--symlink".into(), back, format!("/sys/dev/char/{number}")]);
    // Only the node's folder: those beside it name the monitors.
    for path in [own].into_iter().chain(FILES.map(|file| pci.join(file))) {
        args.extend(["--ro-bind".into(), shown(&path), shown(&path)]);
    }
    let bus = shown(&pci.join("subsystem"));
    args.extend(["--symlink".into(), "../../../../bus/pci".into(), bus]);
    Ok(args)
}

/// Asks with `stat` and `access`: opening a node wakes its card.
fn usable(node: &Path, number: &str) -> bool {
    node.symlink_metadata().is_ok_and(|meta| {
        let device = meta.rdev();
        meta.file_type().is_char_device()
            && format!("{}:{}", major(device), minor(device)) == number
    }) && access(node, Access::READ_OK | Access::WRITE_OK).is_ok()
}

/// NVIDIA's libraries, folders and driver lists, each at its real place: `bwrap` does not mount on a link.
fn covered(base: &Path) -> Result<Vec<PathBuf>> {
    let mut folders = BTreeSet::new();
    let lists = [
        ICD,
        "usr/share/vulkan/implicit_layer.d",
        "usr/share/vulkan/explicit_layer.d",
        EGL,
        "usr/share/egl/egl_external_platform.d",
    ];
    for list in lists {
        folders.extend(real(base, Path::new(list))?);
    }
    for library in LIBRARIES {
        for system in ["", "x86_64-linux-gnu", "i386-linux-gnu"] {
            for kind in ["", "vdpau", "gbm", "dri"] {
                folders.extend(real(base, &Path::new(library).join(system).join(kind))?);
            }
        }
    }
    let mut places = BTreeSet::new();
    for folder in folders {
        for name in names(base, &folder)? {
            let other = [&b"libcuda"[..], b"libnvcuvid", b"libnvoptix"];
            let other = other.iter().any(|start| name.as_bytes().starts_with(start));
            if !other && !etc::nvidia(Path::new(&name)) {
                continue;
            }
            // The other places are absent inside.
            places.extend(real(base, &folder.join(name))?.filter(|path| {
                let shown = ["usr", "lib64", "lib", "lib32"];
                let disk = base.join(path);
                shown.iter().any(|top| path.starts_with(top)) && (disk.is_file() || disk.is_dir())
            }));
        }
    }
    let mut places = Vec::from_iter(places);
    // `bwrap` finds nothing to mount on in a covered folder. The order puts what is in it right after it.
    places.dedup_by(|path, before| path.starts_with(before));
    Ok(places)
}

/// Mesa's drivers by name, so that nothing looks for NVIDIA's.
fn variables(base: &Path) -> Result<Vec<(String, String)>> {
    let listed = |folder: &str| -> Result<Vec<String>> {
        let names = names(base, Path::new(folder))?.into_iter();
        let names = names.filter(|name| !etc::nvidia(Path::new(name)));
        let names = names.filter_map(|name| name.into_string().ok());
        // A `:` would split the list.
        let names = names.filter(|name| name.ends_with(".json") && !name.contains(':'));
        Ok(names.map(|name| format!("/{folder}/{name}")).collect())
    };
    let mut env = Vec::new();
    let mut drivers = listed(ICD)?;
    drivers.extend(listed("etc/vulkan/icd.d")?);
    drivers.sort();
    if !drivers.is_empty() {
        env.push(("VK_DRIVER_FILES".into(), drivers.join(":")));
    }
    let mut vendors = listed(EGL)?;
    vendors.sort();
    if let Some(vendor) = vendors.into_iter().find(|path| path.contains("mesa")) {
        env.push(("__EGL_VENDOR_LIBRARY_FILENAMES".into(), vendor));
    }
    env.push(("__GLX_VENDOR_LIBRARY_NAME".into(), "mesa".into()));
    Ok(env)
}

fn digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

fn shown(path: &Path) -> String {
    encode_path(&Path::new("/").join(path))
}

/// The names in a folder; none if it is missing.
fn names(base: &Path, folder: &Path) -> Result<Vec<OsString>> {
    let path = base.join(folder);
    let entries = match fs::read_dir(&path) {
        Err(error) if etc::missing(&error) => return Ok(vec![]),
        other => other.map_err(|error| io_failed(&path, error))?,
    };
    let names = entries.map(|entry| Ok(entry?.file_name()));
    let names = names.collect::<io::Result<_>>();
    names.map_err(|error| io_failed(&path, error))
}

/// `path` without links; None if it is missing or leaves `base`.
fn real(base: &Path, path: &Path) -> Result<Option<PathBuf>> {
    let path = base.join(path);
    match fs::canonicalize(&path) {
        Ok(real) => Ok(real.strip_prefix(base).ok().map(PathBuf::from)),
        Err(error) if etc::missing(&error) => Ok(None),
        Err(error) => Err(io_failed(&path, error)),
    }
}

#[cfg(test)]
mod tests;
