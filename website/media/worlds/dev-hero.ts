// The developer world a moment earlier, for the films: the rate limiting agent is
// still working. Beat `ask` has it ask its question; once that is answered it works on.
// Its chat says what its terminal says in media/capture/terminal (the `rate-n` screens).
import dev from "./dev";
import { type Mock, tools } from "./lib";

export default function devHero(m: Mock) {
  dev(m);
  const w = m.world;
  const { said } = tools(m);
  for (let i = w.messages.length - 1; i >= 0; i--) if (w.messages[i].topic === "t2") w.messages.splice(i, 1);
  delete w.drafts.t2;
  w.topics.t2 = { ...w.topics.t2, state: "running" };
  w.topics.t2.detail = "Read(deploy/compose.yaml)";
  said("t2", 6, "owner", "Add rate limiting to the public API, per API key.");
  said("t2", 5, "agent", "The API runs as three replicas, so a limit kept in memory would be three times the configured rate.");
  const line = m.custom.runningLine;
  m.custom.runningLine = (topic: string) => (topic === "t2" ? "Reading the deploy config." : line?.(topic));

  let asked = false;
  m.custom.beats.ask = () => {
    asked = true;
    m.engine.setState("t2", "question");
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
      { then: "Redis it is. I'm writing the limiter layer with a sliding window per key now." },
    );
  };
  // The mock's agents rest after an answer; this one writes the limiter.
  m.engine.emitted.add(() => {
    if (asked && !w.drafts.t2 && m.world.topics.t2.state === "idle") setTimeout(() => m.world.topics.t2.state === "idle" && m.engine.setState("t2", "running"), 0);
  });
}
