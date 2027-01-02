#!/usr/bin/env python3
"""Build the aarch64 PortMaster POC package directly on Windows.

The script caches Zig, cargo-zigbuild, pkgconf, and a small Debian Bullseye
ARM64 sysroot under target/portmaster-local, then produces dist/Legato-portmaster.zip.
It uses only the Python standard library.
"""

from __future__ import annotations

import argparse
import hashlib
import io
import lzma
import os
import shutil
import subprocess
import sys
import tarfile
import urllib.request
import zipfile
from pathlib import Path, PurePosixPath

ROOT = Path(__file__).resolve().parents[2]
TOOLS = ROOT / "target" / "portmaster-local"
DOWNLOADS = TOOLS / "downloads"
SYSROOT = TOOLS / "sysroot"
DEB_INDEX = TOOLS / "Packages.xz"
DEB_INDEX_URL = "https://deb.debian.org/debian/dists/bullseye/main/binary-arm64/Packages.xz"
DEB_BASE = "https://deb.debian.org/debian"
INDEX_FALLBACKS = [
    (
        "https://archive.debian.org/debian/dists/bullseye/main/binary-arm64/Packages.xz",
        "https://archive.debian.org/debian",
    ),
]

ZIG_VERSION = "0.14.1"
ZIG_URL = f"https://ziglang.org/download/{ZIG_VERSION}/zig-x86_64-windows-{ZIG_VERSION}.zip"
ZIG_SHA256 = "554f5378228923ffd558eac35e21af020c73789d87afeabf4bfd16f2e6feed2c"
ZIGB_VERSION = "0.25.1"

PKGCONF_VERSION = "3.0.12"
PKGCONF_URL = (
    "https://github.com/pkgconf/pkgconf/releases/download/"
    f"pkgconf-{PKGCONF_VERSION}/pkgconf-x64-{PKGCONF_VERSION}.msi"
)
PKGCONF_SHA256 = "bba55e813ec77819eb701e87cd26c4fe78ad0b050d83bf759bddc5bfaae81ad6"

# Development packages provide headers, .pc files and unversioned linker names.
# Runtime packages provide the versioned shared libraries those symlinks target.
PACKAGES = [
    "libasound2-dev",
    "libasound2",
    "libxkbcommon-dev",
    "libxkbcommon0",
    "libxkbcommon-x11-dev",
    "libxkbcommon-x11-0",
    "libwayland-dev",
    "libwayland-client0",
    "libwayland-cursor0",
    "libwayland-egl1",
    "libwayland-server0",
    "libx11-dev",
    "libx11-6",
    "libx11-xcb-dev",
    "libx11-xcb1",
    "libxcb1-dev",
    "libxcb1",
    "libxcb-xkb-dev",
    "libxcb-xkb1",
    "libxcursor-dev",
    "libxcursor1",
    "libxi-dev",
    "libxi6",
    "libxrandr-dev",
    "libxrandr2",
    "libxfixes-dev",
    "libxfixes3",
    "libxext-dev",
    "libxext6",
    "libxrender-dev",
    "libxrender1",
    "libbsd-dev",
    "libbsd0",
    "libmd-dev",
    "libmd0",
    "libxau-dev",
    "libxau6",
    "libxdmcp-dev",
    "libxdmcp6",
    "libffi-dev",
    "libffi7",
    "x11proto-dev",
    "xtrans-dev",
]

BUILD_TARGET = "aarch64-unknown-linux-gnu.2.31"
RUST_TARGET = "aarch64-unknown-linux-gnu"


def log(message: str) -> None:
    print(f"==> {message}", flush=True)


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def download(url: str, destination: Path, expected_sha256: str | None = None) -> None:
    if destination.is_file():
        if expected_sha256 is None or sha256(destination) == expected_sha256:
            return
        destination.unlink()
    destination.parent.mkdir(parents=True, exist_ok=True)
    log(f"downloading {url}")
    request = urllib.request.Request(url, headers={"User-Agent": "legato-portmaster-build"})
    with urllib.request.urlopen(request, timeout=120) as response:
        with destination.open("wb") as handle:
            shutil.copyfileobj(response, handle)
    if expected_sha256 is not None and sha256(destination) != expected_sha256:
        destination.unlink()
        raise RuntimeError(f"checksum mismatch for {url}")


