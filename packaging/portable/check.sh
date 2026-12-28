#!/bin/bash
# Checks an archive of build.sh in clean Debian 12 and Fedora 44 containers. See README.
set -euo pipefail
HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)

usage() {
  cat <<'U'
Usage: check.sh WORK ARCHIVE

  WORK     the working folder of build.sh, with its Qt; the check works in a new folder WORK/check.XXXXXX
  ARCHIVE  crcr-portable-*.tar.xz, still in the folder where build.sh made it (its source lies there too)
Most checks also run on something broken on purpose and must then fail: a line "red" is such a check.
Without one: T3 qml-path, T7.
Prints one line per check; ends with 0 only if all came out as expected.
Environment: JOBS, compilers at the same time (4).
Needs podman. Network, only for the images: docker.io, deb.debian.org, registry.fedoraproject.org, Fedora mirrors.
U
}

FAILS=0
# expect ok|red NAME COMMAND...: the command prints why it fails.
expect() {
  local want=$1 name=$2 got=ok why
  shift 2
  why=$("$@" 2>&1) || got=red
  why=$(tail -n 1 <<<"$why" | cut -c1-150)
  if [[ $got == "$want" ]]; then
    echo "pass  $SYSTEM  $name: $got${why:+ ($why)}"
  else
    echo "FAIL  $SYSTEM  $name: $got, expected $want${why:+ ($why)}"
    FAILS=$((FAILS + 1))
  fi
}
finish() { ((FAILS == 0)) || { echo "$SYSTEM: $FAILS failed"; exit 1; }; }

# --- in the containers; /c is the folder of this check ---

variants() { # the broken programs and the planted library
  export HOME=/tmp LANG=C.UTF-8
  local common=(-G Ninja -DCMAKE_BUILD_TYPE=Release -DCMAKE_PREFIX_PATH=/out/qt)
  make_one() { # NAME SOURCE SWITCHES...
    cmake -S "$2" -B "/tmp/$1" "${common[@]}" "${@:3}"
    cmake --build "/tmp/$1" --parallel "$JOBS" --target crcr-gui
    cp "/tmp/$1/crcr-gui" "/c/bins/$1"
  }
  local rpath="-DCMAKE_EXE_LINKER_FLAGS=-Wl,-rpath,'\$ORIGIN/qt/lib'"
  # Without the lines in main.cpp, and with the RUNPATH that CMake and Qt make.
  make_one plain /src/gui -DCMAKE_BUILD_WITH_INSTALL_RPATH=ON '-DCMAKE_INSTALL_RPATH=$ORIGIN/qt/lib'
  make_one norpath /src/gui -DCRCR_PORTABLE=ON -DCMAKE_SKIP_RPATH=ON
  cp -r /src /tmp/changed
  sed -i 's|QCoreApplication::applicationDirPath() + "/crcr"|QStringLiteral("crcr")|' /tmp/changed/gui/src/crcr.cpp
  ! cmp -s /src/gui/src/crcr.cpp /tmp/changed/gui/src/crcr.cpp
  make_one path /tmp/changed/gui -DCRCR_PORTABLE=ON -DCMAKE_SKIP_RPATH=ON "$rpath"

  mkdir /tmp/planted
  cp /pkg/planted.cpp /tmp/planted/
  cd /tmp/planted
  local iid name key
  while read -r name iid key; do
    echo "{ \"Keys\": [ \"$key\" ] }" >planted.json
    /out/qt/libexec/moc "-DPLANTED_IID=\"$iid\"" planted.cpp -o planted.moc
    g++ -std=c++17 -shared -fPIC "-DPLANTED_IID=\"$iid\"" -I. -I/out/qt/include -I/out/qt/include/QtCore planted.cpp \
      -o "/c/bins/$name.so" -L/out/qt/lib -lQt6Core -ldl
  done <<'L'
platform org.qt-project.Qt.QPA.QPlatformIntegrationFactoryInterface.5.3 planted
image org.qt-project.Qt.QImageIOHandlerFactoryInterface planted
L
}

