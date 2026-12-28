#!/usr/bin/env python3
"""The worker's and messaging's costs under an owned load.

The load: an owned tmux server with fixture OMP agents, hundreds of exited conversations
with transcripts, managed agents, the ntfy and speech plugins, and a paired app. It
never touches the owner's state.

It times control methods, transcription through the speech service, the app's pairing,
snapshot, actions and reconnects; then, with one app connected, the worker tree's CPU,
memory and launches while idle and while agents run, how long a finished reply takes to
reach the app, and what each app frame type cost on the wire.

Usage, after cargo build --profile itest --locked (or --release, naming target/release):
    python3 tests/server_bench.py [BINARY_DIR] [--agents N] [--history N] [--running N]
                                  [--managed N] [--seconds S] [--no-extra] [--keep]
                                  [--prose] [--claude-records N] [--claude-beat S] [--peer] [--scan-ms MS]
                                  [--strace THREAD] [--perf THREAD] [--processes N] [--counts]
                                  [--lifecycle N] [--peer-polls HZ] [--listers HZ]
                                  [--connections N] [--runtimes N] [--dir PATH] [--router-trace MS]
                                  [--probe N] [--futex] [--settle S] [--heap PATH]
Run it under `tests/slot --integration`, before and after a change; windows of 300 s or
more keep status bursts from phase-locking with the worker's scan grid.

--prose writes transcripts of varied words, which compress as real replies do (the
default repeats one phrase, which deflate erases). --claude-records N keeps N native
Claude status records rewritten with only their heartbeat changing, every
--claude-beat seconds (2, as Claude's helpers do; 0.25 as they did before). --peer adds a person (tests/people.py) linked to the
bench's worker, so it serves a peer while the windows run. --scan-ms sets the worker's
agent discovery cadence (VENDETTA_TEST_AGENT_SCAN_MS) to compare cadences. --strace
THREAD counts the syscalls of the worker's threads so named over the idle window
(with sudo -n); strace slows what it traces, so that run's CPU is not comparable.
--counts counts, with sudo -n strace, the worker's opens of /proc/PID/stat, stats (of
history files apart), directory reads, connects, all counted calls, and the tmux clients the
terminal plugin runs: per idle minute, and
for the median request of list_agents, list_history, read_agent_messages, read_agent_progress,
idle_agent_status, and the caller plugin's overview, deletions_list and list_projects, on the
thread that answers it, until its answer. They vary far less between machines
than times do: tests/perf/nightly.py holds them to baselines.
--perf THREAD samples where those threads spend their time while agents run; give it
the itest build (target/itest), which keeps symbols (with sudo -n, as --strace).
--probe N times list_agents, list_history and teams on N connections of their own, 10 calls a
second each, through every window, and prints their p50 and p99: what concurrent callers wait.
--processes N starts N idle processes, so each scan of /proc walks as many as a busy
desktop's. --lifecycle N keeps N deletion requests. --peer-polls HZ (with --peer) has the
person's side open a link connection and list agents HZ times a second, as a person's
worker resolving a stale handle does. --listers HZ has one process subscribe on a
connection and list agents and history on another HZ times a second, as the app does.
--history-readers HZ has one subscribed connection read the whole history HZ times a second.
--readers HZ has one subscribed connection read one agent's messages, progress, idle status
and info in turn, HZ reads a second, as the owner's busiest connections do.
--runtimes N starts N idle Python processes, which discovery checks as it would an agent's runtime.
It also times an idle agent's state changes reaching the app while others run. --dir PATH
puts the owned state directory on that disk, where messaging's saves pay its fsync costs.
--router-trace MS prints the app router's ticks over MS, by phase and control method.
--futex counts the worker's futex calls over each window (sudo -n perf). The worker's memory
(PSS, anonymous, glibc's main heap and other arenas' heaps) is printed as agents run and, with
--settle S, S seconds after the load stops; --heap PATH writes worker_memory's report then.
--connections N opens N more subscribed connections that each list agents once, and prints
the worker's threads, memory and context switches a second before and after, idle.
"""
import argparse
import base64
import collections
import hashlib
import json
import os
from pathlib import Path
import random
import re
import shutil
import statistics
import struct
import subprocess
import sys
import tempfile
import threading
import time
import zlib

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from app_transport import Client as BaseClient, wait_for, free_port  # noqa: E402
from fixtures import build  # noqa: E402

ROOT = Path(__file__).resolve().parent.parent
BOOT = Path('/proc/sys/kernel/random/boot_id').read_text().strip()


class Client(BaseClient):
    """The app client, counting what each frame type costs on the wire."""

    def __init__(self, port):
        super().__init__(port)
        self.wire = collections.Counter()
        self.json = collections.Counter()
        self.count = collections.Counter()
        # Set once a hello asked for the deflate stream and the first frame agreed.
        self.inflater = None
        self.streams = False
        # Called with each frame received, a batch's events one by one.
        self.on_frame = None

    def receive(self):
        frame = super().receive()
        if self.on_frame:
            self.on_frame(frame)
        return frame

    def hello(self, token, stream):
        """Opens the session, with the deflate stream when `stream`."""
        self.streams = stream
        self.send({'type': 'hello', 'token': token, **({'deflate': 'stream'} if stream else {})})

    def frame(self):
        while True:
            first, second = self.read_exact(2)
            opcode = first & 0x0F
            size = second & 0x7F
            if size == 126:
                size = struct.unpack('!H', self.read_exact(2))[0]
            elif size == 127:
                size = struct.unpack('!Q', self.read_exact(8))[0]
            payload = self.read_exact(size)
            if opcode in (0x1, 0x2):
                if opcode == 0x1:
                    text = payload
                elif self.inflater:
                    text = self.inflater.decompress(payload + b'\0\0\xff\xff')
                else:
                    text = zlib.decompress(payload, -15)
                frame = json.loads(text)
                if self.streams and not self.inflater and frame.get('type') in ('welcome', 'snapshot'):
                    assert frame.get('features', {}).get('deflate_stream'), 'the stream was refused'
                    self.inflater = zlib.decompressobj(-15)
                kinds = [event.get('type') for event in frame['events']] if frame.get('type') == 'events' else [frame.get('type')]
                kind = frame.get('type') if len(kinds) != 1 else kinds[0]
                self.wire[kind] += size
                self.json[kind] += len(text)
                self.count[kind] += 1
                return frame
            if opcode == 0x8:
                return {'type': 'closed'}
            if opcode == 0x9:
                self.sock.sendall(bytes([0x8A, 0x80 | len(payload)]) + b'\0\0\0\0' + payload)


def throttled(port, rate, delay):
    """A local port whose connections reach `port` with what comes back paced to `rate`
    bytes a second and `delay` seconds late, as over a phone's slow link."""
    import queue
    import socket
    listener = socket.socket()
    listener.bind(('127.0.0.1', 0))
    listener.listen()

    def down(upstream, client):
        due = queue.Queue()

        def read():
            try:
                while chunk := upstream.recv(16384):
                    due.put((time.monotonic() + delay, chunk))
            except OSError:
                pass
            due.put((0, b''))
        threading.Thread(target=read, daemon=True).start()
        try:
            while True:
                at, chunk = due.get()
                if not chunk:
                    break
                time.sleep(max(0, at - time.monotonic()))
                for start in range(0, len(chunk), 1024):
                    client.sendall(chunk[start:start + 1024])
                    time.sleep(min(1024, len(chunk) - start) / rate)  # sleep-ok: the stand-in link's rate
        except OSError:
            pass
        client.close()

    def up(client, upstream):
        try:
            while chunk := client.recv(16384):
                upstream.sendall(chunk)
        except OSError:
            pass
        upstream.close()

    def serve():
        while True:
            client, _ = listener.accept()
            upstream = socket.create_connection(('127.0.0.1', port))
            threading.Thread(target=down, args=(upstream, client), daemon=True).start()
            threading.Thread(target=up, args=(client, upstream), daemon=True).start()
    threading.Thread(target=serve, daemon=True).start()
    return listener.getsockname()[1]


# A pane process that names itself `omp` and waits.
RAW = '''import ctypes, os, sys, time
ctypes.CDLL(None).prctl(15, sys.argv[1].encode(), 0, 0, 0)
open(sys.argv[2], 'w').close()
while True:
    time.sleep(3600)
'''

# A plugin that times transcription through the services route when the bench asks.
CALLER = r'''
import base64, json, os, socket, sys, time
control = socket.socket(socket.AF_UNIX); control.connect(os.environ["VENDETTA_CONTROL_SOCKET"])
stream = control.makefile()
n = [0]
def call(method, params):
    n[0] += 1
    control.sendall((json.dumps({"type": "request", "id": n[0], "method": method, "params": params}) + "\n").encode())
    while True:
        frame = json.loads(stream.readline())
        if frame.get("type") == "response" and frame["id"] == n[0]:
            return frame
call("hello", {"plugin": "caller", "protocol": 1})
call("report_health", {"state": "running"})
root = sys.argv[1]
while True:
    trigger = os.path.join(root, "transcribe-go")
    if os.path.exists(trigger):
        size = int(open(trigger).read())
        os.remove(trigger)
        audio = base64.b64encode(open(os.path.join(root, "audio.wav"), "rb").read()).decode()
        times = []
        for i in range(size):
            t = time.perf_counter()
            r = call("service_call", {"service": "speech", "method": "transcribe", "args": {"audio": audio}})
            times.append((time.perf_counter() - t) * 1000)
        open(os.path.join(root, "transcribe-out.json"), "w").write(json.dumps({"times": times, "last": r}))
    trigger = os.path.join(root, "call-go")
    if os.path.exists(trigger):
        ask = json.loads(open(trigger).read())
        os.remove(trigger)
        times = []
        for i in range(ask["n"]):
            t = time.perf_counter()
            r = call(ask["method"], ask["params"])
            times.append((time.perf_counter() - t) * 1000)
        out = os.path.join(root, "call-out.json")
        open(out + ".tmp", "w").write(json.dumps({"times": times, "last": r}))
        os.replace(out + ".tmp", out)
    time.sleep(0.05)
'''

