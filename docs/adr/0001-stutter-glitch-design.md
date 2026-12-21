---
status: proposed
---

# Stutter / glitch for bass

## Context

The backlog item "New plugin: Stutter / glitch" asks for a rhythmic stutter: a slice of the sound
is repeated on a beat grid, the way a broken or looping effect does. Open Bass Pedalboard
keeps every effect bass-safe: the low end stays
solid and nothing is delayed in a way the host can't be told about. A stutter naturally clashes
with both. A loop of a 41 Hz low E is a 24 ms period, so looping the full band would chop the
fundamental into clicks and buzz. And a stutter looks back at what has already played, so it
must not add latency to get the slice before it happens.

## Decision

1. **The lows never stutter.** Each channel is split at 120 Hz with a fourth-order
   Linkwitz-Riley low-pass (two cascaded second-order Butterworth sections). The lows are that
   low-pass; the highs are the matching fourth-order high-pass. Only the highs are stuttered,
   so the fundamental and its octave pass through the low-pass as they came in. 120 Hz keeps the
   low E and its octave whole. The two bands add back to an all-pass copy of the input: flat in
   level, with the phase turning around the crossover, as a Linkwitz-Riley split does.
2. **Causal, zero-latency slices.** The engine keeps a ring of the last second of input. On every
   grid step it copies the last `slice` samples into a loop buffer and plays that loop while the
   gate is open. Nothing is looked ahead, so `set_latency_samples(0)` and no footswitch changes
   latency (the pedalboard's rule, ADR 0078).
3. **No clicks.** Each loop ends in a 2 ms crossfade back into its own start, so the loop has no
   seam. The stutter fades in and out over 2 ms at each gate edge, and the dry highs and the
   stutter are blended, so turning the effect on, off or changing the mix is a fade.
4. **Bit-exact bypass.** With the effect off and the stutter faded out, the input passes bit for
   bit (the same rule as Open Bass Pedalboard's ADR 0003). With the effect on and the stutter at
   0%, the sound is the all-pass copy described above, not the input bit for bit. The filters keep running while off, so
   turning it on doesn't start with a transient.
5. **Minimum slice 20 ms.** Shorter loops buzz at the crossover and stop sounding like a stutter.
   The longest slice is one second, which bounds the ring and the loop buffer, both allocated in
   `activate`, never in `process`.

## Controls (version 1)

| Control  | Range                                    | Default | What it does |
|----------|------------------------------------------|---------|--------------|
| On       | off / on                                 | off     | Whole effect; off is a bit-exact bypass. |
| Division | 1/4, 1/8, 1/16, 1/32                     | 1/16    | The grid step, from the host tempo (120 BPM when there is none). |
| Slice    | 5% to 100% of the step                   | 25%     | How much of the recent sound each loop repeats. |
| Gate     | 0% to 100% of the step                   | 50%     | How much of each step stutters before the dry highs return. |
| Mix      | 0% to 100%                               | 100%    | How much of the highs the stutter replaces. |

Free-running Hz (as the tremolo's Rate) is a follow-up; the skeleton follows the host tempo only.

## Rejected

- **Stuttering the full band.** A 41 Hz fundamental chopped into 24 ms loops clicks and buzzes;
  this is the thing the crossover exists to prevent.
- **Lookahead for the slice.** It would add latency the host must compensate, and no footswitch
  may change latency (Open Bass Pedalboard's ADR 0078). The causal slice costs only that the first loop repeats what
  was played just before the grid step.
- **A linear-phase crossover.** It adds latency for the same reason.
- **A reverse-playback or pitch-shifting slice.** Interesting, but it moves the note, and the
  pitch shifter already has a latency that the board must report (Open Bass Pedalboard's ADR 0057). Left for later.

## Consequences

- The stutter's loop is a copy of the last slice, so it repeats the highs of what was just
  played. On a sustained note the loop is that note, which is the point.
- The lows are untouched, so a bass with the effect on keeps its fundamental through the
  stutter. Its highs (the string attack and fret noise) are the part that glitches.
- Tests check the bypass, the lows, the loop, the gate and the absence of NaNs. The sound on a
  real bass needs a listening test, as for every pedal in the pedalboard.

## Plan

1. (this PR) Design note, the DSP engine with its tests, and a plugin that builds with a
   tempo-synced control set and no editor.
2. Editor: a stompbox-style view with the rhythm drawn as a grid of steps, the gate and slice
   shown on it. Check at the minimum size.
3. Free-running Hz, a factory preset set, and user presets as in the tremolo.
4. Listening test on a real bass; tune the crossover, the crossfade and the minimum slice.
5. Release: CLAP and VST3 bundles, the installers and the AU, as in the sibling plugins.
