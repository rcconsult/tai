# ADR 0018: Bundle ppxai-server with tai-gui in the release archives

- **Status:** Accepted 2026-12-26 (owner): `ppxai-server` is bundled from
  tai 0.2.0, on Windows, macOS and Linux together, pinned to the first
  ppxai release whose Windows notice is complete too. Being
  implemented, pinned to 1.19.8 (2026-12-26).
  Proposed 2026-11-30 as a draft, when
  three things had to be settled before it could be accepted: an Intel
  macOS build of `ppxai-server`, the licence texts of what that binary
  bundles, and whether the bundled server shares `~/.ppxai` with the
  user's other ppxai clients (see "Preconditions"). (2026-11-30: the
  Intel build is released and the sharing is decided; the licence file
  waits for ppxai's next release.) (2026-12-25: ppxai 1.19.6 has the
  licence files, but they leave out native libraries; see
  "Preconditions".) (2026-12-26: ppxai 1.19.7 closes that gap on macOS and
  Linux, not on Windows.) 0.1.x archives carry tai and
  tai-gui only, and users install ppxai themselves (owner, 2026-11-30).
- **Deciders:** owner. Written by the Claude session on the Windows dev
  host.
- **Amends:** [ADR 0010](0010-engine-link-loopback-tcp.md) (where tai
  finds `ppxai-server`).
- **Related:** [ADR 0007](0007-bundle-conpty.md) (bundling ConPTY, the
  model for fetching and shipping a pinned binary),
  [ADR 0011](0011-native-gui-egui.md) (tai-gui).

## Context

tai 0.1.0 (released 2026-11-30) ships `tai` and `tai-gui` per platform.
tai-gui's chat, Files pane and `/show` need `ppxai-server --owned` from
ppxai 1.19.5 or later, which it finds through `TAI_PPXAI_SERVER`, then
`PATH`, then `~/.ppxai/bin` (`find_server` in
`src/bin/tai-gui/engine.rs`). Without it, the terminals work and the chat
says what's missing.

What a user meets today, found while preparing 0.1.0:

- ppxai's installers (`install.sh`, `scripts/install.ps1`) put
  `ppxai-server` where tai-gui looks. A binary downloaded from ppxai's
  release by hand carries its platform in its name
  (`ppxai-server-linux-amd64`) and needs renaming or `TAI_PPXAI_SERVER`.
- ppxai's release has no Intel macOS build: its build matrix
  (`.github/workflows/build.yml` at v1.19.5) uses `macos-latest`, which
  is arm64. tai's only macOS archive is Intel. An Intel Mac user installs
  ppxai from source and points `TAI_PPXAI_SERVER` at the checkout's
  `.venv/bin/ppxai-server`; the macOS session confirmed that this works.
- tai-gui calls ppxai routes that `docs/api-gateway.md` calls internal
  (`/chat`, `/providers`, `/commands`, and others), which may change in
  any ppxai release. tai's contract test pins them against one version.

Facts about the binary (ppxai v1.19.5's release assets):

- `ppxai-server` is a PyInstaller one-file build (`ppxai-server.spec`):
  CPython and ppxai's Python dependencies in one executable that unpacks
  and starts the real server as its child. tai-gui already handles that
  (a job object on Windows, a process group on Unix; `engine.rs`).
- Sizes: Linux 70.9 MB, Windows 60.4 MB, macOS arm64 58.1 MB. tai's own
  archives are about 22–25 MB.
- ppxai is MIT (copyright R1), like tai. Its build carries no
  third-party licence file for what PyInstaller bundles (no such step in
  its spec files or workflows at v1.19.5).

## Decision

1. **Each release archive carries `ppxai-server`** (`ppxai-server.exe` on
   Windows) beside `tai-gui`, from a pinned ppxai release, checked against
   a pinned sha256. `scripts/cargo.sh` fetches it as `fetch-conpty.sh`
   fetches ConPTY (ADR 0007), and the build-install skill packs it.
2. **tai-gui looks in this order:** `TAI_PPXAI_SERVER`, then the folder
   holding `tai-gui`, then `PATH`, then `~/.ppxai/bin`. The pair that was
   tested together runs by default; the variable still overrides it.
3. **The pinned ppxai version moves with tai's contract test.** A tai
   release names the ppxai version it carries, and the contract test runs
   against that binary before the archive is built.
4. **The archive's `third-party/` folder carries the bundled server's
   licences:** ppxai's MIT licence, CPython's, and those of every Python
   package in the one-file build.

## Preconditions

What the ppxai session found in ppxai at v1.19.5 (2026-11-30), with
tai's own checks:

- **An Intel macOS `ppxai-server`**: CI builds macOS on `macos-latest`
  (arm64) only. Intel assets come from `scripts/build-intel.sh`, which
  ppxai's `release.py` runs only when the release is made on an Intel
  Mac; 1.19.5 was released from Windows, so it has none, and
  `install.sh` fails on an Intel Mac. Nothing plans an Intel runner.
  Needed: ppxai releases from an Intel Mac (or adds an Intel job), or
  tai builds the server from ppxai's tag on its macOS host. Without it,
  macOS would ship without the server while Windows and Linux carry it,
  and the platforms would diverge.
- **The bundled licences**: ppxai has only its own LICENSE; nothing
  collects the licence texts of CPython and the packages its one-file
  builds carry, so ppxai's own binaries lack them today. Needed: a list
  with each text, from ppxai's build (preferred, since ppxai's release
  needs it too) or gathered by tai's script.
