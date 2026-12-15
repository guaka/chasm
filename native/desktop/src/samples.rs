use super::*;
use library::{History, Item};

#[derive(PartialEq, Copy, Clone)]
enum Tab {
    Local,
    Online,
    Favorites,
    Recent,
}

pub struct Browser {
    pub history: History,
    pub results: Vec<Item>,
    pub selected: Option<(Item, Sample)>,
    tab: Tab,
    local: Vec<Item>,
    query: String,
    page: u32,
    duration: u32,
    peaks: Vec<f32>,
    peaks_path: String,
}

impl Default for Browser {
    fn default() -> Self {
        Self {
            history: History::load(),
            results: vec![],
            selected: None,
            tab: Tab::Online,
            local: vec![],
            query: "kick".into(),
            page: 1,
            duration: 5,
            peaks: vec![],
            peaks_path: String::new(),
        }
    }
}

impl Browser {
    fn search_bar(&mut self, ui: &mut Ui) -> Option<(String, u32, u32)> {
        let mut requested = None;
        ui.horizontal_wrapped(|ui| {
            let input = ui.add(
                TextEdit::singleline(&mut self.query)
                    .desired_width(165.)
                    .hint_text("Search Openverse"),
            );
            let enter = input.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            let old_duration = self.duration;
            let duration = |s| {
                if s == 0 {
                    "Any length".to_string()
                } else {
                    format!("Up to {s}s")
                }
            };
            ComboBox::from_id_salt("sample-length")
                .selected_text(duration(self.duration))
                .show_ui(ui, |ui| {
                    for s in [1, 2, 5, 10, 30, 60, 0] {
                        ui.selectable_value(&mut self.duration, s, duration(s));
                    }
                });
            if accent(ui, "Search")
                || enter
                || (self.duration != old_duration && !self.results.is_empty())
            {
                requested = Some(1);
            }
            ui.colored_label(AQUA, "CC0");
            if ui.add_enabled(self.page > 1, Button::new("‹")).clicked() {
                requested = Some(self.page - 1);
            }
            label(ui, format!("Page {}", self.page));
            if ui.add_enabled(self.page < 1000, Button::new("›")).clicked() {
                requested = Some(self.page + 1);
            }
        });
        requested.map(|page| {
            self.page = page;
            self.results.clear();
            (self.query.clone(), page, self.duration)
        })
    }

    fn list(&self, ui: &mut Ui) -> Option<Item> {
        let items = match self.tab {
            Tab::Online => &self.results,
            Tab::Local => &self.local,
            Tab::Favorites => &self.history.favorites,
            Tab::Recent => &self.history.recent,
        };
        let mut chosen = None;
        let height = (ui.available_height() - 175.).max(60.);
        ui.allocate_ui(vec2(ui.available_width(), height), |ui| {
            if items.is_empty() {
                ui.add_space(12.);
                let hint = match self.tab {
                    Tab::Online => {
                        "Search CC0 audio. Try a longer duration or another page if empty."
                    }
                    Tab::Local => "Choose audio files or drop them here to audition.",
                    Tab::Favorites => "Favorite a preview to keep it here.",
                    Tab::Recent => "Sounds you preview appear here.",
                };
                label(ui, hint);
                return;
            }
            ScrollArea::vertical()
                .id_salt(("sounds", self.tab as u8, self.page))
                .max_height(height)
                .auto_shrink([false, false])
                .show_rows(ui, 37., items.len(), |ui, range| {
                    for item in &items[range] {
                        let selected = self
                            .selected
                            .as_ref()
                            .is_some_and(|(current, _)| current == item);
                        if sound_row(ui, item, selected) {
                            chosen = Some(item.clone());
                        }
                    }
                });
        });
        chosen
    }

    fn waveform(&mut self, ui: &mut Ui) {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 56.), Sense::hover());
        let painter = ui.painter_at(r);
        painter.rect_filled(r, 5., INK);
        painter.hline(r.x_range(), r.center().y, Stroke::new(1_f32, MUTED));
        let Some((_, sample)) = &self.selected else {
            return;
        };
        if self.peaks_path != sample.path {
            self.peaks_path.clone_from(&sample.path);
            self.peaks = sample
                .pcm
                .chunks(sample.pcm.len().div_ceil(1024).max(1))
                .map(|block| block.iter().fold(0f32, |peak, x| peak.max(x.abs())))
                .collect();
        }
        let width = r.width() / self.peaks.len().max(1) as f32;
        for (i, &peak) in self.peaks.iter().enumerate() {
            let x = r.left() + (i as f32 + 0.5) * width;
            let h = peak * r.height() * 0.48;
            painter.vline(
                x,
                r.center().y - h..=r.center().y + h,
                Stroke::new(width.max(1.), AQUA),
            );
        }
    }
}

