#!/usr/bin/env python3
"""No large files in git: every tracked file stays under 500 KiB, and nothing under
website/ is a video, audio, or archive. Those go to R2 (website/README.md, "Media").
Reads the index, so it checks what would be committed."""
import re
import subprocess
import sys

LIMIT = 500 * 1024
# Tracked before the rule, each with its own ceiling.
ALLOWED = {
    'web/src/model/vad/silero_vad_v5.onnx': 3 * 1024 * 1024,  # the voice detector's model
    'web/e2e/impact.jsonl': 8 * 1024 * 1024,  # the e2e impact map, re-recorded by its run; grows
}
MEDIA = re.compile(r'\.(mp4|m4v|mov|webm|mkv|mp3|m4a|wav|ogg|opus|aac|flac|zip|gz|tgz|xz|7z)$', re.I)


def main():
    staged = subprocess.run(['git', 'ls-files', '-z', '--stage'], capture_output=True, check=True).stdout
    entries = []
    for record in staged.split(b'\0'):
        if not record:
            continue
        meta, path = record.split(b'\t', 1)
        mode, oid, _ = meta.split(b' ')
        if mode != b'160000':  # submodules have no blob
            entries.append((oid.decode(), path.decode()))
    sizes = subprocess.run(['git', 'cat-file', '--batch-check=%(objectsize)'], capture_output=True, check=True,
                           input=''.join(f'{oid}\n' for oid, _ in entries).encode()).stdout.decode().split()
    problems = []
    for (_, path), size in zip(entries, sizes):
        size = int(size)
        if size > ALLOWED.get(path, LIMIT):
            problems.append(f'{path}: {size} bytes, over {ALLOWED.get(path, LIMIT)}')
        elif path.startswith('website/') and MEDIA.search(path):
            problems.append(f'{path}: media in git')
    if problems:
        print('Large files belong in R2 (website/README.md, "Media"), not git:', file=sys.stderr)
        print('\n'.join(problems), file=sys.stderr)
        sys.exit(1)
    print(f'large_files: {len(entries)} tracked files, none over {LIMIT} bytes')


if __name__ == '__main__':
    main()
