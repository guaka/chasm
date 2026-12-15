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
7. **F6** appends each new or duplicated pattern to the song. Reorder steps with Shift + arrows or use Repeat. **WAV** renders one pass through the order and two seconds of release into a stereo 48 kHz, 16-bit file. Audio from external hardware is excluded.
8. Arrange visible layers in **F7**, then choose **MP4** next to **WAV**. Before choosing a file, compare Compact, Balanced and High quality. The estimated size updates with quality and resolution. It includes audio and shows how a still or animated outro affects the estimate. Actual sizes vary with motion and detail. These choices apply to this export only. Open **Settings** with **Cmd/Ctrl+,** to choose 720p, 1080p (default), 1440p or 4K (3840 × 2160). Chasm remembers your choices across projects. MP4 exports the scene without controls at 30 fps (H.264), with the internal mix in stereo AAC at 192 kb/s. After the last order entry, one empty pattern plays at the ending tempo and speed, matching the final pattern’s row count. Held notes, clips and visuals continue through those rows before the two-second release. The extra pattern exists only in the movie export. Export uses a snapshot, so you can keep editing. The status bar shows rendered time and a Cancel button. You need a compatible GPU and FFmpeg with libx264 and AAC (`brew install ffmpeg` on macOS). Leave space alongside the destination for temporary audio and video files.

Click **+ Track** in **F2** or **F3** to add an empty track to every pattern. Chasm selects it in both views. The new track starts with Analog. Choose a different **Sound** in F2. Use **Cmd/Ctrl+Z** to undo. A project can have up to 64 tracks, subject to the 256-instrument limit for imported songs.

### Editor reference

| Control | Action |
| --- | --- |
| Z S X D C V G B H N J M | Chromatic notes, starting on C |
| Q 2 W 3 E R 5 T 6 Y 7 U | Next octave |
| Arrows, Tab, Shift+Tab | Move by field or track |
| Shift + arrows, Copy, Paste | Select and copy rectangular blocks within the tracker |
| Cmd/Ctrl + , | Open Settings |
| Cmd/Ctrl + F | Toggle fullscreen graphics and restore the previous view |
| Cmd/Ctrl + R | Randomize all visuals while in fullscreen graphics |
| Cmd/Ctrl + scroll up/down | Transpose selected notes in semitones. Drag or Shift-select a block first. Undo restores the whole gesture. |
| Cmd/Ctrl + C, X, V, Z | Copy, cut, paste, undo pattern edits |
| Hold a note key | Repeat at the selected STEP after 320 ms, then every 75 ms. One undo restores the run. |
| Period in the note column | Clear only the note and advance by STEP. Hold to clear successive notes. |
| / or * | Lower or raise the octave (0–8). Minus and plus also work. |
| Delete or Backspace | Clear selection |
| Home, End, Page Up, Page Down | Navigate rows |
| F1 | Show keyboard and effect reference |
| Cmd/Ctrl + 1 through 9 | Invoke F1 through F9 without Fn |

**+** beside PAT duplicates the current pattern and selects the independent copy. Use **F6 → + New** for a blank pattern. Both actions append the new pattern to the song order. Cmd/Ctrl+C copies a selected rectangle to the system clipboard. Cmd/Ctrl+V pastes at the cursor or the top left of a selection. Pasting notes keeps the destination sound. Older and imported songs retain their existing note assignments. If the sidebar shows **Shared sound**, edits apply to all notes using that sound.

Track, row and pattern IDs are hexadecimal and start at 00. Type two hex digits in VL, FX and VV for velocity (00–7F), command and parameter. Set STEP to zero to stay on the same row. Click **+** on a track header to add up to three more note columns. Set STEP to 0 and use the arrow keys to enter a chord across one row. All four notes share the row’s instrument, volume and effect. New notes replace only their own columns. Blank columns let earlier notes ring, so you can change the bass under a held chord. A semicolon in the first note column releases the entire chord, while a semicolon in an extra column releases only that voice. Use **−** to remove an empty final column.

