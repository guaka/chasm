//! Internet Archive movie search. Resolve a file only on selection so browsing
//! costs one request per page and cached clips still open offline.
use super::{Clip, plain, request};
use anyhow::{Context, Result, ensure};
use serde_json::Value;

const LICENSES: [(&str, &str); 5] = [
    ("publicdomain/zero/1.0", "CC0 1.0"),
    ("licenses/by/4.0", "CC BY 4.0"),
    ("licenses/by-sa/4.0", "CC BY-SA 4.0"),
    ("licenses/by/3.0", "CC BY 3.0"),
    ("licenses/by-sa/3.0", "CC BY-SA 3.0"),
];
const ROWS: u64 = 20;

fn license(value: &Value) -> Option<(&'static str, String)> {
    let raw = value.as_str()?;
    let url = raw
        .strip_prefix("http://")
        .or_else(|| raw.strip_prefix("https://"))?;
    let path = url
        .strip_prefix("creativecommons.org/")?
        .trim_end_matches('/');
    let (_, label) = LICENSES.iter().find(|(allowed, _)| *allowed == path)?;
    Some((label, format!("https://creativecommons.org/{path}/")))
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && !id.starts_with('.')
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
}

fn duration(v: &Value) -> Option<f32> {
    let seconds = if let Some(n) = v.as_f64() {
        n as f32
    } else {
        v.as_str()?.split(':').try_fold(0_f32, |total, part| {
            Some(total * 60. + part.trim().parse::<f32>().ok()?)
        })?
    };
    (seconds.is_finite() && seconds > 0.).then_some(seconds)
}

fn parse(data: &[u8]) -> Result<(Vec<Clip>, bool)> {
    let body: Value = serde_json::from_slice(data)?;
    let result = &body["response"];
    let docs = result["docs"]
        .as_array()
        .context("Internet Archive search unavailable")?;
    let mut clips = vec![];
    for doc in docs {
        let Some(id) = doc["identifier"].as_str().filter(|id| valid_id(id)) else {
            continue;
        };
        let Some((license, license_url)) = license(&doc["licenseurl"]) else {
            continue;
        };
        let creator = match &doc["creator"] {
            Value::Array(values) => values
                .iter()
                .filter_map(Value::as_str)
                .map(plain)
                .collect::<Vec<_>>()
                .join(", "),
            v => plain(v.as_str().unwrap_or_default()),
        };
        clips.push(Clip {
            title: plain(doc["title"].as_str().unwrap_or(id)),
            creator,
            license: license.into(),
            license_url,
            page: format!("https://archive.org/details/{id}"),
            seconds: duration(&doc["runtime"]).unwrap_or_default(),
            thumbnail: Some(format!("https://archive.org/services/img/{id}")),
            url: format!("https://archive.org/metadata/{id}"),
            hd_url: None,
            full_hd_url: None,
            resolution: engine::VideoResolution::Compact,
        });
    }
    clips.sort_by(|a, b| match (a.seconds > 0., b.seconds > 0.) {
        (true, true) => a.seconds.total_cmp(&b.seconds),
        (x, y) => y.cmp(&x),
    });
    let end = result["start"].as_u64().unwrap_or_default() + docs.len() as u64;
    Ok((clips, end < result["numFound"].as_u64().unwrap_or_default()))
}

pub(super) fn search(term: &str, page: u32) -> Result<(Vec<Clip>, bool)> {
    let words = term
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .take(16)
        .map(|w| format!("\"{w}\""))
        .collect::<Vec<_>>()
        .join(" AND ");
    ensure!(!words.is_empty(), "Enter a search term");
    let licenses = LICENSES
        .iter()
        .flat_map(|(path, _)| {
            ["http", "https"].map(|scheme| format!("\"{scheme}://creativecommons.org/{path}/\""))
        })
        .collect::<Vec<_>>()
        .join(" OR ");
    let query = format!(
        r#"({words}) AND mediatype:movies AND licenseurl:({licenses}) AND (format:"MPEG4" OR format:"h.264" OR format:"WebM" OR format:"Ogg Video") AND item_size:[1 TO {}]"#,
        crate::MAX_FILE
    );
    let data = request(
        "https://archive.org/advancedsearch.php",
        &[
            ("q", &query),
            ("fl[]", "identifier,title,creator,licenseurl,runtime"),
            ("rows", &ROWS.to_string()),
            ("page", &page.saturating_add(1).to_string()),
            ("output", "json"),
        ],
        2 * 1024 * 1024,
    )
    .context("Internet Archive search failed")?;
    parse(&data)
}

