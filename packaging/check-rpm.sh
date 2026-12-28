#!/usr/bin/env bash
# Checks of the built rpm (task 0031). Usage: check-rpm.sh [--outside] RPM BUILD_FOLDER
# Default: checks 3-8 and 12. --outside: checks 9-11, which need user namespaces (a normal terminal).
# Nothing is installed: rpm -i and -e run only with --root on a folder made here.
set -uo pipefail
outside=; [ "${1:-}" = --outside ] && { outside=1; shift; }
[ $# = 2 ] && [ -f "$1" ] && [ -d "$2" ] || { echo "usage: $0 [--outside] RPM BUILD_FOLDER" >&2; exit 2; }
R=$(realpath "$1"); B=$(realpath "$2")
S=$(cd "$(dirname "$0")/.." && pwd)
V=$(cat "$S/VERSION")
T=$(mktemp -d --tmpdir crcr-check.XXXXXX) || exit 2
trap 'rm -rf "$T"' EXIT
U=$T/unpacked; mkdir "$U"
rpm2archive - <"$R" | tar -xz -C "$U" || { echo "cannot unpack $R" >&2; exit 2; }
failed=0; bad=
fail() { echo "  $*"; bad=1; }
check() { bad=; "check$1"; if [ "$bad" ]; then echo "FAIL $1"; failed=1; else echo "ok   $1"; fi; }

check3() { # the file list
    local files want l=/usr/share/licenses/crcr f c
    files=$(rpm -qpl "$R")
    want="/usr/bin/crcr
/usr/bin/crcr-gui
/usr/share/kio
/usr/share/kio/servicemenus
/usr/share/kio/servicemenus/crcr.desktop"
    diff <(grep -v "^$l\(/\|$\)" <<<"$files" | sort) <(sort <<<"$want") || fail "file list differs"
    # A licence for each crate of the build, Rust's own texts and the notice of musl.
    for c in lexopt libc rustix serde serde_json toml; do
        grep -q "^$l/$c-[0-9][^/]*/" <<<"$files" || fail "no licence of $c"
    done
    for f in LICENSE rust/COPYRIGHT-library.html rust/licenses/MIT.txt rust/licenses/Apache-2.0.txt; do
        grep -qx "$l/$f" <<<"$files" || fail "no $f"
    done
    grep -q "musl libc" "$U$l/rust/COPYRIGHT-library.html" 2>/dev/null || fail "no notice of musl"
}

check4() { # no scriptlet, no trigger
    local out
    out=$(rpm -qp --scripts --triggers --filetriggers "$R") || fail "rpm failed"
    [ -z "$out" ] || fail "$out"
}

# Every package that installing the given ones brings, as seen on this host.
closure() {
    local todo seen=
    todo=$(rpm -q --qf '%{NAME}\n' --whatprovides "$@" 2>/dev/null | grep -v ' ' | sort -u)
    while [ "$todo" ]; do
        seen=$(printf '%s\n' $seen $todo | sort -u)
        todo=$(rpm -q --qf '%{NAME}\n' --whatprovides \
            $(rpm -q --requires $todo | awk '!/^rpmlib/ && !/^\(/ {print $1}' | sort -u) 2>/dev/null |
            grep -v ' ' | sort -u | comm -23 - <(echo "$seen"))
    done
    echo "$seen"
}

check5() { # every tool that crcr starts is covered by a dependency
    local requires recommends all tools t cap
    requires=$(rpm -qp --requires "$R"); recommends=$(rpm -qp --recommends "$R")
    while read -r cap; do
        rpm -q --whatprovides "${cap%% *}" >/dev/null || fail "no provider on this host: $cap"
    done < <(grep -v '^rpmlib(' <<<"$requires")
    grep -qx 'bubblewrap >= 0.12.0' <<<"$requires" || fail "bubblewrap >= 0.12.0 not required"
    grep -qx 'qt6-qtdeclarative' <<<"$requires" || fail "qt6-qtdeclarative not required"
    all=$(closure $(grep -v '^rpmlib(' <<<"$requires" | awk '{print $1}'))
    # Test code is not looked at: files of tests, and all below an inline `mod tests {`.
    tools=$(find "$S/src" -name '*.rs' ! -name 'tests.rs' ! -path '*/tests/*' -exec awk \
        'FNR==1{t=0} /^mod [a-z_]+ \{/{t=1} !t' {} + |
        grep -oE '(\bfind\(|Command::new\()"[A-Za-z0-9_.-]+"|"/usr/bin/[A-Za-z0-9_.-]+' |
        sed 's,.*[/"(]\([A-Za-z0-9_.-]\+\)"\?$,\1,' | sort -u)
    [ "$tools" ] || fail "no tool found in $S/src"
    for t in $tools; do
        case $t in
            bwrap) need "$requires" bubblewrap ;;
            sh) need "$requires" /usr/bin/sh ;;
            pasta) need "$requires" passt ;;
            nft) need "$requires" nftables ;;
            pipewire | wireplumber) need "$requires" "$t" ;;
            pactl | pacat) need "$requires" pulseaudio-utils ;;
            wine) need "$recommends" wine ;;
            Xwayland) need "$recommends" xorg-x11-server-Xwayland ;;
            gio) need "$all" glib2 ;;                 # comes with the libraries of the window
            env | stat | true) need "$all" coreutils ;;
            python3 | crcr) ;;                        # Proton's, from Steam; crcr itself
            *) fail "tool without a row: $t" ;;
        esac
    done
}
need() { grep -q "^$2\( \|$\)" <<<"$1" || fail "$2 missing (for $t)"; }

