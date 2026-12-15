use super::*;

pub(super) struct Import {
    track: usize,
    rx: mpsc::Receiver<anyhow::Result<Still>>,
}

impl App {
    pub(crate) fn picture_button(&mut self, ui: &mut Ui, ch: usize) {
        let title = if self.song.tracks[ch].picture.is_some() {
            "Change picture…"
        } else {
            "+ Picture…"
        };
        if ui
            .add_enabled(self.deck.image_job.is_none(), Button::new(title))
            .on_hover_text(format!(
                "Choose a PNG or JPEG for track {ch:02X}, or drop one on a track in F2, F3 or F7. Keeps audio and notes."
            ))
            .clicked()
            && let Some(path) = rfd::FileDialog::new()
                .add_filter("Picture", &["png", "jpg", "jpeg"])
                .pick_file()
        {
            self.load_picture(ui.ctx(), ch, path);
        }
    }

    pub(crate) fn load_picture(&mut self, ctx: &Context, ch: usize, path: PathBuf) {
        if self.deck.image_job.is_some() {
            self.status = "A picture is loading · Drop again when it finishes".into();
            return;
        }
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        self.deck.image_job = Some(Import { track: ch, rx });
        self.status = format!("Loading picture for {ch:02X}…");
        std::thread::spawn(move || {
            let _ = tx.send(library::picture::load(&path));
            ctx.request_repaint();
        });
    }

    pub(crate) fn poll_picture(&mut self) {
        let Some(job) = &self.deck.image_job else {
            return;
        };
        let ch = job.track;
        let result = match job.rx.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return,
            Err(_) => Err(anyhow::anyhow!("Picture worker stopped")),
            Ok(value) => value,
        };
        self.deck.image_job = None;
        let Ok(mut image) = result else {
            self.status = format!("Picture failed · {:#}", result.unwrap_err());
            return;
        };
        if ch >= self.song.tracks.len() {
            self.status = "Picture target no longer exists".into();
            return;
        }
        let other: usize = self
            .song
            .tracks
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != ch)
            .filter_map(|(_, t)| t.picture.as_ref())
            .map(|p| p.rgba.len())
            .sum();
        if other + image.rgba.len() > library::picture::BUDGET {
            self.status = "Track pictures would exceed 256 MiB".into();
            return;
        }
        image.notes_only = self.song.tracks[ch]
            .picture
            .as_ref()
            .is_some_and(|p| p.notes_only);
        self.remember();
        self.status = format!("{:02X} · {} · Edit picture in F7", ch, image.title);
        self.song.tracks[ch].picture = Some(image);
        self.song.add_video_layer(ch);
        if let Some(layer) = self.song.video_layers.iter_mut().find(|l| l.track == ch) {
            layer.source = LayerSource::Picture;
        }
        self.visuals.selected = Some(ch);
        self.change();
    }

    pub(crate) fn picture_controls(&mut self, ui: &mut Ui, ch: usize) {
        self.picture_button(ui, ch);
        let Some(image) = &self.song.tracks[ch].picture else {
            return;
        };
        ui.add(Label::new(RichText::new(&image.title).small().color(MUTED)).truncate())
            .on_hover_text(&image.title);
        let mut notes = image.notes_only;
        ui.horizontal(|ui| {
            if ui
                .checkbox(&mut notes, "Notes only")
                .on_hover_text("Show the picture only while this track sounds")
                .changed()
            {
                self.remember();
                self.song.tracks[ch].picture.as_mut().unwrap().notes_only = notes;
                self.change();
            }
            if ui.small_button("Remove").clicked() {
                self.remember();
                self.song.tracks[ch].picture = None;
                self.song
                    .video_layers
                    .retain(|l| l.track != ch || l.source != LayerSource::Picture);
                self.song.video_layers_cleared = self.song.video_layers.is_empty();
                self.change();
            }
        });
    }
}
