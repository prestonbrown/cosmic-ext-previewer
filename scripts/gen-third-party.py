#!/usr/bin/env python3
"""Writes THIRD-PARTY-LICENSES.md: every Rust crate linked into the default
Linux build plus the step-occt feature, with its declared license and the
license files shipped in its source.

Usage: scripts/gen-third-party.py > THIRD-PARTY-LICENSES.md
Needs a populated cargo registry (run `cargo fetch` first).
"""
import hashlib
import json
import os
import re
import subprocess
import sys
import zlib

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
LICENSE_FILE = re.compile(r"^(LICEN[CS]E|COPYING|UNLICENSE|NOTICE)", re.I)


# Build dependencies whose compiled output ends up in the shipped binaries.
LINKED_AT_BUILD = {"occt-sys"}


def run(*args):
    return subprocess.run(args, cwd=ROOT, check=True, capture_output=True, text=True).stdout


def linked_crates():
    out = run("cargo", "tree", "--features", "step-occt", "-e", "normal",
              "--target", "x86_64-unknown-linux-gnu", "--prefix", "none", "--format", "{p}")
    names = set()
    for line in out.splitlines():
        m = re.match(r"(\S+) v(\S+)", line)
        if m:
            names.add((m.group(1), m.group(2)))
    return names


def license_files(manifest):
    """License files next to the manifest, else in the nearest parent that has some
    (workspace crates keep them at the repository root)."""
    d = os.path.dirname(manifest)
    nested = []
    # Bundled C/C++ sources carry their own license (woofwoof vendors Google's woff2, occt-sys carries OpenCASCADE).
    for sub in ("vendor", "third_party", "thirdparty", "deps", "OCCT", "res"):
        for dirpath, dirs, names in os.walk(os.path.join(d, sub)):
            dirs.sort()
            if dirpath[len(d):].count(os.sep) > 4:
                dirs[:] = []
            nested += [os.path.join(dirpath, n) for n in sorted(names) if LICENSE_FILE.match(n)]
    return nested + _own_license_files(d)


def _own_license_files(d):
    for _ in range(4):
        # A crate vendored inside this repository must not pick up the program's own LICENSE.
        if d == ROOT:
            break
        found = sorted(f for f in os.listdir(d) if LICENSE_FILE.match(f) and os.path.isfile(os.path.join(d, f)))
        if found:
            return [os.path.join(d, f) for f in found]
        if os.path.exists(os.path.join(d, ".git")):
            break
        d = os.path.dirname(d)
    return []


# sctk-adwaita compiles in this font and ships no license file for it. The copyright lines are the
# font's own; it is under the same Open Font License that libcosmic ships for Open Sans.
CANTARELL_NOTICE = """Cantarell-Regular.ttf, built into sctk-adwaita for window titles.

Copyright (c) 2009-2011, Understanding Limited (dave@understandinglimited.com),
Copyright (c) 2010-2011, Jakub Steiner (jimmac@gmail.com).
"""


def cantarell_license(pkgs):
    libcosmic = next(p for p in pkgs if p["name"] == "libcosmic")
    path = os.path.join(os.path.dirname(libcosmic["manifest_path"]), "res", "open-sans", "LICENSE")
    body = open(path, encoding="utf-8").read()
    return CANTARELL_NOTICE + "\n" + body[body.index("SIL OPEN FONT LICENSE Version 1.1"):].strip()


def bundled_definitions(pkgs):
    """The license and path of every syntax definition and color theme that two-face compiles in,
    read from the list it ships (zlib-compressed bincode: two lists of kind, text, path)."""
    crate = next(p for p in pkgs if p["name"] == "two-face")
    path = os.path.join(os.path.dirname(crate["manifest_path"]), "generated", "acknowledgements_full.bin")
    data = zlib.decompress(open(path, "rb").read())
    pos = 0

    def number(size):
        nonlocal pos
        pos += size
        return int.from_bytes(data[pos - size:pos], "little")

    def text():
        nonlocal pos
        length = number(8)
        pos += length
        return data[pos - length:pos].decode("utf-8", errors="replace")

    found = {}
    for _ in ("syntaxes", "themes"):
        for _ in range(number(8)):
            number(4)
            body = text().strip()
            found.setdefault(body, []).append(text())
    if pos != len(data):
        sys.exit(f"{path}: unexpected layout")
    return found


def main():
    wanted = linked_crates()
    # Only the Linux target's packages: the others are never linked, and
    # their sources need not be in the registry.
    meta = json.loads(run("cargo", "metadata", "--format-version", "1", "--features", "step-occt",
                          "--filter-platform", "x86_64-unknown-linux-gnu"))
    pkgs = sorted((p for p in meta["packages"] if (p["name"], p["version"]) in wanted or p["name"] in LINKED_AT_BUILD),
                  key=lambda p: (p["name"], p["version"]))
    texts = {}
    rows = []
    for p in pkgs:
        if p["name"] == "cosmic-ext-previewer":
            continue
        files = license_files(p["manifest_path"])
        digests = []
        bodies = [open(f, encoding="utf-8", errors="replace").read().strip() for f in files]
        if p["name"] == "sctk-adwaita":
            bodies.append(cantarell_license(pkgs))
        for body in bodies:
            h = hashlib.sha256(body.encode()).hexdigest()[:12]
            texts.setdefault(h, [body, []])[1].append(f"{p['name']} {p['version']}")
            digests.append(h)
        rows.append((p["name"], p["version"], p.get("license") or "see license text", digests))
    print("# Third-party licenses (Rust crates)\n")
    print("Generated by `scripts/gen-third-party.py` from `cargo metadata`. Lists the crates linked into\n"
          "the default Linux build plus the `step-occt` feature. Components that are not Rust crates\n"
          "(OpenCASCADE, pdfium, libheif, GStreamer) are described in `THIRD-PARTY.md`.\n")
    print("Fonts built into the program: Open Sans and Noto Sans Mono (license texts under `libcosmic`), Cantarell "
          "(under `sctk-adwaita`) and Iced-Icons (under `iced_graphics`).\n")
    print("## Crates\n")
    print("| Crate | Version | License | Text |\n|---|---|---|---|")
    for name, ver, lic, digests in rows:
        print(f"| {name} | {ver} | {lic} | {', '.join('[' + d + '](#text-' + d + ')' for d in digests) or '-'} |")
    print("\n## License texts\n")
    for h, (body, users) in sorted(texts.items()):
        print(f'<a id="text-{h}"></a>\n### Text {h}\n')
        print("Used by: " + ", ".join(users) + "\n")
        print("```text\n" + body + "\n```\n")
    print("## Syntax definitions and themes\n")
    print("`two-face` compiles in syntax definitions and color themes collected by the `bat` project.\n"
          "Each license below is followed by the files it covers.\n")
    for body, paths in sorted(bundled_definitions(pkgs).items(), key=lambda item: min(item[1])):
        print("Covers: " + ", ".join(sorted(paths)) + "\n")
        print("````text\n" + body + "\n````\n")


if __name__ == "__main__":
    sys.exit(main())
