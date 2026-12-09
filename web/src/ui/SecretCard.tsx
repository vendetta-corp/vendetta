import { ChevronDown, ChevronUp, CircleCheck, CircleMinus, CircleX, Clock, KeyRound } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import type { Choice, Message } from "../kit/models";
import { agentName, agentText, itemWords, outcomeWords, requesterWords, saveWords, secretProvider, secretVerb, secretWhat, timeLeft } from "../kit/secrets";
import type * as Wire from "../kit/wire";
import { store } from "../model/store";
import { Button, type Confirmation, ConfirmDialog, cx } from "./common";
import { useNow } from "./plugin/motion";

/** A press the server answers only with a toast must not lock the card. */
const PRESS_HOLD_MS = 8000;

/**
 * An agent's request for a secret (docs/app-protocol.md, "Secret requests"), as
 * the iOS app draws it: who asks for what, the agent's own words and command
 * marked as its own, a save's vault picker, and the default way to allow beside
 * Deny with the other ways under them. A save's vault is picked here and goes
 * with the choice pressed. Once decided it folds to one line saying how it
 * ended, which opens on a click. It never shows a value: the request holds
 * none. Only buttons the message still holds can be pressed, and Always, which
 * outlives the request, asks first. The agent's words (its title, reason,
 * command, and a save's title) are drawn without bidi controls or invisible
 * characters, isolated, and its title quoted, so none reads as the app's.
 */
export function SecretCard({ card, message }: { card: Wire.SecretCard; message: Message }) {
  const open = !card.decision;
  const [opened, setOpened] = useState(false);
  const [pressed, setPressed] = useState<string | null>(null);
  const [confirm, setConfirm] = useState<Confirmation>();
  /** The vault a save goes to, as the owner sees it picked: the agent's until they pick another. */
  const [vault, setVault] = useState(card.save?.vault);
  useEffect(() => setVault(card.save?.vault), [card.request, card.save?.vault]);
  const held = useRef<ReturnType<typeof setTimeout>>(undefined);
  useEffect(() => {
    setPressed(null);
    clearTimeout(held.current);
  }, [card, message.buttons]);
  useEffect(() => () => clearTimeout(held.current), []);
  const button = (data: string): Choice | undefined => message.buttons.flat().find((b) => b.data === data);
  /** An ask's typed value: in this card's state alone, cleared once sent or settled. */
  const [typed, setTyped] = useState("");
  useEffect(() => {
    if (!open) setTyped("");
  }, [open]);
  /** A choice on a save carries the vault picked, an ask's its typed value; Deny carries neither. */
  const press = (choice: Choice, picked?: string, value?: string) => {
    setPressed(choice.data);
    if (!store.press(choice, message, picked, undefined, value)) return setPressed(null);
    if (value !== undefined) setTyped("");
    clearTimeout(held.current);
    held.current = setTimeout(() => setPressed((p) => (p === choice.data ? null : p)), PRESS_HOLD_MS);
  };
  const name = agentName(card.requester.name);
  const what = secretWhat(card);
  /** Always makes an allow entry for the item and the project: it asks first, as the chooser does. */
  const choose = (choice: Choice, scope: Wire.SecretScope) => {
    if (card.ask) return typed ? press(choice, undefined, typed) : undefined;
    const go = () => press(choice, card.save ? vault : undefined);
    if (scope !== "always") return go();
    const project = card.requester.project || "its project";
    setConfirm({ title: `Always allow ${what}?`, message: `Every agent of ${project} reads it without asking until you remove it on the Secrets page.`, confirm: "Always allow", onConfirm: go });
  };
  const outcome = card.decision ? outcomeWords(card.decision, card.access) : "";
  return (
    <section
      className={cx("approval-card approval-card--alone secret-card", !open && "is-settled", (open || opened) && "is-full")}
      data-testid={open ? "secret-card" : "secret-settled"}
      aria-label={open ? `${name} ${secretVerb(card)} ${what}` : `${outcome}: ${name}, ${what}`}
    >
      {open ? (
        <Header card={card} />
      ) : (
        <button type="button" className="approval-card__line" aria-expanded={opened} onClick={() => setOpened((o) => !o)}>
          <Outcome state={card.decision!.state} />
          <span className="approval-card__outcome">{outcome}</span>
          <KeyRound size={14} className="approval-card__line-icon" aria-hidden />
          <span className="approval-card__summary">
            {opened ? (
              secretProvider(card)
            ) : (
              <>
                <bdi className="agent-text">{name}</bdi> · <bdi className="agent-text">{what}</bdi>
              </>
            )}
          </span>
          {opened ? <ChevronUp size={14} aria-hidden className="approval-card__chevron" /> : <ChevronDown size={14} aria-hidden className="approval-card__chevron" />}
        </button>
      )}
      {(open || opened) && (
        <div className="approval-card__body">
          <p className="secret-card__headline" data-testid="secret-title">
            <strong>
              <bdi className="agent-text">{name}</bdi>
            </strong>{" "}
            {secretVerb(card)}{" "}
            <strong>
              <bdi className="agent-text">{what}</bdi>
            </strong>
          </p>
          <Details card={card} />
          {card.confirm && <Changes confirm={card.confirm} />}
          {card.ask && open && <AskField label={agentText(card.ask.label)} value={typed} busy={pressed !== null} onChange={setTyped} onSend={() => {
            const send = card.choices[0] && button(card.choices[0].data);
            if (send && typed) press(send, undefined, typed);
          }} />}
          {card.save && <SaveTo save={card.save} open={open} picked={vault} busy={pressed !== null} onPick={setVault} />}
          {(card.reason || card.command) && (
            <div className="secret-card__words">
              <span className="secret-card__kicker">
                In <bdi className="agent-text">{agentText(card.requester.name).trim() || "the agent"}</bdi>’s words
              </span>
              {card.reason && (
                <p className="secret-card__reason agent-text" dir="auto" data-testid="secret-reason">
                  {agentText(card.reason)}
                </p>
              )}
              {card.command && (
                <div className="approval-card__code">
                  <pre className="agent-text" dir="auto" data-testid="secret-command">
                    {agentText(card.command)}
                  </pre>
                </div>
              )}
            </div>
          )}
          {open && <Actions card={card} pressed={pressed} needsValue={!!card.ask && !typed} button={button} onChoose={choose} onDeny={(deny) => press(deny)} />}
        </div>
      )}
      {confirm && <ConfirmDialog confirmation={confirm} onClose={() => setConfirm(undefined)} />}
    </section>
  );
}

