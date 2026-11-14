// The symbols a plugin names for its buttons and contributions: the providers'
// list and the plugin UI's own, any other drawn as a box.
import { Bell, Box, Cloud, Code, Crown, GitBranch, KeyRound, LayoutGrid, List, Mic, Plus, Server, Sparkles, UserRound, UsersRound } from "lucide-react";
import { type ComponentType } from "react";
import { type UiSymbol, uiSymbol } from "../../kit/ui";

const SYMBOLS: Record<UiSymbol, ComponentType<{ size?: number; "aria-hidden"?: boolean }>> = {
  code: Code,
  git: GitBranch,
  cloud: Cloud,
  key: KeyRound,
  mic: Mic,
  sparkles: Sparkles,
  server: Server,
  person: UserRound,
  crown: Crown,
  box: Box,
  grid: LayoutGrid,
  plus: Plus,
  team: UsersRound,
  list: List,
  bell: Bell,
};

export function UiIcon({ icon, size = 15 }: { icon?: { symbol?: string } | string; size?: number }) {
  const Symbol = SYMBOLS[uiSymbol(typeof icon === "string" ? icon : icon?.symbol)];
  return <Symbol size={size} aria-hidden />;
}
