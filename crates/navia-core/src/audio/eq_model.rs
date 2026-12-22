//! the Equalizer page's model, the same in every app: saved settings and their JSON, presets, the drawn curve and the
//! AutoEQ reader. `EqState::plan_for` turns one output's settings into the player's chain, or `None` when off so the
//! output stays bit-exact. apps keep the drawing, the controls and where the JSON is stored.

use std::collections::HashMap;
use std::sync::LazyLock;

use serde_json::{Map, Value, json};

use super::effects::{CompressorPreset, ReverbPreset, ReverbSettings};
use super::processing::{EqBand, EqSettings, FilterShape, design};
use crate::song_filters::n_;

pub const BANDS: [f32; 10] = [31.0, 62.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0];
pub const BAND_LABELS: [(&str, &str); 10] = [("31 Hz", "31"), ("62 Hz", "62"), ("125 Hz", "125"), ("250 Hz", "250"), ("500 Hz", "500"), ("1 kHz", "1k"), ("2 kHz", "2k"), ("4 kHz", "4k"), ("8 kHz", "8k"), ("16 kHz", "16k")];
pub const EQ_RANGE: f32 = 12.0;
pub const FREQ_MIN: f32 = 20.0;
pub const FREQ_MAX: f32 = 20000.0;
pub const MAX_FILTERS: usize = 10;
pub const NAME_MAX: usize = 30;
pub const Q_MIN: f32 = 0.2;
pub const Q_MAX: f32 = 8.0;
/// points across the drawn curve.
const SAMPLES: usize = 180;
/// the group AutoEQ files are listed under, as a catalog key.
pub const LOADED_GROUP: &str = n_("Loaded AutoEQ profiles");
/// the reverb's mix on first use, in percent.
pub const REVERB_MIX_DEFAULT: f32 = 25.0;

/// an effect preset with its name and hint as catalog keys.
pub struct EffectPreset<P> {
    pub preset: P,
    pub name: &'static str,
    pub hint: &'static str,
}

