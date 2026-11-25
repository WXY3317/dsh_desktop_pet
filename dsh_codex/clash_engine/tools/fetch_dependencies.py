"""Fetch upstream runtime dependencies without bundling binaries in the source repository."""

import argparse
import hashlib
import io
from pathlib import Path
import sys
import urllib.request
import zipfile

ROOT = Path(__file__).resolve().parents[1]
WINDOWS_VERSION = "1.19.34"
WINDOWS_SHA256 = "cd6738d4648cc1a5f48049a1343b697ab510889d648f045c5c780fc1ab443a79"
ANDROID_VERSION = "0.3.14"
ANDROID_SHA256 = "7c3a68a4ef9afcb5018e167dc70fba7485652d0a0e29ba006703cf00fed9e230"


def fetch(url, digest=None):
    request = urllib.request.Request(url, headers={"User-Agent": "ClashOne-build"})
    with urllib.request.urlopen(request, timeout=120) as response:
        data = response.read()
    actual = hashlib.sha256(data).hexdigest()
    if digest and actual != digest:
        raise RuntimeError("Dependency checksum mismatch; refusing to install")
    return data


def write(relative, data):
    target = ROOT / relative
    target.parent.mkdir(parents=True, exist_ok=True)
    temporary = target.with_suffix(target.suffix + ".download")
    temporary.write_bytes(data)
    temporary.replace(target)
    print("Ready:", relative)


def windows():
    target = ROOT / "core/verge-mihomo.exe"
    if not target.exists():
        name = f"mihomo-windows-amd64-compatible-v{WINDOWS_VERSION}.zip"
        data = fetch(
            f"https://github.com/MetaCubeX/mihomo/releases/download/v{WINDOWS_VERSION}/{name}",
            WINDOWS_SHA256,
        )
        with zipfile.ZipFile(io.BytesIO(data)) as archive:
            executables = [n for n in archive.namelist() if n.endswith(".exe")]
            if len(executables) != 1:
                raise RuntimeError("Unexpected upstream archive layout")
            write("core/verge-mihomo.exe", archive.read(executables[0]))
    for name in ("geoip.dat", "geosite.dat"):
        if not (ROOT / "data" / name).exists():
            write(
                "data/" + name,
                fetch(
                    "https://github.com/MetaCubeX/meta-rules-dat/releases/download/latest/" + name
                ),
            )


def android():
    target = ROOT / f"android/app/libs/mihomo-{ANDROID_VERSION}.aar"
    if target.exists():
        if hashlib.sha256(target.read_bytes()).hexdigest() != ANDROID_SHA256:
            raise RuntimeError("Existing Android AAR checksum mismatch")
        print("Android AAR checksum verified")
        return
    name = f"libmihomo-android-v{ANDROID_VERSION}.aar"
    write(
        f"android/app/libs/mihomo-{ANDROID_VERSION}.aar",
        fetch(
            f"https://github.com/oviron/libmihomo-android/releases/download/v{ANDROID_VERSION}/{name}",
            ANDROID_SHA256,
        ),
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("platform", choices=("windows", "android", "all"))
    args = parser.parse_args()
    if args.platform in ("windows", "all"):
        windows()
    if args.platform in ("android", "all"):
        android()


if __name__ == "__main__":
    try:
        main()
    except Exception as error:
        print("Dependency setup failed:", error, file=sys.stderr)
        sys.exit(1)
