# Promo audio: sources and licences

## Music

| | |
| --- | --- |
| Track | "Cat Walk" by Arulo |
| Source | https://mixkit.co/free-stock-music/ (file https://assets.mixkit.co/music/371/371.mp3) |
| Licence | Mixkit Stock Music Free License, https://mixkit.co/license/#musicFree: free for commercial and personal projects, including online video and advertising, without attribution; the track itself may not be redistributed |
| In this repository | Not stored. `build-bgm.sh` downloads it, checks SHA-256 `e241cba000ce12e52cadd4c9956274e391ef1f66d1e48a5dd40bfc21645aa489`, and cuts it |
| Changes | Cut on bar lines for the promo: bars 6–7, 12–28, then 56–63, joined with 5 ms fades (`build-bgm.sh`); for the use-case films: bars 12–23, then 56–63 (`build-bgm-short.sh`); resampled to 48 kHz. In the film: gain 0.44 from the full mix on (0.88 under the opening pads, 0.66 under the first drums), 8-frame fade in, 2-second fade out |

## Sound effects

Every effect is CC0 1.0 from Freesound, downloaded as its MP3 preview by the method's
sourcing script, which re-read each licence at download time. `sfx/audio-manifest.json`
holds the page, author, licence URL, SHA-256, and measurements of every file;
`sfx/FREESOUND-CREDITS.md` lists them for a credits page. Files are used unmodified; the
film sets gain and start frame in `src/sound.tsx`. Seven downloaded candidates are not used
in the film (`fs-428073`, `fs-856174`, `fs-389590`, `fs-648539`, `fs-96127`, `fs-478284`, `fs-336495`).

None of the sounds was auditioned by ear: they were chosen from their descriptions,
ratings, and measured levels, and checked in the render by level only.