check6() { # the unpacked program runs
    [ "$("$U/usr/bin/crcr" --version)" = "crcr $V" ] || fail "--version is not 'crcr $V'"
    [ "$("$U/usr/bin/crcr" --help | wc -l)" -gt 3 ] || fail "--help"
}

check7() { # static crcr, no build path in the window
    local out
    out=$(readelf -ld "$U/usr/bin/crcr") || fail "readelf crcr"
    grep -qE 'INTERP|NEEDED' <<<"$out" && fail "crcr is not static"
    out=$(readelf -ld "$U/usr/bin/crcr-gui") || fail "readelf crcr-gui"
    grep -E 'RPATH|RUNPATH' <<<"$out" && fail "crcr-gui has a run path"
}

check8() { # no name of the builder inside
    local f name n
    for f in "$U/usr/bin/crcr" "$U/usr/bin/crcr-gui"; do
        for name in "$HOME" "$B"; do
            n=$(grep -acF -- "$name" "$f")
            [ "$n" = 0 ] || fail "${f##*/}: $n lines with $name"
        done
    done
}

check9() { # the window starts with the host's Qt and runs the crcr beside it
    local w=$T/w rc
    mkdir -p "$w/bin" "$w/home" "$w/run"; chmod 700 "$w/run"
    cp "$U/usr/bin/crcr-gui" "$w/bin/"
    printf '#!/bin/sh\necho "$*" >>%s/called\nexec %s/usr/bin/crcr "$@"\n' "$w" "$U" >"$w/bin/crcr"
    chmod +x "$w/bin/crcr"; cp /usr/bin/true "$w/home/true"
    timeout 20 bwrap --ro-bind / / --bind "$w" "$w" --proc /proc --dev /dev --unshare-net --die-with-parent -- \
        env -i HOME="$w/home" XDG_RUNTIME_DIR="$w/run" QT_QPA_PLATFORM=offscreen QT_QUICK_BACKEND=software \
        QT_FORCE_STDERR_LOGGING=1 QML_IMPORT_TRACE=1 timeout 10 "$w/bin/crcr-gui" "$w/home/true" >"$w/log" 2>&1
    rc=$?
    [ $rc = 124 ] || fail "the window did not stay up: exit $rc"
    grep -q -- '--plan' "$w/called" 2>/dev/null || fail "the crcr beside it was not asked"
    for m in QtQuick/Controls/Basic/qmldir QtQuick/Layouts/qmldir; do
        grep -q "/usr/lib64/qt6/qml/$m" "$w/log" || fail "host's $m not loaded"
    done
    grep -m5 -iE 'is not installed|could not (find|load)|cannot load|failed to load|\.qml:[0-9]+' "$w/log" &&
        fail "QML or plugin error"
}

check10() { # init and run of a copied /usr/bin/true
    local w=$T/r out rc
    mkdir -p "$w/home/box" "$w/config" "$w/data" "$w/run"; chmod 700 "$w/run"
    cp /usr/bin/true "$w/home/box/true"
    local e=(env -i HOME="$w/home" XDG_CONFIG_HOME="$w/config" XDG_DATA_HOME="$w/data" XDG_RUNTIME_DIR="$w/run" LANG=C.UTF-8)
    for args in "init $w/home/box" "run --plan $w/home/box/true" "run $w/home/box/true"; do
        out=$("${e[@]}" timeout 60 "$U/usr/bin/crcr" $args 2>&1); rc=$?
        echo "  crcr $args -> $rc"; echo "$out" | sed 's/^/    /'
        [ $rc = 0 ] || fail "crcr ${args%% *} failed"
    done
    "${e[@]}" timeout 30 "$U/usr/bin/crcr" stop "$w/home/box" >/dev/null 2>&1
}

check11() { # install and remove in a folder of its own: the user's data stays
    local d=$T/root before
    mkdir -p "$d/home/u/box/.crcr" "$d/home/u/.config/crcr" "$d/home/u/.local/share/crcr"
    echo tags >"$d/home/u/box/.crcr/tags.toml"; echo program >"$d/home/u/box/a.exe"
    echo list >"$d/home/u/.config/crcr/sandboxes.toml"; echo data >"$d/home/u/.local/share/crcr/state"
    before=$(cd "$d/home" && find . -type f -exec sha256sum {} + | sort)
    unshare -r rpm --root "$d" --noplugins --nodeps -i "$R" || fail "rpm -i"
    [ -x "$d/usr/bin/crcr" ] || fail "not installed below $d"
    unshare -r rpm --root "$d" --noplugins --nodeps -e crcr || fail "rpm -e"
    [ "$(cd "$d/home" && find . -type f -exec sha256sum {} + | sort)" = "$before" ] || fail "user data changed"
    for f in usr/bin/crcr usr/bin/crcr-gui usr/share/kio/servicemenus/crcr.desktop usr/share/licenses/crcr; do
        [ ! -e "$d/$f" ] || fail "$f is left"
    done
}

check12() { # the host's Qt files the window needs are brought by Requires
    local all f p
    all=$(closure $(rpm -qp --requires "$R" | awk '!/^rpmlib/ {print $1}'))
    for f in plugins/platforms/libqwayland.so qml/QtQuick/Layouts/qmldir qml/QtQuick/Controls/Basic/qmldir; do
        p=$(rpm -qf --qf '%{NAME}' "/usr/lib64/qt6/$f") || { fail "not on this host: $f"; continue; }
        if grep -qx "$p" <<<"$all"; then echo "  $f: $p"; else fail "$f: $p is not brought by Requires"; fi
    done
}

if [ "$outside" ]; then list="9 10 11"; else list="3 4 5 6 7 8 12"; fi
for n in $list; do check "$n"; done
exit $failed
