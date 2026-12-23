#!/usr/bin/env python3
"""Builds the interactive hero map from stage.html (wide screens) and phone.html (narrow ones).

Each version runs in its own shadow root, so their ids and styles stay apart.

  build.py           writes src/components/hero-map.html, the site's copy: images from /hero/
  build.py OUT.html  writes one self-contained page, images and fonts inlined
"""
import base64
import json
import re
import sys
from pathlib import Path

here = Path(__file__).resolve().parent
site = here.parent
standalone = len(sys.argv) > 1


def data(name, mime):
    return f"data:{mime};base64," + base64.b64encode(Path(name).read_bytes()).decode()


KEYS = ("q-web", "q-tui2", "q-ios", "web-full", "tty-full", "claude-full", "ios-full", "z-web", "z-tty", "secret-card", "diff-full", "diff-card")
LIGHT = [k for k in KEYS if (site / f"public/hero/{k}-light.webp").exists()]
fonts = site.parent / "shared/fonts"
if standalone:
    # The page's own colours, which the drawing takes: the app's tokens and the sites' over them.
    TOKENS = (site.parents[1] / "web/src/styles/tokens.css").read_text() + re.search(r":root \{.*?\n\}", (site.parent / "shared/look.css").read_text(), re.S).group(0)
    IMG = {k: data(site / f"public/hero/{k}.webp", "image/webp") for k in KEYS}
    IMG_LIGHT = {k: data(site / f"public/hero/{k}-light.webp", "image/webp") for k in LIGHT}
    FONTS = {f: data(fonts / f"{n}.woff2", "font/woff2") for f, n in
             [("sans", "inter-latin-opsz-normal"), ("mono", "jetbrains-mono-latin-400-normal")]}
else:
    IMG = {k: f"/hero/{k}.webp" for k in KEYS}
    IMG_LIGHT = {k: f"/hero/{k}-light.webp" for k in LIGHT}
SRC = {"q-web.jpg": "q-web", "q-tui2.jpg": "q-tui2", "q-claude.jpg": "claude-full", "q-ios.jpg": "q-ios",
       "z-web.jpg": "z-web", "z-ios.jpg": "ios-full", "z-tty.jpg": "z-tty", "z-claude.jpg": "claude-full", "z-secret.jpg": "secret-card", "z-diff.jpg": "diff-full", "f-diff.jpg": "diff-card"}


def parts(file):
    text = (here / file).read_text()
    style = re.search(r"<style>(.*?)</style>", text, re.S).group(1)
    body = re.search(r"<body>(.*?)<script>", text, re.S).group(1)
    script = re.search(r"<script>(.*?)</script>", text, re.S).group(1)
    style = style.replace("html,body{", ":host{display:block;").replace(":root{", ":host{")
    for name, key in SRC.items():
        body = body.replace(f'src="{name}"', f'data-src="{key}"')
    script = (script.replace("document.getElementById", "R.getElementById")
              .replace("document.querySelectorAll", "R.querySelectorAll")
              .replace("document.getAnimations", "R.getAnimations")
              .replace(" m1.classList", ' R.getElementById("m1").classList')
              .replace(" m2.classList", ' R.getElementById("m2").classList'))
    script = re.sub(r"const fit = .*?\n", "", script)
    script = script.replace('addEventListener("resize", fit); fit();\n', "")
    return style, body, script


