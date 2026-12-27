declare module 'claude-code' {
  interface PluginState {
    vendetta: {
      held: { id: string; text: string }[];
      titled: string;
      skills: { name: string; description: string }[];
      stopped: { session: string; root: string };
      loop: { session: string; root: string; state: 'idle' | 'running'; turns: number };
    }
  }
}
