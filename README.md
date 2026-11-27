# Mixmaster

Minimastering av innspilte DJ-mikser på macOS. Slipp et opptak inn, få en analyse som forslag, og skru selv til det låter riktig.

Ikonet er en kjøkkenmaskin. De to vispene er to plater som blandes.

![Hovedvinduet](design/skjerm.png)

## Hva den gjør

- **Balanse:** retter forskjell i nivå og fase mellom venstre og høyre kanal, per periode og per frekvens. Laget for skjev balanse fra stift og pickup, og for større feil i én kanal.
- **Nivå:** jevner ut forskjeller i lydstyrke fra låt til låt, med justerbar mengde.
- **Loudness:** løfter hele miksen til et mål i LUFS, med limiter og tak i dBTP.
- **Rumble:** kutter det dypeste under en valgt frekvens.
- **A/B:** bytt mellom original og behandlet med lik lydstyrke.
- **Eksport:** WAV, AIFF eller FLAC i 16 eller 24 bit, MP3 eller AAC i 192, 256 eller 320 kbps. Loudness måles i et første pass, så målet treffes.

Klikk- og brumfjerning er ikke laget ennå.

Ingenting skjer automatisk med lyden. Analysen setter hjulene i en startposisjon, og alt kan slås av, skrus på og sammenlignes. Innstillingene lagres ved siden av lydfilen som `<filnavn>.mixmaster.json`. Originalen røres aldri.

## Bruk

- Slipp en fil i vinduet eller trykk ÅPNE. WAV, FLAC, MP3, M4A og AIFF.
- Dra i et hjul for å justere. Hold Shift for finjustering. Dobbeltklikk nullstiller.
- Mellomrom spiller og stopper. A og B bytter mellom original og behandlet, Tab veksler.
- Piltastene hopper 10 sekunder, med Shift ett minutt. Klikk i tidslinjen for å hoppe.
- Knappen ved siden av EKSPORT velger format og kvalitet. Valget huskes til neste gang.

## Installere

Ferdig bygget app ligger under Releases på GitHub, for Mac med Apple-brikke. Appen er ikke signert av Apple. Første gang må den godkjennes under Systeminnstillinger → Personvern og sikkerhet, eller med `xattr -dr com.apple.quarantine Mixmaster.app`.

## Bygge og kjøre

Krever Rust, Node og Xcode Command Line Tools.

```sh
npm install
npm run dev      # utvikling
npm run build    # lager target/release/bundle/macos/Mixmaster.app
cargo test -p mixmaster-core
```

Kjernen kan også kjøres uten appen:

```sh
cargo run --release -p mixmaster-core --bin mm -- analyse opptak.wav
cargo run --release -p mixmaster-core --bin mm -- render opptak.wav master.wav '{"level_on":true}'
cargo run --release -p mixmaster-core --bin mm -- render opptak.wav master.mp3 '{}' 320
```

`mm render` velger format ut fra filendelsen: wav, aiff, flac, mp3 eller m4a. Siste argument er bitdybde for WAV, AIFF og FLAC, og kbps for MP3 og AAC.

## Oppbygging

- `core/`: analyse og lydkjede i Rust, uten grensesnitt og uten lydenhet.
  - `analysis.rs`: én gjennomgang av filen. Effekt og kryss-spekter per kanal i tredjedelsoktaver for hver 5 s, og loudness per 100 ms.
  - `curves.rs`: fra målt forskjell til korreksjon i nivå og fase.
  - `params.rs`: innstillingene, og alt lydkjeden trenger utledet av dem. Leser bare analysen, så den kjøres hver gang et hjul flyttes.
  - `chain.rs`: lydkjeden. Samme kode i avspilling og eksport.
  - `export.rs`: eksporten. WAV og MP3 skrives direkte, MP3 med LAME som er bygget inn. AIFF, FLAC og AAC går via en midlertidig WAV og `afconvert`, som følger med macOS. 16 bit får dither.
  - `limiter.rs`, `loudness.rs`, `pcm.rs`.
- `src-tauri/`: appskallet. `engine.rs` spiller av i sanntid, `lib.rs` har kommandoene grensesnittet kaller.
- `ui/`: grensesnittet i ren HTML, CSS og JavaScript. Modulene har fast høyde, og tidslinjen tar resten. Vinduets største og minste høyde står i `src-tauri/tauri.conf.json` og må følge med hvis modulene endrer høyde.
- `design/`: ikonet og skriptet som tegner det.
