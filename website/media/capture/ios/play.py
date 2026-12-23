"""Plays a capture script in isim, one command at a time, waiting on the screen rather than the clock.

Commands are isim's own (wait, tap X Y, tapid ID, taptext TEXT, holdid ID S, drag, openurl, shot PATH) and:
  until WHAT     goes on once WHAT is on screen: an element's identifier, or part of a text
  gone WHAT      goes on once it is not
  tapat WHAT     taps the middle of the element or text WHAT, where isim's tapid finds none"""
import os, re, signal, subprocess, sys, time

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.abspath(os.path.join(HERE, "..", "..", "..", ".."))
# One folder per checkout, as in env.sh.
S = os.environ.get("S", os.path.expanduser(f"~/.cache/vendetta-site-ios/{os.path.basename(REPO)}"))
os.makedirs(S, exist_ok=True)
LIMIT = float(os.environ.get("CAPTURE_WAIT", "90"))
ROW = re.compile(r"^( *)\S+ \((-?[\d.]+) (-?[\d.]+); (-?[\d.]+) x (-?[\d.]+)\)(.*)$")


def morning():
    """A time zone where it is between 9 and 10 now, for the app's TZ: the captures' status bar says 9:41."""
    ahead = (9 - time.gmtime().tm_hour + 12) % 24 - 12
    return f"Etc/GMT{-ahead:+d}" if ahead else "Etc/GMT"


def find(views, what):
    """The frame on screen of the element whose identifier is WHAT, else of the last text holding it."""
    stack, named, texts = [], None, None
    for line in views.splitlines():
        row = ROW.match(line)
        if not row:
            continue
        depth, (x, y, w, h), rest = len(row[1]), map(float, row.group(2, 3, 4, 5)), row[6]
        while stack and stack[-1][0] >= depth:
            stack.pop()
        _, ox, oy, hidden, _ = stack[-1] if stack else (0, 0, 0, False, None)
        hidden = hidden or bool(re.search(r"\bhidden\b", rest.split(" text=")[0]))
        frame = (ox + x, oy + y, w, h)
        scrolled = re.search(r"text=offset (-?[\d.]+)", rest)
        stack.append((depth, frame[0], frame[1] - (float(scrolled[1]) if scrolled else 0), hidden, frame))
        # A chat draws its messages itself: their words hang on hidden labels in the bubble.
        if hidden and not (w or h) and len(stack) > 1 and not stack[-2][3]:
            hidden, (x, y, w, h) = False, stack[-2][4]
            frame = (x, y, w, h)
        if hidden or not (w and h) or not (0 <= frame[1] + h / 2 <= 900 and 0 <= frame[0] + w / 2 <= 1400):
            continue
        if re.search(rf"\bid=(menu-)?{re.escape(what)}(?!\S)", rest):
            named = named or frame
        if what in rest.partition("text=")[2]:
            texts = frame
    return named or texts


def perform(lines, env, theme):
    """Plays LINES here: on a Mac in its Simulator (mac/mac.py), elsewhere in isim. ENV's WORLD names the demo world."""
    if sys.platform != "darwin":
        return play(lines, env, dark=theme == "dark")
    sys.path.insert(0, os.path.join(HERE, "mac"))
    import mac
    app = {k: v for k, v in env.items() if k.startswith(("MUX_", "CAPTURE_")) or k == "TZ"}
    app["MUX_WORLD"] = os.path.join(HERE, "worlds", env["WORLD"] + ".json")
    out = mac.run("\n".join(lines + ["quit"]), theme, app)
    return out, [l for l in out.splitlines() if "FATAL" in l or "MOCK world" in l]


def play(lines, env, dark=False):
    """Runs LINES in a fresh app with ENV; returns the app's output and what went wrong, with the screen
    then in $S/failed.png and $S/views.txt."""
    fifo, dump = os.path.join(S, "ctl"), os.path.join(S, "views.txt")
    if os.path.exists(fifo):
        os.remove(fifo)
    os.mkfifo(fifo)
    log = open(os.path.join(S, "run.log"), "w+")
    app = subprocess.Popen([os.path.join(HERE, "run.sh"), fifo] + (["--dark"] if dark else []), env=env, stdout=log, stderr=log, start_new_session=True)
    wrong = []
    # Read and write: opening it then waits for no reader.
    ctl = open(os.open(fifo, os.O_RDWR), "w", buffering=1)

    def saved(path):
        end = time.time() + LIMIT
        size = -1
        while time.time() < end and app.poll() is None:
            now = os.path.getsize(path) if os.path.exists(path) else -1
            if now > 0 and now == size:
                return True
            size = now
            time.sleep(0.15)
        return False

    def look():
        if os.path.exists(dump):
            os.remove(dump)
        ctl.write(f"dump views {dump}\n")
        return open(dump, errors="replace").read() if saved(dump) else ""

    # A touch right after a dump gets lost: each waits half a second.
    def until(what, there=True):
        end = time.time() + LIMIT
        while time.time() < end and app.poll() is None:
            views = look()
            frame = find(views, what)
            if views and bool(frame) == there:
                return frame
        if app.poll() is not None:
            raise TimeoutError(f"the app ended before: {what}")
        raise TimeoutError(f"{'never showed' if there else 'never went'}: {what}")

    try:
        for line in lines:
            word, _, rest = line.partition(" ")
            if word == "until":
                until(rest)
            elif word == "gone":
                until(rest, False)
            elif word == "tapat":
                x, y, w, h = until(rest)
                ctl.write(f"wait 0.5\ntap {x + w / 2:.0f} {y + h / 2:.0f}\n")
            elif word == "wait":
                ctl.write(line + "\n")
                time.sleep(float(rest))
            else:
                if word in ("tapid", "holdid") and not rest.startswith("alert-"):
                    until(rest.split()[0])
                    ctl.write("wait 0.5\n")
                if word == "shot" and os.path.exists(rest):
                    os.remove(rest)
                ctl.write(line + "\n")
                if word == "shot" and not saved(rest):
                    raise TimeoutError(f"not saved: {rest}")
    except (TimeoutError, BrokenPipeError) as error:
        wrong.append(f"{line!r}: {error}")
        failed = os.path.join(S, "failed.png")
        if os.path.exists(failed):
            os.remove(failed)
        if app.poll() is None:
            look()
            ctl.write(f"shot {failed}\n")
            saved(failed)
    try:
        ctl.write("quit\n")
        ctl.close()
    except BrokenPipeError:
        pass
    try:
        app.wait(20)
    except subprocess.TimeoutExpired:
        os.killpg(app.pid, signal.SIGTERM)
        app.wait()
    log.seek(0)
    out = log.read()
    wrong += [l for l in out.splitlines() if "bad script" in l or "FATAL" in l or "Fatal error" in l or "guest crashed" in l or "MOCK world" in l]
    return out, wrong