# gui SECONDS FOLDER VAR=VALUE...: runs the window; sets alive, code; leaves /t/log and /t/maps.
gui() {
  local seconds=$1 folder=$2 pid
  shift 2
  : >/t/maps
  env -i PATH=/usr/bin:/bin HOME="$HOME" XDG_RUNTIME_DIR="$XDG_RUNTIME_DIR" LANG=C.UTF-8 QT_FORCE_STDERR_LOGGING=1 "$@" \
    "$folder/crcr-gui" /t/x.exe >/t/log 2>&1 &
  pid=$!
  alive=no
  for ((i = 0; i < seconds * 4; i++)); do
    sleep 0.25
    kill -0 "$pid" 2>/dev/null || break
  done
  if kill -0 "$pid" 2>/dev/null; then
    alive=yes
    cp "/proc/$pid/maps" /t/maps
    kill "$pid"
  fi
  code=0
  wait "$pid" 2>/dev/null || code=$?
}
must_live() { [[ $alive == yes ]] || { grep -v '^\[' /t/log | tail -n 5 | tr '\n' ' '; echo "ended with $code"; return 1; }; }
hash_of() { (cd "$1" && find . -type f -exec sha256sum {} + | sort | sha256sum); }

t1_offscreen() {
  local before
  before=$(hash_of "$1")
  gui 5 "$1" QT_QPA_PLATFORM=offscreen
  must_live || return 1
  [[ ! -s /t/log ]] || { cat /t/log; return 1; }
  [[ $(hash_of "$1") == "$before" ]] || { echo "the folder changed"; return 1; }
}
t1_wayland() {
  local before word
  before=$(hash_of "$1")
  gui 5 "$1" WAYLAND_DISPLAY=s1 WAYLAND_DEBUG=1
  must_live || return 1
  for word in get_toplevel create_buffer commit; do
    grep -q "$word" /t/log || { echo "no $word was sent"; return 1; }
  done
  [[ $(hash_of "$1") == "$before" ]] || { echo "the folder changed"; return 1; }
}
no_wayland() { # FOLDER LANGUAGE WORDS
  gui 5 "$1" CRCR_LANG="$2"
  [[ $code == 3 ]] || { echo "ended with $code"; return 1; }
  [[ $(wc -l </t/log) == 1 ]] && grep -qF "$3" /t/log || { cat /t/log; return 1; }
}
t2() { # FOLDER VAR=VALUE...
  gui 3 "$1" QT_QPA_PLATFORM=offscreen "${@:2}"
  must_live || return 1
  ! grep libQt6 /t/maps | grep -vF "$1/qt/" | grep -o '/.*' || return 1
  grep -qF "$1/qt/lib/libQt6Core" /t/maps || { echo "libQt6Core of the folder is not in use"; return 1; }
}

PLANTED="qt.conf qt6.conf platforms imageformats Crcr QtQuick Basic plugin-path qml-plugin-path qml-plugin-cwd bare takeout-platform takeout-shell libstdc++ up-libstdc++"
# t3 PROGRAM CASE: fails if planted code was loaded.
t3() {
  local top=/t/t3 g="/t/t3/a b#%20:ї/crcr-portable" std p=offscreen x=() found
  rm -rf "$top"
  mkdir -p "${g%/*}"
  cp -r "$GOOD" "$g"
  cp "$1" "$g/crcr-gui"
  std=$(ls /usr/lib/x86_64-linux-gnu/libstdc++.so.6 /usr/lib64/libstdc++.so.6 2>/dev/null | head -n 1)
  module() {
    mkdir -p "$1"
    cp /c/bins/image.so "$1/libplantedqml.so"
    printf 'module %s\nplugin plantedqml\n' "$2" >"$1/qmldir"
  }
  platform() { mkdir -p "$1" && cp /c/bins/platform.so "$1/libplanted.so"; }
  plugins() { # FOLDER: a planted library under the name of every QML plugin that is carried
    local name
    mkdir -p "$1"
    while read -r name; do cp /c/bins/image.so "$1/$name"; done < <(find "$g/qt/qml" -name '*.so' -printf '%f\n')
  }
  mkdir "$top/cwd"
  cd "$top/cwd"
  case $2 in
  nothing) ;;
  qt.conf | qt6.conf)
    printf '[Paths]\nPrefix=evil\n' >"$g/$2"
    platform "$g/evil/plugins/platforms"
    p="planted;offscreen" ;;
  platforms) platform "$g/platforms"; p="planted;offscreen" ;;
  imageformats) mkdir "$g/imageformats"; cp /c/bins/image.so "$g/imageformats/libplanted.so" ;;
  Crcr)
    mkdir "$g/Crcr"
    printf 'module Crcr\nMain 1.0 Main.qml\n' >"$g/Crcr/qmldir"
    printf 'import QtQml\nQtObject { Component.onCompleted: console.warn("PLANTED-QML") }\n' >"$g/Crcr/Main.qml" ;;
  QtQuick) module "$g/QtQuick" QtQuick ;;
  Basic) module "$g/QtQuick/Controls/Basic" QtQuick.Controls.Basic ;;
  plugin-path) platform "$top/other/platforms"; p="planted;offscreen"; x=(QT_PLUGIN_PATH="$top/other") ;;
  qml-path) module "$top/other/QtQuick" QtQuick; x=(QML_IMPORT_PATH="$top/other" QML2_IMPORT_PATH="$top/other") ;;
  qml-plugin-path) plugins "$top/other"; x=(QML_PLUGIN_PATH="$top/other") ;;
  qml-plugin-cwd) plugins "$top/cwd"; x=(QML_PLUGIN_PATH=.) ;;
  # No variable: a bare library in the current folder and beside the program.
  bare) plugins "$top/cwd"; plugins "$g" ;;
  # The real part is gone from qt/ and lies beside the program instead.
  takeout-platform) mv "$g/qt/plugins/platforms" "$g/" ;;
  takeout-shell) mv "$g/qt/plugins/wayland-shell-integration" "$g/"; p= ;;
  libstdc++) cp "$std" "$g/" ;;
  up-libstdc++) mkdir "$g/../lib"; cp "$std" "$g/../lib/" ;;
  *) echo "no such case: $2"; return 1 ;;
  esac
  rm -f /t/mark
  gui 3 "$g" WAYLAND_DISPLAY=s1 QT_QPA_PLATFORM="$p" MARK=/t/mark "${x[@]}"
  found=$( (cat /t/mark; grep -o PLANTED-QML /t/log; awk '$2 ~ /x/' /t/maps | grep -o "$top/.*" |
    grep -vE '/crcr-portable/(qt/|crcr-gui$)') 2>/dev/null | head -n 1) || true
  [[ -z $found ]] || { echo "loaded ${found##*/}"; return 1; }
  # A window that did not start proves nothing, but without its own part it must not start.
  [[ $2 == takeout-* && $alive == no ]] || must_live
}