function Header({ card }: { card: Wire.SecretCard }) {
  const now = useNow();
  return (
    <div className="approval-card__head">
      <KeyRound size={14} className="approval-card__icon" aria-hidden />
      <span className="approval-card__tool">{secretProvider(card)}</span>
      <span className="approval-card__dot" aria-hidden>
        ·
      </span>
      <span className="approval-card__ask">{card.access === "ask" ? "Needs a value" : card.access === "confirm" ? "Needs confirming" : "Needs approval"}</span>
      <span className="secret-card__left num" data-testid="secret-left">
        {timeLeft(card.expires_ms, now)}
      </span>
    </div>
  );
}

/** Who asks, then what: one item's field, vault, and manager, each of several on its own line, what a save writes, or the page an ask goes to. */
function Details({ card }: { card: Wire.SecretCard }) {
  const who = requesterWords(card.requester);
  const items = card.items ?? [];
  return (
    <div className="secret-card__details">
      {who && <span>{who}</span>}
      {card.ask?.origin && <span data-testid="secret-origin">To type into {card.ask.origin}</span>}
      {items.length === 1 ? (
        <span>{itemWords(items[0])}</span>
      ) : (
        items.map((item, i) => (
          <span key={i}>
            <span className="secret-card__item">{item.title}</span>
            {"  "}
            {itemWords(item)}
          </span>
        ))
      )}
      {card.save && <span>{saveWords(card.save)}</span>}
    </div>
  );
}

