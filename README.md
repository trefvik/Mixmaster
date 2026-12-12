# Mixmaster

Mini-mastering of recorded DJ mixes on macOS. Drop a recording in, get an analysis as a starting point, and adjust it yourself until it sounds right. A whole night can be split into one file per DJ set.

The icon is a stand mixer. The two beaters are two records being blended.

![The main window](design/screenshot.png)

## What it does

A recording opens with every module off, so nothing changes the sound until you turn it on. The lamp of a module that has something to suggest breathes: clicks or howls found, bass leaning more than 1 dB to one side somewhere, an EQ curve, parts drawn, or a mix more than half a dB from the loudness target. Turned on, a module starts where the analysis would set it.

- **Clicks:** repairs short clicks from vinyl damage by filling them in from the audio around them. Each click is judged against the audio around it, so the sharp start of a hi-hat does not count as damage. LISTEN plays only what is removed.
- **Feedback:** finds howls, where the sound from the speakers into the stylus takes off and sings at one pitch, and cuts each one with narrow notches that follow its pitch, in both channels and only while it lasts. Each howl is marked on the timeline and can be switched off on its own. LISTEN plays only what is removed.
- **Balance:** corrects differences in level and phase between the left and right channel, per period and per frequency. Made for skewed balance from stylus and cartridge, and for larger faults in one channel.
- **EQ:** an equaliser for the whole mix, or for one set. Bells, shelves and cuts from 6 to 48 dB per octave, drawn over the spectrum of the recording. It starts with a low cut at 20 Hz, which takes the place of the old Rumble module. The knob sets how much of the curve is used.
- **Normalize:** evens out differences in loudness from track to track, by an adjustable amount.
- **Parts:** a stretch of the recording, often one track, with its own gain and its own EQ. Each part fades in and out over ramps of its own length, so it follows a mix from one record into the next. Parts may overlap; where they do, both apply.
- **Loudness:** lifts the whole mix to a target in LUFS, with a limiter and a ceiling in dBTP. The FOR dropdown sets both for a platform: −14 LUFS for SoundCloud (the default), Mixcloud, YouTube, Spotify, Tidal and Amazon, −15 for Deezer and −16 for Apple Music, all at −1 dBTP. Only Spotify publishes its number; the others are the levels mastering guides measure, and SoundCloud and Mixcloud get −14 since it is safe whether they turn mixes down or not.
- **A/B:** switch between original and processed at matched loudness.
- **Nights and sets:** open all the files a recorder split the night into, and they are joined into one timeline without a gap. Mark each DJ's set, give the full recording its date, promoter and location and each set its artist, and export one file per set. Each set fades in and out, is measured and lifted to the loudness target on its own, and either follows the full recording's settings or has its own.
- **Export:** WAV, AIFF or FLAC in 16 or 24 bit, MP3 or AAC at 192, 256 or 320 kbps. Loudness is measured in a first pass, so the target is hit. Sets are named `2026-11-28 Artist @ Promoter, Location` and tagged with artist, title, album and date.

Nothing happens to the audio automatically. The analysis puts the knobs in a starting position, and everything can be switched off, adjusted and compared. The settings, details and sets are saved next to the (first) audio file as `<filename>.mixmaster.json`. The original is never touched.

## Signal path

One serial chain, the same in playback and export. The analysis reads the recording once, and every step takes its settings from it.

![The signal path](design/signal-path.svg)

The order is fixed. Clicks and feedback are found in the original recording, so they are repaired first, while the audio still matches what was measured, and before the limiter, which they would otherwise drive. The limiter is last, since it is the only step that reacts to level. Balance, EQ, Normalize, Parts and Loudness are plain gains per frequency and over time, so their order makes no difference to the sound. It matters for what is measured: Normalize measures after the EQ and before the parts, so it never undoes a part, and Loudness measures after everything.

The EQ's filters are matched to the analog shapes the display draws, and run with minimum phase in the time domain, so nothing rings before a transient. Bells and shelves are within 0.1 dB of the curve below 10 kHz and within a quarter of a dB up to 16 kHz, where any filter of this order bends towards Nyquist. A part with gain pushes harder into the limiter when the loudness target is high, so the limiter takes some of its lift; the LIM meter shows when.

A plays the original through the same limiter, lifted to the same loudness when MATCH LOUDNESS is on. LISTEN in Clicks and Feedback plays what the step takes away instead of the result.

## Usage

