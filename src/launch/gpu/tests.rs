//! Only invented folders and invented cards.
use super::*;
use crate::names::decode;
use crate::policy::forbidden::tests::{Tmp, chmod, code};

mod real;

const BRIDGE: &str = "pci0000:00/0000:00:01.1/0000:0a:00.0";

fn tree(name: &str) -> Tmp {
    let tmp = Tmp::new("launch-gpu", name);
    tmp.folder("sys");
    tmp
}

/// A card in the PCI folder `pci`, with everything that `crcr` reads.
fn plug(tmp: &Tmp, number: u32, pci: &str, driver: &str) -> PathBuf {
    let own = format!("sys/sys/devices/{pci}/drm/renderD{number}");
    tmp.file(format!("{own}/dev"), format!("226:{number}\n"));
    tmp.link(
        format!("../../../{}", pci.rsplit('/').next().unwrap()),
        format!("{own}/device"),
    );
    let class = format!("sys/sys/class/drm/renderD{number}");
    tmp.link(format!("../../devices/{pci}/drm/renderD{number}"), class);
    let folder = tmp.at(format!("sys/sys/devices/{pci}"));
    tmp.link(format!("/invented/drivers/{driver}"), folder.join("driver"));
    tmp.link("/invented/bus/pci", folder.join("subsystem"));
    for file in FILES {
        tmp.file(folder.join(file), "");
    }
    folder
}

fn found(tmp: &Tmp) -> Gpu {
    find_in(&tmp.at("sys"), |_, _| true).unwrap()
}

fn node(gpu: &Gpu) -> &str {
    let at = gpu.args.iter().position(|arg| arg == "--dev-bind");
    &gpu.args[at.expect("a card") + 1]
}

/// Nothing of any card is shown, and the user is told why.
#[track_caller]
fn software(gpu: &Gpu, reason: &str) {
    let shows = |arg: &String| arg.contains("/dev/dri") || arg.contains("/sys");
    assert!(!gpu.args.iter().any(shows), "{:?}", gpu.args);
    let warning = Warning {
        code: "gpu_software",
        args: vec![("reason", reason.into())],
    };
    assert_eq!(gpu.warnings, [warning]);
}

#[test]
fn unit_tests_do_not_see_this_computer() {
    let gpu = find().unwrap();
    assert!(gpu.args.is_empty() && gpu.env.is_empty() && gpu.warnings.is_empty());
}

#[test]
fn the_whole_list_of_a_card() {
    for pci in [BRIDGE, "pci0000:00/0000:00:02.0"] {
        let tmp = tree("whole");
        plug(&tmp, 128, pci, "amdgpu");
        tmp.file("sys/usr/lib64/libnvidia-ml.so.1", "x");
        tmp.folder("sys/proc/bus");
        let gpu = find_in(&tmp.at("sys"), |path, number| {
            path == tmp.at("sys/dev/dri/renderD128") && number == "226:128"
        });
        let gpu = gpu.unwrap();
        let mut expected = format!(
            "--ro-bind /dev/null /usr/lib64/libnvidia-ml.so.1 --tmpfs /proc/bus \
             --dev-bind /dev/dri/renderD128 /dev/dri/renderD128 \
             --symlink ../../devices/{pci}/drm/renderD128 /sys/dev/char/226:128"
        );
        for path in ["drm/renderD128"].into_iter().chain(FILES) {
            let path = format!("/sys/devices/{pci}/{path}");
            expected += &format!(" --ro-bind {path} {path}");
        }
        expected += &format!(" --symlink ../../../../bus/pci /sys/devices/{pci}/subsystem");
        assert_eq!(gpu.args.join(" "), expected);
        assert_eq!(gpu.warnings, []);
    }
}

#[test]
fn nvidia_is_never_shown() {
    let other = "pci0000:00/0000:00:03.1/0000:0b:00.0";
    for (amd, nvidia) in [(129, 128), (128, 129)] {
        let tmp = tree("both");
        plug(&tmp, amd, BRIDGE, "amdgpu");
        let folder = plug(&tmp, nvidia, other, "nvidia");
        // Whoever reads one of these gets another result or an error.
        for file in FILES
            .map(String::from)
            .into_iter()
            .chain([format!("drm/renderD{nvidia}/dev")])
        {
            fs::remove_file(folder.join(&file)).unwrap();
            fs::create_dir(folder.join(&file)).unwrap();
        }
        let gpu = find_in(&tmp.at("sys"), |path, _| {
            assert_eq!(path, tmp.at(format!("sys/dev/dri/renderD{amd}")));
            true
        });
        let gpu = gpu.unwrap();
        assert_eq!(node(&gpu), format!("/dev/dri/renderD{amd}"));
        let all = format!("{gpu:?}");
        assert!(
            !all.contains(other) && !all.contains(&nvidia.to_string()),
            "{all}"
        );
        assert_eq!(gpu.warnings, []);
        fs::remove_file(tmp.at(format!("sys/sys/devices/{BRIDGE}/driver"))).unwrap();
        // Of two reasons, the one that is not about NVIDIA.
        software(&found(&tmp), &format!("renderD{amd} has no driver"));
    }
}