def run(command: list[str], env: dict[str, str] | None = None) -> None:
    log(" ".join(command))
    # Merge stderr into stdout so Windows PowerShell wrappers don't surface
    # normal compiler progress as NativeCommandError records.
    subprocess.run(
        command,
        cwd=ROOT,
        env=env,
        stderr=subprocess.STDOUT,
        check=True,
    )


def ensure_zig() -> Path:
    target = TOOLS / "zig"
    existing = next(target.rglob("zig.exe"), None) if target.is_dir() else None
    if existing is not None and (existing.parent / "lib").is_dir():
        return existing
    archive = DOWNLOADS / f"zig-{ZIG_VERSION}.zip"
    download(ZIG_URL, archive, ZIG_SHA256)
    target.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(archive) as bundle:
        bundle.extractall(target)
    matches = [path for path in target.rglob("zig.exe") if (path.parent / "lib").is_dir()]
    if not matches:
        raise RuntimeError("zig.exe was not found in the downloaded archive")
    return matches[0]


def ensure_pkgconf() -> Path:
    existing = TOOLS / "pkgconf" / "pkgconf.exe"
    if existing.is_file():
        return existing
    msi = DOWNLOADS / f"pkgconf-{PKGCONF_VERSION}.msi"
    download(PKGCONF_URL, msi, PKGCONF_SHA256)
    target = TOOLS / "pkgconf"
    if target.exists():
        shutil.rmtree(target)
    target.mkdir(parents=True)
    log("extracting pkgconf MSI")
    subprocess.run(
        ["msiexec", "/a", str(msi), "/qn", f"TARGETDIR={target}"],
        check=True,
    )
    matches = list(target.rglob("pkgconf.exe"))
    if not matches:
        raise RuntimeError("pkgconf.exe was not found in the extracted MSI")
    if matches[0] != existing:
        shutil.copy2(matches[0], existing)
    return existing


def ensure_cargo_zigbuild() -> None:
    if shutil.which("cargo-zigbuild"):
        return
    log(f"installing cargo-zigbuild {ZIGB_VERSION}")
    run(["cargo", "install", "cargo-zigbuild", "--version", ZIGB_VERSION, "--locked"])


def ensure_rust_target() -> None:
    result = subprocess.run(
        ["rustup", "target", "list", "--installed"],
        cwd=ROOT,
        text=True,
        capture_output=True,
        check=True,
    )
    if RUST_TARGET not in result.stdout.splitlines():
        run(["rustup", "target", "add", RUST_TARGET])


def load_deb_index() -> tuple[str, dict[str, dict[str, str]]]:
    urls = [(DEB_INDEX_URL, DEB_BASE), *INDEX_FALLBACKS]
    last_error: Exception | None = None
    for index_url, base in urls:
        try:
            download(index_url, DEB_INDEX)
            raw = lzma.decompress(DEB_INDEX.read_bytes()).decode("utf-8", "replace")
            packages: dict[str, dict[str, str]] = {}
            for stanza in raw.split("\n\n"):
                fields: dict[str, str] = {}
                for line in stanza.splitlines():
                    if line.startswith(" ") or ":" not in line:
                        continue
                    key, value = line.split(":", 1)
                    fields[key.strip()] = value.strip()
                name = fields.get("Package")
                if name:
                    packages[name] = fields
            return base, packages
        except Exception as error:  # noqa: BLE001 - try the next mirror
            last_error = error
    raise RuntimeError(f"could not load Debian packages index: {last_error}")


