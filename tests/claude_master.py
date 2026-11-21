#!/usr/bin/env python3
"""Claude Master selection uses exact saved identities and launches native claude."""
import importlib.machinery
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

loader = importlib.machinery.SourceFileLoader(
    'claude_master', str(Path(__file__).resolve().parents[1] / 'plugins/harness-claude/integrations/master'))
spec = importlib.util.spec_from_loader(loader.name, loader)
launcher = importlib.util.module_from_spec(spec)
loader.exec_module(launcher)


def transcript(directory, session, cwd, sidechain=False):
    path = directory / f'{session}.jsonl'
    path.write_text(json.dumps({'type': 'mode', 'sessionId': session}) + '\n'
                    + json.dumps({'type': 'user', 'cwd': cwd, 'sessionId': session,
                                  'isSidechain': sidechain}) + '\n')
    return path


class Selection(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix='vendetta-claude-master-')
        root = Path(self.temporary.name)
        self.workspace = root / 'master.space'
        self.workspace.mkdir()
        self.projects = root / 'projects'
        self.directory = self.projects / str(self.workspace).replace('/', '-').replace('.', '-').replace('_', '-')
        self.directory.mkdir(parents=True)
        self.state = root / 'state'
        self.state.mkdir()

    def tearDown(self):
        self.temporary.cleanup()

    def checkpoint(self, *topics):
        (self.state / 'messaging-test.json').write_text(json.dumps({'version': 1, 'topics': [
            {'provider': provider, 'conversation_key': launcher.conversation_key(session), **flags}
            for provider, session, flags in topics]}))

    def select(self, explicit=None):
        return launcher.session_arguments(self.projects, self.workspace, self.state, explicit)

    def test_prefers_bound_then_newest_and_never_tombstones(self):
        self.assertEqual(self.select(), [])
        transcript(self.directory, 'bound', str(self.workspace))
        transcript(self.directory, 'deleted', str(self.workspace))
        transcript(self.directory, 'elsewhere', '/tmp')
        transcript(self.directory, 'sidechain', str(self.workspace), sidechain=True)
        self.checkpoint(('claude', 'bound', {}), ('claude', 'deleted', {'deleted': True}))
        self.assertEqual(self.select(), ['--resume', 'bound'])
        self.checkpoint(('claude', 'bound', {'superseded': True}), ('claude', 'deleted', {'deleted': True}),
                        ('omp', 'newer', {}))
        self.assertEqual(self.select(), [])
        transcript(self.directory, 'newer', str(self.workspace))
        self.assertEqual(self.select(), ['--resume', 'newer'])

    def test_explicit_resume_must_be_allowed_in_this_workspace(self):
        transcript(self.directory, 'chosen', str(self.workspace))
        transcript(self.directory, 'deleted', str(self.workspace))
        self.checkpoint(('claude', 'deleted', {'deleted': True}))
        self.assertEqual(self.select('chosen'), ['--resume', 'chosen'])
        for rejected in ('deleted', 'missing', 'relative.jsonl'):
            with self.assertRaises(ValueError):
                self.select(rejected)

    def test_keys_are_the_cores_conversation_keys(self):
        # vendetta_protocol::conversation_key: the provider and its session.
        self.assertEqual(launcher.conversation_key('abc-é'),
                         'vendetta:conversation:v1/6:claude/6:abc-é')

    def test_launch_argv_is_native_without_mcp_and_forwards_literal_flags(self):
        prompt = Path(self.temporary.name) / 'prompt.md'
        prompt.write_text('Be the Master.\n')
        executed = []
        with patch.object(launcher.sys, 'argv', ['claude-master', '--prompt-file',
                                                str(prompt), '--dangerously-skip-permissions']), \
             patch.object(launcher.Path, 'cwd', return_value=self.workspace), \
             patch.object(launcher.Path, 'home', return_value=Path(self.temporary.name)), \
             patch.dict(launcher.os.environ, {'XDG_STATE_HOME': str(self.state),
                                              'XDG_DATA_HOME': self.temporary.name}), \
             patch.object(launcher.os, 'execvp', side_effect=lambda file, argv: executed.append(argv)):
            launcher.main()
        self.assertEqual(executed, [['claude', '--strict-mcp-config',
                                     '--append-system-prompt-file', str(prompt), '--system-prompt-snapshot', 'off',
                                     '--dangerously-skip-permissions']])
        lock = Path(self.temporary.name) / 'vendetta/claude-master/master.lock'
        self.assertTrue(lock.is_file())
        self.assertEqual(lock.parent.stat().st_mode & 0o777, 0o700)


if __name__ == '__main__':
    unittest.main()
