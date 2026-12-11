# Music compositions and arrangements

This is e_midi's canonical embedded Pure Data folder, beside `midi/`.
Keep every patch dependency here too: sibling abstractions, audio samples,
tables, scores, and other data files. Subfolders are supported; preserve the
relative paths used by the `.pd` files. The embedding generator includes every
file recursively, including binary samples. Playback retains the patch's path
so relative references resolve on desktop, Android, and WASM.

After adding or changing files, run `python scripts/package-emidi-pd.py` from
the gpui-pd workspace and rebuild the app. Browser playback receives these
embedded bytes directly; no separate song download or manual packaging is needed.

## Original salsa

**Fuego en la esquina**, under **Salsa**, is an original 184 BPM composition
with 4 intro bars, 12 verse bars, 16 mambo bars, a 4-bar percussion break,
and 12 coro bars, followed by a tonic ending. A two-three son clave anchors
the composition. Syncopated FM-piano montuno, harmonized brass answers,
anticipated tumbao bass, congas, timbales, cowbell, and clave are synthesized
in vanilla Pd. There are four live stems, tempo, master, and stereo RMS/peak
meters. Regenerate with `python scripts/build-salsa.py`. The editable patch,
score, and section metadata are `fuego-salsa.pd`, `fuego-salsa-score.txt`, and
`salsa.json`. No samples, MIDI devices, npm, or external Pd objects are needed.

## Original bachata

**Brisa de medianoche**, under **Bachata**, is an original 128 BPM composition:
4 intro bars, 12 verse bars, 8 chorus bars, and 8 mambo bars, followed by a
tonic resolution. Music starts at shared transport time zero. Requinto and
segunda use plucked-string synthesis; the accompaniment adds syncopated
bass, low/high bongos, güira scrapes, and slap accents. Timing and velocity
variations are deterministic. Tempo, four stems, master, and stereo RMS/peak
meters work live. The source is synthesized entirely in Pd without samples
or external objects. Regenerate it with `python scripts/build-bachata.py`.
The generated score and section metadata are `brisa-bachata-score.txt` and
`bachata.json`; open `brisa-bachata.pd` to edit the patch.

## MIDI arrangements

The Stage II versions of The Entertainer (144 BPM), Maple Leaf Rag (156 BPM),
and The Easy Winners (140 BPM) use the original MIDI files embedded by e_midi.
The original upper and lower notes and their relative timing are retained;
the tempo is increased for these arrangements. `arrangements.json` records
source hashes, note counts, tempo, and length. Unmodified MIDI sources and
the source repository's MIT license are in `sources/`.

These are the retained Pd versions; the extra Rock variants are removed, while
e_midi keeps the original MIDI versions. Stage II has no opening crash and uses
wide guitar placement, amp drive, and visible left/right Pd VU meters:
the center bar shows RMS and the wider line shows a decaying sample peak.
Both are measured after the master volume and limiter, in dBFS. The peak
detector follows Pd's `vu-help.pd` approach using `abs~`, `slop~`, and
`snapshot~`, with a 500 ms decay setting. These are sample peaks, not
oversampled true-peak measurements. The editor uses Pd's calibrated
40-step scale and palette, and displays both native VU outlets. DSP Stop
clears the displays; patch STOP lets the measured release tails decay.

These are live vanilla-Pd arrangements, with no MIDI device, SoundFont,
recorded backing track, npm package, or external Pd object required.
The upper part drives a 12-voice harmonic lead guitar; the lower part drives
a 12-voice saturated rhythm guitar. A six-voice bass follows the lowest
accompaniment notes. Synthesized kick, snare, hats, and crash add a backbeat,
syncopated kicks, and eight-bar fills. The stereo amp adds saturation,
short filtered echoes, a smoothed master gain, and an output limiter.

Select a song under **Music examples → Stage II** in Visible Dave's Pd tab. There is no count-in; playback starts at transport zero. **PLAY/restart** rewinds the score; **STOP** cancels
upcoming events and lets notes decay. The toolbar's **Stop** suspends the
audio engine. Tempo is a live multiplier from 0.65× to 1.35×. Lead, Rhythm,
Bass, Drums, and Master sliders change the live mix. Enter the score-player
or stereo-amp subpatch to edit its logic. Instrument abstractions are ordinary
`.pd` files alongside the songs and can also be opened directly.

Regenerate from the bundled MIDI sources with:

```powershell
python scripts/build-rock-examples.py
python scripts/package-emidi-pd.py
```

Then build with `scripts/build-visible-web.ps1`. The host-song
regression loads all examples. `scripts/test-rock-examples.mjs` renders all
five songs to completion and checks original note counts, every instrument,
finite bounded audio, release tails, stop/restart, tempo, and master mute.
Pass an output directory to that script to save 18-second stereo WAV previews.

The full-song test covers all five arrangements, plus Stage II stereo
RMS/peak dynamics, decay after mute, independent receive routing, and meter
move/recreate/delete while the patch stays live. Browser scripts can inspect
the displayed values with `pd.meters()`; values are in dBFS and values at or
below -99.9 represent the unlit floor.