/** Where a save goes: while open, a chip per vault it may go to, the picked one filled, as on iOS; the pick goes with the choice pressed. */
function SaveTo({ save, open, picked, busy, onPick }: { save: Wire.SecretSave; open: boolean; picked?: string; busy: boolean; onPick: (vault: string) => void }) {
  const current = save.vaults.find((v) => v.id === picked)?.name ?? picked ?? save.vault;
  return (
    <div className="secret-card__save">
      <span className="secret-card__save-label">Save to</span>
      {open && save.vaults.length > 1 ? (
        <span className="secret-card__vaults" role="radiogroup" aria-label="Save to">
          {save.vaults.map((v) => {
            const on = v.id === picked;
            return (
              <button key={v.id} type="button" role="radio" aria-checked={on} className={cx("secret-card__vault-chip", on && "is-on")} disabled={busy} onClick={() => onPick(v.id)} data-testid={`secret-vault-${v.id}`}>
                {v.name}
              </button>
            );
          })}
        </span>
      ) : (
        <span className="secret-card__vault" data-testid="secret-vault-fixed">
          {current}
        </span>
      )}
    </div>
  );
}

/** What confirming config's secrets applies, a line each, in the server's words. */
function Changes({ confirm }: { confirm: Wire.SecretConfirm }) {
  return (
    <ul className="secret-card__changes" data-testid="secret-changes">
      {confirm.changes.map((change, i) => (
        <li key={i}>
          <span className="secret-card__item">{change.title}</span> <span className="secret-card__change-detail">{change.detail}</span>
        </li>
      ))}
    </ul>
  );
}

/**
 * An ask's masked field: what the owner types goes with Send alone. No
 * autocomplete or password manager offer, never saved, cleared once sent.
 */
function AskField({ label, value, busy, onChange, onSend }: { label: string; value: string; busy: boolean; onChange: (value: string) => void; onSend: () => void }) {
  return (
    <form
      className="secret-card__ask"
      onSubmit={(event) => {
        event.preventDefault();
        onSend();
      }}
    >
      <input
        type="password"
        className="secret-card__ask-input"
        aria-label={`Value for ${label}`}
        placeholder="Type it here"
        autoComplete="off"
        autoCorrect="off"
        autoCapitalize="off"
        spellCheck={false}
        data-1p-ignore
        data-lpignore="true"
        data-form-type="other"
        maxLength={16384}
        disabled={busy}
        value={value}
        onChange={(event) => onChange(event.target.value)}
        data-testid="secret-ask-input"
      />
      <span className="secret-card__ask-note">Goes to the agent's command alone; the agent never sees it.</span>
    </form>
  );
}

/** The default way to allow beside Deny; the other ways under them. */
function Actions({ card, pressed, needsValue, button, onChoose, onDeny }: { card: Wire.SecretCard; pressed: string | null; needsValue: boolean; button: (data: string) => Choice | undefined; onChoose: (choice: Choice, scope: Wire.SecretScope) => void; onDeny: (deny: Choice) => void }) {
  const choices = card.choices.flatMap((c) => {
    const held = button(c.data);
    return held ? [{ choice: c, button: held }] : [];
  });
  const deny = button(card.deny);
  if (!choices.length && !deny) return null;
  const [first, ...rest] = choices;
  return (
    <div className="secret-card__actions" role="group" aria-label="Answer">
      <div className="secret-card__row">
        {first && (
          <Button variant="primary" disabled={pressed !== null || needsValue} busy={pressed === first.button.data} onClick={() => onChoose(first.button, first.choice.scope)} className="secret-card__main">
            {first.choice.label}
          </Button>
        )}
        {deny && (
          <Button variant="secondary" disabled={pressed !== null} busy={pressed === deny.data} onClick={() => onDeny(deny)} className="secret-card__main">
            {deny.text}
          </Button>
        )}
      </div>
      {rest.length > 0 && (
        <div className="secret-card__row secret-card__row--more">
          {rest.map((o) => (
            <Button key={o.choice.data} size="sm" disabled={pressed !== null} busy={pressed === o.button.data} onClick={() => onChoose(o.button, o.choice.scope)}>
              {o.choice.label}
            </Button>
          ))}
        </div>
      )}
    </div>
  );
}

function Outcome({ state }: { state: Wire.SecretState }) {
  if (state === "allowed") return <CircleCheck size={15} className="approval-card__mark is-allowed" aria-hidden />;
  if (state === "denied") return <CircleX size={15} className="approval-card__mark is-denied" aria-hidden />;
  if (state === "expired") return <Clock size={15} className="approval-card__mark" aria-hidden />;
  return <CircleMinus size={15} className="approval-card__mark" aria-hidden />;
}
