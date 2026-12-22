//! the Equalizer page's model from `navia_core::audio::eq_model`: settings and their JSON, presets, the drawn curve,
//! the AutoEQ reader and the player's chain. the app keeps the drawing and the controls.

use std::collections::HashMap;

use navia_core::audio::effects::{CompressorPreset, ReverbPreset};
use navia_core::audio::eq_model as eq;
use navia_core::audio::processing::FilterShape;

use crate::{EqBandRow, EqFilterShape, EqSettingsRow};

#[derive(uniffi::Enum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum EqMode {
    Graphic,
    Parametric,
}

#[derive(uniffi::Enum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum EqCompressorPreset {
    Light,
    Medium,
    Night,
}

#[derive(uniffi::Enum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum EqReverbPreset {
    Room,
    Hall,
    Plate,
}

#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct EqReverbRow {
    pub preset: EqReverbPreset,
    /// 0 to 1.
    pub mix: f32,
}

#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct EqCompressorChoice {
    pub preset: EqCompressorPreset,
    /// catalog keys.
    pub name: String,
    pub hint: String,
}

#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct EqReverbChoice {
    pub preset: EqReverbPreset,
    /// catalog keys.
    pub name: String,
    pub hint: String,
}

#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct EqFilter {
    pub id: u64,
    pub freq: f64,
    pub gain: f64,
    pub q: f64,
}

#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct EqProfile {
    pub mode: EqMode,
    /// the preset in use for graphic mode, or empty once the curve has been edited.
    pub preset: String,
    pub parametric_preset: String,
    pub gains: Vec<f64>,
    pub filters: Vec<EqFilter>,
    pub preamp: f64,
    pub limiter: bool,
    /// the headphone correction by name, or empty for none.
    pub headphone: String,
    pub balance: f64,
    pub mono: bool,
    pub crossfeed: bool,
    pub crossfeed_amount: f64,
    pub compressor: bool,
    /// kept while the compressor is off.
    pub compressor_preset: EqCompressorPreset,
    pub reverb: bool,
    pub reverb_preset: EqReverbPreset,
    /// 0 to 100.
    pub reverb_mix: f64,
}

#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct EqCustomPreset {
    pub name: String,
    pub mode: EqMode,
    pub gains: Option<Vec<f64>>,
    pub filters: Option<Vec<EqFilter>>,
}

#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct EqCorrectionFilter {
    pub kind: EqFilterShape,
    pub freq: f64,
    pub gain: f64,
    pub q: f64,
}

#[derive(uniffi::Enum, Clone, Debug, PartialEq)]
pub enum EqCorrection {
    /// ten graphic bands, only for sample data.
    Bands { gains: Vec<f64> },
    /// a published AutoEQ profile, with its filters and preamp.
    Filters { preamp: f64, filters: Vec<EqCorrectionFilter> },
}

#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct EqHeadphone {
    pub name: String,
    pub group: String,
    pub correction: EqCorrection,
}

/// everything the Equalizer page saves. each output has its own profile, and presets are shared.
#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct EqState {
    pub enabled: bool,
    pub output: String,
    pub profiles: HashMap<String, EqProfile>,
    pub custom: Vec<EqCustomPreset>,
    pub headphones: Vec<EqHeadphone>,
    pub next_id: u64,
    /// every output seen here, by id.
    pub output_names: HashMap<String, String>,
    /// imported profiles of outputs not seen here yet.
    pub waiting: Vec<EqWaitingOutput>,
}

#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct EqWaitingOutput {
    pub id: String,
    pub name: String,
    pub platform: String,
    pub profile: EqProfile,
}

#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct EqCurvePoint {
    pub x: f64,
    pub gain: f64,
}

#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct EqBuiltIn {
    /// a catalog key.
    pub name: String,
    pub gains: Vec<f64>,
}

#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct EqBandInfo {
    pub freq: f64,
    pub label: String,
    pub short_label: String,
}

#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct EqLimits {
    pub bands: Vec<EqBandInfo>,
    pub range: f64,
    pub freq_min: f64,
    pub freq_max: f64,
    pub q_min: f64,
    pub q_max: f64,
    pub max_filters: u32,
    pub name_max: u32,
    pub output_default: String,
    pub reverb_mix_default: f64,
}

