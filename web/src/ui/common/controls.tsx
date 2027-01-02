// Basic shared controls: class joining, buttons, spinners, logos, toggles, and placeholders.
import { Check, Copy, Loader2 } from "lucide-react";
import { type ReactNode, useState } from "react";

export function cx(...names: (string | false | null | undefined)[]): string {
  return names.filter(Boolean).join(" ");
}

type ButtonProps = {
  children?: ReactNode;
  icon?: ReactNode;
  variant?: "primary" | "secondary" | "ghost" | "danger";
  size?: "sm" | "md";
  busy?: boolean;
  disabled?: boolean;
  /** Takes no press yet (`useAnswerGuard`), and looks as it will. */
  held?: boolean;
  onClick?: (event: React.MouseEvent<HTMLButtonElement>) => void;
  title?: string;
  className?: string;
  type?: "button" | "submit";
  pressed?: boolean;
  label?: string;
  id?: string;
  ref?: React.Ref<HTMLButtonElement>;
};

export function Button({ children, icon, variant = "secondary", size = "md", busy, disabled, held, onClick, title, className, type = "button", pressed, label, id, ref }: ButtonProps) {
  return (
    <button
      ref={ref}
      id={id}
      type={type}
      className={cx("btn", `btn--${variant}`, `btn--${size}`, !children && "btn--icon", busy && "is-busy", className)}
      disabled={disabled || busy}
      aria-disabled={held || undefined}
      onClick={held ? undefined : onClick}
      title={title ?? label}
      aria-label={label}
      aria-pressed={pressed}
      aria-busy={busy || undefined}
    >
      {busy ? <Loader2 className="spin" size={16} aria-hidden /> : icon}
      {children}
    </button>
  );
}

export function Spinner({ size = 16, label = "Loading", className }: { size?: number; label?: string; className?: string }) {
  return <Loader2 className={cx("spin", className)} size={size} role="status" aria-label={label} />;
}

/** Vendetta's mark: "VT" at a prompt, its underscore cursor in the brand red. */
export function Logo({ size = 16 }: { size?: number }) {
  return (
    <svg className="logo" width={(size * 94) / 40} height={size} viewBox="3 12 94 40" aria-hidden>
      <path d="M4 14h10.5L22 39.5 29.5 14H40L28 50H16Z" fill="currentColor" />
      <path d="M42 14h33v9H63v27H54V23H42Z" fill="currentColor" />
      <rect x="78" y="45" width="18" height="5" fill="#ff4d5e" />
    </svg>
  );
}

export function Empty({ icon, title, children, action }: { icon?: ReactNode; title: string; children?: ReactNode; action?: ReactNode }) {
  return (
    <div className="empty">
      {icon && <div className="empty__icon">{icon}</div>}
      <h3>{title}</h3>
      {children && <p>{children}</p>}
      {action}
    </div>
  );
}

/** How wide a placeholder's two lines are, in turn, so a list of them does not read as a table. */
const SKELETON_LINES = [["40%", "64%"], ["52%", "46%"], ["34%", "58%"], ["46%", "52%"]] as const;

/** Placeholder rows while a list loads; with a label, it is announced as loading. */
export function SkeletonRows({ count = 4, label }: { count?: number; label?: string }) {
  return (
    <div className="skeletons" role={label ? "status" : undefined} aria-label={label} aria-hidden={label ? undefined : true}>
      {Array.from({ length: count }, (_, i) => (
        <div className="skeleton-row" key={i}>
          <span className="skeleton skeleton--circle" />
          <span className="skeleton-lines">
            {SKELETON_LINES[i % SKELETON_LINES.length].map((width) => (
              <span key={width} className="skeleton" style={{ width }} />
            ))}
          </span>
        </div>
      ))}
    </div>
  );
}

export function Segmented<T extends string>({ value, options, onChange, label, size = "md", disabled }: { value: T; options: { value: T; label: ReactNode; title?: string; disabled?: boolean }[]; onChange: (value: T) => void; label: string; size?: "sm" | "md"; disabled?: boolean }) {
  return (
    <div className={cx("segmented", `segmented--${size}`)} role="radiogroup" aria-label={label}>
      {options.map((option) => (
        <button
          type="button"
          key={option.value}
          role="radio"
          aria-checked={option.value === value}
          className={cx("segmented__option", option.value === value && "is-on")}
          disabled={disabled || option.disabled}
          onClick={() => onChange(option.value)}
          title={option.title}
        >
          {option.label}
        </button>
      ))}
    </div>
  );
}

/** A number set one step at a time, as iOS's Stepper: its label, the value in mono, − and +. */
export function Stepper({ label, value, min, max, step = 1, unit, onChange, id }: { label: string; value: number; min: number; max: number; step?: number; unit?: string; onChange: (value: number) => void; id?: string }) {
  const shown = unit ? `${value} ${unit}` : String(value);
  return (
    <div className="stepper" id={id} role="group" aria-label={label}>
      <span className="stepper__label">{label}</span>
      <span className="stepper__value" aria-live="polite">
        {shown}
      </span>
      <span className="stepper__buttons">
        <button type="button" className="stepper__button" aria-label={`Less ${label.toLowerCase()}`} disabled={value - step < min} onClick={() => onChange(Math.max(min, value - step))}>
          −
        </button>
        <button type="button" className="stepper__button" aria-label={`More ${label.toLowerCase()}`} disabled={value + step > max} onClick={() => onChange(Math.min(max, value + step))}>
          +
        </button>
      </span>
    </div>
  );
}

export function Switch({ checked, onChange, label, disabled }: { checked: boolean; onChange: (value: boolean) => void; label: string; disabled?: boolean }) {
  return (
    <button type="button" role="switch" aria-checked={checked} aria-label={label} className={cx("switch", checked && "is-on")} disabled={disabled} onClick={() => onChange(!checked)}>
      <span className="switch__thumb" />
    </button>
  );
}

export const isMac = /Mac|iPhone|iPad/.test(navigator.platform);
export const mod = isMac ? "⌘" : "Ctrl";

/** Copies `text`, ticking for a moment. */
export function CopyButton({ text, label, className }: { text: string; label: string; className?: string }) {
  const [copied, setCopied] = useState(false);
  return (
    <button
      type="button"
      className={cx("code__copy", className)}
      aria-label={label}
      title={copied ? "Copied" : label}
      onClick={() => {
        navigator.clipboard?.writeText(text);
        setCopied(true);
        setTimeout(() => setCopied(false), 1500);
      }}
    >
      {copied ? <Check size={14} /> : <Copy size={14} />}
    </button>
  );
}