# t4 PROGRAM direct|link|missing: which `crcr` the window starts, and with which QT_PLUGIN_PATH.
t4() {
  local g=/t/t4/crcr-portable start=/t/t4/crcr-portable want="beside /users/own"
  rm -rf /t/t4 /t/mark
  mkdir -p /t/t4/path /t/t4/link
  cp -r "$GOOD" "$g"
  cp "$1" "$g/crcr-gui"
  printf '#!/bin/sh\necho "beside $QT_PLUGIN_PATH" >>/t/mark\n' >"$g/crcr"
  printf '#!/bin/sh\necho "from PATH" >>/t/mark\n' >/t/t4/path/crcr
  chmod 0755 "$g/crcr" /t/t4/path/crcr
  case $2 in
  link) ln -s "$g/crcr-gui" /t/t4/link/crcr-gui; start=/t/t4/link ;;
  missing) rm "$g/crcr"; want= ;;
  esac
  gui 3 "$start" QT_QPA_PLATFORM=offscreen PATH=/t/t4/path:/usr/bin:/bin QT_PLUGIN_PATH=/users/own
  must_live || return 1
  [[ $(sort -u /t/mark 2>/dev/null) == "$want" ]] || { sort -u /t/mark; return 1; }
}

t5() { # FOLDER on a file system mounted noexec
  local out code=0
  out=$(QT_QPA_PLATFORM=offscreen timeout 3 "$1/crcr-gui" /t/x.exe 2>&1) || code=$?
  [[ $code == 126 && $out == *"Permission denied"* ]] || { echo "ended with $code $out"; return 1; }
}