#[test]
fn drivers() {
    for (driver, reason) in [
        ("amdgpu", ""),
        ("radeon", ""),
        ("i915", ""),
        ("xe", ""),
        ("nvidia", NVIDIA),
        ("nouveau", NVIDIA),
        (
            "virtio-pci",
            "the driver virtio-pci of renderD128 is not supported",
        ),
        (
            "nvidia-next",
            "the driver nvidia-next of renderD128 is not supported",
        ),
    ] {
        let tmp = tree("drivers");
        plug(&tmp, 128, BRIDGE, driver);
        if reason.is_empty() {
            assert_eq!(node(&found(&tmp)), "/dev/dri/renderD128");
        } else {
            software(&found(&tmp), reason);
        }
    }
    let tmp = tree("drivers");
    software(&found(&tmp), "no graphics card found");
    for name in [
        "card0",
        "renderD",
        "renderD127",
        "renderD0128",
        "renderD192",
    ] {
        tmp.folder(Path::new("sys/sys/class/drm").join(name));
    }
    software(&found(&tmp), "no graphics card found");
}

#[test]
fn the_lowest_number_that_works() {
    let tmp = tree("order");
    plug(&tmp, 191, BRIDGE, "amdgpu");
    plug(&tmp, 130, "pci0000:00/0000:00:02.0", "i915");
    assert_eq!(node(&found(&tmp)), "/dev/dri/renderD130");
    let second = find_in(&tmp.at("sys"), |_, number| number == "226:191").unwrap();
    assert_eq!(node(&second), "/dev/dri/renderD191");
    assert!(!second.args.iter().any(|arg| arg.contains("renderD130")));
    let none = find_in(&tmp.at("sys"), |_, _| false).unwrap();
    software(&none, "no access to /dev/dri/renderD130");
}

#[test]
fn a_gap_in_the_numbers_is_no_skipped_card() {
    let tmp = tree("gap");
    plug(&tmp, 129, BRIDGE, "nvidia");
    plug(&tmp, 133, "pci0000:00/0000:00:02.0", "amdgpu");
    let gpu = found(&tmp);
    assert_eq!(node(&gpu), "/dev/dri/renderD133");
    assert_eq!(gpu.warnings, []);
    fs::remove_file(tmp.at("sys/sys/class/drm/renderD133")).unwrap();
    software(&found(&tmp), NVIDIA);
}

#[test]
fn no_card_after_the_usable_one_is_looked_at() {
    let tmp = tree("after");
    plug(&tmp, 128, BRIDGE, "amdgpu");
    plug(&tmp, 129, "pci0000:00/0000:00:02.0", "amdgpu");
    let asked = std::cell::RefCell::new(vec![]);
    let gpu = find_in(&tmp.at("sys"), |_, number| {
        asked.borrow_mut().push(number.to_string());
        true
    });
    assert_eq!(node(&gpu.unwrap()), "/dev/dri/renderD128");
    assert_eq!(asked.into_inner(), ["226:128"]);
}

