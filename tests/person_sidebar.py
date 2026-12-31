#!/usr/bin/env python3
"""A new person's sidebar, end to end: what their own browser draws.

After cargo build --profile itest --locked, tests/fixtures/sandbox_build.py, and
`bun install` in web/:
    python3 tests/person_sidebar.py [--keep]
`--frame` only reads the list the app's own test built (web/mock/fixtures/person-sidebar.json)
as this test reads a real one: no build, no container.
The admin, an owned worker on rootless Podman with a sandbox project (`atlas`) whose
Claude talks to a synthetic loopback model through its proxy, and a person added by
the real `vendetta people add` (tests/people.py) with their Chats sandbox and Master.
The admin shares `atlas` with them. In the real web app, built and served at an
address of its own (tests/person_sidebar_browser.mjs, one browser profile
throughout), its list switched from By state, a new browser's, to By project with every
project open, "+" starts an agent in the shared project and one in a sandbox project
of their own. Then their units restart; their project's container loses its
process, which Podman 5 brings back and Podman 4 leaves stopped; and stopped,
`vendetta people update` brings it back.

Checked each time, in the list their app endpoint sends and in the rendered
sidebar: one Chats, first, holding no row; the Master above the sections, once; the
shared project, marked with its sharer, holding its agent; their own project holding
its agent; nothing else: no `chats-N`, no unshared group of the shared project's
name, no row of a chat that is not theirs, twice, or a start that failed.
Everything it creates is removed by exact name; nothing is pruned.
"""
import argparse
import contextlib
import functools
import http.server
import json
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
import people as people_fixture  # noqa: E402
from app_transport import Client  # noqa: E402
from sandboxes import BINARY, RELAY, ROOT, Owner, proxy_fixture, run, wait  # noqa: E402

RUNTIME = 'podman'
BROWSER = Path(__file__).resolve().parent / 'person_sidebar_browser.mjs'
SHOTS = os.environ.get('VENDETTA_TEST_SHOTS')


def snapshot(port, token):
    """The person's app as a device that just connected reads it."""
    client = Client(port)
    try:
        client.send({'type': 'hello', 'token': token})
        return client.until(lambda f: f['type'] == 'snapshot', 'a snapshot', timeout=30)
    finally:
        client.leave()


def title(name, sharer=None):
    """A project's title in the list: another person's says whose it is."""
    return f'{name} · {sharer}' if sharer else name


def group_of(frame, wanted):
    """The group the list's section titled `wanted` is of, as listed now, or None: an own
    project's first chat makes its group, in place of the empty project's row."""
    return next((s['id'] for s in frame['list']['sections'] if s['title'] == wanted), None)


def chats_in(frame, wanted):
    """The chats of the project titled `wanted`, the Master's aside."""
    group = group_of(frame, wanted)
    return [t for t in frame['topics'] if group and t.get('group') == group and not t.get('master')]


def brief(frame, topic=None):
    """The list in a line, for a wait that timed out, and `topic` as it stands."""
    said = {s['title']: [r['topic'] for r in s['rows']] for s in frame['list']['sections']}
    chat = next((t for t in frame['topics'] if t['id'] == topic), None)
    return f'the list: {said}' + (f'; {topic}: ' + str(
        chat and {k: chat.get(k) for k in ('state', 'group', 'start')}) if topic else '')


def pair(plugin, env, port):
    pairing = wait(lambda: (lambda done: done.returncode == 0 and done.stdout)(
        run([str(plugin), 'pair'], env=env, check=False, timeout=20)), 'a pairing code', timeout=60)
    code = re.search(r'Pairing code: ([A-Z0-9-]+)', pairing).group(1)

    def paired():
        try:
            client = Client(port)
        except OSError:
            return None
        try:
            client.send({'type': 'pair', 'code': code, 'device_name': 'Sidebar test'})
            return client.until(lambda f: f['type'] == 'paired', 'paired', timeout=30)['token']
        finally:
            client.leave()
    return wait(paired, 'the person\'s app endpoint', timeout=120)