in_system() { # NAME: checks 1 to 5
  SYSTEM=$1
  GOOD="/p/a b#%20:ї/crcr-portable"
  export HOME=/t/home XDG_RUNTIME_DIR=/t/run LANG=C.UTF-8
  mkdir -p "$HOME"
  mkdir -m 700 "$XDG_RUNTIME_DIR"
  printf MZ >/t/x.exe
  # find ends with 1 on folders it may not read.
  [[ -z $(find / -xdev -name 'libQt6*' 2>/dev/null || true) ]] || { echo "$SYSTEM has its own Qt 6"; exit 1; }

  local backend="--backend=headless --renderer=pixman" i c bad=/t/bad
  [[ $(weston --version) != *" 10."* ]] || backend="--backend=headless-backend.so --use-pixman"
  # shellcheck disable=SC2086
  weston $backend --socket=s1 --idle-time=0 >/t/weston 2>&1 &
  for ((i = 0; i < 60; i++)); do [[ -S /t/run/s1 ]] && break; sleep 0.25; done
  [[ -S /t/run/s1 ]] || { cat /t/weston; exit 1; }

  expect ok "T1 offscreen" t1_offscreen "$GOOD"
  expect ok "T1 Wayland" t1_wayland "$GOOD"
  cp -r "$GOOD" $bad; rm $bad/qt/plugins/platforms/libqwayland.so
  expect red "T1 without libqwayland.so" t1_wayland $bad
  rm -rf $bad; cp -r "$GOOD" $bad; rm $bad/qt/lib/libQt6QuickLayouts.so.6
  expect red "T1 without one library" t1_offscreen $bad
  rm -rf $bad

  expect ok "T1 no Wayland, English" no_wayland "$GOOD" en "needs a Wayland desktop"
  expect ok "T1 no Wayland, Ukrainian" no_wayland "$GOOD" uk "потрібен робочий стіл Wayland"
  cp -r "$GOOD" $bad; cp /c/bins/plain $bad/crcr-gui
  expect red "T1 no Wayland, plain program" no_wayland $bad en "needs a Wayland desktop"
  rm -rf $bad

  expect ok "T2 only the carried Qt" t2 "$GOOD"

  for c in nothing qml-path $PLANTED; do expect ok "T3 $c" t3 "$GOOD/crcr-gui" "$c"; done
  expect ok "T3 nothing, plain program" t3 /c/bins/plain nothing
  for c in $PLANTED; do expect red "T3 $c, plain program" t3 /c/bins/plain "$c"; done
  rm -rf /t/t3

  for c in direct link missing; do expect ok "T4 crcr, $c" t4 "$GOOD/crcr-gui" $c; done
  for c in direct missing; do expect red "T4 crcr, $c, program that searches PATH" t4 /c/bins/path $c; done
  rm -rf /t/t4

  cp -r "$GOOD" /noexec/; cp -r "$GOOD" /t/exec
  expect ok "T5 noexec" t5 /noexec/crcr-portable
  expect red "T5 without noexec" t5 /t/exec
  finish
}

in_fedora_qt() { # checks 2 and 7 where the system has a Qt 6 of its own
  SYSTEM=fedora-qt GOOD="/p/a b#%20:ї/crcr-portable"
  export HOME=/t/home XDG_RUNTIME_DIR=/t/run LANG=C.UTF-8
  mkdir -p "$HOME"
  mkdir -m 700 "$XDG_RUNTIME_DIR"
  printf MZ >/t/x.exe
  expect ok "T2 only the carried Qt" t2 "$GOOD"
  cp -r "$GOOD" /t/bad; cp /c/bins/norpath /t/bad/crcr-gui
  expect red "T2 without RUNPATH" t2 /t/bad
  cp -r "$GOOD/qt/lib" /t/other
  expect red "T2 without RUNPATH, a Qt of the same build elsewhere" t2 /t/bad LD_LIBRARY_PATH=/t/other
  rm -rf /t/bad
  t7() {
    cmake -S /src/gui -B /t/b -G Ninja -DCMAKE_BUILD_TYPE=Release && cmake --build /t/b --parallel "$JOBS" &&
      ctest --test-dir /t/b --output-on-failure
  }
  expect ok "T7 window tests with Fedora's Qt" t7
  finish
}

# t6 ARCHIVE: what the archive holds.
t6() {
  local top=/t/t6 f bad
  rm -rf $top
  mkdir $top
  bad=$(tar --numeric-owner -tvf "$1" | grep -vE '^(-rw-r--r--|-rwxr-xr-x|drwxr-xr-x) 0/0 ') || true
  [[ -z $bad ]] || { echo "$bad"; return 1; }
  tar -xf "$1" -C $top
  cd $top/crcr-portable || return 1
  while IFS= read -r -d '' f; do
    [[ $(head -c 4 "$f" | od -An -c | tr -d ' ') != 177ELF ]] || echo "${f#./}"
  done < <(find . -type f -print0) | LC_ALL=C sort >/t/elf
  diff <( (echo crcr; echo crcr-gui; bash /src/packaging/portable/build.sh --inside libraries) | LC_ALL=C sort) /t/elf || return 1
  for f in LICENSE README LICENSES/LGPL-3.0-only.txt LICENSES/GPL-3.0-only.txt LICENSES/qt-notices.txt; do
    [[ -s $f ]] || { echo "$f is missing"; return 1; }
  done
  [[ $(readelf -d crcr-gui | grep -E 'R(UN)?PATH') == *'(RUNPATH)'*'[$ORIGIN/qt/lib]' ]] ||
    { readelf -d crcr-gui | grep -E 'R(UN)?PATH'; return 1; }
  ! readelf -l crcr | grep INTERP || { echo "crcr is not static"; return 1; }
  # Debian 12 has glibc 2.36 and the libstdc++ of GCC 12.
  for f in GLIBC_2.36 GLIBCXX_3.4.30 CXXABI_1.3.13; do
    bad=$(grep -v '^crcr$' /t/elf | xargs -d '\n' objdump -T | grep -oE "\b${f%_*}_[0-9.]+" | cat - <(echo "$f") | sort -uV | tail -n 1)
    [[ $bad == "$f" ]] || { echo "needs $bad"; return 1; }
  done
}

