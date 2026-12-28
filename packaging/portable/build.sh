#!/bin/bash
# Builds the portable folder of CRCR and its archive. See README.
set -euo pipefail
HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)

usage() {
  cat <<'U'
Usage: build.sh WORK CRCR [COMMIT]

Builds crcr-portable-<VERSION>-x86_64.tar.xz in a new folder WORK/pack.XXXXXX and prints its path.
  WORK    working folder, 20 GB; made if missing, never deleted. A second run uses the Qt built by the first.
  CRCR    the released `crcr`: a static binary, built from the same COMMIT
  COMMIT  what to build the window from; HEAD if not given. Changes that are not committed are not in it.
Environment:
  JOBS               compilers at the same time (4)
  SOURCE_DATE_EPOCH  time of all files in the archive (the time of COMMIT)
Needs podman, git, curl. Network: docker.io, deb.debian.org, download.qt.io and its mirrors.
U
}

QT=6.11.3
SUMS="46de0710b594945a5d446ae44354daa386141c6903c53781b2ca547bc62f8f8f  qtbase-everywhere-src-$QT.tar.xz
d86079425ec71eecbb05f4d20623b0a403a7d21a5cfa7efb9734ea3d538d801b  qtshadertools-everywhere-src-$QT.tar.xz
6d6db328a02ae3bb0b1e6944aeef8dfe44cd6b55ab59b1708bbf0400f5759cb5  qtdeclarative-everywhere-src-$QT.tar.xz"
# No OpenGL: the window is drawn by the processor, so no graphics driver is ever loaded.
QTBASE=(-DCMAKE_BUILD_TYPE=Release -DQT_BUILD_EXAMPLES=OFF -DQT_BUILD_TESTS=OFF
  -DFEATURE_opengl=OFF -DINPUT_opengl=no -DFEATURE_vulkan=OFF -DFEATURE_xcb=OFF -DFEATURE_xlib=OFF -DFEATURE_brotli=OFF
  -DFEATURE_icu=OFF -DFEATURE_glib=OFF -DFEATURE_openssl=OFF -DFEATURE_zstd=OFF -DFEATURE_system_pcre2=OFF
  -DFEATURE_system_zlib=OFF -DFEATURE_system_png=OFF -DFEATURE_system_harfbuzz=OFF
  -DFEATURE_system_doubleconversion=OFF -DFEATURE_system_freetype=ON -DFEATURE_fontconfig=ON
  -DQT_QPA_DEFAULT_PLATFORM=wayland)
QTDECLARATIVE=(-DFEATURE_qml_network=OFF)

# Every library the folder may hold, no more and no less, sorted.
libraries() {
  cat <<'L'
qt/lib/libQt6Core.so.6
qt/lib/libQt6DBus.so.6
qt/lib/libQt6Gui.so.6
qt/lib/libQt6Qml.so.6
qt/lib/libQt6QmlMeta.so.6
qt/lib/libQt6QmlModels.so.6
qt/lib/libQt6QmlWorkerScript.so.6
qt/lib/libQt6Quick.so.6
qt/lib/libQt6QuickControls2.so.6
qt/lib/libQt6QuickControls2Basic.so.6
qt/lib/libQt6QuickControls2BasicStyleImpl.so.6
qt/lib/libQt6QuickControls2Impl.so.6
qt/lib/libQt6QuickLayouts.so.6
qt/lib/libQt6QuickShapes.so.6
qt/lib/libQt6QuickTemplates2.so.6
qt/lib/libQt6WaylandClient.so.6
qt/plugins/platforms/libqoffscreen.so
qt/plugins/platforms/libqwayland.so
qt/plugins/wayland-decoration-client/libbradient.so
qt/plugins/wayland-shell-integration/libxdg-shell.so
qt/qml/QtQml/Models/libmodelsplugin.so
qt/qml/QtQml/WorkerScript/libworkerscriptplugin.so
qt/qml/QtQml/libqmlplugin.so
qt/qml/QtQuick/Controls/Basic/impl/libqtquickcontrols2basicstyleimplplugin.so
qt/qml/QtQuick/Controls/Basic/libqtquickcontrols2basicstyleplugin.so
qt/qml/QtQuick/Controls/impl/libqtquickcontrols2implplugin.so
qt/qml/QtQuick/Layouts/libqquicklayoutsplugin.so
qt/qml/QtQuick/Shapes/libqmlshapesplugin.so
qt/qml/QtQuick/Templates/libqtquicktemplates2plugin.so
qt/qml/QtQuick/libqtquick2plugin.so
L
}

# What the system itself must have; README names them.
host_libraries() {
  printf '%s\n' ld-linux-x86-64.so.2 libc.so.6 libdbus-1.so.3 libfontconfig.so.1 libfreetype.so.6 libgcc_s.so.1 \
    libm.so.6 libstdc++.so.6 libwayland-client.so.0 libwayland-cursor.so.0 libxkbcommon.so.0
}