TIPS = {
    "coord": ["Coordinator", "Runs on an always-on host you pick. It links your workers and your apps, sends each request to the worker its agent runs on, and holds the shared credentials. Agents on different machines message each other through it. Each way in, the apps' connection, Telegram or Discord, is a transport plugin."],
    "telegram": ["Telegram · transport plugin", "Talk to your agents from a Telegram chat: replies, questions and approvals arrive there. Discord works the same way, and the apps reach Vendetta through a transport plugin too."],
    "desk": ["Worker", "Any Linux or macOS machine running Vendetta. Its agents work on your files there, in its own terminals."],
    "laptop": ["Worker", "Your laptop joins like any other machine. Its agents keep running while you answer them from the phone or the web."],
    "own": ["This machine's logins", "Without a coordinator, each worker's agents use the Claude, Codex and git logins on that machine."],
    "cred": ["Shared credentials", "Your Claude login and git logins live only on the coordinator's host. Every worker and sandbox uses them through two plugins, the Claude proxy and the git proxy, and keeps no copy."],
    "claude": ["Claude · Claude proxy plugin", "Agents on every worker and in every sandbox use your one Claude subscription through it. Only the coordinator's host holds and refreshes the login."],
    "git": ["Git · git proxy plugin", "Agents push and pull through it. The token is added on the coordinator's host, so none is ever inside a worker or a sandbox."],
    "codex": ["Codex", "Codex agents sign in with each worker's own Codex login."],
    "lead": ["Manager agent", "Leads a team: it gives each agent its part, hears when they finish or get stuck, and reports to you. Ask any agent, or the Master, for a team."],
    "vault": ["Proton Pass · password manager plugin", "Serves your vaults to this worker. An agent asks for an item, you approve it once, for the session, or always, and the value reaches only that command: never a chat, a screen, or a log. Other password managers plug in the same way."],
    "sched": ["Schedule", "Runs at a time you set or on a cron. Each run starts an agent, or prompts one that already runs; here, the daily issue triage."],
    "task": ["Task", "A to-do in one of your projects. Send it to an agent and it gets to work on it; this one came from the web app."],
    "agent-claude": ["Claude Code agent", "Vendetta follows its state, questions and approvals, so you can answer it from the web, your phone or the terminal."],
    "agent-codex": ["Codex agent", "Followed the same way as Claude Code. It signs in with its worker's own Codex login."],
    "vm": ["VM · provisioned worker", "A full VM a worker makes on its own machine with one command. It joins the coordinator by itself and runs agents and sandboxes. Provisioners are plugins: add your own for another kind of machine."],
    "microvm": ["micro VM · provisioned worker", "Starts in seconds and runs agents. Made and joined the same way, and cheap to throw away. Its provisioner is a plugin, like every other."],
    "sandbox": ["Sandbox · provisioned", "A project's agents run on a private clone, never your checkout, in a container, a full VM or a micro VM that boots in about 2 s. A provisioner plugin makes each one: Docker, Podman, VMs and SSH hosts ship with Vendetta, and you can write your own. Agents reach Claude and git through the proxies, so no token is inside. Agents outside can message its agents; its agents can't message out or reach your worker."],
    "mcp": ["MCP gateway · tools plugin", "Serves the MCP servers and skills you pick to your sandboxes, people and agents, through one MCP server, vendetta. A shared tool runs here, as you, so its token never leaves this machine."],
    "sbcred": ["Shared with this sandbox", "Its agents use your Claude login and git through the proxies, and the MCP tools you picked through the gateway. Nothing reaches a sandbox until you pick it."],
    "ana": ["Shared with Ana", "Ana works in this sandbox project from their own Vendetta. You also picked what Ana's own projects get: your Claude login, git, the GitHub MCP tools and the Team vault."],
    "boris": ["Shared with Boris", "Boris gets the sandbox project, and for Boris's own projects your Claude login and git. Each person has a Sharing list of their own; your machines and other projects stay yours."],
}

PAUSE = """
"""

