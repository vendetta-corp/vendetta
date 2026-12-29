#!/usr/bin/env python3
"""The configuration pages, generated from the config files' schemas, and checked.

  python3 tests/config_docs.py --write   regenerate everything, then check
  python3 tests/config_docs.py           check only: reads committed files, no cargo
  python3 tests/config_docs.py --staged  check what is staged (.githooks/pre-commit)

`--write` runs, with `UPDATE_SCHEMA=1`, each shipped plugin's `settings_schema_is_current`,
which writes docs/schema/plugins/NAME.schema.json from its settings type, then
`cargo test -p vendetta --bin vendetta config_keys::tests::config_reference_is_current`,
which writes docs/schema/config.schema.json (the worker's config.toml, each plugin's keys
folded in under `[plugins.NAME]`) and docs/schema/coordinator.schema.json
(coordinator.toml) from the config types, and crates/protocol/src/plugin_shared_keys.rs
(each plugin's `x-shared` keys); then it
writes docs/configuration-keys.md and every `<!-- generated: config-… -->` block in docs/
from those schemas, and syncs the docs site (`bun scripts/sync.ts` in website/docs).

The check fails when a generated page or block differs from the schemas, when a page in
docs/ or the docs site, or config.example.toml, names a `[table] key` neither file takes,
when a key table or a sentence states a default the schema does not have (a sentence's
claim: ``default `V` ``, ``defaults to `V` ``, or `` `V` by default `` after a code span naming
the key, `[table] key`, or `key` of the last `[table]` its section names), when
config.schema.json does not hold a plugin's schema file as written, when an active value in
config.example.toml is not its key's default, or when a TOML example does not validate
against its file's schema. A ```toml block is config.toml's unless its first line is a
comment naming another file (`# coordinator.toml`, `# vendetta.toml`). The cargo test
`config_examples_are_valid` reads the same examples with the real parsers (CI, the gate).

Blocks a page can hold, each between `<!-- generated: NAME -->` and `<!-- /generated -->`:
  config-tables FILE        FILE's top-level keys and tables, with their guides
  config-keys FILE [TABLE]  FILE's keys under [TABLE] (all without), with defaults
FILE is `config.toml` or `coordinator.toml`."""
import json
import os
import re
import shutil
import subprocess
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
FILES = {
    'config.toml': ROOT / 'docs/schema/config.schema.json',
    'coordinator.toml': ROOT / 'docs/schema/coordinator.schema.json',
}
WHERE = {
    'config.toml': 'the worker\'s `~/.config/vendetta/config.toml`',
    'coordinator.toml': 'the coordinator\'s `~/.config/vendetta/coordinator.toml`',
}
PLUGINS = ROOT / 'docs/schema/plugins'
KEYS_PAGE = ROOT / 'docs/configuration-keys.md'
EXAMPLE = ROOT / 'config.example.toml'
SITE = ROOT / 'website/docs/src/content/docs'
FIX = 'python3 tests/config_docs.py --write'
GENERATED = re.compile(r'<!-- generated: (config-[a-z]+)((?: [^ >]+)*) -->\n.*?<!-- /generated -->', re.S)


# ---------------------------------------------------------------------------
# Schemas, read as the rows of a reference.

def load(file):
    return json.loads(FILES[file].read_text())


def resolve(schema, root):
    while isinstance(schema, dict) and '$ref' in schema:
        ref = schema['$ref']
        target = root
        for part in ref.lstrip('#/').split('/'):
            target = target[part]
        schema = {**target, **{k: v for k, v in schema.items() if k != '$ref'}}
    return schema


def real(schema, root):
    """A schema without its `null` alternative."""
    schema = resolve(schema, root)
    for key in ('anyOf', 'oneOf'):
        choices = schema.get(key)
        if isinstance(choices, list):
            rest = [c for c in choices if resolve(c, root).get('type') != 'null']
            if len(rest) == 1:
                return real({**{k: v for k, v in schema.items() if k != key}, **resolve(rest[0], root)}, root)
    return tagged(schema, root)


def first_sentence(text):
    text = ' '.join((text or '').split('\n\n')[0].split())
    found = re.match(r'(.+?\.)(?:\s|$)', text)
    return (found.group(1) if found else text).rstrip('.')


