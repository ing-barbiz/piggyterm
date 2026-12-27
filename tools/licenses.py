"""Writes the licenses of the libraries inside piggyterm, to ship with it.

Usage: python tools/licenses.py THIRD-PARTY-LICENSES.txt [target]
"""

import json
import subprocess
import sys
from pathlib import Path

NAMES = ("license", "licence", "copying", "notice", "copyright", "unlicense", "ofl", "ufl")


def linked_packages(target):
    """The packages that end up in the executable, without build and test tools."""
    command = ["cargo", "metadata", "--format-version", "1", "--locked"]
    command += ["--filter-platform", target]
    data = json.loads(subprocess.run(command, check=True, capture_output=True).stdout)
    nodes = {node["id"]: node for node in data["resolve"]["nodes"]}
    root = data["resolve"]["root"]
    seen, queue = set(), [root]
    while queue:
        package = queue.pop()
        if package in seen:
            continue
        seen.add(package)
        for dep in nodes[package]["deps"]:
            if any(kind["kind"] is None for kind in dep["dep_kinds"]):
                queue.append(dep["pkg"])
    packages = [p for p in data["packages"] if p["id"] in seen and p["id"] != root]
    return sorted(packages, key=lambda p: (p["name"], p["version"]))


def main(output, target="x86_64-pc-windows-gnu"):
    packages = linked_packages(target)
    texts, missing = {}, []
    lines = [
        "piggyterm includes the libraries below. The source code of each one is at the address beside it.",
        "It also includes the Rust standard library (MIT OR Apache-2.0, https://github.com/rust-lang/rust)",
    ]
    if target.endswith("-windows-gnu"):
        lines += [
            "and the mingw-w64 and GCC runtimes (https://www.mingw-w64.org, https://gcc.gnu.org), the latter under",
            "the GPL with the GCC Runtime Library Exception.",
        ]
    lines.append("")
    for package in packages:
        label = f"{package['name']} {package['version']}"
        source = f"https://crates.io/crates/{package['name']}/{package['version']}"
        lines.append(f"{label}  [{package['license']}]  {source}")
        folder = Path(package["manifest_path"]).parent
        files = [f for f in folder.rglob("*") if f.is_file() and f.name.lower().startswith(NAMES)]
        files = [f for f in files if f.suffix.lower() in ("", ".md", ".txt") or f.suffix[1:].isupper()]
        for file in sorted(files):
            text = "\n".join(line.rstrip() for line in file.read_text("utf-8", "replace").strip().splitlines())
            texts.setdefault(text, []).append(label)
        if not files:
            missing.append(f"{label}  [{package['license']}]  by {', '.join(package['authors']) or 'its authors'}")
    if missing:
        lines += ["", "These packages come without a license file. Their licenses are the ones declared here,", "with the standard texts found below:", ""]
        lines += missing
    for text, users in texts.items():
        lines += ["", "=" * 100, "Applies to: " + ", ".join(dict.fromkeys(users)), "=" * 100, "", text]
    Path(output).write_text("\n".join(lines) + "\n", "utf-8")
    print(f"{len(packages)} packages, {len(texts)} texts, {len(missing)} without a file")
    print("\n".join(missing))


if __name__ == "__main__":
    main(*sys.argv[1:])
