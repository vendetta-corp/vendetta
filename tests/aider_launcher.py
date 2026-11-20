#!/usr/bin/env python3
"""Focused observer contracts; no installed Aider or model credentials required."""
import contextlib
import io
import os
from pathlib import Path
import runpy
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch


LAUNCHER = runpy.run_path(str(Path(__file__).resolve().parents[1] / 'plugins/harness-aider/integrations/vendetta-aider'))


class SyntheticIO:
    """The verified method signatures, with controllable provider behavior."""
    def __init__(self):
        self.answer = object()
        self.on_input = None
        self.on_confirm = None
        self.on_prompt = None
        self.notifications = 0
        self.bell_on_next_input = False

    def ring_bell(self):
        if self.bell_on_next_input:
            self.notifications += 1
            self.bell_on_next_input = False

    def get_input(self, root, rel_fnames, addable_rel_fnames, commands,
                  abs_read_only_fnames=None, edit_format=None):
        self.ring_bell()
        if self.on_input:
            return self.on_input()
        return self.answer

    def confirm_ask(self, question, default='y', subject=None, explicit_yes_required=False,
                    group=None, allow_never=False):
        self.ring_bell()
        if self.on_confirm:
            return self.on_confirm()
        return False

    def prompt_ask(self, question, default='', subject=None):
        self.ring_bell()
        if self.on_prompt:
            return self.on_prompt()
        return self.answer

    def llm_started(self):
        self.bell_on_next_input = True
        return self.answer


def normal_input(provider):
    return provider.get_input('.', [], [], None)