#[test]
fn a_faulty_card() {
    let broken = |change: &dyn Fn(&Tmp, &Path), reason: &str| {
        let tmp = tree("faulty");
        let folder = plug(&tmp, 128, BRIDGE, "amdgpu");
        change(&tmp, &folder);
        software(&found(&tmp), reason);
    };
    let unreadable = "renderD128 cannot be read";
    let subsystem = |tmp: &Tmp, folder: &Path| {
        fs::remove_file(folder.join("subsystem")).unwrap();
        tmp.link("/invented/bus/platform", folder.join("subsystem"));
    };
    broken(&subsystem, "renderD128 is not a PCI card");
    broken(
        &|_, folder| fs::remove_file(folder.join("revision")).unwrap(),
        unreadable,
    );
    for text in ["", "226", "226:", "226:1:2", "a:1", "226:../x"] {
        let write = |_: &Tmp, folder: &Path| {
            fs::write(folder.join("drm/renderD128/dev"), text).unwrap();
        };
        broken(&write, unreadable);
    }
    // The node of one card with the folder of another.
    let foreign = |tmp: &Tmp, folder: &Path| {
        let other = plug(tmp, 129, "pci0000:00/0000:00:02.0", "nvidia");
        let device = folder.join("drm/renderD128/device");
        fs::remove_file(&device).unwrap();
        tmp.link(&other, device);
        fs::remove_file(other.join("driver")).unwrap();
        tmp.link("/invented/drivers/amdgpu", other.join("driver"));
        fs::remove_file(tmp.at("sys/sys/class/drm/renderD129")).unwrap();
    };
    broken(&foreign, unreadable);
}

#[test]
fn nvidia_files_are_covered() {
    let tmp = tree("covered");
    let file = |name: &str| tmp.file(Path::new("sys").join(name), "x");
    let link = |to: &str, name: &str| tmp.link(to, Path::new("sys").join(name));
    for name in [
        "usr/lib64/libGLX_nvidia.so.1",
        "usr/lib64/libcuda.so.1",
        "usr/lib64/libnvcuvid.so.1",
        "usr/lib64/libnvoptix.so.1",
        "usr/lib64/LibNVIDIA.so",
        "usr/lib64/vdpau/libvdpau_nvidia.so",
        "usr/lib64/gbm/nvidia-drm_gbm.so",
        "usr/lib64/dri/nvidia_drv_video.so",
        "usr/lib/dri/nvidia_drv_video.so",
        "usr/lib/i386-linux-gnu/libnvidia-tls.so",
        "usr/share/vulkan/icd.d/nvidia_icd.json",
        "usr/share/vulkan/implicit_layer.d/nvidia_layers.json",
        "usr/share/vulkan/explicit_layer.d/nvidia_x.json",
        "usr/share/glvnd/egl_vendor.d/10_nvidia.json",
        "usr/share/egl/egl_external_platform.d/10_nvidia_wayland.json",
        // A host without a merged /usr.
        "lib/x86_64-linux-gnu/libnvidia-a.so",
        "lib32/libnvidia-b.so",
        // Folders, each covered whole. The next name sorts between a folder and what is in it.
        "usr/lib64/nvidia/wine/ngx-builtins/nvngx.dll",
        "usr/lib64/nvidia-old.so",
        "usr/lib/nvidia/gbm/nvidia-drm_gbm.so",
        "usr/lib/vendor/current/libGL.so",
        // Never covered.
        "usr/lib64/libGLX_mesa.so.0",
        "usr/lib64/dri/radeonsi_drv_video.so",
        "usr/lib64/libvulkan_radeon.so",
        "usr/lib64/libnvme.so",
        "usr/share/vulkan/icd.d/radeon_icd.json",
        "opt/libnvidia-c.so",
    ] {
        file(name);
    }
    file("usr/lib/x86_64-linux-gnu/real/libGLX.real");
    link("real/libGLX.real", "usr/lib/x86_64-linux-gnu/middle.so");
    link("middle.so", "usr/lib/x86_64-linux-gnu/libGLX_nvidia.so.0");
    link("middle.so", "usr/lib/x86_64-linux-gnu/libEGL_nvidia.so.0");
    link("nothing", "usr/lib64/libnvidia-broken.so");
    link("libnvidia-loop.so", "usr/lib64/libnvidia-loop.so");
    link("../../opt/libnvidia-c.so", "usr/lib64/libnvidia-c.so");
    link("nvidia/wine/ngx-builtins/nvngx.dll", "usr/lib64/libcuda.so");
    link("nvidia/gbm", "usr/lib/gbm");
    link("../vendor/current", "usr/lib/x86_64-linux-gnu/nvidia");
    link("../../opt", "usr/lib64/nvidia-opt");
    // One folder under three names.
    link("lib64", "usr/lib32");
    link("usr/lib64", "lib64");
    let expected = [
        "/lib/x86_64-linux-gnu/libnvidia-a.so",
        "/lib32/libnvidia-b.so",
        "/usr/lib/dri/nvidia_drv_video.so",
        "/usr/lib/i386-linux-gnu/libnvidia-tls.so",
        "/usr/lib/nvidia/",
        "/usr/lib/vendor/current/",
        "/usr/lib/x86_64-linux-gnu/real/libGLX.real",
        "/usr/lib64/LibNVIDIA.so",
        "/usr/lib64/dri/nvidia_drv_video.so",
        "/usr/lib64/gbm/nvidia-drm_gbm.so",
        "/usr/lib64/libGLX_nvidia.so.1",
        "/usr/lib64/libcuda.so.1",
        "/usr/lib64/libnvcuvid.so.1",
        "/usr/lib64/libnvoptix.so.1",
        "/usr/lib64/nvidia/",
        "/usr/lib64/nvidia-old.so",
        "/usr/lib64/vdpau/libvdpau_nvidia.so",
        "/usr/share/egl/egl_external_platform.d/10_nvidia_wayland.json",
        "/usr/share/glvnd/egl_vendor.d/10_nvidia.json",
        "/usr/share/vulkan/explicit_layer.d/nvidia_x.json",
        "/usr/share/vulkan/icd.d/nvidia_icd.json",
        "/usr/share/vulkan/implicit_layer.d/nvidia_layers.json",
    ];
    let expected = expected.map(|path| match path.strip_suffix('/') {
        Some(folder) => format!("--tmpfs {folder} --remount-ro {folder}"),
        None => format!("--ro-bind /dev/null {path}"),
    });
    assert_eq!(found(&tmp).args.join(" "), expected.join(" "));
}

