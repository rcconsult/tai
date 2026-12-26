#!/usr/bin/env python3
"""Write the licence texts of what's compiled into tai and tai-gui.

MIT and Apache-2.0, the licences of nearly every crate here, ask that their
text travel with copies of the software, binaries included. This collects
each crate's licence files from its source, as `cargo metadata` lists the
crates built for this host with the `gui` feature, and writes one Markdown
file for a release archive's `third-party/` folder (see
`.claude/skills/build-install`). It adds what's compiled in beside the crates:
Ghostty's library with its dependencies and Zig's runtime, and Rust's standard
library, whose own notice is copied beside OUTPUT.md.

Usage: python scripts/third_party_licenses.py OUTPUT.md

Run it after a build: it reads the pinned Ghostty and Zig (`.local/`, which
`scripts/cargo.sh` fetches), the packages Zig unpacked while building, and
rustup's toolchain.
Identical licence texts are written once, under every crate that carries
them.

Some crates' packages carry no licence file, or none for files they embed.
`docs/third-party/crates/` holds their texts, from their repositories at the commit each package records;
its `index.json` names the exact versions. A crate with no text in either
place is an error, and nothing is written: add its text there.
"""

from __future__ import annotations

import hashlib
import json
import re
import shutil
import subprocess
import sys
from dataclasses import dataclass, field
from pathlib import Path

# File names, lowercased, that hold a crate's licence or notices.
LICENCE_PREFIXES = ("license", "licence", "copying", "notice", "unlicense")
# Below a crate's root, where they cover embedded fonts, colour profiles or
# protocol files: `assets/LICENSE_FOXIT`, `assets/CGATS_LICENSE.txt`.
NESTED_LICENCE = re.compile(r"(^|[-_.])(licen[cs]es?|copying|notice)([-_.]|$)")
TEXT_SUFFIXES = ("", ".txt", ".md", ".lib")
NOT_COMPILED = {"tests", "test", "benches", "examples", "target", ".git"}


@dataclass
class Crate:
    name: str
    version: str
    licence: str
    repository: str
    texts: list[str] = field(default_factory=list)


def host_triple(root: Path) -> str:
    """The host's target triple, from `rustc -vV`."""
    out = subprocess.run(
        ["rustc", "-vV"], check=True, capture_output=True, text=True, cwd=root
    ).stdout
    for line in out.splitlines():
        if line.startswith("host: "):
            return line.removeprefix("host: ").strip()
    raise RuntimeError("rustc -vV printed no host")


# Font files: a crate that compiles fonts in keeps their licences beside them.
FONT_SUFFIXES = (".ttf", ".otf", ".ttc")


def licence_files(folder: Path) -> list[Path]:
    """A folder's licence files: those named for a licence, and every file
    in a `LICENSES/` folder, the REUSE layout (enum-map keeps
    `LICENSES/MIT.txt`)."""
    found: list[Path] = []
    for path in sorted(folder.iterdir()):
        name = path.name.lower()
        if path.is_file() and name.startswith(LICENCE_PREFIXES):
            found.append(path)
        elif path.is_dir() and name in ("licenses", "licences", "license", "licence"):
            found += sorted(p for p in path.iterdir() if p.is_file())
    return found


def nested_licence_files(root: Path) -> list[Path]:
    """Licence files in a crate's subfolders, tests and examples aside."""
    return sorted(
        path for path in root.rglob("*")
        if path.parent != root and path.is_file()
        and not NOT_COMPILED.intersection(path.relative_to(root).parts)
        and NESTED_LICENCE.search(path.name.lower())
        and (path.suffix.lower() in TEXT_SUFFIXES or "_" in path.suffix)
    )


def font_licence_files(root: Path) -> list[Path]:
    """The `.txt` files beside the fonts a crate carries: their licences
    (epaint_default_fonts keeps `fonts/OFL.txt`, `UFL.txt`,
    `Hack-Regular.txt`). The fonts are compiled in, so their licences
    travel with the binary too."""
    folders = {p.parent for p in root.rglob("*") if p.suffix.lower() in FONT_SUFFIXES}
    return sorted(p for f in folders for p in f.iterdir() if p.is_file() and p.suffix.lower() == ".txt")


