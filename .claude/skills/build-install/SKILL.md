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
- Build only through `scripts/cargo.sh`. It fetches the pinned Zig, Ghostty
  and (on Windows) ConPTY, and it copies `conpty.dll` and `OpenConsole.exe`
  into `target/release/`.
- A POSIX shell: Git Bash on Windows, as for every other script here.

## What the binaries need at run time

Check these before calling an archive self-contained:

| Platform | Needs beside the binaries |
|---|---|
| Windows | `conpty.dll` and `OpenConsole.exe` in the same folder (ADR 0007). The C runtime is linked in (`.cargo/config.toml`, `crt-static`), so no VC++ runtime is needed. |
| macOS | Nothing bundled. The binaries are for the build host's architecture only: an Intel build runs on Apple Silicon only under Rosetta. They aren't signed or notarized, so a downloaded copy is quarantined (see "Install"). |
| Linux | The system's libraries: glibc at least the build host's version, and the X11 or Wayland, GL/EGL and Vulkan libraries that miniquad and wgpu load. A build on a newer distribution won't run on an older one. |
| tai-gui, everywhere | `ppxai-server` from a ppxai build with `--owned` (ppxai ADR 0017, feature/v1.19.5 from 0ca511a7; the latest ppxai release, v1.19.4, predates it), on `PATH`, in `~/.ppxai/bin`, or named by `TAI_PPXAI_SERVER`. Without it, the terminals work; the chat, the Files pane and `/show` need ppxai, and the chat says why it can't start. |

Fonts and the shell-integration scripts are compiled in, so nothing else
travels with the binaries.

## Steps

### 1. Build

```bash
cd /path/to/tai
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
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
  system frameworks and `/usr/lib` libraries; `lipo -archs` shows the
  architecture.
- **Linux**: `ldd target/release/tai-gui` resolves everything, and the
  newest glibc symbol needed is
  `objdump -T target/release/tai-gui | grep -o 'GLIBC_[0-9.]*' | sort -V | tail -1`.
  Record that version in the release notes.

### 3. Package

The archive is `tai-<version>-<os>-<arch>`: `windows-x86_64.zip`,
`macos-x86_64.tar.gz` or `macos-arm64.tar.gz`, `linux-x86_64.tar.gz`. It
holds one folder of the same name with:

- the binaries (`tai`, `tai-gui`; `.exe` on Windows);
- on Windows, `conpty.dll` and `OpenConsole.exe`;
- `README.md`, `LICENSE` (MIT), and a `third-party/` folder with
  `fonts/README.md`, the fonts' licence files,
  `docs/third-party/microsoft-terminal-LICENSE` (ConPTY), and
  `THIRD-PARTY-LICENSES.md`: the licence texts of the Rust crates and of
  what libghostty-vt compiles in, written for this platform's crates by
  `scripts/third_party_licenses.py`. It lists the few crates whose
  sources carry no licence file (egui's among them).

```bash
case "$(uname -s)" in
  MINGW*|MSYS*) os=windows; ext=.exe ;;
  Darwin) os=macos; ext= ;;
  *) os=linux; ext= ;;
esac
arch=$(uname -m); [ "$arch" = arm64 ] || [ "$arch" = aarch64 ] && arch=arm64 || arch=x86_64
name="tai-$version-$os-$arch"
rm -rf "dist/$name" && mkdir -p "dist/$name/third-party/fonts"
cp "target/release/tai$ext" "target/release/tai-gui$ext" README.md LICENSE "dist/$name/"
[ "$os" = windows ] && cp target/release/conpty.dll target/release/OpenConsole.exe "dist/$name/"
cp fonts/README.md fonts/*LICENSE* fonts/OFL.txt "dist/$name/third-party/fonts/"
cp docs/third-party/microsoft-terminal-LICENSE "dist/$name/third-party/"
python scripts/third_party_licenses.py "dist/$name/third-party/THIRD-PARTY-LICENSES.md"
cd dist
if [ "$os" = windows ]; then powershell -NoProfile -Command "Compress-Archive -Force '$name' '$name.zip'"
else tar -czf "$name.tar.gz" "$name"; fi
sha256sum "$name".* 2>/dev/null || shasum -a 256 "$name".*
```

`dist/` is for local output; don't commit it.

### 4. Install

Install from the archive, not from `target/`, so the install is the
archive's content.

Everywhere into `~/.local/bin/`, which must be on `PATH` (the owner's
choice, 2026-11-29):

| Platform | What goes there | Notes |
|---|---|---|
| Windows | `tai.exe`, `tai-gui.exe`, `conpty.dll`, `OpenConsole.exe` | The ConPTY files must sit beside the binaries. |
| macOS | `tai`, `tai-gui` | A downloaded archive is quarantined: `xattr -d com.apple.quarantine ~/.local/bin/tai ~/.local/bin/tai-gui`. |
| Linux | `tai`, `tai-gui` | |

```bash
mkdir -p ~/.local/bin
cp "dist/$name/tai$ext" "dist/$name/tai-gui$ext" ~/.local/bin/
[ "$os" = windows ] && cp "dist/$name/conpty.dll" "dist/$name/OpenConsole.exe" ~/.local/bin/
```

Close any running tai or tai-gui first; Windows can't replace a running
`.exe` or `OpenConsole.exe`.

### 5. Check the install

- Start `tai` from a new shell: a window with the user's shell opens.
- Start `tai-gui`: its terminal opens, and with `ppxai-server` found, the
  chat's status line reads "ppxai-server <version> at …".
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