| FX | VV |
| --- | --- |
| 01–04 | Wet amount for that insert, 00–FF |
| 05 | Slide to a new Acid note |
| 06 | Accent strength, minimum 40 hex |
| 07, 08 | Send levels A and B, 00–FF |
| Q | Retrigger every y ticks with volume change x. Type Q72 directly in FX. |
| Z | Z00–Z7F set cutoff in the default SF0 bank. Z80–Z8F set resonance from zero to maximum preset. Z90–ZFF are unassigned. |
| S | S70–S72 act on past notes. S73–S76 set the action for the current note. SF0 selects the cutoff macro. SF1–SFF select empty banks. |
| L | B0 marks a track loop start. B1–BF repeat through this row 1–15 extra times. |
| 80–FF | MIDI CC value, 00–7F. Subtract 80 hex from FX for the controller number. For example, CA controls CC 74. |

### New Note Action

In **F2 → New Note Action**, choose what happens to a sound when another note replaces it in the same column. **Cut** stops it immediately, **Continue** lets it play, **Off** starts the amp and filter release envelopes, and **Fade** reduces its level on each tracker tick. For example, with Fadeout at 32 the old note fades over 32 ticks. At 64 it fades over 16 ticks. Zero disables the fade. Existing songs default to Cut.

For a single note, type **S73** (Cut), **S74** (Continue), **S75** (Off) or **S76** (Fade) in FX on its row. The action applies when that note is replaced. On a chord track the override applies to the foreground notes together. **S70** cuts past notes on the track, **S71** releases them and **S72** fades them. A normal OFF affects foreground notes. Stop releases the whole track.

Each track holds up to 16 past voices, replacing the oldest first. These actions apply to sequenced synths, samplers and single drums. Full drum kits keep their choke groups. Video and hardware MIDI use their own note handling. Keyboard previews release after the audition gate.

### Retriggers and independent track cycles

Type **Q72** in FX to retrigger every two ticks at half the previous volume. **Q02** keeps the level constant. **Q00** recalls the last nonzero Q parameter on that track. A new note starts the countdown, and Q on a blank row continues it. A zero interval retriggers every tick after the initial note. Note-off stops retriggers. Finished one-shot samples stay silent. Type **.** in FX to clear the command and value.