def extract_ar_member(deb: Path) -> bytes:
    data = deb.read_bytes()
    if not data.startswith(b"!<arch>\n"):
        raise RuntimeError(f"{deb} is not a Debian ar archive")
    position = 8
    while position + 60 <= len(data):
        header = data[position : position + 60]
        name = header[:16].decode("ascii", "replace").strip()
        size = int(header[48:58].decode("ascii").strip())
        position += 60
        member = data[position : position + size]
        position += size + (size % 2)
        if name.startswith("data.tar"):
            return member
    raise RuntimeError(f"{deb} has no data.tar member")


def extract_deb(deb: Path, pending_links: list[tuple[Path, str]]) -> None:
    payload = extract_ar_member(deb)
    with tarfile.open(fileobj=io.BytesIO(payload), mode="r:*") as archive:
        for member in archive.getmembers():
            relative = PurePosixPath(member.name)
            if relative.is_absolute() or ".." in relative.parts:
                continue
            parts = [part for part in relative.parts if part not in ("", ".")]
            if not parts:
                continue
            destination = SYSROOT.joinpath(*parts)
            if member.isdir():
                destination.mkdir(parents=True, exist_ok=True)
            elif member.isfile():
                destination.parent.mkdir(parents=True, exist_ok=True)
                source = archive.extractfile(member)
                if source is not None:
                    destination.write_bytes(source.read())
            elif (
                member.issym()
                and hasattr(member, "linkname")
                and parts[:3] not in (["usr", "share", "doc"], ["usr", "share", "man"])
            ):
                pending_links.append((destination, member.linkname))


def materialize_links(pending_links: list[tuple[Path, str]]) -> None:
    remaining = list(pending_links)
    while remaining:
        deferred: list[tuple[Path, str]] = []
        progressed = False
        for destination, target in remaining:
            if Path(target).is_absolute():
                target_path = SYSROOT / target.lstrip("/\\")
            else:
                target_path = destination.parent / target
            if not target_path.is_file():
                deferred.append((destination, target))
                continue
            destination.parent.mkdir(parents=True, exist_ok=True)
            if destination.exists():
                destination.unlink()
            shutil.copy2(target_path, destination)
            progressed = True
        if not progressed and deferred:
            missing = ", ".join(str(path) for path, _ in deferred[:8])
            raise RuntimeError(f"could not resolve sysroot symlinks: {missing}")
        remaining = deferred


def ensure_sysroot() -> None:
    marker = TOOLS / "sysroot-packages.txt"
    marker_text = "\n".join(PACKAGES) + "\n"
    if (
        marker.is_file()
        and marker.read_text(encoding="utf-8") == marker_text
        and (SYSROOT / "usr" / "lib" / "aarch64-linux-gnu" / "pkgconfig").is_dir()
    ):
        return
    if SYSROOT.exists():
        shutil.rmtree(SYSROOT)
    SYSROOT.mkdir(parents=True)
    base, index = load_deb_index()
    pending_links: list[tuple[Path, str]] = []
    for package in PACKAGES:
        fields = index.get(package)
        if fields is None:
            raise RuntimeError(f"Debian package {package} was not found in the Bullseye index")
        version = fields.get("Version", "unknown")
        filename = fields["Filename"]
        expected = fields.get("SHA256")
        deb = DOWNLOADS / f"{package}_{version}_{fields.get('Architecture', 'arm64')}.deb"
        download(f"{base}/{filename}", deb, expected)
        extract_deb(deb, pending_links)
    materialize_links(pending_links)
    marker.write_text(marker_text, encoding="utf-8")
    log(f"sysroot ready at {SYSROOT}")


