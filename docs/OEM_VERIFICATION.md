# OEM colour & ICE verification record

Technical record of how the native Rust ports of Kodak's PSI 3
(`PakonIMAu.dll`, `kodakcms.dll`), PSI 2.4 (`oem/psi24/PakonIMAu.dll`,
`kodakcms.dll`), and Applied Science Fiction's Digital ICE
(`DMLDICELib.dll`) were audited and verified against the original OEM
binaries.

For how the finished pipeline works today, see [IMAGING.md](IMAGING.md).
This document preserves **why** specific rules exist, every bug and DLL
quirk uncovered during verification, the proof for every skipped branch
in the audited OEM modules, the memory-checker baseline, and the exact
gaps that remain.

## Verification tiers

Each port was checked at four progressively stricter levels:

1. **Unit & regression tests** (`pakon-image`, `pakon-roll`,
   `psi24_real_decisions.rs`): boundary cases, fast/slow path agreement,
   synthetic edge cases, and pinned decisions on real OEM raws.
2. **Unicorn DLL parity** (`pakon-oem/tests/native.rs`,
   `pakon-oem/tests/dice_native.rs`): runs the ported Rust code side by
   side against the original 32-bit x86 DLL functions under Unicorn, at
   both Windows' 53-bit x87 precision (`fpu53`) and 64-bit extended
   precision.
3. **Host shadow-memory checking & never-run code audit**:
   - A shadow-memory checker on the Unicorn host (`pakon-oem`) flags
     every out-of-bounds read/write and every read of uninitialized
     memory inside the emulated DLL.
   - Coverage-guided line audits of the never-run blocks in seven
     decompiled `PakonIMAu.dll` files plus the shift combiner (requiring
     a shipped `.dpi`/`.su` key, `TLB.dll` caller disassembly, or
     line-level proof for every skipped branch).
4. **Real-DLL captures (Wine / Windows)** (`psi3_real.rs`, `psi24_ref.rs`,
   `kcdfs_real.rs`, `pakon-roll` export tests): drives the unmodified
   DLLs through their own public APIs (`PIBegin` → `PIAnselStartNewRoll`
   → `PIAnselAddScene` → `PIAnselEndRoll` → `PIAnselAnalyzeRoll` →
   `PIAnselColorSceneBalancePlanar` / `PIColorAdjustPlanar`, `PIKcdfs*`,
   `PIColorSceneBalanceColNegPlanar`, `SpCombineXforms` / `SpEvaluate`)
   and compares every intermediate and final output with zero tolerance
   (except the 5 approximate saturation/tone captures).

### The shared blind spot

