//! PSI 3's scene balance (`ansel::sba`, `ansel::scp`, `ansel::flesh`), and Premium Color Path's tone curves
//! (`ansel::cna`, `ansel::dra`, `ansel::contrast`), against the real `PakonIMAu.dll` run through its own Ansel
//! workflow (`PIAnselStartNewRoll` ... `PIAnselAnalyzeRoll`). Set `PAKON_PSI3_REAL` to the captures' folder, one
//! folder in it per roll; without it the test does nothing. A roll's folder holds what the DLL was given
//! (`roll.txt`, `frame_NN.u16`) and `log.txt`, what it worked out, with its tables in the files that names.
//! `SCPLut.dpi`, if there, is the SCP settings the DLL was given instead of Kodak's. Each stage gets the DLL's own input where the log has it, so that a mismatch in one hides none
//! in the next.

use std::path::Path;

use ndarray::Array3;
use pakon_image::ansel::{cna, contrast, dpi::read_dpi, dra, flesh, sba, scp};

/// FNV-1a over a picture's samples, as `log.txt` names pictures.
fn hash(img: &Array3<i16>) -> u32 {
    img.iter().flat_map(|v| v.to_le_bytes()).fold(2166136261, |h, b| (h ^ b as u32).wrapping_mul(16777619))
}

/// A log line's `key=value`.
fn field<'a>(line: &'a str, key: &str) -> &'a str {
    line.split_whitespace().find_map(|w| w.strip_prefix(key)?.strip_prefix('=')).unwrap_or_else(|| panic!("no {key} in: {line}"))
}

fn shorts(s: &str) -> [i16; 3] {
    let v: Vec<i16> = s.split(',').map(|v| v.parse().unwrap()).collect();
    v.try_into().unwrap()
}

fn u16s(path: &Path) -> Vec<u16> {
    let b = std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    b.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect()
}

fn curve(path: &Path) -> Box<[u16; 4096]> {
    u16s(path).into_boxed_slice().try_into().unwrap()
}