def tagged(schema, root):
    """A table that is one of several kinds, a key such as `type` naming which, as
    one table of all their keys: the tag lists the kinds, and a key that only some
    take, or takes differently, says which."""
    choices = [resolve(c, root) for c in schema.get('oneOf') or []]
    if len(choices) < 2 or not all(is_table(c) for c in choices):
        return schema
    tags = [name for name, field in choices[0]['properties'].items()
            if all('const' in resolve((c['properties'].get(name) or {}), root) for c in choices)]
    if not tags:
        return schema
    tag = tags[0]
    names = [resolve(c['properties'][tag], root)['const'] for c in choices]
    kinds_text = '; '.join(f'`{n}`: {first_sentence(c.get("description"))}' if c.get('description') else f'`{n}`'
                           for n, c in zip(names, choices))
    tag_shared = [resolve(c['properties'][tag], root).get('x-shared', '') for c in choices]
    tag_prop = {'type': 'string', 'enum': names, 'description': f'Which kind: {kinds_text}.'}
    if tag_shared and all(s == tag_shared[0] for s in tag_shared) and tag_shared[0]:
        tag_prop['x-shared'] = tag_shared[0]
    properties = {tag: tag_prop}
    seen = {}
    for name, choice in zip(names, choices):
        for key, field in choice['properties'].items():
            if key != tag:
                seen.setdefault(key, []).append((name, field))
    for key, fields in seen.items():
        field = dict(fields[0][1])
        alike = all(json.dumps(f, sort_keys=True) == json.dumps(field, sort_keys=True) for _, f in fields)
        if alike:
            if len(fields) < len(choices):
                which = ', '.join(f'`{n}`' for n, _ in fields)
                field['description'] = f'{field.get("description", "")} (only {which})'.strip()
        else:
            field.pop('default', None)
            parts = []
            for n, f in fields:
                default = default_of(f)
                parts.append(f'`{n}`' + (f' `{default}`' if default else ''))
            field['description'] = f'{field.get("description", "")} (default by kind: {", ".join(parts)})'.strip()
        properties[key] = field
    merged = {k: v for k, v in schema.items() if k != 'oneOf'}
    merged.update({'type': 'object', 'properties': properties, 'additionalProperties': False,
                   'description': schema.get('description') or ''})
    return merged


def kinds(schema):
    kind = schema.get('type')
    if isinstance(kind, str):
        return [kind]
    if isinstance(kind, list):
        return [k for k in kind if k != 'null']
    return []


def is_table(schema):
    return isinstance(schema.get('properties'), dict)


def kind(schema, root):
    schema = real(schema, root)
    values = list(schema.get('enum') or [])
    for choice in schema.get('oneOf') or []:
        choice = resolve(choice, root)
        if 'const' in choice:
            values.append(choice['const'])
        values += choice.get('enum') or []
    if values:
        return ', '.join(f'`{json.dumps(v)}`' for v in values)
    choices = [c for c in (schema.get('anyOf') or schema.get('oneOf') or []) if resolve(c, root).get('type') != 'null']
    if len(choices) > 1:
        return ' or '.join(dict.fromkeys(kind(c, root) for c in choices))
    first = (kinds(schema) or [None])[0]
    if first == 'array':
        items = real(schema.get('items', {}), root)
        return 'list of table' if is_table(items) else f'list of {kind(items, root)}'
    return {'object': 'table', 'integer': 'integer', 'number': 'number',
            'boolean': 'boolean', 'string': 'string'}.get(first, 'value')


def toml_value(value):
    if isinstance(value, bool):
        return 'true' if value else 'false'
    if isinstance(value, str):
        return json.dumps(value)
    if isinstance(value, list):
        return '[' + ', '.join(toml_value(v) for v in value) + ']'
    if isinstance(value, dict):
        return '{ ' + ', '.join(f'{k} = {toml_value(v)}' for k, v in value.items()) + ' }'
    return json.dumps(value)


def default_of(schema):
    """The default as TOML writes it; None for none."""
    if 'default' not in schema or schema['default'] is None:
        return None
    value = schema['default']
    if isinstance(value, dict) and not value:
        return None
    return toml_value(value)


def paragraphs(schema):
    return [' '.join(p.split()) for p in (schema.get('description') or '').split('\n\n') if p.strip()]


def guide(schema):
    """`Guide: [Title](page.md#anchor)`, a paragraph of a field's doc comment."""
    for paragraph in paragraphs(schema):
        if paragraph.startswith('Guide: '):
            return paragraph[len('Guide: '):]
    return ''


def words(schema):
    found = [p for p in paragraphs(schema) if not p.startswith('Guide: ')]
    return found[0].replace('|', '\\|') if found else ''


def described(field, root):
    return words(field) or words(real(field, root))


class Row:
    """One key or table of a config file: `head` its table header (`[a.b]`,
    `[[a]]`), `key` its name in that table, empty for the table itself."""

    def __init__(self, head, key, kind, default, words, guide='', top=False):
        self.head, self.key, self.kind, self.default, self.words = head, key, kind, default, words
        self.guide, self.top = guide, top
        # Whether a coordinator may share it: the schema's `x-shared` (src/config_keys.rs).
        self.shared = ''

    @property
    def name(self):
        if not self.head:
            return f'`{self.key}`'
        return f'`{self.head} {self.key}`' if self.key else f'`{self.head}`'


def rows_of(file):
    root = load(file)
    rows = []
    walk(root, root, [], False, '', rows)
    return rows


def as_map(schema, root):
    """A table keyed by an enum's names (a Rust map with enum keys) as a map:
    its keys, all alike and undescribed, become `NAME`, one of them."""
    props = schema.get('properties') or {}
    values = [real(value, root) for value in props.values()]
    if len(props) < 2 or any(paragraphs(v) for v in props.values()) or any(v != values[0] for v in values):
        return schema
    return {**{k: v for k, v in schema.items() if k != 'properties'},
            'type': 'object', 'additionalProperties': values[0], 'propertyNames': {'enum': list(props)}}


