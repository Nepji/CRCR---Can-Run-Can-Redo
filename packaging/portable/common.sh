# Sourced by build.sh and check.sh. Rootless podman that keeps all its files in the working folder.
die() { echo "${0##*/}: $*" >&2; exit 1; }

# open_work FOLDER: sets WORK, P (podman) and R (podman run without network, host sockets or rights).
open_work() {
  # podman splits its mount options at these
  [[ $1 != *[,:$'\n']* ]] || die "the working folder must not hold ',' or ':' in its path: $1"
  mkdir -p "$1"
  WORK=$(realpath "$1")
  [[ $WORK != *[,:$'\n']* ]] || die "the working folder must not hold ',' or ':' in its path: $WORK"
  mkdir -p "$WORK"/{dl,out,b} "$WORK"/podman/{root,run,tmp,data,config,cache}
  mkdir -p -m 700 "$WORK/podman/xdg"
  export XDG_DATA_HOME="$WORK/podman/data" XDG_CONFIG_HOME="$WORK/podman/config" XDG_CACHE_HOME="$WORK/podman/cache" \
    XDG_RUNTIME_DIR="$WORK/podman/xdg" TMPDIR="$WORK/podman/tmp"
  unset DISPLAY WAYLAND_DISPLAY DBUS_SESSION_BUS_ADDRESS
  P=(nice -n 19 podman --root "$WORK/podman/root" --runroot "$WORK/podman/run" --tmpdir "$WORK/podman/tmp"
    --storage-driver overlay --cgroup-manager cgroupfs --events-backend none)
  R=("${P[@]}" run --rm --init --network=none --cgroups=disabled --log-driver=none --cap-drop=all
    --security-opt no-new-privileges --security-opt label=disable -e JOBS="${JOBS:-4}")
}

# image STAGE: builds one stage of the Containerfile; needs the network the first time.
image() {
  "${P[@]}" build --security-opt label=disable --target "$1" -t "crcr-portable-$1" -f "$HERE/Containerfile" "$HERE"
}
