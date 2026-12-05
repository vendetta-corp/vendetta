#!/usr/bin/env python3
"""Run the pages skill's starter template in headless Chrome against a stub of
the app's page API, and check it with `vendetta page check`.

After cargo build --profile itest --locked:
    python3 tests/page_template.py
Uses isolated state and a throwaway browser profile; the page has no network.
The template loads its saved state, saves each change, sends a summary from a
tap, and degrades to a notice outside the app.
"""
import argparse
import html
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
from fixtures import build  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
SKILL = ROOT / 'integrations/skills/vendetta-pages/SKILL.md'

# The app's API as the page sees it, recording what the page does.
STUB = '''<script>
window.__log = [];
window.addEventListener('error', (event) => __log.push(['error', String(event.message)]));
window.addEventListener('unhandledrejection', (event) => __log.push(['error', String(event.reason)]));
window.vendetta = {
  state: {
    load: async () => (__log.push(['load']), {sets: {'0-0': {kg: '100', reps: '5', done: true}}}),
    save: async (value) => { __log.push(['save', JSON.parse(JSON.stringify(value))]); },
  },
  send: async (text) => { __log.push(['send', text]); },
};
</script>'''

# The owner's taps, then what the page did.
EXERCISE = '''<script>
window.addEventListener('load', () => setTimeout(async () => {
  const wait = (ms) => new Promise((done) => setTimeout(done, ms));
  const row = document.querySelector('[data-key="0-1"]');
  const kg = row.querySelector('[data-field="kg"]');
  kg.value = '102.5';
  kg.dispatchEvent(new Event('input', {bubbles: true}));
  await wait(50);
  document.querySelector('[data-key="0-1"] button.done').click();
  await wait(600);
  document.getElementById('send').click();
  await wait(300);
  const result = document.createElement('pre');
  result.id = 'result';
  result.textContent = JSON.stringify({
    log: window.__log || [],
    status: document.getElementById('status').textContent,
    offline: !document.getElementById('offline').hidden,
    done: [...document.querySelectorAll('.row.is-done')].map((row) => row.dataset.key),
    weight: document.querySelector('[data-key="0-1"] [data-field="kg"]').value,
  });
  document.body.append(result);
}, 100));
</script>'''


def template():
    skill = SKILL.read_text()
    starter = skill[skill.index('## Starter'):]
    return re.search(r'```html\n(.*?)\n```', starter, re.S).group(1)


def run(chrome, page, profile):
    dom = subprocess.run([chrome, '--headless=new', '--disable-gpu', f'--user-data-dir={profile}',
                          '--no-first-run', '--virtual-time-budget=10000', '--dump-dom', page.as_uri()],
                         capture_output=True, text=True, timeout=60, check=True,
                         # No session bus: Chrome would move itself into a systemd scope of its own,
                         # out of tests/slot's slice.
                         env={**os.environ, 'DBUS_SESSION_BUS_ADDRESS': 'disabled:'}).stdout
    found = re.search(r'<pre id="result">(.*?)</pre>', dom, re.S)
    assert found, dom[-2000:]
    return json.loads(html.unescape(found.group(1)))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=build.BIN / 'vendetta')
    parser.add_argument('--chrome', default=shutil.which('google-chrome-stable') or shutil.which('google-chrome')
                        or shutil.which('chromium'))
    args = parser.parse_args()
    assert args.chrome, 'Install Chrome or Chromium, or pass --chrome'
    starter = template()
    with tempfile.TemporaryDirectory(prefix='vt-pt-') as temporary:
        root = Path(temporary)
        env = dict(os.environ)
        for variable in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME'):
            (root / variable.lower()).mkdir(mode=0o700)
            env[variable] = str(root / variable.lower())
        env.pop('VENDETTA_CONFIG', None)
        pages = root / 'xdg_state_home/vendetta/pages'
        pages.mkdir(parents=True)
        page = pages / '2026-10-31-template.html'
        page.write_text(starter)
        checked = subprocess.run([str(args.binary), 'page', 'check', str(page)], env=env,
                                 capture_output=True, text=True, timeout=20)
        assert checked.returncode == 0 and checked.stdout.startswith('ok: link the page as file://'), checked
        print('PASS the starter template passes vendetta page check')

        inside = root / 'inside.html'
        inside.write_text(starter.replace('<head>', '<head>' + STUB, 1).replace('</body>', EXERCISE + '</body>', 1))
        result = run(args.chrome, inside, root / 'profile')
        log = result['log']
        assert not [entry for entry in log if entry[0] == 'error'], log
        assert log[0] == ['load'], log
        assert result['done'] == ['0-0', '0-1'], result
        assert result['weight'] == '102.5', result
        saves = [entry[1] for entry in log if entry[0] == 'save']
        assert saves and saves[-1]['sets']['0-1'] == {'kg': '102.5', 'reps': '5', 'done': True}, saves
        assert saves[-1]['sets']['0-0']['done'] is True, saves
        sends = [entry[1] for entry in log if entry[0] == 'send']
        assert sends == ['Logged:\nSquat: 100x5, 102.5x5'], sends
        assert result['status'] == 'Sent' and not result['offline'], result
        print('PASS the template loads its state, saves each change, and sends a summary')

        outside = root / 'outside.html'
        outside.write_text(starter.replace('</body>', EXERCISE + '</body>', 1))
        result = run(args.chrome, outside, root / 'profile')
        assert not result['log'] and result['offline'], result
        assert result['done'] == ['0-1'] and result['status'] == '1 set logged', result
        print('PASS outside the app the template still works and says sending and saving need the app')


if __name__ == '__main__':
    main()
