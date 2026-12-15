//! Track pictures use bounded, content-addressed RGBA assets, independent of audio.
use super::{digest, put_asset, read, read_bounded};
use anyhow::{Context, Result, ensure};
use engine::{Song, Still};
use std::{io::Cursor, path::Path};

const EDGE: usize = 2048;
pub const BUDGET: usize = 256 * 1024 * 1024;

pub fn load(path: &Path) -> Result<Still> {
    let mut reader = image::ImageReader::new(Cursor::new(read(path)?)).with_guessed_format()?;
    ensure!(
        matches!(
            reader.format(),
            Some(image::ImageFormat::Png | image::ImageFormat::Jpeg)
        ),
        "Choose a PNG or JPEG"
    );
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    use image::ImageDecoder;
    let mut decoder = reader.into_decoder()?;
    let orientation = decoder.orientation()?;
    let mut image = image::DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    if image.width().max(image.height()) > EDGE as u32 {
        image = image.thumbnail(EDGE as u32, EDGE as u32);
    }
    let size = [image.width() as usize, image.height() as usize];
    let rgba = image.into_rgba8().into_raw();
    Ok(Still {
        title: path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        path: format!("pictures/{}.rgba", digest(&rgba)),
        size,
        rgba: rgba.into(),
        notes_only: false,
    })
}

fn length(pic: &Still, total: &mut usize) -> Result<usize> {
    ensure!(
        pic.size.iter().all(|n| (1..=EDGE).contains(n)),
        "Invalid picture dimensions"
    );
    let bytes = pic.size[0] * pic.size[1] * 4;
    *total += bytes;
    ensure!(*total <= BUDGET, "Track pictures exceed 256 MiB");
    Ok(bytes)
}

pub(super) fn store(root: &Path, song: &mut Song) -> Result<()> {
    let mut total = 0;
    for pic in song.tracks.iter_mut().filter_map(|t| t.picture.as_mut()) {
        ensure!(
            length(pic, &mut total)? == pic.rgba.len(),
            "Invalid picture data"
        );
        let name = format!("{}.rgba", digest(&pic.rgba));
        put_asset(&root.join("pictures"), &name, &pic.rgba)?;
        pic.path = format!("pictures/{name}");
    }
    Ok(())
}

pub(super) fn hydrate(root: &Path, song: &mut Song) -> Result<()> {
    let mut total = 0;
    for pic in song.tracks.iter_mut().filter_map(|t| t.picture.as_mut()) {
        let bytes = length(pic, &mut total)?;
        let hash = pic
            .path
            .strip_prefix("pictures/")
            .and_then(|s| s.strip_suffix(".rgba"))
            .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .context("Invalid picture path")?;
        let file = root
            .join(&pic.path)
            .canonicalize()
            .with_context(|| format!("Missing picture {}", pic.title))?;
        ensure!(file.starts_with(root), "Picture outside project");
        let data = read_bounded(&file, bytes)?;
        ensure!(
            data.len() == bytes && digest(&data) == hash,
            "Picture content changed"
        );
        pic.rgba = data.into();
    }
    Ok(())
}

#[test]
fn picture_survives_offline_with_alpha_and_original_sound() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("portrait.png");
    let out = dir.path().join("song.json");
    image::RgbaImage::from_pixel(2, 4, image::Rgba([1, 2, 3, 111])).save(&path)?;
    let mut song = Song::blank();
    let kind = song.instruments[0].kind;
    song.tracks[0].picture = Some(load(&path)?);
    song.add_video_layer(0);
    song.video_layers[0].source = engine::LayerSource::Picture;
    super::save(&out, &song)?;
    std::fs::remove_file(path)?;
    let saved = super::load(&out)?;
    let picture = saved.tracks[0].picture.as_ref().unwrap();
    assert_eq!(picture.size, [2, 4]);
    assert_eq!(picture.rgba[3], 111);
    assert_eq!(saved.instruments[0].kind, kind);
    std::fs::write(dir.path().join(&picture.path), [0; 32])?;
    assert!(super::load(&out).is_err());
    Ok(())
}
