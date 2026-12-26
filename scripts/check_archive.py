"""Check that a release archive doesn't name the person who built it.

Usage: check_archive.py <archive.zip | archive.tar.gz>

Looks in every file for a path in the builder's home folder, cargo's and
rustup's folders and this checkout (either slash, UTF-8 or UTF-16, any
case), and in a tar's headers for an owner other than 0. What a file holds
compressed, as ppxai-server does, isn't looked into. Needs Python 3.10.
"""

import os
import re
import sys
import tarfile
import zipfile
from pathlib import Path


def private_folders() -> set[str]:
    """The folders whose names mustn't be in the archive, with `/`."""
    folders = {Path.home(), Path(__file__).parent.parent}
    for name in ("CARGO_HOME", "RUSTUP_HOME", "CARGO_TARGET_DIR"):
        if value := os.environ.get(name):
            folders.add(Path(value))
    folders |= {f.resolve() for f in folders}
    return {f.absolute().as_posix().rstrip("/") for f in folders}


def pattern(folder: str) -> re.Pattern[bytes]:
    """`folder` with any mix of slashes, in UTF-8 or UTF-16."""
    parts = folder.split("/")
    utf8 = rb"[\\/]+".join(re.escape(p.encode()) for p in parts)
    slash16 = rb"(?:[\\/]\x00)+"
    utf16 = slash16.join(re.escape(p.encode("utf-16-le")) for p in parts)
    return re.compile(utf8 + b"|" + utf16, re.IGNORECASE)


def main() -> int:
    archive = Path(sys.argv[1])
    folders = sorted(private_folders())
    patterns = [pattern(f) for f in folders]
    problems: list[str] = []
    files = 0

    def check(name: str, data: bytes) -> None:
        nonlocal files
        files += 1
        for regex in patterns:
            if found := regex.findall(data):
                example = found[0].replace(b"\0", b"").decode(errors="replace")
                problems.append(f"{name}: {example} ({len(found)} times)")

    if archive.suffix == ".zip":
        with zipfile.ZipFile(archive) as z:
            for info in z.infolist():
                if not info.is_dir():
                    check(info.filename, z.read(info))
    else:
        with tarfile.open(archive) as t:
            for member in t:
                if (
                    member.uid
                    or member.gid
                    or member.uname not in ("", "root")
                    or member.gname not in ("", "root", "wheel")
                ):
                    problems.append(
                        f"{member.name}: owned by {member.uname or member.uid}"
                        f":{member.gname or member.gid}"
                    )
                if (file := t.extractfile(member)) is not None:
                    check(member.name, file.read())

    if not files:
        problems.append("no files in the archive")
    for problem in problems:
        print(f"{archive.name}: {problem}", file=sys.stderr)
    if not problems:
        print(f"{files} files, none with the builder's folders or name")
    return bool(problems)


if __name__ == "__main__":
    sys.exit(main())
