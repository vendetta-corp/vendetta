// The symbols a plugin names for its buttons and contributions: the providers'
// list and the plugin UI's own, any other drawn as a box.
import { Bell, Box, Calculator, CalendarDays, ChartColumn, Columns3, ClipboardList, Cloud, Code, Crown, GalleryHorizontalEnd, GitBranch, Image, KeyRound, LayoutGrid, List, Mic, Pin, Plus, Server, Sparkles, SquareCheck, Table, Undo2, UserRound, UsersRound, Utensils } from "lucide-react";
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
  check: SquareCheck,
  image: Image,
  table: Table,
  form: ClipboardList,
  chart: ChartColumn,
  cards: GalleryHorizontalEnd,
  calendar: CalendarDays,
  columns: Columns3,
  utensils: Utensils,
  calculator: Calculator,
  pin: Pin,
  undo: Undo2,
};

export function UiIcon({ icon, size = 15 }: { icon?: { symbol?: string } | string; size?: number }) {
  const Symbol = SYMBOLS[uiSymbol(typeof icon === "string" ? icon : icon?.symbol)];
  return <Symbol size={size} aria-hidden />;
}
