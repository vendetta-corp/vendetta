// What agents run on: the model and effort menus a new agent and a manager's
// team share, and the dialog that changes what a manager's agents run with.
import { useEffect, useRef, useState } from "react";
import { type Choice, type LaunchOptions, type LaunchProvider, defaultLabel, modelName, modelProblem, projectTeam, sameChoice, suggests, teamChoice } from "../kit/launch";
import { providerName } from "../kit/usage";
import type * as Wire from "../kit/wire";
import { displayName } from "../kit/chatState";
import { store, useApp } from "../model/store";
import { Button, Dialog, Empty, ProviderIcon, SectionLabel, Spinner, cx } from "./common";
import { MenuButton } from "./picks";

/**
 * A model and effort of one provider's, each a menu: its suggested models, any other typed beneath them, and its
 * efforts. Two labelled fields side by side, or with `quiet` two choices of a row. Key it by provider, so a typed
 * model starts over with another. `how` says whether the owner picked a choice or is typing a model.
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
  quiet,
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
  /** What Default is labelled with. */
  defaults?: { model?: string; effort?: string };
  disabled?: boolean;
  quiet?: boolean;
}) {
  /** Other… is picked, whatever its field holds. */
  const [other, setOther] = useState(false);
  // So is a model it does not suggest: typed before, or picked before a newer list dropped it.
  const typing = other || (!!choice.model && !suggests(provider, choice.model));
  /** Other… was just picked: its field takes the focus. */
  const [asked, setAsked] = useState(false);
  const problem = typing ? modelProblem(choice.model) : undefined;
  const fallback = (part: "model" | "effort") => (quiet && !defaults?.[part] ? `Default ${part}` : defaultLabel(defaults?.[part]));
  const pickModel = (value: string, typed = false) => {
    setOther(typed);
    setAsked(typed);
    onChange({ ...choice, model: value }, typed ? "type" : "pick");
  };
  const model = (
    <MenuButton
      label={names.model}
      value={choice.model.trim() ? modelName(provider, choice.model.trim()) : typing ? "Other model" : fallback("model")}
      field={!quiet}
      disabled={disabled}
      wrong={!!problem}
      items={[
        { label: defaultLabel(defaults?.model), selected: !typing && !choice.model, onSelect: () => pickModel("") },
        ...provider.models.map((m) => ({ label: m.name, selected: !typing && choice.model === m.id, onSelect: () => pickModel(m.id) })),
        { label: "Other…", selected: typing, onSelect: () => pickModel("", true) },
      ]}
    />
  );
  const effort = provider.efforts.length > 0 && (
    <MenuButton
      label={names.effort}
      value={choice.effort || fallback("effort")}
      field={!quiet}
      disabled={disabled}
      items={["", ...provider.efforts].map((e) => ({ label: e || defaultLabel(defaults?.effort), selected: choice.effort === e, onSelect: () => onChange({ ...choice, effort: e }, "pick") }))}
    />
  );
  return (
    <>
      {quiet ? model : <PickField label={shown.model}>{model}</PickField>}
      {effort && (quiet ? effort : <PickField label={shown.effort}>{effort}</PickField>)}
      {typing && (
        <div className="picks__typed">
          <input
            className="mono"
            value={choice.model}
            onChange={(e) => {
              setOther(true);
              onChange({ ...choice, model: e.target.value }, "type");
            }}
            onKeyDown={(e) => {
              if (e.key === "Enter" && !e.nativeEvent.isComposing) {
                e.preventDefault();
                onModelEnter?.();
              }
            }}
            placeholder={`Model name for ${providerName(provider.provider)}`}
            aria-label={`${names.model} name`}
            aria-invalid={!!problem}
            disabled={disabled}
            spellCheck={false}
            autoCapitalize="off"
            autoComplete="off"
            autoFocus={asked}
          />
          {modelAction}
          {problem && <span className="field__help is-error">{problem}</span>}
        </div>
      )}
    </>
  );
}

/** A menu under its label, as a dialog's field; the menu's own name says the label to assistive tech. */
export function PickField({ label, children, wide }: { label: string; children: React.ReactNode; wide?: boolean }) {
  return (
    <div className={cx("field", wide && "is-wide")}>
      <span className="field__label" aria-hidden>
        {label}
      </span>
      {children}
    </div>
  );
}

/** Where Default comes from for a manager's team in `project`: its workflows' team settings, else the provider's own. */
export function teamDefaults(provider: LaunchProvider, options?: LaunchOptions, project?: string) {
  const team = projectTeam(options, provider, project);
  return { model: team.model, effort: team.effort };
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
      <SectionLabel
        as="h3"
        title={
          <>
            <ProviderIcon provider={provider.provider} size={13} decorative />
            {name}
          </>
        }
      >
        {saving && <Spinner size={12} label={`Saving ${name}`} />}
      </SectionLabel>
      <div className="picks">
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
  // Its project's workflows decide Default; a shared one's are its sharer's.
  const project = useApp((s) => {
    const group = s.state.groups[s.state.topics[topic]?.group ?? ""];
    return group?.sharedBy ? undefined : group?.name;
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
      <p className="dialog__lead">
        What the agents <strong>{name}</strong> starts run on, unless it names others. Default is your workflows' team setting.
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
