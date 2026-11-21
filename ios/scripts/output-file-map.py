#!/usr/bin/env python3
"""The swiftc output file map linux-check.sh compiles a module with, or the objects one names.

  output-file-map.py DIR IOS SOURCE...   a map placing each source's object and dependencies in DIR
  output-file-map.py --objects MAP       the objects MAP names, one a line
"""
import json
import os
import sys

if sys.argv[1] == "--objects":
    with open(sys.argv[2]) as f:
        print("\n".join(v["object"] for k, v in json.load(f).items() if k))
    sys.exit(0)
folder, ios, sources = sys.argv[1], sys.argv[2], sys.argv[3:]
entries = {"": {"swift-dependencies": f"{folder}/module.swiftdeps"}}
for source in sources:
    # Named by its path, so adding a file leaves the others' outputs where they were.
    base = os.path.join(folder, os.path.relpath(source, ios)[: -len(".swift")].replace("/", "+"))
    entries[source] = {"object": base + ".o", "swift-dependencies": base + ".swiftdeps"}
print(json.dumps(entries, indent=1))
