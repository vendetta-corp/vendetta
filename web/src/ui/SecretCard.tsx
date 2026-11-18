import { Check, ChevronDown, ChevronUp, CircleCheck, CircleMinus, CircleX, KeyRound } from "lucide-react";
import { useEffect, useState } from "react";
import type { Message } from "../kit/models";
import { askWords, itemDetail, outcomeWords, requesterDetail, requesterName, saveDetail, secretStatus, secretSummary, secretTitle, timeLeft } from "../kit/secrets";
import type * as Wire from "../kit/wire";
import { store } from "../model/store";
import { Button, cx } from "./common";
import { useNow } from "./plugin/motion";

/**
 * A secret request as its chat's card (docs/app-protocol.md, "Secret requests"):
 * who asks for which items, or to save a new one with the vault it goes to, the
 * agent's reason and command marked as its words, and a button per way to allow
 * and Deny. A save's vaults pick where it goes before the owner allows it. Once
 * it ends, or its time is up, it folds to one line saying how, which opens on a
 * click. It never holds a value.
 */
export function SecretCard({ card, message }: { card: Wire.SecretCard; message: Message }) {
  const now = useNow();
  const status = secretStatus(card, now);
  const open = status === "open";
  const [opened, setOpened] = useState(false);
  const [pressed, setPressed] = useState<string | null>(null);
  // A press holds until the server's edit: it settles the card, or moves the save's vault.
  useEffect(() => setPressed(null), [card]);
  const press = (data: string, text: string) => {
    setPressed(data);
    if (!store.press({ data, text }, message)) setPressed(null);
  };
  const full = open || opened;
  const title = secretTitle(card);
  const who = requesterName(card.requester);
  const detail = requesterDetail(card.requester);
  return (
    <section
      className={cx("approval-card approval-card--alone secret-card", !open && "is-settled", full && "is-full")}
      data-testid={open ? "secret-card" : "secret-settled"}
      aria-label={open ? `Secret request: ${secretSummary(card)}` : `${outcomeWords(card, status as Exclude<typeof status, "open">)}: ${title}`}
    >
      {open ? (
        <div className="approval-card__head">
          <KeyRound size={15} className="approval-card__icon" aria-hidden />
          <span className="approval-card__tool">{card.access === "save" ? "Save a secret" : "Secret"}</span>
          <span className="approval-card__dot" aria-hidden>
            ·
          </span>
          <span className="approval-card__ask">Needs approval</span>
          <span className="secret-card__left num">{timeLeft(card.expires_ms, now)}</span>
        </div>
      ) : (
        <button type="button" className="approval-card__line" aria-expanded={opened} onClick={() => setOpened((o) => !o)}>
          <Outcome status={status} />
          <span className="approval-card__outcome">{outcomeWords(card, status as Exclude<typeof status, "open">)}</span>
          <KeyRound size={14} className="approval-card__line-icon" aria-hidden />
          <span className="approval-card__summary">{opened ? who : `${who} · ${title}`}</span>
          {opened ? <ChevronUp size={14} aria-hidden className="approval-card__chevron" /> : <ChevronDown size={14} aria-hidden className="approval-card__chevron" />}
        </button>
      )}
      {full && (
        <div className="approval-card__body">
          <p className="secret-card__who">
            <strong>{who}</strong> {detail && <span className="secret-card__detail">({detail}) </span>}
            {askWords(card)}
          </p>
          {card.save ? <Save save={card.save} open={open} pressed={pressed} onPick={press} /> : <Items items={card.items ?? []} />}
          {card.reason && (
            <div className="secret-card__words">
              <span className="secret-card__label">{card.requester.kind === "agent" ? "Agent's reason" : "Reason"}</span>
              <p className="secret-card__reason">{card.reason}</p>
            </div>
          )}
          {card.command && (
            <div className="secret-card__words">
              <span className="secret-card__label">Agent's command</span>
              <div className="approval-card__code">
                <pre data-testid="secret-command">{card.command}</pre>
              </div>
            </div>
          )}
          {open && (
            <div className="secret-card__actions" role="group" aria-label="Answer">
              {card.choices.map((choice, i) => (
                <Button key={choice.data} variant={i === 0 ? "primary" : "secondary"} disabled={pressed !== null} busy={pressed === choice.data} onClick={() => press(choice.data, choice.label)}>
                  {choice.label}
                </Button>
              ))}
              <Button variant="danger" className="secret-card__deny" disabled={pressed !== null} busy={pressed === card.deny} onClick={() => press(card.deny, "Deny")}>
                Deny
              </Button>
            </div>
          )}
        </div>
      )}
    </section>
  );
}

function Items({ items }: { items: Wire.SecretItem[] }) {
  return (
    <ul className="secret-card__items">
      {items.map((item) => (
        <li key={item.reference}>
          <h3 className="approval-card__title">{item.title}</h3>
          <span className="secret-card__meta">{itemDetail(item)}</span>
          <span className="secret-card__ref" title={item.reference}>
            {item.reference}
          </span>
        </li>
      ))}
    </ul>
  );
}

/** A save: the new item, and the vault it goes to, which the owner may change while it is open. */
function Save({ save, open, pressed, onPick }: { save: Wire.SecretSave; open: boolean; pressed: string | null; onPick: (data: string, text: string) => void }) {
  const current = save.vaults.find((v) => v.id === save.vault);
  return (
    <div className="secret-card__items">
      <div>
        <h3 className="approval-card__title">{save.title}</h3>
        <span className="secret-card__meta">{saveDetail(save)}</span>
      </div>
      {open && save.vaults.length > 1 ? (
        <div className="secret-card__vaults" role="radiogroup" aria-label="Save to">
          <span className="secret-card__label">Save to</span>
          <div className="secret-card__vault-list">
            {save.vaults.map((vault) => {
              const on = vault.id === save.vault;
              return (
                <button
                  key={vault.id}
                  type="button"
                  role="radio"
                  aria-checked={on}
                  className={cx("secret-card__vault", on && "is-on")}
                  disabled={pressed !== null}
                  aria-busy={pressed === vault.data || undefined}
                  onClick={() => !on && onPick(vault.data, vault.name)}
                >
                  {on && <Check size={13} aria-hidden />}
                  {vault.name}
                </button>
              );
            })}
          </div>
        </div>
      ) : (
        current && (
          <span className="secret-card__meta">
            Save to <strong>{current.name}</strong>
          </span>
        )
      )}
    </div>
  );
}

function Outcome({ status }: { status: string }) {
  if (status === "allowed") return <CircleCheck size={15} className="approval-card__mark is-allowed" aria-hidden />;
  if (status === "denied") return <CircleX size={15} className="approval-card__mark is-denied" aria-hidden />;
  return <CircleMinus size={15} className="approval-card__mark" aria-hidden />;
}