DESK_CSS = """
.paused .bars i.on::after{animation-play-state:paused}
#web,#term,#phone{cursor:zoom-in}
#web:hover,#term:hover,#phone:hover{outline:2px solid var(--tone-ready);outline-offset:3px}
.hint{margin-top:12px;font-size:12px;color:var(--ink-2)}
.peek{position:absolute;inset:0;z-index:30;background:color-mix(in oklab,var(--page) 92%,transparent);opacity:0;pointer-events:none;display:grid;place-items:center;transition:opacity .25s}
.peek.on{opacity:1}
.peek.pinned{pointer-events:auto;cursor:zoom-out}
.pk{display:none;border:1px solid var(--line-2);border-radius:14px;overflow:hidden;box-shadow:var(--lifted);background:var(--terminal)}
.pk img{display:block}
.peek[data-k=web] #pk-web,.peek[data-k=phone] #pk-phone,.peek[data-k=term] #pk-term{display:block}
#pk-web img{width:1090px}
#pk-phone{border:0;border-radius:44px;background:none}#pk-phone img{height:670px}
#pk-term{width:1240px;color-scheme:dark}
.pkbar{height:34px;background:var(--rise);display:flex;align-items:center;padding:0 12px;font:13px var(--font-mono);color:var(--ink-3)}
.pkbar .sw{margin-left:auto;display:flex;gap:2px}.pkbar button{font:inherit;color:inherit;background:none;border:0;padding:3px 12px;border-radius:4px;cursor:pointer}.pkbar button:hover{color:var(--ink)}
.pkx{position:absolute;top:16px;right:16px;width:40px;height:40px;border-radius:50%;border:1px solid var(--line-2);background:var(--float);color:var(--ink);font:24px/1 inherit;box-shadow:var(--chip);cursor:pointer;display:none}.peek.pinned .pkx{display:block}.pkx:hover{background:var(--fill)}
.peek.pinned .pk{cursor:default}
.pkbar .t1,.peek.claude .pkbar .t2{background:var(--ink);color:var(--card)}.peek.claude .pkbar .t1{background:none;color:var(--ink-3)}
.pkshots{position:relative;height:544px}
.pkshots img{position:absolute;inset:0;width:100%;height:100%;object-fit:contain;object-position:left top;transition:opacity .4s}
.pkshots .claude{opacity:0;object-fit:cover}.peek.claude .pkshots .claude{opacity:1}.peek.claude .pkshots .tui{opacity:0}
.pknote{position:absolute;left:0;right:0;bottom:10px;text-align:center;font-size:12px;color:var(--ink-2)}
"""
# One popover for both versions: it opens where you point or tap, with a caret at that spot.
POP_CSS = r'''
.pop{position:absolute;z-index:60;width:var(--pw);background:var(--float);border:var(--pb) solid var(--line-2);border-radius:var(--pr);padding:var(--pp);font-size:var(--pf);line-height:1.45;color:var(--ink-2);box-shadow:var(--lifted);opacity:0;transform:scale(.94);transform-origin:var(--cx) 0;pointer-events:none;transition:opacity .14s,transform .14s}
.pop.up{transform-origin:var(--cx) 100%}
.pop.on{opacity:1;transform:none}
.pop b{display:block;color:var(--ink);font-size:var(--pt);font-weight:600;margin-bottom:.25em}
.pop::before{content:"";position:absolute;left:calc(var(--cx) - var(--ca));top:calc(var(--ca) * -1 - var(--pb) / 2);width:calc(var(--ca) * 2);height:calc(var(--ca) * 2);background:var(--float);border-left:var(--pb) solid var(--line-2);border-top:var(--pb) solid var(--line-2);transform:rotate(45deg) scale(.72)}
.pop.up::before{top:auto;bottom:calc(var(--ca) * -1 - var(--pb) / 2);transform:rotate(225deg) scale(.72)}
[data-tip]{cursor:pointer}
.key [data-tip],.row [data-tip]{position:relative}
.key [data-tip]::before,.row [data-tip]::before{content:"";position:absolute;inset:var(--hit)}
'''
POP_D = r'''
.stage{--pw:280px;--pb:1px;--pr:9px;--pp:10px 12px;--pf:12.5px;--pt:13.5px;--ca:7px;--hit:-6px}
'''
POP_P = r'''
.stage{--pw:470px;--pb:2px;--pr:16px;--pp:18px 22px;--pf:25px;--pt:28px;--ca:13px;--hit:-11px}
.key{padding:9px 16px}
'''
POP_JS = r'''
const pop = R.getElementById("pop"), stg = R.getElementById("stage");
let popOn = null;
const tipKey = el => el.closest(".key") && !stg.classList.contains(COORD) ? "own" : el.dataset.tip === "keys" ? "cred" : el.dataset.tip;
function showPop(el, px, py) {
  const [t, b] = TIPS[tipKey(el)];
  pop.innerHTML = `<b>${t}</b>${b}`;
  const s = stg.getBoundingClientRect(), k = s.width / SW, w = pop.offsetWidth, h = pop.offsetHeight;
  const x = (px - s.left) / k, y = (py - s.top) / k, gap = SW > 1000 ? 14 : 26;
  const left = Math.max(10, Math.min(x - w / 2, SW - w - 10));
  const up = y + gap + h > SH - 10;
  pop.classList.toggle("up", up);
  pop.style.left = left + "px";
  pop.style.top = (up ? y - gap - h : y + gap) + "px";
  pop.style.setProperty("--cx", Math.max(18, Math.min(x - left, w - 18)) + "px");
  pop.classList.add("on"); popOn = el; pause("pop");
}
function hidePop() { if (!popOn) return; pop.classList.remove("on"); popOn = null; resume("pop"); }
const tipAt = e => { const el = e.target.closest("[data-tip]"); return el && getComputedStyle(el).opacity !== "0" ? el : null; };
'''
POP_JS_D = r'''
stg.addEventListener("mousemove", e => {
  if (R.getElementById("peek").classList.contains("on")) return;
  const el = tipAt(e);
  if (el && el !== popOn) showPop(el, e.clientX, e.clientY);
  else if (!el && popOn) hidePop();
});
stg.addEventListener("mouseleave", hidePop);
'''
POP_JS_P = r'''
stg.addEventListener("click", e => {
  const el = tipAt(e);
  if (popOn && (!el || el === popOn)) { e.stopPropagation(); hidePop(); return; }
  if (el) { e.stopPropagation(); showPop(el, e.clientX, e.clientY); }
}, true);
'''
HOT = r'''
.hot{position:absolute;top:calc(var(--hs) / -2);right:calc(var(--hs) / -2);width:var(--hs);height:var(--hs);border-radius:50%;background:var(--tone-ready);pointer-events:none;z-index:6;animation:blink 2.6s ease-in-out infinite}
.hot::after{content:"";position:absolute;inset:calc(var(--hs) / -2);border-radius:50%;border:1px solid var(--tone-ready);opacity:0;animation:ring 2.6s ease-out infinite}
@keyframes blink{0%,100%{opacity:.3;transform:scale(.8)}50%{opacity:.95;transform:scale(1)}}
@keyframes ring{0%{opacity:.6;transform:scale(.6)}70%,100%{opacity:0;transform:scale(1.6)}}
'''
HOT_D = HOT + r'''
.stage{--hs:9px}
.label .hot{position:relative;display:inline-block;top:0;right:auto;margin-left:7px;vertical-align:middle}
.person{position:relative}
'''
HOT_P = HOT + r'''
.stage{--hs:15px}
.client .dev{position:relative}
[data-cur="1"] .scrim,[data-cur="2"] .scrim,[data-cur="3"] .scrim,.zs .scrim,.zd .scrim{pointer-events:auto}
.skip{position:absolute;left:0;right:0;top:1236px;text-align:center;font-size:19px;color:var(--ink-2);opacity:0;z-index:9;pointer-events:none}
[data-cur="1"] .skip,[data-cur="2"] .skip,[data-cur="3"] .skip,.zs .skip,.zd .skip{opacity:1}
'''
HOT_JS_D = r'''
for (const el of R.querySelectorAll('#tg, .label, #coord, .machine .screen, .vm, #sb, .key, .person, .vault, .sbadge, .mcp, .sbc')) {
  const h = document.createElement("span"); h.className = "hot"; el.append(h);
}
stg.addEventListener("click", e => { if (cur === 1 && !e.target.closest("#term")) go(2); });
'''
HOT_JS_P = r'''
for (const el of R.querySelectorAll('.client .dev, #coord, .machine .screen, .vm, #sb, .key, .person .av, .vault, .sbadge, .mcp, .sbc')) {
  const h = document.createElement("span"); h.className = "hot"; el.append(h);
}
const skipper = document.createElement("div"); skipper.className = "skip"; skipper.textContent = "Tap outside to skip"; stg.append(skipper);
R.querySelector(".scrim").addEventListener("click", e => { e.stopPropagation(); go(cur + 1); });
'''


