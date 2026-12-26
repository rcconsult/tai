#!/bin/sh
# Fetch the released ppxai-server that tai-gui ships with into .local/ppxai/
# (ADR 0018): the server, ppxai's LICENSE, and the notices for what the
# one-file server bundles.
#
# The version is the one tai's contract test last passed against. Change it
# together with every hash below: the servers' and licence archives' are the
# digests GitHub shows for the release's assets.
set -eu

PPXAI_VERSION="1.19.8"
LICENSE_SHA256="1af6e4b7978807be6fe1f76bfee0ace9125ecd211604e5eb0a775e3d29adb317"
# ppxai's release keeps the Intel Mac's notices in an archive of their own.
notices="ppxai-$PPXAI_VERSION-third-party-licenses.zip"
NOTICES_SHA256="a4913c9f32806a25d43a884c2ef3394233d4d29d2d117d858da0549e087b784d"

name=ppxai-server
case "$(uname -s)-$(uname -m)" in
    Linux-x86_64)
        asset=ppxai-server-linux-amd64
        SERVER_SHA256="6ab365e847c46b3f6a105131a49792fb7410e7142e840d2da278617c4346ce0c" ;;
    Darwin-x86_64)
        asset=ppxai-server-macos-intel
        SERVER_SHA256="f04ef05efd2ffaaf24af5d259eb6da561d934541e1878dfce9536ae1deade199"
        notices="ppxai-$PPXAI_VERSION-macos-intel-third-party-licenses.zip"
        NOTICES_SHA256="8d607fa44cdd54253c96c21f937ddb4e9a389962df7c54a2dd134cbc92d276d2" ;;
    Darwin-arm64)
        asset=ppxai-server-macos-arm64
        SERVER_SHA256="3ba31e90bc2fcaf9068b20f9a4c104f7ae922a65e2e5380783fedece88455aa4" ;;
    MINGW*-x86_64 | MSYS*-x86_64)
        asset=ppxai-server-windows.exe
        name=ppxai-server.exe
        SERVER_SHA256="3d71685aab110124e571675a3debcb48c7367ea751a8e0273a3b229473df8455" ;;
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
