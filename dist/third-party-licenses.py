#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""Write the licence texts of the Rust crates compiled into a build.

Usage: dist/third-party-licenses.py [OUT]   (default: THIRD-PARTY-LICENSES.txt)

Reads Cargo.lock and, for each registry crate whose source cargo has unpacked
(a build unpacks exactly the crates it compiles, so run this after building),
copies its licence, copying and notice files. A crate that ships none is listed
with its declared licence and a note. Crates in Cargo.lock that cargo never
unpacked (other platforms' dependencies) are reported on stderr and skipped.
"""

import glob
import os
import sys
import tomllib

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
CARGO_HOME = os.environ.get("CARGO_HOME", os.path.expanduser("~/.cargo"))
PREFIXES = ("LICENSE", "LICENCE", "COPYING", "NOTICE", "COPYRIGHT", "UNLICENSE")


def crate_dir(name, version):
    hits = glob.glob(os.path.join(CARGO_HOME, "registry", "src", "*", f"{name}-{version}"))
    return hits[0] if hits else None


def declared_licence(path):
    with open(os.path.join(path, "Cargo.toml"), "rb") as f:
        package = tomllib.load(f).get("package", {})
    return package.get("license") or f"see {package.get('license-file', 'the crate')}"


def main():
    out = sys.argv[1] if len(sys.argv) > 1 else "THIRD-PARTY-LICENSES.txt"
    with open(os.path.join(ROOT, "Cargo.lock"), "rb") as f:
        packages = tomllib.load(f)["package"]
    sections, missing = [], []
    for p in packages:
        if not p.get("source", "").startswith("registry+"):
            continue  # astrolabe itself
        path = crate_dir(p["name"], p["version"])
        if path is None:
            missing.append(f"{p['name']} {p['version']}")
            continue
        files = sorted(
            e for e in os.listdir(path)
            if e.upper().startswith(PREFIXES) and os.path.isfile(os.path.join(path, e))
        )
        head = f"{p['name']} {p['version']} – {declared_licence(path)}"
        body = [f"--- {e} ---\n" + open(os.path.join(path, e), errors="replace").read() for e in files]
        sections.append(head + "\n" + "=" * len(head) + "\n\n"
                        + ("\n".join(body) if body else "(the crate ships no licence file)\n"))
    with open(out, "w") as f:
        f.write("Licences of the Rust crates compiled into Astrolabe\n\n")
        f.write("\n\n".join(sections))
    print(f"{len(sections)} crates → {out}")
    # Crates for other platforms are never unpacked; report them, don't fail on them.
    if missing:
        print(f"not unpacked (not compiled for this target): {', '.join(missing)}", file=sys.stderr)


if __name__ == "__main__":
    main()
