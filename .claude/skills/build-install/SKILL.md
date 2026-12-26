---
name: build-install
description: Build tai and tai-gui in release mode, package them as the release archive for this platform, and install them where a user's install would put them. Covers Windows, macOS (Intel and Apple Silicon) and Linux. Use when the owner asks to "build and install", "rebuild and reinstall", "package a release", or to check a release archive locally.
---

# build-install

End-to-end local build of tai's two binaries, `tai` (the terminal) and
`tai-gui` (the GUI), in release mode. It produces the archive a GitHub
release carries for this platform, and installs from that archive, so a
local install is what a user gets. Each platform builds its own: run it on
the Windows, macOS and Linux hosts in turn.

Building, packaging and installing are local. Tagging, creating a GitHub
release and uploading are release actions: each needs the owner's
explicit go, every time (CLAUDE.md).

## Preconditions

- The working tree is clean, at the commit to ship.
- The version to ship is in `Cargo.toml` (`[package] version`). The archive
  is named after it.
- Build only through `scripts/cargo.sh`. It fetches the pinned Zig, Ghostty,
  `ppxai-server` and (on Windows) ConPTY, and it copies `ppxai-server`,
  `conpty.dll` and `OpenConsole.exe` into `target/release/`.
- For a release, the pinned `ppxai-server` has complete notices on every
  platform (`scripts/fetch-ppxai.sh` says so if not), and the contract test
  passes against it on this one:
  `TAI_PPXAI_SERVER=<repo>/.local/ppxai/ppxai-server scripts/cargo.sh test --features gui --bin tai-gui -- --ignored contract`
  (`.exe` on Windows). It calls a model.
- A POSIX shell: Git Bash on Windows, as for every other script here.

## What the binaries need at run time

Check these before calling an archive self-contained:

| Platform | Needs beside the binaries |
|---|---|
| Windows | `conpty.dll` and `OpenConsole.exe` in the same folder (ADR 0007). The C runtime is linked in (`.cargo/config.toml`, `crt-static`), so no VC++ runtime is needed. |
| macOS | No libraries of its own. The binaries are for the build host's architecture only: an Intel build runs on Apple Silicon only under Rosetta. They aren't signed or notarized, so a downloaded copy is quarantined (see "Install"). |
| Linux | The system's libraries: glibc at least the build host's version, and the X11 or Wayland, GL/EGL and Vulkan libraries that miniquad and wgpu load. A build on a newer distribution won't run on an older one. |
| tai-gui, everywhere | `ppxai-server` in the same folder, from the ppxai release that `scripts/fetch-ppxai.sh` pins (ADR 0018). `TAI_PPXAI_SERVER` picks another; without one beside it, tai-gui looks on `PATH` and in `~/.ppxai/bin`. With none at all, the terminals work; the chat, the Files pane and `/show` need ppxai, and the chat says why it can't start. |

Fonts and the shell-integration scripts are compiled in, so nothing else
travels with the binaries.

## Steps

### 1. Build

```bash
cd /path/to/tai
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
case "$(uname -s)" in
  MINGW*|MSYS*) os=windows; ext=.exe ;;
  Darwin) os=macos; ext= ;;
  *) os=linux; ext= ;;
esac
case "$(uname -m)" in arm64|aarch64) arch=arm64 ;; *) arch=x86_64 ;; esac
name="tai-$version-$os-$arch"
scripts/cargo.sh build --release --bin tai
scripts/cargo.sh build --release --features gui --bin tai-gui
```

Both must finish without warnings. Run the tests first if the commit
hasn't been tested on this platform:

```bash
scripts/cargo.sh test --bin tai
scripts/cargo.sh test --features gui --bin tai-gui
```

### 2. Check what the binaries load

- **Windows** (PowerShell): list the DLLs a binary imports, and confirm the
  ConPTY files sit next to it:

  ```powershell
  $t = [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes("target\release\tai-gui.exe"))
  [regex]::Matches($t, '[A-Za-z0-9_\-]+\.dll') | ForEach-Object Value | Sort-Object -Unique
  Get-ChildItem target\release\conpty.dll, target\release\OpenConsole.exe
  ```

  No `VCRUNTIME140.dll` or `api-ms-win-crt-*` may be in the list: they'd
  mean the static C runtime setting was lost.
