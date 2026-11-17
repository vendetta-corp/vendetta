#!/usr/bin/env python3
"""Capture-only changes to the scratch copy of the app (never the repository), applied after the
simulator shim and before the build. Each one works around something the Linux simulator draws wrong.
Every published still that shows one is listed in README.md."""
import os, sys

APP = sys.argv[1] + '/App/Sources/'
SWAPS = {
    # The simulator draws `shippingbox` (the container mark) as two pieces, one of them floating
    # over nearby text. Its filled form draws in one piece.
    '"shippingbox"': '"' + os.environ.get('CAPTURE_BOX', 'shippingbox.fill') + '"',
}
for root, _, files in os.walk(APP):
    for name in files:
        if not name.endswith('.swift'):
            continue
        path = os.path.join(root, name)
        text = open(path).read()
        new = text
        for old, to in SWAPS.items():
            new = new.replace(old, to)
        if new != text:
            open(path, 'w').write(new)
            print('patched', os.path.relpath(path, APP))