/// in menu order, as are the reverb's.
pub const COMPRESSOR_PRESETS: [EffectPreset<CompressorPreset>; 3] = [
    EffectPreset { preset: CompressorPreset::Light, name: n_("Light||compressor"), hint: n_("Softens the loudest moments and keeps the music's dynamics.") },
    EffectPreset { preset: CompressorPreset::Medium, name: n_("Medium"), hint: n_("Brings quiet and loud parts closer together.") },
    EffectPreset { preset: CompressorPreset::Night, name: n_("Night"), hint: n_("Keeps quiet parts clear and loud parts down, for listening at low volume.") },
];
pub const REVERB_PRESETS: [EffectPreset<ReverbPreset>; 3] = [
    EffectPreset { preset: ReverbPreset::Room, name: n_("Room"), hint: n_("A small room, close and natural.") },
    EffectPreset { preset: ReverbPreset::Hall, name: n_("Hall"), hint: n_("A large hall with a long, soft tail.") },
    EffectPreset { preset: ReverbPreset::Plate, name: n_("Plate"), hint: n_("A bright, smooth studio plate.") },
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EqMode {
    Graphic,
    Parametric,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct EqFilter {
    pub id: u64,
    pub freq: f32,
    pub gain: f32,
    pub q: f32,
}

#[derive(Clone, PartialEq, Debug)]
pub struct EqProfile {
    pub mode: EqMode,
    /// the preset in use for graphic mode, or empty once the curve has been edited.
    pub preset: String,
    pub parametric_preset: String,
    pub gains: [f32; 10],
    pub filters: Vec<EqFilter>,
    pub preamp: f32,
    pub limiter: bool,
    /// the headphone correction by name, or empty for none.
    pub headphone: String,
    pub balance: f32,
    pub mono: bool,
    pub crossfeed: bool,
    pub crossfeed_amount: f32,
    pub compressor: bool,
    /// kept while the compressor is off, so turning it back on restores it.
    pub compressor_preset: CompressorPreset,
    pub reverb: bool,
    pub reverb_preset: ReverbPreset,
    /// 0 to 100.
    pub reverb_mix: f32,
}

#[derive(Clone, PartialEq, Debug)]
pub struct CustomPreset {
    pub name: String,
    pub mode: EqMode,
    pub gains: Option<[f32; 10]>,
    pub filters: Option<Vec<EqFilter>>,
}

/// one filter of a loaded headphone correction, in AutoEQ's terms.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct CorrectionFilter {
    pub kind: FilterShape,
    pub freq: f32,
    pub gain: f32,
    pub q: f32,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Correction {
    /// ten graphic bands, used only by the sample list.
    Bands([f32; 10]),
    /// a published AutoEQ profile, with its filters and preamp.
    Filters { preamp: f32, filters: Vec<CorrectionFilter> },
}

#[derive(Clone, PartialEq, Debug)]
pub struct Headphone {
    pub name: String,
    pub group: String,
    pub correction: Correction,
}

pub struct BuiltIn {
    pub name: &'static str,
    pub gains: [f32; 10],
}

pub const BUILT_IN_PRESETS: [BuiltIn; 10] = [
    BuiltIn { name: n_("Flat"), gains: [0.0; 10] },
    BuiltIn { name: n_("Bass Boost"), gains: [6.0, 5.0, 4.0, 2.0, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0] },
    BuiltIn { name: n_("Treble Boost"), gains: [0.0, 0.0, 0.0, 0.0, 0.0, 0.5, 2.0, 3.5, 5.0, 6.0] },
    BuiltIn { name: n_("Vocal"), gains: [-2.0, -2.0, -1.0, 1.0, 3.0, 4.0, 3.5, 2.0, 0.0, -1.0] },
    BuiltIn { name: n_("Loudness"), gains: [6.0, 4.5, 2.0, 0.0, -1.0, -1.5, -1.0, 1.0, 3.5, 5.0] },
    BuiltIn { name: n_("Rock"), gains: [4.0, 3.0, 1.5, -1.0, -1.5, -0.5, 1.5, 3.0, 4.0, 4.0] },
    BuiltIn { name: n_("Electronic"), gains: [5.0, 4.0, 1.0, 0.0, -1.5, 1.0, 0.5, 1.5, 4.0, 4.5] },
    BuiltIn { name: n_("Acoustic"), gains: [3.0, 3.0, 2.0, 0.5, 1.0, 1.0, 2.0, 2.5, 2.0, 1.5] },
    BuiltIn { name: n_("Reduced Bass"), gains: [-5.0, -4.0, -3.0, -1.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0] },
    BuiltIn { name: n_("Spoken Word"), gains: [-4.0, -3.0, -1.0, 1.0, 3.0, 3.5, 3.0, 1.5, -1.0, -3.0] },
];

/// models with invented curves, for `NAVIA_SAMPLE` runs only.
pub fn sample_headphones() -> Vec<Headphone> {
    let row = |name: &str, group: &str, g: [f32; 10]| Headphone { name: name.to_string(), group: group.to_string(), correction: Correction::Bands(g) };
    vec![
        row("Sennheiser HD 600", "Over-ear (sample)", [4.0, 2.5, 0.5, -0.5, 0.0, 0.5, -1.0, 1.5, -2.0, 2.0]),
        row("Sennheiser HD 650", "Over-ear (sample)", [5.0, 3.0, 0.0, -1.0, 0.0, 1.0, -0.5, 2.0, -1.5, 3.0]),
        row("Beyerdynamic DT 770 Pro", "Over-ear (sample)", [1.0, 0.0, -1.5, -1.0, 0.5, 1.5, 2.0, -1.0, -4.5, 1.0]),
        row("Audio-Technica ATH-M50x", "Over-ear (sample)", [-1.5, -2.0, -2.5, -1.0, 1.0, 2.0, 1.5, 1.0, -3.0, 2.5]),
        row("Sony WH-1000XM4", "Over-ear (sample)", [-3.0, -3.5, -3.0, -1.0, 1.0, 1.5, 3.0, 2.0, 0.5, 3.5]),
        row("Moondrop Aria", "In-ear (sample)", [-1.0, -1.0, -0.5, 0.0, 0.5, 1.0, 1.0, -1.5, 1.0, 4.0]),
        row("Moondrop Blessing 2", "In-ear (sample)", [1.0, 0.5, 0.0, 0.0, 0.0, 0.5, -0.5, -1.0, 1.5, 3.5]),
        row("Sennheiser IE 600", "In-ear (sample)", [-1.5, -1.0, -0.5, 0.0, 0.5, 1.0, 1.5, 0.0, -2.0, 1.0]),
    ]
}

pub fn clamp_gain(v: f32) -> f32 {
    v.clamp(-EQ_RANGE, EQ_RANGE)
}

pub fn clamp_freq(f: f32) -> f32 {
    f.clamp(FREQ_MIN, FREQ_MAX)
}

pub fn freq_to_x(f: f32) -> f32 {
    (f / FREQ_MIN).ln() / (FREQ_MAX / FREQ_MIN).ln()
}

pub fn x_to_freq(x: f32) -> f32 {
    FREQ_MIN * (FREQ_MAX / FREQ_MIN).powf(x)
}

pub fn gain_to_y(g: f32) -> f32 {
    (EQ_RANGE - g) / (2.0 * EQ_RANGE)
}

pub fn y_to_gain(y: f32) -> f32 {
    EQ_RANGE - y * 2.0 * EQ_RANGE
}

/// keeps drags to useful values: whole Hz below 1 kHz, 10 Hz steps above.
pub fn snap_freq(f: f32) -> f32 {
    clamp_freq(if f < 1000.0 { f.round() } else { (f / 10.0).round() * 10.0 })
}

pub fn snap_gain(g: f32) -> f32 {
    clamp_gain((g * 2.0).round() / 2.0)
}

pub fn flat_profile(next_id: &mut u64) -> EqProfile {
    let mut filter = |freq: f32| {
        *next_id += 1;
        EqFilter { id: *next_id, freq, gain: 0.0, q: 1.0 }
    };
    let filters = vec![filter(100.0), filter(1000.0), filter(8000.0)];
    EqProfile { mode: EqMode::Graphic, preset: "Flat".to_string(), parametric_preset: String::new(), gains: [0.0; 10], filters, preamp: 0.0, limiter: false, headphone: String::new(), balance: 0.0, mono: false, crossfeed: false, crossfeed_amount: 35.0, compressor: false, compressor_preset: CompressorPreset::Light, reverb: false, reverb_preset: ReverbPreset::Plate, reverb_mix: REVERB_MIX_DEFAULT }
}

/// a smooth line through the band gains that never overshoots a band next to a peak.
fn band_curve(gains: &[f32; 10]) -> impl Fn(f32) -> f32 + use<> {
    let gains = *gains;
    let xs: Vec<f32> = BANDS.iter().map(|f| freq_to_x(*f)).collect();
    let n = gains.len();
    let slopes: Vec<f32> = (0..n - 1).map(|i| (gains[i + 1] - gains[i]) / (xs[i + 1] - xs[i])).collect();
    let tangents: Vec<f32> = (0..n)
        .map(|i| {
            if i == 0 || i == n - 1 {
                return 0.0;
            }
            let (a, b) = (slopes[i - 1], slopes[i]);
            if a * b <= 0.0 {
                return 0.0;
            }
            a.signum() * ((a + b).abs() / 2.0).min(3.0 * a.abs().min(b.abs()))
        })
        .collect();
    move |x: f32| {
        if x <= xs[0] {
            return gains[0];
        }
        if x >= xs[n - 1] {
            return gains[n - 1];
        }
        let i = (0..n - 1).find(|k| x >= xs[*k] && x <= xs[*k + 1]).unwrap_or(0);
        let h = xs[i + 1] - xs[i];
        let t = (x - xs[i]) / h;
        let (t2, t3) = (t * t, t * t * t);
        (2.0 * t3 - 3.0 * t2 + 1.0) * gains[i] + (t3 - 2.0 * t2 + t) * h * tangents[i] + (-2.0 * t3 + 3.0 * t2) * gains[i + 1] + (t3 - t2) * h * tangents[i + 1]
    }
}

/// the drawn curve's sample rate. the player designs its filters at the device's rate, which only differs near the top.
const SAMPLE_RATE: f64 = 48000.0;

/// gain in dB of one filter at a frequency, from the filter the player runs.
pub fn filter_db(kind: FilterShape, freq: f32, gain: f32, q: f32, f: f32) -> f32 {
    design(kind, f64::from(freq), f64::from(gain), f64::from(q), SAMPLE_RATE).db_at(f64::from(f), SAMPLE_RATE) as f32
}

pub type CurvePoint = (f32, f32);

pub fn sample_bands(gains: &[f32; 10]) -> Vec<CurvePoint> {
    let at = band_curve(gains);
    (0..=SAMPLES)
        .map(|i| {
            let x = i as f32 / SAMPLES as f32;
            (x, at(x))
        })
        .collect()
}

pub fn sample_filters(filters: &[EqFilter]) -> Vec<CurvePoint> {
    (0..=SAMPLES)
        .map(|i| {
            let x = i as f32 / SAMPLES as f32;
            (x, filters.iter().map(|f| filter_db(FilterShape::Peaking, f.freq, f.gain, f.q, x_to_freq(x))).sum())
        })
        .collect()
}

/// the curve a correction draws, for the dashed line and the peak estimate.
pub fn correction_curve(c: &Correction) -> Vec<CurvePoint> {
    match c {
        Correction::Bands(g) => sample_bands(g),
        Correction::Filters { filters, .. } => (0..=SAMPLES)
            .map(|i| {
                let x = i as f32 / SAMPLES as f32;
                (x, filters.iter().map(|f| filter_db(f.kind, f.freq, f.gain, f.q, x_to_freq(x))).sum())
            })
            .collect(),
    }
}

pub fn profile_curve(p: &EqProfile) -> Vec<CurvePoint> {
    match p.mode {
        EqMode::Graphic => sample_bands(&p.gains),
        EqMode::Parametric => sample_filters(&p.filters),
    }
}

/// the highest level the curve, correction and preamps reach, in dB.
pub fn peak_level(p: &EqProfile, correction: Option<&Correction>) -> f32 {
    let curve = profile_curve(p);
    let extra = correction.map(correction_curve);
    let preamp = p.preamp + correction.map_or(0.0, |c| if let Correction::Filters { preamp, .. } = c { *preamp } else { 0.0 });
    curve.iter().enumerate().map(|(i, (_, g))| g + extra.as_ref().map_or(0.0, |e| e[i].1)).fold(f32::MIN, f32::max) + preamp
}

/// a spot for a new filter, in the middle of the widest empty stretch of the frequency axis.
pub fn emptiest_freq(filters: &[EqFilter]) -> f32 {
    let mut xs: Vec<f32> = vec![0.0];
    let mut inner: Vec<f32> = filters.iter().map(|f| freq_to_x(f.freq)).collect();
    inner.sort_by(f32::total_cmp);
    xs.extend(inner);
    xs.push(1.0);
    let mut best = 0;
    for i in 0..xs.len() - 1 {
        if xs[i + 1] - xs[i] > xs[best + 1] - xs[best] {
            best = i;
        }
    }
    snap_freq(x_to_freq((xs[best] + xs[best + 1]) / 2.0))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutoEqError {
    /// the preamp line isn't a number.
    Preamp,
    /// no filters in it.
    NoFilters,
}

/// parses an AutoEQ `ParametricEQ.txt` in Equalizer APO's format, a `Preamp: -6.4 dB` line and
/// then lines like `Filter 1: ON PK Fc 105 Hz Gain -1.5 dB Q 0.70`.
pub fn parse_autoeq(name: &str, text: &str) -> Result<Headphone, AutoEqError> {
    let mut preamp = 0.0;
    let mut filters = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("Preamp:") {
            preamp = rest.trim().trim_end_matches("dB").trim().parse().map_err(|_| AutoEqError::Preamp)?;
            continue;
        }
        if !line.starts_with("Filter") {
            continue;
        }
        let Some((_, rest)) = line.split_once(':') else { continue };
        let tokens: Vec<&str> = rest.split_whitespace().collect();
        if tokens.first().is_some_and(|t| !t.eq_ignore_ascii_case("on")) {
            continue;
        }
        let Some(kind) = tokens.get(1).and_then(|t| match t.to_ascii_uppercase().as_str() {
            "PK" | "PEQ" => Some(FilterShape::Peaking),
            "LS" | "LSC" => Some(FilterShape::LowShelf),
            "HS" | "HSC" => Some(FilterShape::HighShelf),
            _ => None,
        }) else {
            continue;
        };
        let number = |key: &str| tokens.iter().position(|t| t.eq_ignore_ascii_case(key)).and_then(|i| tokens.get(i + 1)).and_then(|t| t.parse::<f32>().ok());
        if let (Some(freq), Some(gain), Some(q)) = (number("Fc"), number("Gain"), number("Q")) {
            filters.push(CorrectionFilter { kind, freq, gain, q });
        }
    }
    if filters.is_empty() {
        return Err(AutoEqError::NoFilters);
    }
    Ok(Headphone { name: name.to_string(), group: LOADED_GROUP.to_string(), correction: Correction::Filters { preamp, filters } })
}

// Keep the recommended order and parse only the chosen model's filters.
static AUTOEQ: LazyLock<Vec<(&str, &str)>> = LazyLock::new(|| {
    let (_, profiles) = include_str!("autoeq.txt").split_once("\n\n---\n\n").unwrap();
    profiles.split("\n\n").map(|entry| entry.split_once('\n').unwrap()).collect()
});

pub fn autoeq_models() -> impl Iterator<Item = &'static str> {
    AUTOEQ.iter().map(|&(name, _)| name)
}

/// the name to show for an imported file. `HD 600 ParametricEQ.txt` becomes `HD 600`.
pub fn headphone_name_from_path(path: &std::path::Path) -> String {
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    stem.trim_end_matches("ParametricEQ").trim_end().to_string()
}

#[derive(Clone, Debug)]
pub struct EqState {
    pub enabled: bool,
    /// the output whose profile is being edited.
    pub output: String,
    pub profiles: HashMap<String, EqProfile>,
    pub custom: Vec<CustomPreset>,
    /// AutoEQ profiles loaded from the catalog or files.
    pub headphones: Vec<Headphone>,
    pub next_id: u64,
    /// every output seen here, by id, so a settings file can name the ones unplugged now.
    pub output_names: HashMap<String, String>,
    /// imported profiles of outputs not seen here yet.
    pub waiting: Vec<WaitingOutput>,
}

impl Default for EqState {
    fn default() -> Self {
        Self { enabled: false, output: OUTPUT_DEFAULT.to_string(), profiles: HashMap::new(), custom: Vec::new(), headphones: Vec::new(), next_id: 0, output_names: HashMap::new(), waiting: Vec::new() }
    }
}

/// an output from another computer, or from this one before it was set up again.
#[derive(Clone, PartialEq, Debug)]
pub struct WaitingOutput {
    pub id: String,
    pub name: String,
    /// where `id` came from, as [`crate::settings_transfer::Platform::id`].
    pub platform: String,
    pub profile: EqProfile,
}

impl WaitingOutput {
    pub(crate) fn is(&self, id: &str, name: &str) -> bool {
        self.id == id || !name.is_empty() && self.name == name
    }
}

/// the key for the system's default output.
pub const OUTPUT_DEFAULT: &str = "default";

/// Q for each graphic band when built as a peaking filter, about an octave wide.
const GRAPHIC_Q: f32 = 1.41;

impl EqState {
    /// the profile of the output being edited, created flat on first use.
    pub fn profile(&mut self) -> &mut EqProfile {
        let output = self.output.clone();
        if !self.profiles.contains_key(&output) {
            let flat = flat_profile(&mut self.next_id);
            self.profiles.insert(output.clone(), flat);
        }
        self.profiles.get_mut(&output).expect("just inserted")
    }

    /// the profile, or a flat one, without creating anything.
    pub fn profile_ref(&self) -> EqProfile {
        self.profiles.get(&self.output).cloned().unwrap_or_else(|| flat_profile(&mut 0))
    }

    pub fn new_filter(&mut self, freq: f32) -> EqFilter {
        self.next_id += 1;
        EqFilter { id: self.next_id, freq, gain: 0.0, q: 1.0 }
    }

    pub fn save_preset(&mut self, entry: CustomPreset) {
        let (name, mode) = (entry.name.clone(), entry.mode);
        let profile = self.profile();
        match mode {
            EqMode::Graphic => profile.preset = name.clone(),
            EqMode::Parametric => profile.parametric_preset = name.clone(),
        }
        self.custom.retain(|p| !(p.name == name && p.mode == mode));
        self.custom.push(entry);
    }

    /// remembers the names of the outputs here now, and gives one the imported profile waiting for it. true when
    /// something changed and wants saving.
    pub fn note_outputs(&mut self, listed: &[(String, String)]) -> bool {
        let mut changed = false;
        for (id, name) in listed {
            if self.output_names.get(id) != Some(name) {
                self.output_names.insert(id.clone(), name.clone());
                changed = true;
            }
            if !self.profiles.contains_key(id)
                && let Some(at) = self.waiting.iter().position(|w| w.is(id, name))
            {
                let found = self.waiting.remove(at);
                self.profiles.insert(id.clone(), found.profile);
                changed = true;
            }
        }
        changed
    }

    /// deletes a preset and clears it from every output that used it.
    pub fn delete_preset(&mut self, name: &str, mode: EqMode) {
        self.custom.retain(|p| !(p.name == name && p.mode == mode));
        for p in self.profiles.values_mut() {
            match mode {
                EqMode::Graphic if p.preset == name => p.preset.clear(),
                EqMode::Parametric if p.parametric_preset == name => p.parametric_preset.clear(),
                _ => {}
            }
        }
    }


    /// the saved profile for an output, or a flat one, without creating anything.
    pub fn profile_for(&self, output: &str) -> EqProfile {
        self.profiles.get(output).cloned().unwrap_or_else(|| flat_profile(&mut 0))
    }

    /// Keep the chosen filters with the settings, even if the catalog changes.
    pub fn select_headphone(&mut self, name: &str, sample: bool) {
        if !sample && !name.is_empty() && !self.headphones.iter().any(|h| h.name == name) {
            let Some((_, text)) = AUTOEQ.iter().find(|(model, _)| *model == name) else { return };
            let Ok(headphone) = parse_autoeq(name, text) else { return };
            self.headphones.push(headphone);
        }
        self.profile().headphone = name.to_string();
    }

    /// the headphone correction a profile names: a loaded AutoEQ profile, or in sample runs one of the samples.
    pub fn correction(&self, profile: &EqProfile, sample: bool) -> Option<Correction> {
        if profile.headphone.is_empty() {
            return None;
        }
        let loaded = self.headphones.iter().find(|h| h.name == profile.headphone).map(|h| h.correction.clone());
        loaded.or_else(|| sample.then(|| sample_headphones().into_iter().find(|h| h.name == profile.headphone).map(|h| h.correction)).flatten())
    }

    /// the settings for one output as the player's chain, or `None` when the equalizer is off.
    pub fn plan_for(&self, output: &str, sample: bool) -> Option<EqSettings> {
        if !self.enabled {
            return None;
        }
        let p = self.profile_for(output);
        let band = |shape: FilterShape, freq_hz: f32, gain_db: f32, q: f32| EqBand { shape, freq_hz, gain_db, q };
        let mut bands: Vec<EqBand> = match p.mode {
            EqMode::Graphic => BANDS.iter().zip(p.gains).map(|(f, g)| band(FilterShape::Peaking, *f, g, GRAPHIC_Q)).collect(),
            EqMode::Parametric => p.filters.iter().map(|f| band(FilterShape::Peaking, f.freq, f.gain, f.q)).collect(),
        };
        let mut preamp = p.preamp;
        match self.correction(&p, sample) {
            Some(Correction::Bands(g)) => bands.extend(BANDS.iter().zip(g).map(|(f, g)| band(FilterShape::Peaking, *f, g, GRAPHIC_Q))),
            Some(Correction::Filters { preamp: amount, filters: list }) => {
                preamp += amount;
                bands.extend(list.iter().map(|f| band(f.kind, f.freq, f.gain, f.q)));
            }
            None => {}
        }
        Some(EqSettings {
            preamp_db: preamp,
            bands,
            limiter: p.limiter,
            balance: p.balance / 100.0,
            mono: p.mono,
            crossfeed: p.crossfeed.then_some(p.crossfeed_amount / 100.0),
            compressor: p.compressor.then_some(p.compressor_preset),
            reverb: p.reverb.then_some(ReverbSettings { preset: p.reverb_preset, mix: p.reverb_mix / 100.0 }),
        })
    }

    /// the saved settings, read leniently: what's missing or broken falls back to the defaults.
    pub fn from_json_text(text: &str) -> Self {
        serde_json::from_str::<Value>(text).ok().map(|v| Self::from_json(&v)).unwrap_or_default()
    }

    pub fn to_json(&self) -> Value {
        let profiles: Map<String, Value> = self.profiles.iter().map(|(k, p)| (k.clone(), profile_json(p))).collect();
        json!({
            "enabled": self.enabled,
            "output": self.output,
            "profiles": profiles,
            "custom": self.custom.iter().map(preset_json).collect::<Vec<_>>(),
            "headphones": self.headphones.iter().map(headphone_json).collect::<Vec<_>>(),
            "next_id": self.next_id,
            "output_names": self.output_names,
            "waiting": self.waiting.iter().map(waiting_json).collect::<Vec<_>>(),
        })
    }

    pub fn from_json(v: &Value) -> Self {
        let mut state = Self { enabled: bool_at(v, "enabled", false), output: str_at(v, "output", OUTPUT_DEFAULT), next_id: v.get("next_id").and_then(Value::as_u64).unwrap_or(0), ..Default::default() };
        if let Some(obj) = v.get("profiles").and_then(Value::as_object) {
            for (k, p) in obj {
                if let Some(p) = profile_from(p) {
                    state.profiles.insert(k.clone(), p);
                }
            }
        }
        state.custom = v.get("custom").and_then(Value::as_array).map(|a| a.iter().filter_map(preset_from).collect()).unwrap_or_default();
        state.headphones = v.get("headphones").and_then(Value::as_array).map(|a| a.iter().filter_map(headphone_from).collect()).unwrap_or_default();
        state.output_names = v.get("output_names").and_then(Value::as_object).map(|names| names.iter().filter_map(|(id, name)| Some((id.clone(), name.as_str()?.to_string()))).collect()).unwrap_or_default();
        state.waiting = v.get("waiting").and_then(Value::as_array).map(|a| a.iter().filter_map(waiting_from).collect()).unwrap_or_default();
        // saved files from before the counter can already hold filter ids.
        let highest = state.profiles.values().chain(state.waiting.iter().map(|w| &w.profile)).flat_map(|p| p.filters.iter().map(|f| f.id)).max().unwrap_or(0);
        state.next_id = state.next_id.max(highest);
        state
    }
}

fn f32_at(v: &Value, key: &str, default: f32) -> f32 {
    v.get(key).and_then(Value::as_f64).map_or(default, |x| x as f32)
}

fn bool_at(v: &Value, key: &str, default: bool) -> bool {
    v.get(key).and_then(Value::as_bool).unwrap_or(default)
}

fn str_at(v: &Value, key: &str, default: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or(default).to_string()
}

fn gains_from(v: Option<&Value>) -> Option<[f32; 10]> {
    let list = v?.as_array()?;
    if list.len() != 10 {
        return None;
    }
    let mut out = [0.0; 10];
    for (i, x) in list.iter().enumerate() {
        out[i] = clamp_gain(x.as_f64()? as f32);
    }
    Some(out)
}

fn filter_json(f: &EqFilter) -> Value {
    json!({ "id": f.id, "freq": f.freq, "gain": f.gain, "q": f.q })
}

fn filter_from(v: &Value) -> Option<EqFilter> {
    Some(EqFilter { id: v.get("id")?.as_u64()?, freq: clamp_freq(v.get("freq")?.as_f64()? as f32), gain: clamp_gain(v.get("gain")?.as_f64()? as f32), q: (v.get("q")?.as_f64()? as f32).clamp(Q_MIN, Q_MAX) })
}

fn compressor_str(p: CompressorPreset) -> &'static str {
    match p {
        CompressorPreset::Light => "light",
        CompressorPreset::Medium => "medium",
        CompressorPreset::Night => "night",
    }
}

