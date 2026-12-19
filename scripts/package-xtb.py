"""Package a native Molviz build with a verified, platform-specific xTB executable."""

import hashlib
import json
import os
import platform
import plistlib
from pathlib import Path, PurePosixPath
import shutil
import subprocess
import sys
import tarfile
import tempfile
import urllib.request
from zipfile import ZIP_DEFLATED, ZipFile

ROOT = Path(__file__).resolve().parents[1]
CACHE = ROOT / "build"
RELEASE = ROOT / os.getenv("CARGO_TARGET_DIR", "target") / "release"
VERSION = "6.8.0"
RELEASE_URL = f"https://github.com/grimme-lab/xtb/releases/download/v{VERSION}"
BINARY = f"xtb-{VERSION}-windows-x86_64-openblas.zip"
SOURCE = f"xtb-{VERSION}-source.tar.xz"
SHA256 = {
    BINARY: "abd7f74d60908925a7e88a030f83d448253ff4e087451f9b13aeda755eb7b98d",
    SOURCE: "12a91ba662eb88d966febd2bb9936e20fa19c8e0258ba0d8a75efb02a1c6bcc6",
}
UNIX = {
    ("Linux", "x64"): (
        "linux-x86_64-ifx-mkl",
        "db090333361749ae0d9ccf0ce7c0035c0000f2ebad0847f6d77191d1954f4d68",
    ),
    ("Linux", "arm64"): (
        "linux-aarch64-openblas",
        "a92d4c8ccbc17b63a6aafb76ab1426df40cef8421e599fe054d4afc2a2f604df",
    ),
    ("macOS", "x64"): (
        "macos-x86_64-openblas",
        "247c9a58e3c01174dbd4cf905c708b6bf9ed24abcd2cb58b49022951f8ea01d9",
    ),
    ("macOS", "arm64"): (
        "macos-arm64-openblas",
        "fdbbf60abdc3fdd8bde24bfecba2cb12d23ad4e1c59ba283037f0212ca4a3cc9",
    ),
}
SHA256.update({f"xtb-{VERSION}-{build}.tar.xz": checksum for build, checksum in UNIX.values()})
GUIDES = [
    "README.md",
    "docs/export.md",
    "docs/modules.md",
    "docs/webdav.md",
    "modules/atom_table.rs",
    "crates/app/src/view/night.toml",
    "skills/molviz-use/SKILL.md",
    "skills/molviz-module/SKILL.md",
]


def digest(path: Path) -> str:
    hasher = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            hasher.update(chunk)
    return hasher.hexdigest()


def asset(name: str) -> Path:
    CACHE.mkdir(exist_ok=True)
    file = CACHE / name
    if not file.exists():
        temp = file.with_suffix(file.suffix + ".part")
        with urllib.request.urlopen(f"{RELEASE_URL}/{name}", timeout=90) as response:
            with temp.open("wb") as target:
                shutil.copyfileobj(response, target)
        if digest(temp) != SHA256[name]:
            raise RuntimeError(f"Unexpected download checksum for {name}")
        temp.replace(file)
    if digest(file) != SHA256[name]:
        raise RuntimeError(f"Invalid cached file {file}")
    return file


def install_sidecar() -> list[Path]:
    files = []
    with ZipFile(asset(BINARY)) as package:
        for item in package.infolist():
            if item.is_dir() or not (
                item.filename == "stage/bin/xtb.exe"
                or item.filename.startswith(("stage/share/xtb/", "stage/share/licenses/"))
            ):
                continue
            relative = PurePosixPath(item.filename).relative_to("stage")
            if ".." in relative.parts or "\\" in item.filename or ":" in item.filename:
                raise RuntimeError(f"Invalid archive entry {item.filename}")
            path = RELEASE / "xtb" / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            data = package.read(item)
            if not path.is_file() or digest(path) != hashlib.sha256(data).hexdigest():
                path.write_bytes(data)
            files.append(path)
    if (RELEASE / "xtb/bin/xtb.exe") not in files:
        raise RuntimeError("The release does not contain xtb.exe")
    return files


