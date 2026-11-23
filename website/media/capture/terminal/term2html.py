#!/usr/bin/env python3
"""A `tmux capture-pane -e -p -N` dump as HTML with every cell on an exact grid.

Backgrounds, box-drawing, and block elements are drawn as SVG shapes on device
pixels, so lines connect with no gaps. Text runs use JetBrains Mono with a fixed
advance; anything the font lacks is drawn alone, centered in its own cell, so a
fallback or Nerd Font glyph can never move the grid.
"""
import base64
import html
import re
import unicodedata
from dataclasses import dataclass, field, replace
from pathlib import Path

CW, CH = 8.5, 18  # CSS pixels: 17x36 device pixels at scale 2.
FONT_SIZE = 14
PAD = 24
BG = '#101114'
FG = '#dcdde1'
# web/src/kit/screen.ts PALETTES.dark
ANSI = ["#2d2c37", "#ed7477", "#6fc884", "#e8be62", "#6fa7ee", "#ca91e3", "#5dcbd1", "#c4c3cd",
        "#71707d", "#ff8a8c", "#89e29d", "#f6d476", "#8dc1ff", "#e2acfa", "#82e0e5", "#f1f1f8"]
import os
NODE_MODULES = Path(os.environ.get('CAPTURE_NODE_MODULES') or Path.home() / 'projects/vendetta-wt/site-media/web/node_modules')
FONTS = NODE_MODULES / '@fontsource/jetbrains-mono/files'
NERD_FAMILY = 'Symbols Nerd Font'
# Light, heavy, or double; (up, down, left, right).
L, H, D = 1, 2, 3
BOX = {
    '─': (0, 0, L, L), '━': (0, 0, H, H), '│': (L, L, 0, 0), '┃': (H, H, 0, 0),
    '┌': (0, L, 0, L), '┐': (0, L, L, 0), '└': (L, 0, 0, L), '┘': (L, 0, L, 0),
    '├': (L, L, 0, L), '┤': (L, L, L, 0), '┬': (0, L, L, L), '┴': (L, 0, L, L), '┼': (L, L, L, L),
    '┏': (0, H, 0, H), '┓': (0, H, H, 0), '┗': (H, 0, 0, H), '┛': (H, 0, H, 0),
    '┣': (H, H, 0, H), '┫': (H, H, H, 0), '┳': (0, H, H, H), '┻': (H, 0, H, H), '╋': (H, H, H, H),
    '┍': (0, L, 0, H), '┎': (0, H, 0, L), '┑': (0, L, H, 0), '┒': (0, H, L, 0),
    '┕': (L, 0, 0, H), '┖': (H, 0, 0, L), '┙': (L, 0, H, 0), '┚': (H, 0, L, 0),
    '┝': (L, L, 0, H), '┠': (H, H, 0, L), '┥': (L, L, H, 0), '┨': (H, H, L, 0),
    '┯': (0, L, H, H), '┰': (0, H, L, L), '┷': (L, 0, H, H), '┸': (H, 0, L, L),
    '┿': (L, L, H, H), '╂': (H, H, L, L),
    '═': (0, 0, D, D), '║': (D, D, 0, 0), '╔': (0, D, 0, D), '╗': (0, D, D, 0),
    '╚': (D, 0, 0, D), '╝': (D, 0, D, 0), '╠': (D, D, 0, D), '╣': (D, D, D, 0),
    '╦': (0, D, D, D), '╩': (D, 0, D, D), '╬': (D, D, D, D),
    '╒': (0, L, 0, D), '╓': (0, D, 0, L), '╕': (0, L, D, 0), '╖': (0, D, L, 0),
    '╘': (L, 0, 0, D), '╙': (D, 0, 0, L), '╛': (L, 0, D, 0), '╜': (D, 0, L, 0),
    '╞': (L, L, 0, D), '╟': (D, D, 0, L), '╡': (L, L, D, 0), '╢': (D, D, L, 0),
    '╤': (0, L, D, D), '╥': (0, D, L, L), '╧': (L, 0, D, D), '╨': (D, 0, L, L),
    '╪': (L, L, D, D), '╫': (D, D, L, L),
    '╴': (0, 0, L, 0), '╵': (L, 0, 0, 0), '╶': (0, 0, 0, L), '╷': (0, L, 0, 0),
    '╸': (0, 0, H, 0), '╹': (H, 0, 0, 0), '╺': (0, 0, 0, H), '╻': (0, H, 0, 0),
}
ROUND = {'╭': (1, 1), '╮': (-1, 1), '╯': (-1, -1), '╰': (1, -1)}
DASH = {'┄': ('h', 3, L), '┅': ('h', 3, H), '┈': ('h', 4, L), '┉': ('h', 4, H), '╌': ('h', 2, L), '╍': ('h', 2, H),
        '┆': ('v', 3, L), '┇': ('v', 3, H), '┊': ('v', 4, L), '┋': ('v', 4, H), '╎': ('v', 2, L), '╏': ('v', 2, H)}