DESK_HTML = f"""
  <div class="peek" id="peek">
    <div class="pk" id="pk-web"><img data-src="web-full" alt="The web app: managers with their teams in the sidebar"></div>
    <div class="pk" id="pk-phone"><img data-src="ios-full" alt="The iPhone app: a manager with its team"></div>
    <div class="pk" id="pk-term"><div class="pkbar">~/vendetta<span class="sw"><button class="t1" data-v="chat">chat</button><button class="t2" data-v="claude">claude</button></span></div>
      <div class="pkshots"><img class="tui" data-src="tty-full" alt="The chooser: agents on the left, the chat on the right"><img class="claude" data-src="claude-full" alt="Claude Code in the same terminal"></div></div>
    <button class="pkx" id="pkx" aria-label="Close">×</button>
    <div class="pknote" id="pknote">Click to keep it open</div>
  </div>
  <div class="pop" id="pop"></div>
"""
DESK_JS = """
const peek = R.getElementById("peek"), note = R.getElementById("pknote");
let pinned = false, cool = false;
// After a pinned view closes, previews wait until the mouse is off the apps.
R.getElementById("stage").addEventListener("mousemove", e => { if (cool && !e.target.closest("#web,#term,#phone")) cool = false; });
function open(k) {
  if (peek.classList.contains("on") && peek.dataset.k === k) return;
  hidePop();
  peek.dataset.k = k; peek.classList.add("on"); peek.classList.remove("claude"); pause("peek");
}
function shut() {
  if (pinned) cool = true;
  pinned = false; peek.classList.remove("on", "claude", "pinned"); note.textContent = "Click to keep it open"; resume("peek");
}
for (const k of ["web", "term", "phone"]) {
  const el = R.getElementById(k);
  el.addEventListener("mouseenter", () => { if (!cool) open(k); });
  el.addEventListener("mouseleave", () => { if (!pinned && !cool) shut(); });
  el.addEventListener("click", e => {
    e.stopPropagation(); open(k); pinned = true; peek.classList.add("pinned");
    note.textContent = k === "term" ? "Switch between the chat and Claude · Esc or click outside to close" : "Esc or click outside to close";
  });
}
// A pinned view closes from its button, Esc, or a click beside it; clicks never reach the stage.
peek.addEventListener("click", e => { e.stopPropagation(); if (pinned && !e.target.closest(".pk")) shut(); });
R.getElementById("pkx").addEventListener("click", e => { e.stopPropagation(); shut(); });
document.addEventListener("keydown", e => { if (e.key === "Escape" && peek.classList.contains("on")) shut(); });
document.addEventListener("click", e => { if (pinned && !e.composedPath().includes(peek)) shut(); });
for (const b of R.querySelectorAll(".pkbar button"))
  b.addEventListener("click", e => { e.stopPropagation(); peek.classList.toggle("claude", b.dataset.v === "claude"); });
"""

