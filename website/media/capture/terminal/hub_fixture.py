#!/usr/bin/env python3
"""The Personal Hub's backend for captures: every snapshot is <self>.tasks.json, and no reminder is due."""
import datetime
import json
import sys
sys.stdin.read()
operation = sys.argv[-1]
if operation == 'validate-reminder':
    print(json.dumps({'eligible': False}))
elif operation == 'acknowledge-reminder':
    print(json.dumps({'ok': True}))
else:
    tasks = json.loads(open(sys.argv[0] + '.tasks.json').read())
    for task in tasks:
        if 'date' in task.get('deadline', {}):
            task['deadline']['sort_instant'] = task['deadline']['date'] + 'T23:59:59Z'
    now = datetime.datetime.now(datetime.timezone.utc).strftime('%Y-%m-%dT%H:%M:%SZ')
    print(json.dumps({'complete': True, 'errors': [], 'generation': 'g', 'enabled': True, 'reminders': [],
                      'timezone': 'UTC', 'as_of': now, 'pending': [],
                      'project_names': json.loads(open(sys.argv[0] + '.projects.json').read()),
                      'tasks': tasks}))