fn compressor_from(v: Option<&Value>) -> CompressorPreset {
    CompressorPreset::ALL.into_iter().find(|p| v.and_then(Value::as_str) == Some(compressor_str(*p))).unwrap_or(CompressorPreset::Light)
}

fn reverb_str(p: ReverbPreset) -> &'static str {
    match p {
        ReverbPreset::Room => "room",
        ReverbPreset::Hall => "hall",
        ReverbPreset::Plate => "plate",
    }
}

fn reverb_from(v: Option<&Value>) -> ReverbPreset {
    ReverbPreset::ALL.into_iter().find(|p| v.and_then(Value::as_str) == Some(reverb_str(*p))).unwrap_or(ReverbPreset::Plate)
}

fn mode_str(m: EqMode) -> &'static str {
    if m == EqMode::Parametric { "parametric" } else { "graphic" }
}

fn mode_from(v: Option<&Value>) -> EqMode {
    if v.and_then(Value::as_str) == Some("parametric") { EqMode::Parametric } else { EqMode::Graphic }
}

pub(crate) fn waiting_json(w: &WaitingOutput) -> Value {
    json!({ "id": w.id, "name": w.name, "platform": w.platform, "profile": profile_json(&w.profile) })
}

pub(crate) fn waiting_from(v: &Value) -> Option<WaitingOutput> {
    Some(WaitingOutput { id: v.get("id")?.as_str()?.to_string(), name: str_at(v, "name", ""), platform: str_at(v, "platform", ""), profile: profile_from(v.get("profile")?)? })
}

