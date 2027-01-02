use super::covers::{
    cache_cover, cover_cache_filename, cover_key_from_cached_filename, extract_md5_from_cdn_url,
    index_and_prune_cover_cache_in,
};
use super::parsers::{
    extract_gw_results, is_license_token_expired, parse_gw_artist_page, parse_home_feed,
    parse_profile_playlist, search_card, val_to_u64,
};
use super::*;
use anyhow::anyhow;
use serde_json::json;
use std::fs;

#[allow(clippy::result_large_err)] // ureq's middleware signature fixes the error type.
fn mock_client(responses: Vec<(&'static str, Value)>) -> DeezerClient {
    let responses = Mutex::new(responses.into_iter());
    let mut client = DeezerClient::new().unwrap();
    client.agent = ureq::AgentBuilder::new()
        .middleware(move |req: ureq::Request, _: ureq::MiddlewareNext| {
            let (endpoint, body) = responses
                .lock()
                .unwrap()
                .next()
                .expect("unexpected request");
            assert!(req.url().contains(endpoint), "expected {endpoint}");
            ureq::Response::new(200, "OK", &body.to_string())
        })
        .build();
    *client.session.write().unwrap() = Some(SessionInternal {
        public: UserSession {
            user_id: 1,
            user_name: String::new(),
            loved_playlist_id: String::new(),
            can_lossless: false,
        },
        api_token: "mock".into(),
        license_token: "mock".into(),
    });
    client
}

fn playlist_page(owner: u64, name: &str, count: usize) -> (&'static str, Value) {
    (
        "deezer.pagePlaylist",
        json!({"results":{"DATA":{"PLAYLIST_ID":9,"PARENT_USER_ID":owner,"TITLE":name,"NB_SONG":count,"STATUS":1}}}),
    )
}

fn songs(ids: &[u64]) -> (&'static str, Value) {
    let data: Vec<_> = ids.iter().map(|id| json!({"SNG_ID":id})).collect();
    (
        "playlist.getSongs",
        json!({"results":{"data":data,"total":ids.len()}}),
    )
}

#[test]
fn track_radio_keeps_the_mix_in_order_and_rejects_empty_or_invalid_results() {
    let response = |rows| ("song.getSearchTrackMix", json!({"results":{"data":rows}}));
    let client = mock_client(vec![
        response(json!([{"SNG_ID":7},{"SNG_ID":8},{"SNG_ID":2}])),
        response(json!([])),
        response(json!([{"SNG_ID":7}])),
        response(json!([{"SNG_ID":7},{}])),
    ]);
    assert!(client.track_radio(0).is_err());
    let mix = client.track_radio(7).unwrap();
    assert_eq!(
        mix.iter().map(|t| &*t.id).collect::<Vec<_>>(),
        ["7", "8", "2"]
    );
    for _ in 0..3 {
        assert!(client.track_radio(7).is_err());
    }
}

#[test]
fn album_and_artist_tracks_reuse_gateway_tokens_and_keep_rest_fallbacks() {
    let track = json!({"SNG_ID":7, "ALB_ID":4, "TRACK_TOKEN":"test"});
    let page = json!({"results":{"data":[track],"total":1}});
    let rest = json!({"data":[{"id":8,"title":"Other"}]});
    let client = mock_client(vec![
        ("song.getListByAlbum", page.clone()),
        (
            "media.deezer.com",
            json!({"data":[{"media":[{
                "format":"MP3_320","sources":[{"url":"https://example.invalid/test"}]
            }]}]}),
        ),
        ("artist.getTopTrack", page.clone()),
        ("song.getListByAlbum", page),
        ("album/5/tracks", rest.clone()),
        ("artist.getTopTrack", json!({"results":{"data":[]}})),
        ("artist/2/top", rest),
    ]);
    assert!(client.get_album_tracks(4, "", "", || false).is_err());
    let tracks = client.get_album_tracks(4, "", "", || true).unwrap();
    assert_eq!(tracks[0].track_token, "test");
    client.get_stream_url(&tracks[0], false).unwrap();
    assert_eq!(
        client.get_artist_top_tracks(2).unwrap()[0].track_token,
        "test"
    );
    let fallback = client.get_album_tracks(5, "Title", "abc", || true).unwrap();
    assert_eq!(fallback[0].album_id, Some(5));
    assert_eq!(fallback[0].id, "8");
    assert_eq!(client.get_artist_top_tracks(2).unwrap()[0].id, "8");
}

#[test]
fn search_features_only_the_top_result_deezer_returned() {
    let search = |id| {
        (
            "deezer.pageSearch",
            json!({"results":{
                "TOP_RESULT":[{"__TYPE__":"album","ALB_ID":id,"ART_ID":1}],
                "TRACK":{"data":[{"SNG_ID":7,"SNG_TITLE":"RAM"}]},
                "ARTIST":{"data":[{"ART_ID":1,"ART_NAME":"RAM"}]},
                "ALBUM":{"data":[{"ALB_ID":"9","ALB_TITLE":"Random Access Memories"}]},
                "PLAYLIST":{"data":[]}
            }}),
        )
    };
    let client = mock_client(vec![search(9), search(8)]);
    let mut results = client.search("RAM", SearchKind::All, || true).unwrap();
    assert_eq!(results.top, Some(SearchKind::Albums));
    results.replace(SearchKind::Albums, SearchResults::default());
    assert_eq!(results.top, None);
    assert_eq!(
        client.search("RAM", SearchKind::All, || true).unwrap().top,
        None
    );
}

#[test]
fn suggestions_keep_deezer_order_and_ignore_invalid_or_duplicate_tracks() {
    let client = mock_client(vec![
        (
            "search/track?",
            json!({"data":[
                {"id":5,"title":"First","artist":{"name":"Artist"}},
                {"id":5,"title":"Duplicate"}, {"id":0}, {"id":2,"title":"Other"}
            ]}),
        ),
        ("search/track?", json!({"error":{"code":4}})),
    ]);
    assert!(client.track_suggestions(" я ").is_err());
    let tracks = client.track_suggestions(" лу ").unwrap();
    assert_eq!(tracks.len(), 2);
    assert_eq!(tracks[0].artist.as_ref(), "Artist");
    assert_eq!(tracks[1].id, "2");
    assert!(client.track_suggestions("query").is_err());
}

#[test]
fn history_preserves_deezer_repeats_and_skips_non_songs() {
    let client = mock_client(vec![
        (
            "user.getSongsHistory",
            json!({"results":{"data":[
                {"SNG_ID":"7","__TYPE__":"song"}, {"__TYPE__":"episode"},
                {"SNG_ID":"9"}, {"SNG_ID":"7"}
            ]}}),
        ),
        (
            "user.getSongsHistory",
            json!({"error":{"NEED_USER_AUTH_REQUIRED":"Require user auth"}}),
        ),
    ]);
    let tracks = client.listening_history().unwrap();
    assert_eq!(
        tracks.iter().map(|t| &*t.id).collect::<Vec<_>>(),
        ["7", "9", "7"]
    );
    assert!(client.listening_history().is_err());
}

#[test]
fn create_rename_and_add_verify_server_state() {
    let client = mock_client(vec![
        ("playlist.create", json!({"results":9})),
        playlist_page(1, "New", 1),
        songs(&[5]),
        playlist_page(1, "New", 1),
        ("playlist.update", json!({"results":true})),
        playlist_page(1, "Mix", 1),
        playlist_page(1, "Mix", 1),
        songs(&[5]),
        ("playlist.addSongs", json!({"results":true})),
        songs(&[5, 7]),
        playlist_page(1, "Mix", 2),
        songs(&[5, 7]),
    ]);
    let created = client
        .edit_playlist(
            PlaylistEdit::Create {
                title: " New ".into(),
                track_id: Some(5),
            },
            || true,
        )
        .unwrap();
    assert_eq!(created.summary.id, "9");
    let saved = client
        .edit_playlist(
            PlaylistEdit::Rename {
                id: "9".into(),
                previous: "New".into(),
                title: "Mix".into(),
            },
            || true,
        )
        .unwrap();
    assert_eq!(saved.summary.title, "Mix");
    let add = PlaylistEdit::Add {
        id: "9".into(),
        track_id: 7,
    };
    let saved = client.edit_playlist(add.clone(), || true).unwrap();
    assert_eq!(saved.summary.track_count, 2);
    assert_eq!(saved.tracks.unwrap()[1].id, "7");
    assert!(
        client
            .edit_playlist(add, || true)
            .err()
            .unwrap()
            .to_string()
            .contains("already")
    );
}

#[test]
fn playlist_edits_check_owner_session_and_ambiguous_responses() {
    let add = PlaylistEdit::Add {
        id: "9".into(),
        track_id: 2,
    };
    let client = mock_client(vec![]);
    assert!(client.edit_playlist(add.clone(), || false).is_err());
    assert!(
        client
            .edit_playlist(
                PlaylistEdit::Create {
                    title: " ".into(),
                    track_id: None
                },
                || true
            )
            .is_err()
    );
    let client = mock_client(vec![playlist_page(2, "Other", 1)]);
    assert!(client.edit_playlist(add.clone(), || true).is_err());
    let mut collab = playlist_page(2, "Shared", 1);
    collab.1["results"]["DATA"]["STATUS"] = json!("2");
    let client = mock_client(vec![
        collab.clone(),
        songs(&[1]),
        ("playlist.addSongs", json!({"results":false})),
    ]);
    assert!(client.edit_playlist(add.clone(), || true).is_err());
    for code in ["ERROR_DATA_EXISTS", "GATEWAY_ERROR"] {
        let client = mock_client(vec![
            collab.clone(),
            songs(&[1]),
            ("playlist.addSongs", json!({"error":{(code):true}})),
        ]);
        assert!(client.edit_playlist(add.clone(), || true).is_err());
    }
    let client = mock_client(vec![
        collab,
        songs(&[1]),
        ("playlist.addSongs", json!({"results":true})),
        songs(&[1]),
    ]);
    assert!(client.edit_playlist(add, || true).is_err());
}

#[test]
fn row_edits_are_checked_against_the_full_displayed_order() {
    let displayed: Arc<Vec<_>> = Arc::new(
        [2, 4, 6]
            .map(|id| parse_gw_track(&json!({"SNG_ID":id})).unwrap())
            .into(),
    );
    let edit = |to| PlaylistEdit::ChangeRows {
        id: "9".into(),
        displayed: displayed.clone(),
        from: 1,
        to,
    };
    let client = mock_client(vec![
        playlist_page(1, "Mix", 3),
        songs(&[2, 6, 4]),
        playlist_page(1, "Mix", 3),
        songs(&[2, 4, 6]),
        ("playlist.updateOrder", json!({"results":true})),
        songs(&[4, 2, 6]),
        playlist_page(1, "Mix", 3),
        songs(&[2, 4, 6]),
        ("playlist.deleteSongs", json!({"results":true})),
        songs(&[2, 6]),
    ]);
    assert!(client.edit_playlist(edit(None), || true).is_err());
    let moved = client.edit_playlist(edit(Some(0)), || true).unwrap();
    assert_eq!(moved.tracks.unwrap()[0].id, "4");
    let removed = client.edit_playlist(edit(None), || true).unwrap();
    assert_eq!(removed.tracks.unwrap()[1].id, "6");
    assert_eq!(displayed[1].id, "4");
    let client = mock_client(vec![playlist_page(1, "Mix", 2), songs(&[4, 4])]);
    let repeated = PlaylistEdit::ChangeRows {
        id: "9".into(),
        displayed: Arc::new(vec![displayed[1].clone(); 2]),
        from: 1,
        to: None,
    };
    assert!(
        client
            .edit_playlist(repeated, || true)
            .err()
            .unwrap()
            .to_string()
            .contains("more than once")
    );
}

#[test]
fn unavailable_edition_uses_matching_recording_before_preview() {
    let original = json!({"id":3891246,"readable":false,"isrc":"USEE10001295","duration":188,
        "preview":"https://example.invalid/preview"});
    let replacement = json!({"id":6161511,"readable":true,"isrc":"USEE10001295","duration":188});
    for (field, value) in [
        ("readable", json!(false)),
        ("id", json!(3891246)),
        ("duration", json!(320)),
        ("isrc", json!("OTHER")),
    ] {
        let mut wrong = replacement.clone();
        wrong[field] = value;
        assert_eq!(matching_edition(&original, &wrong), None);
    }
    let client = mock_client(vec![
        ("song.getData", json!({"results":{"TRACK_TOKEN":"old"}})),
        (
            "media.deezer.com",
            json!({"data":[{"errors":[{"code":4000}]}]}),
        ),
        ("track/3891246", original),
        ("track/isrc:USEE10001295", replacement),
        ("song.getData", json!({"results":{"TRACK_TOKEN":"new"}})),
        (
            "media.deezer.com",
            json!({"data":[{"media":[
                {"sources":[]},
                {"format":"MP3_320","sources":[{"url":""},{"url":"https://example.invalid/1"},{"url":"https://example.invalid/1"}]},
                {"format":"MP3_128","sources":[{"url":"https://example.invalid/2"}]}
            ]}]}),
        ),
    ]);
    let track = parse_gw_track(&json!({"SNG_ID":"3891246"})).unwrap();
    let stream = client.get_stream_url(&track, false).unwrap();
    assert_eq!(track.id, "3891246");
    assert_eq!(stream.encrypted_track_id.as_deref(), Some("6161511"));
    assert_eq!(stream.sources.len(), 2);
    assert_eq!(stream.sources[0].1, "MP3_320");
    assert_eq!(stream.sources[1].1, "MP3_128");
}

#[test]
fn gateway_fallback_is_bounded_and_only_reports_the_final_failure() {
    let track = parse_gw_track(&json!({"SNG_ID":"1","FALLBACK":{"SNG_ID":"2"}})).unwrap();
    assert_eq!(track.fallback_id, Some(2));
    for preview in ["", "https://example.invalid/preview"] {
        let client = mock_client(vec![
            ("song.getData", json!({"results":{}})),
            (
                "song.getData",
                json!({"results":{"TRACK_TOKEN":"new","FALLBACK":{"SNG_ID":"1"}}}),
            ),
            (
                "media.deezer.com",
                json!({"errors":[{"code":4001,"message":"secret"}]}),
            ),
            ("track/1", json!({"preview":preview})),
        ]);
        let result = client.get_stream_url(&track, false);
        if preview.is_empty() {
            let error = result.unwrap_err().to_string();
            assert!(error.contains("4001") && !error.contains("secret"));
        } else {
            let stream = result.unwrap();
            assert_eq!(stream.encrypted_track_id, None);
            assert_eq!(stream.sources[0].0, preview);
        }
    }
}

#[test]
fn favorite_track_ids_reject_missing_data_and_paginate_all_pages() {
    assert!(favorite_track_id_pages(|_, _| Ok(json!({}))).is_err());
    assert!(favorite_track_id_pages(|_, _| Ok(json!({"error": {"code": 4}}))).is_err());
    let ids = favorite_track_id_pages(|start, _| match start {
        0 => Ok(json!({"total": 2, "data": [{"SNG_ID": "101"}]})),
        1 => Ok(json!({"total": 2, "data": [{"SNG_ID": 202}]})),
        _ => panic!("unexpected start {start}"),
    })
    .unwrap();
    assert_eq!(ids.len(), 2);
    assert!(ids.contains("101") && ids.contains("202"));
}

#[test]
fn repeated_songs_do_not_end_pagination() {
    let tracks = track_pages(
        || true,
        |start, _| {
            let id = [1, 2, 1, 3][start];
            Ok(json!({"total":4, "data":[{"SNG_ID":id}]}))
        },
        parse_gw_track,
    )
    .unwrap();
    assert_eq!(
        tracks.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        ["1", "2", "1", "3"]
    );
}

#[test]
fn incomplete_track_pages_cannot_replace_the_cache() {
    for last in [
        json!({"total":3, "data":[]}),
        json!({"data":[]}),
        json!({"total":1, "data":[]}),
        json!({"data":[{"SNG_ID":2}, {}]}),
        json!({"data":[{"SNG_ID":2}, {"SNG_ID":3}], "next":true}),
    ] {
        let tracks = track_pages(
            || true,
            |start, _| match start {
                0 => Ok(json!({"total":"3", "data":[{"SNG_ID":1}]})),
                1 => Ok(last.clone()),
                _ => panic!("unexpected page at {start}"),
            },
            parse_gw_track,
        );
        assert!(tracks.is_err(), "{last}");
    }
}

#[test]
fn next_without_a_total_still_promises_another_page() {
    let load = |last: Value| {
        track_pages(
            || true,
            |start, _| match start {
                0 => Ok(json!({"next":"page2", "data":[{"SNG_ID":1}]})),
                1 => Ok(json!({"data":last})),
                _ => panic!("unexpected page at {start}"),
            },
            parse_gw_track,
        )
    };
    assert_eq!(load(json!([{"SNG_ID":2}])).unwrap().len(), 2);
    assert!(load(json!([])).is_err());
}

#[test]
fn pagination_checks_navigation_before_each_request() {
    let active = std::cell::Cell::new(true);
    let tracks = track_pages(
        || active.get(),
        |start, _| {
            assert_eq!(start, 0);
            active.set(false);
            Ok(json!({"total":2, "data":[{"SNG_ID":1}]}))
        },
        parse_gw_track,
    );
    assert!(tracks.is_err());
    let playlists = paginate_profile_items(
        "playlists",
        || false,
        |_, _| panic!("cancelled before the first page"),
        parse_profile_playlist,
    );
    assert!(playlists.is_err());
}

#[test]
fn track_limits_never_return_a_truncated_list() {
    for size in [20_000, 20_001] {
        let tracks = track_pages(
            || true,
            |start, limit| {
                let count = limit.min(size - start);
                Ok(json!({"data": vec![json!({"SNG_ID":7}); count]}))
            },
            parse_gw_track,
        );
        if size == 20_000 {
            assert_eq!(tracks.unwrap().len(), size);
        } else {
            assert!(tracks.is_err());
        }
    }
    for (total, requests) in [(101, 100), (20_001, 1)] {
        let mut calls = 0;
        let tracks = track_pages(
            || true,
            |_, _| {
                calls += 1;
                Ok(json!({"total":total, "data":[{"SNG_ID":7}]}))
            },
            parse_gw_track,
        );
        assert!(tracks.is_err());
        assert_eq!(calls, requests);
    }
}

#[test]
fn empty_or_repeated_profile_page_is_not_a_complete_library() {
    for last in [
        json!([]),
        json!([{"PLAYLIST_ID":1}]),
        json!([{"PLAYLIST_ID":1},{"PLAYLIST_ID":2}]),
    ] {
        let total = 1 + last.as_array().unwrap().len().max(1);
        let playlists = paginate_profile_items(
            "playlists",
            || true,
            |start, _| {
                let data = if start == 0 {
                    json!([{"PLAYLIST_ID":1}])
                } else {
                    last.clone()
                };
                Ok(json!({"TAB":{"playlists":{"total":total,"data":data}}}))
            },
            parse_profile_playlist,
        );
        assert!(playlists.is_err());
    }
}

#[test]
fn playlist_pagination_propagates_errors_instead_of_truncating_cache() {
    let ok = paginate_profile_items(
        "playlists",
        || true,
        |start, _| {
            let row = if start == 0 {
                json!({"PLAYLIST_ID":"10","TITLE":"Private Mix","NB_SONG":12,"PLAYLIST_PICTURE":"abc123","PICTURE_TYPE":"playlist"})
            } else {
                json!({"PLAYLIST_ID":"20","TITLE":"Second Page","NB_SONG":5})
            };
            Ok(json!({"TAB":{"playlists":{"total":2,"data":[row]}}}))
        },
        parse_profile_playlist,
    )
    .unwrap();
    assert_eq!(ok.len(), 2);
    assert_eq!(ok[0].id, "10");
    assert_eq!(ok[0].cover_key, "playlist:abc123");
    assert_eq!(ok[1].id, "20");

    // Mid-pagination network failure must return Err so callers never overwrite playlists.json with a partial list.
    let err = paginate_profile_items(
        "playlists",
        || true,
        |start, _| {
            if start == 0 {
                Ok(
                    json!({"TAB":{"playlists":{"total":2,"data":[{"PLAYLIST_ID":"10","TITLE":"Page 1"}]}}}),
                )
            } else {
                Err(anyhow!("network timeout on page 2"))
            }
        },
        parse_profile_playlist,
    );
    assert!(err.is_err());
}

// A single gray pixel with one quantization table and two one-symbol Huffman tables.
fn cover_jpeg() -> Vec<u8> {
    [
        &b"\xff\xd8\xff\xdb\x00\x43\x00"[..],
        &[1; 64],
        b"\xff\xc0\x00\x0b\x08\x00\x01\x00\x01\x01\x01\x11\x00",
        b"\xff\xc4\x00\x14\x00\x01",
        &[0; 16],
        b"\xff\xc4\x00\x14\x10\x01",
        &[0; 16],
        b"\xff\xda\x00\x08\x01\x01\x00\x00?\x00?\xff\xd9",
    ]
    .concat()
}

#[test]
fn cached_cover_filenames_round_trip_to_lookup_keys() {
    for key in [
        "2e018122cb56986277102d2041a592c8",
        "thumb/2e018122cb56986277102d2041a592c8",
        "artist:abcdef123456",
        "banner:abcdef123456",
        "thumb/artist:abcdef123456",
        "playlist:deadbeef99",
        "thumb/playlist:deadbeef99",
        "misc:cafe1234",
        "thumb/misc:cafe1234",
    ] {
        let (filename, _, _) = cover_cache_filename(key).unwrap();
        assert_eq!(
            cover_key_from_cached_filename(&filename).as_deref(),
            Some(key)
        );
    }

    let dir = tempfile::tempdir().unwrap();
    let p1 = dir.path().join("artist_abcdef123456_500.jpg");
    let p2 = dir.path().join("2e018122cb56986277102d2041a592c8_120.jpg");
    let empty = dir.path().join("deadbeef_500.jpg");
    let corrupt = dir.path().join("bad_120.jpg");
    fs::write(&p1, cover_jpeg()).unwrap();
    fs::write(&p2, cover_jpeg()).unwrap();
    fs::write(&empty, b"").unwrap();
    fs::write(&corrupt, b"\xff\xd8broken\xff\xd9").unwrap();

    let index: std::collections::HashMap<_, _> = index_and_prune_cover_cache_in(dir.path(), 500)
        .into_iter()
        .collect();
    assert_eq!(index.get("artist:abcdef123456"), Some(&p1));
    assert_eq!(
        index.get("thumb/2e018122cb56986277102d2041a592c8"),
        Some(&p2)
    );
    assert!(!empty.exists() && !corrupt.exists());
}

#[test]
fn cover_cache_rejects_bad_responses_and_replaces_corrupt_files() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("abc_500.jpg");
    let jpeg = cover_jpeg();
    let truncated = &jpeg[..jpeg.len() - 2];
    let mut large = jpeg.clone();
    large.resize(2 * 1024 * 1024 - 2, 0);
    large.extend_from_slice(b"\xff\xd9\xff\xd9");
    let mut oversized = jpeg.clone();
    let height = jpeg.windows(2).position(|w| w == b"\xff\xc0").unwrap() + 5;
    oversized[height..height + 2].copy_from_slice(&501u16.to_be_bytes());
    for bad in [truncated, b"\xff\xd8broken\xff\xd9", &large, &oversized] {
        assert!(cache_cover(&path, || Some(bad)).is_none());
        assert!(!path.exists());
    }
    fs::write(&path, truncated).unwrap();
    cache_cover(&path, || Some(jpeg.as_slice())).unwrap();
    assert_eq!(fs::read(&path).unwrap(), jpeg);
    cache_cover::<&[u8]>(&path, || panic!("cache hit must not fetch")).unwrap();
}

