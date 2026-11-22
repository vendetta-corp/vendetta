"""What each fixture agent's terminal shows. Codes: §0 reset, §B bold, §D dim,
§R red, §G green, §Y yellow, §U blue, §M magenta, §C cyan, §W bright white, §K gray."""
CODES = {'0': '\x1b[0m', 'B': '\x1b[1m', 'D': '\x1b[2m', 'R': '\x1b[31m', 'G': '\x1b[32m', 'Y': '\x1b[33m',
         'U': '\x1b[34m', 'M': '\x1b[35m', 'C': '\x1b[36m', 'W': '\x1b[97m', 'K': '\x1b[90m'}


def ansi(text):
    out, i = '', 0
    while i < len(text):
        if text[i] == '§':
            out += CODES[text[i + 1]]
            i += 2
        else:
            out += text[i]
            i += 1
    return out + '\x1b[0m'


CLAUDE_FOOT = ['§K{rule}§0', '> ', '§K{rule}§0', '§K  {path} · {branch} · Opus 4.5§0']
OMP_FOOT = ['', '§K π {path} · {branch} · gpt-5.2-codex · 41% of context§0', '§C›§0 ']
CODEX_FOOT = ['', '§C▌§0 ', '§K  ⏎ send   ⌃J newline   ⌃T transcript   ⌃C quit§0']

