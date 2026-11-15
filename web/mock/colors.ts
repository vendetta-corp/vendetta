// Project colours, as the worker keeps them: each project's once given, a shared one's apart by its person.

/** The order projects take colors in: the first that no other project has, or else the least used. */
const COLOR_ORDER = [0, 6, 3, 9, 1, 7, 4, 10, 2, 8, 5, 11];
/** Each project's color, kept once given. */
let colors: Record<string, number> = {};
/** Shared projects' colours, by person and project. */
let sharedColors: Record<string, { project: string; person: string; color: number }> = {};

/** Gives a project its colour: the owner's own, or with `person` another person's shared one. */
export function setColor(project: string, color: number, person?: string) {
  if (person) sharedColors[`${person}/${project}`] = { project, person, color };
  else colors[project] = color;
}

/** Forgets every project's colour, as a reset does. */
export function clearColors() {
  colors = {};
  sharedColors = {};
}

/** Every kept colour, after giving each project seen its first: as `project_colors` answers. */
export function colorList(projects: string[]): { project: string; person?: string; color: number }[] {
  for (const p of projects) {
    if (!p || colors[p] !== undefined) continue;
    const used = Object.values(colors);
    const count = (c: number) => used.filter((u) => u === c).length;
    colors[p] = COLOR_ORDER.find((c) => !count(c)) ?? COLOR_ORDER.reduce((a, b) => (count(b) < count(a) ? b : a));
  }
  return [...Object.entries(colors).map(([project, color]) => ({ project, color })), ...Object.values(sharedColors)];
}
