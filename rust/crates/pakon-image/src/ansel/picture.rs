//! What the analyses look at: a frame shrunk to a small 12-bit RPD picture, and the strip's film base.

use ndarray::{s, Array3, ArrayView3, Axis};

use crate::colour::{self, Matrix};
use crate::stats;

/// The landscape analysis image of the retired Python pipeline ([`analysis_image`]).
pub const ANALYSIS_W: usize = 192;
pub const ANALYSIS_H: usize = 128;

/// Exact `stats::percentile` over a `[u32; 65536]` histogram of `u16` samples.
fn hist_percentile_u16(hist: &[u32; 65536], n: usize, pct: f64) -> f32 {
    if n == 0 {
        return f32::NAN;
    }
    let vi = (n - 1) as f64 * (pct / 100.0);
    let i = vi.floor() as usize;
    let g = vi - i as f64;
    let want_hi = (i + 1).min(n - 1);
    let (mut acc, mut lo, mut hi) = (0usize, 0f32, 0f32);
    let mut got_lo = false;
    for (val, &cnt) in hist.iter().enumerate() {
        if cnt == 0 {
            continue;
        }
        acc += cnt as usize;
        if !got_lo && acc > i {
            lo = val as f32;
            got_lo = true;
        }
        if acc > want_hi {
            hi = val as f32;
            break;
        }
    }
    let d = hi - lo;
    if g >= 0.5 { hi - d * (1.0 - g) as f32 } else { lo + d * g as f32 }
}

/// The strip's film base like TLB.dll's FN_bFindTmax: per channel the level
/// the brightest 0.1% of samples exceed, over the central 3/4 of the width,
/// on the clear film between the film's arrival (the first row below 90% of
/// the open gate) and the first frame. Raw 16-bit (R, G, B), or None when
/// that stretch is shorter than `min_mm`.
pub fn film_base(ribbon: ArrayView3<u16>, first_frame: usize, rows_per_mm: f64, margin_mm: f64, min_mm: f64) -> Option<[f64; 3]> {
    let w = ribbon.len_of(Axis(1));
    let (c0, c1) = (w / 8, w - w / 8);
    let ff = first_frame.min(ribbon.len_of(Axis(0)));
    if ff == 0 || c0 >= c1 {
        return None;
    }
    let mut row = vec![0f32; c1 - c0];
    let row_mean = |r: usize, buf: &mut [f32]| -> f32 {
        for (o, x) in buf.iter_mut().zip(c0..c1) {
            *o = ribbon[(r, x, 1)] as f32;
        }
        stats::pairwise_sum(buf) / buf.len() as f32
    };
    let k = ((2.0 * rows_per_mm) as usize).max(1).min(ff);
    let mut head = Vec::with_capacity(k);
    let mut gate = f32::NEG_INFINITY;
    for r in 0..k {
        let m = row_mean(r, &mut row);
        gate = gate.max(m);
        head.push(m);
    }
    let thr = (0.9 * gate as f64) as f32;
    let first = head.iter().position(|&v| v < thr).or_else(|| (k..ff).find(|&r| row_mean(r, &mut row) < thr))?;
    let m = (margin_mm * rows_per_mm) as i64;
    let (r0, r1) = (first as i64 + m, first_frame as i64 - m);
    if ((r1 - r0) as f64) < min_mm * rows_per_mm {
        return None;
    }
    let seg = ribbon.slice(s![r0 as usize..r1 as usize, c0..c1, ..]);
    let mut hists: [Box<[u32; 65536]>; 3] = std::array::from_fn(|_| Box::new([0u32; 65536]));
    let total = seg.len_of(Axis(0)) * seg.len_of(Axis(1));
    for row_view in seg.outer_iter() {
        if let Some(sl) = row_view.as_slice() {
            for px in sl.chunks_exact(3) {
                hists[0][px[0] as usize] += 1;
                hists[1][px[1] as usize] += 1;
                hists[2][px[2] as usize] += 1;
            }
        } else {
            for px in row_view.outer_iter() {
                hists[0][px[0] as usize] += 1;
                hists[1][px[1] as usize] += 1;
                hists[2][px[2] as usize] += 1;
            }
        }
    }
    Some(std::array::from_fn(|c| hist_percentile_u16(&hists[c], total, 99.9) as f64))
}

/// numpy's `np.rint` for f32 (round half to even).
fn rint(x: f32) -> f32 {
    x.round_ties_even()
}

/// A raw (R, G, B) film base -> 12-bit RPD, the frames' conversion.
pub fn film_base_rpd(base: [f64; 3], negmat: &Matrix, lut: &[f32]) -> [i64; 3] {
    let px = base.map(|v| rint(v as f32).clamp(0.0, 65535.0) as u16 as f32);
    colour::rpd(px, negmat, lut, false).map(|v| (v as f64).round_ties_even() as i64)
}

