use super::*;
use anyhow::Result;
use library::EditorState;
use std::{thread::JoinHandle, time::Instant};

#[derive(Default)]
pub(super) struct Autosave {
    path: Option<PathBuf>,
    last: Option<(u64, EditorState)>,
    pending: Option<Instant>,
    worker: Option<JoinHandle<Result<()>>>,
}

impl Autosave {
    fn finish(&mut self) -> Result<()> {
        if let Some(worker) = self.worker.take() {
            worker
                .join()
                .map_err(|_| anyhow::anyhow!("Session worker stopped"))??;
        }
        Ok(())
    }
}

impl App {
    pub(super) fn resume(ctx: &Context) -> Self {
        let mut app = Self::new(ctx);
        match library::session_path() {
            Ok(path) => app.restore(path),
            Err(e) => app.status = format!("Session storage unavailable: {e:#}"),
        }
        if let Some(path) = app.session_settings_path() {
            match settings::Settings::load(&path) {
                Ok(settings) => app.settings = settings,
                Err(e) => app.status = format!("Could not restore settings · {e}"),
            }
        }
        app.start_input();
        app
    }
    pub(super) fn session_settings_path(&self) -> Option<PathBuf> {
        self.session
            .path
            .as_ref()
            .map(|p| p.with_file_name("settings.json"))
    }
    fn restore(&mut self, path: PathBuf) {
        match library::load_session(&path) {
            Ok(Some((song, editor))) => {
                self.replace(song, editor.project);
                self.pattern = editor.pattern.min(self.song.patterns.len() - 1);
                self.cursor.ch = editor.track.min(self.song.tracks.len() - 1);
                self.cursor.row = editor
                    .row
                    .min(self.song.patterns[self.pattern].track_length(self.cursor.ch) - 1);
                self.cursor.field = editor.field;
                self.cursor.reconcile(&self.song.patterns[self.pattern]);
                self.octave = editor.octave.min(8);
                self.step = editor.step.min(16);
                self.song_mode = editor.song_mode;
                self.follow = editor.follow;
                self.dirty = editor.dirty;
                self.status = "Restored last session".into();
            }
            Ok(None) => {}
            Err(e) => {
                // Keep an unreadable snapshot for recovery before accepting future edits.
                let backup = path.with_file_name(format!(
                    "unreadable-{}.json",
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_nanos()
                ));
                if let Err(copy) = std::fs::copy(&path, &backup) {
                    self.status = format!("Restore failed: {e:#}. Autosave disabled: {copy}");
                    return;
                }
                self.status = format!("Restore failed: {e:#}. Preserved at {}", backup.display());
            }
        }
        self.session.path = Some(path);
        self.session.last = Some((self.revision, self.editor_state()));
    }

    fn editor_state(&self) -> EditorState {
        EditorState {
            pattern: self.pattern,
            instrument: self.cursor.ch, // Retained for older session readers.
            track: self.cursor.ch,
            row: self.cursor.row,
            field: self.cursor.field,
            octave: self.octave,
            step: self.step,
            follow: self.follow,
            song_mode: self.song_mode,
            project: self.path.clone(),
            dirty: self.dirty,
        }
    }

    pub(super) fn autosave(&mut self) {
        let Some(path) = self.session.path.clone() else {
            return;
        };
        if let Some(w) = &self.session.worker {
            if !w.is_finished() {
                return;
            }
            if let Err(e) = self.session.finish() {
                self.status = format!("Autosave failed: {e:#}");
                self.session.last = None;
                self.session.pending = Some(Instant::now() + Duration::from_secs(30));
            }
        }
        // Playhead follow can change the selected pattern every few seconds.
        // Include cursor-only changes at close without constantly rewriting audio.
        if self.session.last.as_ref().is_some_and(|(version, editor)| {
            *version == self.revision && editor.dirty == self.dirty && editor.project == self.path
        }) {
            self.session.pending = None;
            return;
        }
        // Coalesce slider drags and held keys without starving a long editing session.
        if *self
            .session
            .pending
            .get_or_insert_with(|| Instant::now() + Duration::from_secs(2))
            > Instant::now()
        {
            return;
        }
        let state = (self.revision, self.editor_state());
        let song = self.song.clone();
        self.session.pending = None;
        self.session.last = Some(state.clone());
        self.session.worker = Some(std::thread::spawn(move || {
            library::save_session(&path, &song, state.1)
        }));
    }

    pub(super) fn flush_session(&mut self) -> Result<()> {
        let Some(path) = self.session.path.clone() else {
            return Ok(());
        };
        if self.session.finish().is_err() {
            self.session.last = None;
        }
        let state = (self.revision, self.editor_state());
        if self.session.last.as_ref() != Some(&state) {
            library::save_session(&path, &self.song, state.1.clone())?;
            self.session.last = Some(state);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "Opens the audio device with playback stopped"]
    fn resume_after_exit() -> Result<()> {
        let path = tempfile::tempdir()?;
        let file = path.path().join("session.json");
        let ctx = Context::default();
        {
            let mut app = App::new(&ctx);
            app.restore(file.clone());
            app.path = Some(path.path().join("Night Drive.json"));
            app.song.patterns[1].rows[3][6].note = Some(54);
            app.song.tracks[6].sends[0] = 0.38;
            app.song.instruments[6].sample_filter = true;
            app.song.instruments[6].filter_env.depth = -2.;
            app.pattern = 1;
            app.step = 4;
            app.song.patterns[1].note_columns[6] = 4;
            app.cursor.field = 7;
            app.cursor.row = 3;
            app.cursor.ch = 6;
            app.change();
            app.session.pending = Some(Instant::now());
            app.autosave();
            // Close immediately after a last edit while the first save is running.
            app.song.bpm = 140.;
            app.change();
            eframe::App::on_exit(&mut app, None);
        }
        let mut reopened = App::new(&ctx);
        reopened.restore(file);
        assert_eq!(
            save_defaults(reopened.path.as_deref()),
            (Some(path.path()), "Night Drive.json")
        );
        assert_eq!(reopened.player.position(), None);
        assert!(reopened.dirty);
        assert_eq!(reopened.cursor.field, 7);
        assert_eq!(reopened.song.bpm, 140.);
        assert_eq!(reopened.song.patterns[1].rows[3][6].note, Some(54));
        assert_eq!(reopened.song.tracks[6].sends[0], 0.38);
        assert!(reopened.song.instruments[6].sample_filter);
        assert_eq!(reopened.song.instruments[6].filter_env.depth, -2.);
        assert_eq!(
            (
                reopened.pattern,
                reopened.track_sound(),
                reopened.cursor.row,
                reopened.cursor.ch,
                reopened.step
            ),
            (1, 6, 3, 6, 4)
        );
        Ok(())
    }
}