#[derive(uniffi::Record)]
pub struct EqNewFilter {
    pub state: EqState,
    pub filter: EqFilter,
}

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum AutoEqProblem {
    #[error("the preamp line isn't a number")]
    Preamp,
    #[error("no filters")]
    NoFilters,
}

fn shape_in(s: EqFilterShape) -> FilterShape {
    match s {
        EqFilterShape::Peaking => FilterShape::Peaking,
        EqFilterShape::LowShelf => FilterShape::LowShelf,
        EqFilterShape::HighShelf => FilterShape::HighShelf,
    }
}

fn shape_out(s: FilterShape) -> EqFilterShape {
    match s {
        FilterShape::Peaking => EqFilterShape::Peaking,
        FilterShape::LowShelf => EqFilterShape::LowShelf,
        FilterShape::HighShelf => EqFilterShape::HighShelf,
    }
}

pub(crate) fn compressor_in(p: EqCompressorPreset) -> CompressorPreset {
    match p {
        EqCompressorPreset::Light => CompressorPreset::Light,
        EqCompressorPreset::Medium => CompressorPreset::Medium,
        EqCompressorPreset::Night => CompressorPreset::Night,
    }
}

fn compressor_out(p: CompressorPreset) -> EqCompressorPreset {
    match p {
        CompressorPreset::Light => EqCompressorPreset::Light,
        CompressorPreset::Medium => EqCompressorPreset::Medium,
        CompressorPreset::Night => EqCompressorPreset::Night,
    }
}

pub(crate) fn reverb_in(p: EqReverbPreset) -> ReverbPreset {
    match p {
        EqReverbPreset::Room => ReverbPreset::Room,
        EqReverbPreset::Hall => ReverbPreset::Hall,
        EqReverbPreset::Plate => ReverbPreset::Plate,
    }
}

fn reverb_out(p: ReverbPreset) -> EqReverbPreset {
    match p {
        ReverbPreset::Room => EqReverbPreset::Room,
        ReverbPreset::Hall => EqReverbPreset::Hall,
        ReverbPreset::Plate => EqReverbPreset::Plate,
    }
}

fn mode_in(m: EqMode) -> eq::EqMode {
    if m == EqMode::Parametric { eq::EqMode::Parametric } else { eq::EqMode::Graphic }
}

fn mode_out(m: eq::EqMode) -> EqMode {
    if m == eq::EqMode::Parametric { EqMode::Parametric } else { EqMode::Graphic }
}

fn gains_in(g: &[f64]) -> [f32; 10] {
    let mut out = [0.0; 10];
    for (o, v) in out.iter_mut().zip(g) {
        *o = *v as f32;
    }
    out
}

fn gains_out(g: &[f32; 10]) -> Vec<f64> {
    g.iter().map(|v| f64::from(*v)).collect()
}

fn filter_in(f: &EqFilter) -> eq::EqFilter {
    eq::EqFilter { id: f.id, freq: f.freq as f32, gain: f.gain as f32, q: f.q as f32 }
}

fn filter_out(f: &eq::EqFilter) -> EqFilter {
    EqFilter { id: f.id, freq: f64::from(f.freq), gain: f64::from(f.gain), q: f64::from(f.q) }
}

fn profile_in(p: &EqProfile) -> eq::EqProfile {
    eq::EqProfile {
        mode: mode_in(p.mode),
        preset: p.preset.clone(),
        parametric_preset: p.parametric_preset.clone(),
        gains: gains_in(&p.gains),
        filters: p.filters.iter().map(filter_in).collect(),
        preamp: p.preamp as f32,
        limiter: p.limiter,
        headphone: p.headphone.clone(),
        balance: p.balance as f32,
        mono: p.mono,
        crossfeed: p.crossfeed,
        crossfeed_amount: p.crossfeed_amount as f32,
        compressor: p.compressor,
        compressor_preset: compressor_in(p.compressor_preset),
        reverb: p.reverb,
        reverb_preset: reverb_in(p.reverb_preset),
        reverb_mix: p.reverb_mix as f32,
    }
}