- **macOS**: `otool -L target/release/tai target/release/tai-gui` lists only
  system frameworks and `/usr/lib` libraries; `lipo -archs` (one file at a
  time) shows the architecture. The binaries declare macOS 10.12, but
  tai-gui links UniformTypeIdentifiers (macOS 11+): the release notes say
  "macOS 12 or later", the oldest tested. `DYLD_BIND_AT_LAUNCH=1` on a
  launch binds every symbol at once, so a symbol missing on this macOS
  fails then.
- **Linux**: `ldd target/release/tai-gui` resolves everything, and the
  newest glibc symbol needed is
  `objdump -T target/release/tai-gui | grep -o 'GLIBC_[0-9.]*' | sort -V | tail -1`.
  Record that version in the release notes.
  `strings target/release/tai-gui | grep -c org_kde_kwin` prints 0: code
  that wayland-protocols-misc generates from an LGPL file isn't linked in,
  because nothing uses it (vendor/winit/TAI-PATCHES.md, patch 4).

### 3. Package

The archive is `tai-<version>-<os>-<arch>`: `windows-x86_64.zip`,
`macos-x86_64.tar.gz` or `macos-arm64.tar.gz`, `linux-x86_64.tar.gz`. It
holds one folder of the same name with:

- the binaries (`tai`, `tai-gui`, `ppxai-server`; `.exe` on Windows);
- on Windows, `conpty.dll` and `OpenConsole.exe`;
- `README.md`, `LICENSE` (MIT), and a `third-party/` folder with
  `fonts/README.md`, the fonts' licence files,
  `docs/third-party/microsoft-terminal-LICENSE` (ConPTY), on Windows also
  `microsoft-terminal-NOTICE.md` (the third-party code in ConPTY), and
  `THIRD-PARTY-LICENSES.md`: the licence texts of the Rust crates, of what
  libghostty-vt compiles in and of Rust's standard library, written for
  this platform's crates by `scripts/third_party_licenses.py`, which also
  puts Rust's own notice, `rust-library-COPYRIGHT.html`, beside it. It stops
  the packaging when a crate has no licence text: add the text to
  `docs/third-party/crates/`, from the crate's repository at the commit its
  package records (`.cargo_vcs_info.json`);
- `third-party/ppxai/`, with ppxai's `LICENSE` and ppxai's own notice for
  what its one-file server bundles.

Run from the repository's root, in the same shell as step 1 (it uses
`version`, `os`, `ext` and `name`). It stops at the first failure, and
leaves the shell in the root:

```bash
(
set -eu
# Python 3.10 or later: `python` is Python 2 on some Macs, and `python3`
# may be only a Store stub on Windows.
py=
for candidate in python3 python; do
  if "$candidate" -c 'import sys; sys.exit(sys.version_info < (3, 10))' 2>/dev/null; then
    py=$candidate; break
  fi
done
[ -n "$py" ] || { echo "Python 3.10 or later is needed" >&2; exit 1; }
rm -rf "dist/$name" && mkdir -p "dist/$name/third-party/fonts"
cp "target/release/tai$ext" "target/release/tai-gui$ext" README.md LICENSE "dist/$name/"
scripts/fetch-ppxai.sh
cp ".local/ppxai/ppxai-server$ext" "dist/$name/"
mkdir -p "dist/$name/third-party/ppxai"
cp .local/ppxai/LICENSE .local/ppxai/THIRD-PARTY-LICENSES.txt "dist/$name/third-party/ppxai/"
if [ "$os" = windows ]; then
  cp target/release/conpty.dll target/release/OpenConsole.exe "dist/$name/"
  cp docs/third-party/microsoft-terminal-NOTICE.md "dist/$name/third-party/"
fi
cp fonts/README.md fonts/*LICENSE* fonts/OFL.txt fonts/SymbolsNerdFont-README.md "dist/$name/third-party/fonts/"
cp docs/third-party/microsoft-terminal-LICENSE "dist/$name/third-party/"
"$py" scripts/third_party_licenses.py "dist/$name/third-party/THIRD-PARTY-LICENSES.md"
cd dist
if [ "$os" = windows ]; then
  powershell -NoProfile -Command "Compress-Archive -Force '$name' '$name.zip'"
elif [ "$os" = macos ]; then
  # Without the builder's name as the files' owner. macOS' tar is bsdtar.
  tar --uid 0 --gid 0 --uname '' --gname '' -czf "$name.tar.gz" "$name"
else
  tar --owner=0 --group=0 --numeric-owner -czf "$name.tar.gz" "$name"
fi
"$py" ../scripts/check_archive.py "$name".[tz]*
sha256sum "$name".* 2>/dev/null || shasum -a 256 "$name".*
)
```