def check_xtb(sidecar: Path) -> None:
    """Run a single point in an empty directory with the actual packaged binary."""
    env = dict(os.environ, XTBHOME=str(sidecar), XTBPATH=str(sidecar / "share/xtb"))
    env.update(OMP_NUM_THREADS="1", OPENBLAS_NUM_THREADS="1", MKL_NUM_THREADS="1")
    exe = sidecar / "bin" / ("xtb.exe" if os.name == "nt" else "xtb")
    with tempfile.TemporaryDirectory() as work:
        Path(work, "test.xyz").write_text("3\nwater\nO 0 0 0\nH .76 .58 0\nH -.76 .58 0\n")
        probe = subprocess.run(
            [str(exe), "test.xyz", "--sp", "--norestart"], cwd=work, env=env,
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=90,
        )
        if probe.returncode or b"TOTAL ENERGY" not in probe.stdout:
            raise RuntimeError(probe.stdout.decode(errors="replace")[-2000:])
    print("xTB water single point passed")


def install_unix_sidecar(system: str, arch: str, sidecar: Path) -> None:
    build = UNIX[system, arch][0]
    with tarfile.open(asset(f"xtb-{VERSION}-{build}.tar.xz"), "r:xz") as package:
        for item in package:
            if not item.isfile() or not (
                item.name == "stage/bin/xtb"
                or item.name.startswith(("stage/share/xtb/", "stage/share/licenses/"))
            ):
                continue
            relative = PurePosixPath(item.name).relative_to("stage")
            if ".." in relative.parts or "\\" in item.name or ":" in item.name:
                raise RuntimeError(f"Invalid archive entry {item.name}")
            path = sidecar / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            with package.extractfile(item) as src, path.open("wb") as target:
                shutil.copyfileobj(src, target)
            path.chmod(0o755 if item.name == "stage/bin/xtb" else 0o644)
    if not (sidecar / "bin/xtb").is_file() or not (sidecar / "share/licenses").is_dir():
        raise RuntimeError("Missing xTB executable or licenses")
    folder = sidecar / "source"
    folder.mkdir()
    shutil.copyfile(asset(SOURCE), folder / SOURCE)


def package_unix() -> Path:
    system = "macOS" if sys.platform == "darwin" else "Linux"
    arch = {"aarch64": "arm64", "arm64": "arm64", "x86_64": "x64"}[platform.machine()]
    exe = RELEASE / "molviz"
    # Use the version Cargo resolved for this binary. Apple's command-line
    # tools can provide Python 3.9 without the tomllib standard library module.
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--format-version=1", "--no-deps"], cwd=ROOT
    ))
    version = next(p["version"] for p in metadata["packages"] if p["name"] == "molviz-desktop")
    stem = f"Molviz-{system}-{arch}"
    with tempfile.TemporaryDirectory(dir=RELEASE) as tmp:
        folder = Path(tmp) / stem
        folder.mkdir()
        if system == "macOS":
            app = folder / "Molviz.app"
            contents = app / "Contents"
            (contents / "MacOS").mkdir(parents=True)
            info = {
                "CFBundleExecutable": "molviz", "CFBundleName": "Molviz",
                "CFBundleIdentifier": "dev.molviz.app", "CFBundlePackageType": "APPL",
                "CFBundleShortVersionString": version, "CFBundleVersion": version,
                "NSHighResolutionCapable": True,
            }
            (contents / "Info.plist").write_bytes(plistlib.dumps(info))
            shutil.copy2(exe, contents / "MacOS/molviz")
            sidecar = contents / "Resources/xtb"
        else:
            shutil.copy2(exe, folder / "molviz")
            sidecar = folder / "xtb"
        install_unix_sidecar(system, arch, sidecar)
        if system == "macOS":
            for path in [sidecar / "bin/xtb", app]:
                subprocess.run(["codesign", "--force", "--sign", "-", "--timestamp=none", path], check=True)
            subprocess.run(["codesign", "--verify", "--strict", "--deep", app], check=True)
        check_xtb(sidecar)
        for name in GUIDES:
            dest = folder / name
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(ROOT / name, dest)
        (folder / "START.txt").write_text(
            ("Open Molviz.app.\n" if system == "macOS" else "Run ./molviz from the extracted directory.\n")
            + f"Molviz {version} for {system} {arch}\n"
            + f"Includes xTB {VERSION} from https://github.com/grimme-lab/xtb/releases/tag/v{VERSION}\n"
            + f"The xTB licenses and source are under {sidecar.relative_to(folder)}/share/licenses and source.\n"
        )
        if system == "macOS":
            result = RELEASE / (stem + ".zip")
            subprocess.run(["ditto", "-c", "-k", "--keepParent", folder, result], check=True)
            with ZipFile(result) as z:
                if z.testzip():
                    raise RuntimeError("Invalid macOS archive")
        else:
            result = RELEASE / (stem + ".tar.gz")
            with tarfile.open(result, "w:gz", compresslevel=6) as archive:
                archive.add(folder, arcname=stem)
            with tarfile.open(result, "r:gz") as archive:
                if not archive.getmember(stem + "/molviz").mode & 0o111:
                    raise RuntimeError("Molviz executable lost its permissions")
    return result


