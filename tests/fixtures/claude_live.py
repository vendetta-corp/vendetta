"""Shared reader, stand-in reply script, and transcript row helpers for `read_agent_live` tests."""

import json
import threading

from . import anthropic_model

KEY = 'sk-ant-api03-' + 'x' * 80
BROKEN = 'vendetta://conversation/' + '0' * 32
SENT_BACK = 'these links in your reply open nothing'
EVERY = .1


def pieces(name, count=8):
    return [f'{name}-{i} ' for i in range(count)]


def make_reply():
    """Returns a stand-in model reply callback for slow live-text tests."""
    seen = {'cut': 0}

    def reply(text, request):
        if 'Write a title' in text or 'Write the title' in text or not request.get('tools'):
            return 'Synthetic live fixture'
        said = json.dumps([m for m in request['messages'] if m['role'] == 'user'][-1])
        slowly = anthropic_model.slowly
        if 'CHILD PROMPT' in said and 'tool_result' not in said:
            return slowly([pieces('CHILD', 12)], EVERY)
        if 'tool_result' in said:
            return slowly([pieces('AFTER')], EVERY)
        if 'PROMPT agent' in said:
            return anthropic_model.tool('toolu_live_agent', 'Agent', {
                'description': 'Synthetic', 'prompt': 'CHILD PROMPT', 'subagent_type': 'general-purpose'})
        if SENT_BACK in said:
            return slowly([pieces('FIXED')], EVERY)
        if 'PROMPT link' in said:
            return slowly([pieces('BROKENLINK') + [f'[a chat]({BROKEN})']], EVERY)
        if 'PROMPT cut' in said:
            seen['cut'] += 1
            return slowly([pieces(f'TRY{seen["cut"]}')], EVERY, cut=5 if seen['cut'] == 1 else None)
        # After an interrupted turn that stored nothing, Claude joins the next prompt to its own.
        if 'PROMPT escape' in said and 'PROMPT plain' not in said:
            return slowly([pieces('ESCAPED', 200)], EVERY)
        if 'PROMPT unread' in said:
            return slowly([pieces('UNREAD')], .02)
        return slowly([pieces('FIRST'), pieces('SECOND')], EVERY)

    return reply


def rows(config):
    """Each stored text of the main conversation, by its row's name in the message log."""
    transcript = next((config / 'projects').glob('*/*.jsonl'))
    found = {}
    for line in transcript.read_text().splitlines():
        row = json.loads(line)
        if row.get('type') == 'assistant' and not row.get('isSidechain'):
            for block in row['message']['content']:
                if block['type'] == 'text':
                    found[f"{row['uuid']}/0"] = block['text']
    return found


def became(reader, stored):
    """Whether what `reader` holds of this turn is exactly `stored` rows, with no unstored block."""
    held = {source: text for text, source in reader.texts().items() if source in stored}
    return held == stored and None not in reader.texts().values()


class Reader(threading.Thread):
    """Reads along as an app does, and keeps every state it showed."""

    def __init__(self, control, provider='claude'):
        super().__init__(daemon=True)
        self.control, self.provider = control, provider
        self.held, self.shown, self.cursor, self.over, self.error = {}, [], None, False, None

    def run(self):
        try:
            # A handle is its connection's own.
            listed = self.control.call('list_agents')['agents']
            self.agent = next(agent['id'] for agent in listed if agent['provider'] == self.provider)
            while not self.over:
                asked = {'id': self.agent, 'wait_ms': 1000}
                if self.cursor:
                    asked['after'] = self.cursor
                answer = self.control.call('read_agent_live', asked)
                assert answer['supported'] is True, answer
                if answer.get('reset'):
                    self.held = {k: v for k, v in self.held.items() if v[1]}
                for new in answer.get('blocks', []):
                    if new['block'] not in self.held and new['at']:
                        continue
                    text, source = self.held.pop(new['block'], ('', None))
                    text = text.encode()
                    assert new['at'] <= len(text), (new, text)
                    if not new.get('gone'):
                        self.held[new['block']] = ((text[:new['at']] + new['text'].encode()).decode(),
                                                   new.get('source') or source)
                self.cursor = answer['cursor']
                self.shown.append(list(self.held.values()))
        except Exception as error:  # noqa: BLE001: told by the main thread
            self.error = error

    def texts(self):
        assert self.error is None, self.error
        return {text: source for text, source in self.held.values()}