def walk(schema, root, path, array, dotted, rows):
    """Rows for the table at `path` (an array of tables when `array`); `dotted`
    prefixes keys of tables inside an array's entries (`on.os`)."""
    head = ('[[' + '.'.join(path) + ']]') if array else ('[' + '.'.join(path) + ']' if path else '')
    named = schema.get('additionalProperties')
    if path and isinstance(named, dict) and is_table(real(named, root)) and not dotted:
        inner = [*path, 'NAME']
        rows.append(Row('[' + '.'.join(inner) + ']', '', 'table', None, words(real(named, root))))
        rows[-1].shared = real(named, root).get('x-shared', '')
        walk(real(named, root), root, inner, False, '', rows)
    for name, field in (schema.get('properties') or {}).items():
        before = len(rows)
        walk_field(name, field, root, path, array, dotted, head, rows)
        if len(rows) > before:
            rows[before].shared = field.get('x-shared', '') or real(field, root).get('x-shared', '')
    return rows


def walk_field(name, field, root, path, array, dotted, head, rows):
    """The rows of one key of the table `walk` reads, its own row first."""
    field_real = as_map(real(field, root), root)
    text = described(field, root)
    top = not path
    key = dotted + name
    items = real(field_real.get('items', {}), root) if 'array' in kinds(field_real) else None
    if is_table(field_real):
        if array or dotted:
            rows.append(Row(head, key, 'table', None, text, guide(field), top))
            walk(field_real, root, path, array, key + '.', rows)
        else:
            rows.append(Row('[' + '.'.join([*path, name]) + ']', '', 'table', None, text, guide(field), top))
            walk(field_real, root, [*path, name], False, '', rows)
        return
    if items is not None and is_table(items) and not dotted:
        inner = [*path, name]
        rows.append(Row('[[' + '.'.join(inner) + ']]', '', 'list of table', default_of(field_real) or default_of(field),
                        text, guide(field), top))
        walk(items, root, inner, True, '', rows)
        return
    entry = field_real.get('additionalProperties')
    if 'object' in kinds(field_real) and isinstance(entry, dict):
        entry = real(entry, root)
        names = (field_real.get('propertyNames') or {}).get('enum')
        if names:
            text = (text + ' ' if text else '') + 'NAME is one of ' + ', '.join(f'`{n}`' for n in names) + '.'
        inner = [*path, name, 'NAME']
        if array or dotted:
            rows.append(Row(head, key + '.NAME', kind(entry, root), None, text, guide(field), top))
        elif is_table(entry):
            rows.append(Row('[' + '.'.join(inner) + ']', '', 'table', None, text, guide(field), top))
            walk(entry, root, inner, False, '', rows)
        else:
            rows.append(Row('[' + '.'.join(inner) + ']', '', kind(entry, root), None, text, guide(field), top))
        return
    if kind(field, root) == 'table':
        if array or dotted:
            rows.append(Row(head, key, 'table', None, text, guide(field), top))
        else:
            rows.append(Row('[' + '.'.join([*path, name]) + ']', '', 'table', None, text, guide(field), top))
        return
    rows.append(Row(head, key, kind(field, root), default_of(field) or default_of(field_real), text,
                    guide(field), top))


def sort_key(row):
    head = row.head.strip('[]')
    return (head.split('.')[0] if head else row.key, head, row.key)


# ---------------------------------------------------------------------------
# What the pages show.

def cell(text):
    return text if text else ''


def key_table(rows, shared=False):
    """The keys of `rows`; with `shared`, whether a coordinator may share each."""
    if shared:
        lines = ['| Key | Type | Default | Shared | What it sets |', '| --- | --- | --- | --- | --- |']
    else:
        lines = ['| Key | Type | Default | What it sets |', '| --- | --- | --- | --- |']
    for row in sorted(rows, key=sort_key):
        default = f'`{row.default}`' if row.default else ''
        if shared:
            lines.append(f'| {row.name} | {row.kind} | {default} | {row.shared} | {cell(row.words)} |')
        else:
            lines.append(f'| {row.name} | {row.kind} | {default} | {cell(row.words)} |')
    return '\n'.join(lines)


def tables_table(rows):
    lines = ['| Key or table | What it sets | Guide |', '| --- | --- | --- |']
    for row in sorted((r for r in rows if r.top), key=sort_key):
        lines.append(f'| {row.name} | {cell(row.words)} | {row.guide} |')
    return '\n'.join(lines)