# --- in the container ---

build_qt() {
  cd /b
  for m in qtbase qtshadertools qtdeclarative; do
    [[ -e $m.unpacked ]] && continue
    mkdir -p $m
    tar -xJf "/dl/$m-everywhere-src-$QT.tar.xz" -C $m --strip-components=1 --no-same-owner
    touch $m.unpacked
  done
  cmake -S qtbase -B build-qtbase -G Ninja -DCMAKE_INSTALL_PREFIX=/out/qt "${QTBASE[@]}"
  cmake --build build-qtbase --parallel "$JOBS"
  cmake --install build-qtbase >/dev/null
  # Built but not carried: qtdeclarative needs it to compile.
  for m in qtshadertools qtdeclarative; do
    x=()
    [[ $m == qtdeclarative ]] && x=(-- "${QTDECLARATIVE[@]}")
    mkdir -p build-$m
    (cd build-$m && /out/qt/bin/qt-configure-module /b/$m "${x[@]}")
    cmake --build build-$m --parallel "$JOBS"
    cmake --install build-$m >/dev/null
  done
}

# All ELF files that load something, below the folder $1.
dynamic() { find "$1" -type f \( -name '*.so*' -o -name crcr-gui \) -print0; }
needed() { dynamic "$1" | xargs -0 -n1 readelf -d | sed -n 's/.*(NEEDED).*\[\(.*\)\]/\1/p' | sort -u; }

