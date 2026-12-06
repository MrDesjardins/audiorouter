# Soundboard sound sourcing, first pass (2026-10-29)

Plan: [Soundboard plan](../../archived/2026-11-01-soundboard.md), library rules in
[the sound library plan](../../archived/2026-12-05-soundboard-sound-library.md). Audio files are
kept outside the repository (`target/sourcing`, git-ignored) until the owner has
chosen what joins the library.

## What was collected

| Source | Files | License evidence | Result |
| --- | --- | --- | --- |
| Kenney: Interface Sounds, Impact Sounds, Digital Audio, Sci-Fi Sounds, UI Audio | 416 (OGG) | Each pack's `License.txt` states Creative Commons Zero (CC0); downloaded by the owner from kenney.nl (scripted download is blocked by the site with a 403 and was not worked around) | All CC0. Mostly very short interface clicks and impacts (average 0.3 to 0.8 s); sci-fi has two files over 5 s |
| Freesound, owner-downloaded | 47 | `tools/soundboard/check-freesound-license.mjs` read the license from each sound's own page (one request every 1.2 s) | 42 CC0, 5 CC-BY 4.0 |
| Original (generated) | 33 | Made by `tools/soundboard/generate-original.mjs` | Project-owned; unreviewed by ear |
| Wikimedia Commons, OpenGameArt | not downloaded | Searched through their APIs / pages | Little suited to a soundboard (Commons: spoken-word recordings, a few doorbells and two roosters; OpenGameArt: almost no fart, clap, applause or air horn) |

## Freesound results

- **Fart folder (17):** 16 are 5 seconds or less. One is longer. One file in the
  folder is a burp.
- **Burp (20):** all CC0, all 5 seconds or less. They need the Bodily humor category
  name to be clear and a "mild" content check by listening.
- **Ta-da (4):** CC0, 5 seconds or less.
- **Applause (5, moved to `_excluded`):** license is CC-BY 4.0 (not allowed in
  version one by the owner's decision) and each is about 17 seconds long.
- **"Oh yeah" (1):** CC0 and a spoken phrase, which the content rules normally
  exclude. The owner approved it as an exception on 2026-10-29, so it is a
  candidate again.

## Gaps still to fill

Clapping, applause, laughter, rimshot recordings (a synthesized one exists), gasp,
groan, air horn recordings, animals (dog, cat), explosion, crowd cheer. Options:
the owner downloads more CC0 sounds from Freesound (filter "Creative Commons 0",
duration 5 seconds or less), or the owner provides an API key so the agent can
search directly. Generated sounds already cover air horn, rimshot, sad horn, boing,
slide whistle, record scratch, crickets, buzzer, doorbell, coin, power-up,
game over, laser and whoosh.

## Preparation findings

- The 33 generated sounds are matched at -3 dBFS peak but their average level
  ranges from about -4 to -19 dB. The library process needs loudness (RMS)
  matching in addition to a peak ceiling.
- One downloaded file is M4A (`787755__sadiquecat__short-fart.m4a`) and one AIFF;
  the engine decodes only WAV and MP3 today, so every shipped file is converted.
  ffmpeg is available on the owner's PC (WinGet) for this.

## First library build (owner picks, 2026-10-29)

The owner picked 96 sounds in the audition page and approved "Oh yeah" as an
exception, 97 in all (`tools/soundboard/prepare-library.mjs`, picks kept in
`target/sourcing/picks-1.txt`). All 97 were prepared: mono, 44.1 kHz, 16-bit WAV;
silence trimmed at both ends; average level moved to about -20 dB with a peak
ceiling of -1 dB; 12 ms end fade; each with a provenance record (source, author,
page URL, license, original file name, SHA-256).

| Category | Sounds |
| --- | --- |
| Bodily humor | 25 (13 fart, 10 burp plus generated) |
| Impacts | 16 |
| Interface and clicks | 15 |
| Sci-fi and magic | 10 |
| Reactions and comedy | 9 |
| Fanfares and stingers | 8 |
| Game and arcade | 8 |
| Horns and alerts | 5 |
| Whooshes | 1 |

Results: average level now between -26.4 and -20 dB (it ranged from about -4 to
-19 dB for the generated sounds before); the four quietest hit the peak ceiling
before reaching the target (a fart, a heavy bell and two slime sounds). Longest
5.0 s, shortest 0.18 s, 12 MB as WAV. Four 5.0 s Kenney "computer noise" files were
admitted by allowing 0.05 s of rounding room on the 5-second rule.

Open: titles are generated from file names (for example "Fart 03", "Impact bell
heavy 1") and need friendly names; there are no applause, clapping, laughter,
gasp, groan or animal sounds yet; the format spike (WAV against FLAC or MP3) is
still to do; the owner must listen to the prepared set at its final levels.

## Applause, clapping and laughter (owner download, 2026-10-29)

License evidence: the Freesound pack readme in each folder plus
`check-freesound-license.mjs` on every sound page.

- **Applause folder:** the same CC-BY 4.0 pack by one author as before; still excluded.
- **Clapping folder (19):** 18 crowd claps from a choir concert (one author) are CC0
  but 10 to 41 seconds long; one single-clap file is CC-BY-NC 3.0 and is excluded.
- **Laughter folder (4):** 3 CC0, one CC-BY 4.0 (excluded). All three usable laughs
  are evil or sinister laughs, not general laughter.
- The crowd claps need an excerpt: `prepare-library.mjs` now supports
  `| excerpt=SECONDS` on a picks line, which keeps the loudest window of that
  length with a 30 ms fade in and a 0.4 s fade out. Five claps (4, 8, 12, 15, 18)
  were taken as 4.5 s excerpts (`picks-2.txt`). Windows were chosen by loudness,
  not by ear, so they need a listening check.
- Library is now 105 sounds, 15 MB as WAV; Applause and laughs has 8.
- Still missing: general (funny) laughter, a short single applause, gasp, groan,
  dog and cat.

## Next steps

1. Owner listens with `target/sourcing/audition.html` and ticks the sounds to keep.
2. Fill gaps (above).
3. Convert, trim, level-match, name and write the manifest with source, author,
   license and SHA-256 for every kept file; commit the files and notices.