pub(super) fn media_url(clip: &Clip, data: &[u8]) -> Result<String> {
    let body: Value = serde_json::from_slice(data)?;
    let meta = &body["metadata"];
    let id = meta["identifier"]
        .as_str()
        .filter(|id| valid_id(id))
        .context("Missing Archive identifier")?;
    ensure!(
        clip.page == format!("https://archive.org/details/{id}")
            && license(&meta["licenseurl"]).is_some_and(|(_, url)| url == clip.license_url),
        "Archive item or license changed. Search again."
    );
    let (_, name) = body["files"]
        .as_array()
        .context("No Archive files")?
        .iter()
        .filter_map(|file| {
            let name = file["name"].as_str()?;
            let size = file["size"]
                .as_u64()
                .or_else(|| file["size"].as_str()?.parse().ok())?;
            let extension = name.rsplit_once('.')?.1.to_ascii_lowercase();
            if !(1..=crate::MAX_FILE as u64).contains(&size)
                || !matches!(extension.as_str(), "mp4" | "webm" | "ogv" | "m4v")
                || name.contains(['/', '\\'])
                || name.chars().any(char::is_control)
                || file["private"] == true
                || file["private"] == "true"
            {
                return None;
            }
            Some((size, name))
        })
        .min_by_key(|(size, _)| *size)
        .context("No downloadable Archive video under 64 MiB. Try another clip.")?;
    let mut url = reqwest::Url::parse("https://archive.org/download")?;
    url.path_segments_mut().unwrap().push(id).push(name);
    Ok(url.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video::{Source, load_in, remote};
    const RESULTS:&[u8]=br#"{"response":{"start":0,"numFound":28,"docs":[
        {"identifier":"sea-1","title":"Waves","creator":["A","B"],"runtime":"1:05","licenseurl":"http://creativecommons.org/licenses/by/4.0/"},
        {"identifier":"other","licenseurl":"https://creativecommons.org/licenses/by-nc/4.0/"},
        {"identifier":"../unsafe","licenseurl":"https://creativecommons.org/licenses/by/4.0/"}
    ]}}"#;

    #[test]
    fn busy_commons_falls_back_and_pins_provider() -> Result<()> {
        let (provider, clips, more) = Source::Auto.resolve(|source| match source {
            Source::Commons => super::super::parse(
                br#"{"error":{"info":"Search is currently too busy. Please try again later."}}"#,
            ),
            Source::Archive => parse(RESULTS),
            Source::Auto => unreachable!(),
        })?;
        assert_eq!(provider, Source::Archive);
        assert!(more);
        assert_eq!(clips.len(), 1);
        assert_eq!(clips[0].creator, "A, B");
        assert_eq!(clips[0].seconds, 65.);
        assert_eq!(
            clips[0].thumbnail.as_deref(),
            Some("https://archive.org/services/img/sea-1")
        );
        provider.resolve(|source| {
            assert_eq!(source, Source::Archive);
            parse(RESULTS)
        })?;
        let (source, _, _) = Source::Auto.resolve(|source| {
            assert_eq!(source, Source::Commons);
            parse(RESULTS)
        })?;
        assert_eq!(source, Source::Commons);
        Ok(())
    }

    #[test]
    fn verify_metadata_before_selecting_a_download() -> Result<()> {
        let clip = &parse(RESULTS)?.0[0];
        let mut item = serde_json::json!({"metadata":{"identifier":"sea-1","licenseurl":"https://creativecommons.org/licenses/by/4.0/"},"files":[
            {"name":"tiny.mp4","private":"true","size":"40"},
            {"name":"../clip.mp4","size":100},
            {"name":"huge.mp4","size":99000000},
            {"name":"waves #1.webm","size":"5500"},
            {"name":"cover.jpg","size":5}
        ]});
        let resolve = |data: &Value| media_url(clip, data.to_string().as_bytes());
        assert_eq!(
            resolve(&item)?,
            "https://archive.org/download/sea-1/waves%20%231.webm"
        );
        item["metadata"]["licenseurl"] = "https://creativecommons.org/licenses/by-sa/4.0/".into();
        assert!(resolve(&item).is_err());
        Ok(())
    }

    #[test]
    #[ignore = "Uses Internet Archive and FFmpeg"]
    fn live_archive() -> Result<()> {
        let (_, clips, more) = Source::Archive.search("waves", 0)?;
        println!("{} Archive results, more={more}", clips.len());
        let cache = tempfile::tempdir()?;
        let clip = clips.first().context("No clips")?;
        println!("{} {} {}", clip.title, clip.license, clip.page);
        let (video, sample) = load_in(cache.path(), clip, || remote(clip))?;
        assert_eq!(sample.source, "Internet Archive");
        assert_eq!(video.license_url, clip.license_url);
        assert!(!video.pixels.is_empty() && !sample.pcm.is_empty());
        let cached = load_in(cache.path(), clip, || panic!("cache miss"))?;
        assert_eq!(cached.0.pixels, video.pixels);
        println!(
            "{} frames, {} audio samples",
            video.pixels.len() / super::super::FRAME,
            sample.pcm.len()
        );
        Ok(())
    }
}
