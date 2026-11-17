#!/usr/bin/env python3
"""The Personal Hub's snapshot operation for screenshots, answered from <self>.tasks.json."""
import json
import sys
sys.stdin.read()
if sys.argv[-1] != 'snapshot':
    print(json.dumps({'error': 'unsupported in this fixture'}))
    sys.exit(0)
tasks = json.loads(open(sys.argv[0] + '.tasks.json').read())
print(json.dumps({'complete': True, 'timezone': 'UTC', 'pending': [],
                  'project_names': {'atlas-api': 'atlas-api', 'atlas-web': 'atlas-web', 'infra': 'infra'},
                  'tasks': tasks}))
