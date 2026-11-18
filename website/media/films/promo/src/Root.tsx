import React from "react";
import { Composition } from "remotion";
import { Main, SHOT_COMPONENTS } from "./Main";
import { FPS, H, SHOTS, TOTAL, W, type ShotName } from "./timeline";

export const Root: React.FC = () => (
  <>
    <Composition id="Promo" component={Main} durationInFrames={TOTAL} fps={FPS} width={W} height={H} defaultProps={{ bgm: true, sfx: true }} />
    {/* Each shot alone, for stills while working on it: frame 0 is the shot's first frame. */}
    {(Object.keys(SHOTS) as ShotName[]).map((name) => (
      <Composition key={name} id={`shot-${name}`} component={SHOT_COMPONENTS[name]} durationInFrames={SHOTS[name].to - SHOTS[name].from} fps={FPS} width={W} height={H} />
    ))}
  </>
);
