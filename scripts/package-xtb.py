"""Package the previously built x64 Windows executable with a verified xTB sidecar."""

import hashlib
import os
from pathlib import Path, PurePosixPath
import shutil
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


def main() -> None:
    exe = RELEASE / "molviz.exe"
    if not exe.is_file():
        raise SystemExit("Build first with cargo build --locked --release -p molviz-desktop")
    files = install_sidecar()
    source = asset(SOURCE)
    destination = RELEASE / "Molviz-Windows-x64.zip"
    temporary = destination.with_suffix(".zip.part")
    with ZipFile(temporary, "w", compression=ZIP_DEFLATED, compresslevel=6) as archive:
        for file in [exe, *files]:
            archive.write(file, file.relative_to(RELEASE).as_posix())
        archive.write(source, f"xtb/source/{SOURCE}", compress_type=0)
        archive.write(ROOT / "README.md", "README.md")
        archive.writestr(
            "START.txt",
            (
                "Molviz for Windows x64\r\n\r\n"
                "Extract the entire archive and run molviz.exe.\r\n"
                "Keep the xtb directory beside molviz.exe for Calculate.\r\n"
                "View > Saved stores named styles. Include camera also saves the pose.\r\n"
                "Edit opens a draft. Viewer opens that draft as XYZ in memory.\r\n"
                "Calculate runs locally and opens the result in the main viewer.\r\n"
                "Back returns to the previous document or draft.\r\n"
                "Use Save files to keep the xTB output.\r\n\r\n"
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
    print(destination)
    print("SHA256", digest(destination))


if __name__ == "__main__":
    main()
