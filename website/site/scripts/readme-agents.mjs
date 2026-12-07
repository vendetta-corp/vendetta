// Writes the icons of the README's table of supported agents, docs/images/readme/agents/ID-{dark,light}.svg:
// the tiles of the homepage's agents strip (src/components/AgentsStrip.astro), their marks from
// src/lib/agent-marks.ts and their colors from shared/product-tokens.css. Run it after either
// changes: node scripts/readme-agents.mjs
import fs from "node:fs";
import path from "node:path";
import { marks } from "../src/lib/agent-marks.ts";

const out = path.resolve("../../docs/images/readme/agents");

// oklch(L C H) to #rrggbb, as the tokens give them.
function hex(l, c, h) {
  const a = c * Math.cos((h * Math.PI) / 180), b = c * Math.sin((h * Math.PI) / 180);
  const l_ = l + 0.3963377774 * a + 0.2158037573 * b;
  const m_ = l - 0.1055613458 * a - 0.0638541728 * b;
  const s_ = l - 0.0894841775 * a - 1.291485548 * b;
  const [L, M, S] = [l_ ** 3, m_ ** 3, s_ ** 3];
  const rgb = [
    4.0767416621 * L - 3.3077115913 * M + 0.2309699292 * S,
    -1.2684380046 * L + 2.6097574011 * M - 0.3413193965 * S,
    -0.0041960863 * L - 0.7034186147 * M + 1.707614701 * S,
  ];
  return "#" + rgb.map((v) => {
    const x = v <= 0.0031308 ? 12.92 * v : 1.055 * v ** (1 / 2.4) - 0.055;
    return Math.round(Math.min(1, Math.max(0, x)) * 255).toString(16).padStart(2, "0");
  }).join("");
}

const themes = {
  dark: { paper: hex(0.165, 0.004, 264), card: hex(0.195, 0.005, 264), rule: hex(0.265, 0.006, 264),
    rule2: hex(0.35, 0.008, 264), ink: hex(0.95, 0.003, 264), muted: hex(0.68, 0.008, 264), tint: 0.14 },
  light: { paper: hex(0.99, 0.001, 264), card: hex(0.97, 0.002, 264), rule: hex(0.91, 0.003, 264),
    rule2: hex(0.82, 0.005, 264), ink: hex(0.2, 0.006, 264), muted: hex(0.49, 0.01, 264), tint: 0.14 },
};

// `mix(a, b, t)`: a with t of b, in sRGB (close enough to the site's oklab mix at 14%).
function mix(a, b, t) {
  const p = (s) => [1, 3, 5].map((i) => parseInt(s.slice(i, i + 2), 16));
  const [x, y] = [p(a), p(b)];
  return "#" + x.map((v, i) => Math.round(v + (y[i] - v) * t).toString(16).padStart(2, "0")).join("");
}

const agents = [
  { id: "claude", name: "Claude Code", tint: marks.claude.color },
  { id: "codex", name: "Codex" },
  { id: "omp", name: "omp", tint: "#9362f4" },
  { id: "opencode", name: "OpenCode" },
  { id: "gemini", name: "Gemini CLI", tint: "#9177c7" },
  { id: "own", name: "Your agent" },
];

function gradient(id, stops) {
  return `<linearGradient id="${id}" x1="0" y1="0" x2="1" y2="1">${stops
    .map((c, n) => `<stop offset="${(n / (stops.length - 1)) * 100}%" stop-color="${c}"/>`).join("")}</linearGradient>`;
}

function mark(a, t, x, y) {
  // The tile: 36 square at (x, y); the mark centred in it.
  const tile = a.tint
    ? `<rect x="${x + 0.5}" y="${y + 0.5}" width="35" height="35" rx="9" fill="${mix(t.paper, a.tint, 0.14)}" stroke="${mix(t.rule, a.tint, 0.3)}"/>`
    : a.id === "own"
      ? `<rect x="${x + 0.5}" y="${y + 0.5}" width="35" height="35" rx="9" fill="none" stroke="${t.rule2}" stroke-dasharray="3 3"/>`
      : `<rect x="${x + 0.5}" y="${y + 0.5}" width="35" height="35" rx="9" fill="${t.paper}" stroke="${t.rule}"/>`;
  const at = (size, box = 24) => `transform="translate(${x + 18 - size / 2} ${y + 18 - size / 2}) scale(${size / box})"`;
  const stroke = `fill="none" stroke="${t.ink}" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"`;
  const glyph = {
    claude: `<path ${at(20)} fill="${marks.claude.color}" d="${marks.claude.path}"/>`,
    gemini: `<path ${at(20)} fill="url(#gemini)" d="${marks.gemini.path}"/>`,
    omp: `<path ${at(20, 64)} fill="url(#omp)" d="${marks.omp.path}"/>`,
    opencode: `<path ${at(16)} fill="${t.ink}" fill-rule="evenodd" d="${marks.opencode.path}"/>`,
    codex: `<path ${at(20)} ${stroke} d="M4.5 6.5 10 12l-5.5 5.5M12.5 18h7"/>`,
    own: `<path ${at(20)} fill="none" stroke="${t.muted}" stroke-width="2" stroke-linecap="round" d="M12 6v12M6 12h12"/>`,
  }[a.id];
  return tile + glyph;
}

// One tile, 36 square, on the page's own background.
function svg(a, name) {
  const t = themes[name];
  const defs = { gemini: gradient("gemini", marks.gemini.gradient), omp: gradient("omp", marks.omp.gradient) }[a.id] ?? "";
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
