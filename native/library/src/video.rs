//! Commons and Internet Archive search and audiovisual instruments. Once cached or saved,
//! the fixed-size raw frames are playable offline without an FFmpeg installation.
mod archive;
mod sound;
use super::{digest, put_asset, read, write_atomic};
use crate::openverse::{download, request};
use anyhow::{Context, Result, ensure};
use engine::{Sample, Song, Video, VideoResolution};
use serde_json::Value;
pub use sound::has_sound;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

pub const FPS: usize = 20;
pub const FRAME: usize = VideoResolution::Compact.frame_bytes();

#[derive(Clone, Debug)]
pub struct Clip {
    pub title: String,
    pub creator: String,
    pub license: String,
    pub license_url: String,
    pub page: String,
    pub seconds: f32,
    thumbnail: Option<String>,
    url: String,
    hd_url: Option<String>,
    full_hd_url: Option<String>,
    resolution: VideoResolution,
}

impl Clip {
    pub fn thumbnail(&self) -> Option<Vec<u8>> {
        request(self.thumbnail.as_deref()?, &[], 512 * 1024).ok()
    }
}

fn plain(html: &str) -> String {
    let mut tag = false;
    let text: String = html
        .chars()
        .filter(|&c| match c {
            '<' => {
                tag = true;
                false
            }
            '>' => {
                tag = false;
                false
            }
            _ => !tag,
        })
        .collect();
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace("&amp;", "&")
}