def licence_texts(root: Path) -> list[str]:
    """The licence files in a crate's folder, and its fonts' licences. A
    crate from a git checkout may keep them at the repository's root
    instead (libghostty-rs does), so then the folders above are tried, up
    to the checkout's root; a crate from the registry has only its own
    folder."""
    fonts = [*font_licence_files(root), *nested_licence_files(root)]
    folder = root
    for _ in range(4):
        paths = licence_files(folder)
        if paths or (folder / ".git").exists() or "registry" in folder.parts:
            return [
                path.read_text(encoding="utf-8", errors="replace")
                for path in [*paths, *(f for f in fonts if f not in paths)]
            ]
        folder = folder.parent
    return [path.read_text(encoding="utf-8", errors="replace") for path in fonts]


def kept_texts(root: Path) -> dict[str, list[str]]:
    """The texts in `docs/third-party/crates/`, by crate name and version."""
    folder = root / "docs" / "third-party" / "crates"
    index = json.loads((folder / "index.json").read_text(encoding="utf-8"))
    return {
        crate: [
            path.read_text(encoding="utf-8", errors="replace")
            for path in sorted((folder / entry["folder"]).iterdir())
        ]
        for crate, entry in index.items()
    }


def crates(manifest_dir: Path) -> list[Crate]:
    """The crates built for this host with the gui feature, but tai."""
    out = subprocess.run(
        [
            "cargo", "metadata", "--format-version", "1", "--features", "gui",
            "--filter-platform", host_triple(manifest_dir),
        ],
        check=True, capture_output=True, text=True, cwd=manifest_dir,
    ).stdout
    meta = json.loads(out)
    built = {node["id"] for node in meta["resolve"]["nodes"]}
    kept = kept_texts(manifest_dir)
    found: list[Crate] = []
    for package in meta["packages"]:
        if package["id"] not in built or package["name"] == "tai":
            continue
        crate = Crate(
            name=package["name"],
            version=package["version"],
            licence=package.get("license") or "see its licence file",
            repository=package.get("repository") or "",
        )
        texts = licence_texts(Path(package["manifest_path"]).parent)
        texts += kept.get(f"{crate.name} {crate.version}", [])
        crate.texts = list(dict.fromkeys(texts))
        found.append(crate)
    names = {c.name for c in found}
    versions = {f"{c.name} {c.version}" for c in found}
    stale = [k for k in kept if k.split(" ")[0] in names and k not in versions]
    if stale:
        raise RuntimeError(f"docs/third-party/crates/index.json names versions that aren't built: {stale}")
    return sorted(found, key=lambda c: (c.name, c.version))


def write(found: list[Crate], compiled: list[Crate], windows: bool, output: Path) -> None:
    """The crates, the other components, then each distinct licence text once."""
    digests: dict[str, str] = {}
    texts: dict[str, str] = {}
    lines = [
        "# Third-party licences",
        "",
        "The Rust crates compiled into tai and tai-gui, with their licences.",
        "Each crate's licence text follows the list, once for every distinct",
        "text.",
        "",
    ]

    def line(crate: Crate) -> str:
        refs = []
        for text in crate.texts:
            digest = hashlib.sha256(text.encode()).hexdigest()[:12]
            digests.setdefault(digest, digest)
            texts.setdefault(digest, text)
            refs.append(f"[{digest}](#text-{digest})")
        where = f" — {crate.repository}" if crate.repository else ""
        shipped = ", ".join(refs)
        name = f"{crate.name} {crate.version}".rstrip()
        return f"- **{name}**: {crate.licence}{where} ({shipped})"

    lines += [line(crate) for crate in found]
    lines += ["", "## Also compiled in", ""]
    lines += [line(component) for component in compiled]
    if windows:
        lines.append(
            "- **Microsoft's C runtime**, from Visual Studio's C++ tools and the Windows "
            "SDK, linked statically: copyright Microsoft Corporation, under Microsoft's "
            "licence terms for those products."
        )
    lines += [
        "",
        f"`{RUST_NOTICE}`, beside this file, is the notice Rust ships for its standard",
        "library and for the crates used to build it.",
        "",
    ]
    for digest, text in texts.items():
        lines += [f'<a id="text-{digest}"></a>', f"## Text {digest}", "", "```", text.rstrip(), "```", ""]
    output.write_text("\n".join(lines), encoding="utf-8")


