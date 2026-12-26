"""Collects the licence texts of every library built into GameHub.exe."""
import glob, json, os, subprocess
m = json.loads(subprocess.check_output(["cargo", "metadata", "--format-version", "1", "--filter-platform", "x86_64-pc-windows-msvc"]))
out, texts = ["Libraries built into GameHub, with their licences.\n"], {}
for p in sorted(m["packages"], key=lambda p: p["name"]):
    if not p["source"]: continue
    out.append(f'{p["name"]} {p["version"]}: {p["license"] or "see its files"} {p["repository"] or ""}')
    d = os.path.dirname(p["manifest_path"])
    for f in sorted(glob.glob(d + "/*")):
        if os.path.isfile(f) and os.path.basename(f).lower().startswith(("license", "licence", "copying", "notice")):
            t = open(f, encoding="utf-8", errors="replace").read().strip()
            texts.setdefault(t, []).append(p["name"])
for t, n in texts.items():
    out.append("\n" + "=" * 78 + "\nUsed by: " + ", ".join(sorted(set(n))) + "\n\n" + t)
open("THIRD-PARTY.txt", "w", encoding="utf-8", newline="\n").write("\n".join(out) + "\n")
