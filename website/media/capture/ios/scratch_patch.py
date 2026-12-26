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
    'shippingbox': 'server.rack',
    'gobackward.15': 'arrow.counterclockwise', 'goforward.15': 'arrow.clockwise',
    'backward.frame.fill': 'chevron.left', 'forward.frame.fill': 'chevron.right',
    'captions.bubble.fill': 'text.bubble', 'captions.bubble': 'text.bubble',
    'checkmark.message': 'envelope.open', 'checklist': 'list.bullet', 'calendar.badge.clock': 'calendar',
    'arrow.triangle.branch': 'doc.on.doc', 'apple.terminal': 'terminal', 'plus.bubble': 'bubble.left',
    'doc.text.magnifyingglass': 'doc.text', 'gauge.with.dots.needle.50percent': 'chart.bar',
    'person.2.badge.gearshape': 'person.2',
    'circle.lefthalf.filled': 'sun.max', 'platter.filled.bottom.iphone': 'iphone', 'list.bullet.indent': 'list.bullet',
    'hand.point.up.left': 'square.on.square', 'plus.viewfinder': 'plus', 'rectangle.dashed': 'square',
    'chevron.left.forwardslash.chevron.right': 'terminal', 'text.quote': 'text.bubble', 'curlybraces': 'text.alignleft',
}
SWAPS = {f'"{old}"': f'"{new}"' for old, new in SWAPS.items()}
# The simulator's keyboard lies over the screen instead of pushing it up, and nothing dismisses it: a new
# mark's note is not focused, so the editor stays in view, and takes its text from CAPTURE_NOTES="first|second".
MARKED = '        Haptics.select()\n        writing = true\n'
EDITS = {
    'Views/MarkEditor/MarkEditorPlayback.swift': [
        (MARKED, '        Haptics.select()\n        captureNote()\n'),
        ('    func addFrameMark() {', '''    private func captureNote() {
        let notes = (ProcessInfo.processInfo.environment["CAPTURE_NOTES"] ?? "").split(separator: "|").map(String.init)
        guard draft.marks.count <= notes.count, let id = selected, var noted = draft.mark(id) else { return }
        noted.note = notes[draft.marks.count - 1]
        draft.update(noted)
        save()
    }

    func addFrameMark() {'''),
    ],
    # The simulator clips a several-line text field's text; the note field is one line.
    'Views/MarkEditor/MarkEditorControls.swift': [
        ('                    axis: .vertical\n                )\n                .lineLimit(1...4)\n', '                    )\n')],
    # CAPTURE_NO_KEYBOARD=1: a composer that opens focused stays unfocused, for the same reason.
    'Views/Composer/ComposerField.swift': [
        ('        if focused, !view.isFirstResponder {',
         '        if focused, !view.isFirstResponder, ProcessInfo.processInfo.environment["CAPTURE_NO_KEYBOARD"] == nil {')],
}
# The simulator measures a word after an icon too narrow, and cuts it to "…" or drops it.
if '--no-swaps' not in sys.argv:
    EDITS |= {
        'Views/PlaceLine.swift': [('                .truncationMode(.tail)\n        }', '                .fixedSize()\n        }')],
        'Views/NewChatScreen.swift': [('Text(host.host).layoutPriority(1)', 'Text(host.host).fixedSize()')],
        # Padding on a Group makes one centred view of its lines here; on the phone each keeps the row's edge.
        'Views/TopicListView/TopicRowAndTeams.swift': [
            ('            if !shrunk {\n                Group {', '            if !shrunk {\n                VStack(alignment: .leading, spacing: size.lineGap) {')],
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