def zon_hash(zon: Path, name: str) -> str:
    """The package hash of dependency `name` in a `build.zig.zon`."""
    found = re.search(
        r"^\s*\." + re.escape(name) + r" = \.\{[^{}]*?\.hash = \"([^\"]+)\"",
        zon.read_text(encoding="utf-8"), re.MULTILINE,
    )
    if found is None:
        raise RuntimeError(f"no hash for {name} in {zon}")
    return found[1]


def compiled_in(name: str, version: str, licence: str, repository: str, paths: list[Path]) -> Crate:
    """A component that's no crate, with the licence files at `paths`."""
    if not paths:
        raise RuntimeError(f"no licence file found for {name}")
    texts = [path.read_text(encoding="utf-8", errors="replace") for path in paths]
    return Crate(name, version, licence, repository, texts)


def zig_components(root: Path, windows: bool) -> list[Crate]:
    """What libghostty-vt-sys's Zig build compiles into the static library,
    which no crate's licence covers: Ghostty's own code, the libraries it
    adds (`src/build/GhosttyZig.zig`: uucode, and wuffs for Kitty images;
    `addSimd` in `src/build/SharedDeps.zig`: simdutf and Highway), and Zig's
    standard library and compiler_rt, whose maths functions are ported from
    musl, and the templates simdutf takes from the C++ library's headers:
    libc++'s, which Zig brings, but Microsoft's STL on Windows, where Ghostty
    builds for the MSVC ABI without libc++ (`pkg/simdutf/build.zig`). The
    STL's licence and notice are in `docs/third-party/`, from microsoft/STL
    at tag vs-2022-17.14. Licence names are those that Ghostty's
    `build.zig.zon` files record. Zig unpacks the packages into the
    checkout's `zig-pkg/` when it builds. uucode's package leaves out two
    licences its LICENSE.md names, so `docs/third-party/` holds them, from
    uucode at the commit Ghostty pins (`licenses/`): Unicode's, and that of
    Bjoern Hoehrmann's decoder, which Ghostty's `UTF8Decoder.zig` is based
    on too."""
    kept = root / "docs" / "third-party"
    ghostty = root / ".local" / "ghostty"
    zig = root / ".local" / "zig"
    if not (ghostty / "LICENSE").is_file() or not (zig / "LICENSE").is_file():
        raise RuntimeError(f"no Ghostty or Zig in {root / '.local'}; run scripts/cargo.sh first")

    def package(zon: str, name: str) -> list[Path]:
        folder = ghostty / "zig-pkg" / zon_hash(ghostty / zon, name)
        if not folder.is_dir():
            raise RuntimeError(f"{name} isn't in {folder}; build tai with scripts/cargo.sh first")
        return licence_files(folder)

    zig_version = subprocess.run(
        [str(zig / "zig"), "version"], check=True, capture_output=True, text=True
    ).stdout.strip()
    if windows:
        cxx_library = compiled_in(
            "Microsoft's C++ Standard Library header code, in simdutf", "",
            "Apache-2.0 WITH LLVM-exception", "https://github.com/microsoft/STL",
            [kept / "microsoft-stl-LICENSE", kept / "microsoft-stl-NOTICE"],
        )
    else:
        cxx_library = compiled_in(
            "LLVM libc++ header code, in simdutf", "", "Apache-2.0 WITH LLVM-exception",
            "https://libcxx.llvm.org", [zig / "lib" / "libcxx" / "LICENSE.TXT"],
        )
    return [
        compiled_in("Ghostty", "", "MIT", "https://github.com/ghostty-org/ghostty",
                    [ghostty / "LICENSE"]),
        compiled_in("Highway", "", "Apache-2.0 OR BSD-3-Clause", "https://github.com/google/highway",
                    package("pkg/highway/build.zig.zon", "highway")),
        compiled_in("simdutf", "", "Apache-2.0 OR MIT", "https://github.com/simdutf/simdutf",
                    licence_files(ghostty / "pkg" / "simdutf" / "vendor")),
        compiled_in("uucode", "", "MIT AND Unicode-3.0", "https://github.com/jacobsandlund/uucode",
                    [*package("build.zig.zon", "uucode"), kept / "unicode-data-LICENSE"]),
        compiled_in("Bjoern Hoehrmann's UTF-8 decoder", "", "MIT",
                    "https://bjoern.hoehrmann.de/utf-8/decoder/dfa/",
                    [kept / "hoehrmann-utf8-decoder-LICENSE"]),
        compiled_in("wuffs", "", "Apache-2.0 OR MIT", "https://github.com/google/wuffs",
                    package("pkg/wuffs/build.zig.zon", "wuffs")),
        compiled_in("Zig's standard library and compiler_rt", zig_version, "MIT", "https://ziglang.org",
                    [zig / "LICENSE"]),
        compiled_in("musl's maths functions, in Zig's compiler_rt", "", "MIT", "https://musl.libc.org",
                    [zig / "lib" / "libc" / "musl" / "COPYRIGHT"]),
        cxx_library,
        # The bundled light theme, `themes/tai light` (ADR 0017).
        compiled_in("GitHub Light Default theme", "", "MIT",
                    "https://github.com/primer/github-vscode-theme",
                    [kept / "primer-github-vscode-theme-LICENSE"]),
        compiled_in("iTerm2-Color-Schemes, which converted that theme", "", "MIT",
                    "https://github.com/mbadolato/iTerm2-Color-Schemes",
                    [kept / "iterm2-color-schemes-LICENSE"]),
    ]


