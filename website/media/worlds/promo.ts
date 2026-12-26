// The developer world for the promo: the same board, with its agents spread over five
// harnesses, and the rate limiting question worded as its terminal and phone takes word it.
import dev from "./dev";
import { type Mock, tools } from "./lib";

export default function promo(m: Mock) {
  dev(m);
  const w = m.world;
  const { said, ago } = tools(m);
  for (const [topic, provider] of Object.entries({ t5: "opencode", t6: "agy" })) w.topics[topic].provider = w.providers[topic] = provider;
  for (let i = w.messages.length - 1; i >= 0; i--) if (w.messages[i].topic === "t2") w.messages.splice(i, 1);
  delete w.drafts.t2;
  said("t2", 21, "owner", "Add rate limiting to the public API, per API key.");
  said("t2", 20, "agent", "The API runs as three replicas, so a limit kept in memory would be three times the configured rate.");
  m.questions.ask(
    "t2", "rate",
    [{
      question: "Where should the limiter keep its counters?",
      options: [
        { label: "Redis", detail: "Shared by all replicas" },
        { label: "Postgres", detail: "No new service" },
        { label: "In process", detail: "Simplest, per replica" },
      ],
      recommended: 0,
    }],
    { then: "Redis it is. I'm writing the limiter layer with a sliding window per key now.", ts: ago(19), live: false },
  );
}