PHONE_CSS = """
.paused .bars i.on::after{animation-play-state:paused}
.client,.zoom{cursor:pointer}
.zoom{pointer-events:none}
[data-cur="1"] #zw,[data-cur="2"] #zp,[data-cur="3"] #zt{pointer-events:auto}
.hint{position:absolute;right:44px;top:50px;font-size:20px;color:var(--ink-2);z-index:21}
.viewer{position:fixed;inset:0;z-index:2147483000;background:var(--card);color:var(--ink);display:none;flex-direction:column;font:16px var(--font-body)}
.viewer.on{display:flex}
.vbar{height:56px;flex:none;display:flex;align-items:center;gap:8px;padding:0 6px 0 16px;border-bottom:1px solid var(--line);font-size:17px}
.vsw{margin-left:auto;display:none;background:var(--fill);border-radius:9px;padding:3px}
.viewer.tty .vsw{display:flex}
.vsw button{font:15px var(--font-mono);color:var(--ink-3);background:none;border:0;padding:0 14px;min-height:38px;border-radius:7px}
.vsw button.on{background:var(--ink);color:var(--card)}
.vx{width:44px;height:44px;font-size:30px;line-height:1;background:none;border:0;color:var(--ink);margin-left:auto}
.viewer.tty .vx{margin-left:0}
.vscroll{flex:1;overflow:auto;-webkit-overflow-scrolling:touch;overscroll-behavior:contain}
.vscroll img{display:block;max-width:none}
.vhint{position:absolute;bottom:calc(24px + env(safe-area-inset-bottom));left:50%;transform:translateX(-50%);background:var(--ink);color:var(--card);padding:9px 16px;border-radius:20px;font-size:15px;transition:opacity .6s;pointer-events:none;white-space:nowrap}
"""
PHONE_HINT = '<div class="hint">Tap anything</div><div class="pop" id="pop"></div>'
PHONE_VIEWER = """
<div class="viewer" id="viewer"><div class="vbar"><span id="vt"></span>
  <span class="vsw"><button data-v="tty" class="on">chat</button><button data-v="claude">claude</button></span>
  <button class="vx" id="vx" aria-label="Close">×</button></div>
  <div class="vscroll" id="vs"><img id="vimg" alt=""></div><div class="vhint" id="vh">Drag to see the whole screen</div></div>
"""
PHONE_JS = f"""
const IM = {{
  web: ["web-full", "1500px", "Web app"],
  phone: ["ios-full", "100%", "iPhone app"],
  tty: ["tty-full", "1700px", "Terminal"],
  claude: ["claude-full", "900px", "Terminal"],
}};
// The viewer lives in its own root on <body>: inside the page's layout, a transformed
// ancestor would trap it under the site's sticky header.
const VR = document.body.appendChild(document.createElement("div")).attachShadow({{ mode: "open" }});
VR.append(R.querySelector("style").cloneNode(true), R.getElementById("viewer"));
const V = VR.getElementById("viewer"), vimg = VR.getElementById("vimg"), vs = VR.getElementById("vs"), vh = VR.getElementById("vh");
function show(k) {{
  const [key, w, t] = IM[k];
  vimg.src = pic(key); vimg.style.width = w; VR.getElementById("vt").textContent = t; vs.scrollTo(0, 0);
  VR.querySelectorAll(".vsw button").forEach(b => b.classList.toggle("on", b.dataset.v === k));
  vh.style.opacity = k === "phone" ? 0 : 1; setTimeout(() => vh.style.opacity = 0, 2600);
}}
function openV(k) {{ V.className = "viewer on" + (k === "tty" ? " tty" : ""); show(k); pause("viewer"); }}
VR.getElementById("vx").addEventListener("click", e => {{ e.stopPropagation(); V.className = "viewer"; resume("viewer"); }});
VR.querySelectorAll(".vsw button").forEach(b => b.addEventListener("click", () => show(b.dataset.v)));
for (const [id, k] of [["c-web", "web"], ["c-phone", "phone"], ["c-tty", "tty"], ["zw", "web"], ["zp", "phone"], ["zt", "tty"]])
  R.getElementById(id).addEventListener("click", () => openV(k));
"""


