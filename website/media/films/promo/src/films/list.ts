// The films for render.ts (bun): every file of this folder that exports a FilmDef, as index.tsx finds them in the bundle.
import { readdirSync } from "node:fs";
import type { FilmDef } from "../kit/film";

const isFilm = (x: unknown): x is FilmDef => typeof x === "object" && x !== null && typeof (x as FilmDef).slug === "string" && Array.isArray((x as FilmDef).shots);
export const listFilms = async (): Promise<FilmDef[]> => {
  const films: FilmDef[] = [];
  for (const name of readdirSync(import.meta.dir).sort()) if (/^(?!index|list)[\w-]+\.tsx?$/.test(name)) films.push(...Object.values((await import(`${import.meta.dir}/${name}`)) as Record<string, unknown>).filter(isFilm));
  return films;
};
