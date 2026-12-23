#!/usr/bin/env python3
"""The terminal stills and clips for the site, from the developer demo world.

    python3 media/capture/terminal/run.py [--only slug,slug]

Each asset runs the installed `vendetta` on an owned tmux server, worker, and state
directory, captures the terminal as ANSI text, draws every frame on an exact cell
grid in headless Chrome, and writes site/public/media/<slug>.* with its manifest.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import threading
import time

SRC = Path(__file__).resolve().parent
sys.path.insert(0, str(SRC))
sys.dont_write_bytecode = True
import shot  # noqa: E402
import world as W  # noqa: E402
from PIL import Image  # noqa: E402

SITE = SRC.parents[2]
OUT = SITE / 'site/public/media'
MANIFEST = SITE / 'media/manifest'
WORK = W.SCRATCH / 'work'
FPS = 30
LIMIT = 2_400_000
KEYS = '[plugins.terminal-tmux.keys]\nchooser = "alt+s"\nhistory = "alt+d"\noverview = "alt+w"\n'
# Clips: 108 columns of 17 device pixels and 21 CSS pixels of margin make 1920.
CLIP_COLS, CLIP_PAD = 108, 21

# What no frame may show: the machine's own names and the capture's scratch paths.
LEAKS = re.compile(r'gngeorgiev|claude-1000|/tmp/|/home/|\barch\b|bombay|(?<!example\.)ts\.net|vendetta-wt|mxs|vtc-|vtcap|scratchpad'
                   r'|[\w.+-]+@(?![\w-]+\.service\b)[\w-]+\.[a-z]{2,}|gh[pousr]_\w{20}|sk-\w{20}|vendetta/?\s*$', re.M)
SGR = re.compile(r'\x1b\[[0-9;:]*m')
# Fixture panes run in scratch directories, which the preview's header names. Each
# shows as the demo's project path, in the same cells; the world's runtime folder,
# which holds its projects and data, shows as the home folder.
PATH_LINE = re.compile(r'…?[^\s│\x1b]*/projects/([\w-]+)|…?[^\s│\x1b]*vtc-\w+(/[^\s│\x1b]*)')


def plain(text):
    return SGR.sub('', text)


def scrub(text):
    def swap(match):
        wanted = f'~/projects/{match.group(1)}' if match.group(1) else '~' + match.group(2)
        return wanted + '\0' * max(0, len(match.group(0)) - len(wanted))

    def pad(part):
        # The cells a shorter path frees go before the panel's border, or the part's end.
        out = []
        for line in PATH_LINE.sub(swap, part).split('\n'):
            freed = line.count('\0')
            start = line.find('\0')
            line = line.replace('\0', '')
            border = line.find('│', start) if freed else -1
            at = border if border >= 0 else len(line)
            out.append(line[:at] + ' ' * freed + line[at:])
        return '\n'.join(out)
    parts = re.split(r'(\x1b\[[0-9;:]*m)', text)
    return ''.join(part if part.startswith('\x1b') else pad(part) for part in parts)


def check_leaks(name, text):
    found = [line for line in plain(text).split('\n') if LEAKS.search(line)]
    assert not found, f'{name}: leaked:\n' + '\n'.join(found)


def manifest(slug, **fields):
    MANIFEST.mkdir(parents=True, exist_ok=True)
    file = MANIFEST / f'{slug}.json'
    # `phone`, the take a phone shows instead, is set by hand and kept.
    phone = json.loads(file.read_text()).get('phone') if file.exists() else None
    file.write_text(json.dumps(dict(slug=slug, **fields, **({'phone': phone} if phone else {})), indent=2, ensure_ascii=False) + '\n')


def still(slug, text, cols, rows, alt):
    text = scrub(text)
    check_leaks(slug, text)
    work = WORK / slug
    work.mkdir(parents=True, exist_ok=True)
    (work / f'{slug}.ansi').write_text(text)
    OUT.mkdir(parents=True, exist_ok=True)
    png = OUT / f'{slug}.png'
    shot.render([(text, cols, rows, png)], work)
    Image.open(png).save(png, optimize=True)
    width, height = Image.open(png).size
    manifest(slug, kind='still', surface='terminal', src=f'/media/{slug}.png', width=width, height=height, alt=alt,
             frame='terminal')
    print(f'{slug}: {width}x{height}, {png.stat().st_size} bytes')


class Recorder:
    """The view's screen whenever it changes, with when. A screen counts once two
    reads in a row agree, so a redraw caught halfway is never a frame."""

    def __init__(self, w, interval=.03):
        self.w, self.interval = w, interval
        self.frames = []
        self.done = threading.Event()
        self.error = None

    def watch(self):
        last = None
        try:
            while not self.done.is_set():
                at = time.monotonic() - self.start
                first = self.w.ansi()
                if first == last:
                    time.sleep(self.interval)
                    continue
                time.sleep(.012)
                if self.w.ansi() == first:
                    self.frames.append((at, first))
                    last = first
        except Exception as error:  # noqa: BLE001
            self.error = error

    def __enter__(self):
        self.start = time.monotonic()
        self.thread = threading.Thread(target=self.watch, daemon=True)
        self.thread.start()
        time.sleep(.15)
        return self

    def __exit__(self, kind, *_):
        self.end = time.monotonic() - self.start
        self.done.set()
        self.thread.join(timeout=15)
        if kind is None and self.error:
            raise self.error


def clip(slug, rec, cols, rows, alt, poster_at, pad=CLIP_PAD, marks=None, scale=2):
    """An MP4 of the recorded screens, each held as long as it was shown, and a poster."""
    work = WORK / slug
    frames_dir = work / 'frames'
    frames_dir.mkdir(parents=True, exist_ok=True)
    # Frame starts on the video's own clock; a screen shorter than one frame is skipped.
    shown = []
    for at, text in rec.frames:
        text = scrub(text)
        check_leaks(slug, text)
        index = round(at * FPS)
        if shown and shown[-1][0] == index:
            shown.pop()
        if not shown or shown[-1][1] != text:
            shown.append((index, text))
    shown[0] = (0, shown[0][1])
    total = round(rec.end * FPS)
    (work / 'frames.ansi').write_text('\n\x1e\n'.join(f'{index}\n{text}' for index, text in shown))
    pngs, jobs = {}, []
    for _, text in shown:
        if text not in pngs:
            pngs[text] = frames_dir / (hashlib.sha256(text.encode()).hexdigest()[:16] + '.png')
            if not pngs[text].exists():
                jobs.append((text, cols, rows, pngs[text]))
    if jobs:
        shot.render(jobs, work / 'html', pad=pad, scale=scale)
    listing = work / 'frames.txt'
    lines = []
    for position, (index, text) in enumerate(shown):
        until = shown[position + 1][0] if position + 1 < len(shown) else total
        lines += [f"file '{pngs[text]}'", f'duration {(until - index) / FPS:.5f}']
    lines.append(f"file '{pngs[shown[-1][1]]}'")
    listing.write_text('\n'.join(lines) + '\n')
    OUT.mkdir(parents=True, exist_ok=True)
    mp4 = OUT / f'{slug}.mp4'
    for crf in (18, 22, 26, 30, 34):
        subprocess.run(['nice', '-n', '15', 'ffmpeg', '-v', 'error', '-y', '-f', 'concat', '-safe', '0', '-i', str(listing),
                        '-vf', f'fps={FPS},format=yuv420p', '-c:v', 'libx264', '-preset', 'slow', '-crf', str(crf),
                        '-t', f'{total / FPS:.5f}', '-movflags', '+faststart', '-an', str(mp4)], check=True, timeout=900)
        if mp4.stat().st_size < LIMIT:
            break
    else:
        raise AssertionError(f'{slug}: still {mp4.stat().st_size} bytes at crf {crf}')
    poster_text = [text for index, text in shown if index <= round(poster_at * FPS)][-1]
    Image.open(pngs[poster_text]).convert('RGB').save(OUT / f'{slug}.jpg', quality=88, optimize=True)
    probe = json.loads(subprocess.check_output(['ffprobe', '-v', 'error', '-select_streams', 'v:0', '-show_entries',
                                                'stream=width,height:format=duration', '-of', 'json', str(mp4)]))
    width, height = probe['streams'][0]['width'], probe['streams'][0]['height']
    seconds = round(float(probe['format']['duration']), 1)
    manifest(slug, kind='clip', surface='terminal', src=f'/media/{slug}.mp4', poster=f'/media/{slug}.jpg', width=width,
             height=height, seconds=seconds, alt=alt, frame='terminal',
             **({'marks': {name: round(at, 2) for name, at in marks.items()}} if marks else {}))
    print(f'{slug}: {width}x{height}, {seconds}s, {mp4.stat().st_size} bytes, crf {crf}, {len(pngs)} screens')


# ---------------------------------------------------------------- the worlds

def bring_up(w, size, ended=False, schedules=False):
    w.fake_claude_bin()
    w.start_server()
    w.tmux('set-option', '-g', 'default-size', f'{size[0]}x{size[1]}')
    w.add_agents(size=size)
    w.record_origins()
    w.start_worker()
    if ended:
        # The worker sees the agent live, then sees it end.
        w.end_agent(size)
        def seen():
            history = w.call('list_history', {'limit': 50})
            return any(entry.get('tab', '').endswith(w.cast.ENDED['window']) for entry in history.get('entries', []))
        w.wait_for(seen, 'history did not record the ended fixture', timeout=25)
        if schedules:
            w.add_schedules()
        w.tmux('kill-window', '-t', w.panes[w.cast.ENDED['id']])
        w.wait_for(lambda: any(entry.get('exited') for entry in w.call('list_history', {'limit': 50}).get('entries', [])),
                   'history did not mark the fixture ended', timeout=25)
    elif schedules:
        w.add_schedules()


def hint(w, title, left=None):
    """The jump hint shown on the row naming `title`, within the first `left` columns."""
    for line in w.screen().split('\n'):
        part = line[:left] if left else line
        if title in part:
            found = re.search(r'\d+', part[:part.index(title)])
            if found:
                return found.group(0)
    raise AssertionError(f'no hint for {title}\n{w.screen()}')


def selected(w, title):
    return any(title in line and '' in line[:line.index(title)] for line in w.screen().split('\n') if title in line)


def select_agent(w, title):
    for _ in range(20):
        if selected(w, title):
            return
        w.key('Down', pause=.3)
    raise AssertionError(f'could not select {title}\n{w.screen()}')


def settle(w, quiet=1.2):
    w.settled_capture(quiet=quiet)


# ---------------------------------------------------------------- stills

def still_chooser(slug='still-chooser', cols=118, rows=36):
    w = W.World(relay=True)
    try:
        bring_up(w, (80, 39), ended=True, schedules=True)
        w.open_chooser(cols, rows)
        w.wait_for(lambda: 'atlas-api' in w.screen(), 'chooser did not render')
        w.key(hint(w, 'atlas-api', cols // 3), pause=.5)
        w.key('Enter', pause=.6)
        select_agent(w, 'Fix flaky auth tests')
        w.wait_for(lambda: 'Looping the auth suite' in w.screen(), 'preview did not show the running agent')
        text = w.settled_capture()
        still(slug, text, cols, rows,
              'The chooser in a terminal: four projects with their agents\' states, the atlas-api agents with jump '
              'hints, activity history, and a live preview of a Claude Code agent looping a test suite')
        w.close_chooser()
    finally:
        w.close()


def screen_terminal(slug='screen-terminal', cols=116, rows=22):
    w = W.World(relay=True)
    try:
        bring_up(w, (80, 39), ended=True, schedules=True)
        w.open_chooser(cols, rows, '--overview')
        w.wait_for(lambda: 'Needs you' in w.screen() and 'Working' in w.screen(), 'overview did not render')
        cards = ('Add rate', 'Checkout', 'Fix flaky', 'Postgres 17', 'Upgrade to', 'Nightly dep', 'Review open', 'Bump base')
        w.wait_for(lambda: all(card in w.screen() for card in cards) and 'Today' in w.screen(), 'a card is missing', timeout=40)
        time.sleep(2)
        text = w.settled_capture(quiet=1.5)
        assert all(card in plain(text) for card in cards) and 'Tasks are off' not in plain(text), plain(text)
        still(slug, text, cols, rows,
              'The overview in a terminal: agents as cards in four lanes, Needs you, Working, Ready and Ended today, '
              'with the next scheduled runs and today\'s tasks along the bottom')
        w.close_chooser()
    finally:
        w.close()


def still_agent_terminal(slug='still-agent-terminal', cols=104, rows=38):
    """An agent's own screen in its pane, as its terminal shows it."""
    w = W.World()
    try:
        bring_up(w, (cols, rows))
        pane = w.panes['auth']
        w.wait_for(lambda: 'Looping the auth suite' in w.tmux('capture-pane', '-p', '-t', pane), 'the agent did not draw')
        text = w.settled_capture(pane, server=w.server)
        still(slug, text, cols, rows,
              'A Claude Code agent in its own terminal pane, partway through a turn: the prompt, its tool calls and '
              'their results, a test loop in progress, and the prompt box')
    finally:
        w.close()


