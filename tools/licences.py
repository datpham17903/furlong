"""Writes THIRD-PARTY-LICENSES.txt: the licences of everything inside the plugin.

Usage: python3 tools/licences.py   (from the root of the project)
"""
import json
import pathlib
import re
import subprocess

TARGETS = ["x86_64-pc-windows-gnu", "aarch64-linux-android"]
NAMES = re.compile(r"^(licen[cs]e|copying|notice|unlicense|copyright)", re.I)


def run(*args):
    return subprocess.run(args, check=True, capture_output=True, text=True).stdout


tree = "".join(run("cargo", "tree", "-p", "furlong", "--target", target, "-e",
                   "normal", "--prefix", "none", "--format", "{p}") for target in TARGETS)
used = {tuple(line.split()[:2]) for line in tree.splitlines() if line.strip()}
packages = json.loads(run("cargo", "metadata", "--format-version", "1"))["packages"]

# These crates are published without their licence. The texts are from their
# repositories.
REPOSITORY = {
    "accesskit": "accesskit", "profiling": "profiling", "jni-sys-macros": "jni-sys",
    "ecolor": "egui", "egui": "egui", "egui_glow": "egui", "emath": "egui", "epaint": "egui",
    "harfrust": "harfrust",
}

# The same text is printed once, with everything that uses it.
texts = {}
missing = []
for package in sorted(packages, key=lambda p: p["name"]):
    label = f'{package["name"]} {package["version"]}'
    if (package["name"], "v" + package["version"]) not in used or not package["source"]:
        continue
    folder = pathlib.Path(package["manifest_path"]).parent
    files = [f for f in sorted(folder.iterdir()) if f.is_file() and NAMES.match(f.name)
             # Some hold nothing but the path of the real one.
             and f.stat().st_size > 200]
    # One licence is enough where there is a choice.
    mit = [f for f in files if "mit" in f.name.lower()]
    files = mit or files
    files += sorted(folder.glob("fonts/*.txt"))
    if not files and package["name"] in REPOSITORY:
        files = [pathlib.Path("tools/licences", REPOSITORY[package["name"]] + ".txt")]
    if not files:
        missing.append(f'{label} ({package["license"]}) - {package["repository"]}')
    for file in files:
        text = file.read_text(encoding="utf-8", errors="replace").strip()
        texts.setdefault(text, []).append(f"{label}" + (f" ({file.name})" if "fonts" in file.parts else ""))

out = ["Furlong contains the following software and fonts.", ""]
for title, path in [
    ("hakuraku by ayaliz, whose calculations and data are used\n"
     "(The pictures belong to Cygames and are not covered by this licence.)", "LICENSE-hakuraku"),
    ("egui-directx11, whose two shaders are used", "plugin/shaders/LICENSE-MIT"),
    ("The Rust standard library", "tools/licences/rust.txt"),
    ("mingw-w64, parts of whose runtime are in the Windows version", "tools/licences/mingw-w64.txt"),
]:
    out += ["=" * 80, title, "=" * 80, "", pathlib.Path(path).read_text().strip(), ""]
for text, users in texts.items():
    out += ["=" * 80, *users, "=" * 80, "", text, ""]
if missing:
    raise SystemExit("\n  ".join(["Add the licences of these to tools/licences:", *missing]))
pathlib.Path("THIRD-PARTY-LICENSES.txt").write_text("\n".join(out), encoding="utf-8")
print(len(texts), "different texts")