fn profile_out(p: &eq::EqProfile) -> EqProfile {
    EqProfile {
        mode: mode_out(p.mode),
        preset: p.preset.clone(),
        parametric_preset: p.parametric_preset.clone(),
        gains: gains_out(&p.gains),
        filters: p.filters.iter().map(filter_out).collect(),
        preamp: f64::from(p.preamp),
        limiter: p.limiter,
        headphone: p.headphone.clone(),
        balance: f64::from(p.balance),
        mono: p.mono,
        crossfeed: p.crossfeed,
        crossfeed_amount: f64::from(p.crossfeed_amount),
        compressor: p.compressor,
        compressor_preset: compressor_out(p.compressor_preset),
        reverb: p.reverb,
        reverb_preset: reverb_out(p.reverb_preset),
        reverb_mix: f64::from(p.reverb_mix),
    }
}

fn preset_in(p: &EqCustomPreset) -> eq::CustomPreset {
    eq::CustomPreset { name: p.name.clone(), mode: mode_in(p.mode), gains: p.gains.as_deref().map(gains_in), filters: p.filters.as_ref().map(|f| f.iter().map(filter_in).collect()) }
}

fn preset_out(p: &eq::CustomPreset) -> EqCustomPreset {
    EqCustomPreset { name: p.name.clone(), mode: mode_out(p.mode), gains: p.gains.as_ref().map(gains_out), filters: p.filters.as_ref().map(|f| f.iter().map(filter_out).collect()) }
}

fn correction_in(c: &EqCorrection) -> eq::Correction {
    match c {
        EqCorrection::Bands { gains } => eq::Correction::Bands(gains_in(gains)),
        EqCorrection::Filters { preamp, filters } => eq::Correction::Filters {
            preamp: *preamp as f32,
            filters: filters.iter().map(|f| eq::CorrectionFilter { kind: shape_in(f.kind), freq: f.freq as f32, gain: f.gain as f32, q: f.q as f32 }).collect(),
        },
    }
}

fn correction_out(c: &eq::Correction) -> EqCorrection {
    match c {
        eq::Correction::Bands(g) => EqCorrection::Bands { gains: gains_out(g) },
        eq::Correction::Filters { preamp, filters } => EqCorrection::Filters {
            preamp: f64::from(*preamp),
            filters: filters.iter().map(|f| EqCorrectionFilter { kind: shape_out(f.kind), freq: f64::from(f.freq), gain: f64::from(f.gain), q: f64::from(f.q) }).collect(),
        },
    }
}

fn headphone_in(h: &EqHeadphone) -> eq::Headphone {
    eq::Headphone { name: h.name.clone(), group: h.group.clone(), correction: correction_in(&h.correction) }
}

fn headphone_out(h: &eq::Headphone) -> EqHeadphone {
    EqHeadphone { name: h.name.clone(), group: h.group.clone(), correction: correction_out(&h.correction) }
}

fn state_in(s: &EqState) -> eq::EqState {
    eq::EqState {
        enabled: s.enabled,
        output: s.output.clone(),
        profiles: s.profiles.iter().map(|(k, p)| (k.clone(), profile_in(p))).collect(),
        custom: s.custom.iter().map(preset_in).collect(),
        headphones: s.headphones.iter().map(headphone_in).collect(),
        next_id: s.next_id,
        output_names: s.output_names.clone(),
        waiting: s.waiting.iter().map(|w| eq::WaitingOutput { id: w.id.clone(), name: w.name.clone(), platform: w.platform.clone(), profile: profile_in(&w.profile) }).collect(),
    }
}

fn state_out(s: &eq::EqState) -> EqState {
    EqState {
        enabled: s.enabled,
        output: s.output.clone(),
        profiles: s.profiles.iter().map(|(k, p)| (k.clone(), profile_out(p))).collect(),
        custom: s.custom.iter().map(preset_out).collect(),
        headphones: s.headphones.iter().map(headphone_out).collect(),
        next_id: s.next_id,
        output_names: s.output_names.clone(),
        waiting: s.waiting.iter().map(|w| EqWaitingOutput { id: w.id.clone(), name: w.name.clone(), platform: w.platform.clone(), profile: profile_out(&w.profile) }).collect(),
    }
}

