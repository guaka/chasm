use super::{Item, MAX_FILE};
use anyhow::{Context, Result, bail, ensure};
use reqwest::{Client, StatusCode};
use serde::Deserialize;
use std::time::Duration;

#[derive(Deserialize)]
struct Page {
    results: Vec<Hit>,
}

#[derive(Deserialize)]
struct Hit {
    title: Option<String>,
    creator: Option<String>,
    source: Option<String>,
    license: String,
    url: String,
    foreign_landing_url: Option<String>,
    duration: Option<u64>,
    filetype: Option<String>,
}

fn parse(data: &[u8], max_seconds: u32) -> Result<Vec<Item>> {
    let page: Page = serde_json::from_slice(data)?;
    Ok(page
        .results
        .into_iter()
        .filter_map(|hit| {
            let duration = hit.duration.unwrap_or_default() as f32 / 1000.;
            let format = hit.filetype?.to_lowercase();
            if (max_seconds > 0 && (duration <= 0. || duration > max_seconds as f32))
                || !hit.license.eq_ignore_ascii_case("cc0")
                || !matches!(format.as_str(), "mp3" | "flac" | "wav" | "ogg" | "oga")
                || !hit.url.starts_with("https://")
            {
                return None;
            }
            let preview =
                hit.url.contains("/previews/") || matches!(format.as_str(), "mp3" | "ogg" | "oga");
            Some(Item {
                title: hit.title.unwrap_or_else(|| "Untitled".into()),
                creator: hit.creator.unwrap_or_default(),
                source: hit.source.unwrap_or_else(|| "Openverse".into()),
                license: "CC0".into(),
                format,
                duration,
                preview,
                page_url: hit.foreign_landing_url.unwrap_or_else(|| hit.url.clone()),
                url: hit.url,
                local_path: None,
            })
        })
        .collect())
}

pub(super) fn request(url: &str, params: &[(&str, &str)], limit: usize) -> Result<Vec<u8>> {
    get(url, params, limit, false)
}

/// Request a bounded prefix. Some hosts ignore Range and send the whole file.
pub(super) fn prefix(url: &str, limit: usize) -> Result<Vec<u8>> {
    get(url, &[], limit, true)
}

fn get(url: &str, params: &[(&str, &str)], limit: usize, partial: bool) -> Result<Vec<u8>> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let mut req = Client::builder()
                .user_agent("ChasmNative/0.5 (+https://github.com/guaka/chasm)")
                .https_only(true)
                .timeout(Duration::from_secs(30))
                .build()?
                .get(url)
                .query(params);
            if partial {
                req = req
                    .header(reqwest::header::RANGE, format!("bytes=0-{}", limit - 1))
                    .timeout(Duration::from_secs(10));
            }
            let reply = req
                .send()
                .await
                .context("Cannot connect to sample provider")?;
            if reply.status() == StatusCode::TOO_MANY_REQUESTS {
                bail!("Sample provider rate limit reached. Try again later.");
            }
            let mut reply = reply.error_for_status()?;
            ensure!(
                partial || reply.content_length().unwrap_or_default() <= limit as u64,
                "File too large"
            );
            let mut data = vec![];
            while let Some(chunk) = reply.chunk().await? {
                if partial && chunk.len() >= limit - data.len() {
                    data.extend_from_slice(&chunk[..limit - data.len()]);
                    break;
                }
                ensure!(data.len() + chunk.len() <= limit, "File too large");
                data.extend_from_slice(&chunk);
            }
            Ok(data)
        })
}

/// Browse one provider page per request. Duration is supplied by Openverse in ms.
pub fn search(query: &str, page: u32, max_seconds: u32) -> Result<Vec<Item>> {
    ensure!(!query.trim().is_empty(), "Enter a search term");
    let page = page.max(1).to_string();
    let data = request(
        "https://api.openverse.org/v1/audio/",
        &[
            ("q", query.trim()),
            ("license", "cc0"),
            ("page_size", "10"),
            ("page", &page),
        ],
        2 * 1024 * 1024,
    )?;
    parse(&data, max_seconds)
}

pub(super) fn download(url: &str) -> Result<Vec<u8>> {
    request(url, &[], MAX_FILE)
}

#[test]
fn filter_and_label_previews() {
    let input = br#"{"results":[
        {"url":"https://example.org/previews/1.mp3","license":"cc0","duration":820,"filetype":"mp3"},
        {"url":"https://example.org/2.wav","license":"by","duration":800,"filetype":"wav"},
        {"url":"https://example.org/3.wav","license":"cc0","duration":1701,"filetype":"wav"}
    ]}"#;
    let items = parse(input, 1).unwrap();
    assert_eq!(items.len(), 1);
    assert!(items[0].preview);
    assert_eq!(items[0].duration, 0.82);
    assert_eq!(parse(input, 0).unwrap().len(), 2);
}