WORDS = ('the worker scans proc and tmux for agents then lists each one with its state and title while '
         'the router reads transcripts sends progress to the app and checks idle agents before it stops '
         'any of them a reply reaches the phone after the hub emits an event for its chat').split()
RANDOM = random.Random(7)


def key(kind, *values):
    """A length-prefixed identity key, as the core forms them."""
    return f'vendetta:{kind}:v1' + ''.join(f'/{len(v)}:{v}' for v in values)


def prose(words):
    """Varied text, as an agent's response is: not something deflate erases."""
    return ' '.join(RANDOM.choice(WORDS) for _ in range(words)) + f' {RANDOM.random():.6f}'


def start_of(pid):
    return Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[19]


def cpu(pid):
    fields = Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()
    # Reaped children too: tmux clients and transcription commands.
    return sum(int(fields[i]) for i in (11, 12, 13, 14)) / os.sysconf('SC_CLK_TCK')


def pss(pid, field='Pss'):
    """A process's proportional memory in MB: `field` Pss, or Pss_Anon (its heap and
    stacks) or Pss_File (its code and mapped files)."""
    try:
        for line in Path(f'/proc/{pid}/smaps_rollup').read_text().splitlines():
            if line.startswith(f'{field}:'):
                return int(line.split()[1]) / 1024
    except OSError:
        pass
    return 0.0


def arenas(pid):
    """The resident MB of glibc's main heap and of its other arenas' heaps
    (anonymous mappings 64 MB aligned), and how many of those there are."""
    main = other = count = 0
    start = name = None
    try:
        for line in Path(f'/proc/{pid}/smaps').read_text().splitlines():
            head = line.split()
            if '-' in head[0] and not head[0].endswith(':'):
                start, name = head[0].split('-')[0], (head[5] if len(head) > 5 else '')
            elif head[0] == 'Rss:':
                kb = int(head[1])
                if name == '[heap]':
                    main += kb
                elif not name and int(start, 16) % (64 << 20) == 0 and kb:
                    other += kb
                    count += 1
    except OSError:
        pass
    return main / 1024, other / 1024, count


def memory_line(label, pid):
    main, other, count = arenas(pid)
    threads = len(list(Path(f'/proc/{pid}/task').iterdir()))
    print(f'worker memory {label}: PSS {pss(pid):.1f} MB  PSS anon {pss(pid, "Pss_Anon"):.1f} MB  '
          f'main heap {main:.1f} MB  {count} arena heaps {other:.1f} MB  threads {threads}')


def heap_report(control, path):
    report = control.call('worker_memory', {'top': 80})
    path.write_text(json.dumps(report, indent=1))
    print(f'heap report {path}: in use {report["in_use"] / 2**20:.1f} MB  free {report["free"] / 2**20:.1f} MB  '
          f'mapped {report["mapped"] / 2**20:.1f} MB')


def footprint(pid):
    """Threads, RSS and PSS in MB, and context switches of `pid`'s threads."""
    tasks = list(Path(f'/proc/{pid}/task').iterdir())
    switches = 0
    for task in tasks:
        try:
            for line in (task / 'status').read_text().splitlines():
                if 'ctxt_switches' in line:
                    switches += int(line.split()[1])
        except OSError:
            pass
    rss = next(int(line.split()[1]) for line in Path(f'/proc/{pid}/status').read_text().splitlines()
               if line.startswith('VmRSS:')) / 1024
    return len(tasks), rss, pss(pid), switches


def connections_cost(pid, env, count, settle=10, history=False, heap=None):
    """Opens `count` connections that subscribe to agents and history and list
    agents once, as the apps' do, and with `history` the history too, and prints
    what they cost the worker while they sit idle: threads, memory, and context
    switches a second; with `history`, again once they idled past a minute."""
    def idle_switches():
        start = footprint(pid)
        time.sleep(settle)  # sleep-ok: the idle window measured
        end = footprint(pid)
        return end, (end[3] - start[3]) / settle
    before, rate_before = idle_switches()
    clients = []
    for index in range(count):
        client = owned_worker.Control(env, f'bench-connection-{index}')
        client.call('subscribe', {'topics': ['agents', 'history']})
        client.call('list_agents')
        if history:
            client.call('list_history')
        clients.append(client)
    after, rate_after = idle_switches()
    print(f'{count} connections: threads {before[0]} -> {after[0]}, RSS {before[1]:.1f} -> {after[1]:.1f} MB, '
          f'PSS {before[2]:.1f} -> {after[2]:.1f} MB ({(after[2] - before[2]) * 1024 / count:.0f} KB each), '
          f'context switches {rate_before:.0f} -> {rate_after:.0f}/s')
    if heap:
        heap_report(clients[0], heap.with_suffix('.connections.json'))
    if history:
        time.sleep(65)  # sleep-ok: past the worker's one minute before an idle connection lets go
        idled = footprint(pid)
        print(f'{count} connections idle past a minute: RSS {idled[1]:.1f} MB, PSS {idled[2]:.1f} MB '
              f'({(idled[2] - before[2]) * 1024 / count:.0f} KB each)')
    for client in clients:
        client.socket.close()
    closed, _ = idle_switches()
    print(f'{count} connections closed: threads {closed[0]}, RSS {closed[1]:.1f} MB, PSS {closed[2]:.1f} MB')


def concurrent_readers_check(pid, env, expected_agents, count=8):
    """Has `count` subscribed connections call `list_agents` together behind
    a barrier and checks single-flight keeps /proc read syscalls near one scan."""
    def syscr():
        for line in Path(f'/proc/{pid}/io').read_text().splitlines():
            if line.startswith('syscr:'):
                return int(line.split()[1])
        return 0

    clients = [owned_worker.Control(env, f'bench-sf-{i}') for i in range(count)]
    try:
        for client in clients:
            client.call('subscribe', {'topics': ['agents']})
        # Prime one scan to measure single-scan syscr, then let recent_read (2.25 s) expire.
        before_one = syscr()
        assert len(clients[0].call('list_agents')['agents']) == expected_agents
        single = syscr() - before_one
        time.sleep(2.5)  # sleep-ok: expire recent_read before the concurrent burst

        barrier = threading.Barrier(count)
        counts = []
        lock = threading.Lock()

        def read(client):
            barrier.wait()
            n = len(client.call('list_agents')['agents'])
            with lock:
                counts.append(n)

        threads = [threading.Thread(target=read, args=(c,)) for c in clients]
        before_burst = syscr()
        started = time.perf_counter()
        for t in threads:
            t.start()
        for t in threads:
            t.join()
        elapsed_ms = (time.perf_counter() - started) * 1000
        burst = syscr() - before_burst
        assert counts == [expected_agents] * count, f'concurrent list_agents mismatch: {counts}'
        print(f'concurrent readers ({count}): single syscr={single}, burst syscr={burst}, wall={elapsed_ms:.1f} ms')
        # Single-flight should keep the burst well below count * single (allow 1 background scan).
        assert burst <= max(single * 3, single + 5000), (
            f'concurrent readers triggered multiple scans: single={single}, burst={burst}'
        )
    finally:
        for client in clients:
            client.socket.close()


def tree_cpu(root):
    """CPU seconds of root and each descendant, and their names."""
    children = collections.defaultdict(list)
    for stat in Path('/proc').glob('[0-9]*/stat'):
        try:
            parent = int(stat.read_text().rsplit(')', 1)[1].split()[1])
        except (OSError, ValueError, IndexError):
            continue
        children[parent].append(int(stat.parent.name))
    total, pending, names = {}, [root], {}
    while pending:
        pid = pending.pop()
        try:
            total[pid] = cpu(pid)
            names[pid] = Path(f'/proc/{pid}/comm').read_text().strip()
        except OSError:
            continue
        pending.extend(children[pid])
    return total, names


def wakeups(pids):
    """How often each thread of `pids` went to sleep, and so woke, since it started. All of a
    process's threads: its own /proc/PID/status counts the first alone."""
    total = {}
    for pid in pids:
        for status in Path(f'/proc/{pid}/task').glob('*/status'):
            try:
                lines = dict(line.split(':', 1) for line in status.read_text().splitlines())
                total[(pid, status.parent.name, lines['Name'].strip())] = int(lines['voluntary_ctxt_switches'])
            except (OSError, KeyError, ValueError):
                continue
    return total


def thread_cpu(pids, names):
    """CPU seconds of each thread of `pids`, by process and thread name."""
    total = collections.Counter()
    for pid in pids:
        try:
            tasks = list(Path(f'/proc/{pid}/task').iterdir())
        except OSError:
            continue
        for task in tasks:
            try:
                comm = (task / 'comm').read_text().strip()
                fields = (task / 'stat').read_text().rsplit(')', 1)[1].split()
            except OSError:
                continue
            total[(names[pid], comm)] += (int(fields[11]) + int(fields[12])) / os.sysconf('SC_CLK_TCK')
    return total