class ObserverTests(unittest.TestCase):
    def setUp(self):
        self.events = []
        self.publish = lambda event, **values: self.events.append((event, values))
        self.observed = LAUNCHER['observed_io'](SyntheticIO, self.publish)
        self.provider = self.observed()

    def test_only_llm_turn_followed_by_normal_prompt_completes(self):
        for _ in range(2):  # Startup and a slash-only interaction.
            self.assertIs(normal_input(self.provider), self.provider.answer)
        self.assertEqual([values['completed'] for event, values in self.events
                          if event == 'InputReady'], [False, False])
        self.assertIs(self.provider.llm_started(), self.provider.answer)
        self.assertIs(self.provider.confirm_ask('Sensitive permission'), False)
        self.assertEqual(self.provider.notifications, 1)
        self.assertFalse(any(values.get('completed') for _, values in self.events))
        normal_input(self.provider)
        normal_input(self.provider)
        self.assertEqual([values['completed'] for event, values in self.events
                          if event == 'InputReady'], [False, False, True, False])
        self.assertEqual(self.provider.notifications, 1, 'native bell must not be replaced')

    def test_nested_prompts_across_instances_remain_approval(self):
        nested = self.observed()

        def inside_prompt():
            self.assertIs(normal_input(nested), nested.answer)
            nested.llm_started()
            return nested.answer

        def inside_confirm():
            self.assertIs(nested.prompt_ask('Private follow-up'), nested.answer)
            self.assertFalse(any(event in ('InputReady', 'BeforeModel', 'UserPromptSubmit',
                                            'PermissionResolved') for event, _ in self.events))
            return False

        nested.on_prompt = inside_prompt
        self.provider.on_confirm = inside_confirm
        self.assertIs(self.provider.confirm_ask('Private command'), False)
        self.assertEqual(self.events, [('PermissionRequest', {}), ('PermissionRequest', {}),
                                      ('PermissionResolved', {})])
        normal_input(self.provider)
        self.assertEqual(self.events[-2], ('InputReady', {'completed': True}))

    def test_provider_exceptions_escape_unchanged_and_release_approval_depth(self):
        for method, callback in ((normal_input, 'on_input'),
                                 (lambda provider: provider.confirm_ask('private'), 'on_confirm'),
                                 (lambda provider: provider.prompt_ask('private'), 'on_prompt')):
            for error in (EOFError('provider EOF'), KeyboardInterrupt(), RuntimeError('provider')):
                with self.subTest(callback=callback, exception=type(error).__name__):
                    def fail():
                        raise error
                    setattr(self.provider, callback, fail)
                    try:
                        with self.assertRaises(type(error)) as caught:
                            method(self.provider)
                        self.assertIs(caught.exception, error)
                    finally:
                        setattr(self.provider, callback, None)
                    normal_input(self.provider)
                    self.assertEqual(self.events[-2], ('InputReady', {'completed': False}))

    def test_unknown_versions_and_missing_api_are_unobserved(self):
        for distribution, package, broken in (('0.86.3', '0.86.3', False),
                                              ('0.86.2', '0.86.2+local', False),
                                              ('0.86.2', '0.86.2', True)):
            with self.subTest(distribution=distribution, package=package, broken=broken):
                class Provider(SyntheticIO):
                    pass
                if broken:
                    Provider.llm_started = None
                result = object()
                module = SimpleNamespace(InputOutput=Provider, main=lambda: result)
                self.events.clear()
                with contextlib.redirect_stderr(io.StringIO()) as stderr:
                    actual = LAUNCHER['run_aider'](module, Provider, distribution, package,
                                                  self.publish)
                self.assertIs(actual, result)
                self.assertIs(module.InputOutput, Provider)
                self.assertEqual(self.events, [])
                self.assertIn('unobserved', stderr.getvalue())
                self.assertIn('Unknown', stderr.getvalue())

    def test_session_ends_on_provider_exception_without_replacing_it(self):
        error = SystemExit(7)
        module = SimpleNamespace(InputOutput=SyntheticIO)
        original_argv = sys.argv

        def provider_main():
            self.assertIs(sys.argv, original_argv)
            provider = module.InputOutput()
            normal_input(provider)
            raise error

        module.main = provider_main
        with self.assertRaises(SystemExit) as caught:
            LAUNCHER['run_aider'](module, SyntheticIO, '0.86.2', '0.86.2', self.publish)
        self.assertIs(caught.exception, error)
        self.assertIs(module.InputOutput, SyntheticIO)
        self.assertEqual(self.events[0], ('SessionStart', {}))
        self.assertEqual(self.events[-1], ('SessionEnd', {}))

    def test_unavailable_hook_never_changes_provider_decisions(self):
        with tempfile.TemporaryDirectory() as directory:
            with patch.dict(os.environ, {'VENDETTA_AIDER_HOOK': str(Path(directory) / 'absent')}):
                publisher = LAUNCHER['HookPublisher']()
            provider = LAUNCHER['observed_io'](SyntheticIO, publisher)()
            self.assertIs(provider.confirm_ask('Do not approve this'), False)
            self.assertIs(provider.prompt_ask('A private question'), provider.answer)
            error = EOFError('unchanged')
            def fail():
                raise error
            provider.on_input = fail
            with self.assertRaises(EOFError) as caught:
                normal_input(provider)
            self.assertIs(caught.exception, error)


class InterpreterTests(unittest.TestCase):
    def test_venv_python_symlink_path_is_not_resolved_to_system_python(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            python = root / 'python'
            python.symlink_to(sys.executable)
            aider = root / 'aider'
            aider.write_text(f'#!{python}\n')
            aider.chmod(0o755)
            with patch.dict(os.environ, {'PATH': directory, 'VENDETTA_AIDER_PYTHON': ''}):
                self.assertEqual(LAUNCHER['aider_interpreter'](), [str(python)])

    def test_shell_wrapper_requires_explicit_interpreter_override(self):
        with tempfile.TemporaryDirectory() as directory:
            aider = Path(directory) / 'aider'
            aider.write_text('#!/bin/sh\nexit 99\n')
            aider.chmod(0o755)
            with patch.dict(os.environ, {'PATH': directory, 'VENDETTA_AIDER_PYTHON': ''}):
                with self.assertRaisesRegex(RuntimeError, 'VENDETTA_AIDER_PYTHON'):
                    LAUNCHER['aider_interpreter']()
            with patch.dict(os.environ, {'PATH': directory, 'VENDETTA_AIDER_PYTHON': sys.executable}):
                self.assertEqual(LAUNCHER['aider_interpreter'](), [os.path.abspath(sys.executable)])


if __name__ == '__main__':
    unittest.main()
