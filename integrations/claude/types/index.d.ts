declare module 'claude-code' {
  interface PluginState {
    muxscope: {
      held: { id: string; text: string }[];
      titled: string;
      skills: { name: string; description: string }[];
    }
  }
}
