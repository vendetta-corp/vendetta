// What agents run on: the model and effort menus a new agent and a manager's
// team share, and the dialog that changes what a manager's agents run with.
import { useEffect, useRef, useState } from "react";
import { type Choice, type LaunchProvider, type StartWith, defaultLabel, launchOffer, modelName, modelProblem, sameChoice, suggests, teamChoice } from "../kit/launch";
import { providerName } from "../kit/usage";
import type * as Wire from "../kit/wire";
import { displayName } from "../kit/chatState";
import { store, useApp } from "../model/store";
import { Button, Dialog, Empty, ProviderIcon, SectionLabel, Spinner, cx } from "./common";
import { useOwnName } from "./newAgentForm";
import { MenuButton, ReadingPick } from "./picks";

/**
 * A model and effort of one provider's, each a menu: its suggested models, any other typed beneath them, and its
 * efforts. Where nothing is picked, what runs then is the one selected (`start`), or Default names it (`team`); a
 * part neither says is left out. Two
 * labelled fields side by side, or with `quiet` two choices of a row. Key it by provider, so a typed
 * model starts over with another. `how` says whether the owner picked a choice or is typing a model.
 */
export function ChoicePicker({
  provider,
  efforts,
  start,
  team,
  choice,
  onChange,
  onModelEnter,
  modelAction,
  names = { model: "Model", effort: "Effort" },
  shown = names,
  disabled,
  quiet,
}: {
  provider: LaunchProvider;
  /** Those of the model it runs; none leaves the effort out. */
  efforts: readonly string[];
  start: StartWith;
  /** For a manager's team: Default stays a choice, which follows its settings. */
  team?: boolean;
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
  /** What stands for a part not picked, first in its menu: a team's Default, or a model not listed. */
  const noModel = team ? defaultLabel(start.model_label) : start.model && !suggests(provider, start.model) ? start.model_label : undefined;
  const noEffort = team && start.effort ? defaultLabel(start.effort) : undefined;
  const runs = choice.model || (noModel === undefined ? start.model : "");
  const at = choice.effort || (noEffort === undefined ? start.effort : "");
  const pickModel = (value: string, typed = false) => {
    setOther(typed);
    setAsked(typed);
    onChange({ ...choice, model: value }, typed ? "type" : "pick");
  };
  const model = (start.model || choice.model || typing) && (
    <MenuButton
      label={names.model}
      value={choice.model.trim() ? modelName(provider, choice.model.trim()) : typing ? "Other model" : (noModel ?? start.model_label)}
      field={!quiet}
      disabled={disabled}
      wrong={!!problem}
      items={[
        ...(noModel === undefined ? [] : [{ label: noModel, selected: !typing && !choice.model, onSelect: () => pickModel("") }]),
        ...provider.models.map((m) => ({ label: m.name, selected: !typing && runs === m.id, onSelect: () => pickModel(m.id) })),
        { label: "Other…", selected: typing, onSelect: () => pickModel("", true) },
      ]}
    />
  );
  const effort = efforts.length > 0 && (start.effort || choice.effort) && (
    <MenuButton
      label={names.effort}
      value={choice.effort || (noEffort ?? start.effort!)}
      field={!quiet}
      disabled={disabled}
      items={[...(noEffort === undefined ? [] : [""]), ...efforts].map((e) => ({ label: e || noEffort!, selected: at === e, onSelect: () => onChange({ ...choice, effort: e }, "pick") }))}
    />
  );
  return (
    <>
      {model && (quiet ? model : <PickField label={shown.model}>{model}</PickField>)}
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

/** The model and effort while what they can be is still being read. */
export function ReadingChoices({ quiet }: { quiet?: boolean }) {
  return ["Model", "Effort"].map((label) =>
    quiet ? (
      <ReadingPick key={label} label={label} />
    ) : (
      <PickField key={label} label={label}>
        <ReadingPick field label={label} />
      </PickField>
    ),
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

/** One provider's line in the team dialog: its pickers, set on each pick or a typed model's Enter. */
function TeamProvider({ topic, provider, project, saved, onSaved }: { topic: string; provider: LaunchProvider; /** Whose workflows decide Default; empty for none. */ project: string; saved: Choice; onSaved: (choices: Record<string, Wire.LaunchChoice>) => void }) {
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
  const options = useApp((s) => s.launchOptions);
  const harnesses = useApp((s) => s.harnesses);
  const own = useOwnName();
  const offer = (model: string) => launchOffer(options, harnesses, provider.provider, { model, team: project, own });
  const offered = offer(choice.model);
  const name = providerName(provider.provider);
  const problem = modelProblem(choice.model);
  const save = async (picked: Choice) => {
    // An effort the model does not take goes with the one it was picked for.
    const next = offer(picked.model).efforts.includes(picked.effort) ? picked : { ...picked, effort: "" };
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
      {!offered.default.model && !choice.model && <p className="field__help">Its model is chosen in its terminal.</p>}
      <div className="picks">
        <ChoicePicker
          key={shown}
          team
          provider={provider}
          efforts={offered.efforts}
          start={offered.default}
          choice={choice}
          names={{ model: `${name} model`, effort: `${name} effort` }}
          shown={{ model: "Model", effort: "Effort" }}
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
        options.providers.map((provider) => <TeamProvider key={provider.provider} topic={topic} provider={provider} project={project ?? ""} saved={teamChoice(choices, provider.provider)} onSaved={setChoices} />)
      )}
    </Dialog>
  );
}
