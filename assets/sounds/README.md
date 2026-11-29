# Score sounds

One clip per crowd reaction, played when the score display starts after a song (see
`src/score.rs`). Each clip is a drum roll whose hit lands at **2.4 s** (`score::ROLL_SECS`; the
rolling number lands at the same moment), then the crowd reaction from 2.5 s, faded out by 7.5 s.
Opus 64 kbit/s, levelled to sit just below the songs. Everything is public domain (CC0).

| File | Used for | Crowd reaction |
|---|---|---|
| `score-golf.ogg` | score 40–74 | polite golf applause |
| `score-medium.ogg` | score 75–89 | applause |
| `score-big.ogg` | score 90–100 | cheering crowd |
| `score-boo.ogg` | singer named Tobi/Tobias (easter egg) | booing |

## Sources

| Part | Source | Cut | License |
|---|---|---|---|
| Drum roll | Freesound 191718, "drumroll.wav" by adriann | 1.45–4.85 s (hit at 3.85 s), −15 LUFS | CC0 1.0 |
| Golf applause | Freesound 479967, "R19-34-Golf Crowd Applauds.wav" by craigsmith | 0.3–5.3 s, −16.8 LUFS | CC0 1.0 |
| Applause | BigSoundBank 3522, "Applause from 40 people #6" | 1.5–6.5 s, −15.7 LUFS | CC0 |
| Cheering crowd | Freesound 324892, "Crowd Cheer.wav" (uploader account deleted) | 0–5 s, −12.7 LUFS | CC0 1.0 |
| Booing crowd | Freesound 324893, "Crowd Boo.wav" (same uploader) | 0.5–5.5 s, −13.8 LUFS | CC0 1.0 |

Freesound parts were taken from the public high-quality previews; CC0 covers the sound itself.
Found independently on Freesound and BigSoundBank (pikaraoke may use the same public drum roll;
nothing was taken from pikaraoke).

Links: https://freesound.org/s/191718/ · https://freesound.org/s/479967/ ·
https://bigsoundbank.com/applause-from-40-people-6-s3522.html · https://freesound.org/s/324892/ ·
https://freesound.org/s/324893/
