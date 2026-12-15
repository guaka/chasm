use super::*;
use std::io::Cursor;

#[derive(Default)]
pub(super) struct Page {
    images: Vec<Option<TextureHandle>>,
    replies: Option<mpsc::Receiver<(usize, Option<ColorImage>)>>,
}

fn decode(bytes: &[u8]) -> Option<ColorImage> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    if !matches!(
        reader.format(),
        Some(image::ImageFormat::Jpeg | image::ImageFormat::Png)
    ) {
        return None;
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(2048);
    limits.max_image_height = Some(2048);
    limits.max_alloc = Some(24 * 1024 * 1024);
    reader.limits(limits);
    let rgb = reader.decode().ok()?.thumbnail(192, 108).to_rgb8();
    Some(ColorImage::from_rgb(
        [rgb.width() as usize, rgb.height() as usize],
        &rgb,
    ))
}

impl Page {
    pub(super) fn update(&mut self, ctx: &Context, clips: &[Clip]) {
        if self.images.is_empty() && !clips.is_empty() {
            self.images.resize(clips.len(), None);
            let (tx, rx) = mpsc::channel();
            self.replies = Some(rx);
            // Dropping the page disconnects both workers, including stale replies.
            for start in 0..2 {
                let jobs: Vec<_> = clips
                    .iter()
                    .cloned()
                    .enumerate()
                    .skip(start)
                    .step_by(2)
                    .collect();
                let (tx, ctx) = (tx.clone(), ctx.clone());
                std::thread::spawn(move || {
                    for (i, clip) in jobs {
                        let image = clip.thumbnail().and_then(|bytes| decode(&bytes));
                        if tx.send((i, image)).is_err() {
                            break;
                        }
                        ctx.request_repaint();
                    }
                });
            }
        }
        if let Some(rx) = &self.replies {
            for (i, image) in rx.try_iter() {
                self.images[i] = image.map(|pixels| {
                    ctx.load_texture("clip thumbnail", pixels, TextureOptions::LINEAR)
                });
            }
        }
    }

    pub(super) fn show(&self, ui: &mut Ui, index: usize) -> Response {
        let (rect, response) = ui.allocate_exact_size(vec2(80., 45.), Sense::click());
        ui.painter().rect_filled(rect, 3., Color32::BLACK);
        if let Some(texture) = &self.images[index] {
            let size = texture.size_vec2();
            let fit = (rect.width() / size.x).min(rect.height() / size.y);
            ui.painter().image(
                texture.id(),
                Rect::from_center_size(rect.center(), size * fit),
                Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                Color32::WHITE,
            );
        } else {
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                "▶",
                FontId::proportional(15.),
                MUTED,
            );
        }
        response.on_hover_cursor(CursorIcon::PointingHand)
    }
}

#[test]
fn thumbnails_preserve_aspect_and_ignore_bad_images() {
    let mut bytes = Vec::new();
    image::RgbImage::new(400, 200)
        .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Jpeg)
        .unwrap();
    assert_eq!(decode(&bytes).unwrap().size, [192, 96]);
    assert!(decode(b"unavailable").is_none());
}
