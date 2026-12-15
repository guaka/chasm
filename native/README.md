# Chasm Native

A keyboard-driven desktop tracker for internal audio and external MIDI. The Rust workspace runs independently of the web pages. On first launch it opens on **Glass Circuit**, a two-pattern demo that needs no samples, network connection or MIDI device.

## Run on macOS

Install Xcode Command Line Tools and Rust via rustup. Run from this directory so rustup selects the pinned 1.98.0 toolchain.

```sh
cargo run --locked --release -p chasm-desktop
```

For a standalone Apple Silicon app, build on an Apple Silicon Mac.

```sh
./bundle-macos.sh --release
open "target/release/Chasm Native.app"
```

The script generates the icon from `desktop/Chasm.png` and uses a local ad-hoc signature. Distribution signing and notarization are separate steps. Other platforms have a midir backend and have not been tested.

## Make a track

In **F2**, click a track name or note cell and choose **Sound** in the sidebar. Each track has its own sound settings. Choose **Video** for a clip and its soundtrack, then open **F9** to load it.

1. Press **Space** to hear pattern 00. Select **Song** to hear the full order. F5 restarts and F8 stops playback and previews.
2. Click **New** for an empty pattern. On track 00 set OCT to 2, STEP to 4, then tap Z four times. Each note triggers a kick and advances four rows. Use Home and Tab to move to the snare track.
3. On track 03 the Acid preset responds to slide and accent. Try Z, X and V. Set a note off with the semicolon key.
4. Select track 06. Press **F4**, search Openverse or select a local file, click a result to audition, then click **Load onto track 06**. Return to **F2** and enter C-4 on track 06 for original speed.
5. For hardware, select track 07, select a MIDI output and channel, and optionally set a program. **Test** auditions the instrument. Add notes on track 07. Clock goes to assigned outputs when enabled. The app can drive external devices even if the default audio output fails to open.
6. **F3** opens the mixer. Click a track name or FX cell to edit its insert chain. Use the arrows to reorder up to four effects. Drag volume, pan or sends and double-click to reset. Track meters show post-fader internal audio. Send A feeds a tempo-synced delay and B feeds a room reverb.
7. **F6** creates or duplicates patterns. Select a pattern and append it to the song, reorder positions with arrows or use Repeat. **WAV** renders one pass through the order and two seconds of release into a stereo 48 kHz, 16-bit file. Audio from external hardware is excluded.
8. Arrange visible layers in **F7**, then choose **MP4** next to **WAV**. This exports the scene without controls at 1280 × 720, 30 fps (H.264), with the same order, internal mix and two-second tail as WAV (stereo AAC at 192 kb/s). Export uses a snapshot, so you can keep editing. The status bar shows rendered time and a Cancel button. You need a compatible GPU and FFmpeg with libx264 and AAC (`brew install ffmpeg` on macOS). Leave space alongside the destination for temporary audio and video files.

### Editor reference

| Control | Action |
| --- | --- |
| Z S X D C V G B H N J M | Chromatic notes, starting on C |
| Q 2 W 3 E R 5 T 6 Y 7 U | Next octave |
| Arrows, Tab, Shift+Tab | Move by field or track |
| Shift + arrows, Copy, Paste | Select and copy rectangular blocks within the tracker |
| Cmd/Ctrl + scroll up/down | Transpose selected notes in semitones. Drag or Shift-select a block first. Undo restores the whole gesture. |
| Cmd/Ctrl + C, X, V, Z | Copy, cut, paste, undo pattern edits |
| Hold a note key | Repeat at the selected STEP after 320 ms, then every 75 ms. One undo restores the run. |
| Period in the note column | Clear only the note and advance by STEP. Hold to clear successive notes. |
| / or * | Lower or raise the octave (0–8). Minus and plus also work. |
| Delete or Backspace | Clear selection |
| Home, End, Page Up, Page Down | Navigate rows |
| F1 | Show keyboard and effect reference |
| Cmd/Ctrl + 1 through 9 | Invoke F1 through F9 without Fn |

**+** beside PAT duplicates the current pattern and selects the independent copy. Use **F6 → + New** for a blank pattern. Neither action adds a song step. Pasting notes keeps the destination sound. Older and imported songs retain their existing note assignments. If the sidebar shows **Shared sound**, edits apply to all notes using that sound.

Track, row and pattern IDs are hexadecimal and start at 00. Type two hex digits in VL, FX and VV for velocity (00–7F), command and parameter. Set STEP to zero to stay on the same row. Click **+** on a track header to add up to three more note columns. Set STEP to 0 and use the arrow keys to enter a chord across one row. All four notes share the row’s instrument, volume and effect. New notes replace only their own columns. Blank columns let earlier notes ring, so you can change the bass under a held chord. A semicolon in the first note column releases the entire chord, while a semicolon in an extra column releases only that voice. Use **−** to remove an empty final column.