# Filled fractions of the cell: x0, y0, x1, y1.
BLOCK = {
    '▀': [(0, 0, 1, .5)], '▁': [(0, 7/8, 1, 1)], '▂': [(0, 6/8, 1, 1)], '▃': [(0, 5/8, 1, 1)], '▄': [(0, .5, 1, 1)],
    '▅': [(0, 3/8, 1, 1)], '▆': [(0, 2/8, 1, 1)], '▇': [(0, 1/8, 1, 1)], '█': [(0, 0, 1, 1)],
    '▉': [(0, 0, 7/8, 1)], '▊': [(0, 0, 6/8, 1)], '▋': [(0, 0, 5/8, 1)], '▌': [(0, 0, .5, 1)], '▍': [(0, 0, 3/8, 1)],
    '▎': [(0, 0, 2/8, 1)], '▏': [(0, 0, 1/8, 1)], '▐': [(.5, 0, 1, 1)], '▔': [(0, 0, 1, 1/8)], '▕': [(7/8, 0, 1, 1)],
    '▖': [(0, .5, .5, 1)], '▗': [(.5, .5, 1, 1)], '▘': [(0, 0, .5, .5)], '▝': [(.5, 0, 1, .5)],
    '▙': [(0, 0, .5, 1), (.5, .5, 1, 1)], '▚': [(0, 0, .5, .5), (.5, .5, 1, 1)], '▛': [(0, 0, 1, .5), (0, .5, .5, 1)],
    '▜': [(0, 0, 1, .5), (.5, .5, 1, 1)], '▞': [(.5, 0, 1, .5), (0, .5, .5, 1)], '▟': [(.5, 0, 1, 1), (0, .5, .5, 1)],
}
SHADE = {'░': .25, '▒': .5, '▓': .75}
JBM_LATIN = re.compile('[ -~ -ÿıŒœʻʼˆ˚˜ -⁯'
                       '⁴€™↑↓−∕]')


@dataclass(frozen=True)
class Style:
    fg: str | None = None
    bg: str | None = None
    bold: bool = False
    dim: bool = False
    italic: bool = False
    under: bool = False
    strike: bool = False
    reverse: bool = False
    hidden: bool = False


@dataclass
class Cell:
    ch: str = ' '
    style: Style = field(default_factory=Style)
    width: int = 1


