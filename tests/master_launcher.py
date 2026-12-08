#!/usr/bin/env python3
"""Master reboot selection uses exact saved identities, never deleted sessions."""
import importlib.machinery
import fcntl
import http.server
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import tempfile
import threading
import unittest
from unittest.mock import patch

loader = importlib.machinery.SourceFileLoader(
    'master_launcher', str(Path(__file__).resolve().parents[1] / 'plugins/harness-omp/integrations/master'))
spec = importlib.util.spec_from_loader(loader.name, loader)
launcher = importlib.util.module_from_spec(spec)
loader.exec_module(launcher)

hook_loader = importlib.machinery.SourceFileLoader(
    'master_autostart', str(Path(__file__).resolve().parents[1] / 'integrations/master-autostart'))
hook_spec = importlib.util.spec_from_loader(hook_loader.name, hook_loader)
autostart = importlib.util.module_from_spec(hook_spec)
hook_loader.exec_module(autostart)


class AutostartCoalescing(unittest.TestCase):
    def test_overlapping_hook_does_not_launch_or_report_tmux_error(self):
        with tempfile.TemporaryDirectory(prefix='vt-a-') as temporary:
            home = Path(temporary)
            state = home / 'state/vendetta'
            state.mkdir(parents=True)
            socket = str(home / 'owned.sock')
            (home / 'config/vendetta').mkdir(parents=True)
            (home / 'config/vendetta/config.toml').write_text(
                f'[plugins.terminal-tmux]\nsocket = {json.dumps(socket)}\n')
            with (state / 'master-autostart.lock').open('a') as lock:
                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
                with patch.object(Path, 'home', return_value=home), \
                     patch.dict(os.environ, {'XDG_CONFIG_HOME': str(home / 'config'),
                                             'XDG_STATE_HOME': str(home / 'state')}), \
                     patch.object(autostart.sys, 'argv', ['vendetta-master-autostart', socket]), \
                     patch.object(autostart.subprocess, 'run', side_effect=AssertionError('Overlapping hook replayed startup')):
                    self.assertEqual(autostart.main(), 0)