#[test]
fn test_gw_error_parsing_array_vs_object() {
    let ok_resp = json!({
        "error": [],
        "results": { "USER": { "USER_ID": 42 } }
    });
    let res = extract_gw_results(ok_resp).unwrap();
    assert_eq!(val_to_u64(&res["USER"]["USER_ID"]), Some(42));

    let err_resp = json!({
        "error": { "VALID_TOKEN_REQUIRED": "Invalid CSRF token" },
        "results": {}
    });
    let err = extract_gw_results(err_resp).unwrap_err();
    assert!(err.to_string().contains("VALID_TOKEN_REQUIRED"));
    let generic =
        extract_gw_results(json!({"error":{"GATEWAY_ERROR":"Undefined or invalid output"}}))
            .unwrap_err();
    assert!(!generic.to_string().contains("VALID_TOKEN_REQUIRED"));
    assert!(extract_gw_results(json!({"error": ["failed"], "results": {}})).is_err());
    assert!(extract_gw_results(json!({"error": []})).is_err());
}

#[test]
fn test_parse_gw_track_flexible_types() {
    let track_json = json!({
        "SNG_ID": 3135556,
        "SNG_TITLE": "Harder, Better, Faster, Stronger",
        "VERSION": "(Remastered)",
        "ART_NAME": "Daft Punk",
        "ALB_TITLE": "Discovery",
        "ALB_PICTURE": "2e018122cb56986277102d2041a592c8",
        "DURATION": "224",
        "TRACK_TOKEN": "tok_abc123"
    });
    let t = parse_gw_track(&track_json).unwrap();
    assert_eq!(t.id, "3135556");
    assert_eq!(t.title, "Harder, Better, Faster, Stronger (Remastered)");
    assert_eq!(t.artist, "Daft Punk");
    assert_eq!(t.duration_secs, 224);
    assert_eq!(t.track_token, "tok_abc123");
}