def keys_page(all_rows):
    sections = []
    for file, title in (('config.toml', 'The worker: config.toml'), ('coordinator.toml', 'The coordinator: coordinator.toml')):
        shared = file == 'config.toml'
        intro = f'Every key {WHERE[file]} takes.'
        if shared:
            intro += (' Shared says how a coordinator may set it for joined workers '
                      '([shared settings](coordinator.md#shared-settings)): `yes`, applies at once; '
                      '`confirm`, applies once you confirm it on that worker; `enforced`, only the '
                      'coordinator\'s while joined; `some`, a table with both at-once and confirmed '
                      'keys below it; blank, local to each worker.')
        sections.append(f'## {title}\n\n{intro}\n\n{key_table(all_rows[file], shared)}\n')
    return ('# Configuration keys\n\n'
            f'<!-- Generated from the config types by `{FIX}`. Do not edit. -->\n\n'
            'Every key each config file takes, with its default. A worker reads `config.toml`; '
            'a coordinator, `coordinator.toml`; neither takes the other\'s keys. '
            '[Configuration](configuration.md) says how each file applies and links each table\'s '
            'guide. `NAME` in a table stands for any name, as in `[plugins.NAME]`; a table listed as '
            '`table` takes keys of its own, which its guide lists.\n\n' + '\n'.join(sections))


def block(name, args, all_rows, where):
    if not args or args[0] not in FILES:
        raise SystemExit(f'{where}: `{name}` takes a file: {" or ".join(FILES)}')
    rows = all_rows[args[0]]
    if name == 'config-tables' and len(args) == 1:
        return tables_table(rows)
    if name == 'config-keys' and len(args) <= 2:
        if len(args) == 1:
            return key_table(rows)
        table = args[1]
        picked = [r for r in rows if r.head == table or r.head.startswith(table[:-1] + '.')
                  or (r.head == '' and table == '[]')]
        if not picked:
            raise SystemExit(f'{where}: {args[0]} has no table {table}')
        return key_table(picked)
    raise SystemExit(f'{where}: unknown generated block {name} {" ".join(args)}')


def fill(text, all_rows, where):
    def replace(match):
        args = match.group(2).split()
        body = block(match.group(1), args, all_rows, where)
        return f'<!-- generated: {match.group(1)}{match.group(2)} -->\n{body}\n<!-- /generated -->'
    return GENERATED.sub(replace, text)


# ---------------------------------------------------------------------------
# Pages that name config keys.

def pages():
    """docs/ (not docs/dev), and the docs site's pages not copied from it."""
    found = sorted((ROOT / 'docs').glob('*.md'))
    for path in sorted(SITE.rglob('*.md*')):
        if 'Generated by' not in path.read_text():
            found.append(path)
    return found


def toml_blocks(text):
    """Each ```toml block: its line, the file it is a part of, and its text."""
    lines = text.split('\n')
    at = 0
    while at < len(lines):
        if lines[at].strip() == '```toml':
            indent = len(lines[at]) - len(lines[at].lstrip())
            start = at + 1
            at += 1
            body = []
            while at < len(lines) and lines[at].strip() != '```':
                body.append(lines[at][indent:] if lines[at][:indent].strip() == '' else lines[at].lstrip())
                at += 1
            file = 'config.toml'
            first = next((line for line in body if line.strip()), '')
            if first.startswith('#'):
                word = (first[1:].split() or [''])[0]
                if word.endswith('.toml'):
                    file = word.rsplit('/', 1)[-1]
            yield start, file, '\n'.join(body)
        at += 1


class Schema:
    """A config file's schema, for looking keys up and validating values."""

    def __init__(self, file):
        self.file = file
        self.root = load(file)

    def at(self, parts):
        """The schema of the value at `parts`, or None when the file takes none there."""
        schema = real(self.root, self.root)
        for part in parts:
            schema = real(schema, self.root)
            if 'array' in kinds(schema) and not is_table(schema):
                schema = real(schema.get('items', {}), self.root)
            props = schema.get('properties') or {}
            if part in props:
                schema = props[part]
            elif part == 'NAME' or isinstance(schema.get('additionalProperties'), dict) or schema.get('additionalProperties') is True:
                extra = schema.get('additionalProperties')
                names = (schema.get('propertyNames') or {}).get('enum')
                if extra is None or extra is False or (names and part not in names and part != 'NAME'):
                    return None
                if extra is True:
                    return {}
                schema = extra
            elif is_table(schema) or schema.get('additionalProperties') is False:
                return None
            else:
                return {}
        return real(schema, self.root)

    def validate(self, value, schema=None, where=''):
        """Problems with `value` against `schema` (the whole file by default)."""
        schema = resolve(self.root if schema is None else schema, self.root)
        problems = []
        for key in ('anyOf', 'oneOf'):
            if key in schema:
                tries = [self.validate(value, choice, where) for choice in schema[key]]
                if all(tries):
                    problems.append(f'{where or "the file"}: {min(tries, key=len)[0].split(": ", 1)[-1]}')
                return problems
        if 'const' in schema and value != schema['const']:
            return [f'{where}: {toml_value(value)} is not {toml_value(schema["const"])}']
        if 'enum' in schema and value not in schema['enum']:
            return [f'{where}: {toml_value(value)} is none of {", ".join(toml_value(v) for v in schema["enum"])}']
        types = kinds(schema)
        actual = {bool: 'boolean', int: 'integer', float: 'number', str: 'string', list: 'array', dict: 'object'}.get(type(value), 'string')
        if types and actual not in types and not (actual == 'integer' and 'number' in types):
            return [f'{where}: {toml_value(value)} is no {" or ".join(types)}']
        if isinstance(value, str) and 'pattern' in schema and not re.search(schema['pattern'], value):
            problems.append(f'{where}: {value!r} does not match {schema["pattern"]}')
        if isinstance(value, (int, float)) and not isinstance(value, bool):
            if 'minimum' in schema and value < schema['minimum']:
                problems.append(f'{where}: {value} is below {schema["minimum"]}')
            if 'maximum' in schema and value > schema['maximum']:
                problems.append(f'{where}: {value} is above {schema["maximum"]}')
        if isinstance(value, list) and 'items' in schema:
            for index, item in enumerate(value):
                problems += self.validate(item, schema['items'], f'{where}[{index}]')
        if isinstance(value, dict):
            props = schema.get('properties') or {}
            extra = schema.get('additionalProperties')
            names = (schema.get('propertyNames') or {}).get('enum')
            for key, inner in value.items():
                at = f'{where}.{key}' if where else key
                if key in props:
                    problems += self.validate(inner, props[key], at)
                elif names and key not in names:
                    problems.append(f'{self.file} takes no {at}: {where} takes {", ".join(names)}')
                elif extra is False or (extra is None and props):
                    problems.append(f'{self.file} takes no {at}')
                elif isinstance(extra, dict):
                    problems += self.validate(inner, extra, at)
        return problems


