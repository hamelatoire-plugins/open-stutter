use nice_plug::prelude::*;
use std::num::NonZeroU32;
use std::sync::Arc;

pub mod stutter;

use stutter::{Settings, Stutter, MAX_CHANNELS};

/// The rhythm's grid, as a length in beats (a quarter note is one beat).
#[derive(Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum DivisionParam {
    #[id = "4"]
    #[name = "1/4"]
    Quarter,
    #[id = "8"]
    #[name = "1/8"]
    Eighth,
    #[id = "16"]
    #[name = "1/16"]
    Sixteenth,
    #[id = "32"]
    #[name = "1/32"]
    ThirtySecond,
}

impl DivisionParam {
    pub fn beats(self) -> f32 {
        match self {
            Self::Quarter => 1.0,
            Self::Eighth => 0.5,
            Self::Sixteenth => 0.25,
            Self::ThirtySecond => 0.125,
        }
    }
}

#[derive(Params)]
pub struct StutterParams {
    #[id = "on"]
    pub on: BoolParam,

    #[id = "division"]
    pub division: EnumParam<DivisionParam>,

    /// The slice length as a fraction of the step.
    #[id = "slice"]
    pub slice: FloatParam,

    /// How much of each step stutters.
    #[id = "gate"]
    pub gate: FloatParam,

    /// How much of the highs the stutter replaces.
    #[id = "mix"]
    pub mix: FloatParam,
}

impl Default for StutterParams {
    fn default() -> Self {
        let d = Settings::default();
        Self {
            on: BoolParam::new("On", d.on),
            division: EnumParam::new("Division", DivisionParam::Sixteenth),
            slice: FloatParam::new("Slice", d.slice, FloatRange::Linear { min: 0.05, max: 1.0 }),
            gate: FloatParam::new("Gate", d.gate, FloatRange::Linear { min: 0.0, max: 1.0 }),
            mix: FloatParam::new("Mix", d.mix, FloatRange::Linear { min: 0.0, max: 1.0 }),
        }
    }
}

impl StutterParams {
    /// The engine's settings for one block, with the grid taken from the host's tempo (120 BPM
    /// when the host gives none).
    pub fn settings(&self, tempo: Option<f64>, sample_rate: f32) -> Settings {
        let bpm = tempo.filter(|t| *t > 0.0).unwrap_or(120.0) as f32;
        let beats = self.division.value().beats();
        Settings {
            on: self.on.value(),
            step_samples: beats * 60.0 / bpm * sample_rate,
            slice: self.slice.value(),
            gate: self.gate.value(),
            mix: self.mix.value(),
        }
    }
}

pub struct OpenStutter {
    params: Arc<StutterParams>,
    engine: Option<Stutter>,
    sample_rate: f32,
}

impl Default for OpenStutter {
    fn default() -> Self {
        Self { params: Arc::new(StutterParams::default()), engine: None, sample_rate: 48_000.0 }
    }
}

const fn layout(channels: u32) -> AudioIOLayout {
    AudioIOLayout {
        main_input_channels: NonZeroU32::new(channels),
        main_output_channels: NonZeroU32::new(channels),
        names: PortNames { layout: None, main_input: Some("Input"), main_output: Some("Output"), aux_inputs: &[], aux_outputs: &[] },
        ..AudioIOLayout::const_default()
    }
}

impl Plugin for OpenStutter {
    const NAME: &'static str = "Open Stutter";
    const VENDOR: &'static str = "hamelatoire";
    const URL: &'static str = "";
    const EMAIL: &'static str = "";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    const AUDIO_IO_LAYOUTS: &'static [AudioIOLayout] = &[layout(2), layout(1)];

    const SAMPLE_ACCURATE_AUTOMATION: bool = false;

    type Editor = ();
    type SysExMessage = ();
    type BackgroundTask = ();

    fn params(&self) -> Arc<dyn Params> {
        self.params.clone()
    }

    fn activate(
        &mut self,
        _audio_io_layout: &AudioIOLayout,
        buffer_config: &BufferConfig,
        context: &mut impl ActivateContext<Self>,
    ) -> bool {
        // The stutter looks back at what has already played: nothing is delayed (ADR 0001).
        context.set_latency_samples(0);
        self.sample_rate = buffer_config.sample_rate;
        self.engine = Some(Stutter::new(self.sample_rate));
        true
    }

    fn reset(&mut self) {
        if let Some(engine) = self.engine.as_mut() {
            engine.reset();
        }
    }

    fn process(
        &mut self,
        buffer: &mut Buffer,
        _aux: &mut AuxiliaryBuffers,
        context: &mut impl ProcessContext<Self>,
    ) -> ProcessStatus {
        let Some(engine) = self.engine.as_mut() else {
            return ProcessStatus::Normal;
        };
        let settings = self.params.settings(context.transport().tempo, self.sample_rate);

        let mut frame = [0.0f32; MAX_CHANNELS];
        for mut samples in buffer.iter_samples() {
            let channels = samples.len().min(MAX_CHANNELS);
            for c in 0..channels {
                frame[c] = samples.get_mut(c).copied().unwrap_or(0.0);
            }
            engine.process_frame(&settings, &mut frame[..channels]);
            for c in 0..channels {
                if let Some(sample) = samples.get_mut(c) {
                    *sample = frame[c];
                }
            }
        }
        ProcessStatus::Normal
    }
}

impl ClapPlugin for OpenStutter {
    const CLAP_ID: &'static str = "com.hamelatoire.stutter";
    const CLAP_DESCRIPTION: Option<&'static str> =
        Some("A stutter and glitch for bass: repeats the highs on a rhythm, leaves the lows alone");
    const CLAP_MANUAL_URL: Option<&'static str> = None;
    const CLAP_SUPPORT_URL: Option<&'static str> = None;
    const CLAP_FEATURES: &'static [ClapFeature] = &[
        ClapFeature::AudioEffect,
        ClapFeature::Stereo,
        ClapFeature::Mono,
        ClapFeature::Glitch,
    ];
}

impl Vst3Plugin for OpenStutter {
    const VST3_CLASS_ID: [u8; 16] = *b"HamelatoireStut_";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] = &[Vst3SubCategory::Fx, Vst3SubCategory::Modulation];
}

nice_export_clap!(OpenStutter);
nice_export_vst3!(OpenStutter);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_grid_follows_the_tempo() {
        let params = StutterParams { division: EnumParam::new("Division", DivisionParam::Quarter), ..Default::default() };
        let s = params.settings(Some(120.0), 48_000.0);
        assert!((s.step_samples - 24_000.0).abs() < 1.0);
        assert!(!s.on);
    }

    #[test]
    fn the_grid_falls_back_to_120_bpm() {
        let params = StutterParams { division: EnumParam::new("Division", DivisionParam::Eighth), ..Default::default() };
        let s = params.settings(None, 48_000.0);
        assert!((s.step_samples - 12_000.0).abs() < 1.0);
    }
}