#[test]
fn malformed_durations_do_not_overflow_system_media_clocks() {
    let track =
        json!({"SNG_ID":1, "id":1, "title":"Test", "DURATION":u64::MAX, "duration":u64::MAX});
    assert!(parse_gw_track(&track).is_none());
    assert!(parse_public_track(&track, None).is_none());
}

#[test]
fn test_sanitize_cover_id() {
    assert_eq!(
        parse_cover_key("2e018122cb56986277102d2041a592c8"),
        Some(("cover", "2e018122cb56986277102d2041a592c8"))
    );
    assert_eq!(
        parse_cover_key("artist:abcdef123456"),
        Some(("artist", "abcdef123456"))
    );
    assert_eq!(parse_cover_key("misc:deadbeef"), Some(("misc", "deadbeef")));
    assert!(parse_cover_key("evil:abcdef").is_none());
    assert!(parse_cover_key("").is_none());
    assert!(parse_cover_key("../evil").is_none());
    assert!(parse_cover_key("abc/def").is_none());
}

#[test]
fn search_and_charts_only_accept_valid_results() {
    let parse = |root: &Value| parse_results(root, |row| parse_public_track(row, None));
    for root in [
        json!({"error":{"code":4}}),
        json!({"error":{"code":4}, "data":[]}),
        json!({}),
        json!({"data":{}}),
        json!({"data":[{}]}),
    ] {
        assert!(parse(&root).is_err(), "{root}");
    }
    assert!(parse(&json!({"data":[]})).unwrap().is_empty());
    let tracks = parse(&json!({"data":[{"id":42, "title":"Test"}]})).unwrap();
    assert_eq!(tracks[0].id, "42");
}

