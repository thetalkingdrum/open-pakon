//! Per-column flat field (TLB.dll FUN_1001f550 + the per-line pass; port of
//! `find_flat_field`, `flat_row_layout`, `load_flat_field`,
//! `apply_flat_field` in `tools/pakon_image.py`).
//!
//! The OEM corrects every scan line per column: `(raw - dark[c]) * gain[c]`,
//! `gain[c] = 64000 / ((bright[c] - dark[c]) - black drift)`, so every column
//! reads 64000 through the empty gate. Applied in the raw 16-bit domain,
//! keeping the ~300 black.

use std::path::{Path, PathBuf};

use ndarray::{Array2, Array3, Axis};
use rayon::prelude::*;
use serde::Deserialize;

use crate::RAW_BLACK;

/// The fields of a flat field (a sidecar's `flat` section, an archive's
/// `flatfield*.json`) the pipeline reads.
#[derive(Debug, Clone, Deserialize)]
pub struct FlatJson {
    pub line_px: usize,
    pub px0: usize,
    /// The dark pixels before the scan window, as recorded: 20 (scaled with the width) before
    /// 2026-12-28, more than the sensor has ([`optical_black`]).
    pub black_px: usize,
    pub dark: Vec<Vec<f64>>,
    pub bright: Vec<Vec<f64>>,
    #[serde(default)]
    pub film: Option<String>,
    #[serde(default)]
    pub duties: Option<Vec<f64>>,
    #[serde(default)]
    pub scan_duties: Option<Vec<f64>>,
    #[serde(default)]
    pub row_samples: Option<usize>,
    #[serde(default)]
    pub ir_lane: Option<bool>,
    /// The resolution base (4, 8 or 16).
    #[serde(default)]
    pub base: Option<u32>,
    /// The scanner's model, "F-135" or "F-135+" (scans made before 2026-12-24 have none).
    #[serde(default)]
    pub model: Option<String>,
}

impl FlatJson {
    pub fn read(path: impl AsRef<Path>) -> Result<FlatJson, String> {
        let path = path.as_ref();
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
    }
}

/// The raw's own flat field: the `flat` section of its sidecar.
fn own_flat(raw: &Path) -> Option<Result<FlatJson, String>> {
    let v = pakon_sidecar::get(raw, pakon_sidecar::Section::Flat)?;
    Some(serde_json::from_value(v).map_err(|e| format!("{}: flat: {e}", pakon_sidecar::path(raw).display())))
}

/// The flat field for a raw and where it came from: its own (the `flat`
/// section of `<raw>.json`), else `flatfield.json` / `flatfield-base8.json`
/// / `flatfield-base4.json` in the EEPROM archive, taken only if it covers
/// `width` columns (when given).
pub fn find_flat_field(raw: &Path, eeprom_dir: Option<&Path>, width: Option<usize>) -> Option<(PathBuf, FlatJson)> {
    match own_flat(raw) {
        Some(Ok(f)) => return Some((pakon_sidecar::path(raw), f)),
        Some(Err(e)) => eprintln!("flat field not used: {e}"),
        None => {}
    }
    let dir = eeprom_dir?;
    ["flatfield.json", "flatfield-base8.json", "flatfield-base4.json"].iter().map(|n| dir.join(n)).find_map(|p| {
        let f = FlatJson::read(&p).ok()?;
        width.is_none_or(|w| f.line_px.checked_sub(f.px0) == Some(w)).then_some((p, f))
    })
}

/// (row_samples, ir_lane) recorded in the raw's own flat field: the stride
/// alone is ambiguous (F-135 Base 8 + IR and F-135+ Base 16 are both 6000).
pub fn flat_row_layout(raw: &Path) -> Option<(usize, bool)> {
    let f = own_flat(raw)?.ok()?;
    Some((f.row_samples?, f.ir_lane.unwrap_or(true)))
}

/// Per scan column: dark level and gain, `(width, 3)` f32 each.
#[derive(Debug, Clone, PartialEq)]
pub struct Flat {
    pub dark: Array2<f32>,
    pub gain: Array2<f32>,
}

/// Mean of a short f64 slice (calibration tables).
fn mean(v: &[f64]) -> f64 {
    v.iter().sum::<f64>() / v.len() as f64
}

/// The most pixels at the start of a line of `width` scan pixels that no light reaches, as `TLB.dll`
/// `CalibrateLEDs` averages them: 6, or 3 at Base 4 (dual-tap).
fn optical_black(width: usize) -> usize {
    if width <= 1000 { 3 } else { 6 }
}