- **Shared data**: it works in practice but isn't a tested contract.
  Session files carry a `schema_version` (2), and 1.19.x adds fields
  additively, but an older ppxai that saves a newer session drops the
  fields it doesn't know. Sessions and `ppxai-config.json` are written
  without locks (last write wins), and defaults differ between versions
  (1.19.5 moved the default provider), so a shared config without an
  explicit provider behaves differently under each binary. Nothing is
  promised across minor versions. ppxai has no flag for its data folder:
  `~/.ppxai` comes from the home folder (`ppxai/config/loader.py`,
  `PPXAI_HOME = Path.home() / ".ppxai"`), so a separate one means
  starting the bundled server with its own `HOME`/`USERPROFILE`, which
  also hides the user's keys and sessions from it. Needed: a decision
  between sharing `~/.ppxai` (the user's keys and sessions, with the
  risks above) and a home of tai's own (safe, but a second set of keys
  and sessions), or a data-folder setting from ppxai.

Where they stand (2026-11-30, from the ppxai session, with the owner's
decisions on the ppxai side):

- **Intel macOS:** done. ppxai's v1.19.5 release now carries
  `ppxai-server-macos-intel` and the other `macos-intel` assets, built
  with `scripts/build-intel.sh` on an Intel Mac and checked to print
  1.19.5 (2026-11-30), so `install.sh` works on Intel Macs too.
- **Licences:** ppxai is adding a THIRD-PARTY-LICENSES file per binary,
  generated from its build environment and uploaded as a release asset.
  It lands in the next ppxai release, not in v1.19.5; tai would ship that
  file. (2026-12-25: released in ppxai 1.19.6, one file per binary, but
  not complete. ppxai's `scripts/third_party_licenses.py` covers CPython,
  the PyInstaller bootloader and the Python packages, and skips any other
  file. The native libraries that come from the build host are therefore
  in the server and not in its notice, as listing the four released
  servers' contents shows:
  - macOS Intel: `libintl.8` (GNU gettext's, which is LGPL as far as we
    know), `libcrypto.3`, `libssl.3`, `libmpdec.4`, `libsqlite3.0`.
  - Linux: `libstdc++.so.6`, `libgcc_s.so.1`, `libz.so.1`.
  - Windows: `libcrypto-3-x64`, `libssl-3-x64`, `libffi-8`, `sqlite3`. The
    notice has Microsoft's Distributable Code text; whether it covers
    every bundled Microsoft DLL isn't checked.
  - macOS arm64: no such library as a file of its own; code linked
    statically into `libpython` isn't checked.

  None of the four notices mentions OpenSSL. Still needed: ppxai's
  collector covers these, or tai adds a notice of its own. The ppxai
  session found the gap and reported it to the owner.)
  (2026-12-26: ppxai 1.19.7 is released with notices that name these on
  macOS and Linux, and the Rust crates inside its packages. Its Intel
  server no longer has `libintl` or other Homebrew libraries, nor lxml,
  whose wheels carry GNU libiconv. Windows' notice still leaves out
  Python's own libraries and Microsoft's runtime DLLs.)
  (2026-12-26: ppxai 1.19.8 closes that too, and adds texts that some
  packages leave out. In tai's check of the four released servers, every
  component in a notice's contents list has its text. ppxai's own check
  works per file, so a library compiled into another package's file could still be missed.)
- **Shared data:** tai pins ppxai to one released tag, the version tai
  supports; nothing is promised about ppxai versions mixing in a shared
  `~/.ppxai`, and the pin is what bounds that risk. Moving the pin is a
  deliberate tai change. So decision 3 pins a ppxai tag, and the bundled
  server shares `~/.ppxai` with the user's other ppxai clients.
  (2026-12-25: if tai bundles a server, start from 1.19.6, not 1.19.5:
  tai's contract test passes against it, and it exits cleanly on SIGTERM
  with stdin still open, where 1.19.5 aborts.) (2026-12-26: start from
  1.19.7 instead: the contract test and the SIGTERM check pass against its
  released Intel server.)

## Why this and not the alternatives

- **Leave it to the user (0.1.0's way):** no size cost and no coupling,
  but the chat doesn't work out of the box: the user installs ppxai
  too, and a binary downloaded by hand needs renaming.
- **tai's install step fetches ppxai's release:** keeps the archives
  small, but needs the network at install time, and the installed
  version can drift from the tested one.
- **Bundle and prefer `PATH` over the bundled copy:** a user's newer
  ppxai would win, but so would an older one without `--owned`, which is
  the case the bundle is meant to fix.

The cost accepted: archives about three times larger, and a ppxai fix
reaches tai-gui users only through a tai release, unless they set
`TAI_PPXAI_SERVER`.

## Triggers to revisit

- ppxai's internal routes become a stable, versioned API: then the
  coupling matters less, and fetching at install time may be enough.
- ppxai ships an installer tai can call, or a package manager carries
  both.
- The bundled server's size grows enough to matter, or a slimmer
  server-only build appears.
