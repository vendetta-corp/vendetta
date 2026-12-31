// What a running agent runs on, its model and effort, each changed where it is shown.
import { useEffect, useState } from "react";
import { choiceOffered, choicePossible, launchOffer, modelProblem, providerChoices } from "../kit/launch";
import { unreachableWorker } from "../kit/models";
import type { AgentInfo } from "../kit/usage";
import { store, useApp } from "../model/store";
import { Button, Spinner } from "./common";
import { useOwnName } from "./newAgentForm";

/** The model choice that reveals a field for typing any other model. */
const OTHER_MODEL = "\u0000other";

/**
 * An agent's model and effort: as pickers where its provider takes a change live, each sent as it is picked, a
 * typed model on Switch or Enter; as words where it does not. The pickers stand still until what its provider
 * takes was read, and while its host is out of reach. The figures are read again once a change was taken.
 */
export function ModelPicks({ topic, info, reread }: { topic: string; info: AgentInfo; reread: () => void }) {
  const known = useApp((s) => providerChoices(s.launchOptions, info.provider));
  const reading = useApp((s) => !s.launchOptions && choicePossible(s.state.topics[topic]));
  const offered = useApp((s) => choiceOffered(s.state.topics[topic], known));
  const away = useApp((s) => {
    const at = s.state.topics[topic];
    return unreachableWorker(at, s.endpoints) ? `${s.workerNameOf(at?.worker)} is unreachable` : undefined;
  });
  const still = reading || !!away;
  const [typing, setTyping] = useState(false);
  const [typed, setTyped] = useState("");
  const [sending, setSending] = useState(false);
  useEffect(() => {
    void store.refreshLaunchOptions();
  }, []);
  const options = useApp((s) => s.launchOptions);
  const harnesses = useApp((s) => s.harnesses);
  const own = useOwnName();
  const { model } = info;
  const name = model?.name || model?.id;
  const choices = offered ? known : reading ? { models: [], efforts: model?.effort ? [model.effort] : [] } : undefined;
  if (!choices)
    return (
      <span className="model-picks">
        <span className="model-picks__name" title={model?.id || undefined}>
          {name ?? "Not recorded"}
        </span>
        {model?.effort && <span className="model-picks__effort">{model.effort}</span>}
      </span>
    );
  const send = async (choice: { model: string; effort: string }) => {
    setSending(true);
    const taken = await store.setAgentChoice(topic, choice, known);
    setSending(false);
    if (taken) {
      setTyping(false);
      setTyped("");
      reread();
    }
  };
  // Its records name a model by its full id, a provider's list often by a short one.
  const listed = choices.models.find((m) => m.id === model?.id) ?? choices.models.find((m) => m.name === name);
  const running = listed?.id ?? model?.id;
  const efforts = known && running ? launchOffer(options, harnesses, known.provider, { model: running, own }).efforts : choices.efforts;
  const problem = modelProblem(typed);
  return (
    <span className="model-picks" aria-busy={sending || reading || undefined}>
      <select
        className="model-picks__name"
        aria-label="Switch model"
        title={away ?? (model?.id || undefined)}
        value={typing ? OTHER_MODEL : (listed?.id ?? "")}
        disabled={sending || still}
        onChange={(e) => {
          const { value } = e.target;
          if (value === OTHER_MODEL) setTyping(true);
          else if (value) void send({ model: value, effort: "" });
        }}
      >
        {!listed && <option value="">{name ?? "Not recorded"}</option>}
        {choices.models.map((m) => (
          <option key={m.id} value={m.id}>
            {m.name}
          </option>
        ))}
        <option value={OTHER_MODEL}>Other…</option>
      </select>
      {efforts.length > 0 && (
        <select className="model-picks__effort" aria-label="Switch effort" title={away} value={model?.effort ?? ""} disabled={sending || still} onChange={(e) => e.target.value && void send({ model: "", effort: e.target.value })}>
          {!model?.effort && <option value="">Effort</option>}
          {model?.effort && !efforts.includes(model.effort) && <option value={model.effort}>{model.effort}</option>}
          {efforts.map((effort) => (
            <option key={effort} value={effort}>
              {effort}
            </option>
          ))}
        </select>
      )}
      {sending && <Spinner size={12} label="Switching" />}
      {away && <span className="model-picks__why">{away}</span>}
      {typing && !away && (
        <span className="model-picks__typed">
          <input
            className="mono"
            value={typed}
            onChange={(e) => setTyped(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && !e.nativeEvent.isComposing && typed.trim() && !problem) void send({ model: typed, effort: "" });
              if (e.key === "Escape") {
                // The field's own Escape, never also its window's or its sheet's.
                e.preventDefault();
                e.stopPropagation();
                setTyping(false);
              }
            }}
            placeholder="Model name"
            aria-label="Model name"
            aria-invalid={!!problem}
            disabled={sending}
            spellCheck={false}
            autoCapitalize="off"
            autoComplete="off"
            autoFocus
          />
          <Button size="sm" disabled={!typed.trim() || !!problem} busy={sending} onClick={() => void send({ model: typed, effort: "" })}>
            Switch
          </Button>
          {problem && <span className="field__help is-error">{problem}</span>}
        </span>
      )}
    </span>
  );
}
