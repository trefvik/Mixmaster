#!/usr/bin/env python3
"""Writes THIRD-PARTY-NOTICES.txt: the licences of everything that is built into the app.

Run from the repo root after changing dependencies: python3 scripts/notices.py
Reads the packages from `cargo metadata` and the licence texts from the packages themselves.
"""

import hashlib
import json
import os
import re
import subprocess

APP = "mixmaster"
# The app is universal, so it holds what both halves link to.
TARGETS = ["aarch64-apple-darwin", "x86_64-apple-darwin"]
OUT = "THIRD-PARTY-NOTICES.txt"
FILES = re.compile(r"^(LICEN[CS]E|COPYING|COPYRIGHT|NOTICE|UNLICEN[CS]E)", re.I)

HEAD = """Mixmaster: third-party notices

Mixmaster is built with the open source packages listed below. Each is the work of its own authors
and is used under the licence shown.

MP3 encoding uses LAME (https://lame.sourceforge.io), which is licensed under the GNU Library
General Public License. LAME is built from the source in the mp3lame-sys package on crates.io, and
the source of Mixmaster itself is at https://github.com/trefvik/Mixmaster, so the app can be rebuilt
with a changed LAME.

AIFF, FLAC and AAC are written by afconvert, and the window is drawn by WebKit. Both are part of
macOS and are not included in the app.
"""


def main():
    env = dict(os.environ, PATH=os.path.expanduser("~/.cargo/bin") + ":" + os.environ["PATH"])
    packages, used = {}, set()
    for target in TARGETS:
        meta = json.loads(subprocess.check_output(
            ["cargo", "metadata", "--format-version", "1", "--filter-platform", target], env=env))
        packages.update({p["id"]: p for p in meta["packages"]})
        nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
        local = set(meta["workspace_members"])

        # Everything the app links to. Build and development dependencies never end up in the app.
        todo = [i for i in local if packages[i]["name"] == APP]
        seen = set(todo)
        while todo:
            for dep in nodes[todo.pop()]["deps"]:
                if any(k["kind"] is None for k in dep["dep_kinds"]) and dep["pkg"] not in seen:
                    seen.add(dep["pkg"])
                    todo.append(dep["pkg"])
        used |= seen - local
    used = sorted((packages[i] for i in used), key=lambda p: (p["name"].lower(), p["version"]))

    texts = {}    # hash -> text
    users = {}    # hash -> packages using that text
    bare = []     # packages that ship no licence file
    for p in used:
        root = os.path.dirname(p["manifest_path"])
        dirs = [root] + sorted(
            os.path.join(root, d) for d in os.listdir(root)
            if p["name"].endswith("-sys") and os.path.isdir(os.path.join(root, d)))
        found = False
        for d in dirs:
            for name in sorted(os.listdir(d)):
                path = os.path.join(d, name)
                if not FILES.match(name) or not os.path.isfile(path):
                    continue
                text = open(path, encoding="utf-8", errors="replace").read().strip()
                key = hashlib.sha256(re.sub(r"\s+", " ", text).encode()).hexdigest()
                texts[key] = text
                users.setdefault(key, [])
                if p not in users[key]:
                    users[key].append(p)
                found = True
        if not found:
            bare.append(p)

    line = "=" * 100
    out = [HEAD, line, f"Packages ({len(used)})", line, ""]
    for p in used:
        out.append(f"{p['name']} {p['version']}  ·  {p.get('license') or 'see the licence text'}  ·  {p.get('repository') or ''}".rstrip(" ·"))
    if bare:
        out += ["", "These packages ship no licence file of their own. The licence named above applies:", ""]
        out += [f"{p['name']} {p['version']}" for p in bare]
    for key in sorted(users, key=lambda k: (-len(users[k]), users[k][0]["name"].lower())):
        out += ["", line, "Licence text for: " + ", ".join(f"{p['name']} {p['version']}" for p in users[key]), line, "", texts[key]]
    with open(OUT, "w", encoding="utf-8") as f:
        f.write("\n".join(out) + "\n")
    print(f"{OUT}: {len(used)} packages, {len(users)} licence texts, {len(bare)} without a licence file, {os.path.getsize(OUT) // 1024} kB")


if __name__ == "__main__":
    main()