The most important lesson of the audit: **Unicorn parity tests can agree
while both host and port are wrong.** Whenever `pakon-oem` skipped a DLL
wrapper or re-implemented multi-step orchestration in Rust (instead of
calling the DLL's top-level entry point), a mistake in our assumptions
appeared in both `pakon-oem` and `pakon-image`, so parity tests passed
cleanly.

Five real bugs fell into this category and were only exposed by combining
the shadow-memory checker, the never-run branch audit, and real-DLL
captures:

1. FOS parameter block truncation (`8878caa`)
2. Pass-1 fogged-column crop wrapper (`9851686`)
3. Round-1 / round-2 shift combination (`4fec004`, `f04b997`)
4. Finished-picture stage set & order — FUGC, falloff limits, NRA table
   selection, CNA input, PFD levels (`897831e`)
5. Round-2 starting film base from round-1 FOS (`c01fb2a`)

A separate host-only bug — KCDFS's `createAlgData` statistics buffer
allocated as `16` bytes instead of `0x70` — was caught earlier via a
43-frame synthetic parity roll (`f3bc9ab`) and moved-box KCDFS shift
mismatches (`fb4eb0d` on `psi24-fixes`), and later used as a calibration
check for the shadow-memory checker.

## Bugs and DLL quirks found

### PSI 3 (`PakonIMAu.dll` + `kodakcms.dll`)

Verified against 26 rolls captured under Wine: two real 36-frame rolls,
variants of them (some with painted fog or colour patches), and made
blank frames (104 of the 264 Premium frames). 80 of the Premium frames,
all altered or made, are rated low aggressiveness (324 Standard frames,
264 Premium frames, 6 full-size 3062×2000 exports, 208 sRGB pictures,
144 `ToneHelper` decision logs, and 12 slider captures): **0
differences** on all 12-bit RPD outputs, intermediate analyses, and
neutral or brightness/contrast/RGB-slider 8-bit sRGB outputs (7 exact
slider captures; the 5 saturation/B&W-tone captures are approximate by
design, mean error 0.24–0.69 levels, see below).

| Area | DLL address / source | Bug or quirk found | Effect & fix | Pinned by |
|---|---|---|---|---|
| FOS parameters | `0x1028f278` (in helper `0x1028f250`, called from `0x1028f86b` in `FUN_1028f570` / `SbaCalcFosResults`) | Host passed only an 8-byte struct where the DLL reads `+0x1c..=+0x24` for the full FOS parameter block. | Short PSI 3 rolls changed; fixed in host and port. | `far_frames_match_the_dll` |
| Pass-1 fogged-column crop | `FUN_10218110` / `FUN_102136c0` | `AnsSbaCapabilityImpl::analyzePass1` counts columns with `R > fpo[0] + fog + 100` (`1979`) in `>= ftol(rows * 0.9 + 0.5)` rows; if `0 < share <= 55%` and `>= 36` columns remain, drops that many columns from the right (if first fogged col is past middle) else left. Host skipped the wrapper. | Shifted fogged frames by >200 RPD codes. Ported `Fogged::cut`; host now runs `0x10218335..0x102183CB` and `0x102183DD..0x10218790` (skipping only result labeling `FUN_10213860`), passing `imp` at `[ebp-0x20]`, the `u32` at `0x106b5bd4` (`0`) at `[ebp-0x14]`, and `EAX = 0`. | `fogged_ends_match_the_dll`, `fogged_limits_match_the_dll` |
| Sample grid & SFS validation | `FUN_1028ceb0`, `FUN_102b7280` | Narrow pictures wrap cell reads into the next row and only fail if the last pixel is out of bounds; cell mean `> 32000` returns an error; SFS rejects malformed hue tables. | Matched row-wrap, error threshold, and `FUN_102b7280` validation in `sba.rs` and `sfs.rs`. | `native.rs` |
| Two-round shift combination | `FUN_10100260` (`0x10100492..0x101010AC`) | `SCPLut-*.dpi` sets `ntdChoice = 1` (`ANS_LUT_FIRST_PASS`) and `ctdChoice = 2` (`ANS_SECOND_PASS`). Density `N` comes from round 1 mapped through the SCP LUTs; colour `(GM, ILL)` comes from round 2; opponent transform uses `sqrt(2/3/6) * 100000`, half-away-from-zero rounding, 16-bit wrapping, and unified LUT block indexing. Also runs with SCP off (identity LUTs, moving shifts by ~1 code). | 262 of 265 real-roll frames were off (-43 to +11 RPD codes). Ported `scp::combine`; host runs the DLL instructions; unsupported choice values return `Err`. | `psi3_real`, `native.rs` |
| Round-2 film base | `sba.rs`, `pakon-oem/src/sba.rs` | After SCP LUTs, round 2 starts from round 1's FOS film base (mapped through the LUTs when `modifyDmin` is true), not the caller's original `dmin`. Both host and port had the same bug. | Moved shifts by 1–2 codes on rolls where FOS adjusted `dmin`. | `psi3_real` (incl. `dmin-kept`) |
| FUGC curve | `FUN_101fc370`, `0x10588eb8` | `NoShift_fugc-generic0225.lut` is used for every film (regardless of DX code) and is not identity: it darkens codes near the film base by up to 205 RPD codes. Lower film-base validity limit is `0.2 * aim` as **f64** (`0x10588eb8`), not f32 (f32 rejects exact `100/200/200`). | Added `ansel/fugc.rs` (`PAKON_OEM_FUGC=0` disables). | `psi3_real`, `fugc::tests` |
| Lens falloff limits | `0x102aebd0` | Falloff runs only when round-1 exposure level `0.5 * div_round((N - aim_N) * 1190, 170000)` is in `-0.5..=7.0`. Previously assumed always `0.0`. | Extreme over/underexposed frames lost spurious falloff correction. | `psi3_real`, `colour::tests` |
| Noise reduction (NRA) | `noiseTable.map` | Noise table is selected by film ISO (`0100`, `0200`, `0400`, `0800`), and border pixels mirror without repeating the edge pixel. | Matched ISO selection and mirror boundary. | `psi3_real`, `psi3_exports_match_the_real_dll` |
| CNA input picture | `PakonIMAu.dll` Premium path | Finished-picture order is NRA → SCP LUTs → shift (SBA + flesh) → FUGC → lens falloff → AutoTone. CNA receives FUGC (**red's curve on all 3 channels**) + lens falloff (read 1 px further out), **without NRA**. | Previously 40–44 RPD codes off on Premium CNA inputs. | `psi3_real`, `psi3_exports_match_the_real_dll` |
| Skin exposure cutoff | `exposureLimit = -4.0` | DLL detects skin on frames below exposure level `-4.0` but suppresses its shift. | Prevented false skin shifts on severely underexposed frames. | `psi3_real` (`dark-skin`, `dark-skin2`) |
| Blank frames & `ToneHelper` rounding | `FUN_101db890` (`AllOnTree1`), `FUN_101db020`, `FUN_10278df0`, `FUN_10278730` | Blank frames (`stddev < 1.0`) still walk `AllOnTree1`; with zero edge pixels, `0/0` NaN fails `<` checks so aggressiveness ends **high** (`stddev == 1.0` is high too). The 6 tree measures must round and sum in the DLL's exact 32-bit float order. | Old arithmetic differed on 89 of 144 frames; now bit-exact on all 6 measures across all 144 frames in `tree.txt`. | `psi3_real`, `contrast::tests` |
| PFD pyramid & blur | `FUN_100aa3c0` | DLL resizes the level count on a dropped copy, so PFD always runs 8 levels regardless of image size. Blur uses integer `/16384` arithmetic and `B - R` chroma sign (affects rounding by ~1 code). Parity requires 53-bit x87 (`int(5 * 1.4)` differs at 64-bit). | 184/184 PFD frames (+ 2 full-size 3062×2000 PFD exports) bit-exact in 12-bit RPD (264/264 Premium frames total including AST). | `psi3_real`, `pakon-oem --lib pfd` |
| RPD → sRGB CMM | `PIColorAdjustPlanar` (`0x10013bc0`), `kodakcms.dll` | PSI 3 ships the exact same `kodakcms.dll` as PSI 2.4 (`SHA-1 00a7f62445eb193e26a8121450536874a8cc7cfd`) and combines 4 profiles (`rpd.pf → unity.pf → unity.pf → srgb.pf`) into one 31³ grid + 4096-entry curve. Replacing LittleCMS's 52³ table eliminated mean errors of 1–3 levels (up to ~42 levels on single saturated colours). | Embedded `psi3_cmm31.u16` + `psi3_cmm31_curve.u16` in `cmm.rs`. `eval_u8` is bit-exact (0 / 8,699,904 diffs on real frames, 0 / 843,648 on grid); `eval_f32` gives smooth 16-bit TIFFs (~0.26 u8 brighter in shadows). | `psi3_real`, `cmm::tests`, `psi3_production_path_uses_kodak_cmm` |
| User sliders (8-bit) & saturation/tone | `PIColorAdjustPlanar` (`0x10013bc0`) | Brightness, contrast, and RGB offsets use truncating integer arithmetic (`rpd_user_i32`; see next row for one DLL clipping bug not copied). Saturation/B&W tone keep Kodak's CMM via `cmm(p) + (adjusted_table(p) - base_table(p))` (0.24–0.69 MAE across the 5 saturation/tone captures, eliminating the colour-engine jump). | 0 diffs on all 7 neutral/brightness/contrast/RGB slider captures in `tools/sliders`; 5 saturation/tone captures within test limits. | `psi3_sliders_match_the_real_dll`, `rpd_user_i32_matches_dll_integer_rules` |
| Kodak bug, not copied: contrast clipping | `0x10014910..0x10014937` | With contrast non-zero and 1–2 channels at 0 net offset (brightness included), the DLL's clipping loop stops advancing at the first in-range value, so later codes above 4095 stay unclipped. | **Intentional divergence:** we always clamp to `0..=4095`. Only reachable from RPD `3975` at contrast `+100`, or `3248` at the `+1000` end; our real pictures reach `2809`. | `rpd_user_i32_matches_dll_integer_rules` |

### PSI 2.4 (`oem/psi24/PakonIMAu.dll` + `kodakcms.dll`)

> **Branch note:** KCDFS balance, its real-DLL captures, and the
> `createAlgData` `0x70`-byte buffer fix (`f3bc9ab`) are part of the
> native-ports stack. The exact 31³ CMM + EBP rounding fixes live in
> `psi24-exact-cmm` (PR #165), and the always-zeroed heap tails, KCDFS
> heap rewind, measure-inset EBP, preview cache epoch, and parallel float
> noise filter live in `psi24-fixes` (PR #164); both are merged into
> `native-complete`.

| Area | DLL address / source | Bug or quirk found | Effect & fix | Pinned by |
|---|---|---|---|---|
| KCDFS thumbnails & `dmin` | `0x10001800` (`0x100018ae..0x100018d2`, calling `FUN_10001940` at `0x100018eb`), `G_MINDMIN` (`0x1030bef0`) | `createAlgData` expects portrait thumbnails (short edge = stride) and rotates them itself. Round 2 (`0x100018ae..0x100018d2`) maps the **caller's** `dmin` through the SCP LUTs (unlike PSI 3). Proved `PIBegin`'s `G_MINDMIN` only feeds a local stack `stats` struct in `FUN_10001940` that is never read again, so `[0, 0, 0]` is exact. | 0 diffs on SCP LUTs and frame shifts across two Windows DLL captures: 25-frame roll (19 queried frames) + 4-frame `1.look` strip. | `kcdfs_real`, `kcdfs_matches_the_real_dll_on_1_look`, `native.rs` |
| KCDFS host stats buffer & heap reuse (`f3bc9ab`, `psi24-fixes`) | `createAlgData` (`pakon-oem/src/kcdfs.rs`, `emu.rs`) | `createAlgData` writes `0x70` bytes to a buffer originally allocated as `16` bytes, corrupting adjacent bump-heap memory so frames outside the roll's prepared slots (moved boxes) got wrong KCDFS shifts; bump heap was never rewound between batches, exhausting 256 MB around ~450 frames. | Allocated full `0x70` bytes (`f3bc9ab`, and `fb4eb0d` on `psi24-fixes`); `psi24-fixes` also zeroes every block tail and rewinds to `heap_mark` between stages/chunks (`3ae27d0`). Since `f3bc9ab` the app balances in Rust, so on native branches this affects the test host only. | `a_frame_balances_the_same_outside_the_roll`, `balance_roll_handles_large_roll_without_heap_exhaustion` |
| Measure-inset EBP & colour-lock cache (`psi24-fixes`) | `pakon-roll` (`engine/psi24.rs`, `lib.rs`) | Full-res exports computed EBP decisions over the whole frame while previews used `measure_inset`; in-flight preview computations could repopulate caches after `set_colour_lock` cleared them. | Exports respect `measure_inset`; epoch counter rejects stale inserts; parallelized float noise filter. | `psi24_full_res_render_respects_measure_inset`, `cached_epoch_rejects_stale_insert_after_epoch_bump` |
| Kodak 31³ CMM (`psi24-exact-cmm`) | `kodakcms.dll` (`0x10013950`, `0x1001a930`) | Replaced 2.5 MB of 65³ sampled tables (which straddled the `R = 0` gamut cliff by up to 26 levels) with Kodak's actual 31³ grid (`cmm31.u16`) + 4096-entry curve (`cmm31_curve.u16`, 187 KB total) and exact integer evaluator. | 0 diffs on `s0` (pre-EBP) across all 19 real frames with stage dumps; CMM pass sped up 58 ms → 17 ms. | `psi24_ref`, `film_frames_match_the_real_dll`, `examples/psi24_tables.rs` |
| EBP exact rounding & edge quirks (`psi24-exact-cmm`) | `0x10175a56` (Gamma), `0x10170fed` (Noise Filter) | Four small differences in 8-bit EBP: (1) Gamma chroma uses rounded thirds and floors its product with gain (`0x10175a56`); (2) Noise Filter `nv` sums over all edge-replicated pixels, not only the interior; (3) DLL rounds with `+0.50000000001` (deciding exact halves like `127.5 → 128`); (4) Noise Filter last row reads the row above from column 0 (`0x10170fed`), and first column of the 5-tap blur weighs `12:3:1`. | All 29 captured real-DLL frames (roll 1, rolls A & B, and 6 low-noise frames, 3 of them exercising `m = 2` chroma smoothing) are bit-exact sample for sample. | `psi24_ref`, `ebp::tests` |

### Digital ICE (`DMLDICELib.dll`)

| Area | DLL address / source | Bug or quirk found | Effect & fix | Pinned by |
|---|---|---|---|---|
| Core defect detection & rebuild | `DMLDICEBegin` / `DMLDICEProcess` (`FUN_10001550`) | Two internal rebuild paths (`width <= 1999` vs `>= 2000`, capping neighbour weight at `1.0` vs `0.99`) and two leak-sampling strides (`< 1M` vs `>= 1M` pixels). Negative indexes read before the lift table, inside DICE's `0xc38d0`-byte heap block (~801 KB), which Windows allocates zeroed from `VirtualAlloc` (`_ => 0.0` in `dice.rs`). | 0 diffs across all 4 planes on 64 randomized dusty scans at each x87 precision (128 total), plus 20 degenerate IR edge cases at 53-bit only. | `pakon-oem/tests/dice_native.rs` |
| Base F-135 red-in-IR crosstalk | `TLB.dll` (`IrCrossTalkFactor`) | Base F-135 infrared reads 6.2–11.0% brighter in the brightest eighth of red than in the darkest; DICE measures a 4.0–4.2% red-to-IR leak (above its 3.5% cutoff), jumps to the 14% threshold, and leaves dust/hairs behind. `TLB.dll` subtracts `R / 10` before DICE on the base F-135 only (would harm F-135+). **Difference from OEM:** `TLB.dll` applies this to every film type on the base F-135; our pipeline applies it to colour negatives only (see [SLIDE_ICE.md](SLIDE_ICE.md)). | Added `ice::take_out_red` for base F-135 colour negatives (`PAKON_OEM_IR_CROSSTALK=0` disables). | `ice.rs`, `pakon-roll` tests |

## End-to-end check against TLX (F-135+ 17157)

One C-41 roll (DX 95/7, 39 pictures) was scanned in TLX (PSI 3 Standard) in
a Windows VM and saved as linear raw without ICE, linear raw with ICE, 12-bit
RPD, and TIFF. The same roll was scanned with `open-pakon` on the same
scanner. The scans are not in the repo.

> **This VM has the community no-falloff mod, and it reached TLX.** Set
> `PAKON_OEM_FALLOFF=0` when comparing with this roll (with falloff on, the
> mean error of the thumbnail check below goes from 2.8 to 10.9 levels).
> Factory PSI 3 applies falloff, so our default stays on. The "no noise
> reduction" setting in the PSI 3 UI did not reach TLX: NRA was active.

**Found and fixed**

| Stage | What was wrong | Before | After |
|---|---|---|---|
| Flat field | 20 "black" pixels instead of `CalibrateLEDs`' 6 (3 dual-tap; `0x10020dc0`) | our linear / TLX linear, R/G/B: 1.218 / 1.202 / 1.200; first 112 columns against the centre +4.8% | 1.007 / 1.009 / 1.015; −0.1% |
| Density LUT | fraction not cut to u16 | 85.53% of 702,000,000 RPD samples exact, +0.143 codes on average | 99.99% exact, +0.00002 (every sample more than 1 off is on the ICE seam, x 1498–1502) |
| Analysis image | 192 × 128 landscape instead of the 250 × 375 portrait lo-res picture | TLX's own linear raws through our colour path against its TIFFs: mean 6.70 levels, median frame 4.90 | mean 2.75, median 1.71 |
| Film base | measured on the clear leader instead of over six frame pitches of the lo-res picture (`FN_bFindTmax`, `0x10005ae0`) | 589/895/1132; TLX's linear raws through our colour path: mean 2.93 levels, median frame 2.45 | 648/930/1177; mean 1.85, median 1.10 |
| Lo-res weights | 8 × 8 pixels averaged evenly instead of with `TLB.dll`'s weights (`0x10066160`), in the analysis image and the film base | as above: 648/930/1177; mean 1.85, median 1.10 | 645/929/1172; mean 1.32, median 0.70; the picture equals a sum with the DLL's own table on all 2,812,500 samples checked |

The analysis-image row was measured without a film base, the film-base row
with the first three fixes in. These means were taken with the lo-res picture
starting at the frame's first row; the next paragraph has the right start. The linear ratios are the median over 35
frames that could be lined up between the two scans (correlation above 0.97).

**The colour path gives TLX's pictures** (2026-12-29). TLX's lo-res blocks start
one row before each exported frame. Done that way (that row is not in the
export, so the frame's first row stands in for it), with the film base read
from TLX's own strip (644/935/1171), our code turns TLX's linear raws into its
TIFFs with 31,836 of 702,000,000 samples different (99.995% the same), all 39
frames, mean difference 0.00005 levels, largest 28. The lo-res pictures come
from the raws without ICE through `picture::lores_image`, the pixels from the
raws with ICE. So density, noise reduction, balance, flesh tones, FUGC and
profile are confirmed for this roll: colour negative, PSI 3 Standard, Base 16,
falloff off. Other starts, mean over the 39 frames:

| Rows from the frame's start | −4 | −2 | **−1** | 0 | 1 | 2 | 3 | 4 | 5 | 6 | 7 |
|---|---|---|---|---|---|---|---|---|---|---|---|
| Mean difference, levels | 1.71 | 1.46 | **0.00** | 1.42 | 2.06 | 1.80 | 1.97 | 1.53 | 2.99 | 2.70 | 2.64 |

The largest jumps are frames where the flesh correction switches on or off (2A,
3A, 5A, 27A), but the balance also moves by 3–7 RPD without it. A new scan puts
the blocks somewhere else on the film, so two scans of one roll should differ by
about this much even in TLX [INF] (there is only one TLX scan). Disassembly of PSI 3 `TLB.dll` (`3.1.0.28`, identical
in PSI 2.4 `1.2.0.17`) explains the `−1`: `0x1002f8ab` sets `bReset`
(`0xd0(%esp)`) to `1` once per pass, before the line loop, and clears it to `0` after the
first open-gate line (`0x100303bc`), never resetting it when `DetectFilm_G`
fires (`0x10030447..0x1003048d`). Inside `FUN_100246d0`, the 8-line block
counter `0x100831a4` (`0x100258dc..0x100258fb`) keeps decrementing on every
open-gate line while `bStore == 0` suppresses the lo-res pointer advance
(`0x10025a64`). When `DetectFilm_G` fires on scan line `K`, hi-res storage
begins at line `K` (`0x1003060f..0x1003064b`), so every frame on the strip
shares one arbitrary per-scan phase (`-(K mod 8)` for `0..6`, `+1` for `7`)
determined by how many open-gate lines elapsed before film entered the gate —
which happened to be `−1` (`K mod 8 == 1`) on this TLX scan.
`picture::lores_image` therefore stays at offset `0`.

**Why `27A` flips** (2026-12-29). The flesh correction is dropped when the skin
found covers less than `fleshCountThresh`, 0.625% of the picture, and `27A` sits
on that limit. The limit on the skin probability comes from the first valley of
a flat, noisy histogram, so it jumps between 44 and 100: at 60 or less the skin
passes, at 72 or more it does not, and at 68 it can go either way. The face is
mostly too bright to count; what is found is the hat's lining, the edge of the
hair and the gloves. Our flesh code on each scan's lo-res pictures, all 39
frames started −8 to +8 rows from TLX's crop:

| Data | Starts of 17 with a shift | Shift when on, RPD | At TLX's crop |
|---|---|---|---|
| TLX's linear raws | 7 | −30 .. −48 | −40 (its start, `−1`) |
| Scan 1 | 6 | −34 .. −46 | 0 |
| Scan 2 | 6 | −28 .. −40 | 0 |
| Rescan | 3 | −35 .. −48 | 0 |

One row is enough to flip it, in TLX's data as in ours, so this is the OEM
method's own instability and not a fault in the port. It is most of the frame's
error: block-aligned, the rescan's `27A` is `10.63` levels from TLX with flesh on
and `3.42` with it off on both sides. Auto-framed on Scan 2 the shift comes on
(−42) and the error is `5.5`, against `11.5` at TLX's crop. The code stays as it
is; a mean over several starts would repeat better but is not what TLX does.

**Why `5A` jumps on Scan 1, and `3A` on Scans 1 and 2** (2026-12-29). The same flesh
limit, but on `5A` it hangs on almost no data. The histogram counts only the edges
inside skin-like areas, and `5A` has 0 to 10 such pixels, depending on the start
row (TLX's data and Scan 1). At TLX's crop Scan 1 has two, which puts the limit at 28: parts of the face,
an elbow and a strip of brown window frame pass, 1.41% of the picture, for a shift
of +120 RPD. TLX (start `−1`) has none, so nothing counts as skin and there is no
shift. `3A` has enough skin at a limit near 36 (about 3%) and too little at 72
(0.28%, TLX's own start). Starts and code as for `27A`:

| Data | `5A`: starts of 17 with a shift | Shift when on, RPD | At TLX's crop | `3A`: starts of 17 with a shift | Shift when on, RPD | At TLX's crop |
|---|---|---|---|---|---|---|
| TLX's linear raws | 4 | +109 .. +128 | 0 (its start, `−1`) | 10 | +40 .. +98 | 0 (its start, `−1`) |
| Scan 1 | 7 | +92 .. +126 | +120 | 13 | +86 .. +93 | +92 |
| Scan 2 | 3 | +115 .. +125 | 0 | 17 | +31 .. +95 | +93 |
| Rescan | 2 | +118 .. +126 | 0 | 9 | +27 .. +96 | 0 |

- The shift is nearly all of the error. Scan 1 at TLX's crop, difference from TLX in 8-bit
  levels (8 × 8 averages): `5A` 15.4 with flesh on and 1.3 with it off, `3A` 12.9
  and 1.2. `5A` averages 66 levels with the shift, against 50 in TLX.
- Auto-framed on Scan 1 `5A` gets no shift and is 2.3 levels off. `3A` still gets
  one (12.9).
- TLX's own data flips on both frames, so this too is the OEM method and not a
  fault in the port. Flesh stays on: without it `10A` goes from 2.4 levels off to
  22.0, `9A` from 2.0 to 16.3 and `30A` from 1.5 to 17.3 on the same scan.

**Against upstream `main`** (`jorshhh/open-pakon` at `a18e6f5`, which has none
of the native ports or the fixes above). Difference from TLX's TIFFs in 8-bit
levels, falloff off on both sides, mean / median frame / worst frame:

| Input | Upstream `main` | This branch |
|---|---|---|
| TLX's linear raws, frames 1A–36A (lo-res from the frame's first row) | 7.92 / 7.49 / 25.78 | 1.21 / 0.66 / 10.05 |
| TLX's linear raws, all 39 frames (the same) | 10.08 / 7.49 / 69.00 | 1.32 / 0.70 / 10.05 |
| Our own scan, 8 × 8 averages | 9.74 / 8.69 / 26.75 (34 frames) | 8.59 / 7.20 / 27.13 (35 frames) |

`main` finds no film base on our scan of this roll, so it ran without one;
given 589/895/1132 by hand, frames 1A–36A come to 7.75 / 6.98 / 18.10. Its
worst frames are on the leader (00A: 69, 0A: about 31). The gain on our own
scan is small, at least partly because of the feed direction (below). `main`'s library
functions were called from a small test program, not through the app. This is
one roll on one scanner at Base 16, and it does not test framing, ICE or the
default falloff.

**Same-end rescans agree with TLX to about scan-to-scan level** (2026-12-29).
Both were made and evaluated with the old dark table (IR current 1, no
`min → 300` shift), so they do not test the change to it described below; the
rescan that does follows the table. The earlier
`open-pakon` scan above was fed from the opposite end than TLX (which flipped
Ansel's lo-res orientation relative to the strip and mirrored film-in-gate
shading, leaving `8.59` levels on 8 × 8 averages and a `222`-count red tilt on
`0A`). Rescanning the exact same roll twice on the same F-135+ (`17157`) fed
from TLX's end (leader `XA / 00A / 0A / 1A` first), 6 minutes apart sharing one
calibration, brings the end-to-end difference close to that between the two
scans (`PAKON_OEM_FALLOFF=0`, PSI 3 Standard, Base 16, `native-complete`
`9ba1429` flat-field + smear ramp):

- **Linear agreement & start-of-scan transient:** All 39 frames align at
  `dc = 0` (`rev_c` orientation, `ncc = 0.973..0.9997` on `XA, 1A..36A`). The
  `XA → 00A → 0A → 1A → 4A` start-of-scan transient mostly cancels: `G` stays
  within about ±4 of 16383 counts (mean `+0.33` on `1A..36A`) except on `XA`
  (`+7.2` in Scan 1), while Scan 1's `R` still runs `−4 / −17 / −13 / −1` over
  `XA..1A`. The `222`-count red tilt on `0A` disappears. Mean 14-bit
  differences on `1A..36A` (after smear): Scan 1 − TLX `+3.70 / +0.33 / −9.75`,
  Scan 2 − TLX `+12.55 / +0.33 / −0.57`, Scan 1 − Scan 2 `−8.85 / 0.00 / −9.18`
  (0.1–0.3% scan-to-scan LED drift). Transport length differs by `0.085%`
  (`+104` rows over 129k lines) between Scan 1 and Scan 2.
- **Cross-CCD IR-lag ramp (found and fixed in `calib.rs`):** Unbiased 8 × 8
  Deming regressions over 12 frames (`1A..36A`) give slopes `0.9930..1.0001`
  with additive intercepts `+10.5 / +3.0 / +7.9` (Scan 1) and
  `+12.4 / +5.9 / +11.3` (Scan 2), plus a purely additive
  `+23.1 / +25.2 / +21.3` 14-bit count (`~+96` raw) linear ramp from CCD column
  `0` to `1999` (within a few counts the same in dark `<1500` and bright
  `>=3000` blocks, most apart in Scan 1's `B`, 23 against 16; nearly absent in
  `Scan 1 − Scan 2`). The `dark` table recorded at `current = 1, half duty`
  (IR `~4,700`) already climbed by `+14.6 / +13.5 / +13.9` raw counts across
  columns `0..1999`; at calibrated scan IR (`current = 4, duty = 547`, IR
  `~37,000`, `7.87×` brighter) that scales to `~+110` raw counts (`~+96` raw
  unsubtracted). `calib.rs` now captures the IR-on `dark` table at the
  calibrated IR current and duty and records its `min → 300` shift, as
  `FN_bCalibrateFixedPatternIrLag` does. The shift is needed: the old ramp
  averaged about `+12` over the line and hid an offset. In dark blocks `G` reads
  `−12.2` / `−12.3` (Scan 1 / 2) at column `0`. The rescan below confirms
  both: the ramp is gone, and without the shift dark `G` reads about `−11`.
- **Film base & Digital ICE:** `picture::strip_film_base` gives
  `644 / 935 / 1174` (`+0 / +0 / +3` RPD) on Scan 1 and `642 / 935 / 1172`
  (`−2 / +0 / +1` RPD) on Scan 2 against TLX's `644 / 935 / 1171`. Digital ICE
  (`dice::clean_frame`) rebuilds `1.132%` (Scan 1) and `1.065%` (Scan 2) vs
  TLX's `1.176%`, with ±1 px dilated F1 overlap `39.9%` (Scan 1 vs TLX) and
  `43.9%` (Scan 2 vs TLX) matching the `44.5%` scan-to-scan floor (Scan 1 vs
  Scan 2).
- **Framing (`framing.rs`):** On both same-end scans, `frame_grid` placed all
  36 picture frames (`1A..36A`, skipping the 3 leader frames `XA, 00A, 0A`)
  within `4.9` rows mean absolute error (max `13`) on Scan 1 and `4.5` rows
  (max `15`) on Scan 2. That was the framing before it was corrected against
  `TLB.dll`; see the rescan below.
- **End-to-end sRGB pictures (`PAKON_OEM_FALLOFF=0`, PSI 3 Standard, `eval_u8`,
  mean / median / worst frame in 8-bit levels):**

| Mode & pair | Scope | Flesh | 8 × 8 aligned MAE | 8 × 8 unaligned MAE | Frame mean-colour err |
|---|---|---|---|---|---|
| Block-aligned (`−1` phase), Scan 1 vs TLX | All 39 (`XA..36A`) | ON | **2.68** / 2.13 / 11.26 (`3A`) | 3.14 / 2.91 / 11.34 (`3A`) | **1.83** / 0.95 / 11.29 (`3A`) |
| Block-aligned (`−1` phase), Scan 1 vs TLX | 36 (`1A..36A`) | ON | **2.69** / 2.14 / 11.26 (`3A`) | 3.16 / 2.94 / 11.34 (`3A`) | **1.80** / 0.91 / 11.29 (`3A`) |
| Block-aligned (`−1` phase), Scan 2 vs TLX | All 39 (`XA..36A`) | ON | **2.38** / 1.82 / 11.94 (`3A`) | 2.60 / 2.02 / 11.89 (`3A`) | **1.98** / 1.44 / 11.87 (`3A`) |
| Block-aligned (`−1` phase), Scan 2 vs TLX | 36 (`1A..36A`) | ON | **2.45** / 1.82 / 11.94 (`3A`) | 2.69 / 2.18 / 11.89 (`3A`) | **2.05** / 1.43 / 11.87 (`3A`) |
| Block-aligned (`−1` phase), Scan 1 vs Scan 2 | 36 (`1A..36A`) | ON | **2.36** / 1.94 / 7.34 (`17A`) | 3.02 / 2.64 / 7.57 (`17A`) | **1.44** / 1.10 / 7.23 (`17A`) |
| Block-aligned (`−1` phase), Scan 1 vs TLX | 36 (`1A..36A`) | OFF | **2.06** / 1.94 / 4.47 (`19A`) | 2.58 / 2.57 / 4.52 (`19A`) | **1.07** / 0.79 / 4.33 (`19A`) |
| Block-aligned (`−1` phase), Scan 2 vs TLX | 36 (`1A..36A`) | OFF | **1.48** / 1.31 / 4.12 (`19A`) | 1.72 / 1.39 / 5.03 (`35A`) | **0.99** / 0.77 / 4.00 (`19A`) |
| Block-aligned (`−1` phase), Scan 1 vs Scan 2 | 36 (`1A..36A`) | OFF | **2.02** / 1.83 / 4.08 (`27A`) | 2.69 / 2.40 / 5.20 (`34A`) | **0.99** / 0.82 / 3.30 (`34A`) |
| Native auto-framed, Scan 1 vs TLX | 36 (`1A..36A`) | ON | **2.84** / 2.24 / 12.45 (`3A`) | 4.68 / 3.64 / 13.54 (`27A`) | **1.91** / 0.97 / 12.16 (`3A`) |
| Native auto-framed, Scan 2 vs TLX | 36 (`1A..36A`) | ON | **2.92** / 2.08 / 12.78 (`3A`) | 4.66 / 3.49 / 12.52 (`3A`) | **2.28** / 1.43 / 12.42 (`3A`) |
| Native auto-framed, Scan 1 vs Scan 2 | 36 (`1A..36A`) | ON | **3.03** / 2.19 / 9.84 (`27A`) | 4.58 / 3.91 / 12.39 (`27A`) | **2.11** / 1.09 / 9.85 (`17A`) |
| Native auto-framed, Scan 1 vs TLX | 36 (`1A..36A`) | OFF | **2.34** / 2.16 / 7.39 (`15A`) | 4.33 / 3.69 / 11.19 (`27A`) | **1.29** / 0.84 / 7.12 (`15A`) |
| Native auto-framed, Scan 2 vs TLX | 36 (`1A..36A`) | OFF | **2.19** / 1.99 / 5.67 (`19A`) | 4.06 / 3.64 / 9.81 (`8A`) | **1.55** / 1.33 / 5.36 (`19A`) |
| Native auto-framed, Scan 1 vs Scan 2 | 36 (`1A..36A`) | OFF | **2.60** / 2.07 / 6.87 (`14A`) | 4.16 / 3.96 / 9.40 (`29A`) | **1.62** / 1.04 / 6.75 (`14A`) |

  Flesh-OFF references against TLX are TLX's own linear raws rendered with flesh
  off. The worst flesh-ON frames (`3A`, `4A`, `17A`) are threshold flips in
  Ansel's skin detector. `3A` goes the same way in both scans, so a small
  systematic offset is more likely there than chance (`3A`: TLX `0`, Scan 1 `+88`, Scan 2 `+90`; `17A`: TLX
  `0`, Scan 1 `0`, Scan 2 `−25`). On the 8 × 8 aligned mean, native auto-framed
  runs match TLX at least as closely as the two scans match each other.
  Block-aligned runs do so for Scan 2 with flesh off (`1.48` against `2.02`);
  the others are slightly further off (`2.06` against `2.02` with flesh off,
  `2.69` and `2.45` against `2.36` with it on).

**Rescan with the full-IR dark table** (2026-12-29). One new scan of the same
roll on `17157`, from TLX's end, after a forced full calibration
(`native-complete` `d16198c`, Base 16, IR on). Differences are ours − TLX in
14-bit counts, on `1A..36A` unless noted:

- **Dark table:** its IR row averages `36,313` (`~4,700` before), and R/G/B climb
  `+110.5 / +105.7 / +102.1` raw counts from the first 100 columns to the last
  100. `dark_shift` is `31.6 / 53.4 / 27.0` raw. That is more than the old table
  gave, because the IR light lifts every column: the shielded pixels read
  `309 / 330 / 302`, and column `0` about 25 more.
- **The ramp is gone:** last 200 columns minus first 200, over 12 frames,
  `+1.3 / +2.0 / −2.1` (`+23 / +25 / +21` before). In dark blocks (`<1500`) it is
  `+2.2 / −1.8 / −2.3`, in bright ones (`>=3000`) `+1.4 / +5.2 / −0.5`.
- **The shift is needed:** blocks below 250 read `+3.1 / +4.1 / +6.4` with it and
  `−5.3 / −11.0 / −1.6` without it.
- **The level is further off than before:** the mean difference is
  `+8.2 / +17.2 / +24.9`, against `+3.7 / +0.3 / −9.8` and `+12.6 / +0.3 / −0.6`
  on Scans 1 and 2. A line fit over 12 frames puts `G` 0.27% and `B` 0.39%
  high (`R` 0.00%), on top of an offset. The single dark table should cause about
  0.14% in each channel ([IMAGING.md](IMAGING.md)); the rest is not
  explained. The roll balance takes most of it out of the pictures.
- **One dark table or two is not settled by this scan.** The single table should
  make our gain grow by about 0.2% along the CCD. Fitted frame by frame, the gain
  changes by `+0.37 ± 0.08 / +0.12 ± 0.07 / −0.26 ± 0.12` %: the channels differ
  from each other by more than the effect.
- **Film base & Digital ICE:** `644 / 933 / 1167` RPD (`+0 / −2 / −4`). ICE
  rebuilds `1.016%` against TLX's `1.176%`, but only `25.6%` F1 of it overlaps
  (±1 px), against `39.9%` and `43.9%` on Scans 1 and 2. The film sat 1 px (2 px
  on `19A..22A`) to the side; allowing for that gives `27.5%`, so the shift is
  not the main cause.
- **The lower ICE overlap fits dust moving on the film**, not a fault in ICE. F1
  between the repairs of each pair of scans (±1 px, mean of 18 frames, `1A`, `3A`
  .. `35A`, each at its best whole-pixel shift):

  | | Scan 1 | Scan 2 | Rescan |
  |---|---|---|---|
  | TLX | 44.8% | 44.9% | 29.0% |
  | Scan 1 | | 48.3% | 37.5% |
  | Scan 2 | | | **55.0%** |

  The rescan agrees with Scan 2, the scan before it, better than any other pair
  does, and less with each earlier one. Of the marks that TLX, Scan 1 and the
  rescan share, 96% are in Scan 2 too; of those that TLX, Scan 1 and Scan 2
  share, 66% are left in the rescan (±2 px). The dust itself was not observed, so
  this is an inference. Upstream `main` gets the same overlap from the same raw.
- **Framing:** all 36 pictures are found, on average `11.4` rows off (`4.9` and
  `4.5` on Scans 1 and 2), the worst `10A` at `65`; `5A`, `6A` and `10A` are the
  ones more than 23 off. `frame_grid` also adds a 37th frame on the clear film
  after `36A`, which the two earlier scans do not have. The cause: it read one
  line of each block where `TLB.dll` averages all of them, and rounded
  differently, so its threshold landed on the clear film's own level. Corrected,
  it is `5.5` rows off (worst `20`), without the blank frame and with the three
  leader pictures, but `6A` on Scan 1 goes to `73`. `framing::METHOD` can choose a
  steadier one of ours: worst `18` / `14` / `20` ([IMAGING.md](IMAGING.md),
  Framing). The picture figures below are from before the correction.
- **Pictures** (same settings and measures as the table above, 36 frames):

| Mode, rescan vs TLX | Flesh | 8 × 8 aligned MAE | 8 × 8 unaligned MAE | Frame mean-colour err |
|---|---|---|---|---|
| Block-aligned (`−1` phase) | ON | **3.48** / 3.08 / 10.63 (`27A`) | 3.45 / 3.00 / 10.81 (`27A`) | **1.83** / 1.07 / 10.35 (`27A`) |
| Block-aligned (`−1` phase) | OFF | **2.79** / 2.60 / 4.81 (`21A`) | 2.75 / 2.58 / 4.83 (`21A`) | **0.92** / 0.69 / 3.50 (`19A`) |
| Native auto-framed | ON | **4.40** / 4.05 / 14.98 (`10A`) | 6.47 / 5.35 / 19.08 (`10A`) | **2.05** / 1.66 / 6.15 (`27A`) |
| Native auto-framed | OFF | **4.20** / 3.71 / 14.54 (`10A`) | 6.42 / 5.38 / 17.97 (`10A`) | **1.85** / 1.51 / 3.80 (`34A`) |

  With flesh off the mean colour is as close as on Scans 1 and 2 (`1.07`,
  `0.99`). The 8 × 8 figures are worse than theirs (`2.06`, `1.48`); taking out
  the sideways shift brings `2.79` down to `2.38`, so it explains only part. The
  auto-framed rows include the framing errors, and the extra blank frame took
  part in the roll balance. `3A`'s flesh shift falls to `+52` (`+88` / `+90`
  before, TLX `0`), and its mean colour is `0.08` levels off with flesh off.
  `4A`, `11A`, `17A` and `27A` also differ from TLX by 15 or more.

**Full scans against upstream `main`** (2026-12-29). `main` (`a18e6f5`) and
`native-complete` (`02f4609`) each ran their own app pipeline, `prescan` and
`export_frames_with`, on the three same-end scans above, from one test program
(PSI 3 Standard, falloff off, flesh and ICE on). Mean / median / worst frame
against TLX's TIFFs in 8-bit levels, 8 × 8 averages, best of a few blocks'
shift, `1A..36A`:

| Scan | Crops | Upstream `main` | `native-complete` |
|---|---|---|---|
| Scan 1 | auto-framed | 8.37 / 7.57 / 21.71 (`3A`) | **3.79** / 2.89 / 12.88 (`3A`) |
| Scan 2 | auto-framed | 9.04 / 8.61 / 26.12 (`3A`) | **3.56** / 2.96 / 12.63 (`3A`) |
| Rescan | auto-framed | 9.00 / 8.58 / 22.49 (`3A`) | **3.69** / 3.30 / 11.70 (`4A`) |
| Scan 1 | at TLX's positions | 8.14 / 7.07 / 22.88 (`3A`) | **3.39** / 2.45 / 15.41 (`5A`) |
| Scan 2 | at TLX's positions | 7.96 / 7.00 / 21.53 (`3A`) | **2.81** / 1.81 / 12.66 (`3A`) |
| Rescan | at TLX's positions | 8.75 / 8.48 / 21.53 (`3A`) | **3.42** / 2.87 / 11.06 (`4A`) |

- About 2.4 times closer auto-framed (8.80 against 3.68 over the three scans)
  and 2.6 times at TLX's positions (8.28 against 3.21). Auto-framed, `main` is
  closer on 5 of the 108 pictures.
- **Not the same setup as the tables above:** their block-aligned rows start the
  lo-res picture at TLX's `−1`, here it starts at the crop's first row, as in the
  app. Their auto-framed rows (`2.84`, `2.92` and `4.40`) used the earlier framing,
  without the leader pictures; how much of the change to `3.79`, `3.56` and `3.69`
  is the framing has not been separated.
- **Linear level** (median frame, ours / TLX, R/G/B): `main` 1.20 / 1.18 / 1.17 on
  Scans 1 and 2 and 1.23 / 1.21 / 1.21 on the rescan; `native-complete` 0.996 to
  1.010.
- **Film base:** `main` 517/820/1069, 514/820/1067 and 507/809/1053 against TLX's
  644/935/1171; `native-complete` 644/935/1174, 642/935/1172 and 644/933/1167.
- **Framing** (mean / worst row error): `main` 4.6 / 12, 4.7 / 14 and 6.6 / 17,
  without the three leader pictures; `native-complete` (`Method::Tlb`) 8.4 / 73,
  5.6 / 22 and 5.5 / 20, with them. Neither adds a blank frame. So `main` frames
  `1A..36A` as well or better: the `65` rows and the 37th frame above came from
  its framing code on our corrected ribbon, not from `main` as it is.
- **Digital ICE:** the same in both, 43.2%, 44.5% and 25.6% F1 with TLX's repairs
  (±1 px, counting the pixels each changed, not shifted). For the rescan's lower
  figure see above.
- Scans 1 and 2 carry the calibration `main` makes (20 black pixels, the dark table
  at IR current 1). The rescan does not, so `main` was given 20 black pixels, no
  `dark_shift` and Scan 1's dark table for it; that is an approximation.

**Why the blue frames look different from TLX's** (2026-12-29). `12A..22A` are a
blue roof under a blue sky, and the difference from TLX is easiest to see there.
In the port it comes from each frame's shift (scene balance plus flesh), not from
the scan or the colour stages. CIEDE2000 of the sky's mean colour and red's
distance from TLX in 8-bit levels, means over the 11 frames, at TLX's crop:

| Sky, `12A..22A` | Scan 1 | Scan 2 | Rescan |
|---|---|---|---|
| Port as it is | 0.43 / 3.0 | 0.67 / 4.7 | 0.55 / 4.1 |
| Port's pixels, TLX's values (shift, SCP, film base) | **0.10** / 0.6 | **0.16** / 1.2 | **0.23** / 0.3 |
| TLX's pixels, port's values | 0.45 / 3.4 | 0.70 / 5.4 | 0.58 / 4.0 |
| Upstream `main` as it is | 1.35 / 9.6 | 1.60 / 11.2 | 1.49 / 11.3 |

- The roof gives nearly the same figures as the sky. It varies by frame: `18A` is
  the worst (1.1 to 1.7, red 10 to 14 too high on all three scans), then `14A`,
  `19A` and, on Scan 2, `17A`.
- **Flesh** switches differently from TLX on `14A`, `17A` and `18A`; TLX's flesh
  shift alone brings `18A` to 0.2 to 0.4. On `19A` flesh is off in both and the
  **balance** differs.
- Both depend on the row the lo-res picture starts at, as on `27A`. Over 17 starts
  (−8 to +8) TLX's own data misses the shift TLX used on the blue frames by 9.8
  RPD (rms, mean over the starts), our scans by 9.5, 10.4 and 11.2.
- **Why it shows in blue:** red is low there, on the steep part of the output
  curve. +10 RPD on all three channels moves the sky by +4.7 / +2.5 / +1.7 levels
  (R/G/B) and other frames by +2.3 / +2.2 / +2.2, so a change of brightness
  becomes one of hue and saturation.
- The colour path still gives TLX's TIFFs on these frames from its raws (more
  than 99.99% of samples). Our linear pixels differ a little, most in the rescan's
  blue (about +2% in the sky, cause not looked into), which costs 0.1 to 0.2.
- **`main`** differs for other reasons: its shifts are up to 28 RPD from TLX's
  even on TLX's own pixels, and it has no FUGC and uses the older 52³ LittleCMS
  table. The port's code with `main`'s shifts and SCP, no FUGC and that table gives
  `main`'s sky to within 0.01.
- **The 8 × 8 score hides part of this:** it mixes in small misalignment and grain
  and drops the sign. `22A` on the rescan and `14A` on Scan 1 both score about 5,
  with the sky 0.3 and 1.3 off.
- The code stays as it is. The median shift of the 17 starts would bring the blue
  frames' error from 7.6 / 11.4 / 8.9 to 5.7 / 6.5 / 6.4 RPD (rms), but it is not
  what TLX does and has only been calculated, not rendered.
- One roll at Base 16; the sky and roof areas were outlined by hand.

**What drives the brightness differences** (2026-12-29). Upstream `main` is far off
TLX's brightness on some frames and close on others, and thin (underexposed)
negatives suffer most. Mean size of each frame's brightness difference (Rec. 709
luma, 8-bit levels), at TLX's crop, over the three scans; the frames of `1A..36A`
are grouped by TLX's mean density above the film base:

| | 12 thinnest | 12 middle | 12 densest |
|---|---|---|---|
| Upstream `main` | 8.3 .. 8.7 | 3.4 .. 4.0 | 4.0 .. 5.1 |
| Port | 1.6 .. 3.1 | 1.1 | 2.4 .. 3.2 |

The thinnest are `1A..6A`, `11A` and `30A..34A`. To find the cause, TLX's own
pixels went through the port's code with one of `main`'s parts at a time:

| Part taken from `main` | `1A..36A` | 12 thinnest |
|---|---|---|
| Per-frame shift and SCP | 5.1 | 6.5 |
| No FUGC | 4.4 | 7.0 |
| Film base, less the offset of `main`'s pixels | 1.4 | 1.8 |
| Older 52³ colour table | 0.4 | 0.4 |
| Shift, SCP, no FUGC and old table together | 5.5 | 8.1 |

- **The shift** (scene balance plus flesh, not separated here) decides which frames
  go wrong and which way: its per-frame errors correlate 0.89 with those of `main`
  on Scan 1. `3A` comes out too bright, `1A` and `5A` too dark.
- **FUGC**, Kodak's under-exposure curve, pulls down the tones near the film base,
  so without it every frame is too light and thin ones most: `30A` by 15.6 levels,
  against 14.6 for `main` itself on Scan 1. The two causes add up or cancel, frame
  by frame.
- **Film base is a small part.** `main`'s own code on TLX's pixels is 5.5 levels off
  with TLX's exact film base and 5.6 with its own. `main`'s base is 102 to 137 RPD
  under TLX's, but its pixels are 67 to 86 lower too; the 1.4 is for the 33 to 51
  that remain (50/39/35 on Scan 1). FUGC starts at the film base, so the port does
  need a good one; its own is within 4 RPD of TLX's.
- One roll at Base 16; thin and dense are relative to this roll.

**Historical note on the earlier opposite-end scan** (before the same-end
rescans): feeding from the opposite end gave `8.59` levels on 8 × 8 averages
(`6.02` with thumbnails turned to TLX's direction, `5.19` with TLX's own
thumbnails, `3.48` once spatially aligned with shift and up to `0.6%` stretch).
That gap was entirely feed-direction asymmetry plus framing/stretch alignment,
not a pipeline difference.

**Digital ICE's IR scale.** Our IR open gate is `0.9 × 65535` (58981), TLB's
is 60000. Scaling our IR by 60000 / 58981.5 on 15 stretches of this roll (90
million pixels) changed the number of rebuilt pixels from 503,260 to 503,284;
594 pixels switched, 0.04% of the samples changed at all, and 0.0004% changed by
more than 100 of 16383 levels. It makes no practical difference on colour
negative.

## Audit of never-run OEM code (Section 6)

Every never-run block in the seven decompiled files listed below
(`1028C780`, `102AC820`, `1028CEB0`, `1028F570`, `1028B8D0`, `101c92c0`
in PSI 3; `102286c0` in PSI 2.4) and in the shift combiner
(`FUN_10100260`) was audited and classified. Every intentionally omitted
branch either has a proof below that no shipped F-135/F-135+
configuration can reach it, or returns an explicit `Err(...)` in Rust
rather than silently producing wrong output.

| Module | DLL function | Skipped branches | Proof / disposition |
|---|---|---|---|
| Preference (final shift) | `1028C780` (PSI 3) | User neutral/colour balance offsets (`userNeutralBalance`, `userColorBalance`) | Never written by `TLB.dll` or any shipped `.dpi` under `oem/ansel/`. |
| Hue table (`Makesfs`) | `102AC820` (PSI 3) | Alternate table formats & invalid-table error paths | Only `oem/ansel/sba/Sfs/sfsTable35` ships; validator `FUN_102b7280` error conditions ported to return `Err` in `sfs.rs`. |
| Sample grid (`createAlgData`) | `1028CEB0` (PSI 3) | Narrow-picture row wrap, `>32000` cell mean error, `"aid"` / `"orientation"` scene metadata | Row wrap & `>32000` error ported (`9851686`); `"aid"` and `"orientation"` are only read as scene context, keeping constructor defaults. |
| FOS | `1028F570` (PSI 3) | Parameter-block options beyond default roll weight | Full parameter block ported (`8878caa`); untested extreme weights covered by `far_frames_match_the_dll`. |
| PSI 3 SBA | `1028B8D0` | Non-standard balance modes, alternate pcode opcodes, steep grey axes (`LAB_1028af6c`), unused globals | All 5 call sites pass mode `0`, `1`, or `2`; mode word at `imp+0x38a0` is only ever written `0`; globals `DAT_106bc7d8` / `DAT_106bc820` are never written; only `pcode-dls_1.7` ships (`pcode.rs` returns `Err` for unsupported opcodes/tables). Steep grey axis branch (`LAB_1028af6c`) was reachable and is now tested (`steep_axes_match_the_dll`). |
| PSI 2.4 SBA | `102286c0` | `Preference` mode switch, alternate formats/tables | `TLB.dll` (`0x10034833..0x10034853`) passes `pref_flag = (setting +0x4ac == 1)` choosing `Preference` mode `5` or `0`, which `FUN_1022ad90` treats identically. Only `oem/psi24/KCDFS/` ships. |
| Skin detection | `101c92c0` (PSI 3) | Advanced mode, 2D tables, darken-only, small analysis image, debug image dumps | In the sole shipped `flesh-srcType-metric-default-default.dpi`: `useAdvanced = 0`, `oneDTable = 1`, `darkenOnly = 0`, `useSmallAnalysisImage = 0`, `writeIntermediateImages = 0`. Exposure cutoff (`-4.0`) ported in `e1116a1`. |
| SCP shift combiner | `FUN_10100260` (PSI 3) | Choice combinations other than `(1, 2)` | `SCPLut-scanner-prod-gen-default-default-default.dpi` selects `(1, 2)`; `ScpParams::read` returns `Err` on any other pair. |

## Host shadow-memory checker baseline

The shadow-memory checker ran on `7776835` (`native.rs` and
`dice_native.rs`, saved logs) and was rerun at `90723f5` (all 9
non-extended `native.rs` tests — `balance_matches_the_dll`,
`combined_shifts_match_the_dll`, `fogged_ends_match_the_dll`,
`fogged_limits_match_the_dll`, `far_frames_match_the_dll`,
`steep_axes_match_the_dll`, `flesh_matches_the_dll`,
`auto_tone_matches_the_dll`, `kcdfs_matches_the_dll` — plus `pfd`,
inspected in a temporary worktree without archived `pfd` logs). It has not yet been rerun on `native-complete`
after `psi24-fixes` changed `emu.rs` (always zeroing every bump-heap
block tail) and `kcdfs.rs` (rewinding the bump heap between stages and
batches).

- **Host out-of-bounds reads/writes:** **0** across all tested commits.
- **Known benign DLL-internal and unset-zero entries** (verified at x86
  instruction and caller level; compare future runs against the saved
  checker logs):
  - **PSI 3 `CROP` & `tone` (`0x106b5bd4`):** zero-initialized BSS
    global `0x106b5bd4` (the DLL's "no error" singleton, copied by
    `0x10569ec0` from `0x106b5bdc`, which `0x10569ea0` sets to `0`):
    4 read sites in `CROP` (`0x100d9298`, `0x1021514e`, `0x10218391`,
    `0x102184f3`) and 3 in `tone` (`0x101d33cc`, `0x1022aee5`,
    `0x1022ea21`).
  - **PSI 3 `sba` & `flesh`:** zeroed globals `0x106bc7d8` (`0x1028bb25`)
    and `0x106bc820` (`0x102b0b08`); host blocks in `sba.rs` (`0x5a00`
    at `+0x14/+0x16/+0x18` and `+0x30c4`, `8`-byte at `+0/+2/+4`, two
    `0x40` blocks at `+0/+2/+4` and `+0xc/+0xe/+0x10`); `flesh.rs`
    `0x6100` block at `+0xc/+0x20` and zeroed BSS globals whose skipped
    CRT static initializers write `0`.
  - **PSI 3 `pfd`:** 2 speculative `READ outside` at `0x103506b6` /
    `0x103506c0` (reads `band_offset[1]` from the DLL's own 4-byte
    1-band allocation immediately before `cmp esi, 1; je 0x10350748`),
    12 zero reads of `[algo+0x8]` (nullable logger pointer), and zero
    reads of BSS globals `0x106c4eec..0x106c4efc` (never written in
    `.text`).
  - **PSI 2.4 `kcdfs`:** zeroed BSS globals `0x1030c330`, `0x10319bf4`
    (`0x10228983`), and `0x10319c38` (`0x102320a3`); host blocks in
    `kcdfs.rs` (`0x20` block at `+0xc`, `0xf80` block at
    `+0x118/+0x1a0`).
  - **Digital ICE (`DMLDICELib.dll`):** negative indexes read before the
    lift table inside DICE's `0xc38d0`-byte heap block (~801 KB, zeroed
    by Windows `VirtualAlloc`, mirrored as `0.0` in `dice.rs`), plus 96
    sites in a `0x480`-byte heap block, 1 in a `0x140`-byte block, and
    2 globals (`0x1002c2e6`, `0x1002db1f`).

## Test matrix

Run from `rust/`. Counts and PSI 2.4 rows below are for `native-complete`
(`0d600a9`: 319 tests passed with all real-DLL folders set, excluding
`pakon-app` and `PAKON_GOLDEN*`); on the standalone native-ports branch
(`b4fe5de`), `pakon-oem` has 42 tests and `PAKON_PSI24_FILM` / the
`psi24-exact-cmm` and `psi24-fixes` tests are not present. With the TLX
fixes above on top of `583ba85`: 317 passed (275 core, 42 `pakon-oem`), same
folders set, same exclusions.

When sharing `CARGO_TARGET_DIR` across multiple git worktrees, verify the
`Compiling` paths or `touch` edited sources so Cargo does not reuse a
test binary compiled with another checkout's `CARGO_MANIFEST_DIR`.

| Suite | Command / env var | What it proves |
|---|---|---|
| Core workspace | `cargo test --locked --workspace --exclude pakon-oem --exclude pakon-app` | All unit tests, synthetic golden hashes, web API, framing, decode, colour, PSI 3 & PSI 2.4 production paths. |
| App build & test | `cargo build --locked -p pakon-app && cargo test --locked -p pakon-app` | Full desktop app compiles without `pakon-oem` / Unicorn. |
| Unicorn OEM parity | `cargo test --locked -p pakon-oem` | Bit-exact parity against `PakonIMAu.dll` (PSI 3 & PSI 2.4) and `DMLDICELib.dll` at 53-bit and 64-bit x87 precision (44 tests on `native-complete`, 42 on native-ports). |
| PSI 3 real DLL | `PAKON_PSI3_REAL=<dir> cargo test --locked -p pakon-image --test psi3_real` + `cargo test --locked -p pakon-roll --lib psi3_exports` | 26 Wine-captured rolls (2 real rolls, variants of them, and made blank frames), 208 sRGB pictures, 144 `ToneHelper` logs, 6 full-size exports, 7 slider captures (0 diffs) + 5 saturation/tone captures (within test limits, 0.24–0.69 MAE). |
| PSI 2.4 `1.look` + `film2b` | `PAKON_PSI24_REF=<1.look> PAKON_PSI24_FILM=<film2b> cargo test --locked -p pakon-image --test psi24_ref` | 4-frame `1.look` exact render + KCDFS parity, plus 8-frame `psi24-film2b` pre-EBP `s0` and final render parity. |
| PSI 2.4 KCDFS real DLL | `PAKON_PSI24_KCDFS=<kcdfs dir> cargo test --locked -p pakon-image --test kcdfs_real` | 25-frame Windows KCDFS roll (19 queried frames): SCP LUTs + all queried frame shifts — 0 diffs. |
| PSI 2.4 OEM decisions | `PAKON_OEM_RAWS=<dir> cargo test --locked -p pakon-image --test psi24_real_decisions` | Pins `hq_params` / `hq_params_fast` across multi-threaded loops on real Base 16 raws. |
| Python reference parity | `PAKON_GOLDEN=<dir>` / `PAKON_GOLDEN_ROLL=<dir>` | Bit-exact parity with the retired `python-final` pipeline, given Python's own LUT and black-pixel count (the `PAKON_GOLDEN` part has not been rerun since those changed). The whole-roll test (`PAKON_GOLDEN_ROLL`) compares the current export and is expected to fail. |

## Remaining open gaps

Every stage our colour-negative export uses is checked against the DLLs,
except the approximate saturation/tone delta. These gaps remain, both
inside and outside the DLLs:

1. **Level, framing and ICE on the rescan, additional hardware modes & per-strip Ansel splitting.**
   On F-135+ (`17157`), Base 16 C-41 (falloff off, PSI 3 Standard), our pictures
   differ from Windows TLX's by about as much as two scans of ours differ,
   framing, film base and Digital ICE included, on the two scans with the old dark
   table. One rescan confirms the full-IR dark table and its `min → 300` shift, and
   its mean colour is as close. Its ICE overlap is lower, most likely because
   dust moved on the film, and its framing was worse until it was corrected
   against `TLB.dll`. Still open: how much the corrected framing changed the
   auto-framed pictures, the unexplained part of its `G` / `B` level, whether a
   second dark table for the gain is worth having, per-strip Ansel roll
   splitting in strip mode, a second scanner (`2233` base F-135), and Base 8/4 /
   default falloff / Premium end-to-end checks.
2. **Digital ICE slide highlight anomaly.** The IR open-gate scale is ruled
   out as a practical difference on colour negative (see above). One base
   F-135 E-6 slide roll rebuilt 9–21% in blown highlights; root cause is
   still open (see [SLIDE_ICE.md](SLIDE_ICE.md)).
3. **B&W Ansel mode & grey conversion.** `TLB.dll` has two paths mapping
   B&W film types to Ansel modes; our pipeline currently balances B&W
   like colour negative and has not been verified against TLX B&W output.
4. **Sharpening, slides, and real-frame AST.** User sharpening (`unsharp`),
   slides (`ColRevLut1` / `romm.pf`), and AST on a real camera frame rated
   low aggressiveness (all 80 tested low frames were synthetic) have not
   been compared directly against `PakonIMAu.dll`.
5. **Default FUGC visual sign-off, memcheck on `native-complete`, &
   platform installers.** Contact sheets with FUGC on vs off still await
   final visual sign-off; the memory checker has not yet rerun on
   `native-complete` after `psi24-fixes`; Windows and Linux installers
   have not been built/tested on the native branches yet.
