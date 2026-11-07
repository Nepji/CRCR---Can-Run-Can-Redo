# The rpm of crcr for Fedora 44 (task 0031). Build at the root of a clean checkout, without root and network.
# The local toolchain in .cache/toolchain is not in git: without it, use your own Rust (musl target), Qt and crates.
#
#   source .cache/toolchain/env.sh; export CCACHE_DISABLE=1; V=$(cat VERSION)
#   if [ -n "$(git status --porcelain --untracked-files=no)" ]; then echo "uncommitted files"; else
#   B=$(mktemp -d /tmp/crcr-rpm.XXXXXX); mkdir "$B/SOURCES" "$B/tmp"
#   git archive --prefix="crcr-$V/" -o "$B/SOURCES/crcr-$V.tar.gz" HEAD; cp VERSION "$B/SOURCES/"
#   tar -C "$CARGO_HOME" --transform 's,^,cargo-home/,' -cf "$B/SOURCES/crcr-crates.tar" registry/index registry/cache
#   bwrap --dev-bind / / --unshare-net rpmbuild -bb --nodeps --define "_topdir $B" --define "_tmppath $B/tmp" packaging/crcr.spec
#   packaging/check-rpm.sh "$B"/RPMS/x86_64/*.rpm "$B"; fi
#
# Pack only the two registry folders: the rest of CARGO_HOME may hold a login file.
# The names in BuildRequires are unverified: Rust and Qt are local here, hence --nodeps.

%global debug_package %{nil}
%global _build_id_links none
%global _vpath_srcdir gui

Name:           crcr
Version:        %(cat %{_sourcedir}/VERSION)
Release:        1%{?dist}
Summary:        Turns a folder into a sandbox for Windows and Linux programs
# The licence of the project itself is not chosen yet; no release until it is.
License:        LicenseRef-Not-Chosen AND MIT AND (MIT OR Apache-2.0) AND (Unlicense OR MIT) AND (Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT)
Source0:        crcr-%{version}.tar.gz
Source1:        crcr-crates.tar
Source2:        VERSION
ExclusiveArch:  x86_64

BuildRequires:  cargo >= 1.101, rust-std-static-x86_64-unknown-linux-musl
BuildRequires:  gcc-c++, cmake >= 3.22, ninja-build
BuildRequires:  qt6-qtbase-devel >= 6.5, qt6-qtdeclarative-devel >= 6.5

Requires:       bubblewrap >= 0.12.0, /usr/bin/sh
Requires:       passt, nftables
Requires:       pipewire, wireplumber, pulseaudio-utils
# rpm does not find QML modules by itself.
Requires:       qt6-qtdeclarative
Recommends:     wine, xorg-x11-server-Xwayland

%description
CRCR greatly reduces the risk from untrusted programs and files, but it shares
your system's kernel, so it cannot guarantee containment; for known malware use
a separate virtual machine.

Removing the package keeps your sandboxes and settings. If you switched the
.exe handler on, run "crcr doctor --exe-handler off" first.

%prep
%autosetup -a 1
# Every packed crate must be one that Cargo.lock names, byte for byte.
sha256sum cargo-home/registry/cache/*/*.crate | while read -r sum file; do
    grep -qF "\"$sum\"" Cargo.lock || { echo "not in Cargo.lock: $file"; exit 1; }
done

%build
# One deliberate flag instead of Fedora's: the binary is the tested one, without build paths.
RUSTFLAGS="--remap-path-prefix=$PWD=." CARGO_HOME="$PWD/cargo-home" cargo build --release --locked --offline
# No run path: the window uses the host's Qt.
%cmake -DCMAKE_SKIP_RPATH=ON
cmake --build %{_vpath_builddir} %{?_smp_mflags} --target crcr-gui

%install
install -Dm755 target/x86_64-unknown-linux-musl/release/crcr %{buildroot}%{_bindir}/crcr
install -Dm755 %{_vpath_builddir}/crcr-gui %{buildroot}%{_bindir}/crcr-gui
install -Dm644 data/dolphin/crcr.desktop %{buildroot}%{_datadir}/kio/servicemenus/crcr.desktop

# Licences of the crates, and of Rust's library with musl's notice.
licences=%{buildroot}%{_licensedir}/crcr
for crate in cargo-home/registry/src/*/*/; do
    to="$licences/$(basename "$crate")"
    mkdir -p "$to"
    find "$crate" -maxdepth 1 -type f \( -name 'LICENSE*' -o -name 'COPYING*' -o -name 'UNLICENSE*' \) -exec cp -t "$to" {} +
    [ -n "$(ls -A "$to")" ] || { echo "no licence: $crate"; exit 1; }
done
rust="$(rustc --print sysroot)/share/doc/rust"
mkdir -p "$licences/rust"
cp -r "$rust/COPYRIGHT-library.html" "$rust/licenses" "$licences/rust/"
grep -q "musl libc" "$licences/rust/COPYRIGHT-library.html"

%check
test "$(%{buildroot}%{_bindir}/crcr --version)" = "crcr %{version}"

%files
%license %{_licensedir}/crcr
%{_bindir}/crcr
%{_bindir}/crcr-gui
%dir %{_datadir}/kio
%dir %{_datadir}/kio/servicemenus
%{_datadir}/kio/servicemenus/crcr.desktop
