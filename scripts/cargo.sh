#!/bin/sh
# Run cargo with the pinned Zig first on PATH, fetching it and the pinned
# Ghostty source on first use. Use this instead of plain `cargo` for builds:
# libghostty-vt's build script runs whichever `zig` is on PATH.
set -eu

root=$(cd "$(dirname "$0")/.." && pwd)
# Git Bash reports a folder it was started in as C:/… (an IDE's or agent's
# shell is), and C: would split the PATH entry below at its colon, so a
# cold build's `zig build` wasn't found. cygpath gives the /c/… form.
if command -v cygpath >/dev/null 2>&1; then
    root=$(cygpath -u "$root")
fi
"$root/scripts/fetch-zig.sh" >/dev/null
"$root/scripts/fetch-ghostty.sh" >/dev/null
"$root/scripts/prefetch-zig-deps.sh" >/dev/null

# libghostty-vt-sys compiles Ghostty in Zig Debug mode for a dev build,
# which turns on Ghostty's slow_runtime_safety: every new scrollback page
# is re-verified cell by cell, and heavy output can stall tai for minutes.
# Use ReleaseSafe for dev builds instead; it keeps Zig's safety checks.
# Release builds keep the build script's default (ReleaseFast), and an
# exported LIBGHOSTTY_VT_SYS_OPTIMIZE wins. See
# docs/lessons/libghostty-vt-pitfalls.md.
release=false
gui=false
prev=
for arg in "$@"; do
    # Arguments after `--` belong to the program, not to cargo.
    [ "$arg" = -- ] && break
    case $arg in
    -r | --release | --profile=release*) release=true ;;
    release*) [ "$prev" = --profile ] && release=true ;;
    --features=*gui* | --all-features) gui=true ;;
    *gui*) [ "$prev" = --features ] || [ "$prev" = -F ] && gui=true ;;
    esac
    prev=$arg
done
if [ "$release" = false ] && [ -z "${LIBGHOSTTY_VT_SYS_OPTIMIZE:-}" ]; then
    LIBGHOSTTY_VT_SYS_OPTIMIZE=ReleaseSafe
    export LIBGHOSTTY_VT_SYS_OPTIMIZE
fi

# libghostty-vt-sys's build script doesn't watch the Ghostty source, so a
# new pin or patch would leave the old library in the target directory.
# Rebuild it once whenever the checkout's HEAD changes.
# The stamp lives in the target directory, since each one holds its own build.
ghostty_head=$(git -C "${GHOSTTY_SOURCE_DIR:-$root/.local/ghostty}" rev-parse HEAD)
target_dir=${CARGO_TARGET_DIR:-$root/target}
built="$target_dir/.tai-ghostty-head"
if [ "$(cat "$built" 2>/dev/null || true)" != "$ghostty_head" ]; then
    # `cargo clean -p` cleans only the dev profile unless told otherwise.
    PATH="$root/.local/zig:$PATH" cargo clean -q -p libghostty-vt-sys
    PATH="$root/.local/zig:$PATH" cargo clean -q -p libghostty-vt-sys --release
    mkdir -p "$target_dir"
    echo "$ghostty_head" >"$built"
fi

# On Windows, put the bundled ConPTY (ADR 0007) next to tai.exe for both
# profiles, so `cargo.sh run` and the built binaries use it. A running tai
# keeps OpenConsole.exe open, so an identical file is left alone.
"$root/scripts/fetch-conpty.sh" >/dev/null
if [ -d "$root/.local/conpty" ]; then
    for profile in debug release; do
        mkdir -p "$target_dir/$profile"
        for file in conpty.dll OpenConsole.exe; do
            cmp -s "$root/.local/conpty/$file" "$target_dir/$profile/$file" ||
                cp "$root/.local/conpty/$file" "$target_dir/$profile/$file"
        done
    done
fi

# Put the pinned ppxai-server (ADR 0018) next to tai-gui, where it looks
# first, when tai-gui is built or run. TAI_PPXAI_SERVER still picks another.
case ${1:-} in
build | b | run | r)
    if [ "$gui" = true ]; then
        "$root/scripts/fetch-ppxai.sh" >/dev/null
        profile=debug
        [ "$release" = true ] && profile=release
        mkdir -p "$target_dir/$profile"
        for file in ppxai-server ppxai-server.exe; do
            # Not `[ -f … ]`: Git Bash finds ppxai-server.exe under both names.
            [ -n "$(find "$root/.local/ppxai" -name "$file" 2>/dev/null)" ] || continue
            cmp -s "$root/.local/ppxai/$file" "$target_dir/$profile/$file" ||
                cp "$root/.local/ppxai/$file" "$target_dir/$profile/$file"
        done
    fi
    ;;
esac

# rustc puts source paths into the binaries (panic messages, log call
# sites), and those of the crates are in the builder's home folder, so a
# release build would carry the user's name. Rename the folders in them.
# The flags go in as a `target.<cfg>` entry, which cargo joins with
# .cargo/config.toml's rustflags: a RUSTFLAGS variable would replace those,
# and with them Windows' static C runtime. Dev builds keep the real paths,
# which debuggers need. scripts/check_archive.py checks the result.
if [ "$release" = true ]; then
    remaps=
    remap() { # <folder> <new name>
        [ -d "$1" ] || return 0
        # The folder as named, and where links lead: either may be recorded.
        for folder in "$1" "$(cd "$1" && pwd -P)"; do
            if command -v cygpath >/dev/null 2>&1; then
                folder=$(cygpath -w "$folder")
            fi
            folder=$(printf '%s' "$folder" | sed 's/[\\"]/\\&/g')
            remaps="$remaps\"--remap-path-prefix=$folder=$2\","
        done
    }
    home=${USERPROFILE:-$HOME}
    remap "${CARGO_HOME:-$home/.cargo}" /cargo
    remap "${RUSTUP_HOME:-$home/.rustup}" /rustup
    remap "$root" /tai
    # Last, since rustc takes the last match: it may be inside the others.
    remap "$target_dir" /tai/target
    set -- --config "target.'cfg(all())'.rustflags=[$remaps]" "$@"
fi

PATH="$root/.local/zig:$PATH" exec cargo "$@"
