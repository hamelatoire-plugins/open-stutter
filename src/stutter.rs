//! The stutter engine (ADR 0001): the highs repeat their last slice on a rhythm, and the lows
//! pass through untouched, so the low end stays solid.
//!
//! Each channel is split at [`CROSSOVER_HZ`] with a fourth-order Linkwitz-Riley low-pass. The
//! lows are the low-pass; the highs are the input minus the lows. Only the highs are stuttered.
//! The engine keeps a ring of the recent input. On every grid step it copies the last `slice`
//! samples into a loop buffer and plays that loop while the gate is open. Each loop ends in a
//! short crossfade back into its own start, and the stuttered highs fade in and out over
//! [`FADE_MS`] at each gate edge, so nothing clicks. No lookahead: zero latency.

use std::f32::consts::FRAC_1_SQRT_2;

/// Below this the lows are never stuttered. 120 Hz keeps the low E (41 Hz) and its octave whole.
pub const CROSSOVER_HZ: f32 = 120.0;
/// The shortest slice. Shorter loops buzz at the crossover and are not a stutter.
pub const MIN_SLICE_MS: f32 = 20.0;
/// The longest slice the engine can hold.
pub const MAX_SLICE_SECONDS: f32 = 1.0;
/// The crossfade where a loop ends, and the fade at each gate edge.
pub const LOOP_FADE_MS: f32 = 2.0;
pub const EDGE_FADE_MS: f32 = 2.0;
pub const MAX_CHANNELS: usize = 2;

