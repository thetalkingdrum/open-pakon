//! `calib::one_led_run` against a simulated F-135+ whose LEDs leak between
//! the CCD channels by known amounts: setup, light calibration, captures.

use std::path::Path;
use std::time::Duration;

use pakon_proto::lightcal::Film;
use pakon_scan::link::Link;
use pakon_scan::{calib, session, ScanError};

/// The fixture's calibration line (serial 16402, Base 16), and where its
/// scan window starts; the pixels before it are masked here.
const LINE_PX: usize = 2054;
const PX0: usize = 54;
const BLACK: f64 = 300.0;
const T: Duration = Duration::from_millis(100);

/// Counts per (current x duty / period), [channel][LED], LEDs R, G, B, IR.
type Response = [[f64; 4]; 4];

struct LedSim {
    response: Response,
    enable: u8,
    cur: [f64; 4],
    duty: [f64; 4],
    period: f64,
    pending: Vec<Vec<u8>>,
    /// Samples sent since the last re-arm.
    pos: usize,
    /// Every (enable, R, G, B, IR duty) set, in order.
    set: Vec<(u8, [f64; 4])>,
}

impl LedSim {
    fn new(response: Response) -> LedSim {
        LedSim { response, enable: 0, cur: [0.0; 4], duty: [0.0; 4], period: 1.0, pending: vec![], pos: 0, set: vec![] }
    }

    /// An LED's drive; the enable bits gate it.
    fn drive(&self, l: usize) -> f64 {
        let on = if l == 3 { self.enable & 2 != 0 } else { self.enable & 1 != 0 };
        if on { self.cur[l] * self.duty[l] / self.period } else { 0.0 }
    }

    fn level(&self, c: usize, px: usize) -> u16 {
        let lit = if px < PX0 { 0.0 } else { (0..4).map(|l| self.response[c][l] * self.drive(l)).sum() };
        ((BLACK + lit).min(65535.0) as u16) & !1
    }
}

impl Link for LedSim {
    fn send_cmd(&mut self, w: &[u8], _: Duration) -> Result<usize, ScanError> {
        let (ty, addr) = (w[0], w[2]);
        if ty == 2 && addr == 0x40 {
            let le = |i: usize| u16::from_le_bytes([w[5 + 2 * i], w[6 + 2 * i]]) as f64;
            match w[4] {
                0x80 => self.enable = w[5],
                0x81 => self.cur = [w[7], w[9], w[5], w[6]].map(f64::from),
                0x82 => {
                    self.duty = [le(2), le(4), le(0), le(1)];
                    self.period = le(5);
                    self.set.push((self.enable, self.duty));
                }
                _ => {}
            }
        }
        if ty == 2 && addr == 0x10 && w[4] == 0x84 {
            self.pos = 0;
        }
        // an F-135+: the Plus controllers answer the probe, the plain ones do not
        let status = u8::from(ty == 4 && (addr == 0x24 || addr == 0x46));
        self.pending.push(match ty {
            1 => {
                let n = w[3] as usize;
                [vec![1, (2 + n) as u8, addr, 0], vec![0; n]].concat()
            }
            3 => vec![3, 2, addr, 0],
            _ => vec![7, 2, addr, status],
        });
        Ok(w.len())
    }

    fn recv_cmd(&mut self, buf: &mut [u8], _: Duration) -> Result<usize, ScanError> {
        let r = self.pending.pop().ok_or(ScanError::Timeout)?;
        buf[..r.len()].copy_from_slice(&r);
        Ok(r.len())
    }

    fn recv_image(&mut self, buf: &mut [u8], _: Duration) -> Result<usize, ScanError> {
        let masked: [u16; 4] = std::array::from_fn(|c| self.level(c, 0));
        let lit: [u16; 4] = std::array::from_fn(|c| self.level(c, LINE_PX - 1));
        for b in buf.as_chunks_mut::<2>().0 {
            // the read starts 777 samples before a line
            let i = (self.pos + 4 * LINE_PX - 777) % (4 * LINE_PX);
            let (c, px) = if i < 3 * LINE_PX { (i % 3, i / 3) } else { (3, i - 3 * LINE_PX) };
            let v = if px < PX0 { masked[c] } else { lit[c] };
            *b = (v | u16::from(i == 0)).to_le_bytes();
            self.pos += 1;
        }
        Ok(buf.len())
    }