def version(file, css, html_in_stage, html_after, js):
    style, body, script = parts(file)
    # extra markup inside the stage (before its last closing div) and after the scaled box
    if html_in_stage:
        cut = body.rfind("</div>")
        if file == "phone.html":
            cut = body.rfind("</div></div>")
        body = body[:cut] + html_in_stage + body[cut:]
    script = script.replace('go(+(new URLSearchParams(location.search).get("s") ?? 0));', "")
    style += css
    return style, body, html_after, script + PAUSE + js + "\ngo(+(new URLSearchParams(location.search).get(\"s\") ?? 0));\n"


d_style, d_body, d_after, d_js = version("stage.html", DESK_CSS + POP_CSS + POP_D + HOT_D, DESK_HTML, "", DESK_JS + "const TIPS = " + json.dumps(TIPS) + ";" + "const COORD = \"s3\", SW = 1280, SH = 800;" + POP_JS + POP_JS_D + HOT_JS_D)
d_body = d_body.replace('<button id="next" aria-label="Next">›</button></div></div>',
                        '<button id="next" aria-label="Next">›</button></div><div class="hint">Hover an app or a box to learn more</div></div>', 1)
p_style, p_body, p_after, p_js = version("phone.html", PHONE_CSS + POP_CSS + POP_P + HOT_P, PHONE_HINT, PHONE_VIEWER, PHONE_JS + "const TIPS = " + json.dumps(TIPS) + ";" + "const COORD = \"s5\", SW = 720, SH = 1280;" + POP_JS + POP_JS_P + HOT_JS_P)