def package_windows() -> Path:
    exe = RELEASE / "molviz.exe"
    if not exe.is_file():
        raise SystemExit("Build first with cargo build --locked --release -p molviz-desktop")
    files = install_sidecar()
    check_xtb(RELEASE / "xtb")
    source = asset(SOURCE)
    destination = RELEASE / "Molviz-Windows-x64.zip"
    temporary = destination.with_suffix(".zip.part")
    with ZipFile(temporary, "w", compression=ZIP_DEFLATED, compresslevel=6) as archive:
        for file in [exe, *files]:
            archive.write(file, file.relative_to(RELEASE).as_posix())
        archive.write(source, f"xtb/source/{SOURCE}", compress_type=0)
        for path in GUIDES:
            archive.write(ROOT / path, path)
        archive.writestr(
            "START.txt",
            (
                "Molviz for Windows x64\r\n\r\n"
                "Extract the entire archive and run molviz.exe.\r\n"
                "Keep the xtb directory beside molviz.exe for Calculate.\r\n"
                "Open Settings (Ctrl+,) for mouse actions, shortcuts and modules.\r\n"
                "File > Export (Ctrl+S) saves a structure or a frame range.\r\n"
                "See docs/export.md and docs/modules.md for templates and WebAssembly.\r\n"
                "View > Saved stores named styles. Include camera also saves the pose.\r\n"
                "Edit opens a draft. Viewer opens that draft as XYZ in memory.\r\n"
                "Calculate runs locally and opens the result in the main viewer.\r\n"
                "Back returns to the previous document or draft.\r\n"
                "Use Summary > Save files to keep the xTB output.\r\n\r\n"
                f"xTB {VERSION} is a separate, unmodified executable by the xTB authors.\r\n"
                f"https://github.com/grimme-lab/xtb/releases/tag/v{VERSION}\r\n"
                "Licenses and notices are under xtb/share/licenses/.\r\n"
                f"The corresponding source archive is xtb/source/{SOURCE}.\r\n"
                "MOLVIZ_XTB optionally selects another installed xTB executable.\r\n"
            ),
        )
    with ZipFile(temporary) as archive:
        if bad := archive.testzip():
            raise RuntimeError(f"Corrupt archive member {bad}")
    temporary.replace(destination)
    return destination


def main() -> None:
    destination = package_windows() if os.name == "nt" else package_unix()
    print(destination)
    print("SHA256", digest(destination))


if __name__ == "__main__":
    main()
