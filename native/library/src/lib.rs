//! Blocking library operations. Call from the desktop's background workers.
mod decode;
mod it;
mod openverse;
pub mod video;
pub mod picture;
pub use openverse::search;

use anyhow::{Context, Result, ensure};
use engine::{Sample, Song};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const MAX_FILE: usize = 64 * 1024 * 1024;
const MAX_PROJECT_FRAMES: usize = 128 * 1024 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub title: String,
    pub creator: String,
    pub source: String,
    pub license: String,
    pub format: String,
    pub url: String,
    pub page_url: String,
    pub duration: f32,
    pub preview: bool,
    local_path: Option<PathBuf>,
}

impl Item {
    pub fn local(path: &Path) -> Self {
        Self {
            title: path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into(),
            source: "Local".to_string(),
            format: path
                .extension()
                .unwrap_or_default()
                .to_string_lossy()
                .to_lowercase(),
            local_path: Some(path.to_owned()),
            ..Self::default()
        }
    }
}

fn history_path() -> Result<PathBuf> {
    Ok(dirs::data_local_dir()
        .context("No app data directory")?
        .join("Chasm/library.json"))
}

#[derive(Default, Debug, Clone, Serialize, Deserialize)]
pub struct History {
    pub favorites: Vec<Item>,
    pub recent: Vec<Item>,
}

impl History {
    pub fn load() -> Self {
        history_path()
            .ok()
            .and_then(|path| read(&path).ok())
            .and_then(|data| serde_json::from_slice(&data).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> Result<()> {
        write_atomic(&history_path()?, &serde_json::to_vec_pretty(self)?)
    }

    pub fn toggle(&mut self, item: &Item) {
        if let Some(i) = self.favorites.iter().position(|v| v == item) {
            self.favorites.remove(i);
        } else {
            self.favorites.push(item.clone());
        }
    }

    pub fn touch(&mut self, item: &Item) {
        self.recent.retain(|v| v != item);
        self.recent.insert(0, item.clone());
        self.recent.truncate(50);
    }
}

fn read(path: &Path) -> Result<Vec<u8>> {
    read_bounded(path, MAX_FILE)
}

fn read_bounded(path: &Path, limit: usize) -> Result<Vec<u8>> {
    let file = fs::File::open(path).with_context(|| format!("Cannot open {}", path.display()))?;
    ensure!(file.metadata()?.is_file(), "Expected an ordinary file");
    let length = usize::try_from(file.metadata()?.len())?;
    ensure!(length <= limit, "File exceeds {} MiB limit", limit >> 20);
    let mut bytes = Vec::with_capacity(length);
    file.take((limit + 1) as u64).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= limit,
        "File exceeds {} MiB limit",
        limit >> 20
    );
    Ok(bytes)
}

fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    write_bounded(path, data, MAX_FILE)
}

fn write_bounded(path: &Path, data: &[u8], limit: usize) -> Result<()> {
    ensure!(
        data.len() <= limit,
        "File exceeds {} MiB limit",
        limit >> 20
    );
    fs::create_dir_all(parent(path))?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent(path))?;
    tmp.write_all(data)?;
    tmp.persist(path)
        .with_context(|| format!("Cannot save {}", path.display()))?;
    Ok(())
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn asset_name(bytes: &[u8]) -> String {
    let ext = if bytes.starts_with(b"RIFF") {
        "wav"
    } else if bytes.starts_with(b"fLaC") {
        "flac"
    } else if bytes.starts_with(b"OggS") {
        "ogg"
    } else {
        "mp3"
    };
    format!("{}.{ext}", digest(bytes))
}

fn put_asset(dir: &Path, name: &str, data: &[u8]) -> Result<PathBuf> {
    let file = dir.join(name);
    if !file.exists() || read(&file)?.as_slice() != data {
        write_atomic(&file, data)?;
    }
    Ok(file)
}

pub fn fetch(item: &Item) -> Result<Sample> {
    let dir = dirs::data_local_dir()
        .context("No app data directory")?
        .join("Chasm/cache");
    fetch_in(&dir, item)
}

fn fetch_in(dir: &Path, item: &Item) -> Result<Sample> {
    // Preserve the URL -> blob mapping for offline favorites, including moved local files.
    let key = serde_json::to_vec(&(&item.local_path, &item.url))?;
    let index = dir.join("index").join(digest(&key));
    let local = item.local_path.as_ref().filter(|path| path.exists());
    let data: Arc<[u8]> = if let Some(path) = local {
        read(path)?.into()
    } else if let Some(hit) = read(&index)
        .ok()
        .and_then(|v| String::from_utf8(v).ok())
        .filter(|s| is_asset(s))
        .and_then(|name| {
            read(&dir.join(&name))
                .ok()
                .filter(|bytes| asset_name(bytes) == name)
        })
    {
        hit.into()
    } else {
        ensure!(
            item.local_path.is_none(),
            "Local sample is missing: {}",
            item.title
        );
        openverse::download(&item.url)?.into()
    };
    let (rate, pcm) = decode::audio(data.clone()).context("Cannot decode sample")?;
    let name = asset_name(&data);
    let path = put_asset(dir, &name, &data)?;
    write_atomic(&index, name.as_bytes())?;
    Ok(Sample {
        path: path.to_str().context("Non-UTF8 cache path")?.to_owned(),
        title: item.title.clone(),
        creator: item.creator.clone(),
        source: item.source.clone(),
        url: item.page_url.clone(),
        license: item.license.clone(),
        format: item.format.clone(),
        rate,
        pcm,
    })
}

