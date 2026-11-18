import { ChevronDown, ChevronUp, CircleCheck, CircleMinus, CircleX, Clock, KeyRound } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import type { Choice, Message } from "../kit/models";
import { itemWords, outcomeWords, requesterWords, saveWords, secretProvider, secretVerb, secretWhat, timeLeft } from "../kit/secrets";
import type * as Wire from "../kit/wire";
import { store } from "../model/store";
import { Button, cx } from "./common";
import { useNow } from "./plugin/motion";

/** A press the server answers only with a toast must not lock the card. */
const PRESS_HOLD_MS = 8000;

/**
 * An agent's or a plugin's request for a secret (docs/app-protocol.md, "Secret
 * requests"), as the iOS app draws it: who asks for what, the agent's own words
 * and command marked as its own, a save's vault picker, and the default way to
 * allow beside Deny with the other ways under them. Once decided it folds to
 * one line saying how it ended, which opens on a click. It never shows a value:
 * the request holds none. Only buttons the message still holds can be pressed.
 */
export function SecretCard({ card, message }: { card: Wire.SecretCard; message: Message }) {
  const open = !card.decision;
  const [opened, setOpened] = useState(false);
  const [pressed, setPressed] = useState<string | null>(null);
  const held = useRef<ReturnType<typeof setTimeout>>(undefined);
  useEffect(() => {
    setPressed(null);
    clearTimeout(held.current);
  }, [card, message.buttons]);
  useEffect(() => () => clearTimeout(held.current), []);
  const button = (data: string): Choice | undefined => message.buttons.flat().find((b) => b.data === data);
  const press = (choice: Choice) => {
    setPressed(choice.data);
    if (!store.press(choice, message)) return setPressed(null);
    clearTimeout(held.current);
    held.current = setTimeout(() => setPressed((p) => (p === choice.data ? null : p)), PRESS_HOLD_MS);
  };
  const name = card.requester.name;
  const what = secretWhat(card);
  const outcome = card.decision ? outcomeWords(card.decision) : "";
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
          <span className="approval-card__summary">{opened ? secretProvider(card) : `${name} · ${what}`}</span>
          {opened ? <ChevronUp size={14} aria-hidden className="approval-card__chevron" /> : <ChevronDown size={14} aria-hidden className="approval-card__chevron" />}
        </button>
      )}
      {(open || opened) && (
        <div className="approval-card__body">
          <p className="secret-card__headline" data-testid="secret-title">
            <strong>{name}</strong> {secretVerb(card)} <strong>{what}</strong>
          </p>
          <Details card={card} />
          {card.save && <SaveTo save={card.save} open={open} pressed={pressed} button={button} onPick={press} />}
          {(card.reason || card.command) && (
            <div className="secret-card__words">
              <span className="secret-card__kicker">In {name}’s words</span>
              {card.reason && (
                <p className="secret-card__reason" data-testid="secret-reason">
                  {card.reason}
                </p>
              )}
              {card.command && (
                <div className="approval-card__code">
                  <pre data-testid="secret-command">{card.command}</pre>
                </div>
              )}
            </div>
          )}
          {open && <Actions card={card} pressed={pressed} button={button} onPress={press} />}
        </div>
      )}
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
      <span className="approval-card__ask">Needs approval</span>
      <span className="secret-card__left num" data-testid="secret-left">
        {timeLeft(card.expires_ms, now)}
      </span>
    </div>
  );
}

/** Who asks, then what: one item's field, vault, and manager, each of several on its own line, or what a save writes. */
function Details({ card }: { card: Wire.SecretCard }) {
  const who = requesterWords(card.requester);
  const items = card.items ?? [];
  return (
    <div className="secret-card__details">
      {who && <span>{who}</span>}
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

/** Where a save goes: while open, a picker of the vaults it may go to; a pick moves it at once. */
function SaveTo({ save, open, pressed, button, onPick }: { save: Wire.SecretSave; open: boolean; pressed: string | null; button: (data: string) => Choice | undefined; onPick: (choice: Choice) => void }) {
  const current = save.vaults.find((v) => v.id === save.vault)?.name ?? save.vault;
  const pickable = open && save.vaults.length > 1 && save.vaults.some((v) => button(v.data));
  return (
    <div className="secret-card__save">
      <span className="secret-card__save-label">Save to</span>
      {pickable ? (
        <span className="secret-card__picker">
          <select
            value={save.vault}
            aria-label={`Save to ${current}`}
            data-testid="secret-vault"
            disabled={pressed !== null}
            onChange={(e) => {
              const picked = save.vaults.find((v) => v.id === e.target.value);
              const choice = picked && button(picked.data);
              if (choice) onPick(choice);
            }}
          >
            {save.vaults.map((v) => (
              <option key={v.id} value={v.id} disabled={!button(v.data)}>
                {v.name}
              </option>
            ))}
          </select>
          <ChevronDown size={13} aria-hidden />
        </span>
      ) : (
        <span className="secret-card__vault" data-testid="secret-vault-fixed">
          {current}
        </span>
      )}
    </div>
  );
}

/** The default way to allow beside Deny; the other ways under them. */
function Actions({ card, pressed, button, onPress }: { card: Wire.SecretCard; pressed: string | null; button: (data: string) => Choice | undefined; onPress: (choice: Choice) => void }) {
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
          <Button variant="primary" disabled={pressed !== null} busy={pressed === first.button.data} onClick={() => onPress(first.button)} className="secret-card__main">
            {first.choice.label}
          </Button>
        )}
        {deny && (
          <Button variant="secondary" disabled={pressed !== null} busy={pressed === deny.data} onClick={() => onPress(deny)} className="secret-card__main">
            {deny.text}
          </Button>
        )}
      </div>
      {rest.length > 0 && (
        <div className="secret-card__row secret-card__row--more">
          {rest.map((o) => (
            <Button key={o.choice.data} size="sm" disabled={pressed !== null} busy={pressed === o.button.data} onClick={() => onPress(o.button)}>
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