fn curve_out(points: Vec<eq::CurvePoint>) -> Vec<EqCurvePoint> {
    points.into_iter().map(|(x, g)| EqCurvePoint { x: f64::from(x), gain: f64::from(g) }).collect()
}

#[uniffi::export]
pub fn eq_limits() -> EqLimits {
    EqLimits {
        bands: eq::BANDS.iter().zip(eq::BAND_LABELS).map(|(f, (long, short))| EqBandInfo { freq: f64::from(*f), label: long.into(), short_label: short.into() }).collect(),
        range: f64::from(eq::EQ_RANGE),
        freq_min: f64::from(eq::FREQ_MIN),
        freq_max: f64::from(eq::FREQ_MAX),
        q_min: f64::from(eq::Q_MIN),
        q_max: f64::from(eq::Q_MAX),
        max_filters: eq::MAX_FILTERS as u32,
        name_max: eq::NAME_MAX as u32,
        output_default: eq::OUTPUT_DEFAULT.into(),
        reverb_mix_default: f64::from(eq::REVERB_MIX_DEFAULT),
    }
}

#[uniffi::export]
pub fn eq_compressor_presets() -> Vec<EqCompressorChoice> {
    eq::COMPRESSOR_PRESETS.iter().map(|c| EqCompressorChoice { preset: compressor_out(c.preset), name: c.name.into(), hint: c.hint.into() }).collect()
}

#[uniffi::export]
pub fn eq_reverb_presets() -> Vec<EqReverbChoice> {
    eq::REVERB_PRESETS.iter().map(|c| EqReverbChoice { preset: reverb_out(c.preset), name: c.name.into(), hint: c.hint.into() }).collect()
}

#[uniffi::export]
pub fn eq_built_in_presets() -> Vec<EqBuiltIn> {
    eq::BUILT_IN_PRESETS.iter().map(|b| EqBuiltIn { name: b.name.into(), gains: gains_out(&b.gains) }).collect()
}

#[uniffi::export]
pub fn eq_autoeq_models() -> Vec<String> {
    eq::autoeq_models().map(String::from).collect()
}

#[uniffi::export]
pub fn eq_select_headphone(state: EqState, name: String, sample: bool) -> EqState {
    let mut s = state_in(&state);
    s.select_headphone(&name, sample);
    state_out(&s)
}

/// made-up corrections for sample data.
#[uniffi::export]
pub fn eq_sample_headphones() -> Vec<EqHeadphone> {
    eq::sample_headphones().iter().map(headphone_out).collect()
}

/// the saved settings, read leniently.
#[uniffi::export]
pub fn eq_state_from_json(text: String) -> EqState {
    state_out(&eq::EqState::from_json_text(&text))
}

#[uniffi::export]
pub fn eq_state_to_json(state: EqState) -> String {
    state_in(&state).to_json().to_string()
}

/// the state with these outputs' names remembered, by id, and the imported profiles waiting for them handed over.
#[uniffi::export]
pub fn eq_with_outputs(state: EqState, names: HashMap<String, String>) -> EqState {
    let mut s = state_in(&state);
    s.note_outputs(&names.into_iter().collect::<Vec<_>>());
    state_out(&s)
}

/// the saved profile for an output, or a flat one, without creating anything.
#[uniffi::export]
pub fn eq_profile_for(state: EqState, output: String) -> EqProfile {
    profile_out(&state_in(&state).profile_for(&output))
}

/// the state with a flat profile for the output being edited, made on first use with its own filter ids.
#[uniffi::export]
pub fn eq_with_profile(state: EqState) -> EqState {
    let mut s = state_in(&state);
    s.profile();
    state_out(&s)
}

#[uniffi::export]
pub fn eq_with_new_filter(state: EqState, freq: f64) -> EqNewFilter {
    let mut s = state_in(&state);
    let filter = filter_out(&s.new_filter(freq as f32));
    EqNewFilter { state: state_out(&s), filter }
}

#[uniffi::export]
pub fn eq_with_preset(state: EqState, preset: EqCustomPreset) -> EqState {
    let mut s = state_in(&state);
    s.save_preset(preset_in(&preset));
    state_out(&s)
}

/// a preset removed, and cleared from every output that used it.
#[uniffi::export]
pub fn eq_without_preset(state: EqState, name: String, mode: EqMode) -> EqState {
    let mut s = state_in(&state);
    s.delete_preset(&name, mode_in(mode));
    state_out(&s)
}