def mentioned_keys(text):
    """`[table]` and `[table] key` named in code spans, with their lines."""
    prose = re.sub(r'^```.*?^```', lambda m: '\n' * m.group(0).count('\n'), text, flags=re.S | re.M)
    for number, line in enumerate(prose.split('\n'), 1):
        for span in re.findall(r'`([^`\n]+)`', line):
            found = re.fullmatch(r'\[\[?([a-z][a-z0-9_.-]*|[a-z][A-Za-z0-9_.-]*\.NAME[A-Za-z0-9_.-]*)\]\]?(?: ([a-z_][a-z0-9_]*(?:, ?[a-z_][a-z0-9_]*)*))?', span.strip())
            if found:
                keys = (found.group(2) or '').replace(' ', '').split(',')
                yield number, span, found.group(1), [k for k in keys if k]


def known(schemas, table, key):
    parts = table.split('.')
    for schema in schemas.values():
        found = schema.at(parts)
        if found is None:
            continue
        if not key or not found:
            return True
        if schema.at([*parts, key]) is not None:
            return True
    return False


# Tables of other TOML files the docs name: project files, manifests, and the like.
OTHER_FILES = re.compile(r'^(secret|defaults|roles(\.[^ ]+)?|project|projects?|places|agents?|agents\.[^ ]+|team|workflow|plugin|app|commands?|settings|ui|on|hooks?|schedules?\.[^ ]+)$')


def default_cell(row_cell):
    """A default as a page's table states it: `"2g"` → "2g", none for words."""
    codes = re.findall(r'`([^`]+)`', row_cell)
    return codes[0] if len(codes) == 1 and row_cell.strip() == f'`{codes[0]}`' else None


def same_default(stated, schema_default):
    if schema_default is None:
        return False
    try:
        a = tomllib.loads(f'v = {stated}')['v']
    except tomllib.TOMLDecodeError:
        a = stated
    b = tomllib.loads(f'v = {schema_default}')['v']
    return a == b or (isinstance(b, str) and stated == b)


def check_tables(path, text, schemas, problems):
    """Rows of a page's own key tables: `| `[table] key` | … | default |` under a
    header naming a Default column."""
    where = path.relative_to(ROOT)
    column = None
    for number, line in enumerate(text.split('\n'), 1):
        if not line.startswith('|'):
            column = None
            continue
        cells = [c.strip() for c in line.strip().strip('|').split('|')]
        if column is None:
            column = next((i for i, c in enumerate(cells) if c.lower() == 'default'), -1)
            continue
        if column < 0 or len(cells) <= column or set(cells[0]) <= set('-: '):
            continue
        found = re.fullmatch(r'`\[([A-Za-z0-9_.-]+)\] ([a-z_][a-z0-9_]*)`', cells[0])
        stated = default_cell(cells[column])
        if not found or stated is None:
            continue
        for schema in schemas.values():
            field = schema.at([*found.group(1).split('.'), found.group(2)])
            if field:
                actual = default_of(field)
                if not same_default(stated, actual):
                    problems.append(f'{where}:{number}: {cells[0]} defaults to {actual or "nothing"}, not {stated}')
                break


# A default stated in a sentence: `default `V``, `default: V`, `defaults to `V``,
# `default is `V``, `(default `V`)`, or `` `V` by default ``; V a code span, or a
# number (with a unit of time for a key in seconds, minutes, or milliseconds), true, or false.
BARE = r'-?\d+(?:\.\d+)?(?: (?:ms|milliseconds?|seconds?|s|minutes?|min|hours?|h|days?))?\b|true\b|false\b'
CLAIM = re.compile(rf'\bdefaults?(?: is| to)?:? (`[^`\n]+`|{BARE})'
                   rf'|(`[^`\n]+`|{BARE}),? (?:\(?the default\)?|by default)')
