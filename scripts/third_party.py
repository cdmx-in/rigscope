"""Prints the licence texts of the Rust crates this computer's release build uses."""
import json, pathlib, subprocess, sys

NAMES = ("LICENSE", "LICENCE", "COPYING", "COPYRIGHT", "NOTICE", "UNLICENSE", "OFL", "UFL")

host = next(l[6:] for l in subprocess.check_output(["rustc", "-vV"], text=True).splitlines() if l.startswith("host: "))
meta = json.loads(subprocess.check_output(
    ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", host]))
used = {n["id"] for n in meta["resolve"]["nodes"]} - set(meta["workspace_members"])

texts, bare = {}, []
for p in sorted((p for p in meta["packages"] if p["id"] in used), key=lambda p: (p["name"], p["version"])):
    crate = f'{p["name"]} {p["version"]} ({p["license"] or "see its files"})'
    root = pathlib.Path(p["manifest_path"]).parent
    files = sorted(f for f in root.rglob("*") if f.is_file() and f.suffix != ".rs"
                   and (f.name.upper().startswith(NAMES) or (f.parent.name == "fonts" and f.suffix == ".txt")))
    for f in files:
        texts.setdefault(f.read_text("utf-8", "replace").strip(), []).append(crate)
    if not files:
        bare.append(f'{crate}: {p["repository"] or "no repository given"}')

sys.stdout.reconfigure(encoding="utf-8", newline="\n")
print("Rigscope is built with these libraries. Each keeps its own licence.\n")
for text, crates in texts.items():
    print("=" * 72, *dict.fromkeys(crates), "-" * 72, text, "", sep="\n")
if bare:
    print("=" * 72, "These publish no licence file; the licence named applies:", *bare, sep="\n")
