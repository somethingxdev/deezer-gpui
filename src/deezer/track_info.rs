use super::{DeezerClient, parsers::val_to_u64};
use anyhow::{Result, ensure};
use serde_json::Value;

pub struct TrackInfo {
    pub contributors: Vec<(u64, String, String)>,
    pub release_date: String,
    pub bpm: Option<f64>,
    pub isrc: String,
    pub disc: Option<u64>,
    pub position: Option<u64>,
}

impl DeezerClient {
    pub fn track_info(&self, id: u64) -> Result<TrackInfo> {
        let response = self.get_public_json(&format!("https://api.deezer.com/track/{id}"))?;
        parse(&response, id)
    }
}

fn parse(root: &Value, id: u64) -> Result<TrackInfo> {
    ensure!(
        root["error"].is_null() && val_to_u64(&root["id"]) == Some(id) && root["type"] == "track",
        "Failed to load track info"
    );
    let contributors = root["contributors"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let id = val_to_u64(&row["id"]).filter(|id| *id != 0)?;
            let name = row["name"].as_str()?.trim();
            let role = match row["role"].as_str().unwrap_or_default() {
                "Main" => "Artist",
                "Featured" => "Featured",
                "Remixer" => "Remixer",
                other => other,
            };
            (!name.is_empty()).then(|| (id, name.to_owned(), role.to_owned()))
        })
        .collect();
    Ok(TrackInfo {
        contributors,
        release_date: root["release_date"].as_str().unwrap_or_default().into(),
        bpm: root["bpm"].as_f64().filter(|n| *n > 0.),
        isrc: root["isrc"].as_str().unwrap_or_default().into(),
        disc: val_to_u64(&root["disk_number"]).filter(|n| *n > 0),
        position: val_to_u64(&root["track_position"]).filter(|n| *n > 0),
    })
}

#[test]
fn credits_reject_mismatched_tracks_and_hide_missing_values() {
    let row = serde_json::json!({"id":8,"type":"track","bpm":0,"disk_number":"1","contributors":[
        {"id":"3","name":"A","role":"Main"}, {"id":0,"name":"B"}
    ]});
    assert!(parse(&row, 4).is_err());
    let info = parse(&row, 8).unwrap();
    assert_eq!(info.contributors, [(3, "A".into(), "Artist".into())]);
    assert_eq!(info.disc, Some(1));
    assert_eq!(info.bpm, None);
}
