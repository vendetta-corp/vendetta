#!/usr/bin/env python3
"""Writes ios/App/Sources/Model/MockResourcesFixture.swift from tests/fixtures/resources-*.json,
the resources plugin's page and nav entry as its page builder makes them, so the app's mock
(MockResources.swift, MUX_RESOURCES) serves what the web mock and the chooser's tests draw.

Usage: python3 ios/scripts/resources-fixture.py [--check]"""
import pathlib
import sys

root = pathlib.Path(__file__).resolve().parents[2]
parts = []
for name, field in [("resources-page.json", "page"), ("resources-page-measuring.json", "measuring"), ("resources-nav.json", "nav")]:
    source = (root / "tests/fixtures" / name).read_text()
    assert '"""#' not in source
    parts.append(f"    /// tests/fixtures/{name}\n" f'    static let {field} = #"""\n' + source.rstrip("\n") + '\n"""#\n')
out = root / "ios/App/Sources/Model/MockResourcesFixture.swift"
text = (
    "// Written by ios/scripts/resources-fixture.py from tests/fixtures/resources-*.json; run it after they change.\n"
    "#if DEBUG\n\n"
    "enum MockResourcesFixture {\n" + "\n".join(parts) + "}\n\n#endif\n"
)
if "--check" in sys.argv:
    sys.exit(0 if out.exists() and out.read_text() == text else "MockResourcesFixture.swift is stale: run ios/scripts/resources-fixture.py")
out.write_text(text)
