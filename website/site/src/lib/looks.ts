// The colour (data-tone in styles/global.css) and sign a thing keeps wherever the site names it.
import AppWindow from "@lucide/astro/icons/app-window";
import Bot from "@lucide/astro/icons/bot";
import Clapperboard from "@lucide/astro/icons/clapperboard";
import Container from "@lucide/astro/icons/container";
import FileText from "@lucide/astro/icons/file-text";
import House from "@lucide/astro/icons/house";
import Mic from "@lucide/astro/icons/mic";
import Plug from "@lucide/astro/icons/plug";
import Smartphone from "@lucide/astro/icons/smartphone";
import SquareTerminal from "@lucide/astro/icons/square-terminal";
import UserRoundPlus from "@lucide/astro/icons/user-round-plus";
import Users from "@lucide/astro/icons/users";
import type { CATEGORIES } from "./plugins";

export type Tone = "ask" | "live" | "ready" | "alarm" | "limit" | "agent" | "think" | "web" | "slate";
export type Look = readonly [tone: Tone, icon: typeof Bot];

export const usecaseLooks: Record<string, Look> = {
  developers: ["live", SquareTerminal],
  founders: ["agent", Users],
  friends: ["ready", UserRoundPlus],
  families: ["ask", House],
  video: ["think", Clapperboard],
};

export const categoryLooks: Record<(typeof CATEGORIES)[number], Look> = {
  "Phone and chat": ["ready", Smartphone],
  Terminals: ["live", SquareTerminal],
  Desktop: ["think", AppWindow],
  Voice: ["ask", Mic],
  Pages: ["slate", FileText],
  Integrations: ["limit", Plug],
  Agents: ["agent", Bot],
  "People, sandboxes and hosts": ["web", Container],
};
