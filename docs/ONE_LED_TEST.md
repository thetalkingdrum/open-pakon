# One-LED test

Measures how much light from each LED ends up in each CCD channel. The
scanner lights red, green and blue one at a time and reads all three channels
with its own CCD. It works on the F-135 and the F-135+.

It takes about a minute per run, with no film and with the motor stopped. It
sends only what a normal light calibration sends, and it writes nothing to the
scanner's EEPROM.

## Before you start

- **Scanner in its normal state:** film transport fitted, nothing placed over
  the light board, covers on.
- **No film in the scanner.**
- **An EEPROM archive of this scanner.** OpenPakon saves one the first time it
  sees the scanner. The command checks the model, but not the serial number,
  so make sure that you use the right archive.

## 1. Build

This needs Rust from [rustup](https://rustup.rs), on macOS or Linux.

```sh
git clone -b one-led-test https://github.com/thetalkingdrum/open-pakon.git open-pakon-one-led
cd open-pakon-one-led/rust
cargo build --release -p pakon-cli
```

Run everything below from this `rust` folder, in the same terminal window.

## 2. Load the firmware

Switch the scanner on, and load the firmware in OpenPakon as usual. Then quit
OpenPakon, so that it does not use the scanner during the test.

You can also load it from here:

```sh
./target/release/pakon_probe --load-firmware-hex ../firmware/PknLdr.hex ../firmware/Pakon7.hex
```

## 3. Point to your EEPROM archive

Put your scanner's serial number in the first line. On a Mac:

```sh
SERIAL=12345
EEPROM="$(ls -d "$HOME/Library/Application Support/Pakon/eeprom/"*"-$SERIAL-"* | tail -1)"
echo "$EEPROM"
```

It should print one folder with your serial number in its name. The archives
are in `~/.local/share/pakon/eeprom` on Linux, and in `backups/eeprom` of the
checkout if you run OpenPakon from source.

## 4. Run the test

Run these in order:

```sh
./target/release/pakon_replay --one-led ~/one-led-$SERIAL-ir-off.json --ir off --eeprom-dir "$EEPROM"
```

```sh
./target/release/pakon_replay --one-led ~/one-led-$SERIAL-ir-on.json --ir on --eeprom-dir "$EEPROM"
```

```sh
./target/release/pakon_replay --one-led ~/one-led-$SERIAL-ir-off-repeat.json --ir off --eeprom-dir "$EEPROM"
```

The first two show both scan modes. With infrared on, the F-135+ drives its
LEDs at higher currents, and that changes the result. The third run shows how
well the test repeats.

Each run waits for the lamp, calibrates, and ends with `teardown: OK`.

**To stop a run, switch the scanner off.** Do not use Ctrl-C, because it can
leave the LEDs on.

## 5. Check and share

- The first line shows your serial number. It comes from the archive folder,
  not from the connected scanner, so it shows whether you picked the right
  archive.
- The `sum` column is within about 2% of 100%.
- The two infrared-off runs agree to within about one point.

The result is the line `green LED in the blue channel`. To share a test, send
the three JSON files and the text the command printed. The JSON files hold the
serial number, the date, the calibration values and the CCD readings. The
printed text also shows where the files were saved, which can include your user
name.

## If something goes wrong

| Message | What to do |
|---|---|
| `no Pakon scanner found`, or the interface cannot be claimed | Check that the firmware is loaded and that OpenPakon is closed |
| `insufficient light` | Check that nothing covers the light board. If it happens again, stop and send the output |
| A lamp fault | Stop and send the output. Do not use `--ignore-lamp` |

## Results so far

Green light in the blue channel, December 2026:

| Scanner | IR on | IR off |
|---|---|---|
| `#5963` (F-135+) | 52% | 42% |
| `#17157` (F-135+) | 41% | 36% |
| `#16402` (F-135+) | 36% | 31% |
| `#2233` (F-135) | 16% | 15% |

`#16402` is the only one of these with
[measured LED spectra](https://github.com/alibosworth/pakon-reference/blob/main/docs/resources/backlight-spectra.md).
Those spectra and the KLI-2113 datasheet's Gen1 filter curves predicted 33% with
infrared off, before the test was run.
