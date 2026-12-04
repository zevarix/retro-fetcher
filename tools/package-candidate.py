#!/usr/bin/env python3
"""Build a local Retro Fetcher candidate from an exact Git revision."""

import argparse
import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import platform
import plistlib
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import zipfile
import zlib


WINDOWS = "x86_64-pc-windows-msvc"
LINUX = "x86_64-unknown-linux-gnu"
MACOS = {"aarch64-apple-darwin", "x86_64-apple-darwin"}
DESKTOP_ID = "com.retrodistro.retrofetcher"
MACOS_APP = "Retro Fetcher.app/Contents"
NOTICE_NAME = re.compile(r"(?:licen[cs]es?|copying|copyright|notice|unlicense)(?:[.\-_]|$)", re.I)


def command_output(command, directory, env=None):
    return subprocess.check_output(command, cwd=directory, env=env, encoding="utf-8").strip()


def sha256(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def linux_glibc_minimum(binary):
    output = command_output(
        ["readelf", "--wide", "--version-info", str(binary)],
        binary.parent,
        env={**os.environ, "LC_ALL": "C"},
    )
    # Only imported symbol versions constrain the executable's runtime.
    requirements = output.partition("Version needs section ")[2]
    versions = re.findall(r"\bName:\s+GLIBC_(\d+(?:\.\d+)+)\b", requirements)
    if not versions:
        raise ValueError("Could not determine the Linux executable's glibc symbol requirement")
    return max(versions, key=lambda version: tuple(map(int, version.split("."))))


def dependency_notices(metadata, root_names):
    dependencies = {node["id"]: node["deps"] for node in metadata["resolve"]["nodes"]}
    packages = {package["id"]: package for package in metadata["packages"]}
    workspace_members = set(metadata["workspace_members"])
    pending = [
        package_id for package_id, package in packages.items() if package["name"] in root_names
    ]
    visited = set()
    notices = {}
    inventory = []
    while pending:
        package_id = pending.pop()
        if package_id in visited:
            continue
        visited.add(package_id)
        pending.extend(
            dep["pkg"] for dep in dependencies[package_id]
            if any(kind["kind"] is None for kind in dep["dep_kinds"])
        )
        package = packages[package_id]
        if package_id in workspace_members:
            continue
        label = f"{package['name']}-{package['version']}"
        declared_license = package["license"] or package["license_file"] or "unspecified"
        inventory.append(f"{label}\t{declared_license}")
        root = Path(package["manifest_path"]).parent
        paths = {
            path for path in root.iterdir() if path.is_file() and NOTICE_NAME.match(path.name)
        }
        if package["license_file"]:
            paths.add(root / package["license_file"])
        for path in paths:
            notices[f"licenses/{label}/{path.name}"] = path.read_bytes()

    inventory_text = "\n".join(["Dependency\tDeclared license", *sorted(inventory), ""])
    notices["licenses/dependencies.tsv"] = inventory_text.encode("utf-8")
    return notices


def write_archive(path, entries, windows):
    if windows:
        with zipfile.ZipFile(path, "x") as archive:
            for name, payload in sorted(entries.items()):
                info = zipfile.ZipInfo(name, date_time=(2000, 1, 1, 0, 0, 0))
                info.create_system = 3
                mode = 0o100755 if name.endswith(".exe") else 0o100644
                info.external_attr = mode << 16
                archive.writestr(info, payload)
        return

    with path.open("xb") as output:
        with gzip.GzipFile(filename="", mode="wb", fileobj=output, mtime=0) as compressed:
            with tarfile.open(fileobj=compressed, mode="w", format=tarfile.USTAR_FORMAT) as archive:
                for name, payload in sorted(entries.items()):
                    info = tarfile.TarInfo(name)
                    executable = name.endswith(("/retro-fetcher", "/retro-fetcher-desktop"))
                    info.mode = 0o755 if executable else 0o644
                    if isinstance(payload, str):
                        info.type = tarfile.SYMTYPE
                        info.linkname = payload
                        archive.addfile(info)
                        continue
                    info.size = len(payload)
                    archive.addfile(info, io.BytesIO(payload))


def macos_desktop_bundle(assets, scratch, version, executable):
    iconset = scratch / "RetroFetcher.iconset"
    iconset.mkdir()
    for size in (16, 32, 128, 256, 512):
        for scale in (1, 2):
            pixels = str(size * scale)
            suffix = "@2x" if scale == 2 else ""
            subprocess.run(
                ["/usr/bin/sips", "-z", pixels, pixels, str(assets / "retro-fetcher.png"),
                 "--out", str(iconset / f"icon_{size}x{size}{suffix}.png")],
                check=True,
                stdout=subprocess.DEVNULL,
            )
    icon = scratch / "RetroFetcher.icns"
    subprocess.run(
        ["/usr/bin/iconutil", "-c", "icns", "-o", str(icon), str(iconset)],
        check=True,
    )
    bundle_version = re.split(r"[+-]", version, maxsplit=1)[0]
    info = {
        "CFBundleName": "Retro Fetcher",
        "CFBundleIdentifier": DESKTOP_ID,
        "CFBundleExecutable": "retro-fetcher-desktop",
        "CFBundleIconFile": icon.name,
        "CFBundlePackageType": "APPL",
        "CFBundleShortVersionString": bundle_version,
        "CFBundleVersion": bundle_version,
        "NSHighResolutionCapable": True,
    }
    desktop_path = f"{MACOS_APP}/MacOS/retro-fetcher-desktop"
    return {
        f"{MACOS_APP}/Info.plist": plistlib.dumps(info),
        f"{MACOS_APP}/Resources/{icon.name}": icon.read_bytes(),
        desktop_path: executable,
        # Keep the existing desktop command as a relative link to the bundle.
        "retro-fetcher-desktop": desktop_path,
    }


def build_candidate(repository, scratch, revision, toolchain):
    source = scratch / "source"
    source.mkdir()
    source_archive = scratch / "source.tar"
    subprocess.run(
        ["git", "archive", "--format=tar", f"--output={source_archive}", revision],
        cwd=repository,
        check=True,
    )
    with tarfile.open(source_archive) as archive:
        archive.extractall(source, filter="data")

    cargo = ["cargo", f"+{toolchain}"]
    rustc = command_output(["rustc", f"+{toolchain}", "-vV"], source)
    target = next((line[6:] for line in rustc.splitlines() if line.startswith("host: ")), None)
    if target not in {WINDOWS, LINUX, *MACOS}:
        raise ValueError(f"Unsupported native build target {target}")
    windows = target == WINDOWS

    metadata = json.loads(command_output(
        [*cargo, "metadata", "--locked", "--no-deps", "--format-version=1"], source,
    ))
    packages = {"retro-fetcher", "retro-fetcher-desktop"}
    versions = {
        package["name"]: package["version"] for package in metadata["packages"]
        if package["name"] in packages
    }
    if versions.keys() != packages or len(set(versions.values())) != 1:
        raise ValueError("The candidate packages must share one version")
    version = versions["retro-fetcher"]
    label = f"retro-fetcher-{version}-{target}-{revision[:12]}"

    env = os.environ.copy()
    cargo_home = Path(env.get("CARGO_HOME", Path.home() / ".cargo")).resolve()
    flags = [f"--remap-path-prefix={scratch}=/build", f"--remap-path-prefix={cargo_home}=/cargo"]
    if windows:
        flags.append("-Clink-arg=/Brepro")
    env["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join(flags)
    env["CARGO_PROFILE_RELEASE_STRIP"] = "symbols"
    env["RETRO_FETCHER_BUILD_REVISION"] = revision
    env["SOURCE_DATE_EPOCH"] = command_output(
        ["git", "show", "-s", "--format=%ct", revision], repository,
    )
    target_dir = scratch / "target"
    build = [
        *cargo, "build", "--locked", "--release", "--target", target, "--target-dir", str(target_dir),
    ]
    for package in sorted(packages):
        build.extend(["-p", package])
    subprocess.run(build, cwd=source, env=env, check=True)

    metadata = json.loads(command_output(
        [*cargo, "metadata", "--locked", "--format-version=1", "--filter-platform", target], source,
    ))
    binary_dir = target_dir / target / "release"
    suffix = ".exe" if windows else ""
    binaries = {f"{package}{suffix}": binary_dir / f"{package}{suffix}" for package in packages}
    reported_version = command_output([str(binaries[f"retro-fetcher{suffix}"]), "--version"], scratch)
    if reported_version != f"Retro Fetcher {version}":
        raise ValueError(f"Unexpected CLI version {reported_version}")

    manifest = {
        "version": version,
        "revision": revision,
        "target": target,
        "rustc": rustc,
        "cargo": command_output([*cargo, "--version"], source),
        "python": platform.python_version(),
        "binaries_sha256": {name: sha256(path) for name, path in binaries.items()},
    }
    if target == LINUX:
        glibc_by_binary = {name: linux_glibc_minimum(path) for name, path in binaries.items()}
        manifest["glibc_minimum_by_binary"] = glibc_by_binary
        manifest["glibc_minimum"] = max(
            glibc_by_binary.values(), key=lambda version: tuple(map(int, version.split("."))),
        )
    if target in MACOS:
        manifest["macos_builder"] = platform.mac_ver()[0]
        manifest["macos_sdk"] = command_output(
            ["xcrun", "--sdk", "macosx", "--show-sdk-version"], source,
        )
    if not windows:
        manifest["zlib"] = zlib.ZLIB_RUNTIME_VERSION
    entries = {name: path.read_bytes() for name, path in binaries.items()}
    assets = source / "gui" / "assets"
    if target in MACOS:
        entries.update(
            macos_desktop_bundle(assets, scratch, version, entries["retro-fetcher-desktop"])
        )
    if target == LINUX:
        launcher = f"{DESKTOP_ID}.desktop"
        entries[launcher] = (assets / launcher).read_bytes()
        entries[f"{DESKTOP_ID}.png"] = (assets / "retro-fetcher-256.png").read_bytes()
    entries["INSTALL.md"] = (source / "docs/install.md").read_bytes()
    entries["LICENSE"] = (source / "LICENSE").read_bytes()
    entries["VERSION.json"] = (json.dumps(manifest, indent=2, sort_keys=True) + "\n").encode("utf-8")
    entries.update(dependency_notices(metadata, packages))
    path = scratch / (label + (".zip" if windows else ".tar.gz"))
    write_archive(path, {f"{label}/{name}": data for name, data in entries.items()}, windows)
    return path


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--revision", required=True, help="Full reviewed commit ID")
    parser.add_argument("--toolchain", required=True, help="Installed Rust toolchain version")
    parser.add_argument("--output", required=True, type=Path, help="New directory for the archive and checksum")
    arguments = parser.parse_args()

    if sys.version_info < (3, 12):
        parser.error("Python 3.12 or newer is required")
    if not re.fullmatch(r"[0-9a-f]{40}", arguments.revision):
        parser.error("--revision must be a full lowercase Git commit ID")
    repository = Path(__file__).resolve().parents[1]
    output = arguments.output.resolve()
    if output.is_relative_to(repository) or output.exists() or not output.parent.is_dir():
        parser.error("--output must be a new directory under an existing directory outside the checkout")

    try:
        if command_output(["git", "rev-parse", "HEAD"], repository) != arguments.revision:
            raise ValueError("Check out the requested revision before packaging")
        if command_output(["git", "status", "--porcelain"], repository):
            raise ValueError("Build from a clean checkout")
        with tempfile.TemporaryDirectory(prefix="retro-fetcher-candidate-", dir=output.parent) as temp:
            archive = build_candidate(repository, Path(temp), arguments.revision, arguments.toolchain)
            checksum = f"{sha256(archive)}  {archive.name}\n"
            output.mkdir()
            shutil.move(archive, output / archive.name)
            (output / f"{archive.name}.sha256").write_text(checksum, encoding="ascii", newline="\n")
        print(checksum, end="")
    except (OSError, ValueError, subprocess.CalledProcessError, tarfile.TarError) as error:
        parser.exit(1, f"Could not package Retro Fetcher. {error}\n")


if __name__ == "__main__":
    main()