UNITS = {'ms': 0.001, 'millisecond': 0.001, 's': 1, 'second': 1, 'min': 60, 'minute': 60,
         'h': 3600, 'hour': 3600, 'day': 86400}


def in_key_unit(stated, key):
    """A number with a unit of time, in the unit `key` names (`_ms`, `_seconds`,
    `_minutes`); None when either has none."""
    found = re.fullmatch(r'(-?\d+(?:\.\d+)?) (\w+?)s?', stated)
    if not found:
        return stated
    unit = re.search(r'_(ms|secs?|seconds|minutes|mins|hours)$', key)
    if not unit or found.group(2) not in UNITS:
        return None
    per = {'ms': 0.001, 'sec': 1, 'secs': 1, 'seconds': 1, 'minutes': 60, 'mins': 60, 'hours': 3600}[unit.group(1)]
    value = float(found.group(1)) * UNITS[found.group(2)] / per
    return str(int(value)) if value == int(value) else str(value)


KEY_SPAN = re.compile(r'`(?:\[([A-Za-z0-9_.-]+)\] )?([a-z_][a-z0-9_]*)`')
TABLE_SPAN = re.compile(r'`\[\[?([A-Za-z0-9_.-]+)\]\]?(?: [a-z_][a-z0-9_]*)?`')


SENTENCE_END = re.compile(r'(?<=\.)\s+(?=[A-Z])|;\s+')
CODE_SPLIT = re.compile(r'(`[^`]*`)')
TOML_HEADER = re.compile(r'#?\s*\[\[?([A-Za-z0-9_.-]+)\]\]?\s*(?:#.*)?$')
LIST_ITEM = re.compile(r'\s*(?:[-*+]|\d+\.)\s')


def paragraphs_of(text):
    """Each prose paragraph or list item of a page, joined, with its first line;
    `(line, None)` at a heading; a table's cells; and of a code block, its TOML table
    headers alone, as `` `[table]` ``."""
    fenced = False
    item, start = [], 0
    for number, line in enumerate(text.split('\n'), 1):
        stripped = line.strip()
        if stripped.startswith('```'):
            fenced = not fenced
            stripped = ''
        elif fenced:
            header = TOML_HEADER.match(stripped) if '[' in stripped else None
            if header:
                yield number, f'`[{header.group(1)}]`'
            continue
        boundary = not stripped or stripped[0] in '|#<'
        if item and (boundary or LIST_ITEM.match(line)):
            yield start, ' '.join(item)
            item = []
        if stripped.startswith('#'):
            yield number, None
        elif stripped.startswith('|'):
            for cell in stripped.strip('|').split('|'):
                if cell.strip() and not set(cell.strip()) <= set('-: '):
                    yield number, cell.strip()
        if boundary:
            continue
        if not item:
            start = number
        item.append(stripped)
    if item:
        yield start, ' '.join(item)


def sentences(paragraph):
    """A paragraph's clauses: split at a sentence's end or a semicolon outside code spans."""
    pieces, current = [], ''
    for part in CODE_SPLIT.split(paragraph):
        if part.startswith('`'):
            current += part
            continue
        bits = SENTENCE_END.split(part)
        current += bits[0]
        for bit in bits[1:]:
            pieces.append(current)
            current = bit
    pieces.append(current)
    return pieces


def claims(text):
    """Each default a sentence states: its line, `[table]` (None when no table was
    named in its section), the key, and the value. The key is the nearest code span
    before the value naming one: `[table] key`, or `key` of the table last named in
    the section."""
    table = None
    for number, paragraph in paragraphs_of(text):
        if paragraph is None:
            table = None
            continue
        if 'default' not in paragraph:
            for named in TABLE_SPAN.finditer(paragraph):
                table = named.group(1)
            continue
        for clause in sentences(paragraph):
            for found in CLAIM.finditer(clause):
                value = found.group(1) or found.group(2)
                before = clause[:found.start() if found.group(1) else found.start(2)]
                if not value.startswith('`') and before.rstrip().endswith('('):
                    before = before.rstrip()[:-1]
                spans = list(KEY_SPAN.finditer(before))
                if not spans or value.startswith('`['):
                    continue
                context = table
                for named in TABLE_SPAN.finditer(before[:spans[-1].start()]):
                    context = named.group(1)
                yield number, spans[-1].group(1) or context, spans[-1].group(2), value.strip('`')
            for named in TABLE_SPAN.finditer(clause):
                table = named.group(1)


def check_sentences(path, text, schemas, problems):
    where = path.relative_to(ROOT)
    for number, table, key, stated in claims(text):
        parts = [*table.split('.'), key] if table else [key]
        for schema in schemas.values():
            field = schema.at(parts)
            if not field or is_table(field) or (not table and schema.file != page_file(path)):
                continue
            value = in_key_unit(stated, key)
            if value is None:
                break
            actual = default_of(field)
            if actual is None or not same_default(value, actual):
                name = f'`[{table}] {key}`' if table else f'`{key}`'
                problems.append(f'{where}:{number}: {name} defaults to {actual or "nothing"}, not {stated}')
            break


def page_file(path):
    """The config file whose top-level keys a page's bare keys are."""
    return 'coordinator.toml' if path.stem == 'coordinator' else 'config.toml'


