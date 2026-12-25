//! Colour engines: what turns a colour or B&W negative into the picture once the OEM data is there (the
//! unit's NegMatrix, the density LUT and an RPD profile). [`ColorEngine`](crate::ColorEngine) names one (it
//! is what the page sends); [`Engine`] is what it does. Slide film and the fallback (no EEPROM archive and no
//! generic matrix) do not go through an engine: they render the same whichever is chosen.
//!
//! An engine decides
//! - its RPD profile and that profile's table ([`Engine::rpd_profile`], [`Engine::rpd_table`]);
//! - whether it renders without the unit's archive ([`Engine::generic_neg_matrix`]);
//! - the scene balance of the roll ([`Engine::balance`]);
//! - the render of one frame ([`Engine::render`]);
//! - optionally, per-frame decisions the Adjust previews share with the export ([`Engine::field`],
//!   [`Engine::decisions_from`]), so a shrunk preview looks like the full-size frame.
//!
//! Everything else (decode, framing, crops, dust removal, turns, output files) is the same for every engine.

use ndarray::{Array3, ArrayView3};
use pakon_image::ansel::{fugc::Fugc, sba::FrameBalance};
use pakon_image::cmm::Cmm31;
use pakon_image::colour::{self, Adjust, Balance, Matrix, Tone};
use pakon_image::ebp::HqParams;
use pakon_image::output;

use crate::{Env, ExportRequest, Oem, Picture16Owned, Renderer};

mod psi24;
mod psi3;

pub(crate) use psi24::Psi24;
pub(crate) use psi3::Psi3;

/// A frame's 16-bit picture and its 8-bit rendering.
pub(crate) type Rendered = (Picture16Owned, Array3<u8>);

/// The roll's scene balance: per-frame RPD shifts and, for engines that have them, the roll's SCP LUTs.
#[derive(Default)]
pub(crate) struct SceneBalance {
    pub shifts: Option<Vec<[f32; 3]>>,
    /// PSI 3: each frame's film base and exposure level, for FUGC and the lens falloff.
    pub frames: Option<Vec<FrameBalance>>,
    pub scp_luts: Option<Box<[[u16; 4096]; 3]>>,
    /// Per-frame tone scales on the neutral after the shift (the OEM CNA stage).
    pub tones: Option<Vec<Box<[f32; 4096]>>>,
    /// Per-frame AutoTone aggressiveness with the tones (1 low: AST renders, 2 high: Citras).
    pub aggr: Option<Vec<u8>>,
}

pub(crate) trait Engine: Sync {
    /// The name the page shows.
    fn name(&self) -> &'static str;

    /// One line on what it does, for the page and the API.
    fn about(&self) -> &'static str;

    /// The RPD input profile's file name in `profiles/`.
    fn rpd_profile(&self) -> &'static str;

    /// That profile sampled to sRGB: a 52³ u8 table.
    fn rpd_table(&self) -> &'static [u8];

    /// Kodak's own 31³ CMM grid + output curve when the engine uses it for neutral renders (None: use `rpd_table`).
    fn rpd_cmm(&self) -> Option<&'static Cmm31> {
        None
    }

    /// The NegMatrix to use when there is no EEPROM archive; None: the engine needs the unit's archive.
    fn generic_neg_matrix(&self) -> Option<Matrix> {
        None
    }

    /// The OEM lens falloff the render adds after the scene balance, if the engine has one.
    fn falloff(&self, _env: &Env) -> Option<pakon_image::colour::Falloff> {
        None
    }

    /// The OEM curve the render puts between the scene balance and the lens falloff, if the engine has one.
    fn fugc(&self, _env: &Env) -> Option<Fugc> {
        None
    }

    /// The OEM noise reduction the render runs on the RPD picture first, if the engine has one; `iso`: the
    /// film's speed (0: not known).
    fn nra(&self, _env: &Env, _iso: u32) -> Option<pakon_image::nra::Nra> {
        None
    }

    /// Whether [`Engine::balance`] can run here (its OEM files are present and the OEM SBA is on).
    fn balance_on(&self, env: &Env) -> bool;

    /// The scene balance of `crops`, weighed against `roll` (the prescan's frames).
    fn balance(&self, env: &Env, req: &ExportRequest, crops: &[ArrayView3<u16>], oem: Option<&Oem>, roll: Option<&[ArrayView3<u16>]>) -> SceneBalance;

    /// Frame `i`'s negative `part` on the OEM path, with `decisions` (from [`Engine::decisions_from`]) in
    /// place of the frame's own when given.
    fn render(&self, r: &Renderer, o: &Oem, i: usize, part: ArrayView3<u16>, adj: Option<&Adjust>, decisions: Option<&HqParams>) -> Result<Rendered, String>;

    /// Whether renders of this film (`grey`: B&W) have per-frame decisions to share.
    fn has_decisions(&self, _grey: bool) -> bool {
        false
    }

    /// The field the decisions are made on: frame `i`'s `part` with `adj`. Only asked when
    /// [`Engine::has_decisions`].
    fn field(&self, _r: &Renderer, _o: &Oem, _i: usize, _part: ArrayView3<u16>, _adj: Option<&Adjust>) -> Option<Vec<Vec<f32>>> {
        None
    }

    /// The decisions of `base` (the field with no adjustment) moved by `adj`'s red / green / blue +
    /// brightness offsets, which is all `adj` holds.
    fn decisions_from(&self, _base: &[Vec<f32>], _adj: Option<&Adjust>) -> Option<HqParams> {
        None
    }
}