/// A frame crop (raw 16-bit RGB) -> the retired Python pipeline's analysis image: landscape,
/// area-averaged to ANALYSIS_H x ANALYSIS_W in raw space, then 12-bit RPD.
pub fn analysis_image(raw: ArrayView3<u16>, negmat: &Matrix, lut: &[f32]) -> Array3<i16> {
    analysis_image_sized(raw, negmat, lut, ANALYSIS_H, ANALYSIS_W)
}

/// Columns of TLB.dll's lo-res picture at every base (a scan line of 2000, 1500 or 1000 pixels).
pub const LORES_COLS: usize = 250;

/// A frame's strip crop (raw 16-bit RGB: rows along the film, as scanned) -> the picture TLB.dll hands PSI 3
/// (`PIAnselAddScene`): its lo-res buffer, 250 columns and as many rows as the frame gives (375 for a full
/// frame), the strip crop turned half round; then 12-bit RPD. Ansel lays its sample grid over the picture as
/// it comes, so the turn is part of the result. (TLB.dll's `AnselOrientation` setting, 270 unless changed,
/// keeps the buffer as it lies.) Area-averaged in raw space, centred; not before the frame's dust removal.
pub fn lores_image(raw: ArrayView3<u16>, negmat: &Matrix, lut: &[f32]) -> Array3<i16> {
    let (rh, rw, _) = raw.dim();
    let n = (rw / LORES_COLS).max(1);
    let (h, w) = (rh / n, rw / n);
    let (y0, x0) = ((rh - n * h) / 2, (rw - n * w) / 2);
    let area = (n * n) as u64;
    let mut small = Array3::<u16>::zeros((h, w, 3));
    let mut sums = vec![[0u64; 3]; w];
    for (i, mut out) in small.outer_iter_mut().enumerate() {
        sums.fill([0; 3]);
        let top = y0 + (h - 1 - i) * n;
        for row in raw.slice(s![top..top + n, x0..x0 + n * w, ..]).outer_iter() {
            for (x, px) in row.outer_iter().enumerate() {
                let acc = &mut sums[w - 1 - x / n];
                (0..3).for_each(|c| acc[c] += px[c] as u64);
            }
        }
        for (mut o, s) in out.outer_iter_mut().zip(&sums) {
            (0..3).for_each(|c| o[c] = (s[c] / area) as u16);
        }
    }
    colour::rpd_image(small.view(), negmat, lut).mapv(|v| rint(v) as i16)
}

/// PSI 2.4 KCDFS thumbnail geometry: the OEM's lo-res rect is 250 x 375 (portrait; landscape here).
/// 250/24 and 375/36 divide to 10 inside createAlgData, so it samples 92 % of the frame, against
/// 81 % with 128 x 192.
pub const KCDFS_H: usize = 250;
pub const KCDFS_W: usize = 375;