fn is_asset(name: &str) -> bool {
    name.split_once('.').is_some_and(|(key, ext)| {
        key.len() == 64
            && key.bytes().all(|c| c.is_ascii_hexdigit())
            && matches!(ext, "wav" | "flac" | "mp3" | "ogg")
    })
}

/// Save media before replacing the JSON so failed saves preserve the previous project.
pub fn save(path: &Path, song: &Song) -> Result<()> {
    ensure!(
        !is_it(path),
        "Save imported modules as a Chasm JSON project"
    );
    write_atomic(path, &serde_json::to_vec(&portable_song(path, song)?)?)
}

fn portable_song(path: &Path, song: &Song) -> Result<Song> {
    song.validate()?;
    let mut portable = song.clone();
    let dir = parent(path).join("samples");
    let mut written = HashMap::new();
    let mut frames = 0;
    for sample in portable
        .instruments
        .iter_mut()
        .flat_map(|i| i.sample.iter_mut().chain(i.video_audio.iter_mut()))
    {
        if !written.contains_key(&sample.path) {
            frames += sample.pcm.len();
            ensure!(
                frames <= MAX_PROJECT_FRAMES,
                "Project samples exceed 512 MiB decoded"
            );
            let source = Path::new(&sample.path);
            let bytes = read(source)?;
            let name = asset_name(&bytes);
            if let Some(expected) = source
                .file_name()
                .and_then(|v| v.to_str())
                .filter(|v| is_asset(v))
            {
                ensure!(expected == name, "Sample changed on disk: {}", sample.path);
            }
            put_asset(&dir, &name, &bytes)?;
            written.insert(sample.path.clone(), format!("samples/{name}"));
        }
        sample.path.clone_from(&written[&sample.path]);
    }
    picture::store(parent(path), &mut portable)?;
    video::store(parent(path), &mut portable)?;
    Ok(portable)
}

pub fn is_it(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("it"))
}

pub fn load(path: &Path) -> Result<Song> {
    let json = read(path)?;
    if is_it(path) {
        let cache = dirs::data_local_dir()
            .context("No app data directory")?
            .join("Chasm/cache");
        return it::import(&json, &cache);
    }
    let song = Song::from_json(std::str::from_utf8(&json)?)?;
    hydrate(path, song)
}

fn hydrate(path: &Path, mut song: Song) -> Result<Song> {
    song.validate()?;
    let root = parent(path).canonicalize()?;
    let mut decoded = HashMap::new();
    let mut frames = 0;
    for sample in song
        .instruments
        .iter_mut()
        .flat_map(|i| i.sample.iter_mut().chain(i.video_audio.iter_mut()))
    {
        let name = sample
            .path
            .strip_prefix("samples/")
            .filter(|s| is_asset(s))
            .context("Invalid project sample path")?;
        let file = root.join(&sample.path);
        if !decoded.contains_key(&file) {
            let actual = file
                .canonicalize()
                .with_context(|| format!("Missing sample {}", file.display()))?;
            ensure!(actual.starts_with(&root), "Sample points outside project");
            let data = read(&actual)?;
            ensure!(
                asset_name(&data) == name,
                "Sample content changed: {}",
                file.display()
            );
            let (rate, pcm) = decode::audio(data.into())?;
            frames += pcm.len();
            ensure!(
                frames <= MAX_PROJECT_FRAMES,
                "Project samples exceed 512 MiB decoded"
            );
            decoded.insert(file.clone(), (rate, pcm));
        }
        let (rate, pcm) = &decoded[&file];
        sample.rate = *rate;
        sample.pcm = pcm.clone();
        sample.path = file.to_str().context("Non-UTF8 project path")?.to_owned();
    }
    picture::hydrate(&root, &mut song)?;
    video::hydrate(&root, &mut song)?;
    song.validate()?;
    Ok(song)
}

#[cfg(test)]
mod tests;

/// Keep the session separate from explicit project saves. The JSON is committed
/// only after its content-addressed samples are in the same private directory.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct EditorState {
    pub pattern: usize,
    pub instrument: usize,
    pub track: usize,
    pub row: usize,
    pub field: usize,
    pub octave: u8,
    pub step: usize,
    pub follow: bool,
    pub song_mode: bool,
    pub project: Option<PathBuf>,
    pub dirty: bool,
}
#[derive(Serialize, Deserialize)]
struct Session {
    #[serde(deserialize_with = "restore_song")]
    song: Song,
    editor: EditorState,
}

fn restore_song<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Song, D::Error> {
    Song::from_value(serde_json::Value::deserialize(d)?).map_err(serde::de::Error::custom)
}

pub fn session_path() -> Result<PathBuf> {
    Ok(dirs::data_local_dir()
        .context("No app data directory")?
        .join("Chasm/session/last.json"))
}

pub fn save_session(path: &Path, song: &Song, editor: EditorState) -> Result<()> {
    let state = Session {
        song: portable_song(path, song)?,
        editor,
    };
    write_atomic(path, &serde_json::to_vec(&state)?)
}
pub fn load_session(path: &Path) -> Result<Option<(Song, EditorState)>> {
    if !path.try_exists()? {
        return Ok(None);
    }
    let state: Session = serde_json::from_slice(&read(path)?)?;
    Ok(Some((hydrate(path, state.song)?, state.editor)))
}