`scripts/check_archive.py` stops the packaging when a file in the archive
holds a path from the builder's home folder or this checkout, or when the
archive names the builder as the files' owner. 0.1.0 and 0.1.1 had both.
`scripts/cargo.sh` renames those paths in release builds, so build with it,
without `RUSTFLAGS` set.

`dist/` is for local output; don't commit it.

### 4. Install

Install from the archive, not from `target/`, so the install is the
archive's content.

The commands are found in `~/.local/bin/`, which must be on `PATH` (the
owner's choice, 2026-11-29):

| Platform | Where | Notes |
|---|---|---|
| macOS, Linux | the archive's folder in `~/.local/lib/tai/`; links to `tai` and `tai-gui` in `~/.local/bin/` | Not `ppxai-server` itself in `~/.local/bin`: ppxai's `install.sh` puts the user's own there, and it would be overwritten. tai-gui follows its link to find the server beside it. On macOS, a copy extracted by Finder or a browser is quarantined; `tar -xzf` in Terminal leaves it alone. |
| Windows | the archive's folder, ConPTY files included, in `%LOCALAPPDATA%\Programs\tai\`; `tai.cmd` and `tai-gui.cmd` in `~/.local/bin/` start them | Not the binaries themselves in `~/.local/bin`: `conpty.dll` there would be on `PATH`, where Windows' DLL search finds it for any program that loads "conpty.dll" by name (portable-pty does), changing other terminals' ConPTY. A symbolic link instead of a `.cmd` needs administrator rights or Developer Mode. |

```bash
(
set -eu
mkdir -p ~/.local/bin
if [ "$os" = windows ]; then
  app="$LOCALAPPDATA/Programs/tai"
  mkdir -p "$app"
  cp "dist/$name"/*.exe "dist/$name"/conpty.dll "$app/"
  cp -r "dist/$name"/LICENSE "dist/$name"/third-party "$app/"
  win=$(cygpath -w "$app")
  # tai runs in the calling console's place; tai-gui is started apart, so
  # the shell gets its prompt back.
  printf '@"%s\\tai.exe" %%*\r\n' "$win" > ~/.local/bin/tai.cmd
  printf '@start "" "%s\\tai-gui.exe" %%*\r\n' "$win" > ~/.local/bin/tai-gui.cmd
else
  app=~/.local/lib/tai
  mkdir -p "$app"
  cp "dist/$name"/tai "dist/$name"/tai-gui "dist/$name"/ppxai-server "$app/"
  cp -r "dist/$name"/LICENSE "dist/$name"/third-party "$app/"
  # -f also replaces the copies that 0.1.x installs left here.
  ln -sf "$app/tai" "$app/tai-gui" ~/.local/bin/
  if [ "$os" = macos ]; then
    # Only after a Finder or browser extraction; harmless otherwise.
    xattr -d com.apple.quarantine "$app/tai" "$app/tai-gui" "$app/ppxai-server" 2>/dev/null || true
  fi
fi
)
```

Close any running tai or tai-gui first; Windows can't replace a running
`.exe` or `OpenConsole.exe`.

### 5. Check the install

- Start `tai` from a new shell: a window with the user's shell opens.
- Start `tai-gui`: its terminal opens, and the chat's status line reads
  "ppxai-server <version> at …", with the pinned version.
- Close both windows; no `tai`, `tai-gui` or `ppxai-server` process is left.

## Release (each step only with the owner's go)

1. Tag the commit `v<version>` and push the tag.
2. `gh release create v<version> --title "tai <version>" --notes-file <notes>`
   with the archives from each platform and their sha256 sums. The notes
   say, per platform, what's needed at run time (the table above,
   including Linux's glibc version), that macOS builds aren't signed, and
   which ppxai build tai-gui needs.
3. Each platform's host builds and uploads its own archive
   (`gh release upload v<version> dist/<archive>`); there's no CI yet.
