#!/usr/bin/env python3
"""Adds a test observer to an isim copy of the app's tests (isim_shim.py's output) that writes
the app's profile counters as each test case finishes (isim-coverage.c, isim-impact.py).

  isim-coverage-shim.py APP_DIR
"""
import os
import re
import sys

tests = os.path.join(sys.argv[1], "App", "Tests")
with open(os.path.join(tests, "TestFiles.swift"), "a") as f:
    f.write("""
// isim ends a test run without exit handlers: the app's coverage counters are written as each test finishes.
@_silgen_name("vendetta_isim_write_counters") func vendettaIsimWriteCounters()
final class VendettaIsimCoverage: NSObject, XCTestObservation {
    static let once: Void = { XCTestObservationCenter.shared.addTestObserver(VendettaIsimCoverage()) }()
    func testCaseDidFinish(_ testCase: XCTestCase) { vendettaIsimWriteCounters() }
}
""")
found = 0
for name in sorted(os.listdir(tests)):
    if name.endswith(".swift"):
        path = os.path.join(tests, name)
        text = open(path).read()
        # isim_shim.py starts each test class with this class setUp.
        new = text.replace("override class func setUp() { IsimStack.once; ", "override class func setUp() { IsimStack.once; VendettaIsimCoverage.once; ")
        found += new != text
        if new != text:
            open(path, "w").write(new)
if not found:
    sys.exit("isim-coverage-shim: no class setUp from isim_shim.py to hook")
