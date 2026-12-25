# OEM files

Files from the original Kodak/Pakon F-X35 Windows software (`F-X35 COM SERVER`
in the `fx35install` package) that the colour pipeline and its tests use. They
are run or read as-is; nothing here is modified. The app runs none of the DLLs:
they are the reference its Rust ports (`rust/crates/pakon-image/src/dice.rs`
and `src/ansel/`) are tested against (`rust/crates/pakon-oem/tests/`).

| File | What it is | Used for |
|---|---|---|
| `PakonIMAu.dll` | The OEM colour engine (Kodak Ansel), 32-bit x86 | Tests only: its scene balance, flesh and AutoTone analyses run under emulation (`rust/crates/pakon-oem/src/`) against the Rust ports |
| `DMLDICELib.dll` | Applied Science Fiction Digital ICE Library (DML version) 1.0, 32-bit x86 | Tests only: its dust and scratch removal runs under emulation (`rust/crates/pakon-oem/src/dice.rs`) against the Rust port (`rust/crates/pakon-image/src/dice.rs`) |
| `ansel/sba/SbaDPI/sba-CN-default.dpi` | SBA parameters for colour negative | Parameter block for SBA/FOS |
| `ansel/sba/SbaDPI/sba-CN-default-*.dpi` | Film-specific variants, chosen by DX product/generation code | Same, when the film's DX code is known |
| `ansel/sba/SbaDPI/sba.map` | Selects the `.dpi` by source type and DX code | DPI selection |
| `ansel/sba/Pcode/pcode-dls_1.7` | SBA parameter tables (binary) | The balance's density model, for both engines (`ansel/pcode.rs`) |
| `ansel/sba/Sfs/sfsTable35` | Subject-failure-suppression hue table (35 mm) | The balance's sample weights (`ansel/sfs.rs`) |
| `ansel/cna/ansel-cna-default-default.dpi` | The CNA tone scale's parameters | `AnsCnaCapabilityImpl` analysis after the scene balance (Premium Color Path only; `PAKON_OEM_CNA=1`) |
| `ansel/dra/ansel-dra-default-default.dpi` | DRA (dynamic range to paper) parameters; built-in defaults differ (paper 860-1900, min slope 0.5) | `AnsDraCapabilityImpl::generateLut` after CNA (Premium Color Path; `rust/crates/pakon-image/src/ansel/dra.rs`) |
| `ansel/contrast/contrast-CNEnhanced.dpi` | ContrastAdjust's slope limits per level (`aLower/UpperMin/MaxSlope`) | `AnsContrastAdjustCapabilityImpl` slope constraint after DRA (Premium Color Path; `rust/crates/pakon-image/src/ansel/contrast.rs`) |
| `ansel/contrast/contrast.map` | Which ContrastAdjust file each path takes | Kept for reference: CN-Enhanced takes `contrast-CNEnhanced.dpi` |
| `ansel/dra/*.ttc` | DRA tone transfer curves per lighting; only `lowBacklit` is not identity | Kept for reference: a Pakon scan has no lighting value, so the identity Normal curves are used |
| `ansel/flesh/FleshDPI/flesh-srcType-metric-default-default.dpi` | Flesh (skin) detection and its exposure correction | `AnsFleshCapabilityImpl` analysis after the scene balance (`rust/crates/pakon-image/src/ansel/flesh.rs`) |
| `ansel/flesh/CondProbTables/condProbTbl-{l,s,t}.tbl` | Skin probability over L, S and T (32 bins each) | V1 skin detection |
| `ansel/noiseTable/negative35-0{100,200,400,800}.tbl` | Noise σ per code value (R, G, B) for 35 mm colour negative, by film ISO | PSI 3's NRA noise reduction on the RPD picture (`rust/crates/pakon-image/src/nra.rs`; `PAKON_OEM_NRA=0` turns it off) |
| `ansel/noiseTable/noiseTable.map` | Selects the noise table by source type and ISO | Kept for reference: the ISO ranges are built in (`nra::table_for`). A film with no known ISO gets `negative35-0100.tbl` |
| `ansel/nra/nra-srcType-speed-negative35-default.dpi` | NRA window and scale (11, 1.0) | Kept for reference; the values are built in |
| `ansel/fugc/NoShift_fugc-generic0225.lut` | The FUGC curve, the same for every film | PSI 3's FUGC after the scene balance (`rust/crates/pakon-image/src/ansel/fugc.rs`; `PAKON_OEM_FUGC=0` turns it off) |
| `ansel/fugc/fugc-defaultParams.dpi` | FUGC's settings (film base aims, the ranges switched off) | Same |
| `ansel/falloff/falloff-srcType-SUC-NEGATIVE_35-NO.dpi` | The lens falloff for 35 mm colour negative | PSI 3's falloff after the scene balance (`PAKON_OEM_FALLOFF=0` turns it off) |
| `ansel/SCPLut/SCPLut-scanner-prod-gen-default-default-default.dpi` | The SCP stage's parameters (the OEM's only SCP file) | `SbaBuildSCPLuts` before the scene balance (`PAKON_OEM_SCP=0` turns it off) |
| `ansel/common/common-ProdCodeTable.dpi` | DX product/generation code → ISO, with a product-line label per product (revised to 2006) | Film name and ISO in the exports' metadata (`rust/crates/pakon-image/src/film.rs`), and the ISO that picks PSI 3's noise table |

| `psi24/PakonIMAu.dll` | PSI 2.4's build of the colour engine (KCDFS), 32-bit x86 | Tests only: its KCDFS scene balance and SCP LUTs run under emulation (`rust/crates/pakon-oem/src/kcdfs.rs`) against the Rust port |
| `psi24/KCDFS/*` | KCDFS setup (`kcdfs.su`), LUTs, matrices, saturation and resolution data | Parameters of the PSI 2.4 balance (`rust/crates/pakon-image/src/ansel/kcdfs.rs`), which reads `kcdfs.su` and `kcdfs.satdef`; the rest are for the original. Its density model is `ansel/sba/Pcode/pcode-dls_1.7` (same bytes) |

The PSI 2.4 files come from the PSI F-X35 2.4 install (`fx35install`, `F-X35 COM SERVER`).
Paths under `ansel/` mirror `anselinstalldir/dataPathItems/` in the OEM install.
The Kodak ICC profiles (`rpd.pf` and others) live in `profiles/`.