TRANSCRIPTS = {
    'auth': '''
§W> The auth suite fails about one run in five on CI. Find out why and§0
§W  fix it without adding retries.§0

§W⏺§0 I'll reproduce it first, then read the failing test.

§G⏺§0 §BBash§0(cargo test auth::)
  §K⎿§0  running 13 tests
     test auth::login_sets_session_cookie ... ok
     test auth::refresh_rotates_token ... §RFAILED§0
     §K… +10 lines§0
     test result: §RFAILED§0. 12 passed; 1 failed; finished in 2.41s

§G⏺§0 §BRead§0(tests/auth/refresh.rs)
  §K⎿§0  Read 84 lines

§W⏺§0 The test reads the clock twice around the token's expiry, so a slow
  runner can cross the boundary between the two reads. That matches
  the failures only showing on CI.

§G⏺§0 §BEdit§0(src/auth/tokens.rs)
  §K⎿§0  Updated with §G9 additions§0 and §R4 removals§0

§G⏺§0 §BBash§0(cargo test auth::)
  §K⎿§0  running 13 tests
     test result: §Gok§0. 13 passed; 0 failed; finished in 0.38s

§W⏺§0 One clean run doesn't prove much for a flake. Looping it under load
  before I call it fixed.

§Y⏺§0 §BBash§0(for i in $(seq 50); do cargo test -q auth:: || break; done)
  §K⎿§0  Running… §K(38/50 · 1m 12s)§0

§Y✶ Looping the auth suite…§0 §K(3m 41s · ↓ 4.2k tokens · esc to interrupt)§0
''',
    'rate': '''
§W> Add rate limiting to the public API. Limit per API key, return 429§0
§W  with Retry-After, and leave the health checks alone.§0

 §C●§0 read §Ksrc/http/router.rs§0
 §C●§0 read §Ksrc/http/middleware/mod.rs§0
 §C●§0 grep §K"api_key" src/http§0 §K— 14 matches§0

 The router already resolves the API key in `auth_layer`, so the
 limiter can sit right after it and key on the resolved account.
 Health checks are mounted on a separate router, so they stay out.

 §C●§0 read §Kdeploy/compose.yaml§0

 The API runs as three replicas behind the load balancer, so a limit
 kept in memory would really be three times the configured rate. I
 need one decision before writing it.

 §Y?§0 §BWhere should the limiter keep its counters?§0

   §C❯ 1. Redis§0 §K(recommended)§0
        §KShared by all replicas; adds a service to deploy.§0
     2. Postgres
        §KNo new service; adds a write per request.§0
     3. In process
        §KSimplest; each replica counts on its own.§0
     4. §KType your own answer§0

 §K↑↓ choose · enter confirm · esc cancel§0
''',
    'prs': '''
§W▌ Review the open PRs and tell me which ones are safe to merge.§0

§K•§0 Ran §Cgh pr list --state open --json number,title,author§0
  §K└ 4 open pull requests§0

§K•§0 Ran §Cgh pr diff 412 && gh pr checks 412§0
  §K└ +38 -12, all checks passing§0

§K•§0 Ran §Cgh pr diff 415 && gh pr checks 415§0
  §K└ +204 -31, 1 failing: integration (postgres)§0

§K•§0 Ran §Cgh pr diff 417 && gh pr checks 417§0
  §K└ +6 -6, all checks passing§0

§K•§0 Ran §Cgh pr diff 418 && gh pr checks 418§0
  §K└ +512 -90, all checks passing§0

§K•§0 Here's where the four open PRs stand:

  §G✓§0 §B#412§0 Paginate the audit log: safe to merge.
  §G✓§0 §B#417§0 Bump tower to 0.5: safe to merge.
  §R✗§0 §B#415§0 Soft-delete accounts: integration test fails on a
    missing migration; needs a fix first.
  §Y!§0 §B#418§0 Webhook retries: tests pass, but the backoff has no
    upper bound. Worth a comment before merging.

  I didn't merge anything. Say the word and I'll merge #412 and #417.
''',
    'checkout': '''
§W> Redesign the checkout around one page: address, shipping, and§0
§W  payment together, with a summary that stays in view.§0

§G⏺§0 §BRead§0(src/routes/checkout/+page.tsx)
  §K⎿§0  Read 212 lines

§G⏺§0 §BEdit§0(src/routes/checkout/+page.tsx)
  §K⎿§0  Updated with §G146 additions§0 and §R171 removals§0

§G⏺§0 §BWrite§0(src/routes/checkout/OrderSummary.tsx)
  §K⎿§0  Wrote 74 lines

§W⏺§0 The address and shipping steps now share the page. Payment still
  mounts the old hosted form, so I'll move it to Stripe Elements.

§Y⏺§0 §BBash§0(pnpm add @stripe/react-stripe-js@3)

§Y╭──────────────────────────────────────────────────────────────────────╮§0
§Y│§0 §BBash command§0                                                         §Y│§0
§Y│§0                                                                      §Y│§0
§Y│§0   pnpm add @stripe/react-stripe-js@3                                 §Y│§0
§Y│§0   §KAdd the Stripe Elements wrapper for the payment step§0               §Y│§0
§Y│§0                                                                      §Y│§0
§Y│§0 Do you want to proceed?                                              §Y│§0
§Y│§0 §C❯ 1. Yes§0                                                             §Y│§0
§Y│§0   2. Yes, and don't ask again for §Bpnpm add§0 in this project           §Y│§0
§Y│§0   3. No, and tell Claude what to do differently §K(esc)§0                §Y│§0
§Y╰──────────────────────────────────────────────────────────────────────╯§0
''',
    'react': '''
§W▌ Upgrade atlas-web to React 19 and fix whatever that breaks.§0

§K•§0 Ran §Cpnpm up react@19 react-dom@19 @types/react@19§0
  §K└ +3 ~4 -0, done in 6.2s§0

§K•§0 Ran §Cpnpm tsc --noEmit§0
  §K└ Found 9 errors in 5 files§0

§K•§0 Most of these are the removed implicit `children` on `FC` and
  `useRef` now needing an argument. Fixing those by hand.

§K•§0 Edited §Csrc/components/Modal.tsx§0 §G(+3§0 §R-2)§0
§K•§0 Edited §Csrc/components/Tooltip.tsx§0 §G(+2§0 §R-2)§0
§K•§0 Edited §Csrc/hooks/useDebounce.ts§0 §G(+1§0 §R-1)§0
§K•§0 Edited §Csrc/routes/account/Form.tsx§0 §G(+6§0 §R-9)§0

§K•§0 Ran §Cpnpm tsc --noEmit§0
  §K└ Found 2 errors in 1 file§0

§K•§0 Two left in `Form.tsx`: the form action's type changed with
  `useActionState`. Rewriting that handler.

§C◦§0 §BWorking§0 §K(2m 08s • esc to interrupt)§0
''',
    'pg': '''
§W> Plan and rehearse the Postgres 17 upgrade on staging. Don't touch§0
§W  production.§0

 §C●§0 bash §Kpsql -c "select version()"§0
   §KPostgreSQL 15.8 on x86_64-pc-linux-gnu§0
 §C●§0 bash §Kpsql -c "select extname, extversion from pg_extension"§0
   §Kpg_stat_statements 1.10, pgcrypto 1.3, postgis 3.4.2§0

 §C●§0 bash §Kpg_upgrade --check -b /usr/lib/pg15/bin -B /usr/lib/pg17/bin§0
   §KChecking cluster versions                                ok§0
   §KChecking database connection settings                    ok§0
   §KChecking for extension updates                     §Ynotice§0
   §G*Clusters are compatible*§0

 postgis needs 3.5 on the new cluster, so I'm adding that to the
 image first. Everything else carries over unchanged.

 §C●§0 edit §Kdeploy/postgres/Dockerfile§0 §G+2§0 §R-2§0
 §C●§0 bash §Kdocker compose -f deploy/staging.yaml build postgres§0

 §C●§0 bash §Kpg_upgrade --link -j 4§0 §K(staging snapshot)§0
   §KCopying user relation files                         38/64 tables§0

 §C⠹§0 §BRehearsing on the staging snapshot…§0 §K4m 52s · esc to interrupt§0
''',
    'audit': '''
§W> Run the nightly dependency audit across the infra repo.§0

§G⏺§0 §BBash§0(cargo audit --json | jq '.vulnerabilities.count')
  §K⎿§0  0

§G⏺§0 §BBash§0(pnpm audit --prod --audit-level=moderate)
  §K⎿§0  1 moderate: postcss <8.4.31 (dev server only)

§G⏺§0 §BBash§0(trivy image atlas/postgres:15 --severity HIGH,CRITICAL -q)
  §K⎿§0  Total: 0 (HIGH: 0, CRITICAL: 0)

§W⏺§0 Audit finished, nothing urgent:

  - Rust: no advisories across 214 crates.
  - JS: one moderate in postcss, reachable only from the dev server.
    I opened a bump in §Bchore/postcss-8.5§0.
  - Images: no high or critical findings.

  Next run is tonight at the usual time.
''',
    'master': '''
§W> Get today's work moving: the flaky auth tests, the checkout redesign,§0
§W  and the Postgres upgrade rehearsal.§0

§G⏺§0 §Bvendetta§0 - list_agents()
  §K⎿§0  3 agents: Add rate limiting, Review open PRs, Nightly dependency audit

§G⏺§0 §Bvendetta§0 - create_agent(project: "atlas-api", provider: "claude")
  §K⎿§0  Started §BFix flaky auth tests§0

§G⏺§0 §Bvendetta§0 - create_agent(project: "atlas-web", provider: "claude")
  §K⎿§0  Started §BCheckout redesign§0

§G⏺§0 §Bvendetta§0 - create_agent(project: "infra", provider: "omp")
  §K⎿§0  Started §BPostgres 17 upgrade§0

§W⏺§0 All three are running. I'll tell you when one needs a decision or
  finishes.
''',
}

