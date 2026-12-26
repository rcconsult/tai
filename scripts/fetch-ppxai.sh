#!/bin/sh
# Fetch the released ppxai-server that tai-gui ships with into .local/ppxai/
# (ADR 0018): the server, ppxai's LICENSE, and the notices for what the
# one-file server bundles.
#
# The version is the one tai's contract test last passed against. Change it
# together with every hash below: the servers' and licence archives' are the
# digests GitHub shows for the release's assets.
#
# 1.19.7 is for development only. Its Windows notice leaves out Python's own
# libraries and Microsoft's runtime DLLs, and ADR 0018 ships only a release
# whose notices are complete on every platform.
set -eu

PPXAI_VERSION="1.19.7"
LICENSE_SHA256="1af6e4b7978807be6fe1f76bfee0ace9125ecd211604e5eb0a775e3d29adb317"
# ppxai's release keeps the Intel Mac's notices in an archive of their own.
notices="ppxai-$PPXAI_VERSION-third-party-licenses.zip"
NOTICES_SHA256="da23b3bd3a9e76de5daa31e15554c254d844e40e528e91d1dcbd3cfc1dabd996"

name=ppxai-server
case "$(uname -s)-$(uname -m)" in
    Linux-x86_64)
        asset=ppxai-server-linux-amd64
        SERVER_SHA256="0a263c611553cd4ea991cb120e26ba2f8cc7bb24181b43e127bb981fa1d88fc1" ;;
    Darwin-x86_64)
        asset=ppxai-server-macos-intel
        SERVER_SHA256="553e708185d08d209df7fae5bfc7946971c5ada8fa25797e5eeedebb13e1bce8"
        notices="ppxai-$PPXAI_VERSION-macos-intel-third-party-licenses.zip"
        NOTICES_SHA256="d7d7d44a53fc34c622bdf550b88752cb405c6e3eadc59c104525d79b6a4c10e0" ;;
    Darwin-arm64)
        asset=ppxai-server-macos-arm64
        SERVER_SHA256="325bdfb2b3474e3981ce8f96700d92edd0f553f16df1fad1fc182835bef330d7" ;;
    MINGW*-x86_64 | MSYS*-x86_64)
        asset=ppxai-server-windows.exe
        name=ppxai-server.exe
        SERVER_SHA256="8a86fb3e2984573cad93b3462a72dcb1bc0d21ef4368ed6fa0950e7c3ac75e63" ;;
    *)
        # tai-gui still finds a server the user installed.
        echo "ppxai releases no server for $(uname -s) $(uname -m); none fetched" >&2
        exit 0 ;;
esac

root=$(cd "$(dirname "$0")/.." && pwd)
dest="$root/.local/ppxai"

sha() {
    if command -v sha256sum >/dev/null; then
        sha256sum "$1" | cut -d' ' -f1
    else
        shasum -a 256 "$1" | cut -d' ' -f1
    fi
}

# The stamp is written last, and names every pin.
stamp="$PPXAI_VERSION $SERVER_SHA256 $NOTICES_SHA256 $LICENSE_SHA256"
if [ "$(cat "$dest/.stamp" 2>/dev/null || true)" = "$stamp" ] &&
    [ -s "$dest/LICENSE" ] && [ -s "$dest/THIRD-PARTY-LICENSES.txt" ] &&
    [ -f "$dest/$name" ] && [ "$(sha "$dest/$name")" = "$SERVER_SHA256" ]; then
    echo "ppxai-server $PPXAI_VERSION in $dest"
    exit 0
fi

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

# fetch URL FILE SHA256
fetch() {
    curl -sSfL "$1" -o "$2"
    got=$(sha "$2")
    if [ "$got" != "$3" ]; then
        echo "sha256 mismatch for $1: got $got, want $3" >&2
        exit 1
    fi
}
release="https://github.com/rcconsult/ppxai/releases/download/v$PPXAI_VERSION"
mkdir "$tmp/new"
echo "fetching ppxai-server $PPXAI_VERSION (50-65 MB) from ppxai's release" >&2
fetch "$release/$asset" "$tmp/new/$name" "$SERVER_SHA256"
fetch "$release/$notices" "$tmp/notices.zip" "$NOTICES_SHA256"
fetch "https://raw.githubusercontent.com/rcconsult/ppxai/v$PPXAI_VERSION/LICENSE" \
    "$tmp/new/LICENSE" "$LICENSE_SHA256"
# The archive has a notice for each of ppxai's programs; take the server's.
# Python, since Git Bash may have no unzip.
python3 -I -c 'import sys, zipfile
sys.stdout.buffer.write(zipfile.ZipFile(sys.argv[1]).read(sys.argv[2]))' \
    "$tmp/notices.zip" "$asset.THIRD-PARTY-LICENSES.txt" >"$tmp/new/THIRD-PARTY-LICENSES.txt"
[ -s "$tmp/new/THIRD-PARTY-LICENSES.txt" ] || {
    echo "$notices has no notice for $asset" >&2
    exit 1
}
chmod +x "$tmp/new/$name"

mkdir -p "$dest"
for file in "$name" LICENSE THIRD-PARTY-LICENSES.txt; do
    mv -f "$tmp/new/$file" "$dest/$file"
done
echo "$stamp" >"$dest/.stamp"
echo "ppxai-server $PPXAI_VERSION in $dest"