| FX | VV |
| --- | --- |
| 01–04 | Wet amount for that insert, 00–FF |
| 05 | Slide to a new Acid note |
| 06 | Accent strength, minimum 40 hex |
| 07, 08 | Send levels A and B, 00–FF |
| Q | Retrigger every y ticks with volume change x. Type Q72 directly in FX. |
| L | B0 marks a track loop start. B1–BF repeat through this row 1–15 extra times. |
| 80–FF | MIDI CC value, 00–7F. Subtract 80 hex from FX for the controller number. For example, CA controls CC 74. |

### Retriggers and independent track cycles

Type **Q72** in FX to retrigger every two ticks at half the previous volume. **Q02** keeps the level constant. **Q00** recalls the last nonzero Q parameter on that track. A new note starts the countdown, and Q on a blank row continues it. A zero interval retriggers every tick after the initial note. Note-off stops retriggers. Finished one-shot samples stay silent. Type **.** in FX to clear the command and value.

The first digit uses [Schism’s volume table](https://github.com/schismtracker/schismtracker/blob/master/player/tables.c). On a 0–64 scale, 1–5 subtract 1, 2, 4, 8 or 16 and 9–D add the corresponding amount. 6, 7, E and F multiply by 10/16, 1/2, 3/2 and 2. 0 and 8 leave volume unchanged.

Set **ROWS** to 16, select a track and set **TRK LEN** to 5. When row 00 returns, that track plays row 01, then row 02 on the next pass. Each track has its own green playhead. Enter 0 for Auto to follow ROWS. Longer tracks can span several repeats. Switching to a different pattern or restarting playback resets the cycles. Repeat the pattern in **F6** to include more passes in the WAV.

For a finite loop, type **LB0** at its first row and **LB3** at its last row. Only that track repeats the section three extra times. The default start is row 00. This local command leaves Schism’s global SBx command reserved.

### Master dynamics

Open **F3 → Master FX**. Both sends return before the master fader. Enable the stereo-linked three-band compressor and drag the two crossover frequencies to choose the bands. Adjust each threshold while watching its gain reduction. All bands share ratio, attack and release. The maximizer adds drive and limits stereo sample peaks to the ceiling. It does not measure intersample peaks. Reset restores compressor bypass, zero drive and a −0.3 dB ceiling. Project files and autosave include these settings. WAV export uses the same processing as playback.

### Arrangement and live pattern changes

**F6** shows pattern previews, a timeline and the current order step. Use left and right to select a pattern from the pool and up and down to select a song step. **Enter** inserts after that step. **Shift+Enter** appends. **R** replaces, **D** repeats and **Delete** removes. Drag steps or use Shift with up and down to reorder. Press **E** to edit the pattern at a step.

Selecting another pattern during playback queues it for the end of the current pattern. The transport shows the pending pattern with an arrow. The last choice wins. In Song mode Chasm jumps to the next occurrence in the order. An unlisted pattern plays once before the song resumes.

### Delay and reverb

In **F3** select a track and scroll the right rack to **Shared Sends**. Set delay subdivision, feedback and tone for A. Set size, decay and damping for B. Track send bars control how much signal enters each effect. Individual delay and reverb inserts have independent settings beside the Wet slider. Stop ends sequencing, MIDI and video immediately and lets the audio decay until quiet, with a 30-second limit. WAV export keeps its two-second tail.

### Visuals and video instruments

Press **F7** or start with `cargo run --release -p chasm-desktop -- --visuals`. Horizon draws a moving landscape, Orbit wraps the waveform into rings and Scope plots the live signal. These work offline. Click the corner preview to open the visual mixer. Use **Large preview** to expand the scene.

In the **F2** pattern sidebar or **F3** mixer track settings, choose **Horizon**, **Orbit** or **Scope** under **Track / Visuals**. This adds the layer automatically. **Off** removes it. Use **F7** to arrange layers. Each uses only that track’s signal. Video layers play their instrument clip or another Video instrument’s picture. Older audio attachments stay stored but no longer trigger video loops.

Double-click the corner preview or F7 canvas to show just the visual mix in fullscreen. Double-click again or press Esc to return. Space toggles playback. Clips blend adjacent frames using the audio clock, including in reverse. **Glitch** adds colored horizontal strips that ease into each beat.

Use **F7 → 3D depth** to adjust curved video screens and perspective in Horizon, Orbit and Scope. Zero restores the flat view. This setting is saved with the song. F9 shows the original video.

**F7** has one row per track. Click **+** to enable its visual layer or choose a source directly. Drag opacity, size, X or Y across enabled tracks to adjust several at once. Double-click a fader to reset it. **M** and **S** mute and solo the picture independently of the audio controls. Tracks silenced in F3 stay hidden. **Off** removes a layer.

Select a track name for settings and layer order. Drag inside the preview to move the selected layer. Drag a corner handle to resize it proportionally between 10% and 200%. Both gestures work in **Large preview** too. Click **Center** to reset the position. The arrows move it forward and backward. Projects, autosave and MP4 export use the same visual mix.

**F9** opens the separate video player. Choose [Wikimedia Commons](https://commons.wikimedia.org/), [Internet Archive](https://archive.org/advancedsearch.php) or a local clip. **Auto** tries Commons first, then Internet Archive on a search error or an empty first page. Paging stays on the responding source. Results include CC0, CC BY and CC BY-SA. Archive search targets items up to 64 MiB and imports the smallest supported video in each item. Unknown durations appear last. Import uses FFmpeg (`brew install ffmpeg` on macOS) and takes up to the first six seconds at 512×288 and 20 fps. Click a title, then Preview. Copy credit includes source and license links. Check the original file page for reuse terms.

Enable **Sound only** in F9 to show online results as Chasm confirms audio. It checks cached soundtracks first, otherwise it reads up to 2 MiB of media per result and checks up to the first six seconds. Clips with missing, silent or unverified audio stay hidden. Turn the filter off to see every result, including clips with a quiet intro or a file index at the end.

- Choose **+ Add video** to put each clip and soundtrack on its own unused track. **Replace** changes the selected track’s sound and picture. The tabs above the player switch between clips and mark playing videos with ▶.
- Select each tab and click **Insert C-4** at the same pattern row to start the videos together. You can also sequence them independently in F2. Use F7 to move, size and blend their layers. WAV export includes both soundtracks.
- Edit the instrument’s frame In and Out points, Loop, Reverse, Pitch and Blend in F9 or the instrument panel. The active instrument clip appears behind the graphics in F7 and the corner preview. Blend controls picture opacity. At zero only the graphics remain. Unassigned browser previews stay in F9. C-4 at zero pitch plays at original speed in Free mode. Choose 2, 4, 8 or 16 beats to fit the trimmed clip to tempo. Changing pitch changes playback speed.

### Percussion tuning

Kick, snare, hat and clap use C-2 as their reference. Play notes across the keyboard or transpose with Pitch (±48 semitones). Kick and snare bodies follow equal temperament. The hat, snare wires and clap shift their noise bands, with the highest frequencies compressed as they approach the sample rate limit. Tuning leaves the decay time and clap spacing intact.

### Filter envelope

Drag A, D and R horizontally to adjust timing. Drag S vertically for sustain. Both the filter and amp envelopes also have sliders.

Select Analog, Acid or Sampler in the track sidebar. Samples play dry by default. Moving cutoff, resonance or the filter envelope enables the sampler low-pass filter. Uncheck it to bypass without losing settings. The sample browser auditions the raw file. Use Test in the instrument panel to audition the processed sound. Filter Depth is measured in octaves. Positive values raise cutoff, negative values lower it, and zero leaves the original sound unchanged. The orange envelope has its own attack, decay, sustain and release. On Acid it modulates the existing accent sweep. Slides keep the envelope running.

Try a cutoff of 350 Hz, depth +4, a short attack, 0.28 s decay and 0.2 sustain. Set the amp release longer than the filter release to hear the entire sweep after note off.

## MIDI input and LPD8 Wireless

Open **F10** or **Cmd/Ctrl+0**. Chasm looks for the LPD8 automatically. Choose a device or Off in the input menu. The dot in the status bar shows the connection and lights up on pad hits. Click a note or CC label to learn another binding. Reusing an existing binding swaps the two controls.

| LPD8 control | MIDI channel | Message | Default action |
|---|---|---|---|
| A bottom row | 11 | Notes 36–39 | Kick, snare, hat, clap |
| A top row | 11 | Notes 40–43 | Bass, synth, loaded sampler, loaded video |
| B bottom then top | 11 | Notes 44–51 | Selected track in C natural minor at the editor octave |
| K1–K8 | 1 | CC 1–8 | Levels in kit order |

**Auto** follows those note ranges. **Kit** or **Pitch** makes both banks play the same layout. The project saves the kit assignments, scale and root. Device, pad mappings and knob bank stay on this computer. MIDI output tracks require an assigned device and explicit forwarding. Use **Panic** to release live notes.

- Leave **REC** off to audition. Arm it while stopped to enter a step. Hits within 50 ms share a step.
- During playback, armed hits go to the nearest row of the played track. Up to four pitches share the highest velocity. Existing effects stay in place. Held pitches record releases. A recorded `=1=` releases only the first column and a manual `===` there releases the chord.
- Switch the knob bank to **Sound** for the selected instrument or **Visuals** for the F7 layer. Move the orange marker across the current value to pick up a control. Knobs edit project settings with grouped undo and never record automation.

## Session restore

Chasm periodically saves edits in the background and flushes the latest state on close. Reopening restores patterns, instruments, mixer settings, order, tempo, MIDI routes, cursor and step size with playback stopped. The local snapshot and its sample copies live in `~/Library/Application Support/Chasm/session/` on macOS. This is a single last session. Use **Save** for separate projects before starting a new one. Autosave leaves your explicitly saved project files unchanged.

## Samples and projects

The browser accepts WAV, FLAC, MP3 and Ogg Vorbis. Samples decode to mono. [Openverse](https://api.openverse.org/v1/) searches anonymously for CC0 results. The duration filter applies within each ten-result page. Some providers offer compressed previews. The browser labels them and saves the audio you auditioned. Check the source link for details. Local files work offline. On macOS favorites, recent items and the SHA-256 cache live under `~/Library/Application Support/Chasm/`.

**Save** writes version 1 JSON with relative paths and copies referenced audio to a sibling `samples/` directory. Video clips use a sibling `videos/` folder with a 512 MiB limit on unique decoded video frames. Move the JSON and both asset folders together. Source, title, creator, format, license and link travel with the sample. Limits include 64 MiB per file, 16 million decoded mono frames per sample and 512 MiB of unique decoded project audio.

**Open** also reads the browser project's compact JSON songs in [idm-songs](../idm-songs). It imports rows, notes, velocity, tempo, order repeats and numeric controller commands. Web-specific synths and drums map approximately to native presets. Save imported work to a new file to keep the original web version. New projects start with 16 tracks. The editor supports up to 64 tracks with four voices each, 256 patterns, 256 rows per pattern and 4,096 order positions.

### Importing Impulse Tracker modules

Press **Cmd+O** and select an **.it** file. Chasm opens it in Song mode. Press **Space** to play. **Save** creates a Chasm JSON project with the extracted samples in its own samples folder. The original module stays unchanged.

Import reads packed patterns, order repeats, instrument keyboard maps, channel levels and pans, sample loops, uncompressed PCM and IT214/IT215 samples. Stereo samples mix down to mono. Each mapped sample becomes a sampler instrument. Playback supports Axx speed, absolute Txx tempo and Qxy retrigger. Other IT effects, MIDI macros, instrument envelopes, sustain loops and new-note actions are not emulated. Note cut and fade use note-off. Instrument memory is resolved on the first visit to a repeated pattern. Chasm does not export IT files.

## Engine and verification

The desktop crate sends versioned song data to the audio player as owned snapshots. The engine advances in audio samples with fractional phase at 24 ticks per beat. CPAL drives real-time rendering, with a monotonic fallback for MIDI only. The audio callback returns retired snapshots and previews to the UI through a bounded queue. A separate sender thread handles MIDI I/O. CoreMIDI uses Mach timestamps on macOS. Other platforms use timed midir sends. The fixed audio graph routes FunDSP and sampler voices through track inserts, two parallel returns, a three-band compressor and a stereo maximizer. WAV export uses the same graph. Search, decoding, project loading and export run on background threads.

```sh
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets --no-deps -- -D warnings
cargo test --locked --workspace
cargo run --locked --release -p chasm-audio --example render -- target/demo.wav
cargo run --locked --release -p chasm-midi --example loopback
```

Optional tests play audio, contact Openverse and use FFmpeg for codec fixtures.

```sh
cargo test --locked --workspace -- --ignored --nocapture --test-threads=1
```

The macOS loopback probe schedules 144 clocks at 120 BPM with simulated 10 ms audio blocks and 20 ms lead time. One Apple Silicon release run received all 144 clocks. Absolute interval error in microseconds was as follows.

| Measurement | Mean | 95th percentile | Maximum |
| --- | ---: | ---: | ---: |
| Packet timestamp | 0.24 | 0.67 | 1.71 |
| Callback arrival | 16.80 | 48.83 | 75.21 |

These measurements cover local virtual MIDI. USB and physical synthesizer latency remain unmeasured. The status bar counts stream errors reported by CPAL and may miss individual underruns.