/// Ours against the DLL's for one roll: what differs, and how many (frames, skin shifts, tone curves) were compared.
fn compare(repo: &Path, dir: &Path) -> (Vec<String>, [usize; 3]) {
    let log = std::fs::read_to_string(dir.join("log.txt")).unwrap();
    assert_eq!(log.lines().last(), Some("done"), "{}: the capture did not finish", dir.display());
    let lines = |start: &'static str| log.lines().filter(move |l| l.split_whitespace().next() == Some(start));

    let given = std::fs::read_to_string(dir.join("roll.txt")).unwrap();
    let given: Vec<i64> = given.split_whitespace().map(|v| v.parse().unwrap()).collect();
    let [w, h, frames, mode, r, g, b, product, generation] = given[..] else { panic!("{}: roll.txt", dir.display()) };
    let (w, h, frames) = (w as usize, h as usize, frames as usize);
    let pictures: Vec<Array3<i16>> = (1..=frames)
        .map(|k| {
            let v = u16s(&dir.join(format!("frame_{k:02}.u16")));
            assert_eq!(v.len(), 3 * w * h);
            Array3::from_shape_fn((h, w, 3), |(y, x, c)| v[(c * h + y) * w + x] as i16)
        })
        .collect();

    let folder = sba::sba_dir(repo);
    let dpi = sba::dpi_for(&folder, Some(product as i32), Some(generation as i32), sba::SOURCE_NEGATIVE_35).unwrap();
    let own = dir.join("SCPLut.dpi");
    let params = scp::ScpParams::read(&if own.is_file() { own } else { scp::scp_dpi(&folder) }).unwrap();
    let (shifts, luts) = sba::roll_balance(&folder, &pictures, &dpi, None, Some([r, g, b]), Some(&params)).unwrap();
    let whole = |s: Vec<[f32; 3]>| -> Vec<[i16; 3]> { s.iter().map(|s| s.map(|v| v as i16)).collect() };
    let shifts = whole(shifts);
    let (first, _) = sba::roll_balance(&folder, &pictures, &dpi, None, Some([r, g, b]), None).unwrap();

    let mut wrong = Vec::new();
    let mut compared = [frames, 0, 0];
    let mut seen = vec![false; frames];

    // The DLL builds the roll's LUTs again for each picture; without a FOS they change nothing.
    let ours: Vec<u16> = match &luts {
        Some(l) => l.iter().flatten().copied().collect(),
        None => (0..3).flat_map(|_| 0..4096).collect(),
    };
    assert_eq!(lines("scp").count(), if params.use_scp { frames } else { 0 });
    for l in lines("scp") {
        let real = u16s(&dir.join(field(l, "file")));
        assert_eq!(real.len(), ours.len());
        let n = real.iter().zip(&ours).filter(|(a, b)| a != b).count();
        if n > 0 {
            wrong.push(format!("SCP LUTs {}: {n} entries", field(l, "file")));
        }
    }

    // The balance runs on the pictures as given, and again after the SCP LUTs. This is the first round.
    let real: Vec<[i16; 3]> = lines("pref").map(|l| shorts(field(l, "shift"))).collect();
    assert_eq!(real.len(), 2 * frames);
    for (k, (real, ours)) in real.iter().zip(&whole(first)).enumerate() {
        if real != ours {
            wrong.push(format!("first round's shift of frame {}: ours {ours:?}, the DLL's {real:?}", k + 1));
        }
    }

    // The frame's shift, as the DLL hands it to the skin detection, and what that adds. The picture (after the
    // LUTs) says which frame it is.
    let mapped: Vec<Array3<i16>> = pictures.iter().map(|p| luts.as_ref().map_or_else(|| p.clone(), |l| scp::apply(p.view(), l))).collect();
    let hashes: Vec<u32> = mapped.iter().map(hash).collect();
    let skin = flesh::Flesh::read(&flesh::flesh_dir(repo)).unwrap();
    let files: Vec<&str> = log.lines().filter_map(|l| l.strip_prefix("  -> file=")).collect();
    assert_eq!((lines("flesh").count(), files.len()), (frames, frames));
    for (l, file) in lines("flesh").zip(files) {
        let picture = u32::from_str_radix(field(l, "hash"), 16).unwrap();
        let Some(k) = hashes.iter().position(|&h| h == picture) else {
            wrong.push(format!("the DLL's picture after the LUTs is none of ours: {l}"));
            continue;
        };
        assert!(!std::mem::replace(&mut seen[k], true), "{}: frame {} twice", dir.display(), k + 1);
        let shift = shorts(field(l, "sba"));
        if shift != shifts[k] {
            wrong.push(format!("shift of frame {}: ours {:?}, the DLL's {shift:?}", k + 1, shifts[k]));
        }
        let bytes = std::fs::read(dir.join(file)).unwrap();
        let f = |i: usize| f64::from_le_bytes(bytes[8 * i..8 * i + 8].try_into().unwrap());
        let s = |i: usize| i16::from_le_bytes([bytes[0x30 + 2 * i], bytes[0x31 + 2 * i]]);
        let real = flesh::FleshResult { shift: [s(0), s(1), s(2)], mean: f(0), weight: f(1), fraction: f(2) };
        let ours = skin.analyze(mapped[k].view(), shift).unwrap();
        if ours != real {
            wrong.push(format!("skin of frame {}: ours {ours:?}, the DLL's {real:?}", k + 1));
        }
        compared[1] += 1;
    }

    // Premium Color Path (mode 2): CNA, DRA and ContrastAdjust. CNA's picture has the shifts in it already, and
    // the DLL's noise reduction and lens falloff.
    let n = if mode == 2 { frames } else { 0 };
    assert_eq!([lines("cna").count(), lines("dra").count(), lines("contrast").count()], [n; 3]);
    let tone = cna::Cna::from_dpi(&read_dpi(&cna::cna_dpi(repo)).unwrap()).unwrap();
    let range = dra::Dra::from_dpi(&read_dpi(&dra::dra_dpi(repo)).unwrap()).unwrap();
    let limits = contrast::Settings::from_dpi(&read_dpi(&contrast::contrast_dpi(repo)).unwrap()).unwrap();
    for (k, ((c, d), s)) in lines("cna").zip(lines("dra")).zip(lines("contrast")).enumerate() {
        let picture = u16s(&dir.join(field(c, "infile"))).into_iter().map(|v| v as i16).collect();
        let picture = Array3::from_shape_vec((h, w, 3), picture).unwrap();
        let ours = tone.analyze(picture.view(), shorts(field(c, "shifts"))).unwrap();
        if ours.lut != curve(&dir.join(field(c, "file"))) || ours.elmo != (field(c, "elmo") == "1") {
            wrong.push(format!("CNA of frame {}", k + 1));
        }
        let (after, clip) = range.lut(&ours.lum, &ours.edge, &ours.lut);
        if after != curve(&dir.join(field(s, "infile"))) || format!("{},{}", clip.0, clip.1) != field(d, "range") {
            wrong.push(format!("DRA of frame {}", k + 1));
        }
        let (held, _) = limits.constrain(&after, field(s, "ucp").parse().unwrap(), field(s, "aggr").parse().unwrap());
        if held != curve(&dir.join(field(s, "file"))) {
            wrong.push(format!("ContrastAdjust of frame {}", k + 1));
        }
        compared[2] += 1;
    }
    (wrong, compared)
}

#[test]
fn psi3_matches_the_real_dll() {
    let Some(dir) = std::env::var_os("PAKON_PSI3_REAL") else { return };
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    // Any of a capture's files makes a folder a roll, so that half a capture fails and is not passed over.
    let is_roll = |p: &std::path::PathBuf| ["roll.txt", "log.txt", "frame_01.u16"].iter().any(|f| p.join(f).is_file());
    let mut rolls: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).filter(is_roll).collect();
    rolls.sort();
    let mut all = Vec::new();
    let mut total = [0; 3];
    for roll in rolls {
        let name = roll.file_name().unwrap().to_string_lossy().into_owned();
        let (wrong, [frames, skin, tones]) = compare(&repo, &roll);
        eprintln!("{name}: {frames} frames, {skin} skin results, {tones} tone curves, {} differences", wrong.len());
        total.iter_mut().zip([frames, skin, tones]).for_each(|(t, n)| *t += n);
        all.extend(wrong.into_iter().map(|w| format!("{name}: {w}")));
    }
    assert!(all.is_empty(), "{} differences from the real DLL:\n{}", all.len(), all.join("\n"));
    assert!(total[0] >= 36 && total[1] == total[0] && total[2] > 0, "too little in {}: {total:?}", Path::new(&dir).display());
}