# The notice that Rust's own build generates for its standard library.
RUST_NOTICE = "rust-library-COPYRIGHT.html"


def rust_library(root: Path) -> tuple[Crate, Path]:
    """Rust's standard library, and the notice the toolchain ships for it
    and the crates it's built from. `cargo metadata` doesn't list it."""
    def rustc(*args: str) -> str:
        return subprocess.run(
            ["rustc", *args], check=True, capture_output=True, text=True, cwd=root
        ).stdout.strip()

    docs = Path(rustc("--print", "sysroot")) / "share" / "doc" / "rust"
    notice = docs / "COPYRIGHT-library.html"
    if not notice.is_file():
        raise RuntimeError(f"no {notice}: use rustup's toolchain (rust-toolchain.toml)")
    library = compiled_in(
        "Rust's standard library", rustc("--version").split()[1],
        "Apache-2.0 OR MIT, with Unicode-3.0 parts", "https://github.com/rust-lang/rust",
        [docs / "licenses" / "Apache-2.0.txt", docs / "licenses" / "Unicode-3.0.txt"],
    )
    return library, notice


def main() -> int:
    if len(sys.argv) != 2:
        print(__doc__.strip().splitlines()[0])
        print("usage: python scripts/third_party_licenses.py OUTPUT.md", file=sys.stderr)
        return 2
    root = Path(__file__).resolve().parent.parent
    output = Path(sys.argv[1])
    found = crates(root)
    missing = [f"{c.name} {c.version} ({c.licence}, {c.repository})" for c in found if not c.texts]
    if missing:
        print("No licence text for these crates; add it to docs/third-party/crates/:", file=sys.stderr)
        for crate in missing:
            print(f"  {crate}", file=sys.stderr)
        return 1
    library, notice = rust_library(root)
    windows = "windows" in host_triple(root)
    write(found, [*zig_components(root, windows), library], windows, output)
    shutil.copyfile(notice, output.parent / RUST_NOTICE)
    print(f"{len(found)} crates, each with its licence text")
    return 0


if __name__ == "__main__":
    sys.exit(main())
