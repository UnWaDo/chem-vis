"""Verify the eight Molviz release archives before publication or after downloading."""

import hashlib
from pathlib import Path
import plistlib
import re
import sys
import tarfile
import zipfile


def require(condition, message):
    if not condition:
        raise ValueError(message)


def verify_elf(data, arch):
    require(data[:6] == b"\x7fELF\x02\x01", "Expected a little-endian 64-bit ELF file")
    require(int.from_bytes(data[18:20], "little") == {"x64": 62, "arm64": 183}[arch],
            f"Wrong ELF architecture for {arch}")


def verify_linux(file, arch):
    prefix = f"Molviz-Linux-{arch}/"
    with tarfile.open(file, "r:gz") as archive:
        for name in ("molviz", "xtb/bin/xtb"):
            entry = archive.getmember(prefix + name)
            require(entry.isfile() and entry.mode & 0o111, f"Missing executable {name}")
            with archive.extractfile(entry) as stream:
                verify_elf(stream.read(20), arch)
        verify_guides(archive.getnames(), prefix, prefix + "xtb/")


def verify_guides(names, prefix, xtb):
    for guide in ("README.md", "docs/export.md", "docs/modules.md", "docs/webdav.md",
                  "skills/molviz-use/SKILL.md", "skills/molviz-module/SKILL.md"):
        require(prefix + guide in names, f"Missing {guide}")
    for directory in ("share/licenses/", "share/xtb/", "source/"):
        require(any(name.startswith(xtb + directory) and not name.endswith("/") for name in names),
                f"Missing xTB {directory}")


def verify_zip(file, suffix, version):
    with zipfile.ZipFile(file) as archive:
        require(archive.testzip() is None, f"Invalid CRC in {file}")
        names = archive.namelist()
        require(not any(name.lower().endswith((".keystore", ".p12", ".dpapi", ".jks", ".apk"))
                        for name in names), f"Unexpected signing file or nested APK in {file}")
        if suffix == "Android-arm64.apk":
            for name in ("AndroidManifest.xml", "classes.dex"):
                require(archive.getinfo(name).file_size > 0, f"Missing {name}")
            with archive.open("lib/arm64-v8a/libmolviz_android.so") as lib:
                verify_elf(lib.read(20), "arm64")
        elif suffix == "Windows-x64.zip":
            verify_guides(names, "", "xtb/")
            for name in ("molviz.exe", "xtb/bin/xtb.exe"):
                with archive.open(name) as stream:
                    header = stream.read(64)
                    stream.seek(int.from_bytes(header[60:64], "little"))
                    require(header[:2] == b"MZ" and stream.read(6) == b"PE\0\0\x64\x86",
                            f"Expected a Windows x64 executable for {name}")
        elif suffix.startswith("macOS-"):
            arch = suffix.removeprefix("macOS-").removesuffix(".zip")
            prefix = f"Molviz-macOS-{arch}/"
            app = prefix + "Molviz.app/Contents/"
            verify_guides(names, prefix, app + "Resources/xtb/")
            info = plistlib.loads(archive.read(app + "Info.plist"))
            require(info["CFBundleShortVersionString"] == version, "Incorrect app version")
            require(app + "Resources/xtb/bin/xtb" in names, "Missing macOS xTB")
            with archive.open(app + "MacOS/molviz") as stream:
                cpu = {"arm64": b"\x0c", "x64": b"\x07"}[arch]
                require(stream.read(8) == b"\xcf\xfa\xed\xfe" + cpu + b"\x00\x00\x01",
                        f"Expected a Mach-O {arch} executable")
        elif suffix == "Web.zip":
            html = archive.read("index.html").decode()
            cache = archive.read("offline.js").decode()
            prefix = re.search(r"(static/[a-f0-9]+/)browser\.js", html).group(1)
            for name in ("browser.js", "webdav.js", "molviz_web.js", "molviz_web_bg.wasm"):
                require(prefix + name in names and prefix + name in cache, f"Missing web asset {name}")
            with archive.open(prefix + "molviz_web_bg.wasm") as stream:
                require(stream.read(4) == b"\0asm", "Invalid web binary")
        elif suffix == "Source.zip":
            for name in ("Cargo.lock", "Cargo.toml", "README.md", "scripts/build-apk.ps1",
                         "crates/app/src/lib.rs", "crates/modules/src/lib.rs", "modules/atom_table.rs",
                         "skills/molviz-use/SKILL.md", "skills/molviz-module/SKILL.md"):
                require(f"Molviz-{version}/{name}" in names, f"Missing source file {name}")
        else:
            raise ValueError(suffix)


def main(folder, version):
    sums = {}
    manifest = folder / "SHA256SUMS.txt"
    if manifest.exists():
        for line in manifest.read_text(encoding="utf-8").splitlines():
            digest, name = line.split()
            sums[name] = digest
    for suffix in ("Android-arm64.apk", "Windows-x64.zip", "macOS-x64.zip", "macOS-arm64.zip",
                   "Linux-x64.tar.gz", "Linux-arm64.tar.gz", "Web.zip", "Source.zip"):
        file = folder / f"Molviz-{version}-{suffix}"
        if manifest.exists():
            with file.open("rb") as stream:
                digest = hashlib.file_digest(stream, "sha256").hexdigest()
            require(sums.pop(file.name) == digest, f"Wrong checksum for {file}")
        if suffix.startswith("Linux"):
            verify_linux(file, suffix.split("-")[1].split(".")[0])
        else:
            verify_zip(file, suffix, version)
        print("Verified", file.name)
    require(not sums, "Unexpected files in the manifest")


if __name__ == "__main__":
    main(Path(sys.argv[1]), sys.argv[2])
