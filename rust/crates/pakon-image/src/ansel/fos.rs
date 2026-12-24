//! FOS (`SbaCalcFosResults`, `FUN_1028f570`): the roll's film base and grey axis. The axis is the line
//! in R, G, B along which the roll's textured, near-grey samples spread most (the first principal axis of
//! their covariance), given as GM and ILL over N.

use super::pcode::Pcode;
use super::sba::{Frame, SAMPLES};
use super::{ftol, opponent, opponent_f64};

/// A roll's grey axis. Colours in the opponent space are relative to the film's aim unless said.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fos {
    /// The roll's mean GM and ILL, absolute: where the axis is taken to lie when it is too steep to be
    /// one.
    pub centre: [i16; 2],
    /// The lowest film base of its frames (R, G, B).
    pub dmin: [i16; 3],
    /// GM and ILL along the axis: slope (per 10000) and value at N = 0.
    pub axis: [[i16; 2]; 2],
}

impl Fos {
    /// The axis as the DLL's words 9..=12.
    pub fn axis_words(&self) -> [i16; 4] {
        let [[a, b], [c, d]] = self.axis;
        [a, b, c, d]
    }
}

/// `aim`: the film's aim in R, G, B, `aim_opponent` in N, GM, ILL.
pub(super) fn solve(frames: &[Frame], aim: [i32; 3], aim_opponent: [i32; 3], pcode: &Pcode) -> Result<Fos, String> {
    let first = frames.first().ok_or("FOS without frames")?;
    let dmin = frames.iter().fold(first.work.dmin, |a, f| std::array::from_fn(|c| a[c].min(f.work.dmin[c])));
    let [_, gm, ill] = opponent(
        (dmin[0] as i32 - aim[0]) as i16 as i32,
        (dmin[1] as i32 - aim[1]) as i16 as i32,
        (dmin[2] as i32 - aim[2]) as i16 as i32,
    );
    let centre = centre(frames, [gm, ill], pcode)?;
    let mut fos = Fos {
        centre: std::array::from_fn(|c| (aim_opponent[1 + c] as i16).wrapping_add(centre[c] as i16)),
        dmin,
        axis: centre.map(|v| [0, v as i16]),
    };

    // Sums over the samples near the centre, products over 32, in the DLL's 32-bit integers.
    let near = pcode.param(0x19)?.pow(2);
    let least = pcode.param(0x25)?;
    let mut count = 0i32;
    let mut sum = [0i32; 3];
    let mut products = [0i32; 6]; // RR, GG, BB, RG, RB, GB
    for f in frames {
        let (mut n, mut s, mut p) = (0, [0i32; 3], [0i32; 6]);
        for i in (0..SAMPLES).filter(|&i| f.work.textured[i]) {
            let at = |c: usize, aim: i32| (f.samples.planes[c][i] as i32 - aim) as i16 as i32;
            let (gm, ill) = (at(4, aim_opponent[1]) - centre[0], at(5, aim_opponent[2]) - centre[1]);
            if gm * gm + ill * ill >= near {
                continue;
            }
            let [r, g, b] = [at(0, aim[0]), at(1, aim[1]), at(2, aim[2])];
            n += 1;
            s = [s[0] + r, s[1] + g, s[2] + b];
            for (p, v) in p.iter_mut().zip([r * r, g * g, b * b, g * r, b * r, b * g]) {
                *p = p.wrapping_add(v >> 5);
            }
        }
        if n >= least {
            count += n;
            sum = std::array::from_fn(|c| sum[c].wrapping_add(s[c]));
            products = std::array::from_fn(|c| products[c].wrapping_add(p[c]));
        }
    }
    if count == 0 {
        return Ok(fos);
    }

    let n = count as f64;
    let s = sum.map(f64::from);
    let scatter = |k: usize, a: usize, b: usize| products[k] as f64 * 32.0 - s[a] * s[b] / n;
    let [r, g, b] = principal_axis(
        [scatter(0, 0, 0), scatter(1, 1, 1), scatter(2, 2, 2)],
        [scatter(3, 0, 1), scatter(4, 2, 0), scatter(5, 2, 1)],
    )
    .ok_or("FOS found no grey axis")?;
    let [axis_n, axis_gm, axis_ill] = opponent_f64([r, g, b]);
    let [mean_n, mean_gm, mean_ill] = opponent_f64(s.map(|v| v / n));
    let k = 1.0 / axis_n;
    fos.axis = [
        [ftol(axis_gm * 10000.0) as i16, ftol(mean_gm - axis_gm * k * mean_n) as i16],
        [ftol(axis_ill * 10000.0) as i16, ftol(mean_ill - k * axis_ill * mean_n) as i16],
    ];
    Ok(fos)
}

