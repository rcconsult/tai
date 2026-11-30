#!/usr/bin/env python3
"""Write the licence texts of the Rust crates compiled into tai and tai-gui.

MIT and Apache-2.0, the licences of nearly every crate here, ask that their
text travel with copies of the software, binaries included. This collects
each crate's licence files from its source, as `cargo metadata` lists the
crates built for this host with the `gui` feature, and writes one Markdown
file for a release archive's `third-party/` folder (see
`.claude/skills/build-install`).

Usage: python scripts/third_party_licenses.py OUTPUT.md

It needs the pinned Ghostty checkout (`.local/ghostty`, which
`scripts/cargo.sh` fetches) and cargo; `cargo metadata` builds nothing.
Identical licence texts are written once, under every crate that carries
them.
"""

from __future__ import annotations

import hashlib
import json
import subprocess
import sys
from dataclasses import dataclass, field
from pathlib import Path

# File names, lowercased, that hold a crate's licence or notices.
LICENCE_PREFIXES = ("license", "licence", "copying", "notice", "unlicense")


@dataclass
class Crate:
    name: str
    version: str
    licence: str
    repository: str
    texts: list[str] = field(default_factory=list)


def host_triple() -> str:
    """The host's target triple, from `rustc -vV`."""
    out = subprocess.run(
        ["rustc", "-vV"], check=True, capture_output=True, text=True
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
    fonts = font_licence_files(root)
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


def crates(manifest_dir: Path) -> list[Crate]:
    """The crates built for this host with the gui feature, but tai."""
    out = subprocess.run(
        [
            "cargo", "metadata", "--format-version", "1", "--features", "gui",
            "--filter-platform", host_triple(),
        ],
        check=True, capture_output=True, text=True, cwd=manifest_dir,
    ).stdout
    meta = json.loads(out)
    built = {node["id"] for node in meta["resolve"]["nodes"]}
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
        crate.texts = licence_texts(Path(package["manifest_path"]).parent)
        found.append(crate)
    return sorted(found, key=lambda c: (c.name, c.version))


def write(found: list[Crate], output: Path) -> None:
    """One list of crates, then each distinct licence text once."""
    digests: dict[str, str] = {}
    texts: dict[str, str] = {}
    lines = [
        "# Third-party licences",
        "",
        "The Rust crates compiled into tai and tai-gui, with their licences.",
        "Each crate's licence text follows the list, once for every distinct",
        "text; a crate whose source carries no licence file is marked so, and",
        "its licence (as its manifest names it) applies in its standard form.",
        "",
    ]
    for crate in found:
        refs = []
        for text in crate.texts:
            digest = hashlib.sha256(text.encode()).hexdigest()[:12]
            digests.setdefault(digest, digest)
            texts.setdefault(digest, text)
            refs.append(f"[{digest}](#text-{digest})")
        where = f" — {crate.repository}" if crate.repository else ""
        shipped = ", ".join(refs) if refs else "no licence file in its source"
        lines.append(f"- **{crate.name} {crate.version}**: {crate.licence}{where} ({shipped})")
    lines.append("")
    lines += ghostty_section()
    for digest, text in texts.items():
        lines += [f'<a id="text-{digest}"></a>', f"## Text {digest}", "", "```", text.rstrip(), "```", ""]
    output.write_text("\n".join(lines), encoding="utf-8")


def ghostty_section() -> list[str]:
    """libghostty-vt-sys compiles Ghostty's C, C++ and Zig into a static
    library, which no crate's licence covers: Ghostty's own licence text,
    from the pinned checkout `scripts/cargo.sh` builds from, and the code
    it vendors into that library, with the licences its `build.zig.zon`
    files record (`pkg/simdutf`, `pkg/highway`, and `uucode`)."""
    root = Path(__file__).resolve().parent.parent / ".local" / "ghostty"
    licence = root / "LICENSE"
    if not licence.is_file():
        raise RuntimeError(f"no Ghostty checkout at {root}; run scripts/cargo.sh first")
    return [
        "## Compiled into libghostty-vt",
        "",
        "- **Ghostty** (ghostty-org/ghostty): MIT, text below.",
        "- **simdutf** (simdutf/simdutf): Apache-2.0 OR MIT.",
        "- **Highway** (google/highway): Apache-2.0 OR BSD-3-Clause.",
        "- **uucode**: MIT AND Unicode-3.0.",
        "",
        "Their Apache-2.0, MIT and Unicode-3.0 texts are among the texts below.",
        "",
        "```",
        licence.read_text(encoding="utf-8", errors="replace").rstrip(),
        "```",
        "",
    ]


def main() -> int:
    if len(sys.argv) != 2:
        print(__doc__.strip().splitlines()[0])
        print("usage: python scripts/third_party_licenses.py OUTPUT.md", file=sys.stderr)
        return 2
    found = crates(Path(__file__).resolve().parent.parent)
    write(found, Path(sys.argv[1]))
    missing = [f"{c.name} {c.version}" for c in found if not c.texts]
    print(f"{len(found)} crates, {len(missing)} without a licence file in their source")
    for name in missing:
        print(f"  {name}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
