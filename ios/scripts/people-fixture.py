#!/usr/bin/env python3
"""Writes ios/App/Sources/Model/MockPeopleFixture.swift from fixtures/kit/people_overview.json,
so the app's mock answers from the fixture the web mock reads. PeopleFixturesTests checks the copy.

Usage: python3 ios/scripts/people-fixture.py [--check]"""
import pathlib
import sys

root = pathlib.Path(__file__).resolve().parents[2]
source = (root / "fixtures/kit/people_overview.json").read_text()
assert '"""#' not in source
out = root / "ios/App/Sources/Model/MockPeopleFixture.swift"
text = (
    "// Written by ios/scripts/people-fixture.py from fixtures/kit/people_overview.json; run it after the fixture changes.\n"
    "#if DEBUG\n\n"
    "enum MockPeopleFixture {\n"
    '    static let json = #"""\n' + source.rstrip("\n") + '\n"""#\n'
    "}\n\n#endif\n"
)
if "--check" in sys.argv:
    sys.exit(0 if out.exists() and out.read_text() == text else "MockPeopleFixture.swift is stale: run ios/scripts/people-fixture.py")
out.write_text(text)
