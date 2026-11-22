"""Captured ANSI text to PNG: HTML on an exact cell grid, shot in headless Chrome."""
import json
from pathlib import Path
import subprocess
import sys

SRC = Path(__file__).resolve().parent
sys.path.insert(0, str(SRC))
import term2html  # noqa: E402

UNCOVERED = set()


def render(jobs, workdir, pad=term2html.PAD, scale=2):
    """jobs: (ansi text, cols, rows, png path). Returns each page's size in CSS pixels."""
    workdir = Path(workdir)
    workdir.mkdir(parents=True, exist_ok=True)
    payload = []
    for index, (ansi, cols, rows, png) in enumerate(jobs):
        grid = term2html.parse(ansi, cols, rows)
        document, width, height, seen = term2html.to_html(grid, pad=pad, title=Path(png).stem)
        UNCOVERED.update(c for c in seen if ord(c) > 0x7e)
        page = workdir / f'{Path(png).stem}.html'
        page.write_text(document)
        payload.append(dict(html=str(page), png=str(png), width=width, height=height, scale=scale))
    listing = workdir / 'jobs.json'
    listing.write_text(json.dumps(payload))
    subprocess.run(['nice', '-n', '15', 'node', str(SRC / 'render.mjs'), str(listing)], check=True, timeout=1800)
    return payload
