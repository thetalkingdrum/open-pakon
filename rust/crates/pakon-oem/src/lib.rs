//! The OEM image code under Unicorn (ports `tools/oem_dice.py` and
//! `tools/oem_sba.py`): Applied Science Fiction's Digital ICE
//! (`oem/DMLDICELib.dll`), which the app runs, and the analyses of Kodak's Ansel (`oem/PakonIMAu.dll`, and
//! PSI 2.4's: scene balance, flesh, CNA, DRA, ContrastAdjust), which only the tests run, to check the Rust
//! ports in `pakon_image::ansel` against. 32-bit x86, run in an emulator with stubbed imports.
//! Running them is for interoperability; the DLLs stay as shipped.

pub mod cna;
pub mod contrast;
pub mod dice;
pub mod dra;
mod emu;
pub mod flesh;
pub mod kcdfs;
pub mod pe;
mod pfd;
pub mod sba;
