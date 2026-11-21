#!/usr/bin/env python3
"""Master reboot selection uses exact saved identities, never deleted sessions."""
import importlib.machinery
import fcntl
import importlib.util
import json
import os
from pathlib import Path
import tempfile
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
        with tempfile.TemporaryDirectory(prefix='vendetta-autostart-') as temporary:
            home = Path(temporary)
            state = home / 'state/vendetta'
            state.mkdir(parents=True)
            socket = str(home / 'owned.sock')
            (home / 'config/vendetta').mkdir(parents=True)
            (home / 'config/vendetta/config.toml').write_text(
                f'[plugins.host-tmux]\nsocket = {json.dumps(socket)}\n')
            with (state / 'master-autostart.lock').open('a') as lock:
                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
                with patch.object(Path, 'home', return_value=home), \
                     patch.dict(os.environ, {'XDG_CONFIG_HOME': str(home / 'config'),
                                             'XDG_STATE_HOME': str(home / 'state')}), \
                     patch.object(autostart.sys, 'argv', ['vendetta-master-autostart', socket]), \
                     patch.object(autostart.subprocess, 'run', side_effect=AssertionError('Overlapping hook replayed startup')):
                    self.assertEqual(autostart.main(), 0)


class MasterSelection(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix='vendetta-master-selection-')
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


if __name__ == '__main__':
    unittest.main()