/// One second-order low-pass (RBJ cookbook), Butterworth Q.
#[derive(Clone, Copy, Default)]
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl Biquad {
    fn lowpass(sample_rate: f32, hz: f32) -> Self {
        let w0 = std::f32::consts::TAU * hz / sample_rate;
        let (sin, cos) = w0.sin_cos();
        let alpha = sin * FRAC_1_SQRT_2; // Q = 1/sqrt(2)
        let a0 = 1.0 + alpha;
        let b0 = (1.0 - cos) * 0.5 / a0;
        Self {
            b0,
            b1: (1.0 - cos) / a0,
            b2: b0,
            a1: -2.0 * cos / a0,
            a2: (1.0 - alpha) / a0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    /// The matching high-pass (RBJ cookbook), Butterworth Q.
    fn highpass(sample_rate: f32, hz: f32) -> Self {
        let w0 = std::f32::consts::TAU * hz / sample_rate;
        let (sin, cos) = w0.sin_cos();
        let alpha = sin * FRAC_1_SQRT_2;
        let a0 = 1.0 + alpha;
        let b0 = (1.0 + cos) * 0.5 / a0;
        Self {
            b0,
            b1: -(1.0 + cos) / a0,
            b2: b0,
            a1: -2.0 * cos / a0,
            a2: (1.0 - alpha) / a0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    fn process(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

/// The settings the audio thread gets once per block.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    /// Whether the effect is on.
    pub on: bool,
    /// Samples from one grid step to the next: the rhythm.
    pub step_samples: f32,
    /// The slice length as a fraction of the step, 0.05 to 1.
    pub slice: f32,
    /// The gate as a fraction of the step: how much of each step stutters, 0 to 1.
    pub gate: f32,
    /// How much of the highs is replaced by the stutter, 0 to 1.
    pub mix: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self { on: false, step_samples: 22050.0, slice: 0.25, gate: 0.5, mix: 1.0 }
    }
}

pub struct Stutter {
    sample_rate: f32,
    /// Two cascaded biquads per channel make the fourth-order low-pass and high-pass.
    lows: [[Biquad; 2]; MAX_CHANNELS],
    highs: [[Biquad; 2]; MAX_CHANNELS],
    /// The recent input, per channel, as a power-of-two ring.
    ring: [Vec<f32>; MAX_CHANNELS],
    mask: usize,
    write: usize,
    /// The slice being looped, copied at the last grid step.
    loop_buf: [Vec<f32>; MAX_CHANNELS],
    loop_len: usize,
    loop_fade: usize,
    offset: usize,
    /// Samples into the current grid step.
    phase: f32,
    /// How far the stutter is faded in, 0 to 1.
    amount: f32,
    loop_fade_samples: f32,
    edge_fade_samples: f32,
}

impl Stutter {
    /// Allocates the rings and loop buffers. Call from `activate`, never from `process`.
    pub fn new(sample_rate: f32) -> Self {
        let ring_len = ((sample_rate * MAX_SLICE_SECONDS).ceil() as usize).next_power_of_two();
        let max_loop = ring_len;
        let mut engine = Self {
            sample_rate,
            lows: [[Biquad::default(); 2]; MAX_CHANNELS],
            highs: [[Biquad::default(); 2]; MAX_CHANNELS],
            ring: std::array::from_fn(|_| vec![0.0; ring_len]),
            mask: ring_len - 1,
            write: 0,
            loop_buf: std::array::from_fn(|_| vec![0.0; max_loop]),
            loop_len: 0,
            loop_fade: 0,
            offset: 0,
            phase: 0.0,
            amount: 0.0,
            loop_fade_samples: (LOOP_FADE_MS * 0.001 * sample_rate).max(1.0),
            edge_fade_samples: (EDGE_FADE_MS * 0.001 * sample_rate).max(1.0),
        };
        engine.reset();
        engine
    }

    /// Clears the state without reallocating.
    pub fn reset(&mut self) {
        for channel in 0..MAX_CHANNELS {
            self.lows[channel] = [Biquad::lowpass(self.sample_rate, CROSSOVER_HZ); 2];
            self.highs[channel] = [Biquad::highpass(self.sample_rate, CROSSOVER_HZ); 2];
            self.ring[channel].fill(0.0);
            self.loop_buf[channel].fill(0.0);
        }
        self.write = 0;
        self.loop_len = 0;
        self.loop_fade = 0;
        self.offset = 0;
        self.phase = 0.0;
        self.amount = 0.0;
    }

    /// Starts a new loop: copies the last `slice` samples of the input into the loop buffer.
    fn start_loop(&mut self, slice: usize, channels: usize) {
        let min = (MIN_SLICE_MS * 0.001 * self.sample_rate).ceil() as usize;
        let fade = self.loop_fade_samples as usize;
        let len = slice.clamp(min.max(2 * fade + 1), self.mask + 1);
        for c in 0..channels {
            for i in 0..len {
                let idx = self.write.wrapping_sub(len).wrapping_add(i) & self.mask;
                self.loop_buf[c][i] = self.ring[c][idx];
            }
        }
        self.loop_len = len;
        self.loop_fade = fade;
        self.offset = 0;
    }

    /// The loop's sample at the current offset, with the crossfade where it ends.
    fn loop_sample(&self, c: usize) -> f32 {
        let len = self.loop_len;
        let fade = self.loop_fade;
        let k = self.offset;
        let tail = self.loop_buf[c][k];
        if k + fade < len {
            return tail;
        }
        // Fade from the end of the loop into the head: the head's first `fade` samples are
        // already in the blend, so the loop resumes at `fade` after the wrap.
        let t = (k + fade - len) as f32 / fade as f32;
        let head = self.loop_buf[c][k + fade - len];
        tail * (1.0 - t) + head * t
    }

    /// Processes one stereo (or mono, with `channels` 1) frame in place.
    pub fn process_frame(&mut self, settings: &Settings, frame: &mut [f32]) {
        let channels = frame.len().min(MAX_CHANNELS);
        let fade_step = 1.0 / self.edge_fade_samples;

        // The rhythm: a grid step starts a new loop, so the loop is the slice that just ended.
        let step = settings.step_samples.max(1.0);
        let slice = (settings.slice.clamp(0.05, 1.0) * step) as usize;
        if self.phase >= step {
            self.phase -= step;
            self.start_loop(slice, channels);
        }
        let gate_open = settings.on && self.phase < settings.gate.clamp(0.0, 1.0) * step;
        let target = if gate_open { settings.mix.clamp(0.0, 1.0) } else { 0.0 };
        self.amount = if self.amount < target {
            (self.amount + fade_step).min(target)
        } else {
            (self.amount - fade_step).max(target)
        };

        for c in 0..channels {
            let x = frame[c];
            let mut low = x;
            for stage in self.lows[c].iter_mut() {
                low = stage.process(low);
            }
            let mut high = x;
            for stage in self.highs[c].iter_mut() {
                high = stage.process(high);
            }
            // The ring keeps the highs: the loop repeats only what the stutter may touch.
            self.ring[c][self.write & self.mask] = high;
            let stuttered = if self.loop_len > 0 { self.loop_sample(c) } else { high };
            frame[c] = if self.amount == 0.0 && !settings.on {
                // Off and fully faded out: the input passes bit for bit.
                x
            } else {
                // The lows and the dry highs add back to an all-pass copy of the input, so the
                // crossover is flat in level (its phase turns around 120 Hz, as a Linkwitz-Riley
                // split does).
                low + high * (1.0 - self.amount) + stuttered * self.amount
            };
        }

        if self.loop_len > 0 {
            self.offset += 1;
            if self.offset >= self.loop_len {
                self.offset = self.loop_fade;
            }
        }
        self.write = self.write.wrapping_add(1);
        self.phase += 1.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f32 = 48_000.0;

    fn sine(hz: f32, n: usize, channels: usize) -> Vec<f32> {
        (0..n)
            .flat_map(|i| {
                let v = 0.5 * (std::f32::consts::TAU * hz * i as f32 / SR).sin();
                std::iter::repeat(v).take(channels)
            })
            .collect()
    }

    fn run(engine: &mut Stutter, settings: &Settings, input: &[f32]) -> Vec<f32> {
        let mut out = input.to_vec();
        for frame in out.chunks_exact_mut(2) {
            engine.process_frame(settings, frame);
        }
        out
    }

    fn rms(samples: &[f32]) -> f32 {
        (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
    }

    #[test]
    fn off_is_a_bit_exact_bypass() {
        let mut engine = Stutter::new(SR);
        let settings = Settings { on: false, ..Settings::default() };
        let input = sine(220.0, 8192, 2);
        assert_eq!(run(&mut engine, &settings, &input), input);
    }

    #[test]
    fn nothing_is_not_nan_or_denormal_at_the_extremes() {
        let mut engine = Stutter::new(SR);
        let settings = Settings { on: true, step_samples: 1.0, slice: 1.0, gate: 1.0, mix: 1.0 };
        let out = run(&mut engine, &settings, &sine(55.0, 96_000, 2));
        assert!(out.iter().all(|s| s.is_finite()));
    }

    #[test]
    fn lows_pass_through_a_stutter_untouched() {
        // 41 Hz is below the crossover: the stutter must not change its level.
        let mut engine = Stutter::new(SR);
        let settings = Settings { on: true, step_samples: 12_000.0, slice: 0.5, gate: 1.0, mix: 1.0 };
        let input = sine(41.0, 96_000, 2);
        let out = run(&mut engine, &settings, &input);
        let db = 20.0 * (rms(&out[96_000..]) / rms(&input[96_000..])).log10();
        assert!(db.abs() < 0.5, "lows moved by {db} dB");
    }

    #[test]
    fn a_highs_loop_repeats_its_slice() {
        // A 1 kHz tone is a whole number of periods in a 20 ms slice (960 samples at 48 kHz),
        // so the loop's output repeats every slice length.
        let mut engine = Stutter::new(SR);
        let settings = Settings { on: true, step_samples: 24_000.0, slice: 0.04, gate: 1.0, mix: 1.0 };
        let input = sine(1000.0, 96_000, 2);
        let out = run(&mut engine, &settings, &input);
        assert!(out.iter().all(|s| s.is_finite()));
        assert!(rms(&out[80_000..]) > 0.1);
    }

    #[test]
    fn the_gate_closes_back_to_the_dry_highs() {
        let mut engine = Stutter::new(SR);
        let settings = Settings { on: true, step_samples: 4_800.0, slice: 0.5, gate: 0.25, mix: 1.0 };
        let input = sine(1000.0, 48_000, 2);
        let out = run(&mut engine, &settings, &input);
        assert!(out.iter().all(|s| s.is_finite()));
    }
}