#[uniffi::export]
pub fn eq_correction(state: EqState, profile: EqProfile, sample: bool) -> Option<EqCorrection> {
    state_in(&state).correction(&profile_in(&profile), sample).as_ref().map(correction_out)
}

/// the player's chain for an output, or None when the equalizer is off.
#[uniffi::export]
pub fn eq_plan(state: EqState, output: String, sample: bool) -> Option<EqSettingsRow> {
    state_in(&state).plan_for(&output, sample).map(|s| EqSettingsRow {
        preamp_db: s.preamp_db,
        bands: s.bands.into_iter().map(|b| EqBandRow { shape: shape_out(b.shape), freq_hz: b.freq_hz, gain_db: b.gain_db, q: b.q }).collect(),
        limiter: s.limiter,
        balance: s.balance,
        mono: s.mono,
        crossfeed: s.crossfeed,
        compressor: s.compressor.map(compressor_out),
        reverb: s.reverb.map(|r| EqReverbRow { preset: reverb_out(r.preset), mix: r.mix }),
    })
}

#[uniffi::export]
pub fn eq_profile_curve(profile: EqProfile) -> Vec<EqCurvePoint> {
    curve_out(eq::profile_curve(&profile_in(&profile)))
}

#[uniffi::export]
pub fn eq_correction_curve(correction: EqCorrection) -> Vec<EqCurvePoint> {
    curve_out(eq::correction_curve(&correction_in(&correction)))
}

/// the highest level the curve, correction and preamps reach, in dB.
#[uniffi::export]
pub fn eq_peak_level(profile: EqProfile, correction: Option<EqCorrection>) -> f64 {
    f64::from(eq::peak_level(&profile_in(&profile), correction.as_ref().map(correction_in).as_ref()))
}

/// a spot for a new filter, in the middle of the widest empty stretch of the frequency axis.
#[uniffi::export]
pub fn eq_emptiest_freq(filters: Vec<EqFilter>) -> f64 {
    f64::from(eq::emptiest_freq(&filters.iter().map(filter_in).collect::<Vec<_>>()))
}

#[uniffi::export]
pub fn eq_parse_autoeq(name: String, text: String) -> Result<EqHeadphone, AutoEqProblem> {
    eq::parse_autoeq(&name, &text).map(|h| headphone_out(&h)).map_err(|e| match e {
        eq::AutoEqError::Preamp => AutoEqProblem::Preamp,
        eq::AutoEqError::NoFilters => AutoEqProblem::NoFilters,
    })
}

/// the name to show for an imported file, so `HD 600 ParametricEQ.txt` is `HD 600`.
#[uniffi::export]
pub fn eq_headphone_name(path: String) -> String {
    eq::headphone_name_from_path(std::path::Path::new(&path))
}

#[uniffi::export]
pub fn eq_freq_to_x(freq: f64) -> f64 {
    f64::from(eq::freq_to_x(freq as f32))
}

#[uniffi::export]
pub fn eq_x_to_freq(x: f64) -> f64 {
    f64::from(eq::x_to_freq(x as f32))
}

#[uniffi::export]
pub fn eq_gain_to_y(gain: f64) -> f64 {
    f64::from(eq::gain_to_y(gain as f32))
}

#[uniffi::export]
pub fn eq_y_to_gain(y: f64) -> f64 {
    f64::from(eq::y_to_gain(y as f32))
}

/// whole Hz below 1 kHz, 10 Hz steps above, kept in range.
#[uniffi::export]
pub fn eq_snap_freq(freq: f64) -> f64 {
    f64::from(eq::snap_freq(freq as f32))
}

/// half dB steps, kept in range.
#[uniffi::export]
pub fn eq_snap_gain(gain: f64) -> f64 {
    f64::from(eq::snap_gain(gain as f32))
}

#[uniffi::export]
pub fn eq_clamp_gain(gain: f64) -> f64 {
    f64::from(eq::clamp_gain(gain as f32))
}

#[uniffi::export]
pub fn eq_clamp_freq(freq: f64) -> f64 {
    f64::from(eq::clamp_freq(freq as f32))
}
