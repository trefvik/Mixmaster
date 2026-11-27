# Mixmaster

Mini-mastering of recorded DJ mixes on macOS. Drop a recording in, get an analysis as a starting point, and adjust it yourself until it sounds right.

The icon is a stand mixer. The two beaters are two records being blended.

![The main window](design/screenshot.png)

## What it does

- **Balance:** corrects differences in level and phase between the left and right channel, per period and per frequency. Made for skewed balance from stylus and cartridge, and for larger faults in one channel.
- **Level:** evens out differences in loudness from track to track, by an adjustable amount.
- **Loudness:** lifts the whole mix to a target in LUFS, with a limiter and a ceiling in dBTP.
- **Rumble:** cuts the very lowest end below a chosen frequency.
- **A/B:** switch between original and processed at matched loudness.
- **Export:** WAV, AIFF or FLAC in 16 or 24 bit, MP3 or AAC at 192, 256 or 320 kbps. Loudness is measured in a first pass, so the target is hit.

Click and hum removal are not built yet.

Nothing happens to the audio automatically. The analysis puts the knobs in a starting position, and everything can be switched off, adjusted and compared. The settings are saved next to the audio file as `<filename>.mixmaster.json`. The original is never touched.

## Usage

- Drop a file in the window or press OPEN. WAV, FLAC, MP3, M4A and AIFF.
- Drag a knob to adjust. Hold Shift for fine adjustment. Double-click resets.
- Space plays and pauses. A and B switch between original and processed, Tab toggles.
- The arrow keys jump 10 seconds, or one minute with Shift. Click the timeline to jump.
- The button next to EXPORT picks format and quality. The choice is remembered for next time.

## Install

A built app is available under Releases on GitHub, for Macs with Apple silicon. The app is not signed by Apple. The first time, it has to be approved under System Settings → Privacy & Security, or with `xattr -dr com.apple.quarantine Mixmaster.app`.

## Build and run

Requires Rust, Node and the Xcode Command Line Tools.

```sh
npm install
npm run dev      # development
npm run build    # produces target/release/bundle/macos/Mixmaster.app
cargo test -p mixmaster-core
```

The core can also be run without the app:

```sh
cargo run --release -p mixmaster-core --bin mm -- analyse recording.wav
cargo run --release -p mixmaster-core --bin mm -- render recording.wav master.wav '{"level_on":true}'
cargo run --release -p mixmaster-core --bin mm -- render recording.wav master.mp3 '{}' 320
```

`mm render` picks the format from the file extension: wav, aiff, flac, mp3 or m4a. The last argument is bit depth for WAV, AIFF and FLAC, and kbps for MP3 and AAC.

## Structure

- `core/`: analysis and audio chain in Rust, with no UI and no audio device.
  - `analysis.rs`: one pass over the file. Power and cross-spectrum per channel in third-octave bands for every 5 s, and loudness per 100 ms.
  - `curves.rs`: from measured difference to correction in level and phase.
  - `params.rs`: the settings, and everything the audio chain needs derived from them. Only reads the analysis, so it runs every time a knob moves.
  - `chain.rs`: the audio chain. The same code in playback and export.
  - `export.rs`: the export. WAV and MP3 are written directly, MP3 with a built-in LAME. AIFF, FLAC and AAC go via a temporary WAV and `afconvert`, which ships with macOS. 16 bit gets dither.
  - `limiter.rs`, `loudness.rs`, `pcm.rs`.
- `src-tauri/`: the app shell. `engine.rs` plays back in real time, `lib.rs` holds the commands the UI calls.
- `ui/`: the UI in plain HTML, CSS and JavaScript. The modules have a fixed height, and the timeline takes the rest. The window's maximum and minimum height are set in `src-tauri/tauri.conf.json` and must follow if the modules change height.
- `design/`: the icon and the script that draws it.