def churn_claude_records(state, pids, beat, stop):
    """Native Claude records rewritten every `beat` seconds, only their
    heartbeat changing, as Claude's helpers do between real transitions. Each is of
    a running process of `pids`: the worker takes a gone one's for an agent that
    exited, and would journal it and delete its file again after every rewrite."""
    records = []
    for i, pid in enumerate(pids):
        start, helper, helper_start = start_of(pid), 4_200_000 + i, str(6000 + i)
        path = state / f'claude-native-{pid}-{start}-{helper}-{helper_start}.json'
        records.append((path, dict(provider='claude', pid=pid, process_start=start, session_id=f'claude-{i}',
                                   state='idle', detail='claude-native-idle', updated_ms=int(time.time() * 1000))))
    while not stop.is_set():
        for path, record in records:
            record['heartbeat_ms'] = int(time.time() * 1000)
            temporary = path.with_suffix('.tmp')
            temporary.write_text(json.dumps(record))
            temporary.chmod(0o600)
            temporary.replace(path)
        stop.wait(beat)


def message(role, text, stop='stop'):
    body = {'role': role, 'content': [{'type': 'text', 'text': text}]}
    if role == 'assistant':
        body['stopReason'] = stop
    return json.dumps({'type': 'message', 'message': body}) + '\n'


# Whether transcripts hold varied prose (--prose) or one repeated phrase.
PROSE = [False]


def transcript(path, session_id, cwd, turns):
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open('w') as out:
        out.write(json.dumps({'type': 'session', 'id': session_id, 'cwd': cwd, 'title': f'Title {session_id}'}) + '\n')
        for turn in range(turns):
            if PROSE[0]:
                out.write(message('user', f'prompt {turn} ' + prose(30)))
                out.write(message('assistant', f'answer {turn} ' + prose(170)))
            else:
                out.write(message('user', f'prompt {turn} ' + 'x' * 200))
                out.write(message('assistant', f'answer {turn} ' + 'lorem ipsum dolor sit amet ' * 40))


def write_record(state, record):
    path = state / f'{record["pid"]}.json'
    path.with_suffix('.tmp').write_text(json.dumps(record))
    path.with_suffix('.tmp').replace(path)


def wav(seconds, rate=16000):
    frames = RANDOM.randbytes(seconds * rate * 2)
    return (b'RIFF' + struct.pack('<I', 36 + len(frames)) + b'WAVEfmt '
            + struct.pack('<IHHIIHH', 16, 1, 1, rate, rate * 2, 2, 16) + b'data' + struct.pack('<I', len(frames)) + frames)


def extra_config(root):
    (root / 'audio.wav').write_bytes(wav(60))
    (root / 'transcribe.sh').write_text('#!/bin/sh\ncat >/dev/null\necho bench words\n')
    (root / 'transcribe.sh').chmod(0o755)
    (root / 'caller.py').write_text(CALLER)
    return (f'[plugins.ntfy]\nurl = "http://127.0.0.1:9/bench"\n'
            f'[plugins.speech.transcription]\nprovider = "command"\ncommand = ["{root}/transcribe.sh"]\n'
            f'[plugins.caller]\ncommand = ["{sys.executable}", "{root}/caller.py", "{root}"]\n')


# What --counts counts: the worker's opens, stats and directory reads, by what they touch.
COUNTED = ('openat', 'statx', 'newfstatat', 'getdents64', 'readlink', 'connect')
# How a request arrives and its answer leaves.
RECEIVED = ('recvfrom', 'recvmsg', 'read')
SENT = ('sendto', 'sendmsg', 'write', 'writev')


def traced(worker, action, method, connection=None):
    """The worker's counted syscalls for each request for `method` while
    `action` runs, on any connection or on the worker's descriptors
    `connection` alone: a list of {kind: count}, one per request, counted on
    the thread that read it from its arrival to its answer's write on that
    descriptor, or to that thread's next request."""
    out = Path(tempfile.mkdtemp(prefix='vt-c-')) / 'trace'
    tracer = subprocess.Popen(['sudo', '-n', 'strace', '-qq', '-f', '-ttt', '-s', '120',
                               '-e', 'trace=' + ','.join(COUNTED + RECEIVED + SENT), '-o', str(out),
                               '-p', str(worker.pid)],
                              stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)
    wait_for(lambda: out.exists() or tracer.poll() is not None, 'strace attached', timeout=30)
    assert tracer.poll() is None, tracer.communicate()[1]
    time.sleep(1.5)  # sleep-ok: strace attaches to every thread before the counted action
    action()
    subprocess.run(['sudo', '-n', 'kill', '-INT', str(tracer.pid)], capture_output=True)
    tracer.communicate(timeout=60)
    asked = re.compile(r'method\\*"\s*:\s*\\*"' + method + r'\\*"')
    request = re.compile(r'\s*[\d.]+ (?:<\.\.\. )?(' + '|'.join(RECEIVED) + r')(?:\(| resumed>)(\d+)?')
    sent = re.compile(r'\s*[\d.]+ (?:' + '|'.join(SENT) + r')\((\d+),')
    requests, current, reading = [], {}, {}
    for line in out.read_text(errors='replace').splitlines():
        tid, _, line = line.partition(' ')
        # A request's read, whole or resumed after another thread's line: any
        # request ends the one its thread was answering.
        read = request.match(line)
        if read and read.group(2) and line.endswith('<unfinished ...>'):
            reading[tid] = read.group(2)
            continue
        if read and 'method' in line:
            current.pop(tid, None)
            fd = read.group(2) or reading.pop(tid, '')
            if asked.search(line) and (connection is None or int(fd or -1) in connection):
                current[tid] = (fd, collections.Counter())
                requests.append(current[tid][1])
            continue
        write = sent.match(line)
        if write and tid in current and write.group(1) == current[tid][0]:
            current.pop(tid)
            continue
        match = re.match(r'\s*[\d.]+ (\w+)\((?:AT_FDCWD, |-?\d+, )?(?:"([^"]*)")?', line)
        if not match:
            continue
        call, path = match.group(1), match.group(2) or ''
        if tid not in current or call not in COUNTED:
            continue
        counts = current[tid][1]
        counts['all'] += 1
        if call == 'openat' and re.fullmatch(r'/proc/\d+/stat', path):
            counts['proc_stat'] += 1
        elif path.startswith('/proc/'):
            counts['proc_other'] += 1
        if call in ('statx', 'newfstatat'):
            counts['stat'] += 1
            if '/history/' in path or path.endswith('.jsonl'):
                counts['history_stat'] += 1
        if call == 'getdents64':
            counts['getdents'] += 1
        if call == 'connect':
            counts['connect'] += 1
    assert requests, f'no request for {method} seen'
    return requests


def terminal_execs(worker, pane=None):
    """Starts counting the programs the tmux terminal plugin runs (each a tmux
    client), or only those reading `pane`; the returned stop gives how many ran."""
    _, names = tree_cpu(worker.pid)
    plugin = next(pid for pid, name in names.items() if name == 'vendetta-termin')
    out = Path(tempfile.mkdtemp(prefix='vt-x-')) / 'trace'
    tracer = subprocess.Popen(['sudo', '-n', 'strace', '-qq', '-f', '-e', 'trace=execve',
                               '-o', str(out), '-p', str(plugin)],
                              stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)
    wait_for(lambda: out.exists() or tracer.poll() is not None, 'strace attached', timeout=30)
    assert tracer.poll() is None, tracer.communicate()[1]

    def stop():
        subprocess.run(['sudo', '-n', 'kill', '-INT', str(tracer.pid)], capture_output=True)
        tracer.communicate(timeout=60)
        # One per program run: a PATH search tries, and fails, many before it.
        # A pane's viewers are read from the list of every client, which names no pane.
        named = (f'"{pane}"', '"list-clients"') if pane else ('',)
        return sum(' execve(' in line and line.endswith(' = 0') and any(name in line for name in named)
                   for line in out.read_text(errors='replace').splitlines())
    return stop


def idle_counts(worker, seconds=20):
    """The worker's counted syscalls, every thread, over `seconds` idle."""
    out = Path(tempfile.mkdtemp(prefix='vt-c-')) / 'trace'
    tracer = subprocess.Popen(['sudo', '-n', 'strace', '-qq', '-f', '-ttt', '-e', 'trace=' + ','.join(COUNTED),
                               '-o', str(out), '-p', str(worker.pid)],
                              stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)
    wait_for(lambda: out.exists() or tracer.poll() is not None, 'strace attached', timeout=30)
    assert tracer.poll() is None, tracer.communicate()[1]
    time.sleep(1.5)  # sleep-ok: strace attaches to every thread before the counted window
    execs = terminal_execs(worker)
    started = time.time()
    time.sleep(seconds)  # sleep-ok: the idle window measured
    ended = time.time()
    counts = collections.Counter(tmux=execs())
    subprocess.run(['sudo', '-n', 'kill', '-INT', str(tracer.pid)], capture_output=True)
    tracer.communicate(timeout=60)
    for line in out.read_text(errors='replace').splitlines():
        match = re.match(r'\d+\s+([\d.]+) (\w+)\((?:AT_FDCWD, |-?\d+, )?(?:"([^"]*)")?', line)
        if not match or not started <= float(match.group(1)) <= ended:
            continue
        call, path = match.group(2), match.group(3) or ''
        counts['all'] += 1
        if call == 'openat' and re.fullmatch(r'/proc/\d+/stat', path):
            counts['proc_stat'] += 1
        elif path.startswith('/proc/'):
            counts['proc_other'] += 1
        if call in ('statx', 'newfstatat'):
            counts['stat'] += 1
            if '/history/' in path or path.endswith('.jsonl'):
                counts['history_stat'] += 1
        if call == 'getdents64':
            counts['getdents'] += 1
        if call == 'connect':
            counts['connect'] += 1
    return counts, ended - started