TRANSCRIPTS['images'] = '''
§W▌ Bump the base images to the latest patch releases.§0

§K•§0 Ran §Cgrep -rn "^FROM" deploy/§0
  §K└ 5 images across 4 Dockerfiles§0

§K•§0 Ran §Ccrane digest postgres:15.9 node:22.11-slim debian:12.8-slim§0
  §K└ 3 new digests§0

§K•§0 Edited §Cdeploy/api/Dockerfile§0 §G(+2§0 §R-2)§0
§K•§0 Edited §Cdeploy/web/Dockerfile§0 §G(+1§0 §R-1)§0
§K•§0 Edited §Cdeploy/postgres/Dockerfile§0 §G(+1§0 §R-1)§0

§K•§0 Ran §Cdocker compose -f deploy/staging.yaml build§0
  §K└ 4 images built in 2m 31s§0

§K•§0 Done. Opened §Bchore/base-images§0 with the new digests:

  §G✓§0 postgres 15.8 → 15.9
  §G✓§0 node 22.10 → 22.11
  §G✓§0 debian 12.7 → 12.8

  The staging build passes. Nothing is deployed yet.
'''

# The rate limiting agent before it asks, for a state that changes on camera.
TRANSCRIPTS['rate-working'] = TRANSCRIPTS['rate'][:TRANSCRIPTS['rate'].index(' The API runs as three replicas')] + \
    ' §C⠹§0 §BReading the deploy config…§0 §K1m 04s · esc to interrupt§0\n'