pub(crate) fn profile_json(p: &EqProfile) -> Value {
    json!({
        "mode": mode_str(p.mode),
        "preset": p.preset,
        "parametricPreset": p.parametric_preset,
        "gains": p.gains.to_vec(),
        "filters": p.filters.iter().map(filter_json).collect::<Vec<_>>(),
        "preamp": p.preamp,
        "limiter": p.limiter,
        "headphone": p.headphone,
        "balance": p.balance,
        "mono": p.mono,
        "crossfeed": p.crossfeed,
        "crossfeedAmount": p.crossfeed_amount,
        "compressor": p.compressor,
        "compressorPreset": compressor_str(p.compressor_preset),
        "reverb": p.reverb,
        "reverbPreset": reverb_str(p.reverb_preset),
        "reverbMix": p.reverb_mix,
    })
}

pub(crate) fn profile_from(v: &Value) -> Option<EqProfile> {
    let filters: Vec<EqFilter> = v.get("filters")?.as_array()?.iter().filter_map(filter_from).collect();
    Some(EqProfile {
        mode: mode_from(v.get("mode")),
        preset: str_at(v, "preset", ""),
        parametric_preset: str_at(v, "parametricPreset", ""),
        gains: gains_from(v.get("gains"))?,
        filters,
        preamp: clamp_gain(f32_at(v, "preamp", 0.0)),
        limiter: bool_at(v, "limiter", false),
        headphone: str_at(v, "headphone", ""),
        balance: f32_at(v, "balance", 0.0).clamp(-100.0, 100.0),
        mono: bool_at(v, "mono", false),
        crossfeed: bool_at(v, "crossfeed", false),
        crossfeed_amount: f32_at(v, "crossfeedAmount", 35.0).clamp(0.0, 100.0),
        compressor: bool_at(v, "compressor", false),
        compressor_preset: compressor_from(v.get("compressorPreset")),
        reverb: bool_at(v, "reverb", false),
        reverb_preset: reverb_from(v.get("reverbPreset")),
        reverb_mix: f32_at(v, "reverbMix", REVERB_MIX_DEFAULT).clamp(0.0, 100.0),
    })
}