def key_parts(dotted):
    """A TOML dotted key's parts: `a."b.c"` → a, b.c."""
    return [quoted or bare for quoted, bare in re.findall(r'"([^"]*)"|([A-Za-z0-9_-]+)', dotted)]


def check_lines(text, schema, where, first, problems, defaults):
    """Every `key = value` line of a TOML text, commented out too, against `schema`:
    a key it takes, a value it takes; with `defaults`, an active line's value is
    its key's default where the key has one. `first` is the text's first line."""
    table = []
    for number, line in enumerate(text.split('\n'), first):
        stripped = line.strip()
        commented = stripped.startswith('#')
        body = stripped.lstrip('#').strip() if commented else stripped
        header = re.fullmatch(r'\[\[?([A-Za-z0-9_."-]+)\]\]?(?:\s+#.*)?', body)
        if header:
            table = key_parts(header.group(1))
            continue
        assign = re.match(r'([A-Za-z0-9_"-]+(?:\.[A-Za-z0-9_"-]+)*)\s*=\s*\S', body)
        if not assign:
            continue
        try:
            value = tomllib.loads(body)
        except tomllib.TOMLDecodeError:
            continue  # prose, or a value over several lines: the text is validated whole
        key = key_parts(assign.group(1))
        field = schema.at([*table, *key])
        name = f'[{".".join(table)}] {".".join(key)}' if table else '.'.join(key)
        if field is None:
            problems.append(f'{where}:{number}: {schema.file} takes no `{name}`')
            continue
        inner = value
        for part in key:
            inner = inner[part]
        problems += [f'{where}:{number}: {p}' for p in schema.validate(inner, field, name)]
        if defaults and not commented and field and default_of(field) is not None \
                and not same_default(toml_value(inner), default_of(field)):
            problems.append(f'{where}:{number}: `{name}` defaults to {default_of(field)}; '
                            f'an active line shows the default (comment out other values)')


def check_example(schemas, problems):
    """config.example.toml: valid, every key it names (commented out too) taken,
    and each active value its key's default where the key has one."""
    text = EXAMPLE.read_text()
    schema = schemas['config.toml']
    try:
        data = tomllib.loads(text)
    except tomllib.TOMLDecodeError as error:
        problems.append(f'config.example.toml: {error}')
        return
    problems += [f'config.example.toml: {p}' for p in schema.validate(data)]
    check_lines(text, schema, 'config.example.toml', 1, problems, defaults=True)


def check_pages(schemas, problems):
    for path in pages():
        text = path.read_text()
        where = path.relative_to(ROOT)
        for number, span, table, keys in mentioned_keys(text):
            if OTHER_FILES.match(table):
                continue
            for key in keys or ['']:
                if not known(schemas, table, key):
                    problems.append(f'{where}:{number}: no config key `{span}` in config.toml or coordinator.toml')
        check_tables(path, text, schemas, problems)
        check_sentences(path, text, schemas, problems)
        for line, file, body in toml_blocks(text):
            if file not in schemas:
                continue
            try:
                data = tomllib.loads(body)
            except tomllib.TOMLDecodeError as error:
                problems.append(f'{where}:{line}: {file} example: {error}')
                continue
            problems += [f'{where}:{line}: {file} example: {p}' for p in schemas[file].validate(data)]
            check_lines(body, schemas[file], where, line + 1, problems, defaults=False)


# ---------------------------------------------------------------------------

def plugin_packages():
    """The packages whose `settings_schema_is_current` writes a plugin's schema."""
    found = []
    for manifest in sorted(ROOT.glob('plugins/*/Cargo.toml')):
        sources = manifest.parent / 'src'
        if any('check_settings_schema' in path.read_text() for path in sources.rglob('*.rs')):
            found.append(tomllib.loads(manifest.read_text())['package']['name'])
    return found


def regenerate_schemas():
    """Each plugin's schema, then the config files', which fold the plugins' in."""
    slot = ROOT / 'tests/slot'
    packages = [arg for name in plugin_packages() for arg in ('-p', name)]
    commands = [
        ['cargo', 'test', '--locked', *packages, 'settings_schema_is_current'],
        ['cargo', 'test', '--locked', '-p', 'vendetta', '--bin', 'vendetta', 'config_keys::tests::config_reference_is_current'],
    ]
    for command in commands:
        if slot.exists() and shutil.which('systemd-run'):
            command = [str(slot), *command]
        subprocess.run(command, cwd=ROOT, check=True, env={**os.environ, 'UPDATE_SCHEMA': '1'})


def unshared(node):
    """`node` without its `x-shared` marks."""
    if isinstance(node, dict):
        return {k: unshared(v) for k, v in node.items() if k != 'x-shared'}
    if isinstance(node, list):
        return [unshared(v) for v in node]
    return node


