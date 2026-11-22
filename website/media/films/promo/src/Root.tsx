import React from "react";
import { Composition } from "remotion";
import { Main, SHOT_COMPONENTS } from "./Main";
import { FPS, H, SHOTS, TOTAL, W, type ShotName } from "./timeline";
import { FilmCompositions } from "./films";

export const Root: React.FC = () => (
  <>
    <Composition id="Promo" component={Main} durationInFrames={TOTAL} fps={FPS} width={W} height={H} defaultProps={{ bgm: true, sfx: true }} />
    {/* The tall cut: the same timeline and shots, each framing itself for 1080 x 1920. */}
    <Composition id="PromoVertical" component={Main} durationInFrames={TOTAL} fps={FPS} width={H} height={W} defaultProps={{ bgm: true, sfx: true }} />
    {(Object.keys(SHOTS) as ShotName[]).map((name) => (
      <Composition key={`tall-${name}`} id={`tall-${name}`} component={SHOT_COMPONENTS[name]} durationInFrames={SHOTS[name].to - SHOTS[name].from} fps={FPS} width={H} height={W} />
    ))}
    {/* Each shot alone, for stills while working on it: frame 0 is the shot's first frame. */}
    {(Object.keys(SHOTS) as ShotName[]).map((name) => (
      <Composition key={name} id={`shot-${name}`} component={SHOT_COMPONENTS[name]} durationInFrames={SHOTS[name].to - SHOTS[name].from} fps={FPS} width={W} height={H} />
    ))}
    {/* The use-case films (films/): `<slug>` and `<slug>-vertical`. */}
    <FilmCompositions />
  </>
);