pub(crate) fn preset_json(p: &CustomPreset) -> Value {
    json!({
        "name": p.name,
        "mode": mode_str(p.mode),
        "gains": p.gains.map(|g| g.to_vec()),
        "filters": p.filters.as_ref().map(|f| f.iter().map(filter_json).collect::<Vec<_>>()),
    })
}

pub(crate) fn preset_from(v: &Value) -> Option<CustomPreset> {
    Some(CustomPreset {
        name: v.get("name")?.as_str()?.to_string(),
        mode: mode_from(v.get("mode")),
        gains: gains_from(v.get("gains")),
        filters: v.get("filters").and_then(Value::as_array).map(|a| a.iter().filter_map(filter_from).collect()),
    })
}

fn kind_str(k: FilterShape) -> &'static str {
    match k {
        FilterShape::Peaking => "pk",
        FilterShape::LowShelf => "ls",
        FilterShape::HighShelf => "hs",
    }
}

pub(crate) fn headphone_json(h: &Headphone) -> Value {
    let filters = match &h.correction {
        Correction::Filters { filters, .. } => filters.iter().map(|f| json!({ "kind": kind_str(f.kind), "freq": f.freq, "gain": f.gain, "q": f.q })).collect::<Vec<_>>(),
        Correction::Bands(_) => Vec::new(),
    };
    let preamp = if let Correction::Filters { preamp, .. } = &h.correction { *preamp } else { 0.0 };
    json!({ "name": h.name, "group": h.group, "preamp": preamp, "filters": filters })
}