# A cold sandbox start at the sharer's, its harness's first turn included.
START_S = int(os.environ.get('VENDETTA_TEST_PERSON_SIDEBAR_START_MS', '300000')) / 1000

@contextlib.contextmanager
def served(folder, port):
    """The files of `folder` at http://127.0.0.1:`port`."""
    class Files(http.server.SimpleHTTPRequestHandler):
        def log_message(self, *_):
            pass
    with http.server.ThreadingHTTPServer(('127.0.0.1', port), functools.partial(Files, directory=str(folder))) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        yield
        server.shutdown()


def browser(url, token, profile, *args, timeout=180):
    done = subprocess.run(['node', str(BROWSER), *url, token, str(profile), *args], capture_output=True,
                          text=True, timeout=timeout)
    assert done.returncode == 0, f'the browser: {args}\n{done.stdout[-3000:]}\n{done.stderr[-3000:]}'
    return json.loads(done.stdout.strip().splitlines()[-1])


def listed(frame, shared, own):
    """What is wrong with the list the snapshot carries, or None: `shared` and `own`
    are each `(title, topic)`."""
    topics = {t['id']: t for t in frame['topics']}
    groups = {g['id']: g for g in frame['groups']}
    plan = frame['list']
    master = plan.get('master')
    if not master or not topics.get(master, {}).get('master'):
        return f'no Master above the sections: {plan.get("master")}'
    sections = plan['sections']
    titles = [s['title'] for s in sections]
    if not sections or titles[0] != 'Chats' or sections[0]['rows']:
        return f'Chats is not first and empty: {sections[:1]}'
    if any(re.fullmatch(r'chats(-\d+)?', t, re.I) for t in titles[1:]):
        return f'another Chats: {titles}'
    rows = [r['topic'] for s in sections for r in s['rows']]
    if len(rows) != len(set(rows)) or set(rows) - topics.keys():
        return f'a row twice or of no chat: {rows}'
    if any(topics[t].get('master') for t in rows):
        return f'a Master in a section: {rows}'
    if any((topics[t].get('start') or {}).get('phase') == 'failed' for t in rows):
        return f'a failed start listed: {rows}'
    for (name, topic), is_shared in ((shared, True), (own, False)):
        found = [s for s in sections if s['title'] == name
                 and bool((groups.get(s['id']) or {}).get('shared_by')) == is_shared]
        if len(found) != 1 or [r['topic'] for r in found[0]['rows']] != [topic]:
            return f'{name} (shared {is_shared}) does not hold just {topic}: {sections}'
    # Such as one of their own by the shared project's plain name.
    if len(sections) != 3:
        return f'other sections: {titles}'
    return None


def check_frame():
    """The reading above, on the frame plugins/app's person_sidebar test built: three failed
    starts in a shared project. One made ready, beside a project of their own, is right; a
    second project by the shared one's plain name is not."""
    frame = json.loads((ROOT / 'web/mock/fixtures/person-sidebar.json').read_text())
    group = next(g for g in frame['groups'] if g.get('shared_by'))
    shared = title(group['name'], group['shared_by'])
    starts = chats_in(frame, shared)
    assert len(starts) == 3, brief(frame)
    ready, mine = starts[0], {**starts[0], 'id': 'mine', 'group': 'g-mine'}
    for chat in (ready, mine):
        chat.update(state='idle', start=None)
    frame['topics'] = [t for t in frame['topics'] if t not in starts[1:]] + [mine]
    frame['groups'].append({'id': 'g-mine', 'name': 'demo'})
    sections = frame['list']['sections']
    section = next(s for s in sections if s['title'] == shared)
    section['rows'] = [{'topic': ready['id']}]
    sections.append({'id': 'g-mine', 'title': 'demo', 'rows': [{'topic': 'mine'}]})
    expected = (shared, ready['id']), ('demo', 'mine')
    assert listed(frame, *expected) is None, listed(frame, *expected)
    sections.append({'id': f'project:{group["name"]}', 'title': group['name'], 'rows': []})
    assert listed(frame, *expected).startswith('other sections'), listed(frame, *expected)
    print('PASS the app\'s own frame reads as this test reads one')


