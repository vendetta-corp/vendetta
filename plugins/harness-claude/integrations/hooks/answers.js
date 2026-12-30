// Claude's built-ins that open a panel in its terminal, sent from Vendetta.
// A panel holds Claude's keys until someone closes it there, and no Mod API
// closes one, so none runs from Vendetta: the info-only ones are answered in
// the chat from what the Mod reads, the rest refused before they run.

/** Info-only panels the Mod answers, run bare. */
const ANSWERED = new Set([
  'agents', 'diff', 'doctor', 'hooks', 'mcp', 'memory', 'permissions', 'release-notes', 'skills', 'tasks',
]);

/** Panels and pickers with nothing for a chat to show: refused whatever their arguments. */
const PANELS = new Set([
  'config', 'extra-usage', 'ide', 'insights', 'keybindings', 'login', 'logout', 'output-style', 'plugin',
  'privacy-settings', 'resume', 'rewind', 'terminal-setup', 'theme', 'usage-credits',
]);

/** Commands that open a picker only when run bare; with arguments they run. */
const BARE_PICKERS = new Set(['color', 'effort', 'export', 'model']);

/** The most an answer holds, in characters. */
export const MAX_ANSWER = 12000;
/** The most rows one list in an answer shows. */
const MAX_ROWS = 60;

/** `answer` for an info-only panel answered in the chat, `refuse` for one
 * that only opens in the terminal, null for a command that runs. */
export function localCommand(name, args) {
  const bare = !String(args ?? '').trim();
  if (ANSWERED.has(name) && bare) return 'answer';
  if (PANELS.has(name) || ANSWERED.has(name) || (BARE_PICKERS.has(name) && bare)) return 'refuse';
  return null;
}

/** The one line a refused command's chat reads. */
export const refusal = name => `/${name} opens a panel in Claude's terminal; run it there.`;

const tokens = n => {
  if (!Number.isFinite(n) || n < 1000) return `${Math.max(0, Math.round(n || 0))}`;
  if (n < 1e6) return `${Math.floor(n / 100) / 10}k`.replace('.0k', 'k');
  return `${Math.floor(n / 1e5) / 10}M`.replace('.0M', 'M');
};

/** `rows` under `title`, at most MAX_ROWS of them, or `empty` with none. */
function list(title, rows, empty) {
  if (!rows.length) return empty;
  const shown = rows.slice(0, MAX_ROWS).map(row => `• ${row}`);
  if (rows.length > MAX_ROWS) shown.push(`…and ${rows.length - MAX_ROWS} more`);
  return [`${title} (${rows.length}):`, ...shown].join('\n');
}

async function engine(api, key) {
  try { return (await api.engine[key]())?.value; } catch { return undefined; }
}

async function breakdown(api) {
  // Counted locally: no request leaves.
  return (await api.session.usage({ breakdown: 'summary' }))?.context?.breakdown ?? null;
}

