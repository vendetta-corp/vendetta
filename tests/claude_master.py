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
    'claude_master', str(Path(__file__).resolve().parents[1] / 'integrations/claude-master'))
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
        self.temporary = tempfile.TemporaryDirectory(prefix='muxscope-claude-master-')
        root = Path(self.temporary.name)
        self.workspace = root / 'master.space'
        self.workspace.mkdir()
        self.projects = root / 'projects'
        self.directory = self.projects / str(self.workspace).replace('/', '-').replace('.', '-').replace('_', '-')
        self.directory.mkdir(parents=True)
        self.state = root / 'state'
        self.state.mkdir()
        self.socket = str(root / 'owned.sock')

    def tearDown(self):
        self.temporary.cleanup()

    def checkpoint(self, *topics):
        (self.state / 'messaging-test.json').write_text(json.dumps({'version': 1, 'topics': [
            {'provider': provider, 'conversation_key': launcher.conversation_key(self.socket, session), **flags}
            for provider, session, flags in topics]}))

    def select(self, explicit=None):
        return launcher.session_arguments(self.projects, self.workspace, self.state, self.socket, explicit)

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

    def test_launch_argv_is_native_strict_and_forwards_literal_flags(self):
        mcp = Path(self.temporary.name) / 'claude-master/mcp.json'
        mcp.parent.mkdir()
        mcp.write_text(json.dumps({'mcpServers': {'muxscope': {'args': ['--socket', self.socket, 'mcp']}}}))
        prompt = Path(self.temporary.name) / 'prompt.md'
        prompt.write_text('Be the Master.\n')
        executed = []
        with patch.object(launcher.sys, 'argv', ['claude-master', '--mcp-config', str(mcp), '--prompt-file',
                                                str(prompt), '--dangerously-skip-permissions']), \
             patch.object(launcher.Path, 'cwd', return_value=self.workspace), \
             patch.object(launcher.Path, 'home', return_value=Path(self.temporary.name)), \
             patch.dict(launcher.os.environ, {'XDG_STATE_HOME': str(self.state)}), \
             patch.object(launcher.os, 'execvp', side_effect=lambda file, argv: executed.append(argv)):
            launcher.main()
        self.assertEqual(executed, [['claude', '--mcp-config', str(mcp), '--strict-mcp-config',
                                     '--append-system-prompt-file', str(prompt), '--system-prompt-snapshot', 'off',
                                     '--dangerously-skip-permissions']])


if __name__ == '__main__':
    unittest.main()
