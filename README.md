# Mixmaster

Mini-mastering of recorded DJ mixes on macOS. Drop a recording in, get an analysis as a starting point, and adjust it yourself until it sounds right. A whole night can be split into one file per DJ set.

The icon is a stand mixer. The two beaters are two records being blended.

![The main window](design/screenshot.png)

## What it does

- **Clicks:** repairs short clicks from vinyl damage by filling them in from the audio around them. Each click is judged against the audio around it, so the sharp start of a hi-hat does not count as damage. LISTEN plays only what is removed.
- **Feedback:** finds howls, where the sound from the speakers into the stylus takes off and sings at one pitch, and cuts each one with narrow notches that follow its pitch, in both channels and only while it lasts. Each howl is marked on the timeline and can be switched off on its own. LISTEN plays only what is removed.
- **Rumble:** cuts the very lowest end below a chosen frequency.
- **Balance:** corrects differences in level and phase between the left and right channel, per period and per frequency. Made for skewed balance from stylus and cartridge, and for larger faults in one channel.
- **Level:** evens out differences in loudness from track to track, by an adjustable amount.
- **Loudness:** lifts the whole mix to a target in LUFS, with a limiter and a ceiling in dBTP. The FOR dropdown sets both for a platform: −14 LUFS for SoundCloud (the default), Mixcloud, YouTube, Spotify, Tidal and Amazon, −15 for Deezer and −16 for Apple Music, all at −1 dBTP. Only Spotify publishes its number; the others are the levels mastering guides measure, and SoundCloud and Mixcloud get −14 since it is safe whether they turn mixes down or not.
- **A/B:** switch between original and processed at matched loudness.
- **Nights and sets:** open all the files a recorder split the night into, and they are joined into one timeline without a gap. Mark each DJ's set, give the night its date, promoter and location and each set its artist, and export one file per set. Each set fades in and out, is measured and lifted to the loudness target on its own, and either follows the night's settings or has its own.
- **Export:** WAV, AIFF or FLAC in 16 or 24 bit, MP3 or AAC at 192, 256 or 320 kbps. Loudness is measured in a first pass, so the target is hit. Sets are named `2026-11-28 Artist @ Promoter, Location` and tagged with artist, title, album and date.

Nothing happens to the audio automatically. The analysis puts the knobs in a starting position, and everything can be switched off, adjusted and compared. The settings, details and sets are saved next to the (first) audio file as `<filename>.mixmaster.json`. The original is never touched.

## Signal path

One serial chain, the same in playback and export. The analysis reads the recording once, and every step takes its settings from it.

![The signal path](design/signal-path.svg)

The order is fixed. Clicks and feedback are found in the original recording, so they are repaired first, while the audio still matches what was measured, and before the limiter, which they would otherwise drive. The limiter is last, since it is the only step that reacts to level. Rumble, Balance, Level and Loudness are plain gains per frequency and over time, so their order makes no difference.

A plays the original through the same limiter, lifted to the same loudness when MATCH LOUDNESS is on. LISTEN in Clicks and Feedback plays what the step takes away instead of the result.

## Usage

- Drop a file in the window or press OPEN. WAV, FLAC, MP3, M4A and AIFF. Drop or pick all parts of a split recording at once; they are played in name order and must have the same sample rate. Opening the first part of a saved night opens all of its parts again.
- Drag a knob to adjust. Hold Shift for fine adjustment. Double-click resets.
- Space plays and pauses. A and B switch between original and processed, Tab toggles.
- The arrow keys jump 10 seconds, or one minute with Shift. Click the timeline to jump.
- Modules that are off fold down, and the row scrolls sideways when it does not fit.
- Howls are marked along the top of the timeline. Click one to switch its cut off or on.
- Scroll or pinch on the timeline to zoom around the pointer, scroll sideways to pan. `=` and `-` zoom around the playhead, `0` shows the whole night. Dashed lines mark where one file ends and the next begins.
- `+ SET` adds a set from where the last one ends. Drag its edges on the timeline; they snap to the playhead and to other sets, Alt drags freely. With a set selected, `I` and `O` put its start and end at the playhead, and `[` and `]` jump to them. Sets may overlap, so a handover can be in both files.
- The first card in the tray holds the night's date, promoter and location, or the selected set's artist and fades. Turning a knob while a set is selected gives that set its own settings (a dot on its chip); NIGHT in the card makes it follow the night again.
- The button next to EXPORT picks format and quality. The choice is remembered for next time. With sets, EXPORT asks for a folder and writes one file per set; without sets it writes the whole recording as before.
- Mixmaster → Check for Updates… fetches a newer version, installs it and restarts the app.