const answers = {
  async mcp(api) {
    const servers = await engine(api, 'servers');
    if (!Array.isArray(servers)) return 'The MCP servers could not be read.';
    const tools = new Map();
    try {
      for (const tool of (await breakdown(api))?.mcpTools ?? []) tools.set(tool.serverName, (tools.get(tool.serverName) ?? 0) + 1);
    } catch { /* Counts left out. */ }
    return list('MCP servers', servers.map(server => {
      const count = tools.get(server.name);
      return `${server.name} (${server.scope}): ${server.state}${count ? `, ${count} tools` : ''}`;
    }), 'No MCP servers are configured.');
  },
  async memory(api) {
    const files = (await breakdown(api))?.memoryFiles ?? [];
    return list('Memory files loaded', files.map(file => `${file.type}: ${file.path} (${tokens(file.tokens)} tokens)`),
      'No memory files are loaded.');
  },
  async agents(api, bridge) {
    const defined = (await breakdown(api))?.agents ?? [];
    const parts = [list('Agents', defined.map(agent => `${agent.agentType} (${agent.source})`), 'No custom agents are defined.')];
    const running = bridge.subagents();
    if (running.length) parts.push(list('Running now', running.map(agent => [agent.description, agent.kind].filter(Boolean).join(' · ')), ''));
    return parts.join('\n\n');
  },
  async skills(api) {
    const skills = (await breakdown(api))?.skills?.skillFrontmatter ?? [];
    return list('Skills', skills.map(skill => `${skill.name} (${skill.pluginName ? `plugin ${skill.pluginName}` : skill.source})`),
      'No skills are available.');
  },
  async hooks(api) {
    const hooks = (await api.settings.read())?.hooks;
    const rows = [];
    for (const [event, matchers] of Object.entries(hooks && typeof hooks === 'object' ? hooks : {})) {
      for (const entry of Array.isArray(matchers) ? matchers : []) {
        for (const hook of Array.isArray(entry?.hooks) ? entry.hooks : []) {
          const what = hook?.command ?? hook?.url ?? hook?.prompt ?? hook?.type ?? 'hook';
          rows.push(`${event}${entry.matcher ? ` [${entry.matcher}]` : ''}: ${String(what).slice(0, 160)}`);
        }
      }
    }
    return list('Hooks in settings', rows, 'No hooks are set in settings.');
  },
  async permissions(api) {
    const mode = await engine(api, 'mode');
    const rules = await engine(api, 'rules');
    const parts = [`Permission mode: ${typeof mode === 'string' ? mode : 'unknown'}`];
    if (!rules) return `${parts[0]}\nThe rules could not be read.`;
    for (const behavior of ['allow', 'ask', 'deny']) {
      const rows = rules.rules.filter(rule => rule.behavior === behavior).map(rule => `${rule.rule} (${rule.source})`);
      if (rows.length) parts.push(list(`${behavior[0].toUpperCase()}${behavior.slice(1)}`, rows, ''));
    }
    if (rules.directories.length) parts.push(list('Directories', rules.directories.map(dir => `${dir.path} (${dir.source})`), ''));
    if (parts.length === 1) parts.push('No permission rules are set.');
    return parts.join('\n\n');
  },
  async tasks(api, bridge) {
    const running = bridge.subagents().map(agent => `Agent: ${[agent.description, agent.kind].filter(Boolean).join(' · ')}`);
    // The helper sees more of the commands and watchers than the Mod.
    const work = (bridge.pending?.background ?? []).filter(item => item.kind !== 'subagent').map(item => `${item.kind === 'task' ? 'Task' : item.kind === 'monitor' ? 'Monitor' : 'Shell'}: ${item.id}`);
    return list('Running in the background', [...running, ...work], 'Nothing runs in the background.');
  },
  async diff(api) {
    const copy = await api.vcs.detect({ path: '.' });
    if (!copy) return 'This folder is not under version control.';
    const diff = await api.vcs.diff({ path: '.', vcs: copy.vcs, base: 'head', isStatOnly: true });
    if (!Array.isArray(diff?.files)) return 'The changes could not be read.';
    const rows = diff.files.map(file => {
      const name = file.renamedFrom ? `${file.renamedFrom} → ${file.path}` : file.path;
      if (file.isUntracked) return `${name} (new)`;
      if (file.isBinary) return `${name} (binary)`;
      return `${name} +${file.added} −${file.removed}`;
    });
    return list('Uncommitted changes', rows, 'No uncommitted changes.');
  },
  async doctor(api) {
    const lines = [];
    try {
      const version = await api.session.version();
      lines.push(`Claude Code ${version.version}${version.builtAt ? `, built ${version.builtAt.slice(0, 10)}` : ''}`);
    } catch { lines.push('Claude Code version unknown'); }
    const plugins = await engine(api, 'plugins');
    if (Array.isArray(plugins)) {
      const failed = plugins.filter(plugin => plugin.state === 'failed').map(plugin => plugin.name);
      const on = plugins.filter(plugin => plugin.state === 'enabled').length;
      lines.push(`Plugins: ${on} on${failed.length ? `; failed: ${failed.join(', ')}` : ''}`);
    }
    const servers = await engine(api, 'servers');
    if (Array.isArray(servers)) {
      const bad = servers.filter(server => server.state === 'failed' || server.state === 'needs-auth')
        .map(server => `${server.name} (${server.state})`);
      const up = servers.filter(server => server.state === 'connected').length;
      lines.push(`MCP servers: ${up} connected${bad.length ? `; ${bad.join(', ')}` : ''}`);
    }
    const mode = await engine(api, 'mode');
    if (typeof mode === 'string') lines.push(`Permission mode: ${mode}`);
    return lines.join('\n');
  },
  async 'release-notes'(api) {
    let version = null;
    try { version = (await api.session.version()).base ?? null; } catch { /* The newest notes. */ }
    const root = (await api.session.info())?.configRoot;
    let text = '';
    try { if (root) text = await api.fs.read(`${root}/cache/changelog.md`); } catch { /* None cached. */ }
    const sections = String(text).split(/^## /m).slice(1);
    const section = sections.find(part => version && part.startsWith(`${version}\n`)) ?? sections[0];
    if (!section) return 'Claude Code has no release notes cached yet.';
    const [heading, ...body] = section.trimEnd().split('\n');
    return [`Claude Code ${heading.trim()}`, ...body.filter(line => line.trim())].join('\n');
  },
};

/** The chat's answer to an info-only panel, from what the Mod reads; at most
 * MAX_ANSWER characters. */
export async function answerCommand(api, bridge, name) {
  let text;
  try { text = await answers[name](api, bridge); } catch { text = `/${name} could not be read from Claude.`; }
  const chars = [...String(text ?? '')];
  return chars.length <= MAX_ANSWER ? chars.join('') : `${chars.slice(0, MAX_ANSWER - 1).join('')}…`;
}
