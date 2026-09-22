import { AsyncLocalStorage } from "node:async_hooks";
import { readFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import type { ExtensionAPI, ExtensionContext } from "@oh-my-pi/pi-coding-agent";
import telegram, {
    type TelegramExtensionRuntime,
    type TelegramOwnedTransport,
} from "./oh-my-pi-telegram/index.ts";
import { registerTelegramUpdateHandler } from "./oh-my-pi-telegram/api/updates.ts";
import { renderTelegramMessage } from "./oh-my-pi-telegram/lib/rendering.ts";
import { MuxscopeClient } from "./telegram-mcp.ts";
import { TopicRouter } from "./telegram-topics.ts";

const adapterKey = Symbol.for("muxscope.telegram-topic-adapter");

// OMP resolves its named profile before this factory runs. Only the companion's
// legacy path override points at tmpfs; credentials never enter persistent state.
export default function (pi: ExtensionAPI) {
    const runtime = process.env.MUXSCOPE_TELEGRAM_RUNTIME;
    if (!runtime?.startsWith("/")) {
        throw new Error("The Telegram companion must be loaded through omp-master");
    }
    process.env.PI_CODING_AGENT_DIR = runtime;
    const profile = join(homedir(), ".omp/profiles/muxscope-master/agent");
    const { botId, allowedUserId: ownerId } = JSON.parse(readFileSync(join(runtime, "telegram.json"), "utf8"));
    const config = JSON.parse(readFileSync(join(profile, "mcp.json"), "utf8")).mcpServers.muxscope;
    if (!Number.isSafeInteger(botId) || botId <= 0 || !Number.isSafeInteger(ownerId) || ownerId <= 0) {
        telegram(pi);
        return;
    }

    const globals = globalThis as typeof globalThis & { [adapterKey]?: () => void };
    globals[adapterKey]?.();
    const transportScope = new AsyncLocalStorage<TelegramOwnedTransport | undefined>();
    let bridge: TelegramExtensionRuntime | undefined;
    let context: ExtensionContext | undefined;
    let client: MuxscopeClient | undefined;
    let router: TopicRouter | undefined;
    let timer: NodeJS.Timeout | undefined;
    let generation = 0;
    let lastError = "";

    telegram(pi, {
        leaderThreadName: "Master",
        threadStatePath: ({ botId, ownerId }) => join(profile, `telegram-native-${botId}-${ownerId}.json`),
        bindRuntime(value) { bridge = value; },
    });
    if (!bridge) throw new Error("Install the pinned Muxscope Telegram companion patch first");

    const unregister = registerTelegramUpdateHandler(async (update) => {
        if (!context || !router) return "pass";
        const currentContext = context;
        const currentRouter = router;
        try {
            const transport = bridge!.acquireOwnedTransport();
            const owned = transport?.botId === botId && transport.ownerId === ownerId ? transport : undefined;
            if (owned?.masterTarget?.threadId && update && typeof update === "object") {
                const message = "message" in update ? update.message :
                    "edited_message" in update ? update.edited_message : undefined;
                const callback = "callback_query" in update ? update.callback_query : undefined;
                const callbackMessage = callback && typeof callback === "object" && "message" in callback ?
                    callback.message : undefined;
                for (const candidate of [message, callbackMessage]) {
                    if (candidate && typeof candidate === "object" && "message_thread_id" in candidate &&
                        candidate.message_thread_id === owned.masterTarget.threadId) return "pass";
                }
            }
            return await transportScope.run(owned, async () =>
                await currentRouter.handleUpdate(update) ? "consume" as const : "pass" as const);
        } catch {
            // The companion's registry treats thrown errors as "pass". Do not let
            // a failed worker delivery fall through into the Master's prompt queue.
            try {
                currentContext.ui.notify("Muxscope topic routing failed; inspect the worker before retrying.", "warning");
            } catch {
                // A disposed UI must not turn a consumed worker update into "pass".
            }
            return "consume";
        }
    });

    const suspend = () => {
        generation += 1;
        context = undefined;
        clearTimeout(timer);
        timer = undefined;
        router?.stop();
        router = undefined;
        const previous = client;
        client = undefined;
        return previous?.close();
    };
    globals[adapterKey] = () => {
        unregister();
        void suspend()?.catch(() => {});
    };

    pi.on("session_start", (_event, ctx) => {
        void suspend()?.catch(() => {});
        context = ctx;
        const epoch = generation;
        const sessionClient = new MuxscopeClient({
            command: config.command,
            args: config.args,
            env: config.env,
        });
        client = sessionClient;
        const sessionRouter = new TopicRouter({
            statePath: join(profile, `telegram-workers-${botId}-${ownerId}.json`),
            ownerId, botId, masterPid: process.pid,
            renderReply: (markdown) => renderTelegramMessage(markdown, { mode: "markdown" }),
            mcp: {
                call<T>(name: string, args?: Record<string, unknown>): Promise<T> {
                    if (!transportScope.getStore()?.isActive()) {
                        return Promise.reject(new Error("Telegram transport ownership expired"));
                    }
                    return sessionClient.call<T>(name, args);
                },
            },
            telegram: {
                call<T>(method: string, body: Record<string, unknown>): Promise<T> {
                    const transport = transportScope.getStore();
                    if (!transport?.isActive()) {
                        return Promise.reject(new Error("Telegram transport ownership expired"));
                    }
                    return transport.call<T>(method, body);
                },
            },
            notify(message) {
                if (generation === epoch) ctx.ui.notify(message, "warning");
            },
        });
        router = sessionRouter;
        const tick = async () => {
            if (generation !== epoch) return;
            try {
                const transport = bridge!.acquireOwnedTransport();
                if (transport?.botId === botId && transport.ownerId === ownerId) {
                    await transportScope.run(transport, () => sessionRouter.reconcile());
                    lastError = "";
                }
            } catch {
                const message = "Muxscope topic sync paused; check MCP and Telegram connectivity.";
                if (generation === epoch && lastError !== message) {
                    ctx.ui.notify(message, "warning");
                    lastError = message;
                }
            } finally {
                if (generation === epoch) {
                    timer = setTimeout(() => { void tick(); }, 2_000);
                    timer.unref?.();
                }
            }
        };
        void tick();
    });
    pi.on("session_shutdown", async () => { await suspend(); });
}
