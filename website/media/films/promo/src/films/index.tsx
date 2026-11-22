// The use-case films. Every file in this folder that exports a FilmDef is a film: nothing to
// register, and a film that is half written cannot break the others' bundles by a missing import.
import React from "react";
import { Composition } from "remotion";
import { FPS } from "../kit/grid";
import { filmComponent, filmFrames, type FilmDef } from "../kit/film";

const isFilm = (x: unknown): x is FilmDef => typeof x === "object" && x !== null && typeof (x as FilmDef).slug === "string" && Array.isArray((x as FilmDef).shots);
// The bundle (webpack) takes every film file beside this one; render.ts lists the same files itself (list.ts).
declare const require: { context: (dir: string, deep: boolean, match: RegExp) => { keys(): string[]; (key: string): Record<string, unknown> } };
const files = require.context("./", false, /^\.\/(?!index|list)[\w-]+\.tsx?$/);
const load = (): FilmDef[] => files.keys().flatMap((key) => Object.values(files(key)).filter(isFilm));
export const FILMS: FilmDef[] = load().sort((a, b) => a.slug.localeCompare(b.slug));

/** `<slug>`: the wide film; `<slug>-vertical`: the tall cut, the same timeline with each shot framing itself for 1080 x 1920. */
export const FilmCompositions: React.FC = () => (
  <>
    {FILMS.map((film) => {
      // A film that breaks the grid's rules is left out, with the reason in the log, so the others still render.
      let component: ReturnType<typeof filmComponent>;
      try {
        component = filmComponent(film);
      } catch (error) {
        console.error(String(error));
        return null;
      }
      const common = { component, durationInFrames: filmFrames(film), fps: FPS, defaultProps: { bgm: true, sfx: true } };
      return (
        <React.Fragment key={film.slug}>
          <Composition id={film.slug} width={1920} height={1080} {...common} />
          <Composition id={`${film.slug}-vertical`} width={1080} height={1920} {...common} />
        </React.Fragment>
      );
    })}
  </>
);
