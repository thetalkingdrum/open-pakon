# One-LED test

Measures how much light from each LED ends up in each CCD channel. The
scanner lights red, green and blue one at a time and reads all three channels
with its own CCD.

It takes about a minute per run, with no film and with the motor stopped. It
sends only what a normal light calibration sends, and it writes nothing to the
scanner's EEPROM.

## Before you start

- **Put the scanner back in its normal state:** film transport refitted,
  anything placed over the light board removed, covers on.
- **No film in the scanner.**
- **Know where your EEPROM archive is.** OpenPakon saves it the first time it
  sees the scanner. Use the archive of the scanner you are testing. The
  command checks the model, but not the serial number.

## 1. Build

This needs Rust from [rustup](https://rustup.rs), on macOS or Linux.

```sh
git clone -b one-led-test https://github.com/thetalkingdrum/open-pakon.git open-pakon-one-led
cd open-pakon-one-led/rust
cargo build --release -p pakon-cli
```

Run everything below from this `rust` folder.

## 2. Load the firmware

Switch the scanner on, and load the firmware in OpenPakon as usual. Then quit
OpenPakon, so that it does not use the scanner during the test.

You can also load it from here:

```sh
./target/release/pakon_probe --load-firmware-hex ../firmware/PknLdr.hex ../firmware/Pakon7.hex
```

## 3. Point to your EEPROM archive

For `#16402` on a Mac:

```sh
EEPROM="$(ls -d "$HOME/Library/Application Support/Pakon/eeprom/F135PLUS-16402-"* | tail -1)"
echo "$EEPROM"
```

It should print one folder. The archives are in `~/.local/share/pakon/eeprom`
on Linux, and in `backups/eeprom` of the checkout if you run OpenPakon from
source.

## 4. Run the test

Use the same terminal window, and run these in order:

```sh
./target/release/pakon_replay --one-led ~/one-led-16402-ir-off.json --ir off --eeprom-dir "$EEPROM"
```

```sh
./target/release/pakon_replay --one-led ~/one-led-16402-ir-on.json --ir on --eeprom-dir "$EEPROM"
```

```sh
./target/release/pakon_replay --one-led ~/one-led-16402-ir-off-repeat.json --ir off --eeprom-dir "$EEPROM"
```

The first run matters most. It uses the same mode as the LED spectra measured
on `#16402`. The second shows the effect of the higher LED currents, and the
third shows how well the test repeats.

Each run waits for the lamp, calibrates, and ends with `teardown: OK`.

**To stop a run, switch the scanner off.** Do not use Ctrl-C, because it can
leave the LEDs on.

## 5. Check and send

- The first line says `serial 16402`. That comes from the archive folder, not
  from the connected scanner, so it shows whether you picked the right archive.
- With infrared off, the calibrated currents are close to 3 / 7 / 6
  (red / green / blue), the values the spectra were measured at.
- The `sum` column is within about 2% of 100%.

Please send the three JSON files and the text the command printed. The files
hold the serial number, the calibration values and the CCD readings, and
nothing about your computer.

## If something goes wrong

| Message | What to do |
|---|---|
| The scanner is not found, or cannot be claimed | Check that the firmware is loaded and that OpenPakon is closed |
| `insufficient light` | Check that nothing covers the light board. If it happens again, stop and send the output |
| A lamp fault | Stop and send the output. Do not use `--ignore-lamp` |

## Results so far

Green light in the blue channel:

| Scanner | IR on | IR off |
|---|---|---|
| `#5963` (F-135+) | 52% | 42% |
| `#17157` (F-135+) | 41% | 36% |
| `#2233` (F-135) | 16% | 15% |
| `#16402` (F-135+), predicted | about 39–42% | 33% |

The `#16402` prediction with infrared off uses its measured LED spectra and the
KLI-2113 datasheet's Gen1 filter curves. The infrared-on figure is a rougher
estimate from the shift seen on the other two F-135+ units.
