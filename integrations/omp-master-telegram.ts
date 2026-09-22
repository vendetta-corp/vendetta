import type { ExtensionAPI } from "@oh-my-pi/pi-coding-agent";
import telegram from "./oh-my-pi-telegram/index.ts";

// OMP normalizes PI_CODING_AGENT_DIR during startup. Set the companion's legacy
// path override after that step; named-profile OMP storage remains profile-scoped.
export default function (pi: ExtensionAPI) {
    const runtime = process.env.MUXSCOPE_TELEGRAM_RUNTIME;
    if (!runtime?.startsWith("/")) {
        throw new Error("The Telegram companion must be loaded through omp-master");
    }
    process.env.PI_CODING_AGENT_DIR = runtime;
    return telegram(pi);
}
