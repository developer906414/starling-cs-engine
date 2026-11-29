#!/usr/bin/env python3
"""CS Engine's release assets: `BUILD.json` and (next) `engine-data.zip`.

The old engine's release carried `libcs_engine.so` + `BUILD.json` + `engine-data.zip` +
`SHA256SUMS.txt`, and CS Launcher's installer unpacks the zip into its `assets/horizon/`. This
script makes the two non-library files with the same shape, out of this repository's own assets,
so `tools/fetch_cs_engine.sh` on the launcher side keeps working unchanged.

    python3 packaging/android/cs_engine_assets.py --out artifacts

Stage 1 (this file): `BUILD.json`, `LICENSE.txt`, `THIRD_PARTY_NOTICES.md`, and an
`engine-data.zip` holding what the engine itself ships (licences, notices, `BUILD.json`).

Stage 2 (`--with-prepare-kit`, needs the NDK and Node-free JDK that `build_apk.py` already pins):
adds `prepare-kit.zip` (Starling's Java sources + exporters + `manifest.json`), the two C
launchers (`libstarling_java.so`, `libstarling_javac.so`) and `libc++_shared.so` — the files
`preparer.rs` reads through `platform::asset` and `platform::library_dir`. That step is wired in
. github/workflows/build-engine.yml's `cs_host` job behind the flag, so a missing NDK fails the
build that asked for it, not the one that did not.
"""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
ABI = "arm64-v8a"
LIB = "libcs_engine.so"
# horizon_core::VANILLA_VERSION — the only place the engine's Minecraft version is written.
VANILLA_VERSION = "26.3"


def version() -> str:
    """`CS_ENGINE_VERSION` at build time, else the workspace version (as `cs_brand` does)."""
    explicit = os.environ.get("CS_ENGINE_VERSION", "").strip()
    if explicit:
        return explicit
    cargo = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
    for line in cargo.splitlines():
        stripped = line.strip()
        if stripped.startswith("version ="):
            return stripped.split("=", 1)[1].strip().strip('"')
    return "0.0.0"


def commit() -> str:
    explicit = os.environ.get("CS_ENGINE_COMMIT", "").strip()
    if explicit:
        return explicit
    try:
        return subprocess.check_output(
            ["git", "rev-parse", "HEAD"], cwd=ROOT, text=True, stderr=subprocess.DEVNULL
        ).strip()
    except (OSError, subprocess.CalledProcessError):
        return "unknown"


def build_json(lib_present: bool) -> dict:
    """The card CS Launcher's engine list reads. Keys are the ones the old releases had."""
    return {
        "engine": "cs-engine",
        "name": "CS Engine",
        "tagline": "Powered by Craft Studio",
        "cs_engine_version": version(),
        "minecraft": VANILLA_VERSION,
        "abi": ABI,
        "commit": commit(),
        # Where the launcher puts the library, relative to its own files: unchanged from the old
        # releases, so `CsEngineInstaller` needs no new case.
        "lib": f"lib/{ABI}/{LIB}",
        "library": LIB.rsplit(".", 1)[0].removeprefix("lib"),
        "assets": {
            "engine_data": "assets/horizon/engine-data.zip",
            "build": "assets/horizon/BUILD.json",
        },
        "host": {
            "jni_class": "com.craftstudio.cslauncher.engine.horizon.HorizonNative",
            "intent_extra": "cs_launch",
            "exit_file": "cs-exit.json",
            "install_stages": [
                "Checking Minecraft version",
                "Downloading game resources and sound",
                "Unpacking verified files",
                "Preparing worlds and registries",
                "Downloading touch controls",
                "Finishing installation",
            ],
        },
        "lib_present": lib_present,
        "license": "MIT",
        "not_affiliated": "Not affiliated with or endorsed by Mojang or Microsoft.",
    }


def zip_engine_data(target: Path, out: Path, lib_present: bool) -> None:
    """What the engine ships besides its library. Stage 2 adds the prepare kit here."""
    with zipfile.ZipFile(target, "w", zipfile.ZIP_DEFLATED) as archive:
        archive.writestr("BUILD.json", json.dumps(build_json(lib_present), indent=2))
        for name in ("LICENSE.txt", "THIRD_PARTY_NOTICES.md"):
            path = out / name
            if path.is_file():
                archive.writestr(name, path.read_bytes())
        licenses = ROOT / "licenses"
        if licenses.is_dir():
            for path in sorted(licenses.rglob("*")):
                if path.is_file():
                    archive.write(path, f"licenses/{path.relative_to(licenses).as_posix()}")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, default=ROOT / "artifacts")
    parser.add_argument(
        "--with-prepare-kit",
        action="store_true",
        help="also build prepare-kit.zip and the Java launchers (needs the NDK and JDK)",
    )
    args = parser.parse_args()
    out = args.out
    out.mkdir(parents=True, exist_ok=True)

    lib_present = (out / LIB).is_file()
    (out / "BUILD.json").write_text(
        json.dumps(build_json(lib_present), indent=2) + "\n", encoding="utf-8"
    )
    for name, source in (
        ("LICENSE.txt", ROOT / "LICENSE"),
        ("THIRD_PARTY_NOTICES.md", ROOT / "THIRD_PARTY_NOTICES.md"),
    ):
        if source.is_file():
            (out / name).write_bytes(source.read_bytes())
        else:
            print(f"cs_engine_assets: warning: {source} is missing")

    if args.with_prepare_kit:
        # Reuse the APK's own asset builder so the kit and the launchers cannot drift from the
        # ones a Starling APK ships (packaging/android/build_apk.py::assets/build_launchers).
        import importlib.util

        spec = importlib.util.spec_from_file_location(
            "starling_apk", ROOT / "packaging/android/build_apk.py"
        )
        apk = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(apk)
        ndk = Path(os.environ["ANDROID_NDK_HOME"])
        built = apk.assets(out, abi=ABI)
        for name, path in apk.build_launchers(ndk, out, abi=ABI).items():
            (out / name).write_bytes(Path(path).read_bytes())
        print(f"cs_engine_assets: prepare kit from {built}")

    zip_engine_data(out / "engine-data.zip", out, lib_present)
    size = (out / "engine-data.zip").stat().st_size
    print(f"cs_engine_assets: {out / 'engine-data.zip'} ({size} bytes), lib present: {lib_present}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
