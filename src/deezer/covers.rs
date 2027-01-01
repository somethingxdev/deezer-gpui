use super::USER_AGENT;
use super::parsers::val_to_string;
use serde_json::Value;
use std::collections::VecDeque;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use zune_jpeg::{
    JpegDecoder, JpegScale,
    zune_core::{bytestream::ZCursor, options::DecoderOptions},
};

const MAX_COVER_BYTES: u64 = 2 * 1024 * 1024;
const MIN_COVER_BYTES: u64 = 64;
const COVER_EDGE: u16 = 500;

pub fn parse_cover_key(cover_key: &str) -> Option<(&str, &str)> {
    let (kind, md5) = match cover_key.split_once(':') {
        Some((k, m)) => (k, m),
        None => ("cover", cover_key),
    };
    if !matches!(kind, "cover" | "playlist" | "artist" | "banner" | "misc") {
        return None;
    }
    if md5.is_empty() || md5.len() > 64 || !md5.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    Some((kind, md5))
}

pub(super) fn make_cover_key(kind: &str, md5: &str) -> String {
    let normalized = match kind {
        "playlist" | "artist" | "banner" | "misc" | "cover" => kind,
        _ => "cover",
    };
    if parse_cover_key(&format!("{normalized}:{md5}")).is_none() {
        return String::new();
    }
    if normalized == "cover" {
        md5.to_string()
    } else {
        format!("{normalized}:{md5}")
    }
}

pub(super) fn extract_md5_from_cdn_url(url: &str, default_kind: &str) -> Option<String> {
    let (_, after) = url.split_once("/images/")?;
    let mut parts = after.split('/');
    let kind = parts
        .next()
        .filter(|k| !k.is_empty())
        .unwrap_or(default_kind);
    let md5 = parts.next()?;
    let key = make_cover_key(kind, md5);
    (!key.is_empty()).then_some(key)
}

pub(super) fn extract_public_cover_key(
    v: &Value,
    default_kind: &str,
    url_fields: &[&str],
) -> String {
    if let Some(md5) = val_to_string(&v["md5_image"]) {
        let key = make_cover_key(default_kind, &md5);
        if !key.is_empty() {
            return key;
        }
    }
    for field in url_fields {
        if let Some(url) = v[field].as_str()
            && let Some(key) = extract_md5_from_cdn_url(url, default_kind)
        {
            return key;
        }
    }
    String::new()
}

pub(super) fn extract_item_cover_key(item: &Value, default_kind: &str) -> String {
    if let Some(pic) = item["pictures"].as_array().and_then(|arr| arr.first())
        && let Some(md5) = val_to_string(&pic["md5"])
    {
        let kind = pic["type"].as_str().unwrap_or(default_kind);
        let key = make_cover_key(kind, &md5);
        if !key.is_empty() {
            return key;
        }
    }
    let data = &item["data"];
    for (field, kind) in [
        ("ALB_PICTURE", "cover"),
        ("PLAYLIST_PICTURE", "playlist"),
        ("ART_PICTURE", "artist"),
        ("MD5_ORIGIN", default_kind),
    ] {
        if let Some(md5) = val_to_string(&data[field]) {
            let key = make_cover_key(kind, &md5);
            if !key.is_empty() {
                return key;
            }
        }
    }
    String::new()
}

fn cover_cache_dir() -> Option<PathBuf> {
    Some(dirs::data_local_dir()?.join("deezer-gpui").join("covers"))
}

pub(super) fn cover_cache_filename(cover_id: &str) -> Option<(String, String, u16)> {
    let (cover_id, edge) = match cover_id.strip_prefix("thumb/") {
        Some(id) => (id, 120u16),
        None => (cover_id, COVER_EDGE),
    };
    let (kind, md5) = parse_cover_key(cover_id)?;
    let stem = if kind == "cover" {
        md5.to_string()
    } else {
        format!("{kind}_{md5}")
    };
    Some((format!("{stem}_{edge}.jpg"), format!("{kind}/{md5}"), edge))
}

/// Maps a cached filename (`<md5>_500.jpg` or `<kind>_<md5>_120.jpg`) back to its UI lookup key.
pub fn cover_key_from_cached_filename(file_name: &str) -> Option<String> {
    let stem = file_name.strip_suffix(".jpg")?;
    let (cache_stem, edge) = stem.rsplit_once('_')?;
    let is_thumb = match edge {
        "120" => true,
        "500" => false,
        _ => return None,
    };
    let raw_key = match cache_stem.split_once('_') {
        Some((kind @ ("playlist" | "artist" | "banner" | "misc"), md5)) => format!("{kind}:{md5}"),
        None => cache_stem.to_string(),
        _ => return None,
    };
    parse_cover_key(&raw_key)?;
    Some(if is_thumb {
        format!("thumb/{raw_key}")
    } else {
        raw_key
    })
}

