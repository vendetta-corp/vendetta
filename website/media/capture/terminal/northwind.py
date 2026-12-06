"""The company world for the chooser stills: Ilya runs northwind, a booking tool, with a
Chief of staff over three leads and their members, as media/worlds/company.ts and
showcase.ts arrange it for the apps."""
import datetime as dt

MIN, HOUR = 60, 3600
# Each project's folder as the stills show it. A worktree names the project whose
# repository it belongs to and its branch.
PROJECT_PATHS = {'northwind': '~/projects/northwind', 'northwind-site': '~/projects/northwind-site',
                 'site-team-plan': '~/projects/site-team-plan', 'help-centre': '~/projects/help-centre', 'ops': '~/projects/ops'}
WORKTREES = {'site-team-plan': ('northwind-site', 'feat/team-plan')}
# The repositories' origins; a project is named by its main checkout's folder.
ORIGINS = {name: f'git@git.example.dev:northwind/{name}.git' for name in ('northwind', 'northwind-site', 'help-centre', 'ops')}

# id, project, tmux window, provider, title, state, seconds since last change, branch. `team` lists
# the members of a manager; `muted`, `kept` set those flags; `master` is the Master.
AGENTS = [
    dict(id='nw-master', project=None, window='Master', provider='claude', title='Master', state='idle', ago=24 * MIN, branch='main', master=True),
    dict(id='chief', project='northwind', window='chief', provider='claude', title='Chief of staff', state='idle', ago=10 * HOUR, branch='main'),
    dict(id='eng', project='northwind', window='eng-lead', provider='claude', title='Engineering lead', state='running', ago=3 * MIN, branch='main',
         team=['refund', 'calsync', 'vat', 'planmig', 'invoice']),
    dict(id='refund', project='northwind', window='refunds', provider='claude', title='Refund flow', state='running', ago=40, branch='main'),
    dict(id='calsync', project='northwind', window='calendar', provider='codex', title='Calendar sync', state='running', ago=4 * MIN, branch='main', muted=True),
    dict(id='vat', project='northwind', window='vat', provider='claude', title='VAT on exports', state='approval', ago=4 * MIN, branch='main',
         detail='Edit templates/invoice.html?'),
    dict(id='planmig', project='northwind', window='plans', provider='claude', title='Plan migration', state='input', ago=8 * MIN, branch='main',
         question=True, detail='Which customers move first?', options=['Everyone at renewal', 'New signups only', 'Everyone now, prorated']),
    dict(id='invoice', project='northwind', window='exports', provider='claude', title='Invoice exports', state='idle', ago=4 * 24 * HOUR, branch='main', kept=True),
    dict(id='growth', project='northwind-site', window='growth', provider='claude', title='Growth lead', state='idle', ago=3 * HOUR, branch='main',
         team=['pricing', 'onboard']),
    dict(id='pricing', project='site-team-plan', window='pricing', provider='claude', title='Pricing page test', state='idle', ago=HOUR + 57 * MIN, branch='feat/team-plan'),
    dict(id='onboard', project='northwind-site', window='emails', provider='omp', title='Onboarding emails', state='running', ago=6 * MIN, branch='main', muted=True),
    dict(id='support', project='help-centre', window='support', provider='claude', title='Support lead', state='running', ago=2 * MIN, branch='main',
         team=['triage', 'helpc']),
    dict(id='triage', project='help-centre', window='inbox', provider='claude', title='Inbox triage', state='input', ago=19 * MIN, branch='main',
         question=True, detail='Refund the double charge for Harbor Yoga?', options=['Refund €49', 'Offer a credit instead', 'Leave it to me']),
    dict(id='helpc', project='help-centre', window='pages', provider='codex', title='Help centre', state='idle', ago=66 * MIN, branch='main'),
    dict(id='pg17', project='ops', window='postgres', provider='omp', title='Postgres 17 upgrade', state='running', ago=23, branch='main'),
    dict(id='nightly', project='ops', window='audit', provider='claude', title='Nightly dependency audit', state='idle', ago=3 * HOUR + 12 * MIN,
         schedule='nightly-audit', branch='main'),
]
ENDED = dict(id='images', project='ops', window='Bump base images', provider='codex', title='Bump base images', state='idle',
             ago=HOUR + 26 * MIN, branch='main')

TODAY = dt.datetime.now(dt.timezone.utc).date()
# Days count from next week's Monday, so the calendar's next week (PgDn) holds them all.
MONDAY = TODAY - dt.timedelta(days=TODAY.weekday()) + dt.timedelta(days=7)


def at(day, hour):
    moment = dt.datetime.combine(MONDAY + dt.timedelta(days=day), dt.time(hour), dt.timezone.utc).isoformat()
    return {'zone': 'UTC', 'instant': moment, 'local': moment}


TASKS = [
    {'id': '1', 'hash': 'a', 'title': 'Approve the Harbor Yoga refund', 'status': 'open', 'priority': 'high',
     'project_ids': ['help-centre'], 'scheduled': at(3, 11)},
    {'id': '2', 'hash': 'b', 'title': 'Pick the team plan price', 'status': 'in_progress', 'priority': 'urgent',
     'project_ids': ['northwind-site'], 'deadline': at(4, 10)},
    {'id': '3', 'hash': 'c', 'title': 'Board call prep', 'status': 'open', 'project_ids': ['northwind'], 'scheduled': at(2, 15)},
    {'id': '4', 'hash': 'd', 'title': 'Read the Q3 churn report', 'status': 'open', 'project_ids': ['northwind'], 'scheduled': at(1, 10)},
    {'id': '5', 'hash': 'e', 'title': 'Renew the domain', 'status': 'open', 'priority': 'low', 'deadline': at(4, 17)},
    {'id': '6', 'hash': 'f', 'title': 'Payroll', 'status': 'done', 'priority': 'high', 'scheduled': at(0, 10)},
    {'id': '7', 'hash': 'g', 'title': 'Interview: support hire', 'status': 'open', 'scheduled': at(1, 14)},
    {'id': '8', 'hash': 'h', 'title': 'Write the Postgres 17 runbook', 'status': 'open', 'project_ids': ['ops']},
]
PROJECT_NAMES = {name: name for name in ('northwind', 'northwind-site', 'help-centre', 'ops')}
SCHEDULES = (
    ('nightly-audit', 'ops', 'claude', 'Run the nightly dependency audit', 'soon'),
    ('monday', 'northwind', 'claude', "Collect last week's work from each lead and report.", '0 8 * * 1'),
    ('support-inbox', 'help-centre', 'claude', 'Triage the support inbox and draft replies', '0 */2 * * *'),
)