- Drop a file in the window or on the app icon, press OPEN, or choose Mixmaster under Open With in Finder. WAV, FLAC, MP3, M4A and AIFF. Drop or pick all parts of a split recording at once; they are played in name order and must have the same sample rate. Opening the first part of a saved recording opens all of its parts again.
- Drag a knob to adjust. Hold Shift for fine adjustment. Double-click resets.
- Cmd-Z undoes and Shift-Cmd-Z redoes, also under Edit. A step is a whole drag, or a pause in typing. Knobs, EQ bands, sets, parts, howls and the details all go back; A/B, LISTEN and MATCH LOUDNESS do not, since they are how you listen, not what you made.
- Space plays and pauses. A and B switch between original and processed, Tab toggles.
- The arrow keys jump 10 seconds, or one minute with Shift. Click the timeline to jump.
- Modules that are off fold down, and the row scrolls sideways when it does not fit.
- Howls are marked along the top of the timeline. Click one to switch its cut off or on.
- Scroll or pinch on the timeline to zoom around the pointer, scroll sideways to pan. `=` and `-` zoom around the playhead, `0` shows the whole recording, and so do the − = + keys at the right end of the row above the timeline. Dashed lines mark where one file ends and the next begins.
- Parts live in the strip under the curves. Drag in the strip to make one, drag it to move it, drag its bottom corners to move its ends and its top corners to set how long it takes to fade in and out. The knob in PARTS is its gain, and ‹ › step from part to part. Backspace removes the selected part.
- FULL VIEW in EQ or PARTS, or a click on their curve, opens the EQ over the timeline and tray. Drag on an empty spot to make a band: a bell in the middle, a shelf below 40 Hz and above 15 kHz, and the pointer shows which before you click. Double-click below 40 Hz or above 15 kHz for a low or high cut. Drag a band for frequency and gain, scroll over it for Q or slope, Shift for fine adjustment, Alt-click to switch it off, double-click to swap shelf and cut or put a bell back to 0 dB, and Backspace to delete it. The strip under the graph has a number for each band, with the selected one black, and the selected band's shape and values; drag a value up or down to change it, or click + for a new band. A part's view shows the part's spectrum filled and the set around it dashed. DONE or Esc goes back to the mix.
- SPLIT INTO SETS makes the first set, and `+ NEXT SET` adds one from where the last one ends. Drag its edges on the timeline; they snap to the playhead and to other sets, Alt drags freely. With a set selected, `I` and `O` put its start and end at the playhead, and `[` and `]` jump to them. Sets may overlap, so a handover can be in both files.
- FULL RECORDING is the first chip, and its card in the tray holds the date, promoter and location; with a set selected the card holds its artist and fades. Turning a knob while a set is selected gives that set its own settings (a dot on its chip); FOLLOW FULL in the card makes it follow the full recording again.
- The button next to EXPORT picks format and quality. The choice is remembered for next time. With sets, EXPORT asks for a folder and writes one file per set; without sets it writes the whole recording as before.
- Mixmaster → Check for Updates… fetches a newer version, installs it and restarts the app. The open mix comes back where it was, with the playhead, zoom and selection; undo history starts over. If the update did not change how audio is read and analysed, the mix is back at once instead of being analysed again.

## Install

With [Homebrew](https://brew.sh):

```
brew install --cask trefvik/mixmaster/mixmaster
```

The cask removes the quarantine flag after installing, so macOS opens the app without asking for approval.

A built app is also available under Releases on GitHub, as a DMG that runs on Macs with Apple silicon and on Intel Macs. Open it and drag Mixmaster to Applications. The app is not signed by Apple. The first time, it has to be approved under System Settings → Privacy & Security, or with `xattr -dr com.apple.quarantine /Applications/Mixmaster.app`.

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
cargo run --release -p mixmaster-core --bin mm -- render recording.wav master.wav '{"normalize_on":true}'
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
  - `analysis.rs`: one pass over the file. Power and cross-spectrum per channel in third-octave bands for every 5 s, the spectrum in 1/24-octave bands for the EQ's display, loudness per 100 ms, and click and howl candidates.
  - `clicks.rs`: finds clicks with a prediction model in both directions, and fills them in with least-squares AR interpolation.
  - `howl.rs`: finds feedback howls as narrow, one-sided tones in long FFT frames, and cuts them with notches that measure the howl's height as they play.
  - `curves.rs`: from measured difference to correction in level and phase.
  - `eq.rs`: the EQ's bands and the filters that play them, matched to analog shapes, and how a part fades its bands in and out.
  - `params.rs`: the settings and the parts, and everything the audio chain needs derived from them. Only reads the analysis, so it runs every time a knob moves. A span measures loudness and fades for one set.
  - `night.rs`: the night, its sets and their details. Which settings play where, the view put together from the sets, and file names and tags.
  - `chain.rs`: the audio chain. The same code in playback and export.
  - `export.rs`: the export, of the whole recording or one set. WAV and MP3 are written directly, MP3 with a built-in LAME. AIFF, FLAC and AAC go via a temporary WAV and `afconvert`, which ships with macOS. 16 bit gets dither. Tags are written with lofty.
  - `pcm.rs`: decodes one file, or all parts of a split recording one after the other, into one cache on disk.
  - `limiter.rs`, `loudness.rs`.
- `src-tauri/`: the app shell. `engine.rs` plays back in real time, `lib.rs` holds the commands the UI calls and keeps the open session through an update, `update.rs` is the update from the app menu.
- `ui/`: the UI in plain HTML, CSS and JavaScript. The modules have a fixed height, and the timeline takes the rest. The window's maximum and minimum height are set in `src-tauri/tauri.conf.json` and must follow if the modules change height.
- `scripts/release.sh`: builds the universal release, with the DMG and a signed update. `scripts/notices.py` writes the third-party notices.
- `design/`: the icon, the background of the DMG window, and the scripts that draw them, plus the screenshot and the signal path in this README. The background is written to `src-tauri/dmg/`.

## Third-party licences

The app is built with open source packages, among them LAME for MP3. Their licences are in [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt), which is also inside the app. Regenerate the file with `python3 scripts/notices.py` when dependencies change.
