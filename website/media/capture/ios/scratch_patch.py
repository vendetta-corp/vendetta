#!/usr/bin/env python3
"""Capture-only changes to the scratch copy of the app (never the repository), applied after the
simulator shim and before the build. Each one works around something the Linux simulator draws wrong.
Every published still that shows one is listed in README.md."""
import os, sys

APP = sys.argv[1] + '/App/Sources/'
SWAPS = {
    # The simulator draws `shippingbox` (the container mark) as two pieces, one of them floating
    # over nearby text. Its filled form does the same; `cube` draws in one piece.
    '"shippingbox"': '"cube"',
    '"shippingbox.fill"': '"cube"',
}
# The simulator's keyboard lies over the screen instead of pushing it up, and nothing dismisses it.
# A new mark's note is not focused, so the editor stays in view. (No note can be typed in a capture.)
EDITS = {
    'Views/MarkEditor.swift': [('        writing = true\n', '        writing = false\n')],
    # CAPTURE_NO_KEYBOARD=1: a composer that opens focused stays unfocused, for the same reason.
    'Views/Composer.swift': [('        if focused, !view.isFirstResponder {',
                              '        if focused, !view.isFirstResponder, ProcessInfo.processInfo.environment["CAPTURE_NO_KEYBOARD"] == nil {')],
}
for name, pairs in EDITS.items():
    text = open(APP + name).read()
    for old, to in pairs:
        if old not in text:
            raise SystemExit(f'scratch patch anchor missing in {name}: {old!r}')
        text = text.replace(old, to)
    open(APP + name, 'w').write(text)
    print('patched', name)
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
