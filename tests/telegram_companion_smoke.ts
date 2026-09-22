// Run with: bun tests/telegram_companion_smoke.ts /path/to/oh-my-pi-telegram
// Uses the real patched companion, synthetic credentials, and an in-process Bot API.
import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { spawnSync } from "node:child_process";
import { setTimeout as delay } from "node:timers/promises";
import { TopicRouter } from "../integrations/telegram-topics.ts";

interface OwnedTransport {
    botId: number;
    ownerId: number;
    masterTarget: { threadId: number };
    isActive(): boolean;
    call(method: string, body: Record<string, unknown>): Promise<unknown>;
}
interface RuntimeBridge {
    acquireOwnedTransport(): OwnedTransport | undefined;
}

if (process.argv[2] !== "--child") {
    const companion = process.argv[2];
    assert(companion, "Pass the patched companion checkout path");
    const root = mkdtempSync(join(tmpdir(), "muxscope-telegram-runtime-"));
    try {
        const { renderTelegramMessage } = await import(pathToFileURL(join(resolve(companion), "lib/rendering.ts")).href);
        const sent: Array<Record<string, unknown>> = [];
        let completed = false;
        const markdown = "**Bold** and `x < 2`.\n\n```js\n" + 'console.log("<&>");\n'.repeat(400) + "```";
        const worker = { id: "worker", conversation_key: "conversation", process_key: "process", provider: "omp",
            session_id: "session", title: "Formatting", state: "idle", pid: 100, project: "smoke" };
        const router = new TopicRouter({
            statePath: join(root, "formatting.json"), botId: 123, ownerId: 77, masterPid: 999,
            renderReply: text => renderTelegramMessage(text, { mode: "markdown" }),
            notify: text => { throw new Error(text); },
            mcp: { async call<T>(name: string, args: Record<string, unknown> = {}): Promise<T> {
                const result = name === "list_agents" ? { agents: [worker] } :
                    name === "read_agent" ? { id: "worker", text: "**literal snapshot**" } :
                    { cursor: completed ? "1" : "0", supported: true, untrusted: true,
                        messages: completed && args.cursor === "0" ? [{ id: "reply", text: markdown }] : [] };
                return result as T;
            } },
            telegram: { async call<T>(method: string, params: Record<string, unknown>): Promise<T> {
                if (method === "sendMessage") sent.push(params);
                return (method === "createForumTopic" ? { message_thread_id: 900 } : { message_id: sent.length }) as T;
            } },
        });
        try {
            await router.reconcile();
            completed = true;
            await router.reconcile();
            const formatted = sent.filter(message => message.parse_mode === "HTML");
            assert(formatted.length > 1, "Long formatted reply must be split");
            const rendered = formatted.map(message => String(message.text)).join("\n");
            assert(rendered.includes("<b>Bold</b>"), "Bold was sent as raw Markdown");
            assert(rendered.includes("<code>x &lt; 2</code>"), "Inline code was not escaped/formatted");
            assert.equal((rendered.match(/console\.log/g) ?? []).length, 400, "Code content was lost or duplicated");
            for (const message of formatted) {
                assert(String(message.text).length <= 4096);
                assert.equal((String(message.text).match(/<pre>/g) ?? []).length, (String(message.text).match(/<\/pre>/g) ?? []).length);
            }
            await router.handleUpdate({ update_id: 1, message: { message_thread_id: 900, message_id: 1,
                chat: { id: 77, type: "private" }, from: { id: 77, is_bot: false }, text: "/read" } });
            const snapshot = sent.at(-1)!;
            assert(String(snapshot.text).includes("**literal snapshot**"));
            assert.equal(snapshot.parse_mode, undefined, "Terminal snapshots must remain literal");
            await router.reconcile();
            assert.equal(sent.filter(message => message.parse_mode === "HTML").length, formatted.length, "Reply replayed");
            console.log("PASS worker Markdown rendering, escaped code, balanced long chunks, literal snapshots, no replay");
        } finally { router.stop(); }
        for (const stage of [1, 2]) {
            const runtimeDir = join(root, `runtime-${stage}`);
            mkdirSync(runtimeDir, { mode: 0o700 });
            writeFileSync(join(runtimeDir, "telegram.json"), JSON.stringify({
                botToken: "123:TEST_ONLY", botId: 123, botUsername: "test_bot", allowedUserId: 77,
            }), { mode: 0o600 });
            const child = spawnSync(process.execPath, [import.meta.path, "--child", resolve(companion), root, String(stage)], {
                env: { ...process.env, PI_CODING_AGENT_DIR: runtimeDir },
                encoding: "utf8", timeout: 30_000,
            });
            assert.equal(child.status, 0, child.stderr || child.stdout || "Companion smoke child failed");
            process.stdout.write(child.stdout);
        }
    } finally {
        rmSync(root, { recursive: true, force: true });
    }
} else {
    const companion = process.argv[3];
    const root = process.argv[4];
    const stage = Number(process.argv[5]);
    const statePath = join(root, "native-state.json");
    const calls: string[] = [];
    let messageId = 500;
    let rejection: "rate-limit" | "lost-lock" | "unknown" | undefined;
    globalThis.fetch = async (input, init = {}) => {
        const url = String(input);
        assert(url.startsWith("https://api.telegram.org/bot123:TEST_ONLY/"), "Unexpected network access");
        const method = url.split("/").at(-1)!;
        calls.push(method);
        if (method === "sendMessage" && rejection) {
            const behavior = rejection;
            rejection = undefined;
            if (behavior === "lost-lock") writeFileSync(join(process.env.PI_CODING_AGENT_DIR!, "locks.json"), "{}\n");
            const status = behavior === "unknown" ? 500 : 429;
            return Response.json({ ok: false, error_code: status, description: "Synthetic rejection", parameters: { retry_after: 0 } }, { status });
        }
        if (method === "getUpdates") {
            const pending = Promise.withResolvers<Response>();
            const abort = () => pending.reject(new DOMException("Stopped", "AbortError"));
            if (init.signal?.aborted) abort();
            else init.signal?.addEventListener("abort", abort, { once: true });
            return pending.promise;
        }
        let result: unknown;
        switch (method) {
            case "getMe":
                result = { id: 123, is_bot: true, first_name: "Test", username: "test_bot", has_topics_enabled: true };
                break;
            case "createForumTopic":
                result = { message_thread_id: 101, name: "Generated", icon_color: 0 };
                break;
            case "sendMessage":
                result = { message_id: ++messageId };
                break;
            case "getChat":
                result = { id: 77, type: "private", first_name: "Owner" };
                break;
            case "deleteWebhook": case "setMyCommands": case "editForumTopic":
            case "closeForumTopic": case "reopenForumTopic": case "sendChatAction":
                result = true;
                break;
            default:
                throw new Error(`Unexpected Bot API method: ${method}`);
        }
        return Response.json({ ok: true, result });
    };
    const handlers = new Map<string, Function>();
    const commands = new Map<string, { handler: Function }>();
    const pi = {
        on: (event: string, handler: Function) => handlers.set(event, handler),
        registerCommand: (name: string, command: { handler: Function }) => commands.set(name, command),
        registerTool: () => {},
        sendUserMessage: () => { throw new Error("Unexpected model prompt"); },
        getCommands: () => [],
        getThinkingLevel: () => "medium",
    };
    const { default: extension } = await import(pathToFileURL(join(companion, "index.ts")).href);
    let bridge: RuntimeBridge | undefined;
    extension(pi, {
        leaderThreadName: "Master",
        threadStatePath: () => statePath,
        bindRuntime(value: RuntimeBridge) { bridge = value; },
    });
    assert(bridge, "Missing owned transport integration");
    assert.equal(bridge.acquireOwnedTransport(), undefined, "Transport must be unavailable before session/lock acquisition");
    const ctx = {
        cwd: root, hasUI: true, mode: "interactive",
        ui: {
            theme: { fg: (_token: string, text: string) => text },
            setStatus: () => {}, notify: () => {},
            confirm: () => { throw new Error("Unexpected ownership takeover"); },
        },
        isIdle: () => true, hasPendingMessages: () => false, abort: () => {},
    };
    try {
        await handlers.get("session_start")!({}, ctx);
        await commands.get("telegram-connect")!.handler("", ctx);
        let transport = bridge.acquireOwnedTransport();
        for (let n = 0; !transport && n < 100; n++) {
            await delay(20);
            transport = bridge.acquireOwnedTransport();
        }
        assert(transport, "Connected leader did not expose owned transport");
        assert.equal(transport.ownerId, 77);
        assert.equal(transport.botId, 123);
        assert.equal(transport.masterTarget.threadId, 101);
        const before = calls.length;
        await assert.rejects(transport.call("sendMessage", { chat_id: 88, text: "forbidden" }));
        const lockPath = join(process.env.PI_CODING_AGENT_DIR!, "locks.json");
        const savedLock = readFileSync(lockPath);
        writeFileSync(lockPath, "{}\n");
        try {
            assert.equal(transport.isActive(), false, "Lost lock left transport active");
            assert.equal(bridge.acquireOwnedTransport(), undefined);
            await assert.rejects(transport.call("sendMessage", { chat_id: 77, text: "lost owner" }));
            assert.equal(calls.length, before, "Lost-lock operation reached Telegram");
        } finally {
            writeFileSync(lockPath, savedLock);
        }
        await assert.rejects(transport.call("deleteForumTopic", { chat_id: 77, message_thread_id: 101 }));
        assert.equal(calls.length, before, "Forbidden operations reached Telegram");
        await transport.call("sendMessage", { chat_id: 77, message_thread_id: 900, text: "router-owned worker reply" });
        const beforeRetry = calls.length;
        rejection = "rate-limit";
        await transport.call("sendMessage", { chat_id: 77, message_thread_id: 900, text: "safe retry" });
        assert.equal(calls.length, beforeRetry + 2, "An explicit 429 should retry once");
        rejection = "unknown";
        const beforeUnknown = calls.length;
        await assert.rejects(transport.call("sendMessage", { chat_id: 77, text: "uncertain commit" }));
        assert.equal(calls.length, beforeUnknown + 1, "An uncertain commit was retried");
        rejection = "lost-lock";
        const beforeLostRetry = calls.length;
        try {
            await assert.rejects(transport.call("sendMessage", { chat_id: 77, text: "ownership lost during retry" }));
            assert.equal(calls.length, beforeLostRetry + 1, "Retry escaped the ownership fence");
        } finally {
            writeFileSync(lockPath, savedLock);
        }
        await handlers.get("session_shutdown")!({}, ctx);
        assert.equal(transport.isActive(), false);
        const afterShutdown = calls.length;
        await assert.rejects(transport.call("sendMessage", { chat_id: 77, text: "stale" }));
        assert.equal(calls.length, afterShutdown, "Retired transport reached Telegram");
        const snapshot: unknown = JSON.parse(readFileSync(statePath, "utf8"));
        assert(snapshot && typeof snapshot === "object" && "threads" in snapshot && Array.isArray(snapshot.threads));
        assert(snapshot.threads.some((thread: unknown) => thread && typeof thread === "object" &&
            "threadName" in thread && thread.threadName === "Master" &&
            "target" in thread && thread.target && typeof thread.target === "object" &&
            "threadId" in thread.target && thread.target.threadId === 101));
        assert.equal(statSync(statePath).mode & 0o777, 0o600, "Native topic metadata must be private");
        assert(!JSON.stringify(snapshot).includes("busSecret"), "Persistent state exposed ephemeral bus credentials");
        assert(!JSON.stringify(snapshot).includes("TEST_ONLY"), "Persistent state exposed bot token");
        assert.equal(calls.filter(method => method === "createForumTopic").length, stage === 1 ? 1 : 0,
            "Restart should reuse the existing Master topic");
        console.log(`PASS companion stage ${stage}: ownership fence, private target, Master topic ${stage === 1 ? "creation" : "reuse"}, credential-free state`);
    } finally {
        await handlers.get("session_shutdown")?.({}, ctx);
    }
}
