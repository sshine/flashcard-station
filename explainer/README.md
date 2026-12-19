# /how — How the station remembers

The narrated explainer at <https://chinese.shine.town/how>: seven chapters on
the spaced-repetition algorithms the station actually runs, set as a print
workbook in warm paper, black ink, one vermilion accent, and Chinese glyphs in
LXGW WenKai.

This directory is an exported explainer page; the server serves it from the
built frontend at `/how`, and the front page links to it. It is public and
self-contained: no API, no session, no external fonts or scripts.

## What is here

| Path | What it is |
|---|---|
| `index.html` | The cover sheet, the player, the one-page algorithm summary and the server-rendered transcript |
| `site.css` | The page around the player |
| `manifest.json` | Scene starts, titles and transcript cues |
| `narration.mp3` | The joined narration (Kokoro: `af_heart` narrator, `zf_xiaoxiao` Mandarin examples) |
| `player.js`, `player.css` | The shared explainer player |
| `lib/` | `scene.css`, `theme.css` (the print-workbook look), `clock.js`, `anim.js` |
| `scenes/` | One deterministic page per chapter, driven by `?t=` and the audio clock |
| `fonts/` | Subsetted LXGW WenKai, Inter and JetBrains Mono (WOFF2) — only the glyphs the scenes use |

## Chapters (3:10)

1. **Two numbers** — a word and the station's memory of it.
1. **One rating, two numbers** — Again, Hard, Good, Easy; the first-press
   stability `0.21 / 1.29 / 2.31 / 8.30` days and difficulty `D₀`.
1. **The wait stretches** — the FSRS-6 forgetting curve
   `R(t) = (1 + 0.98·t/S)^−0.154`, a Good recall stretching stability from
   2.31 to 10.96 days, and a lapse capped below where it began.
1. **Order, not scheduling** — a dialogue hint is a prior for new words only,
   `weight = c · max(0, 1 − reviews/3)`, fading to zero after three reviews;
   FSRS is untouched.
1. **How 好 is built** — `女` (semantic 0.9) + `子` (phonetic 0.6) = `好`;
   the component score, role weights, the seed's `口` characters, and the
   radical gate at three derived characters.
1. **Footholds, not cards** — helpers `问题` (shared character) and `口`
   (semantic component of `问`); never queued, never cards, never reviewed.
1. **The honest test** — the frozen 50–100-word holdout, probes at days
   1/3/7/14/30/60 tagged `is_probe`, and why the default stays frequency
   until evidence earns the change.

## Source and regeneration

The source video lives in the explainer workspace at
`~/Projects/videos/spaced-repetition` (`script.json`, `scenes/`, `lib/theme.css`,
`tools/subset-fonts.sh`). To regenerate this directory after changing the
video:

```console
cd ~/Projects/videos
nix develop -c just audio spaced-repetition
nix develop -c bash spaced-repetition/tools/subset-fonts.sh
nix develop -c just page spaced-repetition spaced-repetition/out/page
```

Then copy `manifest.json`, `narration.mp3`, `player.css`, `player.js`, `lib/`,
`scenes/` and `fonts/` from `out/page/` into this directory, and regenerate
`index.html` so the transcript cues match the new manifest (the chapter calls
in `explainer/index.html` are rendered from `manifest.json`).

All code and numerical examples come from this repository: `station-srs` for
FSRS-6, `station-srs-components` for ordering and helper selection, and
`station-store` for hint weight, the holdout and default settings. The
protocol behind chapter 7 is [`docs/srs-comparison.md`](../docs/srs-comparison.md).