#[test]
fn search_cards_keep_navigation_targets_and_typed_covers() {
    let album = search_card(
        &json!({"id":8,"title":"Test","artist":{"name":"A"},"md5_image":"abc"}),
        SearchKind::Albums,
    )
    .unwrap();
    assert_eq!(album.subtitle, "A");
    assert!(matches!(album.target, HomeItemTarget::Album {id: 8, cover, ..} if cover=="abc"));
    let artist = search_card(
        &json!({"id":"5","name":"B","picture_medium":"https://example.com/images/artist/abcd/250.jpg"}),
        SearchKind::Artists,
    )
    .unwrap();
    assert_eq!(artist.cover_key, "artist:abcd");
    assert!(matches!(
        artist.target,
        HomeItemTarget::Artist { id: 5, .. }
    ));
    let list = search_card(
        &json!({"id":2,"title":"Mix","user":{"name":"C"}}),
        SearchKind::Playlists,
    )
    .unwrap();
    assert!(matches!(list.target, HomeItemTarget::Playlist {id, ..} if id=="2"));
    assert!(search_card(&json!({"name":"B"}), SearchKind::Artists).is_none());
}

#[test]
fn channel_keeps_editorial_order_dates_and_full_grids() {
    let albums: Vec<_> = (1..=36).map(|id| json!({
        "type":"album", "title":"Release", "subtitle":"by Artist",
        "data":{"ALB_ID":id,"ART_NAME":"Artist","DIGITAL_RELEASE_DATE":"2026-12-18","EXPLICIT_LYRICS":"1"}
    })).collect();
    let shelves = parsers::parse_channel(&json!({"sections":[
        {"layout":"horizontal-grid","title":"Fresh picks","target":"/channels/module/abc-123",
         "items":[{"type":"playlist","title":"Fresh","data":{"PLAYLIST_ID":"42","NB_SONG":20,"NB_FAN":186548}}]},
        {"layout":"grid","hasMoreItems":false,"target":"/channels/module/other","items":albums}
    ]})).unwrap();
    assert_eq!(shelves[0].more.as_deref(), Some("channels/module/abc-123"));
    assert_eq!(shelves[0].items[0].subtitle, "20 tracks  ·  186,548 fans");
    assert!(shelves[0].items[0].detail.is_empty());
    assert_eq!(shelves[1].layout, HomeShelfLayout::Grid);
    assert_eq!(shelves[1].items.len(), 36);
    assert!(shelves[1].more.is_none());
    let album = &shelves[1].items[35];
    assert!(matches!(album.target, HomeItemTarget::Album { id: 36, .. }));
    assert_eq!(album.subtitle, "Artist");
    assert_eq!(album.detail, "Released on 18.12.2026");
    assert!(album.explicit);
}