def build(binary: Path) -> None:
    zig = ensure_zig()
    pkgconf = ensure_pkgconf()
    ensure_cargo_zigbuild()
    ensure_rust_target()
    ensure_sysroot()

    zig_dir = zig.parent
    pkgconf_dir = pkgconf.parent
    sysroot_posix = SYSROOT.as_posix()
    pkgconfig_paths = [
        f"{sysroot_posix}/usr/lib/aarch64-linux-gnu/pkgconfig",
        f"{sysroot_posix}/usr/share/pkgconfig",
        f"{sysroot_posix}/usr/lib/pkgconfig",
    ]
    env = os.environ.copy()
    env["PATH"] = os.pathsep.join([str(zig_dir), str(pkgconf_dir), env.get("PATH", "")])
    env["PKG_CONFIG"] = str(pkgconf)
    env["PKG_CONFIG_ALLOW_CROSS"] = "1"
    env["PKG_CONFIG_SYSROOT_DIR"] = sysroot_posix
    env["PKG_CONFIG_LIBDIR"] = os.pathsep.join(pkgconfig_paths)
    env["PKG_CONFIG_PATH"] = os.pathsep.join(pkgconfig_paths)
    env["PKG_CONFIG_DONT_DEFINE_PREFIX"] = "1"
    target_dir = TOOLS / "cargo-target"
    env["CARGO_TARGET_DIR"] = str(target_dir)
    # cargo-zigbuild generates its own zig cc/ar wrappers. Setting CC/AR
    # manually prevents those wrappers from filtering Rust-style target flags.

    run(
        [
            "cargo",
            "zigbuild",
            "--release",
            "--locked",
            "--target",
            BUILD_TARGET,
            "-p",
            "legato-desktop",
            "--no-default-features",
            "--features",
            "portmaster",
        ],
        env,
    )
    source = target_dir / RUST_TARGET / "release" / "legato"
    if not source.is_file():
        raise RuntimeError(f"build did not produce {source}")
    binary.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(source, binary)


def verify_elf(path: Path) -> None:
    header = path.read_bytes()[:20]
    if header[:4] != b"\x7fELF":
        raise RuntimeError(f"{path} is not an ELF binary")
    if header[4] != 2 or header[5] != 1:
        raise RuntimeError(f"{path} is not a 64-bit little-endian ELF binary")
    machine = int.from_bytes(header[18:20], "little")
    if machine != 183:
        raise RuntimeError(f"{path} is not an AArch64 ELF binary (machine {machine})")


def add_file(archive: zipfile.ZipFile, source: Path, name: str, mode: int) -> None:
    info = zipfile.ZipInfo(name, date_time=(2027, 1, 1, 0, 0, 0))
    info.compress_type = zipfile.ZIP_DEFLATED
    info.create_system = 3
    info.external_attr = (mode & 0xFFFF) << 16
    archive.writestr(info, source.read_bytes(), compresslevel=9)


def package(binary: Path, output: Path) -> None:
    verify_elf(binary)
    packaging = ROOT / "packaging" / "portmaster"
    entries = [
        (packaging / "port.json", "port.json", 0o644),
        (packaging / "gameinfo.xml", "gameinfo.xml", 0o644),
        (packaging / "Legato.sh", "Legato.sh", 0o755),
        (binary, "legato/legato", 0o755),
        (packaging / "legato.gptk", "legato/legato.gptk", 0o644),
        (packaging / "default-settings.json", "legato/default-settings.json", 0o644),
        (packaging / "README.txt", "legato/README.txt", 0o644),
        (ROOT / "docs" / "screenshot.png", "legato/screenshot.png", 0o644),
    ]
    output.parent.mkdir(parents=True, exist_ok=True)
    if output.exists():
        output.unlink()
    with zipfile.ZipFile(output, "w") as archive:
        for source, name, mode in entries:
            add_file(archive, source, name, mode)
    log(f"built PortMaster POC package at {output}")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--output",
        type=Path,
        default=ROOT / "dist" / "Legato-portmaster.zip",
        help="where to write the PortMaster package",
    )
    args = parser.parse_args()
    TOOLS.mkdir(parents=True, exist_ok=True)
    binary = TOOLS / "legato-aarch64"
    build(binary)
    package(binary, args.output.resolve())
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except subprocess.CalledProcessError as error:
        print(f"command failed with exit code {error.returncode}", file=sys.stderr)
        raise SystemExit(error.returncode)
