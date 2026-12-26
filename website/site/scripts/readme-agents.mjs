// Writes the icons of the README's table of supported agents, docs/images/readme/agents/ID-{dark,light}.svg:
// the marks of the homepage's agents strip (src/components/AgentsStrip.astro) on its tiles, their
// shapes from src/lib/agent-marks.ts and the rest from the app's tokens. Run it after any of them
// changes: node scripts/readme-agents.mjs
import fs from "node:fs";
import path from "node:path";
import { marks } from "../src/lib/agent-marks.ts";

const out = path.resolve("../../docs/images/readme/agents");

const tokens = fs.readFileSync(path.resolve("../../web/src/styles/tokens.css"), "utf8");
const themes = Object.fromEntries(["light", "dark"].map((name, n) => {
  const token = (id) => new RegExp(`--${id}: light-dark\\((#\\w{6}), (#\\w{6})\\)`).exec(tokens)[n + 1];
  return [name, { card: token("panel"), ink: token("ink"), ink2: token("ink-2") }];
}));

// `mix(a, b, t)`: a with t of b, in sRGB (close enough to the site's oklab mix at 12%).
function mix(a, b, t) {
  const p = (s) => [1, 3, 5].map((i) => parseInt(s.slice(i, i + 2), 16));
  const [x, y] = [p(a), p(b)];
  return "#" + x.map((v, i) => Math.round(v + (y[i] - v) * t).toString(16).padStart(2, "0")).join("");
}

const agents = [
  { id: "claude", name: "Claude Code", brand: marks.claude.color },
  { id: "codex", name: "Codex" },
  { id: "omp", name: "omp", brand: "#9362f4" },
  { id: "opencode", name: "OpenCode" },
  { id: "agy", name: "Antigravity CLI", brand: "#4285f4" },
  { id: "own", name: "Your agent" },
];

function gradient(id, stops) {
  return `<linearGradient id="${id}" x1="0" y1="0" x2="1" y2="1">${stops
    .map((c, n) => `<stop offset="${(n / (stops.length - 1)) * 100}%" stop-color="${c}"/>`).join("")}</linearGradient>`;
}

function mark(a, t, x, y) {
  // The tile: 36 square at (x, y); the mark centred in it.
  const brand = a.brand ?? t.ink;
  const box = `<rect x="${x + 0.5}" y="${y + 0.5}" width="35" height="35" rx="9.5"`;
  const tile = a.id === "own"
    ? `${box} fill="none" stroke="${t.ink}" stroke-opacity="0.3" stroke-dasharray="3 3"/>`
    : `${box} fill="${mix(t.card, brand, 0.12)}" stroke="${brand}" stroke-opacity="0.26"/>`;
  const at = (size, box = 24) => `transform="translate(${x + 18 - size / 2} ${y + 18 - size / 2}) scale(${size / box})"`;
  const stroke = `fill="none" stroke="${t.ink}" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"`;
  const glyph = {
    claude: `<path ${at(20)} fill="${marks.claude.color}" d="${marks.claude.path}"/>`,
    agy: `<path ${at(20)} ${stroke} d="${marks.agy.path}"/>`,
    omp: `<path ${at(20, 64)} fill="url(#omp)" d="${marks.omp.path}"/>`,
    opencode: `<path ${at(16)} fill="${t.ink}" fill-rule="evenodd" d="${marks.opencode.path}"/>`,
    codex: `<path ${at(20)} ${stroke} d="M4.5 6.5 10 12l-5.5 5.5M12.5 18h7"/>`,
    own: `<path ${at(20)} fill="none" stroke="${t.ink2}" stroke-width="2" stroke-linecap="round" d="M12 6v12M6 12h12"/>`,
  }[a.id];
  return tile + glyph;
}

// One tile, 36 square, on the page's own background.
function svg(a, name) {
  const t = themes[name];
  const defs = { omp: gradient("omp", marks.omp.gradient) }[a.id] ?? "";
  return `<svg xmlns="http://www.w3.org/2000/svg" width="36" height="36" viewBox="0 0 36 36" role="img" aria-label="${a.name}">
${defs ? `<defs>${defs}</defs>\n` : ""}${mark(a, t, 0, 0)}
</svg>
`;
}

fs.mkdirSync(out, { recursive: true });
for (const a of agents) {
  for (const name of Object.keys(themes)) fs.writeFileSync(path.join(out, `${a.id}-${name}.svg`), svg(a, name));
}
console.log(`readme-agents: wrote ${agents.length * 2} icons in docs/images/readme/agents`);
