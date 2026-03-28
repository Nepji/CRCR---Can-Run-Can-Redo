use super::*;
use crate::launch::args::tests::host;
use crate::policy::forbidden::tests::{Tmp, code};
use std::io::Read;
use std::path::Path;

fn added(tmp: &Tmp) -> Bwrap {
    let mut bwrap = Bwrap::default();
    add(&mut bwrap, &host(tmp), &"5".repeat(32), "").unwrap();
    bwrap
}

/// `SOURCE NAME` of each entry from the host.
fn bound(tmp: &Tmp) -> Vec<String> {
    let args = added(tmp).args;
    let end = args.iter().position(|arg| arg == "--perms").unwrap();
    let one = |words: &[String]| {
        assert_eq!(words[0], "--ro-bind");
        format!("{} {}", words[1], words[2].strip_prefix("/etc/").unwrap())
    };
    args[..end].chunks(3).map(one).collect()
}

#[test]
fn files_links_and_gaps() {
    let tmp = Tmp::new("launch-etc", "entries");
    tmp.file("sys/etc/services", "");
    tmp.file("sys/etc/shadow", "secret");
    tmp.file("sys/etc/ld.so.conf.d/nvidia.conf", "");
    tmp.file("sys/usr/share/zoneinfo/Kyiv", "");
    tmp.link("../usr/share/zoneinfo/Kyiv", "sys/etc/localtime");
    tmp.link("../usr/nothing", "sys/etc/fonts");
    tmp.link("gai.conf", "sys/etc/gai.conf");
    tmp.file("sys/etc/drirc", "");
    let expected = [
        "/etc/ld.so.conf.d ld.so.conf.d",
        "/usr/share/zoneinfo/Kyiv localtime",
        "/etc/services services",
        "/etc/drirc drirc",
    ];
    assert_eq!(bound(&tmp), expected);
}

#[test]
fn private_and_foreign_places() {
    let tmp = Tmp::new("launch-etc", "private");
    tmp.file("sys/etc/ssl/private/key", "");
    tmp.file("sys/etc/pki/tls/private/key", "");
    tmp.link("private", "sys/etc/ssl/certs");
    tmp.link("private/key", "sys/etc/ssl/cert.pem");
    tmp.file("sys/etc/pki/tls/certs/a.pem", "");
    tmp.file("sys/etc/pki/tls/openssl.cnf", "");
    tmp.link("../../usr/holds", "sys/etc/ca-certificates/extracted");
    tmp.file("sys/usr/holds/private/key", "");
    tmp.file("sys/var/lib/ca-certificates/pem/a.pem", "");
    tmp.link(
        "../../../var/lib/ca-certificates/pem/a.pem",
        "sys/etc/pki/tls/cert.pem",
    );
    // The zones, for other names and for other places.
    tmp.link("../var/lib/ca-certificates/pem", "sys/etc/fonts");
    tmp.file("sys/var/lib/secret/x", "");
    tmp.link("../var/lib/secret", "sys/etc/alternatives");
    tmp.link("../home", "sys/etc/protocols");
    tmp.folder("sys/home");
    tmp.link("../../outside", "sys/etc/services");
    tmp.folder("outside");
    tmp.link(".", "sys/etc/gai.conf");
    tmp.link("../usr", "sys/etc/crypto-policies");
    let expected = [
        "/etc/pki/tls/certs pki/tls/certs",
        "/var/lib/ca-certificates/pem/a.pem pki/tls/cert.pem",
        "/etc/pki/tls/openssl.cnf pki/tls/openssl.cnf",
    ];
    assert_eq!(bound(&tmp), expected);
}

#[test]
fn nvidia_names_are_left_out() {
    let tmp = Tmp::new("launch-etc", "names");
    for name in [
        "vulkan/icd.d/nvidia_icd.json",
        "vulkan/icd.d/radeon_icd.json",
        "vulkan/icd.d/a.json",
        "vulkan/icd.d/deep/er.json",
        "vulkan/nvidia/x.json",
        "vulkan/top.json",
        "glvnd/egl_vendor.d/10_NVIDIA.json",
        "glvnd/egl_vendor.d/50_mesa.json",
    ] {
        tmp.file(Path::new("sys/etc").join(name), "");
    }
    tmp.file("sys/usr/share/x-nvidia.json", "");
    tmp.file("sys/usr/share/plain.json", "");
    let link = |to, name| tmp.link(to, Path::new("sys/etc/vulkan/icd.d").join(name));
    link("../../../usr/share/x-nvidia.json", "harmless.json");
    link("../../../usr/share/plain.json", "z.json");
    link("../../../usr/share/plain.json", "Nvidia.json");
    tmp.link("../usr/share/x-nvidia.json", "sys/etc/asound.conf");
    let expected = [
        "/etc/vulkan/icd.d/a.json vulkan/icd.d/a.json",
        "/etc/vulkan/icd.d/radeon_icd.json vulkan/icd.d/radeon_icd.json",
        "/usr/share/plain.json vulkan/icd.d/z.json",
        "/etc/vulkan/top.json vulkan/top.json",
        "/etc/glvnd/egl_vendor.d/50_mesa.json glvnd/egl_vendor.d/50_mesa.json",
    ];
    assert_eq!(bound(&tmp), expected);
}

#[test]
fn generated_files() {
    let tmp = Tmp::new("launch-etc", "generated");
    let mut bwrap = Bwrap::default();
    let id = "0123456789abcdef".repeat(2);
    let names = "nameserver 169.254.1.53\n";
    add(&mut bwrap, &host(&tmp), &id, names).unwrap();
    let expected = [
        (
            "passwd",
            "user:x:1234:2345:user:/home/user:/bin/sh\nnobody:x:65534:65534:nobody:/:/usr/sbin/nologin\n",
        ),
        ("group", "user:x:2345:\nnobody:x:65534:\n"),
        (
            "nsswitch.conf",
            "passwd: files\ngroup: files\nhosts: files dns\n",
        ),
        ("hosts", "127.0.0.1 localhost crcr\n::1 localhost\n"),
        ("host.conf", "multi on\n"),
        ("machine-id", "0123456789abcdef0123456789abcdef\n"),
        ("resolv.conf", names),
    ];
    let args = expected.iter().enumerate().flat_map(|(number, (name, _))| {
        let place = format!("/etc/{name}");
        [
            "--perms",
            "0444",
            "--ro-bind-data",
            &format!("@{number}"),
            &place,
        ]
        .map(String::from)
    });
    assert_eq!(bwrap.args, args.collect::<Vec<_>>());
    for (file, (name, text)) in bwrap.files.into_iter().zip(expected) {
        let mut read = String::new();
        std::fs::File::from(file).read_to_string(&mut read).unwrap();
        assert_eq!(read, text, "{name}");
    }
}

#[test]
fn unreadable_is_an_error() {
    let tmp = Tmp::new("launch-etc", "unreadable");
    let folder = tmp.folder("sys/etc/vulkan");
    crate::policy::forbidden::tests::chmod(&folder, 0);
    let result = add(&mut Bwrap::default(), &host(&tmp), "", "");
    crate::policy::forbidden::tests::chmod(&folder, 0o700);
    assert_eq!(code(result), "io_failed");
}