fn sound_row(ui: &mut Ui, item: &Item, selected: bool) -> bool {
    let duration = if item.duration > 0. {
        format!("{:.2}s   ", item.duration)
    } else {
        String::new()
    };
    let quality = if item.preview { " preview" } else { "" };
    let subtitle = format!(
        "{duration}{}{quality}   {}   {}   {}",
        item.format.to_uppercase(),
        item.source,
        item.license,
        item.creator
    );
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 37.), Sense::click());
    let bg = if selected {
        Color32::from_rgb(44, 63, 59)
    } else if response.hovered() {
        Color32::from_rgb(40, 47, 59)
    } else {
        PANEL
    };
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4., bg);
    painter.text(
        rect.left_center() + vec2(9., 0.),
        Align2::LEFT_CENTER,
        "▶",
        FontId::proportional(13.),
        if selected { LIME } else { AQUA },
    );
    for (dy, text, size, color) in [
        (10., item.title.as_str(), 13., Color32::WHITE),
        (26., subtitle.as_str(), 11., MUTED),
    ] {
        painter.text(
            rect.left_top() + vec2(32., dy),
            Align2::LEFT_CENTER,
            text,
            FontId::monospace(size),
            color,
        );
    }
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(format!("{}\n{}", item.title, subtitle))
        .clicked()
}

impl App {
    pub(super) fn samples(&mut self, ui: &mut Ui) {
        let target = self.media_track();
        let mut search = None;
        let mut fetch = None;
        let browser = &mut self.browser;
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("SAMPLES").strong().color(LIME));
            for (tab, name) in [
                (Tab::Local, "Local"),
                (Tab::Online, "Openverse"),
                (Tab::Favorites, "Favorites"),
                (Tab::Recent, "Recent"),
            ] {
                ui.selectable_value(&mut browser.tab, tab, name);
            }
        });
        ui.separator();
        let dropped = ui.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect::<Vec<_>>()
        });
        if !dropped.is_empty() {
            browser.tab = Tab::Local;
        }
        ui.add_enabled_ui(self.job.is_none(), |ui| {
            match browser.tab {
                Tab::Online => search = browser.search_bar(ui),
                Tab::Local => {
                    let mut files = dropped;
                    ui.horizontal_wrapped(|ui| {
                        if accent(ui, "Choose files…") {
                            files = rfd::FileDialog::new()
                                .add_filter("Audio", &["wav", "flac", "mp3", "ogg", "oga"])
                                .pick_files()
                                .unwrap_or_default();
                        }
                        label(ui, "WAV    FLAC    MP3    OGG VORBIS");
                    });
                    if !files.is_empty() {
                        browser.local = files.iter().map(|p| Item::local(p)).collect();
                        fetch = browser.local.first().cloned();
                    }
                }
                Tab::Favorites | Tab::Recent => label(ui, "Click a sound to preview it."),
            }
            if let Some(item) = browser.list(ui) {
                fetch = Some(item);
            }
        });
        let mut assign = None;
        panel().show(ui, |ui| {
            browser.waveform(ui);
            let Some((item, sample)) = &browser.selected else {
                label(
                    ui,
                    "Select a sound to preview and load it onto the selected track.",
                );
                return;
            };
            ui.horizontal(|ui| {
                label(
                    ui,
                    format!(
                        "{:.2}s  /  {} Hz",
                        sample.pcm.len() as f32 / sample.rate as f32,
                        sample.rate
                    ),
                );
                if item.preview {
                    ui.colored_label(PEACH, "Compressed preview");
                }
                if item.page_url.starts_with("https://") {
                    ui.hyperlink_to("Source", &item.page_url);
                }
                ui.add(Label::new(&item.title).truncate())
                    .on_hover_text(&item.title);
            });
            ui.horizontal_wrapped(|ui| {
                if ui.button("▶ Preview").clicked() {
                    self.player.preview(sample.pcm.clone(), sample.rate);
                }
                if ui.button("■").on_hover_text("Stop preview").clicked() {
                    self.player.preview(std::sync::Arc::from([]), sample.rate);
                }
                let favorite = browser.history.favorites.contains(item);
                if ui
                    .button(if favorite { "Unfavorite" } else { "Favorite" })
                    .clicked()
                {
                    browser.history.toggle(item);
                    if let Err(e) = browser.history.save() {
                        self.status = e.to_string();
                    }
                }
                if accent(ui, &format!("Load onto track {:02X}", target)) {
                    assign = Some(sample.clone());
                }
            });
        });
        if let Some(sample) = assign {
            self.remember();
            self.status = format!("Loaded {} onto track {:02X}", sample.title, target);
            let previous = &self.song.instruments[target];
            let track = &mut self.song.tracks[target];
            if track.name == previous.name {
                track.name = sample.title.chars().take(16).collect();
            }
            let mut preset = Instrument::preset(Kind::Sampler);
            video::inherit_media(&mut preset, previous.clone());
            if previous.kind == Kind::Sampler {
                preset.sample_filter = previous.sample_filter;
                preset.filter_env = previous.filter_env.clone();
                preset.cutoff = previous.cutoff;
                preset.resonance = previous.resonance;
            }
            self.song.instruments[target] = Instrument {
                name: sample.title.chars().take(24).collect(),
                sample: Some(sample),
                ..preset
            };
            self.change();
        }
        if let Some((query, page, duration)) = search {
            self.job("Searching Openverse", move || {
                Ok(Completed::Found(library::search(&query, page, duration)?))
            });
        } else if let Some(item) = fetch {
            self.job("Preparing sample", move || {
                let sample = library::fetch(&item)?;
                Ok(Completed::Fetched(Box::new((item, sample))))
            });
        }
    }
}