    fn control(&mut self, _: &pakon_usb::device::Control, _: Duration) -> Result<Vec<u8>, ScanError> {
        Ok(vec![])
    }
}

fn measure(response: Response) -> (LedSim, calib::Cal, Vec<calib::LedStep>, calib::LedShares, u32) {
    let mut sim = LedSim::new(response);
    let mut lines = Vec::new();
    let mut out = |l: &str| lines.push(l.to_string());
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../test/fixtures/eeprom/F135plus-16402");
    let e = session::load_eeprom_archive(&dir).expect("fixture");
    let s = session::setup_session(&mut sim, e, 16, true, T, &mut out).expect("setup");
    let cal = calib::light_cal_run(&mut sim, &s, T, Film::C41, true, None, &mut out);
    let cal = cal.unwrap_or_else(|e| panic!("calibration: {e}\n{}", lines.join("\n")));
    let mut out = |l: &str| lines.push(l.to_string());
    sim.set.clear();
    let steps = calib::one_led_run(&mut sim, &s, T, &cal, &mut out).expect("captures");
    let r = calib::led_shares(&steps, &cal).expect("all captures");
    (sim, cal, steps, r, s.eeprom.serial)
}

#[test]
fn finds_the_leak_it_is_given() {
    // blue sees green, green sees a little blue, red is clean; the IR LED
    // puts a few counts in R, G, B
    let response = [
        [41700.0, 0.0, 0.0, 8.0],
        [0.0, 17754.0, 4000.0, 6.0],
        [400.0, 6000.0, 60000.0, 6.0],
        [0.0, 0.0, 0.0, 18424.0],
    ];
    let (sim, cal, steps, r, serial) = measure(response);
    let drive: [f64; 4] = std::array::from_fn(|l| cal.cur[l] as f64 * cal.duty[l] as f64 / sim.period);
    for c in 0..3 {
        let all: f64 = (0..3).map(|l| response[c][l] * drive[l]).sum();
        for l in 0..3 {
            let want = response[c][l] * drive[l] / all;
            assert!((r.share[c][l] - want).abs() < 2e-4, "channel {c} LED {l}: {} for {want}", r.share[c][l]);
            assert!((r.range[c][l].1 - r.range[c][l].0).abs() < 1e-9, "a flat gate has no spread");
        }
        assert!((r.share[c].iter().sum::<f64>() - 1.0).abs() < 2e-4);
        assert_eq!(r.drift[c], 0.0);
    }
    assert!(r.share[2][1] > 0.2, "the test leak is a large one");
    let ir = r.ir_counts.expect("IR on");
    assert!((ir[0] - 8.0 * drive[3]).abs() <= 2.0, "{ir:?}");

    // one LED at a time, each at its calibrated duty, IR at its own
    let d = cal.duty.map(f64::from);
    let want = [
        (0x02, [0.0, 0.0, 0.0, d[3]]),
        (0x03, [d[0], 0.0, 0.0, d[3]]),
        (0x03, [0.0, d[1], 0.0, d[3]]),
        (0x03, [0.0, 0.0, d[2], d[3]]),
        (0x03, d),
        (0x02, [0.0, 0.0, 0.0, d[3]]),
    ];
    assert_eq!(sim.set, want);

    let j: serde_json::Value = serde_json::from_str(&calib::one_led_json(serial, "F-135+", 16, &cal, &steps, &r)).expect("valid JSON");
    assert_eq!(j["serial"], 16402);
    assert_eq!(j["steps"].as_array().unwrap().len(), 6);
    assert_eq!(j["steps"][2]["mean"][2].as_array().unwrap().len(), LINE_PX);
    assert!((j["share_channel_by_led"][2][1].as_f64().unwrap() - r.share[2][1]).abs() < 1e-5);
}

#[test]
fn no_leak_reads_zero() {
    let response = [[41700.0, 0.0, 0.0, 0.0], [0.0, 17754.0, 0.0, 0.0], [0.0, 0.0, 85170.0, 0.0], [0.0, 0.0, 0.0, 18424.0]];
    let (_, _, _, r, _) = measure(response);
    let want = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    for (got, want) in r.share.iter().flatten().zip(want.iter().flatten()) {
        assert!((got - want).abs() < 1e-9, "{:?}", r.share);
    }
}