class AuthBroker(unittest.TestCase):
    """The broker starts through the computer's service manager: systemd, or launchd on macOS."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix='vt-ab-')
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name)
        self.calls = []

    def run_as(self, system, loaded=True, healthy=True):
        def run(command, **_):
            self.calls.append(command)
            return subprocess.CompletedProcess(command, 0 if loaded or command[1] != 'print' else 113)
        server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Healthz if healthy else Refused)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.shutdown)
        with patch.object(launcher.subprocess, 'run', side_effect=run), \
             patch.object(launcher, 'BROKER', f'http://127.0.0.1:{server.server_port}'):
            launcher.start_auth_broker(self.home, system=system, ready_s=1)

    def test_linux_starts_the_systemd_unit(self):
        self.run_as('Linux')
        self.assertEqual(self.calls, [['systemctl', '--user', 'start', 'vendetta-auth-broker.service']])

    def test_macos_enables_loads_and_starts_the_launch_agent_then_waits_for_it(self):
        agents = self.home / 'Library/LaunchAgents'
        agents.mkdir(parents=True)
        (agents / 'dev.vendetta.auth-broker.plist').write_text('<plist/>')
        service = f'gui/{os.getuid()}/dev.vendetta.auth-broker'
        self.run_as('Darwin', loaded=False)
        self.assertEqual(self.calls, [
            ['launchctl', 'enable', service], ['launchctl', 'print', service],
            ['launchctl', 'bootstrap', f'gui/{os.getuid()}', str(agents / 'dev.vendetta.auth-broker.plist')],
            ['launchctl', 'kickstart', service]])
        self.calls.clear()
        self.run_as('Darwin')
        self.assertNotIn('bootstrap', [command[1] for command in self.calls])
        self.assertTrue(all(command[0] == 'launchctl' for command in self.calls))
        with self.assertRaises(OSError):
            self.run_as('Darwin', healthy=False)

    def test_macos_without_the_launch_agent_says_to_reinstall(self):
        with self.assertRaisesRegex(RuntimeError, 'install.sh'):
            self.run_as('Darwin')
        self.assertEqual(self.calls, [])


class Healthz(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200 if self.path == '/v1/healthz' else 404)
        self.end_headers()

    def log_message(self, *_):
        pass


class Refused(Healthz):
    def do_GET(self):
        self.send_response(503)
        self.end_headers()


class MasterSelection(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix='vt-ms-')
        self.addCleanup(self.tmp.cleanup)
        self.base = Path(self.tmp.name)
        self.agent = self.base / 'agent'
        self.sessions = self.agent / 'sessions' / 'workspace'
        self.sessions.mkdir(parents=True)
        self.state = self.base / 'notifications'
        self.state.mkdir()
        self.workspace = self.base / 'workspace'
        self.workspace.mkdir()

    def session(self, identity, modified, cwd=None):
        path = self.sessions / f'{identity}.jsonl'
        path.write_text(json.dumps({'type': 'title', 'title': 'Master'}) + '\n' +
                        json.dumps({'type': 'session', 'id': identity,
                                    'cwd': str(cwd or self.workspace)}) + '\n')
        os.utime(path, (modified, modified))
        return path

    def topic(self, identity, deleted=False):
        parts = ['omp', identity]
        return {'provider': 'omp', 'conversation_key': 'vendetta:conversation:v1/' +
                '/'.join(f'{len(part.encode())}:{part}' for part in parts),
                'deleted': deleted, 'superseded': False}

    def checkpoint(self, topics):
        (self.state / 'messaging-telegram-owned.json').write_text(
            json.dumps({'version': 1, 'topics': topics}))

    def selected(self):
        return launcher.session_arguments(self.agent, self.workspace, self.state)

    def test_reboot_skips_newer_deleted_master(self):
        saved = self.session('surviving', 100)
        self.session('deleted', 200)
        self.checkpoint([self.topic('surviving'), self.topic('deleted', deleted=True)])
        self.assertEqual(self.selected(), ['--resume', str(saved)])

    def test_existing_binding_beats_newer_unbound_session(self):
        saved = self.session('bound', 100)
        self.session('unbound', 200)
        self.checkpoint([self.topic('bound')])
        self.assertEqual(self.selected(), ['--resume', str(saved)])

    def test_all_deleted_starts_fresh_without_continue(self):
        self.session('deleted', 200)
        self.checkpoint([self.topic('deleted', deleted=True)])
        self.assertEqual(self.selected(), [])

    def test_workspace_is_exact(self):
        saved = self.session('local', 100)
        self.session('other-workspace', 300, self.base / 'other')
        self.assertEqual(self.selected(), ['--resume', str(saved)])

    def test_unconfigured_messaging_resumes_latest_local_session(self):
        self.session('older', 100)
        saved = self.session('newer', 200)
        self.assertEqual(self.selected(), ['--resume', str(saved)])

    def test_corrupt_checkpoint_does_not_resurrect_deleted_history(self):
        self.session('unknown', 100)
        (self.state / 'messaging-telegram-owned.json').write_text('{')
        with self.assertRaises(ValueError):
            self.selected()

    def test_title_without_session_header_is_not_resumable(self):
        (self.sessions / 'incomplete.jsonl').write_text('{"type":"title","title":"Master"}\n')
        self.assertEqual(self.selected(), [])

    def test_explicit_resume_ignores_newer_bound_conversation(self):
        exact = self.session('requested', 100)
        self.session('newer', 200)
        self.checkpoint([self.topic('newer')])
        self.assertEqual(
            launcher.session_arguments(self.agent, self.workspace, self.state, exact),
            ['--resume', str(exact)])

    def test_explicit_deleted_session_does_not_fall_back(self):
        deleted = self.session('deleted', 100)
        self.session('surviving', 200)
        self.checkpoint([self.topic('deleted', deleted=True)])
        with self.assertRaises(ValueError):
            launcher.session_arguments(self.agent, self.workspace, self.state, deleted)

    def test_explicit_wrong_workspace_does_not_fall_back(self):
        other = self.session('wrong-workspace', 100, self.base / 'other')
        self.session('local', 200)
        with self.assertRaises(ValueError):
            launcher.session_arguments(self.agent, self.workspace, self.state, other)

    def test_explicit_missing_session_does_not_start_fresh(self):
        with self.assertRaises(ValueError):
            launcher.session_arguments(
                self.agent, self.workspace, self.state, self.sessions / "missing.jsonl")


class MasterPrompt(unittest.TestCase):
    """omp's Master takes the Master prompt file as Claude's does."""

    def launch(self, *arguments, prompt=True):
        tmp = tempfile.TemporaryDirectory(prefix='vt-mp-')
        self.addCleanup(tmp.cleanup)
        home = Path(tmp.name)
        profile = home / '.omp/profiles/vendetta-master/agent'
        profile.mkdir(parents=True)
        (profile / 'config.yml').write_text('{}\n')
        config = home / 'config'
        own = config / 'vendetta/master-prompt.md'
        if prompt:
            own.parent.mkdir(parents=True)
            own.write_text('Owned master prompt.\n')
        launched = []

        class Child:
            def wait(self, timeout=None):
                return 0

            def poll(self):
                return 0

        def popen(command, env=None):
            launched.append(command)
            return Child()

        env = {'HOME': str(home), 'XDG_CONFIG_HOME': str(config), 'XDG_DATA_HOME': str(home / 'data'),
               'XDG_STATE_HOME': str(home / 'state'), 'PATH': os.environ.get('PATH', '')}
        with patch.dict(os.environ, env, clear=True), patch.object(launcher.Path, 'home', return_value=home), \
                patch.object(launcher, 'start_auth_broker'), patch.object(launcher.subprocess, 'Popen', popen), \
                patch.object(launcher.sys, 'argv', ['omp-master', *arguments]):
            code = launcher.main()
        return code, launched, own

    def test_appends_the_owner_s_master_prompt(self):
        code, launched, own = self.launch('--model', 'fixture')
        self.assertEqual(code, 0)
        command = launched[0]
        index = command.index('--append-system-prompt')
        self.assertEqual(command[index + 1], str(own))
        self.assertEqual(command[-2:], ['--model', 'fixture'])

    def test_prompt_file_names_another(self):
        other = Path(tempfile.mkdtemp(prefix='vt-mp-other-')) / 'prompt.md'
        other.write_text('Other prompt.\n')
        self.addCleanup(other.unlink)
        _, launched, _ = self.launch('--prompt-file', str(other))
        command = launched[0]
        self.assertEqual(command[command.index('--append-system-prompt') + 1], str(other))
        self.assertNotIn('--prompt-file', command)

    def test_refuses_without_a_prompt(self):
        with self.assertRaises(RuntimeError):
            self.launch(prompt=False)


if __name__ == '__main__':
    unittest.main()