/// The flat field for scan columns `0..width`. A slide scan runs its LEDs
/// brighter than the calibration, so its gain is scaled by calibration duty
/// / scan duty per channel; other films keep the OEM behaviour. The black
/// drift is that of the optically black pixels, however many `ff` names.
pub fn load_flat_field(ff: &FlatJson, width: usize) -> Result<Flat, String> {
    flat_field(ff, width, ff.black_px.min(optical_black(width)))
}

/// [`load_flat_field`] with the black drift over the line's first `nb` pixels.
pub fn flat_field(ff: &FlatJson, width: usize, nb: usize) -> Result<Flat, String> {
    let (lp, px0) = (ff.line_px, ff.px0);
    if lp.checked_sub(px0) != Some(width) {
        return Err(format!("flat field covers {} columns, the scan has {width}", lp as i64 - px0 as i64));
    }
    if ff.dark.len() < 3 || ff.bright.len() < 3 || (0..3).any(|c| ff.dark[c].len() != lp || ff.bright[c].len() != lp) {
        return Err(format!("flat field tables are not 3 x {lp}"));
    }
    let mut scale = [1.0f64; 3];
    if ff.film.as_deref() == Some("slide") {
        if let (Some(cal), Some(scan)) = (&ff.duties, &ff.scan_duties) {
            if cal.len() >= 3 && scan.len() >= 3 && cal[..3].iter().chain(&scan[..3]).all(|&v| v > 0.0) {
                scale = std::array::from_fn(|c| cal[c] / scan[c]);
            }
        }
    }
    let mut dark = Array2::<f32>::zeros((width, 3));
    let mut gain = Array2::<f32>::zeros((width, 3));
    for c in 0..3 {
        let (d, b) = (&ff.dark[c], &ff.bright[c]);
        let drift = mean(&b[..nb]) - mean(&d[..nb]);
        for x in 0..width {
            let i = px0 + x;
            let den = (b[i] - d[i]) - drift;
            let g = if den > 0.0 { 64000.0 / den.max(1e-9) } else { 0.0 };
            let g = g.min(0x3FFFF as f64 / 65536.0) * scale[c];
            dark[(x, c)] = d[i] as f32;
            gain[(x, c)] = g as f32;
        }
    }
    Ok(Flat { dark, gain })
}

/// In place on (rows, width, 3): `black + (raw - dark) * gain`, clipped to
/// 0..65535, rounded (the same f32 steps as numpy).
pub fn apply_flat_field(rgb: &mut Array3<u16>, flat: &Flat) {
    rgb.axis_iter_mut(Axis(0)).into_par_iter().for_each(|mut row| {
        for ((px, c), v) in row.indexed_iter_mut() {
            let mut x = *v as f32;
            x -= flat.dark[(px, c)];
            x *= flat.gain[(px, c)];
            x += RAW_BLACK;
            x = x.clamp(0.0, 65535.0);
            *v = (x + 0.5) as u16;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A line like serial 17157's: 9 black pixels, then the ramp up to the light.
    fn line(width: usize, px0: usize, black_px: usize) -> FlatJson {
        let lp = width + px0;
        let bright = |p: usize| if p < 9 { 388.0 } else { (12000.0 + 1500.0 * (p - 9) as f64).min(60300.0) };
        serde_json::from_value(serde_json::json!({
            "line_px": lp, "px0": px0, "black_px": black_px,
            "dark": vec![vec![310.0; lp]; 3],
            "bright": vec![(0..lp).map(bright).collect::<Vec<_>>(); 3],
        }))
        .unwrap()
    }

    #[test]
    fn the_drift_is_the_black_pixels_not_the_ramp() {
        // drift 78 at every base, whether the file says 20 (before 2026-12-28), 6 or 3
        for (width, px0, recorded) in [(2000, 62, 20), (2000, 62, 6), (1500, 46, 15), (1500, 46, 6), (1000, 31, 10), (1000, 31, 3)] {
            let f = load_flat_field(&line(width, px0, recorded), width).unwrap();
            assert_eq!(f.gain[(width / 2, 0)], (64000.0f64 / (60300.0 - 310.0 - 78.0)) as f32, "{width} px, {recorded} recorded");
        }
        // over 20 pixels it takes in the ramp
        assert!(flat_field(&line(2000, 62, 20), 2000, 20).unwrap().gain[(1000, 0)] > 1.2);
    }

    #[test]
    fn the_open_gate_comes_out_level() {
        let ff = line(2000, 62, 20);
        let f = load_flat_field(&ff, 2000).unwrap();
        let mut gate = Array3::from_shape_fn((1, 2000, 3), |(_, x, c)| ff.bright[c][62 + x] as u16);
        apply_flat_field(&mut gate, &f);
        // 64000 over black, and what the black drifted by
        assert!(gate.iter().all(|&v| (64300..64500).contains(&v)));
    }
}