/// The roll's middle colour, GM and ILL (`FUN_1028f250`): the mean over its frames, blended with the film
/// base's; the film base's alone when too few frames lie near it.
fn centre(frames: &[Frame], base: [i32; 2], pcode: &Pcode) -> Result<[i32; 2], String> {
    let near = pcode.param(0x1D)?.pow(2);
    let least_textured = pcode.param(0x14)?;
    let (mut n, mut sum) = (0, [0i32; 2]);
    for f in frames {
        let mean = f.work.mean();
        let (gm, ill) = (mean[0] - base[0], mean[1] - base[1]);
        if gm * gm + ill * ill < near {
            let m = f.work.textured_mean(least_textured).unwrap_or(mean);
            sum = [sum[0] + m[0], sum[1] + m[1]];
            n += 1;
        }
    }
    if n <= pcode.param(0x24)? {
        return Ok(base);
    }
    let share = [pcode.param(0x1B)?, pcode.param(0x1C)?];
    Ok(std::array::from_fn(|c| ((1000 - share[c]) * base[c] + share[c] * (sum[c] / n)) / 1000))
}

/// The unit eigenvector (R, G, B; R not negative) of the largest eigenvalue of a scatter matrix: `d` its
/// diagonal, `[rg, rb, gb]` the rest. The DLL solves for the smallest root of trace(S) I - S, so for the
/// cubic's closed form; None if that has no three real roots.
fn principal_axis([vr, vg, vb]: [f64; 3], [rg, rb, gb]: [f64; 3]) -> Option<[f64; 3]> {
    let (rg, rb, gb) = (-rg, -rb, -gb);
    let (a, b, c) = (vb + vg, vb + vr, vg + vr);
    let rg2 = rg * rg;
    let p = -(b + c + a);
    let q = c * a + b * a + b * c - rg2 - rb * rb - gb * gb;
    let m = (p * p - q * 3.0) * 0.1111111111111111;
    let cross = gb * rb * rg;
    let cube = p * p * p;
    let minors = a * gb * gb + b * rb * rb + c * rg * rg - b * c * a - (cross + cross);
    let r = (cube + cube - q * p * 9.0 + minors * 27.0) * 0.018518518518518517;
    let m3 = m * m * m;
    if m3 < r * r {
        return None;
    }
    let angle = (r / m3.sqrt()).acos() * 0.3333333333333333;
    let third = p * 0.3333333333333333;
    let scale = m.sqrt() * -2.0;
    let (cos, sin) = (angle.cos(), angle.sin());
    let half = cos * -0.5;
    let mut root = cos * scale - third;
    for other in [(half - sin * 0.8660254) * scale - third, (half - sin * -0.8660254) * scale - third] {
        if other < root {
            root = other;
        }
    }
    let (a, b) = (a - root, b - root);
    let k = 1.0 / (a * b - rg2);
    let r = (gb * rg - b * rb) * k;
    let g = (rb * rg - a * gb) * k;
    let unit = 1.0 / (r * r + g * g + 1.0).sqrt();
    let v = [r * unit, g * unit, unit];
    Some(if v[0] < 0.0 { v.map(|x| -x) } else { v })
}