templates = f"""<template id="t-desk"><style>{d_style}</style><div class="scale" id="scale">{d_body}</div></template>
<template id="t-phone"><style>{p_style}</style><div class="scale" id="scale">{p_body}</div>{p_after}</template>"""


def boot(width, param):
    """The script that picks a version for the host's width, scales it to fit, and runs it."""
    return f"""<script>
(() => {{
const DARK = {json.dumps(IMG)}, LIGHT = {json.dumps(IMG_LIGHT)};
const isLight = () => (document.documentElement.dataset.mode || (matchMedia("(prefers-color-scheme: light)").matches ? "light" : "dark")) === "light";
const pic = k => (isLight() && LIGHT[k]) || DARK[k];
const host = document.getElementById("hero");
const desk = {width} >= 860;
const R = host.attachShadow({{ mode: "open" }});
R.append(document.getElementById(desk ? "t-desk" : "t-phone").content.cloneNode(true));
const pictures = () => R.querySelectorAll("img[data-src]").forEach(i => i.src = pic(i.dataset.src));
pictures();
addEventListener("modechange", pictures);
const W = desk ? 1280 : 720;
function scale() {{ R.getElementById("scale").style.zoom = {width} / W; }}
addEventListener("resize", scale); scale();
const PARAM = "{param}";
if (desk) (function (R) {{ {d_js} }})(R);
else (function (R) {{ {p_js} }})(R);
}})();
</script>"""


for name in ("d_js", "p_js"):
    globals()[name] = globals()[name].replace('get("s")', "get(PARAM)")

if standalone:
    page = f"""<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>Vendetta: how it fits together</title>
<style>
@font-face{{font-family:"Inter Variable";src:url({FONTS['sans']});font-weight:100 900}}
@font-face{{font-family:"JetBrains Mono";src:url({FONTS['mono']})}}
{TOKENS}
html,body{{margin:0;background:var(--card);color:var(--ink)}}
#hero{{display:block;margin:0 auto}}
</style></head><body>
<div id="hero"></div>
{templates}
{boot("Math.min(innerWidth - (innerWidth >= 860 ? 24 : 0), 1400)", "s")}
</body></html>
"""
    out = Path(sys.argv[1])
else:
    # Generated by hero/build.py from hero/stage.html and hero/phone.html: edit those.
    page = f"""<div id="hero" class="hero-map"></div>
{templates}
{boot("host.clientWidth", "hero")}
"""
    out = site / "src/components/hero-map.html"
out.write_text(page)
print(out, len(page) // 1024, "KiB")
