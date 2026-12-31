// Modal dialogs, confirmation prompts, context/dropdown menus, and menu anchor state.
import { ChevronDown, ChevronRight } from "lucide-react";
import { type ReactNode, type RefObject, useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { belowButton } from "../../kit/press";
import { useAnswerGuard } from "../answerGuard";
import { holdFor } from "../press";
import { finePointer } from "../viewport";
import { Button, cx } from "./controls";

/** A modal dialog on the platform's own `<dialog>`: focus is trapped and Escape closes it. */
export function Dialog({
  title,
  onClose,
  children,
  footer,
  wide,
  className,
  closeLabel = "Close",
  dismissable = true,
  actions,
}: {
  title: ReactNode;
  onClose: () => void;
  children: ReactNode;
  footer?: ReactNode;
  wide?: boolean | "full";
  className?: string;
  closeLabel?: string;
  dismissable?: boolean;
  /** Controls in the header, before the close button. */
  actions?: ReactNode;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  const heading = useId();
  useEffect(() => {
    const dialog = ref.current;
    if (dialog && !dialog.open) dialog.showModal();
    // A tap opened it: the sheet holds the focus, not its first button or a field the keyboard would cover it for.
    if (dialog && !finePointer() && !(document.activeElement instanceof HTMLInputElement || document.activeElement instanceof HTMLTextAreaElement)) dialog.querySelector<HTMLElement>(".dialog__frame")?.focus();
  }, []);
  return createPortal(
    <dialog
      ref={ref}
      aria-labelledby={heading}
      className={cx("dialog", wide === "full" ? "dialog--full" : wide && "dialog--wide", className)}
      onCancel={(event) => {
        event.preventDefault();
        if (dismissable) onClose();
      }}
      onClick={(event) => {
        if (event.target === ref.current && dismissable) onClose();
      }}
    >
      <div className="dialog__frame" tabIndex={-1}>
        <header className="dialog__head">
          <h2 id={heading}>{title}</h2>
          {actions && <div className="dialog__actions">{actions}</div>}
          {dismissable && <Button variant="ghost" size="sm" label={closeLabel} icon={<CloseGlyph />} onClick={onClose} />}
        </header>
        <div className="dialog__body">{children}</div>
        {footer && <footer className="dialog__foot">{footer}</footer>}
      </div>
    </dialog>,
    document.body,
  );
}

function CloseGlyph() {
  return (
    <svg width="16" height="16" viewBox="0 0 16 16" aria-hidden>
      <path d="M4 4l8 8M12 4l-8 8" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" />
    </svg>
  );
}

export interface Confirmation {
  title: string;
  message?: ReactNode;
  /** What the action affects, listed above the message. */
  items?: string[];
  confirm: string;
  danger?: boolean;
  /** A text field whose value the confirmation passes on, such as a new name. */
  field?: { label: string; value: string; /** An empty one is not passed on. */ needed?: boolean };
  /** The request it answers, for which it takes no press at once (`useAnswerGuard`). */
  request?: string;
  onConfirm: (value: string) => void;
}

export function ConfirmDialog({ confirmation, onClose }: { confirmation: Confirmation; onClose: () => void }) {
  const [value, setValue] = useState(confirmation.field?.value ?? "");
  const [held, answer] = useAnswerGuard(confirmation.request);
  const lacking = !!confirmation.field?.needed && !value.trim();
  const confirm = () => {
    if (lacking) return;
    onClose();
    confirmation.onConfirm(value);
  };
  return (
    <Dialog
      title={confirmation.title}
      onClose={onClose}
      className="dialog--confirm"
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button ref={answer} variant={confirmation.danger ? "danger" : "primary"} held={held} disabled={lacking} onClick={confirm}>
            {confirmation.confirm}
          </Button>
        </>
      }
    >
      {confirmation.field && (
        <label className="field">
          <span className="field__label">{confirmation.field.label}</span>
          <input value={value} onChange={(e) => setValue(e.target.value)} onKeyDown={(e) => e.key === "Enter" && confirm()} autoFocus spellCheck={false} autoComplete="off" />
        </label>
      )}
      {confirmation.items && (
        <ul className="confirm__items">
          {confirmation.items.map((item, index) => (
            <li key={index}>{item}</li>
          ))}
        </ul>
      )}
      {confirmation.message && <p className="muted">{confirmation.message}</p>}
    </Dialog>
  );
}

export interface MenuItem {
  label: string;
  icon?: ReactNode;
  onSelect?: () => void;
  danger?: boolean;
  disabled?: boolean;
  checked?: boolean;
  items?: MenuItem[];
  separator?: boolean;
  hint?: string;
  /** A count at its end, as the button that opens the menu shows it. */
  badge?: string;
  /** A quiet line under its label: why it cannot be picked, say. */
  detail?: string;
  /** One of a set to choose from: chosen or not. */
  selected?: boolean;
}

export const separator: MenuItem = { label: "", separator: true };

/** A menu at a point: opened by a button, a right-click, or the keyboard. */
/** `within` is where it goes instead of the page, such as the modal dialog its button is in. `head` is what it is about:
 * a name shown whole, whatever its length, and a line under it. A press on `opener` is that button's own, to close it. */
export function Menu({ items, at, onClose, side, anchor, within, title, head, opener }: { items: MenuItem[]; at: { x: number; y: number }; onClose: () => void; side?: ReactNode; anchor?: RefObject<HTMLElement | null>; within?: Element | null; title?: string; head?: { name: string; line?: string }; opener?: RefObject<HTMLElement | null> }) {
  const ref = useRef<HTMLDivElement>(null);
  const [position, setPosition] = useState(at);
  const [open, setOpen] = useState<string | null>(null);
  // Opened on an element, it moves with it, as a reply arriving moves a message, and stays on screen.
  useEffect(() => {
    const element = anchor?.current;
    if (!element) return;
    const start = element.getBoundingClientRect().top;
    let frame = requestAnimationFrame(function follow() {
      const menu = ref.current;
      if (menu) {
        const top = parseFloat(menu.style.top) || 0;
        const height = menu.getBoundingClientRect().height;
        const wanted = top + element.getBoundingClientRect().top - start;
        const shift = Math.max(8, Math.min(wanted, window.innerHeight - height - 8)) - top;
        menu.style.translate = shift ? `0 ${shift}px` : "";
      }
      frame = requestAnimationFrame(follow);
    });
    return () => cancelAnimationFrame(frame);
  }, [anchor]);
  useLayoutEffect(() => {
    const menu = ref.current;
    if (!menu) return;
    const rect = menu.getBoundingClientRect();
    setPosition({
      x: Math.max(8, Math.min(at.x, window.innerWidth - rect.width - 8)),
      y: Math.max(8, Math.min(at.y, window.innerHeight - rect.height - 8)),
    });
    menu.querySelector<HTMLButtonElement>("button:not(:disabled)")?.focus();
  }, [at, open]);
  useEffect(() => {
    const away = (event: Event) => {
      const target = event.target as Node;
      if (ref.current && !ref.current.contains(target) && !opener?.current?.contains(target)) onClose();
    };
    const key = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        // The menu's Escape, never also the dialog's under it.
        event.preventDefault();
        onClose();
      }
      if (event.key === "ArrowDown" || event.key === "ArrowUp") {
        event.preventDefault();
        const buttons = [...(ref.current?.querySelectorAll<HTMLButtonElement>("button:not(:disabled)") ?? [])];
        const index = buttons.indexOf(document.activeElement as HTMLButtonElement);
        buttons[(index + (event.key === "ArrowDown" ? 1 : -1) + buttons.length) % buttons.length]?.focus();
      }
    };
    window.addEventListener("pointerdown", away, true);
    window.addEventListener("keydown", key);
    window.addEventListener("blur", onClose);
    window.addEventListener("resize", onClose);
    return () => {
      window.removeEventListener("pointerdown", away, true);
      window.removeEventListener("keydown", key);
      window.removeEventListener("blur", onClose);
      window.removeEventListener("resize", onClose);
    };
  }, [onClose, opener]);
  const render = (list: MenuItem[], depth = 0) =>
    list.map((item, index) =>
      item.separator ? (
        <hr key={`s${depth}-${index}`} className="menu__rule" />
      ) : (
        <div key={`${depth}-${item.label}`}>
          <button
            type="button"
            role={item.selected === undefined ? "menuitem" : "menuitemradio"}
            aria-checked={item.selected}
            className={cx("menu__item", item.danger && "is-danger", depth > 0 && "is-nested", item.selected && "is-selected")}
            disabled={item.disabled}
            aria-expanded={item.items ? open === item.label : undefined}
            onClick={() => {
              if (item.items) {
                setOpen(open === item.label ? null : item.label);
                return;
              }
              onClose();
              item.onSelect?.();
            }}
          >
            <span className="menu__icon">{item.icon}</span>
            <span className="menu__label">
              {item.label}
              {item.detail && <span className="menu__detail">{item.detail}</span>}
            </span>
            {item.badge && (
              <span className="menu__badge more-badge">
                <span className="visually-hidden">, </span>
                {item.badge}
              </span>
            )}
            {item.hint && <kbd className="menu__hint">{item.hint}</kbd>}
            {(item.selected || item.checked) && (
              <span className="menu__check">
                <Check />
              </span>
            )}
            {item.items && <span className="menu__more" aria-hidden>{open === item.label ? <ChevronDown size={14} /> : <ChevronRight size={14} />}</span>}
          </button>
          {item.items && open === item.label && <div className="menu__sub">{render(item.items, depth + 1)}</div>}
        </div>
      ),
    );
  return createPortal(
    <div className={cx("menu-layer", !!side && "has-side")} style={{ left: position.x, top: position.y }} ref={ref}>
      <div className="menu" role="menu" aria-label={head?.name ?? title} aria-description={head?.line}>
        {head && (
          <div className="menu__head" aria-hidden>
            <p className="menu__name" dir="auto">
              {head.name}
            </p>
            {head.line && <p className="menu__line">{head.line}</p>}
          </div>
        )}
        {title && (
          <div className="menu__title" aria-hidden>
            {title}
          </div>
        )}
        {render(items)}
      </div>
      {side && <div className="menu-side">{side}</div>}
    </div>,
    within ?? document.body,
  );
}

function Check() {
  return (
    <svg width="14" height="14" viewBox="0 0 16 16" aria-hidden>
      <path d="M3 8.5l3 3 7-7" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

/** Open state for a menu at a point, with handlers for buttons, right-clicks, and held presses. */
export function useMenu() {
  const [at, setAt] = useState<{ x: number; y: number } | null>(null);
  const close = useCallback(() => setAt(null), []);
  const fromButton = useCallback((event: React.MouseEvent<HTMLElement>) => {
    event.stopPropagation();
    const rect = event.currentTarget.getBoundingClientRect();
    setAt((current) => (current ? null : belowButton(rect)));
  }, []);
  const fromContext = useCallback((event: React.MouseEvent) => {
    event.preventDefault();
    setAt({ x: event.clientX, y: event.clientY });
  }, []);
  const openAt = useCallback((point: { x: number; y: number }) => setAt({ x: point.x, y: point.y }), []);
  const fromHold = useMemo(() => holdFor(openAt), [openAt]);
  return { at, close, fromButton, fromContext, fromHold, openAt, open: !!at };
}
