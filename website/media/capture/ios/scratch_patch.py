#!/usr/bin/env python3
"""Capture-only changes to the scratch copy of the app (never the repository), applied after the
simulator shim and before the build. Each one works around something the Linux simulator draws wrong.
Every published still that shows one is listed in README.md."""
import os, sys

APP = sys.argv[1] + '/App/Sources/'
# Symbols the simulator has no glyph for (it draws a dashed box), each swapped for the nearest
# one it draws that means the same. README.md has the table. `shippingbox` is drawn, but in two
# pieces with one floating over nearby text.
SWAPS = {
    'shippingbox.fill': 'server.rack', 'shippingbox': 'server.rack',
    'gobackward.15': 'arrow.counterclockwise', 'goforward.15': 'arrow.clockwise',
    'backward.frame.fill': 'chevron.left', 'forward.frame.fill': 'chevron.right',
    'backward.frame': 'chevron.left', 'forward.frame': 'chevron.right',
    'captions.bubble.fill': 'text.bubble', 'captions.bubble': 'text.bubble',
    'checkmark.message': 'envelope.open', 'checklist': 'list.bullet', 'calendar.badge.clock': 'calendar',
    'arrow.triangle.branch': 'doc.on.doc', 'apple.terminal': 'terminal', 'plus.bubble': 'bubble.left',
    'doc.text.magnifyingglass': 'doc.text', 'gauge.with.dots.needle.50percent': 'chart.bar',
    'rectangle.expand.vertical': 'arrow.up.left.and.arrow.down.right', 'person.2.badge.gearshape': 'person.2',
    'circle.lefthalf.filled': 'sun.max', 'platter.filled.bottom.iphone': 'iphone', 'list.bullet.indent': 'list.bullet',
    'hand.point.up.left': 'square.on.square', 'plus.viewfinder': 'plus', 'rectangle.dashed': 'square',
    'chevron.left.forwardslash.chevron.right': 'terminal', 'text.quote': 'text.bubble', 'curlybraces': 'text.alignleft',
}
SWAPS = {f'"{old}"': f'"{new}"' for old, new in SWAPS.items()}
# The simulator's keyboard lies over the screen instead of pushing it up, and nothing dismisses it.
# A new mark's note is not focused, so the editor stays in view. (No note can be typed in a capture.)
EDITS = {
    # CAPTURE_NOTES="first|second": each new mark takes its note from here, set through the draft,
    # since the note field cannot be typed into.
    'Views/MarkEditor.swift': [
        ('        writing = true\n', '        writing = false\n'),
        ('        selected = mark.id\n        save()\n        Haptics.select()\n        writing = false\n',
         '        captureNote(mark)\n        selected = mark.id\n        save()\n        Haptics.select()\n        writing = false\n'),
        # The simulator clips a several-line text field's text; the note field is one line.
        ('                    axis: .vertical\n                )\n                .lineLimit(1...4)\n', '                    )\n'),
        ('    private func addFrameMark() {', '''    private func captureNote(_ mark: Mark) {
        let notes = (ProcessInfo.processInfo.environment["CAPTURE_NOTES"] ?? "").split(separator: "|").map(String.init)
        guard draft.marks.count <= notes.count, var noted = draft.mark(mark.id) else { return }
        noted.note = notes[draft.marks.count - 1]
        draft.update(noted)
    }

    private func addFrameMark() {'''),
    ],
    # CAPTURE_DRAFT=TEXT: the new chat composer opens with TEXT typed.
    'Views/NewChatScreen.swift': [('    @State private var text = ""\n',
                                   '    @State private var text = ProcessInfo.processInfo.environment["CAPTURE_DRAFT"] ?? ""\n')],
    # CAPTURE_SYMBOLS=a,b,c: the Live Activity gallery lists those symbols, to see which the simulator draws.
    'Views/LiveActivityGallery.swift': [('            label("Lock screen")\n', '''            if let names = ProcessInfo.processInfo.environment["CAPTURE_SYMBOLS"] {
                ForEach(names.split(separator: ",").map(String.init), id: \\.self) { name in
                    HStack { Image(systemName: name).font(.title3).frame(width: 44); Text(name).font(.caption) }.foregroundStyle(.white)
                }
            }
            label("Lock screen")\n''')],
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
# The Mac's Simulator draws every SF Symbol: `--no-swaps` keeps them as the app has them.
swapped = [] if '--no-swaps' in sys.argv else list(os.walk(APP)) + list(os.walk(sys.argv[1] + '/Packages/VendettaKit/Sources'))
for root, _, files in swapped:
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