#[test]
fn explore_preserves_channel_art_and_rejects_unrelated_targets() {
    let shelves = parsers::parse_channel(&json!({"sections":[
        {"layout":"grid","title":"Explore all","target":"https://example.com","items":[
            {"type":"channel","title":"Rock","target":"/channels/rock","background_color":"#FF3D3D",
             "image_linked_item":{"type":"playlist","md5":"abc"}},
            {"type":"channel","title":"Charts","target":"/channels/charts"},
            {"type":"channel","title":"Other","target":"//example.com"},
            {"type":"channel","title":"Other","target":"/channels/../other"},
            {"type":"channel","title":"Concerts","target":"/concerts","pictures":[{"type":"misc","md5":"xyz"}]}
        ]}
    ]})).unwrap();
    assert_eq!(shelves[0].layout, HomeShelfLayout::Channels);
    assert!(shelves[0].more.is_none());
    let cards = &shelves[0].items;
    assert_eq!(cards.len(), 2);
    assert_eq!(cards[0].cover_key, "playlist:abc");
    assert!(
        matches!(&cards[0].target, HomeItemTarget::Channel{path, color:Some(0xff3d3d), ..} if path == "channels/rock")
    );
    assert_eq!(cards[1].cover_key, "misc:xyz");
    assert!(parsers::parse_channel(&json!({"sections":[]})).is_err());
}