def serving_descriptors(worker, connect):
    """The connection `connect` opens and the worker's descriptors of it: the
    socket the worker holds that it did not before. Idle connections wait in
    one poller and any control-connection thread answers each request."""
    def sockets():
        held = {}
        for fd in Path(f'/proc/{worker.pid}/fd').iterdir():
            try:
                target = os.readlink(fd)
            except OSError:
                continue
            if target.startswith('socket:'):
                held.setdefault(target, set()).add(int(fd.name))
        return held
    for _ in range(5):
        before = sockets()
        connection = connect()
        connection.call('list_agents')
        new = {inode: fds for inode, fds in sockets().items() if inode not in before}
        if len(new) == 1:
            return connection, new.popitem()[1]
        # Another connection came or went meanwhile.
        connection.socket.close()
    raise AssertionError(f'expected one new socket in the worker, found {new}')


def count_calls(env, control, root, worker, extra):
    """--counts: what the worker reads while idle, per minute, and per call of
    its hot reads above that, printed as `counts ...: kind=value` lines."""
    idle, seconds = idle_counts(worker)
    print('counts idle per minute: ' + '  '.join(f'{kind}={60 * idle.get(kind, 0) / seconds:.0f}'
                                                 for kind in KINDS + ('tmux',)))
    # Control calls on a connection of their own, traced on the thread that answers each;
    # its handles are its own.
    counted, descriptors = serving_descriptors(worker, lambda: owned_worker.Control(env, 'counts'))
    listed = counted.call('list_agents')['agents'][0]
    first = listed['id']
    calls = [('list_agents', None), ('list_history', None), ('read_agent_messages', {'id': first}),
             ('read_agent_progress', {'id': first}), ('idle_agent_status', {'id': first})]
    n = 10
    # A supervised plugin's reads, as the app and messaging make them: the caller plugin's.
    supervised = [('overview', None), ('deletions_list', None), ('list_projects', None)]
    for method, params in calls + (supervised if extra else []):
        if method in dict(supervised):
            # The caller plugin's connection: whichever thread received each request.
            requests = traced(worker, lambda: plugin_timed(root, method, params, n=n), method)
            tmux = None
        else:
            # The tmux clients that name the agent's pane: the scheduler's idle checks of
            # other agents run tmux too.
            execs = terminal_execs(worker, listed['pane']) if params else None
            requests = traced(worker, lambda: [counted.call(method, params) for _ in range(n)], method, descriptors)
            tmux = execs() / n if execs else None
        # The median request: a listing kept for a moment makes most calls cheap and some
        # dear, and a lost reuse moves the median.
        print(f'counts per call {method}: ' + '  '.join(
            f'{kind}={statistics.median(r.get(kind, 0) for r in requests):.0f}' for kind in KINDS)
            + ('' if tmux is None else f'  tmux={tmux:.1f}'))


KINDS = ('all', 'proc_stat', 'proc_other', 'stat', 'history_stat', 'getdents', 'connect')


def probe(env, name, done, times, hz=10):
    """Times list_agents, list_history and teams in turn on its own connection,
    `hz` calls a second, until `done`."""
    client = owned_worker.Control(env, name)
    methods = ('list_agents', 'list_history', 'teams')
    turn = 0
    while not done.wait(1 / hz):
        method = methods[turn % len(methods)]
        turn += 1
        started = time.perf_counter()
        client.call(method)
        times[method].append(1000 * (time.perf_counter() - started))
    client.socket.close()


def timed(control, method, params=None, n=10, label=None):
    times = []
    for _ in range(n):
        started = time.perf_counter()
        result = control.call(method, params)
        times.append(1000 * (time.perf_counter() - started))
    times.sort()
    return (f'{label or method:28s} median {statistics.median(times):7.1f} ms  min {times[0]:7.1f}  '
            f'max {times[-1]:7.1f}  bytes {len(json.dumps(result))}')


def plugin_timed(root, method, params=None, n=10):
    """`timed` for owner-only methods, called by the caller plugin, which the
    worker supervises: the bench itself may run inside an agent's session."""
    out = root / 'call-out.json'
    out.unlink(missing_ok=True)
    (root / 'call-go').write_text(json.dumps({'method': method, 'params': params or {}, 'n': n}))
    wait_for(out.exists, f'{method} timings', timeout=120)
    data = json.loads(out.read_text())
    assert data['last'].get('error') is None, data['last']
    times = sorted(data['times'])
    return (f'{method:28s} median {statistics.median(times):7.1f} ms  min {times[0]:7.1f}  '
            f'max {times[-1]:7.1f}  bytes {len(json.dumps(data["last"].get("result")))}')


def transcribe_bench(control, root, n=10):
    """60 s of 16 kHz WAV (1.9 MB, 2.6 MB base64) through the speech service."""
    out = root / 'transcribe-out.json'
    wait_for(lambda: 'speech' in json.dumps(control.call('services')), 'speech service', timeout=30)
    (root / 'transcribe-go').write_text(str(n))
    def written():
        try:
            return json.loads(out.read_text())
        except (OSError, ValueError):
            return None
    data = wait_for(written, 'transcribe timings', timeout=120)
    times = sorted(data['times'])
    print(f'{"transcribe (service)":28s} median {statistics.median(times):7.1f} ms  min {times[0]:7.1f}  '
          f'max {times[-1]:7.1f}  {str(data["last"])[:120]}')


def chooser_idle(binary, root, env, seconds):
    """What an open chooser costs while nothing changes, its preview on a still pane. Read once a key's ten seconds are over: until then it draws every pass."""
    tmux = ['tmux', '-S', str(root / 'tmux.sock')]
    config = root / 'chooser.toml'
    config.write_text('icons = "text"\n' + owned_worker.tmux_table(root / 'tmux.sock') + '[tui]\nview = "all"\n'
                      + owned_worker.TREE_LAYOUT)
    pane, pid = subprocess.check_output(
        [*tmux, 'new-session', '-d', '-s', 'zz-chooser', '-x', '200', '-y', '50', '-P', '-F', '#{pane_id} #{pane_pid}',
         f'exec {binary.with_name("vendetta-tui")} --socket {root / "tmux.sock"} --config {config}',
         ';', 'set-option', '-w', '-t', '=zz-chooser:', 'remain-on-exit', 'on'],
        env=env, text=True).split()

    def screen():
        return subprocess.check_output([*tmux, 'capture-pane', '-p', '-t', pane], env=env, text=True)

    def shows(text):  # An exited chooser leaves its last words in the pane.
        wait_for(lambda: text in screen(), lambda: f'the chooser shows no {text}:\n{screen()}')
    shows('proj0')
    for key_name in ('Home', 'Down'):
        subprocess.run([*tmux, 'send-keys', '-t', pane, key_name], env=env, check=True)
    shows('Preview')
    time.sleep(12)  # sleep-ok: the ten seconds after a key are what must pass
    before, began = cpu(int(pid)), time.monotonic()
    time.sleep(seconds)  # sleep-ok: the window the CPU is measured over
    used = 100 * (cpu(int(pid)) - before) / (time.monotonic() - began)
    subprocess.run([*tmux, 'kill-session', '-t', '=zz-chooser'], env=env, check=True)
    print(f'chooser CPU idle: {used:.2f}% of a core')