pack() { # VERSION EPOCH
  local version=$1 epoch=$2 q=/out/qt o=/pack/crcr-portable d n t new
  export HOME=/tmp LANG=C.UTF-8 LC_ALL=C.UTF-8
  local common=(-G Ninja -DCMAKE_BUILD_TYPE=Release -DCMAKE_PREFIX_PATH=$q)
  [[ $(/pack/crcr --version) == "crcr $version" ]] || { echo "crcr is not version $version" >&2; return 1; }

  cmake -S /src/gui -B /tmp/tests "${common[@]}"
  cmake --build /tmp/tests --parallel "$JOBS"
  LD_LIBRARY_PATH=$q/lib ctest --test-dir /tmp/tests --output-on-failure

  # Not CMAKE_INSTALL_RPATH: Qt adds the program's folder and ../lib to it, and a library put there would be loaded.
  cmake -S /src/gui -B /tmp/gui "${common[@]}" -DCRCR_PORTABLE=ON -DCMAKE_SKIP_RPATH=ON \
    "-DCMAKE_EXE_LINKER_FLAGS=-Wl,-rpath,'\$ORIGIN/qt/lib'"
  cmake --build /tmp/gui --parallel "$JOBS" --target crcr-gui

  mkdir "$o" "$o/LICENSES"
  cp /pack/crcr /tmp/gui/crcr-gui /src/LICENSE /src/packaging/portable/README "$o/"
  for n in $(libraries | grep '^qt/plugins/'); do install -D "$q/${n#qt/}" "$o/$n"; done
  # The QML folders that our files import, directly or not.
  $q/libexec/qmlimportscanner -rootPath /src/gui/qml -importPath $q/qml >/tmp/imports.json
  python3 -c 'import json; print(*sorted({m["path"] for m in json.load(open("/tmp/imports.json")) if "path" in m}), sep="\n")' >/tmp/dirs
  while read -r d; do
    [[ $d == $q/qml/* ]] || continue
    t=$o/qt/qml/${d#"$q"/qml/}
    mkdir -p "$t"
    find "$d" -maxdepth 1 ! -type d ! -name '*.qmltypes' -exec cp -L {} "$t/" \;
  done </tmp/dirs
  mkdir -p "$o/qt/lib"
  new=1
  while [[ $new == 1 ]]; do
    new=0
    for n in $(needed "$o"); do
      if [[ -e $q/lib/$n && ! -e $o/qt/lib/$n ]]; then cp -L "$q/lib/$n" "$o/qt/lib/$n"; new=1; fi
    done
  done
  echo "Compare with the lists in build.sh; a line with + is new, with - is missing."
  diff -u <(libraries) <(cd "$o" && find . -name '*.so*' -printf '%P\n' | LC_ALL=C sort)
  diff -u <(host_libraries) <(needed "$o" | grep -v '^libQt6' | LC_ALL=C sort)
  dynamic "$o" | xargs -0 strip --strip-unneeded

  for n in LGPL-3.0-only GPL-3.0-only; do cp "/b/qtbase/LICENSES/$n.txt" "$o/LICENSES/"; done
  notices /b/qtbase /b/qtdeclarative >"$o/LICENSES/qt-notices.txt"
  find "$o" -type d -exec chmod 0755 {} +
  find "$o" -type f -exec chmod 0644 {} +
  chmod 0755 "$o/crcr" "$o/crcr-gui"
  tar -C /pack --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$epoch" --format=gnu -cf - crcr-portable |
    xz -6 --threads=1 >"/pack/crcr-portable-$version-x86_64.tar.xz"
}

# The notices of all parts of Qt that others wrote. Some of them are not in our files; a list too long does no harm.
notices() {
  python3 -I - "$@" <<'N'
import json, pathlib, sys
print("Parts of Qt written by others, from the qt_attribution.json files of its source.\n")
for module in map(pathlib.Path, sys.argv[1:]):
    for file in sorted(module.rglob("qt_attribution.json")):
        parts = json.loads(file.read_text("utf-8"), strict=False)
        for part in parts if isinstance(parts, list) else [parts]:
            if not set(part.get("QtParts") or ["libs"]) & {"libs", "plugins"}:
                continue
            owner = part.get("Copyright") or ""
            if part.get("CopyrightFile"):
                owner = (file.parent / part["CopyrightFile"]).read_text("utf-8", "replace")
            owner = "\n".join(owner) if isinstance(owner, list) else owner
            files = [file.parent / f for f in part.get("LicenseFiles") or [part.get("LicenseFile")] if f]
            if not files:
                words = part["LicenseId"].replace("(", " ").replace(")", " ").split()
                files = [module / "LICENSES" / f"{w}.txt" for w in words if w not in ("AND", "OR", "WITH")]
            print("=" * 100, f'{part["Name"]} {part.get("Version", "")}', part["LicenseId"], owner, "", sep="\n")
            for f in files:
                print(f.read_text("utf-8", "replace"))
N
}

# --- on the host ---

main() {
  case ${1-} in
  -h | --help) usage; exit ;;
  esac
  [[ $# == 2 || $# == 3 ]] || { usage >&2; exit 2; }
  source "$HERE/common.sh"
  local crcr repo tree epoch version pack recipe
  crcr=$(realpath -e "$2")
  repo=$(git -C "$HERE" rev-parse --show-toplevel)
  tree=$(git -C "$repo" rev-parse --verify "${3:-HEAD}^{tree}")
  epoch=${SOURCE_DATE_EPOCH:-$(git -C "$repo" show -s --format=%ct "${3:-HEAD}^{commit}")}
  [[ $epoch =~ ^[0-9]+$ ]] || die "SOURCE_DATE_EPOCH is not a number: $epoch"
  version=$(git -C "$repo" show "$tree:VERSION")
  [[ $version =~ ^[0-9A-Za-z.+~-]+$ ]] || die "unusable version: $version"
  open_work "$1"
  image build

  recipe=$(printf '%s\n' "$SUMS" "${QTBASE[*]}" "${QTDECLARATIVE[*]}")
  if [[ ! -e $WORK/out/qt.done ]]; then
    local sum file
    # Written before anything is unpacked: an interrupted build must not go on under another recipe.
    [[ -n $(ls -A "$WORK/b") ]] || printf '%s\n' "$recipe" >"$WORK/b/recipe"
    [[ -e $WORK/b/recipe && $(<"$WORK/b/recipe") == "$recipe" ]] ||
      die "$WORK holds a Qt build begun in another way; use a new working folder"
    while read -r sum file; do
      if [[ ! -e $WORK/dl/$file ]]; then
        curl -fL --proto '=https' --proto-redir '=https' -o "$WORK/dl/$file.part" \
          "https://download.qt.io/archive/qt/${QT%.*}/$QT/submodules/$file"
        mv "$WORK/dl/$file.part" "$WORK/dl/$file"
      fi
    done <<<"$SUMS"
    (cd "$WORK/dl" && sha256sum -c <<<"$SUMS") || die "a Qt archive in $WORK/dl is not the expected one"
    "${R[@]}" -v "$HERE:/pkg:ro" -v "$WORK/dl:/dl:ro" -v "$WORK/b:/b" -v "$WORK/out:/out" crcr-portable-build \
      bash /pkg/build.sh --inside build_qt
    printf '%s\n' "$recipe" >"$WORK/out/qt.done"
  fi
  [[ $(<"$WORK/out/qt.done") == "$recipe" ]] || die "$WORK holds a Qt built in another way; use a new working folder"

  pack=$(mktemp -d "$WORK/pack.XXXXXX")
  mkdir "$pack/src"
  git -C "$repo" archive --mtime="@$epoch" "$tree" | tar -x -C "$pack/src"
  cp "$crcr" "$pack/crcr"
  "${R[@]}" -e SOURCE_DATE_EPOCH="$epoch" -v "$pack/src:/src:ro" -v "$WORK/b:/b:ro" -v "$WORK/out:/out:ro" -v "$pack:/pack" \
    crcr-portable-build bash /src/packaging/portable/build.sh --inside pack "$version" "$epoch"
  sha256sum "$pack"/*.tar.xz
}

if [[ ${1-} == --inside ]]; then
  shift
  "$@"
else
  main "$@"
fi
