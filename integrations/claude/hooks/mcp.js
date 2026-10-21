// Claude Code never restarts a stdio MCP server that exits, so the Master would
// lose its Muxscope tools for the rest of its life. While idle, probe the server
// with a read-only tool; only a rejected call (not a slow one) reconnects it.
export const SERVER = 'muxscope';
const PROBE = 'scheduler_status';
const INTERVAL = 30_000;
const MAX_SKIP = 20;

export class McpKeeper {
  constructor() {
    this.timer = null;
    this.checking = false;
    this.failures = 0;
    this.skip = 0;
  }

  start(api, idle) {
    this.timer?.cancel();
    this.timer = api.clock.every(INTERVAL, () => { void this.check(api, idle); });
  }

  stop() {
    this.timer?.cancel();
    this.timer = null;
  }

  async connected(api) {
    try { await api.mcp.call(SERVER, PROBE, {}); return true; }
    catch { return false; }
  }

  async check(api, idle) {
    if (this.checking || !idle()) return;
    if (this.skip > 0) { this.skip--; return; }
    this.checking = true;
    try {
      if (await this.connected(api)) { this.failures = 0; return; }
      if (!idle()) return;
      try { await api.command.run({ command: 'mcp', args: `reconnect ${SERVER}` }); } catch {}
      if (await this.connected(api)) { this.failures = 0; return; }
      // Back off while the server stays down: 1, 2, 4 ... up to 20 skipped checks.
      this.skip = Math.min(2 ** this.failures, MAX_SKIP);
      this.failures++;
    } finally { this.checking = false; }
  }
}
