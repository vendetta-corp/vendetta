// The promo: seven shots on the beat grid, with the music bed and the sounds over them.
import React from "react";
import { AbsoluteFill, Sequence } from "remotion";
import { C } from "./lib/look";
import { SHOTS, type ShotName } from "./timeline";
import { Sound } from "./sound";
import { Open } from "./shots/Open";
import { Left } from "./shots/Left";
import { Adds } from "./shots/Adds";
import { Harness } from "./shots/Harness";
import { Apps } from "./shots/Apps";
import { Outro } from "./shots/Outro";

export const SHOT_COMPONENTS: Record<ShotName, React.FC> = { open: Open, left: Left, adds: Adds, harness: Harness, apps: Apps, outro: Outro };

export const Main: React.FC<{ bgm?: boolean; sfx?: boolean }> = ({ bgm = true, sfx = true }) => (
  <AbsoluteFill style={{ background: C.stage }}>
    {(Object.keys(SHOTS) as ShotName[]).map((name) => {
      const Shot = SHOT_COMPONENTS[name];
      return (
        <Sequence key={name} name={name} from={SHOTS[name].from} durationInFrames={SHOTS[name].to - SHOTS[name].from}>
          <Shot />
        </Sequence>
      );
    })}
    <Sound bgm={bgm} sfx={sfx} />
  </AbsoluteFill>
);