fn live_client() -> DeezerClient {
    let client = DeezerClient::new().unwrap();
    if let Ok(arl) = std::env::var("DEEZER_ARL")
        && !arl.trim().is_empty()
    {
        client.login_with_arl(&arl).unwrap();
    } else {
        let guest = client
            .gw_call_once("deezer.getUserData", "null", &json!({}))
            .unwrap();
        *client.session.write().unwrap() = Some(SessionInternal {
            public: UserSession {
                user_id: 0,
                user_name: String::new(),
                loved_playlist_id: String::new(),
                can_lossless: false,
            },
            api_token: guest["checkForm"].as_str().unwrap().into(),
            license_token: String::new(),
        });
    }
    client
}

#[test]
#[ignore = "requires internet access; uses a guest session unless DEEZER_ARL is set"]
fn live_deezer_mix_and_catalog() {
    let client = live_client();
    let mix = client.track_radio(3135556).unwrap();
    assert_eq!(mix[0].id, "3135556");
    let album = client
        .get_album_tracks(302127, "Discovery", "", || true)
        .unwrap();
    assert!(
        album
            .iter()
            .any(|t| t.id == "3135556" && !t.track_token.is_empty())
    );
    assert!(
        client
            .get_artist_top_tracks(27)
            .unwrap()
            .iter()
            .any(|t| !t.track_token.is_empty())
    );
    let search = client
        .search("Daft Punk", SearchKind::All, || true)
        .unwrap();
    assert_eq!(search.top, Some(SearchKind::Artists));
}

#[test]
#[ignore = "requires internet access; uses a guest session unless DEEZER_ARL is set"]
fn live_deezer_channels() {
    let client = live_client();
    let explore = client.get_channel("channels/explore/explore-tab").unwrap();
    assert!(
        explore
            .iter()
            .any(|s| s.layout == HomeShelfLayout::Channels)
    );
    let releases = client.get_channel("channels/new").unwrap();
    assert!(
        releases
            .iter()
            .flat_map(|s| &s.items)
            .any(|c| matches!(c.target, HomeItemTarget::Album { .. }))
    );
    let more = releases.iter().find_map(|s| s.more.as_deref()).unwrap();
    let all = client.get_channel(more).unwrap();
    assert_eq!(all[0].layout, HomeShelfLayout::Grid);
}

#[test]
fn flow_uses_server_config_and_keeps_existing_mood_style() {
    let feed = parse_home_feed(&json!({"sections":[{"items":[
        {"type":"flow", "id":"default", "title":"Flow"},
        {"type":"flow", "id":"cfg-1", "data":{"id":"other","title":"Chill"}},
        {"type":"flow", "id":"cfg-1", "title":"Duplicate"}
    ]}]}));
    assert_eq!(feed.moods.len(), 2);
    assert_eq!(feed.moods[1].id, "cfg-1");
    assert_eq!(feed.moods[1].accent_hex, default_flow_moods()[2].accent_hex);

    let genres = parse_home_feed(&json!({"sections":[{"items":[
        {"type":"flow", "id":"genre-rap", "title":"Рэп"},
        {"type":"flow", "id":"genre-pop", "title":"Поп"},
        {"type":"flow", "id":"genre-jazz", "title":"Джаз"}
    ]}]}));
    let colors: std::collections::HashSet<u32> =
        genres.moods.iter().map(|m| m.accent_hex).collect();
    assert_eq!(colors.len(), genres.moods.len());

    assert_eq!(
        parse_home_feed(&json!({"sections":[]})).moods,
        default_flow_moods()
    );
}