/// [`analysis_image`] at an explicit landscape size `h x w`.
pub fn analysis_image_sized(raw: ArrayView3<u16>, negmat: &Matrix, lut: &[f32], h: usize, w: usize) -> Array3<i16> {
    let (rh, rw, _) = raw.dim();
    let rotated = rh > rw;
    let (ah, aw) = if rotated { (rw, rh) } else { (rh, rw) };
    let (sy, sx) = (ah / h, aw / w);
    let (y0, x0) = ((ah - sy * h) / 2, (aw - sx * w) / 2);
    let count = (sy * sx) as f32;
    let mut small = Array3::<u16>::zeros((h, w, 3));

    // When `sy * sx <= 256`, the exact integer sum of up to 256 `u16`s is at most `256 * 65535 < 2^24`,
    // which `f32` represents exactly. Accumulating in contiguous row-major order of `raw` is therefore
    // bit-identical to `y`-then-`x` `f32` summation while avoiding 12 KB cache-strided reads.
    if sy > 0 && sx > 0 && sy * sx <= 256 {
        if let Some(sl) = raw.as_slice() {
            let mut sums = vec![[0u32; 3]; h * w];
            if rotated {
                // rot90: a[ay, ax, c] == raw[ax, rw - 1 - ay, c]
                // ay in y0..y0 + h*sy -> col = rw - 1 - ay; ax in x0..x0 + w*sx -> row = ax.
                let col_hi = rw - 1 - y0;
                for j in 0..w {
                    let row_start = x0 + j * sx;
                    for rr in row_start..row_start + sx {
                        let base = rr * rw * 3;
                        for i in 0..h {
                            let c_end = col_hi - i * sy;
                            let c_start = c_end + 1 - sy;
                            let acc = &mut sums[i * w + j];
                            let mut p = base + c_start * 3;
                            for _ in 0..sy {
                                acc[0] += sl[p] as u32;
                                acc[1] += sl[p + 1] as u32;
                                acc[2] += sl[p + 2] as u32;
                                p += 3;
                            }
                        }
                    }
                }
            } else {
                for i in 0..h {
                    let row_start = y0 + i * sy;
                    for rr in row_start..row_start + sy {
                        let base = rr * rw * 3;
                        for j in 0..w {
                            let c_start = x0 + j * sx;
                            let acc = &mut sums[i * w + j];
                            let mut p = base + c_start * 3;
                            for _ in 0..sx {
                                acc[0] += sl[p] as u32;
                                acc[1] += sl[p + 1] as u32;
                                acc[2] += sl[p + 2] as u32;
                                p += 3;
                            }
                        }
                    }
                }
            }
            let out_sl = small.as_slice_mut().expect("contiguous");
            for (dst, s) in out_sl.chunks_exact_mut(3).zip(&sums) {
                dst[0] = rint(s[0] as f32 / count).clamp(0.0, 65535.0) as u16;
                dst[1] = rint(s[1] as f32 / count).clamp(0.0, 65535.0) as u16;
                dst[2] = rint(s[2] as f32 / count).clamp(0.0, 65535.0) as u16;
            }
            return colour::rpd_image(small.view(), negmat, lut).mapv(|v| rint(v) as i16);
        }
    }

    // Fallback (strided view or large blocks > 256 px): fused 3-channel pass in exact `y`-then-`x` order.
    let a = if rotated {
        let mut v = raw;
        v.swap_axes(0, 1);
        v.invert_axis(Axis(0));
        v
    } else {
        raw
    };
    for i in 0..h {
        for j in 0..w {
            let mut s = [0.0f32; 3];
            for y in 0..sy {
                for x in 0..sx {
                    let (yy, xx) = (y0 + i * sy + y, x0 + j * sx + x);
                    s[0] += a[(yy, xx, 0)] as f32;
                    s[1] += a[(yy, xx, 1)] as f32;
                    s[2] += a[(yy, xx, 2)] as f32;
                }
            }
            for c in 0..3 {
                small[(i, j, c)] = rint(s[c] / count).clamp(0.0, 65535.0) as u16;
            }
        }
    }
    colour::rpd_image(small.view(), negmat, lut).mapv(|v| rint(v) as i16)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RPD = density: `1` on the diagonal.
    fn identity() -> Matrix {
        std::array::from_fn(|r| std::array::from_fn(|c| (r == c) as u8 as f32))
    }

    /// Each lo-res pixel is the mean of its block, half round from where the strip has it, at every base and
    /// for a half frame.
    #[test]
    fn lores_is_the_strip_turned_half_round() {
        let lut: Vec<f32> = (0..16384).map(|i| i as f32).collect();
        for (rows, cols, n) in [(3000usize, 2000usize, 8usize), (2250, 1500, 6), (1500, 1000, 4), (1504, 2000, 8), (192, 128, 1)] {
            let (h, w) = (rows / n, cols / n);
            // the block's number, which the samples in it lie evenly about
            let raw = Array3::from_shape_fn((rows, cols, 3), |(y, x, c)| {
                let even = if (y + x) % 2 == 0 && n > 1 { 40 } else if n > 1 { -40 } else { 0 };
                (300 + 4 * (100 + 5 * (y / n) + 3 * (x / n) + c) as i32 + even) as u16
            });
            let got = lores_image(raw.view(), &identity(), &lut);
            assert_eq!(got.dim(), (h, w, 3));
            for ((y, x, c), &v) in got.indexed_iter() {
                assert_eq!(v as usize, 100 + 5 * (h - 1 - y) + 3 * (w - 1 - x) + c, "{rows} x {cols}: ({y}, {x}, {c})");
            }
            // the same from a view that is not contiguous
            let mut wide = Array3::<u16>::zeros((rows, cols + 3, 3));
            wide.slice_mut(s![.., 2..cols + 2, ..]).assign(&raw);
            assert_eq!(lores_image(wide.slice(s![.., 2..cols + 2, ..]), &identity(), &lut), got);
        }
    }

    /// It is what KCDFS gets too (PSI 2.4 turns our upright thumbnail a quarter back itself), by TLB.dll's
    /// one lo-res picture.
    #[test]
    fn lores_is_the_kcdfs_thumbnail_a_quarter_round() {
        let lut = colour::c41_lut();
        let raw = Array3::from_shape_fn((3000, 2000, 3), |(y, x, c)| (300 + 4 * (200 + y / 8 * 7 + x / 8 * 11 + 90 * c)) as u16);
        let lores = lores_image(raw.view(), &identity(), &lut);
        let mut thumb = analysis_image_sized(raw.view(), &identity(), &lut, KCDFS_H, KCDFS_W);
        thumb.swap_axes(0, 1);
        thumb.invert_axis(Axis(0));
        assert_eq!(lores, thumb);
    }
}
