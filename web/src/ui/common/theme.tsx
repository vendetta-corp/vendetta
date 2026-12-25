// Project colours, dark/light theme tracking, and harness logo icons.
import { Check as CheckIcon, Cpu, Palette } from "lucide-react";
import { useEffect, useState } from "react";
import { PROJECT_COLOR_NAMES, colorsByProject, managerColor, projectColor } from "../../kit/colors";
import { groupTitle } from "../../kit/sharing";
import { providerName } from "../../kit/usage";
import type * as Wire from "../../kit/wire";
import { store, useApp } from "../../model/store";
import { cx } from "./controls";
import type { MenuItem } from "./dialogs";
import { useBlobUrl } from "./media";

const noColors = new Map<string, number>();
const colorsOf = new WeakMap<object, Map<string, number>>();

/** Each of one's own projects' colour index, by the name the lists give it. */
export function useBoardColors(): Map<string, number> {
  return useApp((s) => {
    const colors = s.projectColors;
    if (!colors) return noColors;
    let held = colorsOf.get(colors);
    if (!held) colorsOf.set(colors, (held = colorsByProject(colors)));
    return held;
  });
}

/** What `canvas_color` names for a project's group: one's own project by its name; none for a shared one. */
export function useColorTarget(group?: { id: string; name: string; sharedBy?: string }, title?: string): { project: string; person?: string } | undefined {
  if (group?.sharedBy) return undefined;
  return { project: group?.name ?? title ?? "" };
}

/** Whether the theme shows dark, following the system unless Settings pick one. */
export function useDark(): boolean {
  const appearance = useApp((s) => s.appearance);
  const [system, setSystem] = useState(() => matchMedia("(prefers-color-scheme: dark)").matches);
  useEffect(() => {
    const query = matchMedia("(prefers-color-scheme: dark)");
    const change = () => setSystem(query.matches);
    query.addEventListener("change", change);
    return () => query.removeEventListener("change", change);
  }, []);
  return appearance === "system" ? system : appearance === "dark";
}

/** The 12 project colours as named swatches, `current` ticked; picking another calls `pick` with it. */
export function colorItems(current: number | undefined, dark: boolean, pick: (color: number) => void): MenuItem[] {
  return PROJECT_COLOR_NAMES.map((name, index) => ({
    label: name,
    icon: (
      <span className="swatch-dot" style={{ "--swatch": projectColor(index, dark) } as React.CSSProperties} aria-hidden>
        {index === current && <CheckIcon size={11} strokeWidth={3} />}
      </span>
    ),
    selected: index === current,
    onSelect: () => {
      if (index !== current) pick(index);
    },
  }));
}

/** A project's Color submenu for its menus, applied at once; a shared project's with its sharer's person. */
export function projectColorItem(target: { project: string; person?: string }, current: number | undefined, dark: boolean): MenuItem {
  return { label: "Color", icon: <Palette size={15} />, items: colorItems(current, dark, (color) => void store.setProjectColor(target.project, color, target.person)) };
}

/** A project's board colour index; none until the board has given it one. */
export function useProjectColor(project?: string): number | undefined {
  const colors = useBoardColors();
  return project === undefined ? undefined : colors.get(project);
}

/** A manager's own colour index, from its chat id, apart from its project's; always there for a chat. */
export function useManagerColor(topic?: string): number | undefined {
  const colors = useBoardColors();
  const project = useApp((s) => {
    const group = topic ? s.state.topics[topic]?.group : undefined;
    return group && s.state.groups[group] ? groupTitle(s.state.groups[group]) : undefined;
  });
  return topic ? managerColor(topic, project === undefined ? undefined : colors.get(project)) : undefined;
}

/** The class that draws an element in a palette colour, through `--pc`, in either theme. */
export function colored(color?: number): string[] {
  return color === undefined ? [] : ["has-pc"];
}

/** A palette colour for CSS: both themes' values, which `.has-pc` picks between. */
export function colorStyle(color?: number): React.CSSProperties | undefined {
  return color === undefined ? undefined : ({ "--pc-l": projectColor(color, false), "--pc-d": projectColor(color, true) } as React.CSSProperties);
}

/** A harness's declared name; an id no harness has as itself. */
export { providerName };

/** A harness's logo as an image: its dark variant on a dark page when it has one; `coming` until the list of harnesses and the logo it names are here. */
function useHarnessLogo(provider: string): { light?: string; dark?: string; coming: boolean } {
  const logo = useApp((s) => s.harnesses.find((h) => h.id === provider)?.logo);
  const unknown = useApp((s) => s.harnesses.length === 0);
  const light = useBlobUrl(logo?.svg);
  const dark = useBlobUrl(logo?.svg_dark ?? undefined).url;
  return { light: light.url, dark, coming: unknown || (!!logo?.svg && !light.done) };
}

/** A harness as its declared logo, drawn as an image from a blob URL, its place kept while it loads; the generic agent icon for an id no harness has or one without a logo. Its name is the label. */
export function ProviderIcon({ provider, size = 12, className, decorative }: { provider: string; size?: number; className?: string; decorative?: boolean }) {
  // Read here so a new harness list renames it.
  useApp((s) => s.harnesses);
  const { light, dark, coming } = useHarnessLogo(provider);
  const name = providerName(provider);
  // Beside its name, it is the name's picture alone.
  const named = decorative ? { "aria-hidden": true } : { role: "img", "aria-label": name, title: name };
  return (
    <span className={cx("provider-icon", className)} {...named} data-provider={light ? provider : undefined}>
      {light ? (
        <>
          <img src={light} width={size} height={size} alt="" draggable={false} className={cx("provider-icon__logo", dark && "is-light")} />
          {dark && <img src={dark} width={size} height={size} alt="" draggable={false} className="provider-icon__logo is-dark" />}
        </>
      ) : coming ? (
        <span style={{ width: size, height: size }} />
      ) : (
        <Cpu size={size} strokeWidth={2} aria-hidden className="provider-icon__generic" />
      )}
    </span>
  );
}

/** A kind of run's own mark, in the text's colour: a plugin's SVG, drawn only as a mask, in which nothing runs or loads. */
export function RunMark({ run, size = 12, className, decorative }: { run: Wire.RunKind; size?: number; className?: string; decorative?: boolean }) {
  const named = decorative ? { "aria-hidden": true } : { role: "img", "aria-label": run.name, title: run.name };
  return <span className={cx("run-mark", className)} {...named} style={{ width: size, height: size, maskImage: `url("data:image/svg+xml,${encodeURIComponent(run.svg)}")` }} />;
}
