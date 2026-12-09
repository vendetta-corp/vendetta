// Writes src/content/docs/running/commands.md from the binary's --help, walking every
// subcommand. Run from website/docs: `VENDETTA_BIN=../../target/itest/vendetta bun
// scripts/commands.ts`; VENDETTA_BIN defaults to `vendetta` on PATH. `--check` writes
// nothing and exits 1 when the page differs from the binary (tests/map.toml runs it).
// Only --help is ever run, in a world of its own: empty XDG folders and a config that
// turns on every shipped plugin registering a command, so the page lists the same
// plugin commands on every host and needs no worker.
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const HERE = dirname(fileURLToPath(import.meta.url));
const BIN = process.env.VENDETTA_BIN ? resolve(process.env.VENDETTA_BIN) : "vendetta";
const OUT = join(HERE, "../src/content/docs/running/commands.md");

// Shipped plugins whose manifest registers a command: each `(NAME, Manifest { … })` of
// SHIPPED in crates/plugins/src/lib.rs with a non-empty `commands`, NAME a string or a
// `const NAME: &str` there.
const manifests = readFileSync(join(HERE, "../../../crates/plugins/src/lib.rs"), "utf8");
const constants = new Map(
  [...manifests.matchAll(/^(?:pub(?:\([a-z]+\))? )?const ([A-Z_]+): &str = "([a-z0-9-]+)";/gm)].map((match) => [match[1], match[2]]),
);
const commanding = [...manifests.matchAll(/^ {4}\(\n {8}("[a-z0-9-]+"|[A-Z_]+),\n([\s\S]*?)^ {4}\),$/gm)]
  .filter((match) => /\bcommands: &\[\(/.test(match[2]))
  .map((match) => (match[1].startsWith('"') ? match[1].slice(1, -1) : constants.get(match[1])))
  .map((name) => {
    if (!name) throw new Error("a shipped plugin's name is a constant commands.ts cannot read");
    return name;
  });
if (commanding.length === 0 || commanding.length !== manifests.match(/\bcommands: &\[\(/g)?.length) {
  throw new Error("commands.ts no longer reads which shipped plugins register commands in crates/plugins/src/lib.rs");
}
const WORLD = mkdtempSync(join(tmpdir(), "vendetta-commands-"));
process.on("exit", () => rmSync(WORLD, { recursive: true, force: true }));
for (const folder of ["config/vendetta", "state", "runtime", "data", "cache"]) {
  mkdirSync(join(WORLD, folder), { recursive: true, mode: 0o700 });
}
writeFileSync(
  join(WORLD, "config/vendetta/config.toml"),
  commanding.map((name) => `[plugins.${name}]\n`).join(""),
);
const ENV = {
  ...process.env,
  NO_COLOR: "1",
  COLUMNS: "100",
  XDG_CONFIG_HOME: join(WORLD, "config"),
  XDG_STATE_HOME: join(WORLD, "state"),
  XDG_RUNTIME_DIR: join(WORLD, "runtime"),
  XDG_DATA_HOME: join(WORLD, "data"),
  XDG_CACHE_HOME: join(WORLD, "cache"),
};

type Help = {
  about: string;
  usage: string;
  // "Arguments:" and "Options:" blocks, as printed.
  blocks: { title: string; lines: string[] }[];
  // What follows the blocks, such as what an `agent` command prints.
  after: string[];
  commands: { name: string; summary: string; plugin: boolean }[];
};

function run(path: string[]): string {
  return execFileSync(BIN, [...path, "--help"], {
    encoding: "utf8",
    timeout: 20_000,
    stdio: ["ignore", "pipe", "pipe"],
    env: ENV,
  });
}

function parse(text: string): Help {
  const lines = text.replace(/\s+$/, "").split("\n");
  const usageAt = lines.findIndex((line) => line.startsWith("Usage:"));
  if (usageAt < 0) throw new Error(`no Usage line in:\n${text}`);
  const about = lines.slice(0, usageAt).join("\n").trim();
  let usageEnd = usageAt + 1;
  while (usageEnd < lines.length && lines[usageEnd].trim() !== "") usageEnd++;
  const usage = lines
    .slice(usageAt, usageEnd)
    .map((line) => line.replace(/^Usage:\s*/, "").trim())
    .join("\n");
  const blocks: Help["blocks"] = [];
  const commands: Help["commands"] = [];
  let title = "";
  let current: string[] = [];
  const after: string[] = [];
  const close = () => {
    if (!title) return;
    if (/commands$/i.test(title)) {
      for (const line of current) {
        const match = /^ {2}(\S+)\s+(.*)$/.exec(line);
        if (match && match[1] !== "help") {
          commands.push({ name: match[1], summary: match[2].trim(), plugin: /^plugin/i.test(title) });
        }
      }
    } else {
      blocks.push({ title, lines: current.filter((line) => line.trim() !== "") });
    }
    title = "";
    current = [];
  };
  for (const line of lines.slice(usageEnd)) {
    const heading = /^([A-Z][A-Za-z ]*):$/.exec(line);
    if (heading && after.length === 0) {
      close();
      title = heading[1];
    } else if (after.length > 0 || (title && line !== "" && !line.startsWith(" "))) {
      // Unindented text past the blocks is the command's closing words.
      if (title) close();
      after.push(line);
    } else if (title) {
      current.push(line);
    }
  }
  close();
  return { about, usage, blocks, commands, after };
}

// Prose from --help, safe as Markdown: its `code` stays, the rest loses its meaning.
function prose(text: string): string {
  return text
    .split("\n")
    .map((line) =>
      line
        .trimStart()
        .split(/(`[^`]*`)/)
        .map((part) =>
          part.startsWith("`")
            ? part
            : part.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/([*_|#])/g, "\\$1"),
        )
        .join(""),
    )
    .join("\n");
}

const root = parse(run([]));
// Options every command repeats from the top level are printed once, there.
const shared = new Set(
  root.blocks.flatMap((block) => (block.title === "Options" ? block.lines.map((line) => line.trim().replace(/\s+/g, " ")) : [])),
);
shared.add("-h, --help Print help");
shared.add("-V, --version Print version");

let count = 0;
function section(path: string[], help: Help, out: string[]): void {
  const name = [BIN_NAME, ...path].join(" ");
  count++;
  out.push(`${path.length === 1 ? "##" : "###"} \`${name}\``, "");
  if (help.about) out.push(prose(help.about), "");
  out.push("```text", help.usage, "```", "");
  for (const block of help.blocks) {
    const lines = block.lines.filter((line) => !shared.has(line.trim().replace(/\s+/g, " ")));
    if (lines.length === 0) continue;
    out.push("```text", `${block.title}:`, ...lines, "```", "");
  }
  if (help.after.length > 0) out.push("```text", ...help.after, "```", "");
  for (const command of help.commands) {
    section([...path, command.name], parse(run([...path, command.name])), out);
  }
}

const BIN_NAME = "vendetta";
const version = execFileSync(BIN, ["--version"], { encoding: "utf8", env: ENV }).trim();
const body: string[] = [];
for (const command of root.commands) {
  section([command.name], parse(run([command.name])), body);
}

const plugins = root.commands
  .filter((command) => command.plugin)
  .map((command) => `\`${command.name}\``)
  .join(", ");
const page = [
  "---",
  "title: Command reference",
  "description: Every vendetta command with its arguments and options, as the binary prints them.",
  "---",
  "",
  "<!-- Generated by docs/scripts/commands.ts from the binary's --help. Do not edit. -->",
  "",
  `Every command of the \`vendetta\` binary. This page is written from \`${version}\`'s own \`--help\`; \`vendetta COMMAND --help\` prints the same for the version you have installed.`,
  "",
  `\`vt\` is a short name for \`vendetta\`. ${plugins} are plugin commands, each served by a plugin's binary installed beside it.`,
  "",
  "## Options for every command",
  "",
  "```text",
  ...root.blocks.filter((block) => block.title === "Options").flatMap((block) => block.lines),
  "```",
  "",
  "## Commands",
  "",
  "| Command | What it does |",
  "| --- | --- |",
  ...root.commands.map(
    (command) => `| [\`vendetta ${command.name}\`](#vendetta-${command.name}) | ${prose(command.summary)} |`,
  ),
  "",
  ...body,
].join("\n");

if (process.argv.includes("--check")) {
  const current = existsSync(OUT) ? readFileSync(OUT, "utf8") : "";
  if (current !== page) {
    console.error(`${OUT} differs from ${BIN} --help; run: VENDETTA_BIN=${BIN} bun scripts/commands.ts`);
    process.exit(1);
  }
  console.log(`${OUT} matches ${version} (${count} commands)`);
} else {
  mkdirSync(dirname(OUT), { recursive: true });
  writeFileSync(OUT, page);
  console.log(`wrote ${OUT} from ${version} (${count} commands)`);
}
