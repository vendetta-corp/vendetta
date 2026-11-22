import React from "react";
import { Composition } from "remotion";
import { FPS, Timeline, filmSeconds } from "./lib";
import { films } from "./films";

export const Root: React.FC = () => (
  <>
    {Object.values(films).map((film) => (
      <Composition key={film.id} id={film.id} component={Timeline} defaultProps={{ shots: film.shots, loop: film.loop ?? false }} width={film.width} height={film.height} fps={FPS} durationInFrames={Math.round(filmSeconds(film.shots) * FPS)} />
    ))}
  </>
);