in_build() { # checks 6 and 7
  SYSTEM=build
  export HOME=/tmp LANG=C.UTF-8
  local archive=$1 base=/t/base
  again() { tar -C $base --owner=0 --group=0 -cf /t/bad.tar crcr-portable; rm -rf $base; mkdir $base; tar -xf "$archive" -C $base; }
  mkdir $base
  tar -xf "$archive" -C $base
  expect ok "T6 the archive" t6 "$archive"
  ln -s crcr $base/crcr-portable/link; again
  expect red "T6 with a link" t6 /t/bad.tar
  cp /c/bins/image.so $base/crcr-portable/qt/plugins/platforms/; again
  expect red "T6 with one library more" t6 /t/bad.tar
  rm $base/crcr-portable/LICENSES/GPL-3.0-only.txt; again
  expect red "T6 without a licence" t6 /t/bad.tar
  cp /c/bins/plain $base/crcr-portable/crcr-gui; again
  expect red "T6 with the RUNPATH of CMake" t6 /t/bad.tar
  cp /c/bins/fedora.so $base/crcr-portable/qt/lib/libQt6Core.so.6; again
  expect red "T6 with a library built on Fedora 44" t6 /t/bad.tar
  t7() {
    cmake -S /src/gui -B /t/b -G Ninja -DCMAKE_BUILD_TYPE=Release -DCMAKE_PREFIX_PATH=/out/qt &&
      cmake --build /t/b --parallel "$JOBS" && LD_LIBRARY_PATH=/out/qt/lib ctest --test-dir /t/b --output-on-failure
  }
  expect ok "T7 window tests with the carried Qt" t7
  finish
}

# --- on the host ---

main() {
  case ${1-} in
  -h | --help) usage; exit ;;
  esac
  [[ $# == 2 ]] || { usage >&2; exit 2; }
  source "$HERE/common.sh"
  local archive src check s failed=0 script=/pkg/check.sh
  archive=$(realpath -e "$2")
  src=$(dirname "$archive")/src
  [[ $archive != *[,:]* && -d $src ]] || die "no source beside the archive: $src"
  open_work "$1"
  [[ -e $WORK/out/qt.done ]] || die "$WORK holds no Qt; build.sh makes it"
  for s in build debian fedora fedora-qt; do image "$s"; done

  check=$(mktemp -d "$WORK/check.XXXXXX")
  chmod 0755 "$check" # mktemp keeps other users out
  mkdir "$check/bins"
  tar -xf "$archive" -C "$check"
  # The checks run as an ordinary user of the container.
  local all=(-v "$HERE:/pkg:ro" --mount "type=bind,src=$src,dst=/src,ro" --tmpfs /t:rw,exec,mode=1777,size=2g)
  "${R[@]}" "${all[@]}" -v "$check:/c" -v "$WORK/out:/out:ro" crcr-portable-build bash $script --inside variants
  "${R[@]}" "${all[@]}" -v "$check:/c" crcr-portable-fedora-qt cp -L /usr/lib64/libQt6Core.so.6 /c/bins/fedora.so

  all+=(--user 1000:1000 --mount "type=bind,src=$check,dst=/c,ro"
    --mount "type=bind,src=$check/crcr-portable,dst=/p/a b#%20:ї/crcr-portable,ro")
  for s in debian fedora; do
    "${R[@]}" "${all[@]}" --tmpfs /noexec:rw,noexec,mode=1777 "crcr-portable-$s" bash $script --inside in_system $s || failed=1
  done
  "${R[@]}" "${all[@]}" crcr-portable-fedora-qt bash $script --inside in_fedora_qt || failed=1
  "${R[@]}" "${all[@]}" -v "$WORK/out:/out:ro" --mount "type=bind,src=$archive,dst=/archive.tar.xz,ro" crcr-portable-build \
    bash $script --inside in_build /archive.tar.xz || failed=1
  ((failed == 0)) || die "some checks failed"
  echo "All checks passed. Containers only: no real desktop was used."
}

if [[ ${1-} == --inside ]]; then
  shift
  "$@"
else
  main "$@"
fi