/// The table render: density, NegMatrix, the engine's stages in RPD ([`colour::Stages`]: noise reduction, the
/// roll's SCP LUTs, the scene balance, FUGC, lens falloff, tone), then the RPD profile's table (re-linked for saturation and tone).
pub(crate) fn render_table(r: &Renderer, o: &Oem, i: usize, part: ArrayView3<u16>, adj: Option<&Adjust>) -> Result<Rendered, String> {
    let t = match adj {
        Some(a) if a.saturation != 0 || a.tone != Tone::None => Some(r.table_for(&o.table, &r.profiles.join(r.engine.rpd_profile()), a)?),
        _ => None,
    };
    let bal = r.balance_of(i);
    let frame = r.frames.as_ref().and_then(|f| f.get(i));
    // FUGC lies on the film base as the render's own shift moves it.
    let curves = match (&r.fugc, frame, &bal) {
        (Some(k), Some(f), Some(b)) => Some(k.curves(f.dmin, crate::whole(&b.offset))),
        _ => None,
    };
    let stages = colour::Stages {
        nra: r.nra.as_ref(),
        scp_luts: r.scp_luts.as_deref(),
        bal: bal.as_ref(),
        fugc: curves.as_deref(),
        falloff: r.falloff.as_ref().filter(|l| frame.is_none_or(|f| l.runs_at(f.exposure))),
        tone: r.tone_of(i),
    };
    let keep_colour = adj.is_some_and(|a| a.tone != Tone::None);
    if let Some(cmm) = o.cmm {
        let delta = t.as_deref().map(|adj_t| (adj_t, &o.table));
        let (out16, out8) = colour::render_stages_cmm(part, &o.negmat, &o.lut, cmm, delta, &stages, adj, r.grey);
        return if r.grey && !keep_colour {
            let pos = Picture16Owned::Grey(colour::to_grey(out16.view()));
            let u8s = output::to_u8(&pos.picture());
            Ok((pos, u8s))
        } else {
            Ok((Picture16Owned::Rgb(out16), out8))
        };
    }
    let out = colour::render_stages(part, &o.negmat, &o.lut, t.as_deref().unwrap_or(&o.table), &stages, adj, r.grey);
    let pos = if r.grey && !keep_colour { Picture16Owned::Grey(colour::to_grey(out.view())) } else { Picture16Owned::Rgb(out) };
    let u8s = output::to_u8(&pos.picture());
    Ok((pos, u8s))
}

impl Renderer {
    /// Frame `i`'s tone scale and how to apply it.
    pub(crate) fn tone_of(&self, i: usize) -> Option<colour::ToneScale<'_>> {
        let t = &**self.tones.as_ref()?.get(i)?;
        if !self.citras {
            return Some(colour::ToneScale::Point(t));
        }
        // exportAutoTone: high aggressiveness takes PFD (Pakon's mode 2 enables it), low takes AST.
        let low = self.aggr.as_ref().and_then(|a| a.get(i)).is_some_and(|&a| a < 2);
        Some(if low {
            colour::ToneScale::Ast(t)
        } else if self.pfd {
            colour::ToneScale::Pfd(t)
        } else {
            colour::ToneScale::Citras(t)
        })
    }

    /// Frame `i`'s scene balance: the engine's per-frame shift, else the prescan's roll balance.
    pub(crate) fn balance_of(&self, i: usize) -> Option<Balance> {
        match &self.shifts {
            Some(s) => {
                let mut o = s[i];
                if let Some(c) = self.roll_colour.filter(|_| self.colour_locked.load(std::sync::atomic::Ordering::SeqCst)) {
                    let n = (o[0] + o[1] + o[2]) / 3.0;
                    o = [n + c[0], n + c[1], n + c[2]];
                }
                Some(Balance { gain: [1.0; 3], offset: o })
            }
            None => self.rpd_balance.map(|b| Balance { gain: b[0], offset: b[1] }),
        }
    }
}