#[test]
fn home_keeps_an_album_and_filters_a_podcast_with_the_same_title() {
    let feed = parse_home_feed(&json!({"sections":[{"title":"Шоу недели", "items":[
        {"type":"album", "title":"Шоу", "id":42},
        {"type":"podcast", "title":"Шоу", "id":43},
        {"title":"Шоу", "id":44}
    ]}]}));
    assert_eq!(feed.shelves.len(), 1);
    assert_eq!(feed.shelves[0].items.len(), 1);
    assert!(matches!(
        feed.shelves[0].items[0].target,
        HomeItemTarget::Album { id: 42, .. }
    ));
}

#[test]
fn test_parse_home_feed_filters_podcasts_and_extracts_flow_and_shelves() {
    let payload = json!({
        "sections": [
            {
                "title": "Подкасты недели",
                "items": [
                    { "type": "show", "title": "Tech Podcast", "id": "1" }
                ]
            },
            {
                "title": "Специально для вас, каждый день",
                "items": [
                    {
                        "type": "smarttracklist",
                        "title": "daily 1",
                        "subtitle": "С участием The Weeknd",
                        "pictures": [{ "md5": "abc123", "type": "misc" }],
                        "data": { "SMARTTRACKLIST_ID": "flow-daily-1" }
                    },
                    {
                        "type": "podcast",
                        "title": "Ignored Episode",
                        "id": "99"
                    }
                ]
            },
            {
                "title": "Недавно прослушанные",
                "items": [
                    {
                        "type": "artist",
                        "title": "GONE.Fludd",
                        "subtitle": "92 719 поклонников",
                        "pictures": [{ "md5": "art999", "type": "artist" }],
                        "data": { "ART_ID": 777 }
                    },
                    {
                        "type": "album",
                        "title": "BRAT",
                        "subtitle": "Charli xcx",
                        "pictures": [{ "md5": "cov888", "type": "cover" }],
                        "data": { "ALB_ID": 555, "EXPLICIT_LYRICS": "1" }
                    }
                ]
            },
            {
                "title": "Миксы на основе...",
                "items": [
                    {
                        "type": "song",
                        "title": "Summertime Sadness",
                        "data": {
                            "SNG_ID": 1001,
                            "SNG_TITLE": "Summertime Sadness",
                            "ART_NAME": "Lana Del Rey",
                            "ALB_PICTURE": "cov111",
                            "DURATION": 265
                        }
                    }
                ]
            },
            {
                "title": "Flow",
                "items": [
                    {
                        "type": "flow",
                        "title": "Ночной",
                        "subtitle": "Для поздних поездок",
                        "data": { "id": "night_drive" }
                    }
                ]
            }
        ]
    });

    let feed = parse_home_feed(&payload);
    assert_eq!(feed.shelves.len(), 3);
    assert_eq!(feed.shelves[0].title, "Специально для вас, каждый день");
    assert_eq!(feed.shelves[0].items.len(), 1);
    assert_eq!(feed.shelves[0].items[0].cover_key, "misc:abc123");

    assert_eq!(feed.shelves[1].title, "Недавно прослушанные");
    assert!(feed.shelves[1].items[0].is_round);
    assert_eq!(feed.shelves[1].items[0].cover_key, "artist:art999");
    assert!(feed.shelves[1].items[1].explicit);

    assert_eq!(feed.shelves[2].layout, HomeShelfLayout::TrackGrid);
    assert!(feed.moods.iter().any(|m| m.id == "night_drive"));
}

#[test]
fn test_fresh_session_client_isolates_cookies_and_session() {
    let old_client = DeezerClient::new().unwrap();
    old_client
        .cookies
        .write()
        .unwrap()
        .insert("arl".into(), "old_user_arl".into());
    *old_client.session.write().unwrap() = Some(SessionInternal {
        public: UserSession {
            user_id: 1,
            user_name: "Old".into(),
            loved_playlist_id: "10".into(),
            can_lossless: true,
        },
        api_token: "old_tok".into(),
        license_token: "old_lic".into(),
    });

    let new_client = old_client.fresh_session_client();
    assert!(new_client.cookie_header().is_empty());
    assert!(new_client.session.read().unwrap().is_none());

    // Mutating old_client (simulating stale in-flight request) must not affect new_client.
    new_client
        .cookies
        .write()
        .unwrap()
        .insert("arl".into(), "new_user_arl".into());
    old_client
        .cookies
        .write()
        .unwrap()
        .insert("sid".into(), "stale_sid".into());
    old_client.logout();

    assert_eq!(new_client.cookie_header(), "arl=new_user_arl");
}