def main():
    parser = argparse.ArgumentParser(description=__doc__.split('\n\n')[0])
    parser.add_argument('bin', type=Path, nargs='?')
    parser.add_argument('--agents', type=int, default=20)
    parser.add_argument('--history', type=int, default=500)
    parser.add_argument('--running', type=int, default=5)
    parser.add_argument('--managed', type=int, default=8)
    parser.add_argument('--seconds', type=int, default=20)
    parser.add_argument('--throttle', type=float, metavar='KBPS',
                        help="the running window's two app clients over a link paced to KBPS kB/s, 150 ms late")
    parser.add_argument('--no-extra', action='store_true', help='without the ntfy and speech plugins')
    parser.add_argument('--keep', action='store_true', help='keep the owned state directory')
    parser.add_argument('--prose', action='store_true', help='transcripts of varied prose, compressing as real ones do')
    parser.add_argument('--claude-records', type=int, default=0, metavar='N',
                        help='N native Claude records rewritten every --claude-beat seconds, heartbeat only')
    parser.add_argument('--claude-beat', type=float, default=2.0, metavar='S',
                        help="seconds between a Claude record's heartbeat-only rewrites")
    parser.add_argument('--blobs', action='store_true',
                        help="the app plugin's memory after 50 uploads, 20 pages and 20 voice clips")
    parser.add_argument('--peer', action='store_true', help='a person linked to the worker while the windows run')
    parser.add_argument('--scan-ms', type=int, metavar='MS', help="the worker's agent discovery cadence")
    parser.add_argument('--processes', type=int, default=0, metavar='N', help='N idle processes in /proc')
    parser.add_argument('--runtimes', type=int, default=0, metavar='N',
                        help='N idle Python processes, which discovery checks as runtimes might be agents')
    parser.add_argument('--lifecycle', type=int, default=0, metavar='N', help='N deletion requests')
    parser.add_argument('--peer-polls', type=float, default=0, metavar='HZ',
                        help='with --peer: link connections listing agents, HZ a second')
    parser.add_argument('--listers', type=float, default=0, metavar='HZ',
                        help='listings on an unsubscribed connection of a subscribed process, HZ a second')
    parser.add_argument('--history-readers', type=float, default=0, metavar='HZ',
                        help='whole histories read on a subscribed connection, HZ a second, as the app does')
    parser.add_argument('--readers', type=float, default=0, metavar='HZ',
                        help="one agent's reads on a subscribed connection, HZ a second, as a busy client's")
    parser.add_argument('--live-mix', action='store_true',
                        help='reproduce the live worker concurrent plugin/coordinator read mix')
    parser.add_argument('--connections', type=int, default=0, metavar='N',
                        help="what N more subscribed control connections cost the worker, idle")
    parser.add_argument('--connections-history', action='store_true',
                        help='the --connections list the history too')
    parser.add_argument('--probe', type=int, default=0, metavar='N',
                        help='N connections timing list_agents, list_history and teams, 10 a second each, in every window')
    parser.add_argument('--dir', type=Path, metavar='PATH',
                        help="where the owned state directory goes (default under /tmp); a disk's fsync costs show only on it")
    parser.add_argument('--router-trace', type=int, metavar='MS',
                        help="print the app router's ticks slower than MS, by phase and control method")
    parser.add_argument('--counts', action='store_true',
                        help="count the worker's opens and stats, idle and per hot read (with sudo -n strace)")
    parser.add_argument('--strace', metavar='THREAD', help="count syscalls of the worker's threads so named, idle")
    parser.add_argument('--futex', action='store_true',
                        help="count the worker's futex calls over each window, with sudo -n perf")
    parser.add_argument('--settle', type=int, default=0, metavar='S',
                        help="once the load stops, wait S s and print the worker's memory again")
    parser.add_argument('--heap', type=Path, metavar='PATH',
                        help="write worker_memory's report as agents run (PATH.loaded.json) and, "
                             "with --settle, once settled (PATH.settled.json)")
    parser.add_argument('--perf', metavar='THREAD',
                        help="sample the worker's threads so named while agents run, with perf; "
                             "needs binaries with symbols, such as the itest build")
    args = parser.parse_args()
    if args.bin is None:
        args.bin = build.BIN
    binary = (args.bin / 'vendetta').resolve(strict=True)
    plugin = (args.bin / 'vendetta-app').resolve(strict=True)
    root = Path(tempfile.mkdtemp(prefix='mxperf-'))
    env = {k: v for k, v in os.environ.items() if k not in ('TMUX', 'TMUX_PANE', 'VENDETTA_SESSION_PROFILE', 'VENDETTA_CONFIG')}
    for variable in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME', 'XDG_DATA_HOME', 'XDG_RUNTIME_DIR'):
        directory = root / variable.lower()
        directory.mkdir(mode=0o700)
        env[variable] = str(directory)
    if args.dir:
        # The state, where messaging saves, on the given disk.
        env['XDG_STATE_HOME'] = tempfile.mkdtemp(prefix='s-', dir=args.dir)
    env['VENDETTA_NTFY_ALLOW_LOCAL_HTTP'] = '1'
    PROSE[0] = args.prose
    if args.scan_ms:
        env['VENDETTA_TEST_AGENT_SCAN_MS'] = str(args.scan_ms)
    if args.router_trace is not None:
        env['VENDETTA_ROUTER_TRACE'] = str(args.router_trace)
    env['TERM'] = 'xterm-256color'
    state = Path(env['XDG_STATE_HOME']) / 'vendetta'
    history = state / 'history'
    history.mkdir(parents=True)
    state.chmod(0o700)
    data = Path(env['XDG_DATA_HOME'])
    tmux_socket = root / 'tmux.sock'
    port = free_port()
    config = Path(env['XDG_CONFIG_HOME']) / 'vendetta/config.toml'
    config.parent.mkdir()
    config.write_text(
        owned_worker.tmux_table(tmux_socket) +
        f'[plugins.app]\nlisten = "127.0.0.1:{port}"\n'
        f'public_url = "wss://example.invalid:{port}/v1"\n' + ('' if args.no_extra else extra_config(root)))
    raw = root / 'raw.py'
    raw.write_text(RAW)
    fake_bin = root / 'bin'
    fake_bin.mkdir()
    sessions = data / 'omp/sessions'
    # Managed agents: an `omp` that writes a transcript and its status record, then waits.
    (fake_bin / 'omp').write_text(f'''#!{sys.executable}
import json, os, pathlib, time
pid = os.getpid()
start = pathlib.Path(f"/proc/{{pid}}/stat").read_text().rsplit(")", 1)[1].split()[19]
sid = f"managed-{{pid}}"
cwd = os.getcwd()
path = pathlib.Path({str(sessions)!r}) / pathlib.Path(cwd).name / f"2026-11-04_{{sid}}.jsonl"
path.parent.mkdir(parents=True, exist_ok=True)
with path.open("w") as out:
    out.write(json.dumps(dict(type="session", id=sid, cwd=cwd, title="Managed " + sid)) + "\\n")
    for turn in range(50):
        out.write(json.dumps(dict(type="message", message=dict(role="user", content=[dict(type="text", text="p" * 200)]))) + "\\n")
        out.write(json.dumps(dict(type="message", message=dict(role="assistant", stopReason="stop", content=[dict(type="text", text="a" * 800)]))) + "\\n")
hook = dict(provider="omp", pid=pid, process_start=start, session_id=sid, state="idle", detail="ready", updated_ms=int(time.time() * 1000))
record = pathlib.Path({str(state)!r}) / f"{{pid}}.json"
record.with_suffix(".tmp").write_text(json.dumps(hook))
record.with_suffix(".tmp").replace(record)
while True:
    time.sleep(3600)
''')
    (fake_bin / 'omp').chmod(0o755)
    env['PATH'] = str(fake_bin) + os.pathsep + env['PATH']
    tmux = ['tmux', '-S', str(tmux_socket)]
    projects = [f'proj{i}' for i in range(max(1, args.agents // 4))]
    for project in projects:
        (root / project / '.git').mkdir(parents=True)
    now = int(time.time() * 1000)
    # History: exited conversations with OMP transcripts.
    for i in range(args.history):
        project = projects[i % len(projects)]
        cwd = str(root / project)
        sid = f'hist-{i:04d}'
        path = sessions / project / f'2026-11-01_{sid}.jsonl'
        transcript(path, sid, cwd, 10)
        pid, start = 3_000_000 + i, str(1000 + i)
        entry = dict(boot=BOOT, server='', managed=False, pane=f'%{i}', tmux_session='$1', provider='omp',
                     pid=pid, process_start=start, session_id=sid, cwd=cwd, session_file=str(path), state='idle',
                     activity='completed', detail='done', updated_ms=now - 60_000 * (i + 1), title=f'Title {sid}',
                     project=project, tab='0: Agents')
        (history / f'observed-omp-{pid}-{start}.json').write_text(json.dumps([entry]))
    # Live agents in the owned tmux server.
    agents = []
    for i in range(args.agents):
        project = projects[i % len(projects)]
        ready = root / f'ready-{i}'
        command = ['-f', '/dev/null', 'new-session', '-d', '-s', project, '-x', '160', '-y', '40', '-c', str(root / project)] \
            if subprocess.run([*tmux, 'has-session', '-t', '=' + project], env=env, capture_output=True).returncode \
            else ['new-window', '-d', '-t', project + ':', '-c', str(root / project)]
        pane = subprocess.check_output([*tmux, *command, '-P', '-F', '#{pane_id}', sys.executable, str(raw), 'omp', str(ready)],
                                       env=env, text=True).strip()
        wait_for(ready.exists, 'fixture start')
        pid = int(subprocess.check_output([*tmux, 'display-message', '-p', '-t', pane, '#{pane_pid}'], env=env, text=True))
        sid = f'live-{i:03d}'
        path = sessions / project / f'2026-11-04_{sid}.jsonl'
        transcript(path, sid, str(root / project), 100)
        record = dict(provider='omp', pid=pid, process_start=start_of(pid), session_id=sid, state='idle',
                      detail='Fixture ready', updated_ms=now)
        agents.append(dict(record=record, path=path))
        write_record(state, record)
    lifecycle = state / 'notifications/lifecycle'
    if args.lifecycle:
        lifecycle.mkdir(parents=True, mode=0o700)
        (state / 'notifications').chmod(0o700)
    for i in range(args.lifecycle):
        pid, start, sid = 3_500_000 + i, str(2000 + i), f'deleted-{i:05d}'
        entry = dict(boot=BOOT, server='', managed=False, pane='%1', tmux_session='$1', provider='omp',
                     pid=pid, process_start=start, session_id=sid, cwd=str(root), session_file='',
                     state='idle', activity='completed', detail='', updated_ms=now, title=sid,
                     project='proj0', tab='0: Agents')
        request_id = f'{pid}-{start}-0'
        path = lifecycle / f'{request_id}.json'
        path.write_text(json.dumps(dict(id=request_id, entry=entry, conversation_key=key('conversation', 'omp', sid),
                                        process_key=key('process', BOOT, 'omp', str(pid), start),
                                        topics=[], state='deleted')))
        path.chmod(0o600)
    idlers = [subprocess.Popen(['sleep', '86400'], env=env) for _ in range(args.processes + args.claude_records)]
    claudes = idlers[args.processes:]
    idlers += [subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(86400)'], env=env)
               for _ in range(args.runtimes)]
    log_path = root / 'worker.log'
    stop = threading.Event()
    people = None
    if args.peer:
        from people import People
        people = People(root / 'people', binary, env, config)
    try:
        with owned_worker.worker(binary, tmux_socket, config, env, log_path) as worker:
            bench(args, env, root, state, agents, claudes, projects, plugin, port, worker, stop, people)
    finally:
        stop.set()
        for idler in idlers:
            idler.kill()
            idler.wait()
        if people:
            people.stop()
        subprocess.run([*tmux, 'kill-server'], env=env, capture_output=True)
        if args.router_trace is not None and log_path.exists():
            ticks = [line for line in log_path.read_text(errors='replace').splitlines() if 'router tick' in line]
            print(f'router ticks over {args.router_trace} ms: {len(ticks)}')
            print('\n'.join(ticks))
        if args.keep:
            print(f'kept {root}')
        else:
            shutil.rmtree(root, ignore_errors=True)
            if args.dir:
                shutil.rmtree(env['XDG_STATE_HOME'], ignore_errors=True)


def bench(args, env, root, state, agents, claudes, projects, plugin, port, worker, stop, people=None):
    control = owned_worker.Control(env, 'bench')
    wait_for(lambda: len(control.call('list_agents')['agents']) == args.agents, 'agents listed', timeout=30)
    for i in range(args.managed):
        project = projects[i % len(projects)]
        control.call('create_agent', {'provider': 'omp', 'cwd': str(root / project), 'project': project})
    wait_for(lambda: sum(a['managed'] and bool(a['session_id']) for a in control.call('list_agents')['agents']) == args.managed,
             'managed agents listed', timeout=60)
    time.sleep(5)  # sleep-ok: the router binds their chats.
    print(f'root {root}  agents {args.agents}  history {args.history}')
    # Times differ by the runner's CPU: GitHub's hosted runners vary by up to 3x.
    model = next((line.partition(':')[2].strip() for line in Path('/proc/cpuinfo').read_text().splitlines()
                  if line.startswith('model name')), '?')
    print(f'cpu {model}  cores {os.cpu_count()}')
    # The listings as the apps, the chooser and messaging read them: on a connection that hears
    # `agents` events, which reads the worker's newest scan while it is current.
    subscribed = owned_worker.Control(env, 'bench-subscribed')
    subscribed.call('subscribe', {'topics': ['agents']})
    for method in ('list_agents', 'list_history'):
        print(timed(subscribed, method))
    subscribed.close()
    # As a CLI command reads them: a connection that hears no events scans afresh each call.
    for method in ('list_agents', 'list_history'):
        print(timed(control, method, label=f'{method} (fresh)'))
    print(timed(control, 'teams'))
    print(timed(control, 'list_history', {'limit': 2000}, n=5))
    listed = control.call('list_agents')['agents']
    # One chat's entry, as messaging reads it for each reply of a running agent.
    key = listed[0]['conversation_key']
    print(timed(control, 'list_history', {'conversation_key': key}, label='list_history (one chat)'))
    first = listed[0]['id']
    print(timed(control, 'read_agent_progress', {'id': first}))
    print(timed(control, 'read_agent_messages', {'id': first}))
    print(timed(control, 'read_agent_history', {'id': first, 'limit': 50}))
    print(timed(control, 'read_agent', {'id': first}))
    print(timed(control, 'agent_info', {'id': first}, n=5))
    print(timed(control, 'idle_agent_status', {'id': first}))
    print(timed(control, 'list_tmux_sessions', n=5))
    if not args.no_extra:
        # The caller plugin takes the request once it runs.
        print(plugin_timed(root, 'overview', n=5))
        transcribe_bench(control, root)
    if args.counts:
        count_calls(env, control, root, worker, not args.no_extra)
    # App: pair, snapshot, actions, reconnects.
    pairing = subprocess.run([str(plugin), 'pair'], env=env, capture_output=True, text=True, timeout=20, check=True).stdout
    code = re.search(r'Pairing code: ([A-Z0-9-]+)', pairing).group(1)
    client = Client(port)
    started = time.perf_counter()
    client.send({'type': 'pair', 'code': code, 'device_name': 'Bench'})
    paired = client.until(lambda f: f['type'] == 'paired', 'paired', timeout=60)
    snapshot = client.until(lambda f: f['type'] == 'snapshot', 'snapshot', timeout=60)
    print(f'app pair+snapshot {1000 * (time.perf_counter() - started):.1f} ms; '
          f'snapshot {len(json.dumps(snapshot))} bytes, {len(snapshot.get("topics", []))} topics, '
          f'{len(snapshot.get("messages", []))} messages; on the wire {client.wire["snapshot"]} B '
          f'(json {client.json["snapshot"]} B)')
    token = paired['token']
    counter = iter(range(10**6))
    for action in ('history', 'projects', 'options'):
        times = []
        for _ in range(5):
            request = f'bench-{next(counter)}'
            started = time.perf_counter()
            client.send({'type': 'agents', 'request': request, 'action': action, 'args': {}})
            reply = client.until(lambda f: f['type'] in ('agents_result', 'error')
                                 and request in (f.get('request'), f.get('id')), action, timeout=60)
            times.append(1000 * (time.perf_counter() - started))
        print(f'app {action:9s} median {statistics.median(times):6.1f} ms  min {min(times):6.1f}  '
              f'{len(json.dumps(reply))} bytes  {reply["type"]}')
    client.close()
    for label, hello in (('reconnect fresh', {'type': 'hello', 'token': token}),
                         ('reconnect cursor', {'type': 'hello', 'token': token, 'epoch': snapshot['epoch'],
                                               'cursor': str(snapshot['seq'])})):
        times = []
        for _ in range(5):
            client = Client(port)
            started = time.perf_counter()
            client.send(hello)
            frame = client.until(lambda f: f['type'] in ('welcome', 'snapshot'), 'resume', timeout=60)
            times.append(1000 * (time.perf_counter() - started))
            client.close()
        print(f'app {label}: {frame["type"]} median {statistics.median(times):.1f} ms '
              f'min {min(times):.1f} max {max(times):.1f}')

    probed = collections.defaultdict(list)

    def window(label, strace=None, perf=None):
        """The worker tree's CPU, memory, and process launches over args.seconds;
        with `strace`, the syscalls of the worker's threads so named instead of
        comparable CPU; with `perf`, where those threads spend their time."""
        probing = threading.Event()
        probes = [threading.Thread(target=probe, args=(env, f'bench-probe-{i}', probing, probed), daemon=True)
                  for i in range(args.probe)]
        probed.clear()
        for thread in probes:
            thread.start()
        sampled_anon = []

        def sample_anon():
            # Each second: glibc's trims make any one reading a matter of when.
            while not probing.wait(1):
                sampled_anon.append(pss(worker.pid, 'Pss_Anon'))
        anon_sampler = threading.Thread(target=sample_anon, daemon=True)
        anon_sampler.start()
        before, names = tree_cpu(worker.pid)
        parents = [pid for pid in before if names[pid].startswith('vendetta')]
        threads_before = thread_cpu(parents, names)
        woken_before, woken_at = wakeups(parents), time.monotonic()
        futexes = None
        if args.futex:
            # perf follows threads started meanwhile; strace would slow them.
            futexes = subprocess.Popen(['sudo', '-n', 'perf', 'stat', '-x', ',', '-e', 'syscalls:sys_enter_futex',
                                        '-p', str(worker.pid)],
                                       stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)
        tracers = []
        if strace:
            for task in Path(f'/proc/{worker.pid}/task').iterdir():
                try:
                    if (task / 'comm').read_text().strip() == strace:
                        tracers.append(subprocess.Popen(['sudo', '-n', 'strace', '-c', '-p', task.name],
                                                        stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True))
                except OSError:
                    pass
            assert tracers, f'no worker thread named {strace}'
        sampled = None
        if perf == 'all':
            # The whole worker, threads that come and go too, with full stacks:
            # the data stays for `perf report -i`.
            sampled = Path(tempfile.mkdtemp(prefix='vt-p-')) / 'perf.data'
            sampler = subprocess.Popen(['sudo', '-n', 'perf', 'record', '-q', '-F', '499', '--call-graph',
                                        'dwarf,32768', '-o', str(sampled), '-p', str(worker.pid)],
                                       stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)
        elif perf:
            tids = [task.name for task in Path(f'/proc/{worker.pid}/task').iterdir()
                    if (task / 'comm').read_text().strip() == perf]
            assert tids, f'no worker thread named {perf}'
            sampled = Path(tempfile.mkdtemp(prefix='vt-p-')) / 'perf.data'
            sampler = subprocess.Popen(['sudo', '-n', 'perf', 'record', '-q', '-F', '499', '-e', 'cpu-clock:u', '-g',
                                        '-o', str(sampled), '-t', ','.join(tids)],
                                       stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)
        seen = {}

        def children():
            for parent in parents:
                try:
                    tasks = list(Path(f'/proc/{parent}/task').iterdir())
                except OSError:
                    continue
                for task in tasks:
                    try:
                        yield parent, (task / 'children').read_text().split()
                    except OSError:
                        continue
        # Children already running, such as the plugins, are not launches.
        existing = {kid for _, kids in children() for kid in kids}
        ends = time.time() + args.seconds
        while time.time() < ends:
            for parent, kids in children():
                for kid in kids:
                    if kid not in seen and kid not in existing:
                        try:
                            words = Path(f'/proc/{kid}/cmdline').read_bytes().split(b'\0')
                            seen[kid] = (names[parent], b' '.join(words[3:5] if words[0].endswith(b'tmux') else words[:1]).decode())
                        except OSError:
                            seen[kid] = (names[parent], '?')
            time.sleep(.003)
        for tracer in tracers:
            subprocess.run(['sudo', '-n', 'kill', '-INT', str(tracer.pid)], capture_output=True)
        for tracer in tracers:
            _, err = tracer.communicate(timeout=30)
            print(f'strace {strace} {label}:\n{err}')
        if tracers:
            label += ' (under strace: CPU not comparable)'
        if sampled:
            subprocess.run(['sudo', '-n', 'kill', '-INT', str(sampler.pid)], capture_output=True)
            _, err = sampler.communicate(timeout=60)
            report = subprocess.run(['sudo', '-n', 'perf', 'report', '-q', '-i', str(sampled), '--stdio', '--no-children',
                                     '--sort', 'symbol', '-g', 'none', '--percent-limit', '0.7'],
                                    capture_output=True, text=True, timeout=300)
            print(f'perf {perf} {label}:\n{report.stdout[:6000]}{err[-500:]}')
            print(f'perf data {label}: {sampled}')
            label += ' (under perf)'
        after, names = tree_cpu(worker.pid)
        threads_after = thread_cpu(parents, names)
        woken, woken_threads = collections.Counter(), collections.Counter()
        woken_for = time.monotonic() - woken_at
        for thread, count in wakeups(parents).items():
            woken[names[thread[0]]] += count - woken_before.get(thread, 0)
            woken_threads[(names[thread[0]], thread[2])] += count - woken_before.get(thread, 0)
        if futexes:
            subprocess.run(['sudo', '-n', 'kill', '-INT', str(futexes.pid)], capture_output=True)
            _, err = futexes.communicate(timeout=30)
            count = next((line.split(',')[0] for line in err.splitlines() if 'sys_enter_futex' in line), '?')
            print(f'futex calls {label}: {count}')
        probing.set()
        for thread in probes:
            thread.join()
        anon_sampler.join()
        if sampled_anon:
            print(f'worker PSS anon MB {label}, each second: mean {statistics.mean(sampled_anon):.1f}  '
                  f'min {min(sampled_anon):.1f}  max {max(sampled_anon):.1f}')
        for method, times in sorted(probed.items()):
            times.sort()
            print(f'probe {method} {label}: n {len(times)}  p50 {times[len(times) // 2]:.2f} ms  '
                  f'p99 {times[min(len(times) - 1, len(times) * 99 // 100)]:.2f} ms  max {times[-1]:.2f} ms')
        launches = collections.Counter(seen.values())
        print(f'launches/s {label}: ' + '  '.join(f'{parent}:{what}={n / args.seconds:.2f}'
                                                 for (parent, what), n in launches.most_common(10)))
        by = collections.Counter()
        for pid, value in after.items():
            by[names[pid]] += value - before.get(pid, 0)
        threads = collections.Counter({key: value - threads_before.get(key, 0)
                                       for key, value in threads_after.items()})
        # Not the message log's reading of the old conversations, nor the harness's part in it:
        # work, most of it done some minutes after a start. `thread CPU` and `thread wake-ups` have both.
        reading = {('vendetta', 'message-log'), ('vendetta-harnes', 'harness-connect')}
        for thread in reading:
            by[thread[0]] -= threads[thread]
            woken[thread[0]] -= woken_threads[thread]
        print(f'CPU {label}: {100 * sum(by.values()) / args.seconds:.1f}% of a core  '
              + '  '.join(f'{name}={100 * v / args.seconds:.2f}%' for name, v in by.most_common(12)))
        print(f'wake-ups {label}: {sum(woken.values()) / woken_for:.1f} a second  '
              + '  '.join(f'{name}={count / woken_for:.1f}' for name, count in woken.most_common(12)))
        print(f'thread wake-ups {label}: ' + '  '.join(f'{process}/{thread}={count / woken_for:.1f}'
                                                       for (process, thread), count in woken_threads.most_common(16)))
        memory = collections.Counter()
        for pid in after:
            memory[names[pid]] += pss(pid)
        print(f'PSS MB {label}: ' + '  '.join(f'{name}={v:.1f}' for name, v in memory.most_common(12)))
        anon = collections.Counter()
        for pid in after:
            anon[names[pid]] += pss(pid, 'Pss_Anon')
        print(f'PSS anon MB {label}: ' + '  '.join(f'{name}={anon[name]:.1f}' for name, _ in memory.most_common(12)))
        print(f'thread CPU {label}: ' + '  '.join(f'{process}/{thread}={100 * v / args.seconds:.2f}%'
                                                  for (process, thread), v in threads.most_common(12) if v > 0))

    if people:
        people.add('peer', 'Peer')
        wait_for(lambda: any(p['name'] == 'peer' and p['state'] == 'linked'
                             for p in control.call('people')['people']), 'the peer linked', timeout=60)
        print('peer linked')
    calls = collections.Counter()

    def every(hz, work):
        while not stop.wait(1 / hz):
            try:
                work()
            except Exception as error:  # A failed call is counted, never fatal.
                calls[f'error {type(error).__name__}'] += 1
    if args.peer_polls:
        assert people, '--peer-polls needs --peer'
        from people import raw
        socket_path = next(people.links().glob('*/peer.sock'))

        def poll():
            call, connection = raw(socket_path, 'peer')
            try:
                assert 'result' in call('list_agents'), 'peer list_agents'
                calls['peer list_agents'] += 1
            finally:
                connection.socket.close()
        threading.Thread(target=every, args=(args.peer_polls, poll), daemon=True).start()
    if args.listers:
        listener = owned_worker.Control(env, 'bench-listener')
        listener.call('subscribe', {'topics': ['agents', 'history']})
        lister = owned_worker.Control(env, 'bench-lister')
        turn = iter(range(10**9))

        def lists():
            method = ('list_agents', 'list_history')[next(turn) % 2]
            lister.call(method)
            calls[method] += 1
        threading.Thread(target=every, args=(args.listers, lists), daemon=True).start()
    if args.history_readers:
        historian = owned_worker.Control(env, 'bench-historian')
        historian.call('subscribe', {'topics': ['agents', 'history']})
        print('subscribed ' + timed(historian, 'list_history', {'limit': 2000}))

        def histories():
            historian.call('list_history', {'limit': 2000})
            calls['list_history (subscribed)'] += 1
        threading.Thread(target=every, args=(args.history_readers, histories), daemon=True).start()
    if args.readers:
        reader = owned_worker.Control(env, 'bench-reader')
        reader.call('subscribe', {'topics': ['agents']})
        # Handles are a connection's own: this one's, listed on it.
        first = reader.call('list_agents')['agents'][0]['id']
        reads = (('read_agent_messages', {'id': first}), ('read_agent_progress', {'id': first}),
                 ('idle_agent_status', {'id': first}), ('agent_info', {'id': first}))
        read_turn = iter(range(10**9))

        def read():
            method, params = reads[next(read_turn) % len(reads)]
            reader.call(method, params)
            calls[method] += 1
        threading.Thread(target=every, args=(args.readers, read), daemon=True).start()
    if args.live_mix:
        def spawn_mixer(name, hz, fn):
            c = owned_worker.Control(env, name)
            c.call('subscribe', {'topics': ['agents', 'history', 'projects']})
            def work():
                fn(c)
            threading.Thread(target=every, args=(hz, work), daemon=True).start()

        # 5 concurrent clients polling list_agents + list_history (~2.75/s list_history, ~4.5/s list_agents)
        for idx in range(5):
            def make_hist(i):
                def work(c):
                    c.call('list_agents')
                    calls['list_agents'] += 1
                    if i < 4:
                        c.call('list_history')
                        calls['list_history'] += 1
                return work
            spawn_mixer(f'mix-hist-{idx}', 0.7, make_hist(idx))

        # 2 concurrent clients polling overview + list_projects + teams (~1.6/s each)
        for idx in range(2):
            def make_dash():
                def work(c):
                    if not args.no_extra:
                        c.call('overview')
                        calls['overview'] += 1
                    c.call('list_projects')
                    calls['list_projects'] += 1
                    c.call('teams')
                    calls['teams'] += 1
                return work
            spawn_mixer(f'mix-dash-{idx}', 0.8, make_dash())

        # agent_info (~1/s)
        conv_key = listed[0]['conversation_key']
        spawn_mixer('mix-usage', 1.0, lambda c: (c.call('agent_info', {'conversation_key': conv_key}), calls.__setitem__('agent_info', calls['agent_info'] + 1)))
    records_dir = owned_worker.native_records(env)
    records_dir.mkdir(parents=True, exist_ok=True)
    churn = threading.Thread(target=churn_claude_records, daemon=True,
                             args=(records_dir, [idler.pid for idler in claudes], args.claude_beat, stop))
    if args.claude_records:
        churn.start()
    idle = Client(port)
    idle.hello(token, stream=True)
    idle.until(lambda f: f['type'] in ('welcome', 'snapshot'), 'idle app', timeout=60)
    idle_base_wire = dict(idle.wire)
    idle_base_count = dict(idle.count)
    idle_base_json = dict(idle.json)
    idle_done = threading.Event()
    idle.sock.settimeout(0.5)

    def drain_idle():
        while not idle_done.is_set():
            try:
                idle.receive()
            except (OSError, AssertionError):
                pass

    idle_reader = threading.Thread(target=drain_idle, daemon=True)
    idle_reader.start()
    window('idle, one app connected', strace=args.strace)
    idle_done.set()
    idle_reader.join()
    idle_delta_count = {k: idle.count[k] - idle_base_count.get(k, 0) for k in idle.count if idle.count[k] > idle_base_count.get(k, 0)}
    idle_delta_wire = {k: idle.wire[k] - idle_base_wire.get(k, 0) for k in idle.wire if idle.wire[k] > idle_base_wire.get(k, 0)}
    idle_delta_json = {k: idle.json[k] - idle_base_json.get(k, 0) for k in idle.json if idle.json[k] > idle_base_json.get(k, 0)}
    print(f'app idle wire ({args.seconds}s, {args.agents} agents): {sum(idle_delta_wire.values())} B '
          f'({sum(idle_delta_json.values())} B json) in {sum(idle_delta_count.values())} frames'
          + (': ' + ', '.join(f'{k}={idle_delta_count[k]}({idle_delta_wire[k]}B)' for k in sorted(idle_delta_count)) if idle_delta_count else ''))
    if calls:
        print('load calls/s: ' + '  '.join(f'{k}={v / args.seconds:.2f}' for k, v in sorted(calls.items())))
        calls.clear()
    if args.connections:
        connections_cost(worker.pid, env, args.connections, history=args.connections_history, heap=args.heap)
    idle.close()

    def run():
        turn = 0
        while not stop.is_set():
            turn += 1
            for agent in agents[:args.running]:
                write_record(state, dict(agent['record'], state='running', updated_ms=int(time.time() * 1000),
                                         detail=f'Working {turn}'))
                with agent['path'].open('a') as out:
                    if turn == 1:
                        out.write(message('user', 'bench turn ' + 'z' * 100))
                    out.write(message('assistant', f'progress {turn} ' + prose(60), stop='toolUse'))
            stop.wait(1)
    running = threading.Thread(target=run, daemon=True)
    running.start()
    # A connected app, timing a finished reply from an idle agent while others run.
    # The app as both apps connect, beside one reading frames as before, each
    # reading history after every state change as the web client does: what
    # each costs on the wire.
    linked = throttled(port, args.throttle * 1000, 0.15) if args.throttle else port
    live = Client(linked)
    live.hello(token, stream=True)
    live.until(lambda f: f['type'] in ('welcome', 'snapshot'), 'live app', timeout=60)
    live.sock.settimeout(30)
    plain = Client(linked)
    plain.hello(token, stream=False)
    plain.until(lambda f: f['type'] in ('welcome', 'snapshot'), 'plain app', timeout=60)
    plain.sock.settimeout(1)
    etag = ['']
    # When each awaited state change was written, and how long each client took to show it.
    awaited = {}
    shown = {'stream': [], 'per-frame': []}

    def arrived(name, frame):
        topic = frame.get('topic') if frame.get('type') == 'topic' else None
        if isinstance(topic, dict):
            written = awaited.get((name, topic.get('conversation'), topic.get('state')))
            if written:
                shown[name].append(1000 * (time.perf_counter() - written))
                del awaited[(name, topic.get('conversation'), topic.get('state'))]

    def moved(held, frame):
        """Whether `frame` changes a chat's state, as the web client reads history again on."""
        topic = frame.get('topic') if frame.get('type') == 'topic' else None
        if not isinstance(topic, dict):
            return False
        was = held.get(topic.get('id'))
        held[topic.get('id')] = topic.get('state')
        return was is not None and was != topic.get('state')
    held_live, held_plain = {}, {}

    def read_history(client, tagged):
        client.send({'type': 'agents', 'request': f'h{time.monotonic_ns()}', 'action': 'history',
                     **({'args': {'etag': etag[0]}} if tagged else {})})

    def shadow():
        while not windowed.is_set():
            try:
                frame = plain.receive()
            except (OSError, AssertionError):
                continue
            arrived('per-frame', frame)
            if moved(held_plain, frame):
                read_history(plain, False)
    latencies = []

    states = []

    def topic_state(frame, state, conversation):
        """Whether this frame shows the chat of `conversation` in `state`."""
        topic = frame.get('topic') if frame.get('type') == 'topic' else None
        return isinstance(topic, dict) and topic.get('conversation') == conversation \
            and topic.get('state') == state

    def replies():
        target = agents[args.running]
        flipper = agents[args.running + 1] if len(agents) > args.running + 1 else None
        if flipper:
            # Its chat, as the app names conversations: a hash of the key.
            listed = next(a for a in control.call('list_agents')['agents']
                          if a['pid'] == flipper['record']['pid'])
            conversation = hashlib.sha256(listed['conversation_key'].encode()).hexdigest()[:32]
        for n in range(4):
            if flipper:
                # A turn starting and ending: each state change's frame on the app.
                for wanted in ('running', 'idle'):
                    write_record(state, dict(flipper['record'], state=wanted,
                                             updated_ms=int(time.time() * 1000), detail=f'{wanted} {n}'))
                    started = time.perf_counter()
                    for name in shown:
                        awaited[(name, conversation, wanted)] = started
                    try:
                        live.until(lambda f: topic_state(f, wanted, conversation), wanted, timeout=20)
                        states.append(1000 * (time.perf_counter() - started))
                    except AssertionError:
                        states.append(float('inf'))
                    time.sleep(.5)  # sleep-ok: paces the bench's turns
            time.sleep(3.5)
            text = f'bench reply {n} {time.time()}'
            with target['path'].open('a') as out:
                out.write(message('user', f'bench prompt {n}'))
                out.write(message('assistant', text))
            write_record(state, dict(target['record'], state='idle', updated_ms=int(time.time() * 1000), detail=f'done {n}'))
            started = time.perf_counter()
            try:
                live.until(lambda f: f['type'] == 'message' and text in f['message'].get('text', ''), 'reply', timeout=20)
                latencies.append(1000 * (time.perf_counter() - started))
            except AssertionError:
                latencies.append(float('inf'))
        # Keep reading, pongs included, so a long window does not end the
        # connection as idle and every frame is counted.
        while not windowed.is_set():
            try:
                live.until(lambda f: False, 'more frames', timeout=1)
            except AssertionError:
                pass

    def seen(frame):
        """Reads history again after a state change, naming the answer held."""
        arrived('stream', frame)
        if moved(held_live, frame):
            read_history(live, True)
        elif frame.get('type') == 'agents_result' and frame.get('action') == 'history':
            etag[0] = (frame.get('value') or {}).get('etag', '')
    live.on_frame = seen
    windowed = threading.Event()
    timer = threading.Thread(target=replies, daemon=True)
    timer.start()
    shadowing = threading.Thread(target=shadow, daemon=True)
    shadowing.start()
    window(f'{args.running} running', perf=args.perf)
    memory_line('as agents run', worker.pid)
    if args.heap:
        heap_report(control, args.heap.with_suffix('.loaded.json'))
    windowed.set()
    timer.join()
    shadowing.join()
    print('reply to app under load (ms):', ' '.join(f'{v:.0f}' for v in latencies))
    if states:
        print('state change to app under load (ms):', ' '.join(f'{v:.0f}' for v in states),
              f' median {statistics.median(states):.0f}')
    try:
        live.until(lambda f: False, 'drain', timeout=2)
    except AssertionError:
        pass
    for kind in sorted(live.count, key=lambda k: -live.wire[k]):
        print(f'app frames {kind:12s} {live.count[kind]:5d}  wire {live.wire[kind]:9d} B  json {live.json[kind]:9d} B')
    for name, times in shown.items():
        if times:
            print(f'state change to the {name} app{f" over {args.throttle:g} kB/s" if args.throttle else ""} (ms): '
                  + ' '.join(f'{v:.0f}' for v in times) + f'  median {statistics.median(times):.0f}')
    print(f'app wire total: stream {sum(live.wire.values())} B in {sum(live.count.values())} frames; '
          f'per-frame deflate and whole reads {sum(plain.wire.values())} B in {sum(plain.count.values())} frames')
    live.close()
    plain.close()
    if args.blobs:
        blob_phase(env, token, port, snapshot, agents[args.running], state, worker)
    concurrent_readers_check(worker.pid, env, args.agents + args.managed)
    stop.set()
    running.join()
    if args.settle:
        # Once the load stops, the worker trims its heap each minute.
        threading.Event().wait(args.settle)
        memory_line(f'{args.settle} s after the load', worker.pid)
        if args.heap:
            heap_report(control, args.heap.with_suffix('.settled.json'))
    # Last: what the worker holds for one more client is in no other figure.
    chooser_idle(plugin, root, env, args.seconds)
    control.close()


def blob_phase(env, token, port, snapshot, target, state, worker):
    """The app plugin's PSS before and after the owner sends 50 documents and
    20 voice clips and an agent's 20 replies each deliver a page."""
    app = next(pid for pid, name in tree_cpu(worker.pid)[1].items() if name == 'vendetta-app')
    client = Client(port)
    client.send({'type': 'hello', 'token': token})
    client.until(lambda f: f['type'] in ('welcome', 'snapshot'), 'blob app', timeout=60)
    client.sock.settimeout(60)
    topic = snapshot['topics'][0]['id']
    before = pss(app)
    started = time.perf_counter()

    def send(n, attachment):
        client.send({'type': 'send', 'client_id': f'blob-{n}', 'topic': topic, 'attachments': [attachment]})
        client.until(lambda f: f['type'] in ('sent', 'send_failed') and f.get('client_id') == f'blob-{n}',
                     'the upload was answered', timeout=60)
    for n in range(50):
        data = RANDOM.randbytes(512 * 1024)
        send(n, {'kind': 'document', 'mime': 'application/octet-stream', 'file_name': f'upload-{n}.bin',
                 'data': base64.b64encode(data).decode()})
    for n in range(20):
        send(100 + n, {'kind': 'voice', 'mime': 'audio/wav', 'duration': 30,
                       'data': base64.b64encode(wav(30)).decode()})
    pages = state / 'pages'
    pages.mkdir(exist_ok=True)
    for n in range(20):
        page = pages / f'bench-page-{n}.html'
        page.write_text(f'<!doctype html><title>Bench {n}</title><p>{prose(30000)}</p>')
        text = f'bench page {n} [Bench {n}]({page})'
        with target['path'].open('a') as out:
            out.write(message('user', f'page prompt {n}'))
            out.write(message('assistant', text))
        write_record(state, dict(target['record'], state='idle', updated_ms=int(time.time() * 1000), detail=f'page {n}'))
        client.until(lambda f: f['type'] == 'message' and text in f['message'].get('text', ''), 'the page reply', timeout=30)
    sent = pss(app)
    print(f'blobs: 50 uploads (25 MB), 20 voice clips (19 MB), 20 pages (~4 MB) in {time.perf_counter() - started:.1f} s; '
          f'app PSS {before:.1f} -> {sent:.1f} MB')
    time.sleep(30)  # sleep-ok: memory measured 30 s after the uploads
    print(f'blobs: app PSS 30 s later {pss(app):.1f} MB')
    client.close()


if __name__ == '__main__':
    main()