fn read_cover(reader: impl Read) -> Option<Vec<u8>> {
    let mut bytes = Vec::with_capacity(24 * 1024);
    reader
        .take(MAX_COVER_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_COVER_BYTES {
        return None;
    }
    let trimmed = bytes
        .iter()
        .rposition(|&b| b != 0 && !b.is_ascii_whitespace())
        .map_or(&[][..], |end| &bytes[..=end]);
    if !trimmed.ends_with(b"\xff\xd9") {
        return None;
    }

    // Validate the whole stream without allocating a full-size bitmap at startup.
    let options = DecoderOptions::default()
        .set_max_width(COVER_EDGE.into())
        .set_max_height(COVER_EDGE.into())
        .set_strict_mode(true)
        .jpeg_set_scale(JpegScale::Eighth);
    JpegDecoder::new_with_options(ZCursor::new(trimmed), options)
        .decode()
        .ok()?;
    Some(bytes)
}

fn valid_cached_cover(path: &Path) -> bool {
    fs::File::open(path).ok().and_then(read_cover).is_some()
}

pub(super) fn cache_cover<R: Read>(path: &Path, fetch: impl FnOnce() -> Option<R>) -> Option<()> {
    if valid_cached_cover(path) {
        return Some(());
    }
    let bytes = read_cover(fetch()?)?;
    let mut tmp = tempfile::Builder::new()
        .suffix(".tmp")
        .tempfile_in(path.parent()?)
        .ok()?;
    tmp.write_all(&bytes).ok()?;
    tmp.persist(path).ok()?;
    Some(())
}

pub(super) fn ensure_cover_file(agent: &ureq::Agent, cover_id: &str) -> Option<PathBuf> {
    let (file_name, kind_and_md5, edge) = cover_cache_filename(cover_id)?;
    let dir = cover_cache_dir()?;
    fs::create_dir_all(&dir).ok()?;
    let path = dir.join(file_name);
    cache_cover(&path, || {
        // The CDN takes height first. Keep wide banners in the same bounded JPEG cache.
        let image = if let Some(md5) = kind_and_md5.strip_prefix("banner/") {
            format!("artist/{md5}/250x500")
        } else {
            format!("{kind_and_md5}/{edge}x{edge}")
        };
        let url = format!("https://e-cdns-images.dzcdn.net/images/{image}-000000-80-0-0.jpg");
        let resp = agent.get(&url).set("User-Agent", USER_AGENT).call().ok()?;
        (resp.status() == 200).then(|| resp.into_reader())
    })?;
    Some(path)
}

/// Returns valid covers oldest first, so workers can evict without rescanning the directory.
pub fn index_and_prune_cover_cache(max_files: usize) -> VecDeque<(String, PathBuf)> {
    let Some(dir) = cover_cache_dir() else {
        return VecDeque::new();
    };
    index_and_prune_cover_cache_in(&dir, max_files)
}

pub(super) fn index_and_prune_cover_cache_in(
    dir: &Path,
    max_files: usize,
) -> VecDeque<(String, PathBuf)> {
    let Ok(entries) = fs::read_dir(dir) else {
        return VecDeque::new();
    };
    let mut jpgs = Vec::new();
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let path = entry.path();
        match path.extension().and_then(|e| e.to_str()) {
            Some("tmp") => {
                // Only remove stale temporary files older than 5 minutes so active downloads aren't disrupted.
                let is_stale = entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|m| now.duration_since(m).ok())
                    .is_some_and(|age| age > Duration::from_secs(300));
                if is_stale {
                    let _ = fs::remove_file(path);
                }
            }
            Some("jpg") => {
                let Ok(meta) = entry.metadata() else {
                    continue;
                };
                if meta.is_file()
                    && let Some(name) = path.file_name().and_then(|n| n.to_str())
                    && let Some(key) = cover_key_from_cached_filename(name)
                {
                    if meta.len() < MIN_COVER_BYTES || meta.len() > MAX_COVER_BYTES {
                        let _ = fs::remove_file(path);
                        continue;
                    }
                    let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                    jpgs.push((mtime, key, path));
                }
            }
            _ => {}
        }
    }
    jpgs.sort_unstable_by_key(|(mtime, _, _)| *mtime);
    let mut index = VecDeque::new();
    for (_, key, path) in jpgs.into_iter().rev() {
        // Files in covers/ are already validated with zune-jpeg before atomic persist.
        if index.len() < max_files {
            index.push_front((key, path));
        } else {
            let _ = fs::remove_file(path);
        }
    }
    index
}