#[test]
fn an_unreadable_folder_refuses_the_launch() {
    if rustix::process::geteuid().is_root() {
        return;
    }
    for name in ["usr/lib64/vdpau", "usr/share/vulkan/icd.d"] {
        let tmp = tree("unreadable");
        let folder = tmp.folder(Path::new("sys").join(name));
        chmod(&folder, 0);
        let result = find_in(&tmp.at("sys"), |_, _| true);
        chmod(&folder, 0o700);
        assert_eq!(code(result), "io_failed");
    }
}

#[test]
fn the_variables() {
    let tmp = tree("variables");
    let glx = ("__GLX_VENDOR_LIBRARY_NAME".to_string(), "mesa".to_string());
    assert_eq!(found(&tmp).env, std::slice::from_ref(&glx));
    for name in [
        "usr/share/vulkan/icd.d/radeon_icd.json",
        "usr/share/vulkan/icd.d/lvp%.json",
        "usr/share/vulkan/icd.d/nvidia_icd.json",
        "usr/share/vulkan/icd.d/a:b.json",
        "usr/share/vulkan/icd.d/readme",
        "etc/vulkan/icd.d/own.json",
        "usr/share/glvnd/egl_vendor.d/10_nvidia.json",
        "usr/share/glvnd/egl_vendor.d/20_other.json",
        "usr/share/glvnd/egl_vendor.d/50_mesa.json",
    ] {
        tmp.file(Path::new("sys").join(name), "");
    }
    // Raw text here: `Bwrap::set` encodes it.
    let drivers = "/etc/vulkan/icd.d/own.json:/usr/share/vulkan/icd.d/lvp%.json:\
                   /usr/share/vulkan/icd.d/radeon_icd.json";
    let vendor = "/usr/share/glvnd/egl_vendor.d/50_mesa.json";
    let expected = [
        ("VK_DRIVER_FILES".to_string(), drivers.to_string()),
        ("__EGL_VENDOR_LIBRARY_FILENAMES".into(), vendor.into()),
        glx,
    ];
    assert_eq!(found(&tmp).env, expected);
}

#[test]
fn arguments_are_encoded() {
    let tmp = tree("encoded");
    plug(&tmp, 128, "pci%/x\ny", "amdgpu");
    tmp.file("sys/usr/lib/@libnvidia%.so", "x");
    let args = found(&tmp).args;
    assert_eq!(args[2], "/usr/lib/@libnvidia%25.so");
    assert!(args.contains(&"../../devices/pci%25/x%0Ay/drm/renderD128".into()));
    for arg in args {
        assert!(decode(&arg).is_some() && !arg.starts_with('@'), "{arg}");
    }
}

#[test]
fn a_node_is_judged_without_opening_it() {
    let tmp = tree("node");
    let null = Path::new("/dev/null");
    assert!(usable(null, "1:3"));
    assert!(!usable(null, "1:5"));
    assert!(!usable(&tmp.file("plain", ""), "0:0"));
    assert!(!usable(&tmp.link(null, "link"), "1:3"));
    assert!(!usable(&tmp.at("missing"), "1:3"));
}
