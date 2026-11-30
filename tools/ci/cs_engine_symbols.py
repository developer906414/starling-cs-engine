#!/usr/bin/env python3
"""Check a built `libcs_engine.so` for the symbols CS Launcher loads by name.

This is the gate that makes "CI green" mean the engine will actually start on a phone: CS
Launcher's `HorizonNative.java` declares 18 `public static native` methods and its
`CsEngineLaunch.kt` starts the activity through `ANativeActivity_onCreate`/`android_main`, so a
missing export is an `UnsatisfiedLinkError` at run time with no other warning.

    python3 tools/ci/cs_engine_symbols.py artifacts/libcs_engine.so

Exit code 0 when every required symbol is defined; 1 with the missing ones listed. A stale
`--allow-missing` (a name the launcher tolerates) is deliberately not offered: the launcher is not
being modified, so the set is fixed.

Reads `llvm-nm -D --defined-only` (NDK's llvm-nm, or the system `nm`'s `-D` on ELF), so it runs
in the same job that built the library.
"""

from __future__ import annotations

import argparse
import os
import shutil
import subprocess
import sys

# The 18 HorizonNative methods, in the order HorizonNative.java declares them.
HORIZON_NATIVE = (
    "nativeInstall",
    "nativeReady",
    "nativeVersion",
    "nativeDiagnosticsSummary",
    "nativeHostSkin",
    "nativeHostKey",
    "nativeHostLook",
    "nativeHostCursor",
    "nativeHostButton",
    "nativeHostScroll",
    "nativeHostText",
    "nativeHostReleaseAll",
    "nativeHostPoll",
    "nativeHostMic",
    "nativeHostMicState",
    "nativeHostPublished",
    "nativeHostNotice",
    "nativeHostStatus",
    # Declared with the others; listed apart so a missing tap is not confused with the 18.
    "nativeHostHotbarTap",
)

CLASS = "Java_com_craftstudio_cslauncher_engine_horizon_HorizonNative_"
# What NativeActivity and android-activity call. `cs_engine_on_create` is the alias Starling
# exports for a manifest that names its own `func_name` (see the plan, blocker B3).
ENTRY_POINTS = ("ANativeActivity_onCreate",) + ("android_main",)
OPTIONAL_ENTRY_POINTS = ("starling_on_create", "cs_engine_on_create")


def nm_command() -> list[str]:
    """The NDK's llvm-nm when the build job exports ANDROID_NDK_HOME, else the system nm."""
    ndk = os.environ.get("ANDROID_NDK_HOME")
    if ndk:
        for host in ("linux-x86_64", "darwin-x86_64"):
            candidate = os.path.join(ndk, "toolchains", "llvm", "prebuilt", host, "bin", "llvm-nm")
            if os.path.isfile(candidate):
                return [candidate, "-D", "--defined-only"]
    if shutil.which("llvm-nm"):
        return ["llvm-nm", "-D", "--defined-only"]
    if shutil.which("nm"):
        return ["nm", "-D", "--defined-only"]
    sys.exit("cs_engine_symbols: neither llvm-nm nor nm is on PATH")


def defined_symbols(library: str) -> set[str]:
    output = subprocess.run(
        [*nm_command(), library], capture_output=True, text=True, check=True
    ).stdout
    # `0000000000123456 T Java_com_...` — the name is the last column; a C++-mangled symbol
    # would be `_Z...`, which none of the contract's names are.
    return {line.split()[-1] for line in output.splitlines() if line.strip()}


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("library", help="path to libcs_engine.so")
    parser.add_argument(
        "--require-entry-alias",
        action="store_true",
        help="also require cs_engine_on_create (a manifest with its own func_name)",
    )
    args = parser.parse_args(argv)

    if not os.path.isfile(args.library):
        return fail(f"{args.library}: no such file")
    if os.path.getsize(args.library) < 1_000_000:
        # A cdylib of this engine is tens of megabytes; a few kilobytes is a stub or an LTO
        # artifact that dropped everything.
        return fail(f"{args.library}: {os.path.getsize(args.library)} bytes is not the engine")

    symbols = defined_symbols(args.library)
    required = [f"{CLASS}{method}" for method in HORIZON_NATIVE]
    required += list(ENTRY_POINTS)
    if args.require_entry_alias:
        required.append("cs_engine_on_create")

    missing = [name for name in required if name not in symbols]
    if missing:
        print(f"cs_engine_symbols: {args.library}: {len(missing)} of {len(required)} missing:")
        for name in missing:
            print(f"  - {name}")
        print(
            "\nEvery one of these is called by name from CS Launcher "
            "(HorizonNative.java, CsEngineLaunch.kt): a missing export is an "
            "UnsatisfiedLinkError on the phone, not a link error here."
        )
        return 1

    print(f"cs_engine_symbols: {args.library}: all {len(required)} required symbols are defined")
    for name in OPTIONAL_ENTRY_POINTS:
        state = "defined" if name in symbols else "absent"
        print(f"  {name}: {state}")
    # The Starling-only JNI methods belong to the other activity: their presence means the
    # library was built for Starling, not for CS, and every one of them would throw on CS's
    # activity (they call `StarlingActivity`'s methods).
    starling = sorted(
        name
        for name in symbols
        if name.startswith("Java_io_github_juanluci_starling_")
    )
    if starling:
        print(
            f"\nwarning: {len(starling)} Starling JNI exports are in this library. They are "
            "harmless (unused) but mean the build was not `--features cs-host` alone; the "
            "`with_activity` gate (WP4) is what keeps them from being called."
        )
    return 0


def fail(message: str) -> int:
    print(f"cs_engine_symbols: {message}", file=sys.stderr)
    return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