## Install

A built app is available under Releases on GitHub, as a DMG that runs on Macs with Apple silicon and on Intel Macs. Open it and drag Mixmaster to Applications. The app is not signed by Apple. The first time, it has to be approved under System Settings → Privacy & Security, or with `xattr -dr com.apple.quarantine /Applications/Mixmaster.app`.

That is only needed for the first install. From 0.4.0 the app updates itself from the menu, and an update needs no new approval. Versions before 0.4.0 have to be replaced by hand once.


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
cargo run --release -p mixmaster-core --bin mm -- sets REC_001.WAV.mixmaster.json out/ flac 24  # every set of a saved night
cargo run --release -p mixmaster-core --bin mm -- clicks recording.wav      # what the click detector finds
cargo run --release -p mixmaster-core --bin mm -- repairtest recording.wav  # how well gaps are filled in
MIN_ASYM=11 cargo run --release -p mixmaster-core --bin mm -- howls recording.wav  # feedback howls found
```

A release is built with `scripts/release.sh "What is new"`. It builds one universal app for Apple silicon and Intel, which needs `rustup target add x86_64-apple-darwin` once. It needs the update signing key, which is not in the repo, and leaves the files for the GitHub release in `target/release-files/`: the DMG, the signed update and `latest.json`.

`mm render` picks the format from the file extension: wav, aiff, flac, mp3 or m4a. The last argument is bit depth for WAV, AIFF and FLAC, and kbps for MP3 and AAC.

## Structure

- `core/`: analysis and audio chain in Rust, with no UI and no audio device.
  - `analysis.rs`: one pass over the file. Power and cross-spectrum per channel in third-octave bands for every 5 s, loudness per 100 ms, and click and howl candidates.
  - `clicks.rs`: finds clicks with a prediction model in both directions, and fills them in with least-squares AR interpolation.
  - `howl.rs`: finds feedback howls as narrow, one-sided tones in long FFT frames, and cuts them with notches that measure the howl's height as they play.
  - `curves.rs`: from measured difference to correction in level and phase.
  - `params.rs`: the settings, and everything the audio chain needs derived from them. Only reads the analysis, so it runs every time a knob moves. A span measures loudness and fades for one set.
  - `night.rs`: the night, its sets and their details. Which settings play where, the view put together from the sets, and file names and tags.
  - `chain.rs`: the audio chain. The same code in playback and export.
  - `export.rs`: the export, of the whole recording or one set. WAV and MP3 are written directly, MP3 with a built-in LAME. AIFF, FLAC and AAC go via a temporary WAV and `afconvert`, which ships with macOS. 16 bit gets dither. Tags are written with lofty.
  - `pcm.rs`: decodes one file, or all parts of a split recording one after the other, into one cache on disk.
  - `limiter.rs`, `loudness.rs`.
- `src-tauri/`: the app shell. `engine.rs` plays back in real time, `lib.rs` holds the commands the UI calls, `update.rs` is the update from the app menu.
- `ui/`: the UI in plain HTML, CSS and JavaScript. The modules have a fixed height, and the timeline takes the rest. The window's maximum and minimum height are set in `src-tauri/tauri.conf.json` and must follow if the modules change height.
- `scripts/release.sh`: builds the universal release, with the DMG and a signed update. `scripts/notices.py` writes the third-party notices.
- `design/`: the icon, the background of the DMG window, and the scripts that draw them. The background is written to `src-tauri/dmg/`.

## Third-party licences

The app is built with open source packages, among them LAME for MP3. Their licences are in [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt), which is also inside the app. Regenerate the file with `python3 scripts/notices.py` when dependencies change.