The first digit uses [Schism’s volume table](https://github.com/schismtracker/schismtracker/blob/master/player/tables.c). On a 0–64 scale, 1–5 subtract 1, 2, 4, 8 or 16 and 9–D add the corresponding amount. 6, 7, E and F multiply by 10/16, 1/2, 3/2 and 2. 0 and 8 leave volume unchanged.

Set **ROWS** to 16, select a track and set **TRK LEN** to 5. When row 00 returns, that track plays row 01, then row 02 on the next pass. Each track has its own green playhead. Enter 0 for Auto to follow ROWS. Longer tracks can span several repeats. Switching to a different pattern or restarting playback resets the cycles. Repeat the pattern in **F6** to include more passes in the WAV.

For a finite loop, type **LB0** at its first row and **LB3** at its last row. Only that track repeats the section three extra times. The default start is row 00. This local command leaves Schism’s global SBx command reserved.

### Master dynamics

Open **F3 → Master FX**. Both sends return before the master fader. Enable the stereo-linked three-band compressor and drag the two crossover frequencies to choose the bands. Adjust each threshold while watching its gain reduction. All bands share ratio, attack and release. The maximizer adds drive and limits stereo sample peaks to the ceiling. It does not measure intersample peaks. Reset restores compressor bypass, zero drive and a −0.3 dB ceiling. Project files and autosave include these settings. WAV export uses the same processing as playback.

### Arrangement and live pattern changes

**F6** shows pattern previews, a timeline and the current order step. Use left and right to select a pattern from the pool and up and down to select a song step. **Enter** inserts after that step. **Shift+Enter** appends. **R** replaces, **D** repeats and **Delete** removes. Drag steps or use Shift with up and down to reorder. Press **E** to edit the pattern at a step.

Drag a pool pattern onto the upper or lower half of a step to insert it before or after. **Shift-click** a pool pattern to append it. Both keep your current source selected. The pool shows how many steps use each pattern, and a colored bar marks every occurrence of the selected source. For a variation, select a shared step and press **U** (Make unique), then **E** to edit its independent copy.

Selecting another pattern during playback queues it for the end of the current pattern. The transport shows the pending pattern with an arrow. The last choice wins. In Song mode Chasm jumps to the next occurrence in the order. An unlisted pattern plays once before the song resumes.

### Delay and reverb

In **F3** select a track and scroll the right rack to **Shared Sends**. Set delay subdivision, feedback and tone for A. Choose Classic, Studio, Plate, Hall or Cathedral for B. Adjust size, decay and damping. All except Classic also offer pre-delay and diffusion. Try Studio for tight drums or Plate for claps. Track send bars control how much signal enters each effect. Individual delay and reverb inserts have independent settings beside the Wet slider. Stop ends sequencing, MIDI and video immediately and lets the audio decay until quiet, with a 30-second limit. WAV export keeps its two-second tail.

### Visuals and video instruments

Press **F7** or start with `cargo run --release -p chasm-desktop -- --visuals`. Horizon draws a moving landscape, Orbit wraps the waveform into rings and Scope plots the live signal. These work offline. Click the corner preview to open the visual mixer. Use **Large preview** to expand the scene.

Choose a mode under **Track / Visuals** in the **F2** sidebar or **F3** mixer. This adds a layer automatically. Adjust it there or select its track in **F7**. **Reactivity** controls how much the track’s sound moves the image without changing audio volume. Each track remembers each mode’s settings even after switching modes or choosing **Off**. **Reset** restores only the selected mode on that track.

| Mode | Controls |
|---|---|
| Horizon | Sun size and terrain height |
| Orbit | Ring spread and ripple |
| Scope | Width and line weight |
| Kaleido | Arms and bend |
| Tunnel | Sides and twist |
| Plasma | Frequency and color cycle |
| Glitch | Tear and RGB split |
| Echo | Trails and tilt |
| Blocks | Grid density and column height. Lower 3D depth for flat tiles. |
| Feedback | Twist rotates and distorts the previous frame. Decay sets how long it remains visible. |
| Rubber | Stretch and folds deform a glossy membrane with the track waveform. |
| Mirror | Fracture separates the silver surface into shifting facets. Bend controls the curvature of the reflected scene. |
| Datamosh | Density divides the last frame into moving blocks. Memory sets how long they persist. |
| Melt | Flow pulls the image down in uneven streams. Memory sets trail length. |
| Slit Scan | Sweep spreads a vertical slice outward. Memory sets how long older slices stay visible. |
| Packet Loss | Dropouts holds groups of tiles in place while their neighbors shift. Memory sets decay. |
| Black Hole | Mass changes the dark core and gravitational swirl. Disk tilt opens the surrounding dust lanes. |
| Wormhole | Speed drives the tunnel in beat time. Bend curves its centerline. |

Try **Feedback** on the hats, **Rubber** on the bass, **Mirror** on the kick and **Datamosh** on the snare. Mirror, Feedback, Datamosh, Melt, Slit Scan, Packet Loss, Black Hole and Wormhole share a GPU texture of the previous scene. Each adds its own geometry so it can play alone. Drag the new lenses over another sounding layer to distort that part of the picture. Datamosh simulates compression artifacts with displaced image blocks. A silent scene clears the history.

**F7 → Camera** moves the scene through a 32-beat cycle with side-to-side movement, depth-dependent parallax and bass-driven zoom. Zero holds the camera still. Pinned layers stay fixed. Camera motion is stored in the song and included in MP4 exports.

In **F7**, **Randomize** changes the selected track’s visual mode, color, motion and placement. If the track is off, it adds a layer. **Randomize all** adds missing layers for tracks with playable notes anywhere in the song order, including chords, muted tracks and assigned MIDI outputs. It remixes those and existing layers with a shared palette and new scene depth. If there are no playable notes or layers, it starts with the selected track. Video layers keep their clips. Both actions preserve audio settings, layer order, mute and solo. Live previews crossfade for one beat, following tempo changes. Press **Cmd/Ctrl+R** in fullscreen to roll again mid-transition. The saved project and offline export use the resulting scene. Undo a roll with **Cmd/Ctrl+Z**.

**Color range** maps brightness to two, three or four colors on any visual layer, including video. Pick a count, then click a swatch to edit it. **Shuffle colors** changes the palette while keeping the effect, motion and placement. Both randomize buttons generate new colors on every roll. Horizon, Orbit, Plasma and Echo roll four colors. The other modes roll three. Toggle the checkbox to compare with the original colors. Choose Grayscale, Negative, Posterize or Solarize under **Filter** and adjust **Filter mix**. Expand **Motion effects** to combine beat zoom, drift and a moving ghost image. These settings are saved per track and mode. They apply to the stage and preview, leaving the original video files unchanged.

Video layers play their instrument clip or another Video instrument’s picture. Zoom in and use Pan X and Pan Y to crop the picture within the layer. Use **Soft edges** below Pan Y to fade the edges of the visible picture into the scene. At 0% the clip retains its original appearance. Each track saves its own crop and edge softness, even when two tracks use the same clip. Older audio attachments stay stored but no longer trigger video loops.

**F7 → Cast preview** opens a visuals-only Chrome tab on this computer. In Chrome choose **Cast → Sources → Cast tab** (Portuguese **Transmitir → Fontes → Transmitir separador**) and select the receiver. Keep the tab open and switch back to the pattern editor. The preview targets 720p at 30 fps. It follows playback, edits and visual gestures while audio stays in Chasm. TV buffering can delay the picture. Use **Copy URL** to reopen the preview locally. **Stop preview** closes the local stream, and switching projects stops it automatically. End casting in Chrome to disconnect the TV.

Press **Cmd/Ctrl+F** from any view or double-click the corner preview or F7 canvas to show the visual mix in fullscreen. In **Settings → Fullscreen**, choose Native (default), 720p, 1080p, 1440p or 4K. Fixed sizes fit a 16:9 canvas inside the display without stretching. Pinch or scroll in fullscreen to resize only the object under the cursor from 0.25× to 4×. When layers overlap, the nearest center wins. Zoom also adjusts that track’s internal audio after the fader, with about 3 dB per doubling (0.25× is −6 dB, 1× is unchanged, 4× is +6 dB). External MIDI is unaffected. Dragging horizontally in fullscreen pans that track relative to its mixer pan. Moving half the screen width takes a centered sound to one side. The pan holds after release. Press **0** or exit fullscreen to reset temporary zoom, gain and pan. Zoom resets on exit and leaves the saved layout and exports unchanged. The choice is independent of clip import and MP4 export. Double-click an object in fullscreen to change its look in place. Graphics switch modes. Pictures and live or recorded video keep their source and get new effects. Double-click empty space, repeat the shortcut or press Esc to return. Space toggles playback. Clips blend adjacent frames using the audio clock, including in reverse. **Glitch** adds colored horizontal strips that ease into each beat.

In **Large preview** or fullscreen, hover to attract nearby graphics, click to send out a ripple, or drag a shape to set its new position. Dragging turns on **Pin position** in F7. The layer stays at that point through playback and randomization while the shape animates. Uncheck it to let the layer drift again. Each drag is one undo step and the new layout carries through to saves and MP4 exports. Hover and click effects are temporary. The halo fades when the pointer rests. In both playback and exports, nearby graphic layers push each other apart on bass hits, curve around each other with the mids and exchange brighter light pulses with the highs. The master crossover settings determine the three bands even when compression is off. Video clips stay anchored.

Use **F7 → 3D depth** to adjust curved video screens and perspective. Kaleido folds into rotating petals and Plasma turns into a rippling surface with moving highlights. Echo trails recede in depth. **Gravity** bends the paths of beat-synced particles. Set Gravity to zero to remove particles or 3D depth to zero for the flat modes. Both controls are saved with the song. F9 shows the original video.

**Horizon** maps each row of the playing track to a horizontal position in the sky. **Orbit** maps the rows around a ring. Higher notes sit higher in the sky or farther from the center. Velocity sets brightness and the current row flares as it plays. Each pitch class has a color shared by its star and lettering. Effects use a separate accent. The layer palette and filters tint both. Each note in a chord gets its own star. In these two modes, the current row also shows its notes and effect (for example `C-3 Z8F`) beside the first star. Effect-only rows show the command on its own. Labels glide between stars, linger briefly across empty rows and fade with the tempo. Choose **Mono** or **Sans** under **Note font** for each track and mode. With 3D depth enabled, **Plasma** wraps the characters along the front of the moving tube. Tracks with independent lengths follow their own playheads.

Drag one **PNG or JPEG** from Finder onto a track column in **F2** or a track row in **F3** or **F7**. The highlighted track receives the picture and keeps its instrument and notes. In **F7**, use **Notes only** to show the picture when the track sounds. Undo restores the previous visual.

**F7** has one row per track. Click **+** to enable its visual layer or choose a source directly. Drag opacity, size, X or Y across enabled tracks to adjust several at once. Double-click a fader to reset it. **M** and **S** mute and solo the picture independently of the audio controls. On a **Track clip** or routed clip, raise **Mirror** to fold the image or **Datamosh** to displace blocks from earlier frames within the trim. Stack both sliders or set them to zero for clean playback. Video layers follow clip playback, including silent footage and matched auditions. Generated visuals fade in when internal audio rises above −80 dBFS after track effects and volume. Brief hits register for at least one frame. At 120 BPM the fade-in takes 50 ms and the fade-out takes 200 ms. Both follow project tempo, and new hits smoothly reverse an ongoing fade-out. Track effect tails count, shared send returns and external MIDI do not. This applies to previews, fullscreen and MP4 export. Tracks silenced in F3 stay hidden. **Off** removes a layer.

Select a track name for settings and layer order. Drag inside the preview to move the selected layer. Drag a corner handle to resize it proportionally between 10% and 200%. Hold **Shift** in **Large preview** to use these layout controls. Click **Center** to reset the position. The arrows move it forward and backward. Projects, autosave and MP4 export use the same visual mix.

On macOS, use **F9 → + Camera** for a new track or **F2 → Sound → Camera** to replace a sound. In the bundled app, choose **Automatic** for the macOS preference at startup or select a specific camera. To use [iPhone Continuity Camera](https://support.apple.com/en-us/102546), lock the iPhone and mount it nearby in landscape. The camera panel checks every three seconds while stopped. Click **iPhone** or select the phone from the camera menu, click **Start camera** and allow access. Stop capture before changing devices. All camera tracks share the selected camera without a microphone. **Continuous** shows the feed even with playback stopped. **While held** opens the layer on a note and releases it on note-off. The monitor stays live between notes. Use **F7** to mix and transform each layer. **Stop camera** releases the device for all tracks. Songs save the mode and layer settings. Capture starts off when you reopen a song. The feed is local and excluded from MP4 and casting.

**F9** opens the separate video player. Choose [Wikimedia Commons](https://commons.wikimedia.org/), [Internet Archive](https://archive.org/advancedsearch.php) or a local clip. **Auto** tries Commons first, then Internet Archive on a search error or an empty first page. Paging stays on the responding source. Results include CC0, CC BY and CC BY-SA. Archive search targets items up to 64 MiB and imports the smallest supported video in each item. Unknown durations appear last. Import uses FFmpeg (`brew install ffmpeg` on macOS) and takes up to the first six seconds at 20 fps. Set **Import** before choosing a local file or online result. Choose **288p** (512×288, default), **540p** (960×540) or **720p** (1280×720). Six seconds at these sizes use approximately 51, 178 or 316 MiB respectively. **1080p** (1920×1080) imports up to 4.3 seconds (86 frames, 511 MiB) within the 512 MiB project video budget. The import setting is shared with **Settings** and persists across restarts. Existing clips keep their resolution. Reimport the original at a higher setting for more detail. Low-resolution sources are scaled to fit. Click a title, then Preview. Copy credit includes source and license links. Check the original file page for reuse terms.

Enable **Sound only** in F9 to show online results as Chasm confirms audio. It checks cached soundtracks first, otherwise it reads up to 2 MiB of media per result and checks up to the first six seconds. Clips with missing, silent or unverified audio stay hidden. Turn the filter off to see every result, including clips with a quiet intro or a file index at the end.

- Choose **+ Add video** to put each clip and soundtrack on its own unused track. **Replace** changes the selected track’s sound and picture. The tabs above the player switch between clips and mark playing videos with ▶.
- Select each tab and click **Insert C-4** at the same pattern row to start the videos together. You can also sequence them independently in F2. Use F7 to move, size and blend their layers. WAV export includes both soundtracks.
- Edit the instrument’s frame In and Out points, Loop, Reverse, Pitch and Blend in F9 or the instrument panel. The active instrument clip appears behind the graphics in F7 and the corner preview. Blend controls picture opacity. At zero only the graphics remain. Unassigned browser previews stay in F9. C-4 at zero pitch plays at original speed in Free mode. Choose 2, 4, 8 or 16 beats to fit the trimmed clip to tempo. Changing pitch changes playback speed.

### Percussion tuning

Kick, snare, hat and clap use C-2 as their reference. Play notes across the keyboard or transpose with Pitch (±48 semitones). Kick and snare bodies follow equal temperament. The hat, snare wires and clap shift their noise bands, with the highest frequencies compressed as they approach the sample rate limit. Tuning leaves the decay time and clap spacing intact.

In **F2**, choose **808** or **909** under **Sound** for a full synthesized kit on one track. Click the note map to audition hits. Start at octave 2. MIDI 36 plays kick, 37 rim, 38 snare, 39 clap, 42 closed hat, 46 open hat, 43/47/50 toms and 49 crash. Note 51 plays 808 cowbell or 909 ride. The 808 also has pedal hat (44), congas (62–64), maracas (70) and claves (75). Unmapped keys play kick as in the web tracker. Hats cut each other off while other drums can ring together. Choose **808 · Single** or **909 · Single** to pitch one drum across the keyboard.

**Editing a kit** — Click a drum in the F2 note map to hear it and open its controls. Set its volume (1× is the original level), pan, pitch, decay, tone, drive and sends to delay A and reverb B. These sends add to the track sends in F3. **Mute**, **Solo** and **Reset** affect individual drums within this kit. Use **Clear solo** to hear the other drums again. Each hat keeps its own settings even though the hats cut each other off.

**Kit volume** follows the F3 track fader. Expand **Whole kit** to shift pitch, scale decay, or adjust tone and drive across all the drums. Save the project to keep your edits. Cmd/Ctrl+Z undoes a slider drag.

### Sample loops

In the Sampler, enable **Loop** to repeat a region after the attack. Set **From** and **To** in sample frames. The To frame is excluded. Enable **Ping-pong** to play back and forth. **Sustain loop** has its own bounds and direction and takes priority while the note is held. On note-off, playback switches to the main loop or continues through the remaining audio. IT imports keep the full waveform and both loop regions.

### Filter envelope

Drag A, D and R horizontally to adjust timing. Drag S vertically for sustain. Both the filter and amp envelopes also have sliders.

Select Analog, Acid or Sampler in the track sidebar. Samples play dry by default. Moving cutoff, resonance or the filter envelope enables the sampler low-pass filter. Uncheck it to bypass without losing settings. The sample browser auditions the raw file. Use Test in the instrument panel to audition the processed sound. Filter Depth is measured in octaves. Positive values raise cutoff, negative values lower it, and zero leaves the original sound unchanged. The orange envelope has its own attack, decay, sustain and release. On Acid it modulates the existing accent sweep. Slides keep the envelope running.

Try a cutoff of 350 Hz, depth +4, a short attack, 0.28 s decay and 0.2 sustain. Set the amp release longer than the filter release to hear the entire sweep after note off.

## MIDI activity

Click the **MIDI** island in the bottom bar to open the live monitor. **IN** flashes for received notes and CC, **OUT** for messages accepted by the output driver, and **CLK** for outgoing timing pulses. Wider windows show the latest message. The monitor shows 16 channels in each direction and the last 96 messages with their device names. Filter by direction or clear the display without changing playback. Clock pulses have a separate count so notes stay readable. Counts are for display only. A busy UI can miss updates without delaying MIDI delivery.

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

**Save** (Cmd/Ctrl+S) overwrites the current JSON without a prompt, including after session restore. New songs and imported IT modules ask for a destination on first save. **Save As** (Cmd/Ctrl+Shift+S) lets you choose a new project file.

Chasm writes version 1 JSON with relative paths and copies referenced audio to a sibling `samples/` directory. Video clips use a sibling `videos/` folder with a 512 MiB limit on unique decoded video frames. Move the JSON and both asset folders together. Source, title, creator, format, license and link travel with the sample. Limits include 64 MiB per audio file, 16 million decoded mono frames per sample and 512 MiB of unique decoded project audio.

**Open** also reads the browser project's compact JSON songs in [idm-songs](../idm-songs). It imports rows, notes, velocity, tempo, order repeats and numeric controller commands. Web-specific synths and drums map approximately to native presets. Use **Save As** to keep the original web version. **Save** replaces the browser JSON with native JSON. New projects start with 16 tracks. The editor supports up to 64 tracks with four voices each, 256 patterns, 256 rows per pattern and 4,096 order positions.

### Importing Impulse Tracker modules

Press **Cmd+O** and select an **.it** file. Chasm opens it in Song mode. Press **Space** to play. **Save** creates a Chasm JSON project with the extracted samples in its own samples folder. The original module stays unchanged.

Chasm reads packed patterns, order repeats, keyboard maps, channel settings, sample loops, uncompressed PCM and IT214/IT215 samples. It preserves sample and instrument gain, default pan, and modern IT instrument envelopes for volume, pan, pitch and filter cutoff. Envelope sustain points and loops follow tracker ticks. **Reopen the original module** to get this data if you previously imported it with an older build.

- **Timing** includes Axx speed, Txx tempo and slides, Cxx pattern breaks, SBx whole-pattern loops, SCx cuts and SDx delayed notes.
- **Notes** support separate cut, off and fade actions, NNA, S70–S76, Qxy retrigger, Oxx offsets with SAx high bits, Jxx arpeggios, linear E/F slides, Gxx portamento, H/U vibrato and combined K/L effects.
- **Levels and pan** include volume-only rows, volume-column slides and panning, Dxx slides, Mxx channel volume, S8x and Xxx pan, S90/S91 surround, and the default Schism Zxx filter macros.

Playback is approximate. Stereo samples mix down to mono. Background notes share channel pan and filtering. Nonlinear slides, duplicate checks, old-format envelopes, custom MIDI macros and some effects are unsupported. Instrument memory resolves on the first visit to a repeated pattern. If different settings for the same sample exhaust the 256 instrument slots, the first mapping wins. Chasm does not export IT files.

Run `cargo test -p chasm-library it::tests::collection -- --ignored` to validate the local collection and `cargo test -p chasm-desktop --test it_playback -- --ignored --nocapture` to render five short excerpts and check their signal levels.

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
