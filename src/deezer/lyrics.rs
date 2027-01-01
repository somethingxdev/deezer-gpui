use super::{DeezerClient, USER_AGENT, val_to_u64};
use anyhow::{Context, Result, ensure};
use gpui_kit::SharedString;
use serde_json::{Value, json};
use std::io::Read;
use std::time::Duration;

const QUERY: &str = "query GetLyrics($trackId: String!) {
    track(trackId: $trackId) {
        id lyrics { text synchronizedLines { milliseconds line } writers copyright }
    }
}";

#[derive(Debug)]
pub struct LyricLine {
    pub start_ms: Option<u64>,
    pub text: SharedString,
}

#[derive(Debug)]
pub struct Lyrics {
    pub lines: Vec<LyricLine>,
    pub credits: SharedString,
}

impl Lyrics {
    pub fn active_line(&self, seconds: f32) -> Option<usize> {
        let ms = (seconds * 1000.).round() as u64;
        self.lines
            .partition_point(|line| line.start_ms.is_some_and(|start| start <= ms))
            .checked_sub(1)
    }
}

impl DeezerClient {
    pub fn lyrics(&self, track_id: &str) -> Result<Option<Lyrics>> {
        // The lyrics endpoint accepts anonymous sessions. Keep player cookies and tokens separate.
        let auth = self
            .agent
            .get("https://auth.deezer.com/login/anonymous?jo=p&rto=c")
            .timeout(Duration::from_secs(5))
            .set("User-Agent", USER_AGENT)
            .call()?;
        let auth: Value = serde_json::from_reader(auth.into_reader().take(64 * 1024))?;
        let jwt = auth["jwt"]
            .as_str()
            .filter(|s| !s.is_empty())
            .context("missing lyrics session")?;
        let response = self
            .agent
            .post("https://pipe.deezer.com/api")
            .timeout(Duration::from_secs(8))
            .set("User-Agent", USER_AGENT)
            .set("Authorization", &format!("Bearer {jwt}"))
            .send_json(json!({
                "operationName": "GetLyrics", "variables": {"trackId": track_id}, "query": QUERY
            }))?;
        let root = serde_json::from_reader(response.into_reader().take(1024 * 1024))?;
        parse_lyrics(&root)
    }
}

fn parse_lyrics(root: &Value) -> Result<Option<Lyrics>> {
    if let Some(errors) = root["errors"].as_array().filter(|e| !e.is_empty()) {
        ensure!(
            errors.iter().all(|e| e["type"] == "LyricsNotFoundError"
                || e["extensions"]["type"] == "LyricsNotFoundError"),
            "lyrics request failed"
        );
        return Ok(None);
    }
    let data = root
        .pointer("/data/track/lyrics")
        .context("missing lyrics response")?;
    if data.is_null() {
        return Ok(None);
    }
    ensure!(data.is_object(), "invalid lyrics response");
    let mut lines = Vec::new();
    if let Some(rows) = data["synchronizedLines"].as_array() {
        for row in rows.iter().take(2000) {
            let (Some(ms), Some(text)) = (val_to_u64(&row["milliseconds"]), row["line"].as_str())
            else {
                continue;
            };
            if ms < 86_400_000 && text.len() <= 4096 {
                lines.push(LyricLine {
                    start_ms: Some(ms),
                    text: text.trim().to_owned().into(),
                });
            }
        }
        lines.sort_by_key(|line| line.start_ms);
    }
    if !lines.iter().any(|line| !line.text.is_empty()) {
        lines.clear();
        if let Some(text) = data["text"].as_str() {
            lines.extend(
                text.trim()
                    .lines()
                    .take(2000)
                    .filter(|s| s.len() <= 4096)
                    .map(|s| LyricLine {
                        start_ms: None,
                        text: s.trim().to_owned().into(),
                    }),
            );
        }
    }
    if lines.is_empty() {
        return Ok(None);
    }
    let credits = ["writers", "copyright"]
        .iter()
        .filter_map(|key| data[key].as_str())
        .filter(|s| !s.is_empty() && s.len() <= 4096)
        .collect::<Vec<_>>()
        .join("\n")
        .into();
    Ok(Some(Lyrics { lines, credits }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_timestamps_across_intro_break_and_backward_seek() {
        let root = json!({"data":{"track":{"lyrics":{"synchronizedLines":[
            {"milliseconds":4000,"line":"B"}, {"milliseconds":"1250","line":" A "},
            {"milliseconds":3000,"line":""}, {"milliseconds":-1,"line":"bad"}
        ]}}}});
        let lyrics = parse_lyrics(&root).unwrap().unwrap();
        assert_eq!(lyrics.lines.len(), 3);
        assert_eq!(lyrics.lines[0].text.as_ref(), "A");
        assert_eq!(lyrics.active_line(1.249), None);
        assert_eq!(lyrics.active_line(1.25), Some(0));
        assert_eq!(lyrics.active_line(5.), Some(2));
        assert_eq!(lyrics.active_line(3.), Some(1));
    }

    #[test]
    fn falls_back_to_plain_text_and_distinguishes_errors_from_missing_lyrics() {
        let root = json!({"data":{"track":{"lyrics":{"text":"A\r\n\r\nB",
            "synchronizedLines":[{"milliseconds":0,"line":" "}]}}}});
        let lyrics = parse_lyrics(&root).unwrap().unwrap();
        assert_eq!(lyrics.lines.len(), 3);
        assert_eq!(lyrics.active_line(30.), None);
        assert!(
            parse_lyrics(&json!({"errors":[{"extensions":{"type":"LyricsNotFoundError"}}]}))
                .unwrap()
                .is_none()
        );
        assert!(parse_lyrics(&json!({"errors":[{"type":"AuthError"}]})).is_err());
        assert!(parse_lyrics(&json!({})).is_err());
    }
}
