//! Wikimedia Commons search and bounded, silent FFmpeg previews for the visualizer.
use crate::openverse::{download, request};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

pub const WIDTH: usize = 512;
pub const HEIGHT: usize = 288;
pub const FPS: usize = 20;
pub const FRAME: usize = WIDTH * HEIGHT * 3;

#[derive(Clone, Debug)]
pub struct Clip {
    pub title: String,
    pub creator: String,
    pub license: String,
    pub license_url: String,
    pub page: String,
    pub seconds: f32,
    url: String,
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
        let url = v["derivatives"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|d| {
                d["type"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("video/webm"))
            })
            .min_by_key(|d| d["height"].as_u64().unwrap_or(0).abs_diff(360))
            .and_then(|d| d["src"].as_str())
            .or_else(|| v["url"].as_str())
            .unwrap_or("");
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
            url: url.into(),
        });
    }
    clips.sort_by(|a, b| a.seconds.total_cmp(&b.seconds));
    Ok((clips, body["continue"]["gsroffset"].is_number()))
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
            ("viprop", "url|size|extmetadata|derivatives"),
            ("viextmetadatafilter", "LicenseShortName|LicenseUrl|Artist"),
        ],
        4 * 1024 * 1024,
    )?)
}

pub fn preview(clip: &Clip) -> Result<Vec<u8>> {
    let exe = ["/opt/homebrew/bin/ffmpeg", "/usr/local/bin/ffmpeg"]
        .into_iter()
        .find(|p| Path::new(p).is_file())
        .unwrap_or("ffmpeg");
    let mut file = tempfile::NamedTempFile::new()?;
    file.write_all(&download(&clip.url)?)?;
    // Only decode local media from a bounded download. No playlists or network protocols.
    let output = Command::new(exe)
        .args(["-nostdin","-v","error","-threads","2","-protocol_whitelist","file",
            "-format_whitelist","matroska,webm,ogg,mov,mp4,m4a,3gp,3g2,mj2","-i"])
        .arg(file.path()).args(["-an","-sn","-dn","-frames:v","120","-vf",
            "fps=20,scale=512:288:force_original_aspect_ratio=decrease,pad=512:288:(ow-iw)/2:(oh-ih)/2",
            "-pix_fmt","rgb24","-f","rawvideo","pipe:1"])
        .stderr(Stdio::null()).output().context("Install FFmpeg for clip playback (brew install ffmpeg)")?;
    ensure!(
        output.status.success() && output.stdout.len() >= FRAME,
        "Could not decode this video. Try another clip."
    );
    Ok(output.stdout)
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
        let pixels = preview(clip)?;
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
}
