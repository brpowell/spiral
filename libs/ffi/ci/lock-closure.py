#!/usr/bin/env python3
"""Prints every package spiral-ffi can link or build with, per a Cargo.lock.

    lock-closure.py [Cargo.lock]

One `name version source` line per package, sorted: spiral-ffi and everything
it depends on, transitively. The lockfile lists dependencies for every target
and feature in use, so this is a superset of what an iOS build links. Sync CI
compares it at the PR's base and head: the XCFramework job runs only when it
differs. Prints nothing when the lockfile has no spiral-ffi.

Reads the lockfile by hand rather than with tomllib, so any Python 3 runs it.
"""

import re
import sys

ROOT = "spiral-ffi"


def packages(text):
    """The lockfile's [[package]] entries as dicts of name, version, source, deps."""
    out = []
    for block in text.split("[[package]]")[1:]:
        pkg = {"source": "", "deps": []}
        for key in ("name", "version", "source"):
            m = re.search(rf'^{key} = "([^"]*)"', block, re.M)
            if m:
                pkg[key] = m.group(1)
        m = re.search(r"^dependencies = \[(.*?)^\]", block, re.M | re.S)
        if m:
            pkg["deps"] = re.findall(r'"([^"]+)"', m.group(1))
        out.append(pkg)
    return out


def closure(pkgs):
    by_name = {}
    for p in pkgs:
        by_name.setdefault(p["name"], []).append(p)

    def resolve(dep):
        # "name", "name version" or "name version (source)".
        parts = dep.split(" ")
        candidates = by_name.get(parts[0], [])
        if len(parts) > 1:
            candidates = [p for p in candidates if p["version"] == parts[1]]
        return candidates

    seen = {}
    todo = list(by_name.get(ROOT, []))
    while todo:
        p = todo.pop()
        key = (p["name"], p["version"], p["source"])
        if key in seen:
            continue
        seen[key] = p
        for dep in p["deps"]:
            todo.extend(resolve(dep))
    return sorted(seen)


def main():
    path = sys.argv[1] if len(sys.argv) > 1 else "Cargo.lock"
    with open(path, encoding="utf-8") as f:
        text = f.read()
    for name, version, source in closure(packages(text)):
        print(name, version, source)


if __name__ == "__main__":
    main()