def drawn(view, shared, own):
    """What is wrong with the rendered sidebar, or None."""
    labels = [s['label'] for s in view['sections']]
    if len(view['master']) != 1 or not view['master'][0]['text'].startswith('Master'):
        return f'not one Master on top: {view["master"]}'
    if labels != ['Chats', *labels[1:]] or sorted(labels[1:]) != sorted([shared[0], own[0]]):
        return f'sections: {labels}'
    by = {s['label']: [r['topic'] for r in s['rows']] for s in view['sections']}
    if by['Chats'] or by[shared[0]] != [shared[1]] or by[own[0]] != [own[1]]:
        return f'rows: {by}'
    if any('start' in r['text'].lower() and 'didn' in r['text'].lower()
           for s in view['sections'] for r in s['rows']):
        return f'a failed start drawn: {view["sections"]}'
    return None


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--keep', action='store_true', help='keep the scratch folder')
    parser.add_argument('--frame', action='store_true', help='only read the app\'s own fixture')
    options = parser.parse_args()
    if options.frame:
        return check_frame()
    plugin = BINARY.parent / 'vendetta-app'
    assert BINARY.is_file() and plugin.is_file(), 'Build the test binaries first, then tests/fixtures/sandbox_build.py'
    assert shutil.which(RUNTIME) and shutil.which('node'), 'Podman and Node are needed'
    assert (ROOT / 'web/node_modules/.bin/vite').exists(), 'Install web/\'s dependencies first'
    pid = os.getpid()
    person = f's{pid % 100000}'
    prefix = f'vendetta-test-{pid}-'
    shared_name, own_name = 'atlas', 'demo'
    admin_box = prefix + shared_name
    boxes = [admin_box, *(f'vendetta.{person}.{name}' for name in ('chats', own_name))]
    scratch = Path(tempfile.mkdtemp(prefix='ps-', dir=os.environ.get('VENDETTA_TEST_TMP', '/tmp')))
    env = dict(os.environ)
    for variable in ('TMUX', 'TMUX_PANE', 'VENDETTA_CONTROL_SOCKET', 'VENDETTA_CONFIG'):
        env.pop(variable, None)
    runtime_dir = people_fixture.short_runtime('mxps-')
    env.update(VENDETTA_TEST_LINK_SILENCE_MS='12000', VENDETTA_TEST_PROJECT_READ_MS='2000',
               VENDETTA_TEST_PEER_RELOAD_MS='250')
    home = scratch
    env.update(XDG_STATE_HOME=str(home / 'state'), XDG_CONFIG_HOME=str(home / 'config'),
               XDG_RUNTIME_DIR=str(runtime_dir), GIT_CONFIG_GLOBAL=str(scratch / 'global.gitconfig'))
    (home / 'state/vendetta').mkdir(parents=True, mode=0o700)
    (home / 'state').chmod(0o700)
    # `[instances] display_name` is read from the default config path.
    config = home / 'config/vendetta/config.toml'
    config.parent.mkdir(parents=True)
    env['VENDETTA_CONFIG'] = str(config)
    tmux = runtime_dir / 'tmux.sock'
    relay_socket = runtime_dir / 'relay.sock'
    (scratch / 'relay.py').write_text(RELAY)
    model, proxy_table = proxy_fixture(scratch)
    web_port = people_fixture.free_port()
    config.write_text(owned_worker.tmux_table(tmux) + proxy_table + f'''
[sandboxes]
runtime = "{RUNTIME}"
image = "{prefix}sandbox"
registry = ""
prefix = "{prefix}"
memory = "1g"

[people]
memory = "1g"
sandboxes = 1

[instances]
display_name = "Georgi"

[plugins.app]
listen = "127.0.0.1:{people_fixture.free_port()}"
public_url = "wss://test.ts.net:8743/v1"
web_address = "http://127.0.0.1:{web_port}"

[plugins.relay]
command = ["{sys.executable}", "{scratch / 'relay.py'}"]
listen = "{relay_socket}"
''')
    repo = scratch / shared_name
    owned_worker.sandbox_projects(env, {shared_name: repo})
    cli = [str(BINARY), '--config', str(config)]
    tags = []
    stack = contextlib.ExitStack()
    people = people_fixture.People(scratch, BINARY, env, config)
    try:
        # The web app, whose address the person's endpoint takes from the admin's config.
        run(['bun', 'run', 'build'], cwd=ROOT / 'web', timeout=900)
        stack.enter_context(served(ROOT / 'web/dist', web_port))
        run(['git', 'init', '-q', '-b', 'main', str(repo)])
        run(['git', '-C', str(repo), '-c', 'user.name=o', '-c', 'user.email=o@x', 'commit', '-q',
             '--allow-empty', '-m', 'init'])
        run([*cli, 'sandbox', 'image', 'build'], env=env, timeout=1800)
        tags.append(json.loads((home / 'state/vendetta/sandboxes/image.json').read_text())['tag'])
        run([*cli, 'sandbox', 'create', shared_name], env=env, timeout=600)
        run(['tmux', '-S', str(tmux), '-f', '/dev/null', 'new-session', '-d', '-s', shared_name,
             '-x', '160', '-y', '45', '-c', str(scratch)], env=env)
        stack.enter_context(owned_worker.worker(BINARY, tmux, config, env, scratch / 'worker.log'))
        stack.callback(people.stop)
        owner = Owner(relay_socket)

        people.add(person, 'Sam')
        tags.append(json.loads((home / 'state/vendetta/people/image.json').read_text())['tag'])
        port = people.app_port(person)
        token = pair(plugin, people.env_of(person), port)
        url = (f'http://127.0.0.1:{web_port}/', f'ws://127.0.0.1:{port}/v1')
        profile = scratch / 'browser'
        control = owned_worker.Control(people.env_of(person))
        wait(lambda: any(a.get('master') for a in control.call('list_agents')['agents']),
             'their Master', timeout=300)
        control.close()
        print('PASS a new person with their Chats sandbox and Master, the web app at its own address')

        admin = owned_worker.Control(env)
        shared = admin.call('share', {'project': shared_name, 'person': person}, timeout=120)
        admin.close()
        assert shared.get('share', {}).get('project') == shared_name, shared
        group = wait(lambda: next((g for g in snapshot(port, token)['groups']
                                   if g['name'] == shared_name and g.get('shared_by')), None),
                     'the shared group at theirs', timeout=120, every=2)
        shared_title = title(shared_name, group['shared_by'])
        run([str(BINARY), 'person', person, 'sandbox', 'project', 'add', own_name, '--new'],
            env=env, timeout=900)
        wait(lambda: any(s['title'] == own_name for s in snapshot(port, token)['list']['sections']),
             'their own project listed', timeout=120, every=2)

        started = {}
        for project in (shared_title, own_name):
            clicked = browser(url, token, profile, 'start', project, f'hello from {project}')
            topic, asked = clicked['topic'], clicked.pop('frames')
            try:
                started[project] = wait(
                    lambda: next((t['id'] for t in chats_in(snapshot(port, token), project)), None),
                    lambda: f'the chat "+" started in {project}: {clicked}; {brief(snapshot(port, token), topic)}',
                    timeout=START_S, every=2)
            except AssertionError:
                print('--- what the browser asked and was told', *asked, sep='\n')
                raise
            assert topic in (None, started[project]), (clicked, started)

        def ready():
            frame = snapshot(port, token)
            topics = {t['id']: t for t in frame['topics']}
            return all(t in topics and not topics[t].get('start') and topics[t]['state'] != 'exited'
                       for t in started.values()) and frame
        wait(ready, lambda: 'both agents ready: ' + str([
            {k: t.get(k) for k in ('id', 'group', 'state', 'start', 'provider', 'sandbox')}
            for t in snapshot(port, token)['topics'] if t['id'] in started.values()]),
             timeout=START_S, every=2)
        print(f'PASS "+" started an agent in the shared project and one in their own: {started}')

        def checked(phase):
            expected = tuple(started.items())
            last = {}

            def right():
                last['list'] = listed(snapshot(port, token), *expected)
                return last['list'] is None
            try:
                wait(right, f'{phase}: the list', timeout=180, every=2)
            except AssertionError as error:
                raise AssertionError(f'{phase}: {last["list"]}') from error
            shot = Path(SHOTS or scratch) / f'person-sidebar-{phase}.png'
            for _ in range(20):
                view = browser(url, token, profile, 'read', str(shot))
                last['drawn'] = drawn(view, *expected)
                if last['drawn'] is None:
                    break
                time.sleep(3)
            assert last['drawn'] is None, f'{phase}: {last["drawn"]}'
            print(f'PASS {phase}: one Chats with the Master on top, the shared project with its agent, '
                  f'their own with its, nothing else, in the list and drawn ({shot})')
        checked('started')

        people.restart(person)
        people.wait_app(person)
        checked('restarted')

        box = f'vendetta.{person}.{own_name}'
        state = lambda: run([RUNTIME, 'inspect', '--format', '{{.State.Running}} {{.State.Pid}}', box]).stdout.split()
        process = int(state()[1])
        assert process > 0, process
        os.kill(process, signal.SIGKILL)
        version = run([RUNTIME, 'version', '--format', '{{.Client.Version}}']).stdout.strip()
        if int(version.split('.')[0]) >= 5:
            # A sandbox's process dying is brought back by its runtime (--restart=always).
            wait(lambda: state()[0] == 'true' and int(state()[1]) not in (0, process),
                 lambda: f'their container back after its process died: {state()}', timeout=60)
        else:
            # Podman 4 wedges a container its restart policy brings back: there it reads stopped.
            wait(lambda: state()[0] == 'false',
                 lambda: f'their container stopped after its process died on Podman {version}: {state()}',
                 timeout=60)
        # One stopped is brought back by `people update`.
        run([RUNTIME, 'stop', '--time', '0', box])
        assert state()[0] == 'false', state()
        people.people('update', '--', person)
        people.wait_running(person, timeout=120)
        people.wait_app(person)
        checked('updated')
        print('person sidebar test passed')
    except BaseException:
        # The admin's agents and what their terminals show, for a start that never took input.
        agents = run([*cli, 'agent', 'list'], env=env, check=False, timeout=60)
        print('--- admin agents', agents.stdout[-3000:], agents.stderr[-500:], sep='\n')
        for key in re.findall(r'"process_key": "([^"]+)"', agents.stdout or '')[:4]:
            screen = run([*cli, 'agent', 'read', key, '--lines', '40'], env=env, check=False, timeout=60)
            print(f'--- {key}', screen.stdout[-3000:], screen.stderr[-500:], sep='\n')
        log = scratch / 'worker.log'
        if log.exists():
            print('--- admin.log', log.read_text(errors='replace')[-5000:], sep='\n')
        # Not this test's own reads of the list, two lines each.
        said = [line for line in people.log(person).splitlines()
                  if not re.search(r'app connection \d+ of device \S+ (opened|ended after 0s: closed)$', line)]
        print('--- their worker', '\n'.join(said)[-5000:], sep='\n')
        raise
    finally:
        stack.close()
        model.terminate()
        model.wait()
        for box in boxes:
            run([RUNTIME, 'rm', '--force', box], check=False)
            for kind in ('claude', 'state', 'tools'):
                run([RUNTIME, 'volume', 'rm', f'{box}-{kind}'], check=False)
        # Only the tags this test built: never a base image others share.
        for tag in tags:
            if f'/{prefix}sandbox:' in tag:
                run([RUNTIME, 'image', 'rm', tag], check=False)
        run(['tmux', '-S', str(tmux), 'kill-server'], check=False)
        shutil.rmtree(runtime_dir, ignore_errors=True)
        if not options.keep:
            shutil.rmtree(scratch, ignore_errors=True)
        left = run([RUNTIME, 'ps', '-a', '--format', '{{.Names}}'], check=False).stdout.split()
        assert not [n for n in left if n in boxes], f'left behind: {left}'


if __name__ == '__main__':
    main()