def check_plugin_files(problems):
    """config.schema.json holds each docs/schema/plugins/NAME.schema.json as written."""
    named = load('config.toml')['properties']['plugins'].get('properties') or {}
    files = {path.name[:-len('.schema.json')]: path for path in PLUGINS.glob('*.schema.json')}
    for name, path in sorted(files.items()):
        own = json.loads(path.read_text())
        folded = named.get(name)
        if folded is None:
            problems.append(f'{path.relative_to(ROOT)}: Vendetta ships no plugin {name}; remove the file')
            continue
        # Less the Shared column's marks, which the config file words (a plugin's `x-shared: true`, `yes`).
        properties = {k: unshared(v) for k, v in folded['properties'].items() if k not in ('command', 'enabled', 'source')}
        if properties != unshared(own.get('properties') or {}) or folded.get('description') != own.get('description'):
            problems.append(f'docs/schema/config.schema.json is stale for {path.relative_to(ROOT)}')
    for name in sorted(set(named) - set(files)):
        problems.append(f'docs/schema/plugins/{name}.schema.json is missing')


def sync_site(check):
    """Starts the docs site's sync (its check, with `check`); `finish` waits for it:
    None when it went well, 'stale', or what went wrong."""
    bun = shutil.which('bun')
    if not bun:
        return lambda: f'bun not found: the docs site was not {"checked" if check else "synced"}'
    command = [bun, 'scripts/sync.ts', *(['--check'] if check else [])]
    process = subprocess.Popen(command, cwd=ROOT / 'website/docs', stdout=subprocess.PIPE,
                               stderr=subprocess.PIPE, text=True)

    def finish():
        _, stderr = process.communicate()
        if process.returncode:
            return 'stale' if check else stderr.strip()
        return None
    return finish


def staged():
    """Runs the staged copy of this check on the staged files, in a folder of
    their own; every other tracked file is there empty, for the links the docs
    site's sync resolves."""
    import tempfile
    git_dir = subprocess.run(['git', 'rev-parse', '--absolute-git-dir'], cwd=ROOT, check=True,
                             capture_output=True, text=True).stdout.strip()
    with tempfile.TemporaryDirectory(prefix='config-docs-') as tree:
        listed = subprocess.run(['git', 'ls-files', '-z'], cwd=ROOT, check=True, capture_output=True).stdout
        for name in listed.decode().split('\0'):
            if name:
                path = Path(tree, name)
                path.parent.mkdir(parents=True, exist_ok=True)
                path.touch()
        wanted = ['docs', 'config.example.toml', 'website/docs/src', 'website/docs/public/schema',
                  'website/docs/scripts', 'tests/config_docs.py']
        names = subprocess.run(['git', 'ls-files', '-z', '--', *wanted], cwd=ROOT, check=True,
                               capture_output=True).stdout
        subprocess.run(['git', 'checkout-index', '-f', '-z', '--stdin', f'--prefix={tree}/'], cwd=ROOT,
                       input=names, check=True)
        env = {**os.environ, 'GIT_DIR': git_dir, 'GIT_WORK_TREE': tree}
        if index := env.get('GIT_INDEX_FILE'):
            # A hook gets it relative to the checkout; the check runs in `tree`.
            env['GIT_INDEX_FILE'] = str((ROOT / index).resolve())
        return subprocess.run([sys.executable, str(Path(tree, 'tests/config_docs.py'))], cwd=tree,
                              env=env).returncode


def main():
    args = sys.argv[1:]
    if '--staged' in args:
        return staged()
    write = '--write' in args
    if write and '--no-cargo' not in args:
        regenerate_schemas()
    site = sync_site(check=True) if not write and '--no-site' not in args else None
    all_rows = {file: rows_of(file) for file in FILES}
    expected = {KEYS_PAGE: keys_page(all_rows)}
    for path in pages():
        if path == KEYS_PAGE:
            continue
        text = path.read_text()
        if GENERATED.search(text):
            expected[path] = fill(text, all_rows, path.relative_to(ROOT))
    problems = []
    for path, text in expected.items():
        current = path.read_text() if path.exists() else None
        if current == text:
            continue
        if write:
            path.write_text(text)
            print(f'wrote {path.relative_to(ROOT)}')
        else:
            problems.append(f'{path.relative_to(ROOT)} is stale')
    if write and '--no-site' not in args:
        site = sync_site(check=False)
    site = site() if site else None
    if site == 'stale':
        problems.append('the docs site\'s copies of docs/ are stale')
    elif site:
        print(f'config_docs: {site}', file=sys.stderr)
        if write:
            return 1
    for file, rows in all_rows.items():
        for row in rows:
            if not row.words:
                problems.append(f'{file}: {row.name} has no description: give its field a doc comment')
            elif re.search(r'crate::|\[`', row.words):
                problems.append(f'{file}: {row.name}: its doc comment names code; say what it sets')
    check_plugin_files(problems)
    schemas = {file: Schema(file) for file in FILES}
    check_example(schemas, problems)
    check_pages(schemas, problems)
    for problem in problems:
        print(problem, file=sys.stderr)
    if problems:
        print(f'\nFix the pages, or the config types and their doc comments, then run: {FIX}', file=sys.stderr)
        return 1
    print('configuration pages current; every key, default, and example matches config.toml\'s and coordinator.toml\'s types')
    return 0


if __name__ == '__main__':
    sys.exit(main())