#[test]
fn test_parse_gw_artist_page_and_cdn_md5_extraction() {
    let payload = json!({
        "DATA": {
            "ART_ID": "13",
            "ART_NAME": "Eminem",
            "ART_PICTURE": "abcdef1234567890",
            "NB_FAN": 19251729
        },
        "BIO": {
            "RESUME": "<p>Marshall Mathers<br/>Detroit rapper &amp; producer.</p>"
        },
        "TOP": {
            "data": [
                {
                    "SNG_ID": "99",
                    "SNG_TITLE": "Lose Yourself",
                    "ART_NAME": "Eminem",
                    "ART_ID": "13",
                    "ALB_TITLE": "Curtain Call",
                    "ALB_ID": "500",
                    "ALB_PICTURE": "cov001",
                    "DURATION": 326,
                    "EXPLICIT_LYRICS": "1"
                }
            ]
        },
        "ALBUMS": {
            "data": [
                {
                    "ALB_ID": 101,
                    "ALB_TITLE": "The Eminem Show",
                    "ALB_PICTURE": "alb101",
                    "DIGITAL_RELEASE_DATE": "2002-05-26",
                    "TYPE": "1",
                    "EXPLICIT_LYRICS": "1",
                    "RANK_ART": 990000
                },
                {
                    "ALB_ID": 202,
                    "ALB_TITLE": "WELCOME",
                    "ALB_PICTURE": "alb202",
                    "DIGITAL_RELEASE_DATE": "2026-11-13",
                    "TYPE": "0",
                    "EXPLICIT_LYRICS": "1",
                    "RANK_ART": 500000
                }
            ]
        },
        "RELATED_ARTISTS": {
            "data": [
                { "ART_ID": 50, "ART_NAME": "Dr. Dre", "ART_PICTURE": "dre123", "NB_FAN": 4514559 }
            ]
        },
        "RELATED_PLAYLIST": {
            "data": [
                { "PLAYLIST_ID": "88", "TITLE": "00s Hits", "PLAYLIST_PICTURE": "pl88", "PICTURE_TYPE": "playlist", "NB_SONG": 60, "NB_FAN": 118316 }
            ]
        }
    });

    let page = parse_gw_artist_page("Fallback", &payload);
    assert_eq!(page.name, "Eminem");
    assert_eq!(page.cover_key, "artist:abcdef1234567890");
    assert_eq!(page.nb_fan, 19251729);
    assert_eq!(page.bio, "Marshall Mathers\nDetroit rapper & producer.");
    assert_eq!(page.top_tracks.len(), 1);
    assert!(page.top_tracks[0].explicit);
    assert_eq!(page.top_tracks[0].artist_id, Some(13));
    assert_eq!(page.albums.len(), 2);
    assert_eq!(page.albums[0].record_type, AlbumKind::Album);
    assert_eq!(page.albums[1].record_type, AlbumKind::Single);
    assert_eq!(page.latest_release.as_ref().map(|a| a.id), Some(202));
    assert_eq!(page.related_artists.len(), 1);
    assert_eq!(page.playlists.len(), 1);

    assert_eq!(
        extract_md5_from_cdn_url(
            "https://e-cdns-images.dzcdn.net/images/artist/9a8b7c6d/500x500-000000-80-0-0.jpg",
            "artist"
        )
        .as_deref(),
        Some("artist:9a8b7c6d")
    );
}

#[test]
fn license_expiry_and_empty_playlist_picture_type_are_handled() {
    assert!(is_license_token_expired(
        &json!({"errors": [{"code": 2001, "message": "License token has expired"}]})
    ));
    assert!(is_license_token_expired(
        &json!({"data": [{"errors": [{"code": 2000}]}]})
    ));
    assert!(!is_license_token_expired(
        &json!({"data": [{"errors": [{"code": 4000}]}]})
    ));
    let (_, pl) = parse_profile_playlist(&json!({
        "PLAYLIST_ID": "9",
        "TITLE": "Mix",
        "PLAYLIST_PICTURE": "abc123",
        "PICTURE_TYPE": ""
    }))
    .unwrap();
    assert_eq!(pl.cover_key, "playlist:abc123");
    let card = search_card(
        &json!({
            "PLAYLIST_ID": "9",
            "TITLE": "Mix",
            "PLAYLIST_PICTURE": "abc123",
            "PICTURE_TYPE": ""
        }),
        SearchKind::Playlists,
    )
    .unwrap();
    assert_eq!(card.cover_key, "playlist:abc123");
}

#[test]
#[ignore = "requires internet access"]
fn live_artist_suggestions() {
    let client = DeezerClient::new().unwrap();
    let all = client.artist_suggestions(0, "").unwrap();
    let rock = client.artist_suggestions(152, "").unwrap();
    assert!(all.iter().any(|a| !a.cover_key.is_empty()));
    assert!(rock.iter().any(|a| !a.cover_key.is_empty()));
    assert!(all.iter().map(|a| a.id).ne(rock.iter().map(|a| a.id)));
    let search = client.artist_suggestions(0, "Daft Punk").unwrap();
    assert!(search.iter().any(|a| a.id == 27));
}

#[test]
#[ignore = "requires internet access (and optional DEEZER_ARL env var for private endpoints)"]
fn live_deezer_contract() {
    let client = DeezerClient::new().unwrap();
    let suggestions = client.track_suggestions("daft pun").unwrap();
    assert!((1..=5).contains(&suggestions.len()));
    let charts = client.get_charts().expect("public charts contract");
    assert!(!charts.is_empty(), "charts returned empty list");

    let search = client
        .search("Daft Punk", SearchKind::All, || true)
        .expect("public search contract");
    assert!(!search.tracks.is_empty(), "search tracks empty");

    if let Ok(arl) = std::env::var("DEEZER_ARL")
        && !arl.trim().is_empty()
    {
        let session = client.login_with_arl(&arl).expect("gw login_with_arl");
        assert_ne!(session.user_id, 0);
        client.listening_history().expect("gw user.getSongsHistory");
        let feed = client.get_home_feed(|| true).expect("gw get_home_feed");
        assert!(!feed.shelves.is_empty(), "home feed shelves empty");
        let flow = client.get_flow_tracks("").expect("gw get_flow_tracks");
        assert!(!flow.is_empty(), "flow returned no tracks");
        let stream = client
            .get_stream_url(&flow[0], session.can_lossless)
            .expect("media get_stream_url");
        assert!(!stream.sources.is_empty());
    }
}