fn parse(data: &[u8]) -> Result<(Vec<Clip>, bool)> {
    let body: Value = serde_json::from_slice(data)?;
    ensure!(
        body["error"].is_null(),
        "Commons search failed: {}",
        body["error"]["info"]
    );
    let mut clips = vec![];
    for page in body["query"]["pages"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.values())
    {
        let v = &page["videoinfo"][0];
        let meta = &v["extmetadata"];
        let field = |key: &str| meta[key]["value"].as_str().unwrap_or("");
        let license = field("LicenseShortName");
        let link = field("LicenseUrl").replace("http://", "https://");
        let prefix = "https://creativecommons.org/";
        let Some(path) = link.strip_prefix(prefix) else {
            continue;
        };
        if !["licenses/by/", "licenses/by-sa/", "publicdomain/zero/"]
            .iter()
            .any(|p| path.starts_with(p))
            || license.is_empty()
        {
            continue;
        }
        let derivative = |height| {
            v["derivatives"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|d| {
                    d["type"]
                        .as_str()
                        .is_some_and(|s| s.starts_with("video/webm"))
                })
                .min_by_key(|d| d["height"].as_u64().unwrap_or(0).abs_diff(height))
                .and_then(|d| d["src"].as_str())
                .filter(|url| url.starts_with("https://upload.wikimedia.org/"))
        };
        let url = derivative(360).or_else(|| v["url"].as_str()).unwrap_or("");
        let source = v["descriptionurl"].as_str().unwrap_or("");
        let seconds = v["duration"].as_f64().unwrap_or_default() as f32;
        if !url.starts_with("https://upload.wikimedia.org/")
            || !source.starts_with("https://commons.wikimedia.org/")
            || seconds <= 0.
        {
            continue;
        }
        clips.push(Clip {
            title: page["title"]
                .as_str()
                .unwrap_or("")
                .trim_start_matches("File:")
                .to_owned(),
            creator: plain(field("Artist")),
            license: license.into(),
            license_url: link,
            page: source.into(),
            seconds,
            thumbnail: v["thumburl"]
                .as_str()
                .filter(|url| {
                    url.starts_with("https://upload.wikimedia.org/")
                        && *url != v["url"].as_str().unwrap_or("")
                })
                .map(str::to_owned),
            url: url.into(),
            hd_url: derivative(720).map(str::to_owned),
            full_hd_url: derivative(1080).map(str::to_owned),
            resolution: VideoResolution::Compact,
        });
    }
    clips.sort_by(|a, b| a.seconds.total_cmp(&b.seconds));
    Ok((clips, body["continue"]["gsroffset"].is_number()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    Auto,
    Commons,
    Archive,
}

impl Source {
    pub fn name(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Commons => "Wikimedia Commons",
            Self::Archive => "Internet Archive",
        }
    }

    pub fn search(self, query: &str, page: u32) -> Result<(Self, Vec<Clip>, bool)> {
        ensure!(!query.trim().is_empty(), "Enter a search term");
        self.resolve(|provider| match provider {
            Self::Commons => search(query, page),
            Self::Archive => archive::search(query, page),
            Self::Auto => unreachable!(),
        })
    }

    fn resolve(
        self,
        lookup: impl Fn(Self) -> Result<(Vec<Clip>, bool)>,
    ) -> Result<(Self, Vec<Clip>, bool)> {
        if self != Self::Auto {
            let (clips, more) = lookup(self)?;
            return Ok((self, clips, more));
        }
        let first = match lookup(Self::Commons) {
            Ok((clips, more)) if !clips.is_empty() => return Ok((Self::Commons, clips, more)),
            other => other,
        };
        match lookup(Self::Archive) {
            Ok((clips, false)) if clips.is_empty() && matches!(first, Ok((_, true))) => {
                Ok((Self::Commons, clips, true))
            }
            Ok((clips, more)) => Ok((Self::Archive, clips, more)),
            Err(archive) => match first {
                Err(commons) => anyhow::bail!("{commons:#} · {archive:#}"),
                Ok((clips, more)) => Ok((Self::Commons, clips, more)),
            },
        }
    }
}

pub fn search(query: &str, page: u32) -> Result<(Vec<Clip>, bool)> {
    ensure!(!query.trim().is_empty(), "Enter a search term");
    parse(&request(
        "https://commons.wikimedia.org/w/api.php",
        &[
            ("action", "query"),
            ("format", "json"),
            ("generator", "search"),
            ("gsrnamespace", "6"),
            ("gsrsearch", &format!("{} filetype:video", query.trim())),
            ("gsrlimit", "20"),
            ("gsroffset", &page.saturating_mul(20).to_string()),
            ("prop", "videoinfo"),
            ("viurlwidth", "250"),
            ("viprop", "url|size|extmetadata|derivatives"),
            ("viextmetadatafilter", "LicenseShortName|LicenseUrl|Artist"),
        ],
        4 * 1024 * 1024,
    )?)
}

const MAX_FRAMES: usize = 120;
pub const PROJECT_BYTES: usize = 512 * 1024 * 1024;

pub fn frame_limit(resolution: VideoResolution) -> usize {
    MAX_FRAMES.min(PROJECT_BYTES / resolution.frame_bytes())
}

fn valid_size(bytes: usize, resolution: VideoResolution) -> bool {
    let frame = resolution.frame_bytes();
    bytes.is_multiple_of(frame) && (1..=frame_limit(resolution)).contains(&(bytes / frame))
}

// Only decoded video blobs may exceed the ordinary 64 MiB file limit.
const MAX_RGB: usize = PROJECT_BYTES;

fn put_rgb(dir: &Path, name: &str, data: &[u8]) -> Result<()> {
    use std::io::Read;
    let path = dir.join(name);
    if path.exists() {
        let mut file = std::fs::File::open(&path)?;
        let mut buf = [0; 32768];
        let mut matches = file.metadata()?.len() == data.len() as u64;
        if matches {
            for part in data.chunks(buf.len()) {
                file.read_exact(&mut buf[..part.len()])?;
                if part != &buf[..part.len()] {
                    matches = false;
                    break;
                }
            }
        }
        if matches {
            return Ok(());
        }
    }
    super::write_bounded(&path, data, MAX_RGB)
}

fn asset_name(pixels: &[u8]) -> String {
    format!("{}.rgb24", digest(pixels))
}

fn valid_name(name: &str) -> bool {
    name.strip_suffix(".rgb24")
        .is_some_and(|id| id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn validate_timing(song: &Song) -> Result<()> {
    for instrument in &song.instruments {
        let Some(video) = &instrument.video else {
            continue;
        };
        let frames = video.frames();
        ensure!(
            (instrument.video_start as usize) < frames && instrument.video_end as usize <= frames,
            "Invalid clip bounds: {}",
            video.title
        );
        if instrument.kind == engine::Kind::Video {
            ensure!(
                instrument.sample.as_ref().is_some_and(
                    |s| s.rate == RATE as u32 && s.pcm.len() == frames * SAMPLES_PER_FRAME
                ),
                "Missing or mismatched soundtrack: {}",
                video.title
            );
        }
    }
    Ok(())
}

pub(super) fn store(root: &Path, song: &mut Song) -> Result<()> {
    validate_timing(song)?;
    let dir = root.join("videos");
    let mut written = HashSet::new();
    let mut total = 0;
    for video in song.instruments.iter_mut().filter_map(|i| i.video.as_mut()) {
        ensure!(
            valid_size(video.pixels.len(), video.resolution),
            "Invalid video frame count: {}",
            video.title
        );
        let name = asset_name(&video.pixels);
        if written.insert(name.clone()) {
            total += video.pixels.len();
            ensure!(total <= PROJECT_BYTES, "Project videos exceed 512 MiB");
            put_rgb(&dir, &name, &video.pixels)?;
        }
        video.path = format!("videos/{name}");
    }
    Ok(())
}

pub(super) fn hydrate(root: &Path, song: &mut Song) -> Result<()> {
    let mut decoded: HashMap<String, Arc<[u8]>> = HashMap::new();
    let mut total = 0;
    for video in song.instruments.iter_mut().filter_map(|i| i.video.as_mut()) {
        let name = video
            .path
            .strip_prefix("videos/")
            .filter(|s| valid_name(s))
            .context("Invalid project video path")?;
        let file = root.join(&video.path);
        if !decoded.contains_key(name) {
            let actual = file
                .canonicalize()
                .with_context(|| format!("Missing video {}", file.display()))?;
            ensure!(actual.starts_with(root), "Video points outside project");
            let length = usize::try_from(actual.metadata()?.len())?;
            ensure!(
                valid_size(length, video.resolution),
                "Invalid video frame count: {}",
                file.display()
            );
            total += length;
            ensure!(total <= PROJECT_BYTES, "Project videos exceed 512 MiB");
            let data = super::read_bounded(&actual, length)?;
            ensure!(
                data.len() == length && asset_name(&data) == name,
                "Video content changed: {}",
                file.display()
            );
            decoded.insert(name.into(), data.into());
        }
        video.pixels = decoded[name].clone();
        ensure!(
            valid_size(video.pixels.len(), video.resolution),
            "Invalid video dimensions"
        );
        video.path = file.to_str().context("Non-UTF8 project path")?.to_owned();
    }
    validate_timing(song)
}

const RATE: usize = 48000;
const SAMPLES_PER_FRAME: usize = RATE / FPS;

struct Decoded {
    pixels: Vec<u8>,
    wav: Vec<u8>,
    silent: bool,
}

fn cache_dir() -> Result<PathBuf> {
    Ok(dirs::data_local_dir()
        .context("No app data directory")?
        .join("Chasm/cache/videos"))
}

pub fn load_clip(clip: &Clip) -> Result<(Video, Sample)> {
    load_in(&cache_dir()?, clip, || remote(clip))
}

pub fn load_clip_at(clip: &Clip, resolution: VideoResolution) -> Result<(Video, Sample)> {
    let mut selected = clip.clone();
    selected.resolution = resolution;
    if resolution == VideoResolution::FullHd
        && let Some(url) = selected.full_hd_url.take()
    {
        selected.url = url;
    } else if resolution != VideoResolution::Compact
        && let Some(url) = selected.hd_url.take()
    {
        selected.url = url;
    }
    load_clip(&selected)
}

fn media_url(clip: &Clip) -> Result<String> {
    if clip.url.starts_with("https://archive.org/metadata/") {
        archive::media_url(clip, &request(&clip.url, &[], 4 * 1024 * 1024)?)
    } else {
        Ok(clip.url.clone())
    }
}

fn remote(clip: &Clip) -> Result<Decoded> {
    let mut file = tempfile::NamedTempFile::new()?;
    file.write_all(&download(&media_url(clip)?)?)?;
    decode(file.path(), clip.resolution)
}

pub fn load_local(path: &Path) -> Result<(Video, Sample)> {
    load_local_at(path, VideoResolution::Compact)
}

pub fn load_local_at(path: &Path, resolution: VideoResolution) -> Result<(Video, Sample)> {
    local_in(&cache_dir()?, path, resolution)
}

fn local_in(dir: &Path, path: &Path, resolution: VideoResolution) -> Result<(Video, Sample)> {
    let path = path.canonicalize()?;
    let meta = path.metadata()?;
    ensure!(meta.is_file(), "Select a video file");
    let clip = Clip {
        title: path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into(),
        creator: String::new(),
        license: String::new(),
        license_url: String::new(),
        page: String::new(),
        seconds: 0.,
        resolution,
        hd_url: None,
        full_hd_url: None,
        thumbnail: None,
        url: format!("local:{path:?}:{}:{:?}", meta.len(), meta.modified()?),
    };
    load_in(dir, &clip, || decode(&path, resolution))
}

fn cached(dir: &Path, index: &Path, resolution: VideoResolution) -> Option<Decoded> {
    let (name, audio, silent): (String, String, bool) =
        serde_json::from_slice(&read(index).ok()?).ok()?;
    if !valid_name(&name) || !super::is_asset(&audio) || !audio.ends_with(".wav") {
        return None;
    }
    let pixels = super::read_bounded(
        &dir.join(&name),
        resolution.frame_bytes() * frame_limit(resolution),
    )
    .ok()?;
    let wav = read(&dir.join(&audio)).ok()?;
    (valid_size(pixels.len(), resolution)
        && asset_name(&pixels) == name
        && super::asset_name(&wav) == audio)
        .then_some(Decoded {
            pixels,
            wav,
            silent,
        })
}

fn load_in(
    dir: &Path,
    clip: &Clip,
    on_miss: impl FnOnce() -> Result<Decoded>,
) -> Result<(Video, Sample)> {
    // Background-only lock prevents simultaneous previews of one URL downloading twice.
    static CACHE: Mutex<()> = Mutex::new(());
    let _guard = CACHE.lock().unwrap_or_else(|err| err.into_inner());
    let resolution = clip.resolution;
    let key = if resolution == VideoResolution::Compact {
        digest(clip.url.as_bytes())
    } else {
        digest(format!("{}p:{}", resolution.size()[1], clip.url).as_bytes())
    };
    let index = dir.join("index").join(key);
    let hit = cached(dir, &index, resolution);
    let save = hit.is_none();
    let Decoded {
        pixels,
        wav,
        silent,
    } = match hit {
        Some(hit) => hit,
        None => on_miss()?,
    };
    ensure!(valid_size(pixels.len(), resolution), "Invalid frame count");
    let name = asset_name(&pixels);
    let audio = super::asset_name(&wav);
    let wav: Arc<[u8]> = wav.into();
    let (rate, pcm) = super::decode::audio(wav.clone())?;
    ensure!(
        rate == RATE as u32
            && pcm.len() == pixels.len() / resolution.frame_bytes() * SAMPLES_PER_FRAME,
        "Invalid video audio length"
    );
    if save {
        put_rgb(dir, &name, &pixels)?;
        put_asset(dir, &audio, &wav)?;
        write_atomic(&index, &serde_json::to_vec(&(&name, &audio, silent))?)?;
    }
    let video = Video {
        resolution,
        title: clip.title.clone(),
        creator: clip.creator.clone(),
        license: clip.license.clone(),
        license_url: clip.license_url.clone(),
        page: clip.page.clone(),
        path: dir
            .join(name)
            .to_str()
            .context("Non-UTF8 video path")?
            .to_owned(),
        pixels: pixels.into(),
    };
    let sample = Sample {
        title: clip.title.clone(),
        creator: clip.creator.clone(),
        license: clip.license.clone(),
        source: if clip.page.is_empty() {
            "Local"
        } else if clip.page.starts_with("https://archive.org/details/") {
            Source::Archive.name()
        } else {
            Source::Commons.name()
        }
        .into(),
        url: clip.page.clone(),
        path: dir
            .join(audio)
            .to_str()
            .context("Non-UTF8 audio path")?
            .to_owned(),
        format: if silent { "wav (silent)" } else { "wav" }.into(),
        rate,
        pcm,
    };
    Ok((video, sample))
}

pub fn preview(clip: &Clip) -> Result<Vec<u8>> {
    Ok(load_clip(clip)?.0.pixels.to_vec())
}

pub fn ffmpeg() -> Command {
    let exe = ["/opt/homebrew/bin/ffmpeg", "/usr/local/bin/ffmpeg"]
        .into_iter()
        .find(|p| Path::new(p).is_file())
        .unwrap_or("ffmpeg");
    let mut cmd = Command::new(exe);
    cmd.args(["-nostdin", "-y", "-v", "error", "-threads", "2"]);
    cmd
}

fn input(path: &Path) -> Command {
    // Never let supplied files open playlists or network protocols.
    let mut cmd = ffmpeg();
    cmd.args([
        "-protocol_whitelist",
        "file",
        "-format_whitelist",
        "matroska,webm,ogg,mov,mp4,m4a,3gp,3g2,mj2,avi",
        "-i",
    ])
    .arg(path);
    cmd
}

fn decode(path: &Path, resolution: VideoResolution) -> Result<Decoded> {
    let [width, height] = resolution.size();
    let filter = format!(
        "fps={FPS},scale={width}:{height}:force_original_aspect_ratio=decrease,pad={width}:{height}:(ow-iw)/2:(oh-ih)/2"
    );
    let output = input(path)
        .args([
            "-map",
            "0:v:0",
            "-an",
            "-sn",
            "-dn",
            "-frames:v",
            &frame_limit(resolution).to_string(),
            "-vf",
            &filter,
            "-pix_fmt",
            "rgb24",
            "-f",
            "rawvideo",
            "pipe:1",
        ])
        .stderr(Stdio::null())
        .output()
        .context("Install FFmpeg for clip playback (brew install ffmpeg)")?;
    ensure!(
        output.status.success() && valid_size(output.stdout.len(), resolution),
        "Could not decode this video. Try another clip."
    );
    let pixels = output.stdout;
    let frames = pixels.len() / resolution.frame_bytes();
    // Drive exact audio length from emitted frames, independent of container duration.
    let audio = tempfile::NamedTempFile::new()?;
    let samples = frames * SAMPLES_PER_FRAME;
    let af = format!("aresample={RATE},apad=whole_len={samples},atrim=end_sample={samples}");
    let render = |cmd: &mut Command| {
        cmd.args([
            "-map",
            "0:a:0",
            "-vn",
            "-ac",
            "1",
            "-af",
            &af,
            "-c:a",
            "pcm_s16le",
            "-f",
            "wav",
        ])
        .arg(audio.path())
        .output()
    };
    let result = render(&mut input(path))?;
    let silent = !result.status.success()
        && String::from_utf8_lossy(&result.stderr).contains("matches no streams");
    if silent {
        let mute = render(ffmpeg().args(["-f", "lavfi", "-i", "anullsrc=r=48000:cl=mono"]))?;
        ensure!(mute.status.success(), "Could not create silent soundtrack");
    } else {
        ensure!(result.status.success(), "Could not decode clip audio");
    }
    Ok(Decoded {
        pixels,
        wav: read(audio.path())?,
        silent,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn filter_licenses() {
        let mut v = serde_json::json!({"query":{"pages":{"1":{"title":"File:Waves.webm","videoinfo":[{
            "duration":4.5, "url":"https://upload.wikimedia.org/waves.webm","descriptionurl":"https://commons.wikimedia.org/wiki/File:Waves.webm",
            "extmetadata":{"LicenseShortName":{"value":"CC BY 4.0"},"LicenseUrl":{"value":"https://creativecommons.org/licenses/by/4.0"},"Artist":{"value":"<b>A &amp; B</b>"}}
        }]}}}});
        assert_eq!(
            parse(v.to_string().as_bytes()).unwrap().0[0].creator,
            "A & B"
        );
        for (url, expected) in [
            ("https://upload.wikimedia.org/thumb/waves.jpg", true),
            ("https://example.com/image.jpg", false),
            ("https://upload.wikimedia.org/waves.webm", false),
        ] {
            v["query"]["pages"]["1"]["videoinfo"][0]["thumburl"] = url.into();
            let clips = parse(v.to_string().as_bytes()).unwrap().0;
            assert_eq!(clips[0].thumbnail.as_deref(), expected.then_some(url));
        }
        v["query"]["pages"]["1"]["videoinfo"][0]["extmetadata"]["LicenseUrl"]["value"] =
            "https://example.com".into();
        assert!(parse(v.to_string().as_bytes()).unwrap().0.is_empty());
    }
    #[test]
    #[ignore = "Uses Wikimedia Commons and FFmpeg"]
    fn live_clip() -> Result<()> {
        let (clips, _) = search("waves", 0)?;
        let clip = clips.first().context("No clips")?;
        println!("{} {} {}", clip.title, clip.license, clip.page);
        let cache = tempfile::tempdir()?;
        let (video, sample) = load_in(cache.path(), clip, || remote(clip))?;
        let pixels = video.pixels;
        let cached = load_in(cache.path(), clip, || panic!("duplicate video download"))?;
        assert_eq!(cached.0.pixels, pixels);
        assert_eq!(cached.1.pcm, sample.pcm);
        println!("{} frames", pixels.len() / FRAME);
        assert!((1..=120).contains(&(pixels.len() / FRAME)));
        assert!(
            pixels
                .as_chunks::<FRAME>()
                .0
                .iter()
                .skip(1)
                .any(|p| p != &pixels[..FRAME])
        );
        Ok(())
    }

    #[test]
    fn offline_round_trip_and_integrity() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut song = Song::default();
        song.instruments[0].video = Some(Video {
            resolution: VideoResolution::Compact,
            title: "Clip".into(),
            creator: "Maker".into(),
            license: "CC BY".into(),
            license_url: "https://creativecommons.org/licenses/by/4.0/".into(),
            page: "https://example.com/clip".into(),
            path: "/tmp/unsaved".into(),
            pixels: vec![10; FRAME * 2].into(),
        });
        song.instruments[1].video = song.instruments[0].video.clone();
        let original = tmp.path().join("original");
        let project = original.join("song.json");
        crate::save(&project, &song)?;
        assert_eq!(std::fs::read_dir(original.join("videos"))?.count(), 1);
        let mut json: Value = serde_json::from_slice(&read(&project)?)?;
        let stored = &json["instruments"][0]["video"];
        assert!(stored["path"].as_str().unwrap().starts_with("videos/"));
        assert!(stored.get("pixels").is_none());
        let moved = tmp.path().join("moved");
        std::fs::rename(original, &moved)?;
        let file = moved.join("song.json");
        let restored = crate::load(&file)?;
        let video = restored.instruments[0].video.as_ref().unwrap();
        assert_eq!(video.creator, "Maker");
        assert_eq!(video.license, "CC BY");
        assert_eq!(video.pixels.len(), 2 * FRAME);
        assert!(Arc::ptr_eq(
            &video.pixels,
            &restored.instruments[1].video.as_ref().unwrap().pixels
        ));
        for (field, invalid) in [("video_start", 2), ("video_end", 3)] {
            json["instruments"][0][field] = invalid.into();
            write_atomic(&file, &serde_json::to_vec(&json)?)?;
            assert!(crate::load(&file).is_err());
            json["instruments"][0][field] = 0.into();
        }
        let path = json["instruments"][0]["video"]["path"].take();
        json["instruments"][0]["video"]["path"] = "videos/../outside.rgb24".into();
        write_atomic(&file, &serde_json::to_vec(&json)?)?;
        assert!(crate::load(&file).is_err());
        json["instruments"][0]["video"]["path"] = path;
        write_atomic(&file, &serde_json::to_vec(&json)?)?;
        std::fs::write(&video.path, vec![0; FRAME * 2])?;
        assert!(
            crate::load(&file)
                .unwrap_err()
                .to_string()
                .contains("Video content changed")
        );
        std::fs::remove_file(&video.path)?;
        assert!(
            crate::load(&file)
                .unwrap_err()
                .to_string()
                .contains("Missing video")
        );
        assert_eq!(frame_limit(VideoResolution::FullHd), 86);
        assert!(!valid_size(
            VideoResolution::FullHd.frame_bytes() * 87,
            VideoResolution::FullHd
        ));
        assert!(!valid_size(0, VideoResolution::Compact));
        assert!(!valid_size(FRAME - 1, VideoResolution::Compact));
        assert!(valid_size(FRAME * 120, VideoResolution::Compact));
        assert!(!valid_size(FRAME * 121, VideoResolution::Compact));
        Ok(())
    }

    #[test]
    #[ignore = "Uses FFmpeg and a temporary HD clip"]
    fn hd_cache_and_project() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("hd.mkv");
        ensure!(
            ffmpeg()
                .args([
                    "-f",
                    "lavfi",
                    "-i",
                    "testsrc2=s=1280x720:r=20:d=1.3",
                    "-c:v",
                    "ffv1"
                ])
                .arg(&path)
                .status()?
                .success(),
            "Cannot generate HD video"
        );
        let mut song = Song::blank();
        for (i, resolution) in [
            VideoResolution::Compact,
            VideoResolution::Standard,
            VideoResolution::Hd,
            VideoResolution::FullHd,
        ]
        .into_iter()
        .enumerate()
        {
            let (clip, audio) = local_in(tmp.path(), &path, resolution)?;
            assert_eq!(clip.frames(), 26);
            assert_eq!(clip.pixels.len(), 26 * resolution.frame_bytes());
            assert_eq!(audio.pcm.len(), 26 * SAMPLES_PER_FRAME);
            let inst = &mut song.instruments[i];
            inst.kind = engine::Kind::Video;
            inst.video = Some(clip);
            inst.sample = Some(audio);
        }
        let hd = song.instruments[2].video.as_ref().unwrap();
        assert!(hd.pixels.len() > crate::MAX_FILE);
        let cached = local_in(tmp.path(), &path, VideoResolution::Hd)?;
        assert_eq!(cached.0.path, hd.path);
        let project = tmp.path().join("project/song.json");
        crate::save(&project, &song)?;
        let restored = crate::load(&project)?;
        for (a, b) in restored.instruments.iter().zip(&song.instruments).take(4) {
            let a = a.video.as_ref().unwrap();
            let b = b.video.as_ref().unwrap();
            assert_eq!(a.resolution, b.resolution);
            assert_eq!(a.frames(), 26);
            assert!(a.pixels == b.pixels);
        }
        Ok(())
    }

    #[test]
    #[ignore = "Uses FFmpeg to generate local test clips with and without audio"]
    fn local_soundtracks() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        for audio_length in ["0", "0.1", "0.8"] {
            let file = tmp.path().join(format!("test-{audio_length}.mkv"));
            let mut make = ffmpeg();
            make.args(["-f", "lavfi", "-i", "testsrc2=s=128x72:r=20:d=0.25"]);
            if audio_length != "0" {
                make.args([
                    "-f",
                    "lavfi",
                    "-i",
                    &format!("sine=frequency=440:sample_rate=44100:duration={audio_length}"),
                    "-ac",
                    "2",
                    "-c:a",
                    "pcm_s16le",
                ]);
            }
            ensure!(
                make.args(["-c:v", "ffv1"]).arg(&file).status()?.success(),
                "Cannot make clip"
            );
            assert_eq!(sound::probe(&file)?, audio_length != "0");
            let (video, audio) = local_in(tmp.path(), &file, VideoResolution::Compact)?;
            assert_eq!(video.pixels.len(), FRAME * 5);
            assert_eq!(audio.rate, 48000);
            assert_eq!(audio.pcm.len(), 12000);
            if audio_length == "0" {
                assert!(audio.pcm.iter().all(|v| *v == 0.));
                assert_eq!(audio.format, "wav (silent)");
            } else {
                assert_eq!(audio.format, "wav");
                assert!(audio.pcm[..4000].iter().any(|v| v.abs() > 0.05));
                assert_eq!(
                    audio.pcm[8000..].iter().any(|v| v.abs() > 0.05),
                    audio_length == "0.8"
                );
            }
            let mut song = Song::blank();
            let project = tmp.path().join("song.json");
            song.instruments[0].kind = engine::Kind::Video;
            song.instruments[0].video = Some(video);
            assert!(crate::save(&project, &song).is_err());
            song.instruments[0].sample = Some(audio.clone());
            song.instruments[1].video = song.instruments[0].video.clone();
            song.instruments[1].video_audio = Some(audio.clone());
            crate::save(&project, &song)?;
            let restored = crate::load(&project)?;
            assert!(Arc::ptr_eq(
                &restored.instruments[1].video_audio.as_ref().unwrap().pcm,
                &restored.instruments[0].sample.as_ref().unwrap().pcm
            ));
            assert_eq!(
                restored.instruments[0].sample.as_ref().unwrap().pcm,
                audio.pcm
            );
        }
        Ok(())
    }
}