def color256(n):
    if n < 16:
        return ANSI[n]
    if n < 232:
        n -= 16
        steps = (0, 95, 135, 175, 215, 255)
        return '#%02x%02x%02x' % (steps[n // 36], steps[n // 6 % 6], steps[n % 6])
    v = 8 + (n - 232) * 10
    return '#%02x%02x%02x' % (v, v, v)


def sgr(style, params):
    codes = []
    for part in params.split(';'):
        if ':' in part:
            sub = [p for p in part.split(':')]
            if sub[0] in ('38', '48', '58') and sub[1] == '2':
                rgb = [int(x or 0) for x in sub[-3:]]
                codes.append((sub[0], '#%02x%02x%02x' % tuple(rgb)))
            elif sub[0] in ('38', '48', '58') and sub[1] == '5':
                codes.append((sub[0], color256(int(sub[2]))))
            elif sub[0] == '4':
                codes.append((4 if sub[1] != '0' else 24, None))
        else:
            codes.append((int(part or 0), None))
    i = 0
    while i < len(codes):
        code, value = codes[i]
        i += 1
        if value is not None:
            if code == '38':
                style = replace(style, fg=value)
            elif code == '48':
                style = replace(style, bg=value)
            continue
        if code in (38, 48, 58):
            kind = codes[i][0] if i < len(codes) else None
            if kind == 5:
                value = color256(codes[i + 1][0])
                i += 2
            elif kind == 2:
                value = '#%02x%02x%02x' % tuple(c[0] for c in codes[i + 1:i + 4])
                i += 4
            else:
                continue
            if code == 38:
                style = replace(style, fg=value)
            elif code == 48:
                style = replace(style, bg=value)
        elif code == 0:
            style = Style()
        elif code == 1:
            style = replace(style, bold=True)
        elif code == 2:
            style = replace(style, dim=True)
        elif code == 3:
            style = replace(style, italic=True)
        elif code == 4:
            style = replace(style, under=True)
        elif code == 7:
            style = replace(style, reverse=True)
        elif code == 8:
            style = replace(style, hidden=True)
        elif code == 9:
            style = replace(style, strike=True)
        elif code == 22:
            style = replace(style, bold=False, dim=False)
        elif code == 23:
            style = replace(style, italic=False)
        elif code == 24:
            style = replace(style, under=False)
        elif code == 27:
            style = replace(style, reverse=False)
        elif code == 28:
            style = replace(style, hidden=False)
        elif code == 29:
            style = replace(style, strike=False)
        elif 30 <= code <= 37:
            style = replace(style, fg=ANSI[code - 30])
        elif code == 39:
            style = replace(style, fg=None)
        elif 40 <= code <= 47:
            style = replace(style, bg=ANSI[code - 40])
        elif code == 49:
            style = replace(style, bg=None)
        elif 90 <= code <= 97:
            style = replace(style, fg=ANSI[code - 90 + 8])
        elif 100 <= code <= 107:
            style = replace(style, bg=ANSI[code - 100 + 8])
    return style


TOKEN = re.compile(r'\x1b\[([0-9;:]*)m|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b[()][0-9A-Za-z]|\x1b\[[0-9;?]*[A-Za-z]|[\x0e\x0f]')


def cell_width(ch):
    if unicodedata.combining(ch) or ch in '️︎‍':
        return 0
    return 2 if unicodedata.east_asian_width(ch) in 'WF' else 1


def parse(text, cols, rows=None):
    """Rows of cells, each exactly `cols` wide, with the style carried over lines."""
    grid = []
    style = Style()
    lines = text.split('\n')
    if lines and lines[-1] == '':
        lines.pop()
    for line in lines:
        row = []
        at = 0
        while at < len(line):
            match = TOKEN.match(line, at)
            if match:
                if match.group(1) is not None:
                    style = sgr(style, match.group(1))
                at = match.end()
                continue
            if line[at] == '\x1b':
                raise ValueError(f'unparsed escape: {line[at:at+20]!r}')
            ch = line[at]
            at += 1
            width = cell_width(ch)
            if width == 0:
                if row:
                    row[-1].ch += ch
                continue
            row.append(Cell(ch, style, width))
            if width == 2:
                row.append(None)  # The wide character's second cell.
        if len(row) > cols:
            raise ValueError(f'row is {len(row)} cells, wider than {cols}: {line!r}')
        while len(row) < cols:
            row.append(Cell(' ', style if style.bg else Style()))
        grid.append(row)
    while rows and len(grid) < rows:
        grid.append([Cell() for _ in range(cols)])
    return grid


def blend(fg, bg, amount):
    a = [int(fg[i:i + 2], 16) for i in (1, 3, 5)]
    b = [int(bg[i:i + 2], 16) for i in (1, 3, 5)]
    return '#%02x%02x%02x' % tuple(round(x * amount + y * (1 - amount)) for x, y in zip(a, b))


def resolved(style):
    fg, bg = style.fg or FG, style.bg or BG
    if style.reverse:
        fg, bg = bg, fg
    if style.dim:
        fg = blend(fg, bg, .6)
    return fg, bg


def font_face(weight, style, file):
    data = base64.b64encode((FONTS / file).read_bytes()).decode()
    return (f"@font-face{{font-family:'JBM';font-weight:{weight};font-style:{style};"
            f"src:url(data:font/woff2;base64,{data}) format('woff2')}}")


def box_shapes(ch, x, y, color):
    """Rects and paths for a box-drawing character in the cell at device pixel (x, y)."""
    w, h = 17, 36
    # Device-pixel centers: 2 device px lines cover [cx-1, cx+1).
    cx, cy = x + 8, y + 18
    out = []

    def rect(x0, y0, x1, y1, fill=color):
        out.append(f'<rect x="{x0/2}" y="{y0/2}" width="{(x1-x0)/2}" height="{(y1-y0)/2}" fill="{fill}"/>')

    if ch in ROUND:
        dx, dy = ROUND[ch]
        r = 8
        ex = x + w if dx > 0 else x
        ey = y + h if dy > 0 else y
        out.append(f'<path d="M{ex/2} {cy/2} L{(cx+dx*r)/2} {cy/2} Q{cx/2} {cy/2} {cx/2} {(cy+dy*r)/2} L{cx/2} {ey/2}" '
                   f'fill="none" stroke="{color}" stroke-width="1" shape-rendering="geometricPrecision"/>')
        return out
    if ch in DASH:
        axis, count, weight = DASH[ch]
        half = 1 if weight == L else 2
        size = w if axis == 'h' else h
        for i in range(count):
            a = round(size * i / count) + 1
            b = round(size * (i + 1) / count) - 1
            if axis == 'h':
                rect(x + a, cy - half, x + b, cy + half)
            else:
                rect(cx - half, y + a, cx + half, y + b)
        return out
    if ch in '╱╲╳':
        path = {'╱': f'M{x/2} {(y+h)/2} L{(x+w)/2} {y/2}', '╲': f'M{x/2} {y/2} L{(x+w)/2} {(y+h)/2}'}
        d = path.get(ch) or path['╱'] + path['╲']
        out.append(f'<path d="{d}" fill="none" stroke="{color}" stroke-width="1" shape-rendering="geometricPrecision"/>')
        return out
    up, down, left, right = BOX[ch]

    def half(weight):
        return {L: 1, H: 2, D: 3}[weight]

    vertical = max(up, down)
    horizontal = max(left, right)
    # How far a segment reaches past the center to join its crossing line.
    reach_v = half(horizontal) if horizontal else 0
    reach_h = half(vertical) if vertical else 0

    def vseg(y0, y1, weight):
        if weight == D:
            rect(cx - 3, y0, cx - 1, y1)
            rect(cx + 1, y0, cx + 3, y1)
        else:
            rect(cx - half(weight), y0, cx + half(weight), y1)

    def hseg(x0, x1, weight):
        if weight == D:
            rect(x0, cy - 3, x1, cy - 1)
            rect(x0, cy + 1, x1, cy + 3)
        else:
            rect(x0, cy - half(weight), x1, cy + half(weight))

    if up:
        vseg(y, cy + reach_v if not down else cy, up)
    if down:
        vseg(cy - reach_v if not up else cy, y + h, down)
    if left:
        hseg(x, cx + reach_h if not right else cx, left)
    if right:
        hseg(cx - reach_h if not left else cx, x + w, right)
    return out


def to_html(grid, *, pad=PAD, page_bg=BG, title='', font_px=FONT_SIZE):
    rows, cols = len(grid), len(grid[0]) if grid else 0
    shapes, spans = [], []
    seen = set()
    for r, row in enumerate(grid):
        y = 36 * r
        # Backgrounds first: runs of one color.
        c = 0
        while c < cols:
            cell = row[c]
            if cell is None:
                c += 1
                continue
            _, bg = resolved(cell.style)
            end = c + 1
            while end < cols and (row[end] is None or resolved(row[end].style)[1] == bg):
                end += 1
            if bg != BG:
                shapes.append(f'<rect x="{c*CW}" y="{r*CH}" width="{(end-c)*CW}" height="{CH}" fill="{bg}"/>')
            c = end
        # Text: runs of one style, broken at anything the text font lacks.
        c = 0
        run_start, run_text, run_key = None, '', None

        def flush():
            nonlocal run_start, run_text, run_key
            if run_text.strip():
                fg, bold, italic = run_key
                classes = 't' + (' b' if bold else '') + (' i' if italic else '')
                spans.append(f'<span class="{classes}" style="left:{run_start*CW}px;top:{r*CH}px;color:{fg}">'
                             f'{html.escape(run_text)}</span>')
            run_start, run_text, run_key = None, '', None

        while c < cols:
            cell = row[c]
            if cell is None:
                c += 1
                continue
            fg, bg = resolved(cell.style)
            ch = cell.ch
            base = ch[0]
            seen.add(base)
            x = 17 * c
            if cell.style.hidden:
                base = ch = ' '
            if cell.style.under:
                shapes.append(f'<rect x="{c*CW}" y="{r*CH+CH-3}" width="{cell.width*CW}" height="1" fill="{fg}"/>')
            if cell.style.strike:
                shapes.append(f'<rect x="{c*CW}" y="{r*CH+9}" width="{cell.width*CW}" height="1" fill="{fg}"/>')
            if base in BOX or base in ROUND or base in DASH or base in '╱╲╳':
                flush()
                shapes.extend(box_shapes(base, x, y, fg))
            elif base in BLOCK:
                flush()
                for fx0, fy0, fx1, fy1 in BLOCK[base]:
                    x0, x1 = x + round(17 * fx0), x + round(17 * fx1)
                    y0, y1 = y + round(36 * fy0), y + round(36 * fy1)
                    shapes.append(f'<rect x="{x0/2}" y="{y0/2}" width="{(x1-x0)/2}" height="{(y1-y0)/2}" fill="{fg}"/>')
            elif base in SHADE:
                flush()
                shapes.append(f'<rect x="{x/2}" y="{y/2}" width="{CW}" height="{CH}" fill="{blend(fg, bg, SHADE[base])}"/>')
            elif JBM_LATIN.match(base) and len(ch) == 1:
                key = (fg, cell.style.bold, cell.style.italic)
                if base == ' ' and run_text:
                    run_text += ' '
                elif base == ' ':
                    pass
                else:
                    if key != run_key:
                        flush()
                        run_start, run_key = c, key
                    run_text += ch
                c += 1
                continue
            else:
                flush()
                nerd = 0xE000 <= ord(base) <= 0xF8FF or ord(base) >= 0xF0000
                classes = 'n' if nerd else 's'
                if cell.style.bold:
                    classes += ' b'
                spans.append(f'<span class="{classes}" style="left:{c*CW}px;top:{r*CH}px;width:{cell.width*CW}px;'
                             f'color:{fg}">{html.escape(ch)}</span>')
            c += 1
        flush()
    width, height = cols * CW, rows * CH
    page_w, page_h = int(width + 2 * pad + .999), int(height + 2 * pad)
    css = ''.join((
        font_face(400, 'normal', 'jetbrains-mono-latin-400-normal.woff2'),
        font_face(700, 'normal', 'jetbrains-mono-latin-700-normal.woff2'),
        font_face(400, 'italic', 'jetbrains-mono-latin-400-italic.woff2'),
    ))
    letter = CW - .6 * font_px
    document = f'''<!DOCTYPE html><html><head><meta charset="utf-8"><title>{html.escape(title)}</title><style>
{css}
html,body{{margin:0;padding:0;background:{page_bg};width:{page_w}px;height:{page_h}px;overflow:hidden}}
#g{{position:absolute;left:{pad}px;top:{pad}px;width:{width}px;height:{height}px;background:{BG}}}
svg{{position:absolute;left:0;top:0;width:{width}px;height:{height}px;shape-rendering:crispEdges}}
span{{position:absolute;white-space:pre;height:{CH}px;line-height:{CH}px;font-size:{font_px}px;
 font-kerning:none;font-variant-ligatures:none;font-feature-settings:"liga" 0,"calt" 0;text-rendering:geometricPrecision}}
.t{{font-family:'JBM';font-weight:400;letter-spacing:{letter}px}}
.b{{font-weight:700}}.i{{font-style:italic}}
.s{{font-family:'JBM','DejaVu Sans Mono','Noto Sans Symbols 2','Noto Sans Symbols','Noto Sans Math';text-align:center;overflow:visible}}
.n{{font-family:'{NERD_FAMILY}';text-align:center;overflow:visible}}
</style></head><body><div id="g"><svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} {height}">{''.join(shapes)}</svg>{''.join(spans)}</div></body></html>'''
    return document, page_w, page_h, seen
