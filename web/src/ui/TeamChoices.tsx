// What agents run on: the model and effort pickers a new agent and a manager's
// team share, and the dialog that changes what a manager's agents run with.
import { useEffect, useRef, useState } from "react";
import { type Choice, type LaunchOptions, type LaunchProvider, defaultLabel, modelProblem, projectTeam, sameChoice, suggests, teamChoice } from "../kit/launch";
import { providerName } from "../kit/usage";
import type * as Wire from "../kit/wire";
import { displayName } from "../kit/chatState";
import { store, useApp } from "../model/store";
import { Button, Dialog, Empty, ProviderIcon, Segmented, Spinner } from "./common";

/** The model choice that reveals a field for typing any other model. */
const OTHER_MODEL = "\u0000other";

/**
 * A model and effort of one provider's: its suggested models, any other typed,
 * and its efforts, each on one line of a `.launch-choices` grid. Key it by
 * provider, so a typed model starts over with another. `how` says whether the
 * owner picked a choice or is typing a model.
 */
export function ChoicePicker({
  provider,
  choice,
  onChange,
  onModelEnter,
  modelAction,
  names = { model: "Model", effort: "Effort" },
  shown = names,
  defaults,
  disabled,
}: {
  provider: LaunchProvider;
  choice: Choice;
  onChange: (next: Choice, how: "pick" | "type") => void;
  /** Enter in the typed model's field. */
  onModelEnter?: () => void;
  /** Beside the typed model's field. */
  modelAction?: React.ReactNode;
  /** The choices' accessible names. */
  names?: { model: string; effort: string };
  /** Their labels on screen, where a heading already says whose they are. */
  shown?: { model: string; effort: string };
  /** What Default is labelled and explained with. */
  defaults?: { model?: string; effort?: string; title?: string };
  disabled?: boolean;
}) {
  // A model it does not suggest was typed.
  const [typing, setTyping] = useState(() => !!choice.model && !suggests(provider, choice.model));
  /** Other… was just picked: its field takes the focus. */
  const [asked, setAsked] = useState(false);
  const problem = typing ? modelProblem(choice.model) : undefined;
  const title = defaults?.title ?? `${providerName(provider.provider)}’s own default`;
  const pickModel = (value: string) => {
    const other = value === OTHER_MODEL;
    setTyping(other);
    setAsked(other);
    onChange({ ...choice, model: other ? "" : value }, other ? "type" : "pick");
  };
  return (
    <>
      <span className="launch-choices__label" aria-hidden>
        {shown.model}
      </span>
      <div className="launch-choices__model">
        <Segmented
          label={names.model}
          value={typing ? OTHER_MODEL : choice.model}
          onChange={pickModel}
          disabled={disabled}
          options={[
            { value: "", label: defaultLabel(defaults?.model), title },
            // A model shows by its name; one named only by its id, as an id.
            ...provider.models.map((m) => ({ value: m.id, label: m.name === m.id ? <span className="mono">{m.id}</span> : m.name, title: m.id })),
            { value: OTHER_MODEL, label: "Other…", title: "Type any model the provider takes" },
          ]}
        />
        {typing && (
          <div className="launch-choices__typed">
            <input
              className="mono"
              value={choice.model}
              onChange={(e) => onChange({ ...choice, model: e.target.value }, "type")}
              onKeyDown={(e) => {
                if (e.key === "Enter" && !e.nativeEvent.isComposing) {
                  e.preventDefault();
                  onModelEnter?.();
                }
              }}
              placeholder="Model name"
              aria-label={`${names.model} name`}
              aria-invalid={!!problem}
              disabled={disabled}
              spellCheck={false}
              autoCapitalize="off"
              autoComplete="off"
              autoFocus={asked}
            />
            {modelAction}
          </div>
        )}
        {problem && <span className="field__help is-error">{problem}</span>}
      </div>
      {provider.efforts.length > 0 && (
        <>
          <span className="launch-choices__label" aria-hidden>
            {shown.effort}
          </span>
          <Segmented
            label={names.effort}
            value={choice.effort}
            onChange={(effort) => onChange({ ...choice, effort }, "pick")}
            disabled={disabled}
            options={[{ value: "", label: defaultLabel(defaults?.effort), title }, ...provider.efforts.map((e) => ({ value: e, label: e }))]}
          />
        </>
      )}
    </>
  );
}

/** Where Default comes from for a manager's team in `project`: its workflows' team settings, else the provider's own. */
export function teamDefaults(provider: LaunchProvider, options?: LaunchOptions, project?: string) {
  const team = projectTeam(options, provider, project);
  return {
    model: team.model,
    effort: team.effort,
    title: team.model || team.effort ? "Your workflows’ team settings" : `${providerName(provider.provider)}’s own default`,
  };
}