# ---------------------------------------------------------------- clips

def chooser_jump(cols=CLIP_COLS, rows=34):
    w = W.World(extra_config=KEYS, preview_fps=10)
    try:
        bring_up(w, (cols, rows))
        w.wait_for(lambda: 'M-s' in w.tmux('list-keys', '-T', 'root'), 'the chooser key was not bound')
        w.attach_view('hub', cols, rows)
        w.wait_for(lambda: 'Get today' in w.screen(), 'the Master pane did not show')
        time.sleep(4)  # Every agent has reported its state.
        popup = lambda: 'Vendetta' in w.screen() and 'Projects' in w.screen()
        with Recorder(w) as rec:
            time.sleep(1.3)
            w.key('M-s', pause=0)
            w.wait_for(lambda: popup() and 'atlas-api' in w.screen(), 'the chooser did not open')
            time.sleep(1.7)
            w.key(hint(w, 'atlas-api', cols // 3), pause=0)
            w.wait_for(lambda: 'atlas-api · tabs' in w.screen(), 'the project was not selected')
            time.sleep(1.2)
            w.key('Enter', pause=0)
            w.wait_for(lambda: selected(w, 'Fix flaky auth tests') and 'Preview' in w.screen(), 'the agents did not open')
            time.sleep(1.3)
            w.key(hint(w, 'Add rate limiting', cols // 3 + 6), pause=0)
            w.wait_for(lambda: selected(w, 'Add rate limiting') and 'Preview · %3' in w.screen(), 'the hint did not select the agent')
            time.sleep(1.7)
            poster = time.monotonic() - rec.start - .5
            w.key('Enter', pause=0)
            w.wait_for(lambda: not popup() and 'Where should the limiter' in w.screen(), 'the jump did not land')
            time.sleep(2.4)
        clip('chooser-jump', rec, cols, rows,
             'A terminal showing one agent; the chooser opens over it with projects, agents and jump hints, two hint '
             'keys select the agent that is asking a question, and Enter switches the terminal to that agent\'s pane',
             poster)
    finally:
        w.close()


def chooser_compact(cols=46, rows=26):
    w = W.World()
    try:
        bring_up(w, (80, 30))
        config = w.root / 'compact.toml'
        config.write_text(w.config.read_text().replace('mode = "never"', 'mode = "auto"'))
        w.open_chooser(cols, rows, config=config)
        w.wait_for(lambda: 'atlas-api' in w.screen() and 'History' in w.screen(), 'compact chooser did not render')
        time.sleep(4)
        settle(w)
        with Recorder(w) as rec:
            time.sleep(1.3)
            w.key('Down', pause=1.0)
            assert selected(w, 'atlas-api'), w.screen()
            w.key('Enter', pause=0)
            w.wait_for(lambda: '· agents' in w.screen() and 'Left' in w.screen(), 'the project did not open')
            time.sleep(1.2)
            w.key('Down', pause=.8)
            w.key('Down', pause=1.2)
            poster = time.monotonic() - rec.start - .4
            w.key('Left', pause=0)
            w.wait_for(lambda: 'Projects' in w.screen(), 'did not return to the projects')
            time.sleep(1.0)
            w.key('Up', pause=1.5)
        clip('chooser-compact', rec, cols, rows,
             'The chooser\'s compact layout in a 46-column terminal: the projects list with state counts above the '
             'activity history; the selection moves down, opens a project\'s agents, steps through them, and returns',
             poster, pad=0)
        w.close_chooser()
    finally:
        w.close()


PREVIEW_LAYOUT = ('[tui.layout]\nrows = [{ height = 30, panels = ["projects", "agents"] }, { panels = ["preview"] }]\n')
PROMPT = 'Merge the postcss bump once CI is green'


def chooser_preview(cols=CLIP_COLS, rows=34):
    agents = [dict(agent, interactive=agent['id'] == 'audit') for agent in W.AGENTS]
    w = W.World(agents=agents, extra_config=PREVIEW_LAYOUT, preview_fps=20)
    try:
        bring_up(w, (cols - 2, 22))
        w.open_chooser(cols, rows)
        w.wait_for(lambda: 'infra' in w.screen(), 'chooser did not render')
        time.sleep(3)
        w.key(hint(w, 'infra', cols // 3), pause=.5)
        w.key('Enter', pause=.6)
        select_agent(w, 'Nightly dependency audit')
        w.wait_for(lambda: 'Preview' in w.screen(), 'no preview')
        # The agent's pane takes the preview's size, so the preview shows all of it.
        lines = w.screen().split('\n')
        top = next(i for i, line in enumerate(lines) if 'Preview' in line and '┌' in line)
        bottom = next(i for i in range(top + 1, len(lines)) if lines[i].startswith('└'))
        w.tmux('resize-window', '-t', w.panes['audit'], '-x', str(cols - 2), '-y', str(bottom - top - 3))
        w.wait_for(lambda: 'Opus 4.5' in w.screen() and 'Audit finished' in w.screen(), 'the preview did not show the prompt box')
        settle(w)
        typing = lambda: 'Typing in terminal' in w.screen()
        with Recorder(w) as rec:
            time.sleep(1.4)
            w.key('S-Enter', pause=0)
            w.wait_for(typing, 'preview input did not start')
            time.sleep(.9)
            for ch in PROMPT:
                w.tmux('send-keys', '-l', '-t', w.chooser, ch, server=w.outer)
                time.sleep(.07 if ch != ' ' else .11)
            w.wait_for(lambda: PROMPT in w.screen(), 'the typed text did not reach the pane')
            time.sleep(.9)
            poster = time.monotonic() - rec.start - .3
            w.key('Enter', pause=0)
            w.wait_for(lambda: 'Working' in w.screen(), 'the agent did not take the prompt')
            time.sleep(2.0)
            w.key('M-q', pause=0)
            w.wait_for(lambda: not typing(), 'preview input did not end')
            time.sleep(1.6)
        clip('chooser-preview', rec, cols, rows,
             'The chooser with an idle agent selected and its terminal in the preview below; preview typing is turned '
             'on, a prompt is typed into the agent\'s prompt box and sent, and the agent\'s state changes to working',
             poster)
        w.close_chooser()
    finally:
        w.close()


TAB_FORMAT = '#I #{?@vendetta-tab-label,#{@vendetta-tab-label},#W}'  # the product's integrations/tmux-tabs.conf


def chooser_typing(slug='chooser-preview-phone', cols=48, rows=24):
    """The compact layout has no preview: Shift+Enter types into the selected agent's terminal on the whole screen."""
    agents = [dict(agent, interactive=agent['id'] == 'audit') for agent in W.AGENTS]
    w = W.World(agents=agents, preview_fps=20)
    try:
        bring_up(w, (cols, rows - 2))
        config = w.root / 'compact.toml'
        config.write_text(w.config.read_text().replace('mode = "never"', 'mode = "auto"'))
        w.open_chooser(cols, rows, config=config)
        w.wait_for(lambda: 'infra' in w.screen() and 'History' in w.screen(), 'compact chooser did not render')
        time.sleep(3)
        for _ in range(8):
            if selected(w, 'infra'):
                break
            w.key('Down', pause=.4)
        assert selected(w, 'infra'), w.screen()
        w.key('Enter', pause=0)
        w.wait_for(lambda: '· agents' in w.screen() and 'Left' in w.screen(), 'the project did not open')
        select_agent(w, 'Nightly dependency audit')
        settle(w)
        typing = lambda: 'Audit finished' in w.screen() and 'Opus 4.5' in w.screen()
        with Recorder(w) as rec:
            time.sleep(1.4)
            w.key('S-Enter', pause=0)
            w.wait_for(typing, 'terminal input did not start')
            time.sleep(1.2)
            for ch in PROMPT:
                w.tmux('send-keys', '-l', '-t', w.chooser, ch, server=w.outer)
                time.sleep(.07 if ch != ' ' else .11)
            w.wait_for(lambda: PROMPT[:20] in w.screen(), 'the typed text did not reach the pane')
            time.sleep(.9)
            poster = time.monotonic() - rec.start - .3
            w.key('Enter', pause=0)
            w.wait_for(lambda: 'Working' in w.screen(), 'the agent did not take the prompt')
            time.sleep(2.0)
            w.key('M-q', pause=0)
            w.wait_for(lambda: 'History' in w.screen(), 'terminal input did not end')
            time.sleep(1.6)
        clip(slug, rec, cols, rows,
             'The chooser\'s compact layout with an idle agent selected; Shift+Enter shows its terminal on the whole '
             'screen, a prompt is typed into its prompt box and sent, and the chooser returns with the agent working',
             poster, pad=24)
        w.close_chooser()
    finally:
        w.close()


def tab_labels(slug='tab-labels', cols=CLIP_COLS, rows=16, names=('auth', 'rate', 'prs'), width=30, logs=True, pad=CLIP_PAD):
    by_id = {agent['id']: dict(agent) for agent in W.AGENTS}
    agents = [by_id[name] for name in names]
    for agent in agents:
        agent.pop('by', None)
    agents[1].update(state='running', question=False, detail='', screen='rate-working', ago=64)
    w = W.World(agents=agents, host_config=f'tab_labels = true\ntab_label_width = {width}')
    try:
        w.fake_claude_bin()
        w.start_server(status=True)
        for option, value in (('base-index', '1'), ('status-position', 'bottom'), ('status-style', 'bg=#181825,fg=#a6adc8'),
                              ('status-left', ' '), ('status-right', ''), ('status-right-length', '0'), ('status-interval', '1'),
                              ('window-status-format', TAB_FORMAT), ('window-status-current-format', TAB_FORMAT),
                              ('window-status-current-style', 'bg=#313244,bold'), ('window-status-separator', '   ')):
            w.tmux('set-option', '-g', option, value)
        w.add_agents(size=(cols, rows - 1))
        if logs:
            pane = w.tmux('new-window', '-d', '-t', 'atlas-api:', '-n', 'logs', '-P', '-F', '#{pane_id}', 'sleep', '3600')
            w.tmux('resize-window', '-t', pane, '-x', str(cols), '-y', str(rows - 1))
        w.start_worker()
        w.tmux('select-window', '-t', w.panes['auth'])
        w.attach_view('atlas-api', cols, rows)
        bar = lambda: w.screen().rstrip('\n').split('\n')[-1]
        titles = [by_id[name]['title'] for name in names] + (['logs'] if logs else [])
        w.wait_for(lambda: all(title in bar() for title in titles), 'labels did not render')
        time.sleep(3)
        settle(w, quiet=2)
        override = Path(str(w.root / 'specs/rate.json') + '.state')
        before = bar()
        with Recorder(w) as rec:
            time.sleep(2.2)
            override.write_text(json.dumps(dict(state='input', question=True, screen='rate',
                                                detail='Where should the limiter keep its counters?')))
            w.wait_for(lambda: bar() != before, 'the label did not change')
            asking = bar()
            time.sleep(3.6)
            poster = time.monotonic() - rec.start - 1
            override.write_text(json.dumps(dict(state='running', question=False, screen='rate-working', detail='')))
            w.wait_for(lambda: bar() != asking, 'the label did not change back')
            time.sleep(2.4)
        clip(slug, rec, cols, rows,
             'A tmux window with a Claude Code agent running and, in the status bar, a tab per agent labelled with its '
             'provider, state and title; the second tab\'s state changes from working to waiting for an answer, then back',
             poster, pad=pad)
    finally:
        w.close()


def restore(cols=CLIP_COLS, rows=34):
    w = W.World(relay=True, extra_config=KEYS, preview_fps=10)
    try:
        bring_up(w, (cols, rows), ended=True)
        w.wait_for(lambda: 'M-d' in w.tmux('list-keys', '-T', 'root'), 'the history key was not bound')
        w.attach_view('hub', cols, rows)
        w.wait_for(lambda: 'Get today' in w.screen(), 'the Master pane did not show')
        time.sleep(4)
        popup = lambda: 'Vendetta' in w.screen() and 'Activity history' in w.screen()
        with Recorder(w) as rec:
            time.sleep(1.3)
            w.key('M-d', pause=0)
            w.wait_for(popup, 'history did not open')
            time.sleep(1.8)
            w.key('End', pause=0)
            w.wait_for(lambda: selected(w, 'Bump base images'), 'the ended conversation was not selected')
            time.sleep(1.9)
            poster = time.monotonic() - rec.start - .5
            w.key('Enter', pause=0)
            w.wait_for(lambda: not popup() and 'Bump the base images' in w.screen(), 'the conversation was not restored',
                       timeout=30)
            time.sleep(2.6)
        clip('restore', rec, cols, rows,
             'A terminal showing one agent; the chooser opens on its activity history, the selection moves to an ended '
             'Codex conversation, and Enter reopens that conversation in a new pane of its project',
             poster)
    finally:
        w.close()


# For the films: the rate limiting agent works, asks, and works on after its answer.
ASKING = dict(state='input', question=True, screen='rate-n', detail='Where should the limiter keep its counters?')
ANSWERED = dict(state='running', question=False, screen='rate-n-answered', detail='')


def rate_working():
    agents = [dict(agent) for agent in W.AGENTS]
    next(agent for agent in agents if agent['id'] == 'rate').update(state='running', question=False, detail='',
                                                                    screen='rate-n-working', ago=64)
    return agents


def ask_and_answer(w, rec, changed, asking=4.5, after=4.5):
    """Has the agent ask, then be answered, while `rec` records. Returns when each showed."""
    override = Path(str(w.root / 'specs/rate.json') + '.state')
    time.sleep(2.5)
    before = changed()
    override.write_text(json.dumps(ASKING))
    w.wait_for(lambda: changed() != before, 'the question did not show')
    asked = time.monotonic() - rec.start
    time.sleep(asking)
    before = changed()
    override.write_text(json.dumps(ANSWERED))
    w.wait_for(lambda: changed() != before, 'the answer did not show')
    answered = time.monotonic() - rec.start
    time.sleep(after)
    return dict(asked=asked, answered=answered)


def chooser_question(cols=46, rows=16):
    w = W.World(agents=rate_working())
    try:
        bring_up(w, (48, 24))
        config = w.root / 'compact.toml'
        config.write_text(w.config.read_text().replace('mode = "never"', 'mode = "auto"'))
        w.open_chooser(cols, rows, config=config)
        w.wait_for(lambda: 'atlas-api' in w.screen() and 'History' in w.screen(), 'compact chooser did not render')
        time.sleep(4)
        settle(w)
        row = lambda: [line for line in w.screen().split('\n') if 'Add rate limiting' in line or 'atlas-api ' in line]
        with Recorder(w) as rec:
            marks = ask_and_answer(w, rec, row)
        clip('chooser-question', rec, cols, rows,
             'The chooser\'s compact layout: four projects with state counts above the list of eight agents; the agent '
             'adding rate limiting changes from working to asking a question, and back to working once it is answered',
             marks['asked'] + 1, pad=24, marks=marks, scale=4)
        w.close_chooser()
    finally:
        w.close()


def agent_question(cols=48, rows=25):
    """The asking agent's own pane, as its terminal shows it."""
    agents = [agent for agent in rate_working() if agent['id'] == 'rate']
    w = W.World(agents=agents)
    try:
        w.fake_claude_bin()
        w.start_server()
        w.add_agents(size=(cols, rows))
        w.attach_view('atlas-api', cols, rows)
        w.wait_for(lambda: 'Reading the deploy config' in w.screen(), 'the agent did not draw')
        settle(w)
        with Recorder(w) as rec:
            marks = ask_and_answer(w, rec, w.screen)
        clip('agent-question', rec, cols, rows,
             'An agent in its own terminal pane: it reads a deploy file, asks where the limiter should keep its '
             'counters with three options, and once Redis is answered it writes the limiter',
             marks['asked'] + 1, pad=24, marks=marks, scale=4)
    finally:
        w.close()


def chooser_screen(slug, keys, alt, cols=118, rows=36):
    """The chooser after `keys`: one of its screens, settled."""
    w = W.World(relay=True)
    try:
        bring_up(w, (80, 39), ended=True, schedules=True)
        w.open_chooser(cols, rows)
        w.wait_for(lambda: 'atlas-api' in w.screen(), 'chooser did not render')
        settle(w)
        for key in keys:
            w.key(key, pause=.8)
        still(slug, w.settled_capture(quiet=1.2), cols, rows, alt)
        w.close_chooser()
    finally:
        w.close()


SCREENS = {
    'chooser-help': (['?'], 'The chooser\'s key help: every key it takes, by where it works'),
}


def people_add(slug, person, called, cols=106, rows=48):
    """`vendetta people add`, run for real against the test's stand-ins for systemctl and tailscale."""
    sys.path.insert(0, str(W.REPO / 'tests'))
    import people_cli
    W.SCRATCH.mkdir(parents=True, exist_ok=True)
    scratch = tempfile.TemporaryDirectory(prefix='people-', dir=W.SCRATCH)
    fixture = people_cli.Fixture(Path(scratch.name), W.BINARY.resolve())
    try:
        typed = f'vendetta people add {person} --display-name {called}'
        said = fixture.run('add', person, '--display-name', called, '--tailnet-host', 'desk.example.ts.net').stdout
        said = said.replace(str(fixture.xdg_config), '~/.config').replace(str(fixture.state), '~/.local/state')
        # The Tailscale plugin serves the address; the stand-ins have none, which `add` notes.
        lines = [line for line in said.rstrip().split('\n') if not line.startswith('Nothing serves their endpoint')]
        wrapped = []
        for line in lines:
            while '\x1b' not in line and len(line) > cols:
                wrapped.append(line[:cols])
                line = line[cols:]
            wrapped.append(line)
        text = '\n'.join([f'\x1b[32m~\x1b[0m $ {typed}', *wrapped])
        still(slug, text, cols, max(rows, text.count('\n') + 1),
              f'vendetta people add {person} in a terminal: each step it takes, the QR code and pairing code {called} '
              f'scans in the app, and the address where {called}\'s Vendetta is ready')
    finally:
        fixture.close()
        scratch.cleanup()


ASSETS = {'still-chooser': still_chooser, 'still-chooser-full': lambda: still_chooser('still-chooser-full', 172, 46),
          'screen-terminal': screen_terminal,
          'screen-terminal-full': lambda: screen_terminal('screen-terminal-full', 140, 22),
          'still-agent-terminal': still_agent_terminal, 'chooser-jump': chooser_jump,
          'chooser-compact': chooser_compact, 'chooser-preview': chooser_preview, 'tab-labels': tab_labels,
          'still-agent-terminal-phone': lambda: still_agent_terminal('still-agent-terminal-phone', 50, 30),
          'tab-labels-phone': lambda: tab_labels('tab-labels-phone', 54, 20, ('auth', 'rate'), 24, False, 24),
          'chooser-preview-phone': lambda: chooser_typing(),
          'people-add': lambda: people_add('people-add', 'tom', 'Tom'),
          'people-add-family': lambda: people_add('people-add-family', 'ani', 'Ani'),
          'restore': restore, 'chooser-question': chooser_question, 'agent-question': agent_question,
          **{slug: (lambda slug=slug: chooser_screen(slug, *SCREENS[slug])) for slug in SCREENS}}


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--only', default=','.join(ASSETS), help='slugs to make, comma separated')
    args = parser.parse_args()
    for slug in args.only.split(','):
        ASSETS[slug]()


if __name__ == '__main__':
    main()
