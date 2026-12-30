#!/usr/bin/env python3
"""Point the classic-COM links of windows-core / windows-sys / windows at ole32.dll.

Since the 0.61/0.62 metadata refresh a handful of classic COM functions (CoTaskMemAlloc,
CoTaskMemFree, CoInitializeEx, CoUninitialize, CoCreateInstance) link to combase.dll, which does
not exist before Windows 8; a binary importing them will not load on Windows 7 at all. The same
functions have always been exported by ole32.dll, so relink exactly those names to ole32.dll in
the extracted registry sources. WinRT activation (Ro*) stays on combase.dll: it has no ole32
equivalent and must fail the import audit loudly if anything pulls it in.

Run after `cargo fetch`. Exits 1 when the windows-core file or the expected links are not found,
so a dependency update that changes the layout fails the build instead of silently shipping
combase imports.
"""

import glob
import os
import re
import sys

CLASSIC = ("CoTaskMemAlloc", "CoTaskMemFree", "CoInitializeEx", "CoUninitialize", "CoCreateInstance")
PATTERN = re.compile(r'(link!\(")combase\.dll(" "system" fn (?:' + "|".join(CLASSIC) + r")\b)")


def cargo_home() -> str:
    home = os.environ.get("CARGO_HOME")
    if home:
        return home
    return os.path.join(os.path.expanduser("~"), ".cargo")


def patch(path: str, required: bool) -> int:
    if not os.path.exists(path):
        if required:
            print(f"error: expected file not found: {path}")
            sys.exit(1)
        return 0
    with open(path, encoding="utf-8") as f:
        text = f.read()
    new, count = PATTERN.subn(r"\g<1>ole32.dll\g<2>", text)
    if count == 0:
        # a restored cache can hold this file already patched by an earlier run
        if re.search(r'link!\("ole32\.dll" "system" fn (?:CoTaskMemAlloc|CoTaskMemFree)\b', text):
            print(f"note: classic COM links already point at ole32.dll in {path}")
            return 0
        if required:
            print(f"error: no combase links to patch in {path} (bindings layout changed?)")
            sys.exit(1)
        print(f"note: no classic COM combase links in {path}")
        return 0
    os.chmod(path, 0o644)
    with open(path, "w", encoding="utf-8", newline="") as f:
        f.write(new)
    print(f"patched {count} link(s) to ole32.dll in {path}")
    return count


def newest(pattern: str):
    hits = sorted(glob.glob(pattern))
    return hits[-1] if hits else pattern


def main() -> int:
    src = os.path.join(cargo_home(), "registry", "src", "*")
    core = newest(os.path.join(src, "windows-core-*", "src", "imp", "bindings.rs"))
    total = patch(core, required=True)
    for hit in sorted(glob.glob(os.path.join(src, "windows-sys-*", "src", "Windows", "Win32", "System", "Com", "mod.rs"))):
        total += patch(hit, required=False)
    for hit in sorted(glob.glob(os.path.join(src, "windows-[0-9]*", "src", "Windows", "Win32", "System", "Com", "mod.rs"))):
        total += patch(hit, required=False)
    print(f"done: {total} classic COM link(s) now point at ole32.dll")
    return 0


if __name__ == "__main__":
    sys.exit(main())