/** One provider's line in the team dialog: its pickers, set on each pick or a typed model's Enter. */
function TeamProvider({ topic, provider, defaults, saved, onSaved }: { topic: string; provider: LaunchProvider; defaults: ReturnType<typeof teamDefaults>; saved: Choice; onSaved: (choices: Record<string, Wire.LaunchChoice>) => void }) {
  /** What the owner picked or is typing, until the server's reply replaces it. */
  const [draft, setDraft] = useState<Choice>();
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string>();
  /** Bumped when the server's reply or a refusal replaces what was shown, so a typed model starts over. */
  const [shown, setShown] = useState(0);
  const alive = useRef(true);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);
  const choice = draft ?? saved;
  const name = providerName(provider.provider);
  const problem = modelProblem(choice.model);
  const save = async (next: Choice) => {
    setError(undefined);
    if (sameChoice(next, saved)) {
      setDraft(undefined);
      setShown((n) => n + 1);
      return;
    }
    // The field says what is wrong with it.
    if (modelProblem(next.model)) return setDraft(next);
    setDraft(next);
    setSaving(true);
    const result = await store.setTeamChoice(topic, provider.provider, next);
    if (!alive.current) return;
    setSaving(false);
    // Refused: the old values stay.
    setDraft(undefined);
    setShown((n) => n + 1);
    if ("choices" in result) onSaved(result.choices);
    else setError(result.error);
  };
  return (
    <section className="team-choices__provider" aria-label={name} aria-busy={saving}>
      <h3>
        <ProviderIcon provider={provider.provider} size={13} decorative />
        {name}
        {saving && <Spinner size={12} label={`Saving ${name}`} />}
      </h3>
      <div className="launch-choices">
        <ChoicePicker
          key={shown}
          provider={provider}
          choice={choice}
          names={{ model: `${name} model`, effort: `${name} effort` }}
          shown={{ model: "Model", effort: "Effort" }}
          defaults={defaults}
          disabled={saving}
          onChange={(next, how) => (how === "pick" ? void save(next) : setDraft(next))}
          onModelEnter={() => choice.model.trim() && void save(choice)}
          modelAction={
            <Button size="sm" disabled={saving || !!problem || !choice.model.trim() || sameChoice(choice, saved)} onClick={() => void save(choice)}>
              Set
            </Button>
          }
        />
      </div>
      {error && (
        <p className="field__help is-error" role="alert">
          {error}
        </p>
      )}
    </section>
  );
}

/**
 * Team model & effort: what the agents a manager starts run with, by provider,
 * unless it names its own. Each provider shows its choice, Default where the
 * workflows' team settings decide; a pick sets it at once.
 */
export function TeamChoicesDialog({ topic, onClose }: { topic: string; onClose: () => void }) {
  const name = useApp((s) => displayName(s.state, topic));
  const options = useApp((s) => s.launchOptions);
  // Its project's workflows decide Default.
  const project = useApp((s) => {
    const group = s.state.topics[topic]?.group;
    return group ? s.state.groups[group]?.name : undefined;
  });
  const online = useApp((s) => s.link.kind === "online");
  const [choices, setChoices] = useState<Record<string, Wire.LaunchChoice>>();
  const [error, setError] = useState<string>();
  const [reading, setReading] = useState(0);
  useEffect(() => {
    let alive = true;
    setError(undefined);
    // The choices and the providers are read together; without the providers there is nothing to choose, as iOS says.
    const listed = store.launchOptions ? Promise.resolve() : store.refreshLaunchOptions();
    void Promise.all([store.teamChoices(topic), listed]).then(([result]) => {
      if (!alive) return;
      if ("choices" in result) {
        setChoices(result.choices);
        if (!store.launchOptions) setError("Vendetta did not list the providers.");
      } else setError(result.error);
    });
    return () => {
      alive = false;
    };
  }, [topic, reading, online]);
  const loaded = choices && options;
  return (
    <Dialog title="Team model & effort" className="dialog--team" onClose={onClose}>
      <p className="muted small team-choices__intro">
        What agents <strong>{name}</strong> starts run on, unless it names others. Default is your workflows’ team setting.
      </p>
      {error && !loaded ? (
        <Empty title="Team settings unavailable" action={<Button onClick={() => setReading((n) => n + 1)}>Try again</Button>}>
          {error}
        </Empty>
      ) : !loaded ? (
        <div className="center">
          <Spinner label="Loading team settings" />
        </div>
      ) : !options.providers.length ? (
        <Empty title="No providers">The server lists no provider to launch.</Empty>
      ) : (
        options.providers.map((provider) => <TeamProvider key={provider.provider} topic={topic} provider={provider} defaults={teamDefaults(provider, options, project)} saved={teamChoice(choices, provider.provider)} onSaved={setChoices} />)
      )}
    </Dialog>
  );
}