# The same agent in a 48-column pane, for the films: working, asking, and after the
# answer. The web world media/worlds/dev-hero.ts says the same words.
NARROW_HEAD = '''
§W> Add rate limiting to the public API,§0
§W  per API key.§0

 §C●§0 read §Ksrc/http/router.rs§0
 §C●§0 read §Kdeploy/compose.yaml§0

 The API runs as three replicas, so a limit
 kept in memory would be three times the
 configured rate.
'''
TRANSCRIPTS['rate-n-working'] = NARROW_HEAD + '''
 §C⠹§0 §BReading the deploy config…§0 §K1m 04s§0
'''
TRANSCRIPTS['rate-n'] = NARROW_HEAD + '''
 I need one decision before writing it.

 §Y?§0 §BWhere should the limiter keep its§0
   §Bcounters?§0

   §C❯ 1. Redis§0 §K(recommended)§0
        §KShared by all replicas§0
     2. Postgres
        §KNo new service§0
     3. In process
        §KSimplest, per replica§0

 §K↑↓ choose · enter confirm · esc cancel§0
'''
TRANSCRIPTS['rate-n-answered'] = NARROW_HEAD + '''
 I need one decision before writing it.

 §G✓§0 §BWhere should the limiter keep its§0
   §Bcounters?§0 §CRedis§0

 Redis it is. I'm writing the limiter layer
 with a sliding window per key now.

 §C●§0 edit §Ksrc/http/middleware/limit.rs§0 §G+86§0

 §C⠹§0 §BWriting the limiter…§0 §K8s§0
'''
NARROW_FOOT = ['', '§K π atlas-api · {branch}§0', '§C›§0 ']

FOOTS = {
    'auth': CLAUDE_FOOT, 'checkout': [], 'audit': CLAUDE_FOOT, 'master': CLAUDE_FOOT,
    'rate': [], 'pg': OMP_FOOT, 'prs': CODEX_FOOT, 'react': CODEX_FOOT, 'images': CODEX_FOOT,
    'rate-working': OMP_FOOT,
    'rate-n-working': NARROW_FOOT, 'rate-n': [], 'rate-n-answered': NARROW_FOOT,
}


def screen(agent_id, path, branch, with_foot=True, columns=80):
    body = TRANSCRIPTS[agent_id].strip('\n').split('\n')
    foot = [line.format(path=path, branch=branch, rule='─' * columns) for line in FOOTS[agent_id]] if with_foot else []
    lines = body + ([''] if foot and foot[0] else []) + foot
    return [ansi(line) for line in lines]