pub(crate) fn headphone_from(v: &Value) -> Option<Headphone> {
    let filters: Vec<CorrectionFilter> = v
        .get("filters")?
        .as_array()?
        .iter()
        .filter_map(|f| {
            let kind = match f.get("kind")?.as_str()? {
                "ls" => FilterShape::LowShelf,
                "hs" => FilterShape::HighShelf,
                _ => FilterShape::Peaking,
            };
            Some(CorrectionFilter { kind, freq: f32_at(f, "freq", 1000.0), gain: f32_at(f, "gain", 0.0), q: f32_at(f, "q", 1.0) })
        })
        .collect();
    Some(Headphone { name: v.get("name")?.as_str()?.to_string(), group: str_at(v, "group", LOADED_GROUP), correction: Correction::Filters { preamp: f32_at(v, "preamp", 0.0), filters } })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x_and_gain_axes_are_inverses() {
        assert!((freq_to_x(1000.0) - 0.5663).abs() < 0.001);
        assert!((x_to_freq(freq_to_x(440.0)) - 440.0).abs() < 0.01);
        assert_eq!(gain_to_y(12.0), 0.0);
        assert_eq!(gain_to_y(-12.0), 1.0);
        assert_eq!(y_to_gain(0.5), 0.0);
    }

    #[test]
    fn snapping_matches_the_reference() {
        assert_eq!(snap_freq(99.6), 100.0);
        assert_eq!(snap_freq(1234.0), 1230.0);
        assert_eq!(snap_gain(1.3), 1.5);
        assert_eq!(snap_gain(50.0), 12.0);
    }

    #[test]
    fn band_curve_passes_through_each_band_without_overshoot() {
        let gains = [0.0, 0.0, 12.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        let at = band_curve(&gains);
        assert!((at(freq_to_x(125.0)) - 12.0).abs() < 0.01);
        let curve = sample_bands(&gains);
        assert!(curve.iter().all(|(_, g)| *g <= 12.01 && *g >= -0.01), "curve overshoots");
    }

    #[test]
    fn peaking_gain_at_its_own_frequency_matches_the_setting() {
        let db = filter_db(FilterShape::Peaking, 1000.0, 6.0, 1.0, 1000.0);
        assert!((db - 6.0).abs() < 0.05, "{db}");
    }

    #[test]
    fn shelves_reach_their_gain_at_the_far_end() {
        let low = filter_db(FilterShape::LowShelf, 105.0, -3.0, 0.7, 20.0);
        assert!((low + 3.0).abs() < 0.3, "{low}");
        let high = filter_db(FilterShape::HighShelf, 10000.0, 4.0, 0.7, 19000.0);
        assert!((high - 4.0).abs() < 0.8, "{high}");
    }

    #[test]
    fn autoeq_file_parses() {
        let text = "Preamp: -6.4 dB\nFilter 1: ON LSC Fc 105 Hz Gain -1.5 dB Q 0.70\nFilter 2: ON PK Fc 1000 Hz Gain 2 dB Q 1.20\nFilter 3: OFF PK Fc 2000 Hz Gain 2 dB Q 1.20\nFilter 4: ON HSC Fc 10000 Hz Gain -2.9 dB Q 0.70\n";
        let h = parse_autoeq("HD 600", text).unwrap();
        let Correction::Filters { preamp, filters } = h.correction else { panic!("not filters") };
        assert_eq!(preamp, -6.4);
        assert_eq!(filters.len(), 3);
        assert_eq!(filters[0].kind, FilterShape::LowShelf);
        assert_eq!(filters[2], CorrectionFilter { kind: FilterShape::HighShelf, freq: 10000.0, gain: -2.9, q: 0.7 });
        assert_eq!(parse_autoeq("x", "nothing here"), Err(AutoEqError::NoFilters));
        assert_eq!(parse_autoeq("x", "Preamp: loud"), Err(AutoEqError::Preamp));
    }

    #[test]
    fn profile_name_from_path() {
        assert_eq!(headphone_name_from_path(std::path::Path::new("/tmp/HD 600 ParametricEQ.txt")), "HD 600");
    }

    #[test]
    fn autoeq_catalog_has_complete_filters() {
        assert!(autoeq_models().count() > 6000);
        for &(name, text) in AUTOEQ.iter() {
            let Correction::Filters { preamp, filters } = parse_autoeq(name, text).unwrap().correction else { panic!("{name}") };
            assert!(preamp.is_finite());
            assert_eq!(filters.len(), text.lines().count() - 1, "{name}");
            assert!(filters.iter().all(|f| f.freq.is_finite() && f.freq > 0.0 && f.gain.is_finite() && f.q.is_finite() && f.q > 0.0), "{name}");
        }
    }

    #[test]
    fn autoeq_selection_keeps_loaded_curves() {
        let name = "Sennheiser HD 600";
        let mut s = EqState::default();
        s.enabled = true;
        s.profile().mode = EqMode::Parametric;
        s.select_headphone(name, false);
        let mut s = EqState::from_json_text(&s.to_json().to_string());
        let plan = s.plan_for(OUTPUT_DEFAULT, false).unwrap();
        assert_eq!(plan.bands.len(), s.profile().filters.len() + 10);
        assert_eq!(plan.preamp_db, -6.3);
        assert_eq!(plan.bands[s.profile().filters.len()].freq_hz, 105.0);
        s.select_headphone("", false);
        assert!(s.profile().headphone.is_empty());
        let imported = parse_autoeq(name, "Filter 1: ON PK Fc 900 Hz Gain 1 dB Q 1").unwrap();
        s.headphones[0] = imported.clone();
        s.select_headphone(name, false);
        assert_eq!(s.headphones, vec![imported]);
    }

    #[test]
    fn plan_is_none_when_off_and_identity_when_flat() {
        let mut s = EqState::default();
        assert!(s.plan_for(OUTPUT_DEFAULT, false).is_none());
        s.enabled = true;
        let plan = s.plan_for(OUTPUT_DEFAULT, false).unwrap();
        assert!(plan.is_identity());
        s.profile().gains[3] = 4.0;
        s.profile().limiter = true;
        let plan = s.plan_for(OUTPUT_DEFAULT, false).unwrap();
        assert!(!plan.is_identity());
        assert_eq!(plan.bands.len(), 10);
        assert_eq!(plan.bands[3].gain_db, 4.0);
        s.profile().headphone = "Sennheiser HD 600".into();
        assert_eq!(s.plan_for(OUTPUT_DEFAULT, true).unwrap().bands.len(), 20, "a sample correction only in sample runs");
        assert_eq!(s.plan_for(OUTPUT_DEFAULT, false).unwrap().bands.len(), 10);

        // the effects are off on a new profile, and a remembered preset stays out of the chain while off.
        s.profiles.clear();
        s.profile().compressor_preset = CompressorPreset::Night;
        s.profile().reverb_preset = ReverbPreset::Hall;
        let plan = s.plan_for(OUTPUT_DEFAULT, false).unwrap();
        assert!(plan.compressor.is_none() && plan.reverb.is_none() && plan.is_identity());
        s.profile().compressor = true;
        s.profile().reverb = true;
        let plan = s.plan_for(OUTPUT_DEFAULT, false).unwrap();
        assert_eq!(plan.compressor, Some(CompressorPreset::Night));
        assert_eq!(plan.reverb, Some(ReverbSettings { preset: ReverbPreset::Hall, mix: 0.25 }));
        assert!(!plan.is_identity());
    }

    #[test]
    fn peak_level_adds_preamp_and_correction() {
        let mut p = flat_profile(&mut 0);
        p.gains[5] = 3.0;
        p.preamp = -1.0;
        assert!((peak_level(&p, None) - 2.0).abs() < 0.01);
        let bands = Correction::Bands([0.0, 0.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 0.0]);
        assert!((peak_level(&p, Some(&bands)) - 4.0).abs() < 0.02);
    }

    #[test]
    fn json_round_trip_keeps_everything() {
        let mut s = EqState::default();
        s.enabled = true;
        s.output = "speakers".to_string();
        s.profile().gains = [1.0; 10];
        s.profile().crossfeed = true;
        s.profile().crossfeed_amount = 20.0;
        s.profile().balance = -30.0;
        s.profile().compressor = true;
        s.profile().compressor_preset = CompressorPreset::Medium;
        s.profile().reverb = true;
        s.profile().reverb_preset = ReverbPreset::Plate;
        s.profile().reverb_mix = 60.0;
        s.custom.push(CustomPreset { name: "Mine".into(), mode: EqMode::Graphic, gains: Some([2.0; 10]), filters: None });
        s.headphones.push(parse_autoeq("IEM", "Preamp: -3 dB\nFilter 1: ON PK Fc 1000 Hz Gain 1 dB Q 1.0").unwrap());
        let back = EqState::from_json(&s.to_json());
        assert_eq!(back.enabled, true);
        assert_eq!(back.output, "speakers");
        assert_eq!(back.profiles["speakers"], s.profiles["speakers"]);
        assert_eq!(back.custom, s.custom);
        assert_eq!(back.headphones, s.headphones);
        assert_eq!(back.next_id, s.next_id);

        // a profile saved before the effects existed reads back with both off.
        let mut old = profile_json(&flat_profile(&mut 0));
        for key in ["compressor", "compressorPreset", "reverb", "reverbPreset", "reverbMix"] {
            old.as_object_mut().unwrap().remove(key);
        }
        assert_eq!(profile_from(&old), Some(flat_profile(&mut 0)));
    }

    #[test]
    fn deleting_a_preset_clears_it_everywhere() {
        let mut s = EqState::default();
        s.profile().preset = "Mine".to_string();
        s.custom.push(CustomPreset { name: "Mine".into(), mode: EqMode::Graphic, gains: Some([0.0; 10]), filters: None });
        s.delete_preset("Mine", EqMode::Graphic);
        assert!(s.custom.is_empty());
        assert_eq!(s.profiles[OUTPUT_DEFAULT].preset, "");
    }

    #[test]
    fn emptiest_freq_picks_the_widest_gap() {
        let filters = [EqFilter { id: 1, freq: 100.0, gain: 0.0, q: 1.0 }, EqFilter { id: 2, freq: 1000.0, gain: 0.0, q: 1.0 }, EqFilter { id: 3, freq: 8000.0, gain: 0.0, q: 1.0 }];
        let f = emptiest_freq(&filters);
        // the widest gap is 100 Hz to 1 kHz, and its log-scale midpoint is about 316 Hz.
        assert_eq!(f, 316.0);
    }
}
