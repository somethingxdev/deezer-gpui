use crate::PlaybackSnapshot;
use gpui_kit::{App, Window};
#[cfg(target_os = "linux")]
pub(crate) use mpris_server::PlaybackStatus;
#[cfg(target_os = "linux")]
use mpris_server::{Metadata, Player, Time, TrackId};

#[derive(Clone, Copy, Debug)]
pub(crate) enum MediaAction {
    Play,
    Pause,
    Toggle,
    Next,
    Prev,
}

#[cfg(not(target_os = "linux"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PlaybackStatus {
    Playing,
    Paused,
    Stopped,
}

impl PlaybackSnapshot {
    pub(crate) fn media_playback(&self, waiting_for_flow: bool) -> PlaybackStatus {
        if self.is_playing || waiting_for_flow {
            PlaybackStatus::Playing
        } else if self.current_track.is_none()
            || self.last_end_reason.is_some()
            || self.needs_reload
        {
            PlaybackStatus::Stopped
        } else {
            PlaybackStatus::Paused
        }
    }
}

pub(crate) struct MediaControls {
    #[cfg(target_os = "linux")]
    updates: futures::channel::mpsc::UnboundedSender<(Option<Metadata>, PlaybackStatus)>,
    #[cfg(not(target_os = "linux"))]
    controls: souvlaki::MediaControls,
    play_id: Option<u64>,
    status: PlaybackStatus,
}

impl MediaControls {
    #[cfg(target_os = "linux")]
    pub(crate) fn new(
        _: &Window,
        cx: &App,
        on_action: impl Fn(MediaAction) + Clone + 'static,
    ) -> Option<Self> {
        use futures::StreamExt;

        let (updates, mut rx) = futures::channel::mpsc::unbounded();
        cx.spawn(async move |cx| {
            let Ok(player) = Player::builder("deezer_gpui")
                .identity("Reezer")
                .desktop_entry("reezer")
                .can_play(true)
                .can_pause(true)
                .can_go_next(true)
                .can_go_previous(true)
                .build()
                .await
            else {
                tracing::warn!("mpris_unavailable");
                return;
            };
            let send = |action| {
                let on_action = on_action.clone();
                move |_: &Player| on_action(action)
            };
            player.connect_play(send(MediaAction::Play));
            player.connect_pause(send(MediaAction::Pause));
            player.connect_play_pause(send(MediaAction::Toggle));
            player.connect_next(send(MediaAction::Next));
            player.connect_previous(send(MediaAction::Prev));

            let run = player.run();
            let _server = cx.spawn(async move |_| run.await);
            while let Some((metadata, status)) = rx.next().await {
                if let Some(metadata) = metadata
                    && player.set_metadata(metadata).await.is_err()
                {
                    tracing::warn!("mpris_metadata_failed");
                }
                if player.set_playback_status(status).await.is_err() {
                    tracing::warn!("mpris_status_failed");
                }
            }
        })
        .detach();
        Some(Self {
            updates,
            play_id: None,
            status: PlaybackStatus::Stopped,
        })
    }

    #[cfg(not(target_os = "linux"))]
    pub(crate) fn new(
        window: &Window,
        _: &App,
        on_action: impl Fn(MediaAction) + Send + 'static,
    ) -> Option<Self> {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use souvlaki::{MediaControlEvent, PlatformConfig};

        let hwnd = match HasWindowHandle::window_handle(window).ok()?.as_raw() {
            RawWindowHandle::Win32(win) => Some(win.hwnd.get() as *mut std::ffi::c_void),
            _ if cfg!(windows) => return None,
            _ => None,
        };
        let mut controls = souvlaki::MediaControls::new(PlatformConfig {
            dbus_name: "deezer_gpui",
            display_name: "Reezer",
            hwnd,
        })
        .ok()?;
        controls
            .attach(move |event| {
                on_action(match event {
                    MediaControlEvent::Play => MediaAction::Play,
                    MediaControlEvent::Pause => MediaAction::Pause,
                    MediaControlEvent::Toggle => MediaAction::Toggle,
                    MediaControlEvent::Next => MediaAction::Next,
                    MediaControlEvent::Previous => MediaAction::Prev,
                    _ => return,
                })
            })
            .ok()?;
        Some(Self {
            controls,
            play_id: None,
            status: PlaybackStatus::Stopped,
        })
    }

    pub(crate) fn sync(&mut self, snap: &PlaybackSnapshot, waiting_for_flow: bool) {
        let track = snap.current_track.as_ref();
        let id = track.map(|_| snap.play_id);
        let status = snap.media_playback(waiting_for_flow);
        if self.play_id == id && self.status == status {
            return;
        }

        #[cfg(target_os = "linux")]
        {
            let metadata = (self.play_id != id).then(|| match track {
                None => Metadata::new(),
                Some(t) => Metadata::builder()
                    .trackid(
                        TrackId::try_from(format!("/deezer_gpui/track/{}", snap.play_id)).unwrap(),
                    )
                    .title(t.title.as_ref())
                    .artist([t.artist.as_ref()])
                    .album(t.album.as_ref())
                    .length(Time::from_secs(t.duration_secs.into()))
                    .build(),
            });
            let _ = self.updates.unbounded_send((metadata, status));
            self.play_id = id;
            self.status = status;
        }

        #[cfg(not(target_os = "linux"))]
        {
            use souvlaki::{MediaMetadata, MediaPlayback};
            use std::time::Duration;

            if self.play_id != id {
                // SMTC leaves old values intact for None.
                let metadata = MediaMetadata {
                    title: Some(track.map_or("", |t| &t.title)),
                    artist: Some(track.map_or("", |t| &t.artist)),
                    album: Some(track.map_or("", |t| &t.album)),
                    duration: track.map(|t| Duration::from_secs(t.duration_secs.into())),
                    cover_url: None,
                };
                if self.controls.set_metadata(metadata).is_ok() {
                    self.play_id = id;
                }
            }
            if self.status != status {
                let playback = match status {
                    PlaybackStatus::Playing => MediaPlayback::Playing { progress: None },
                    PlaybackStatus::Paused => MediaPlayback::Paused { progress: None },
                    PlaybackStatus::Stopped => MediaPlayback::Stopped,
                };
                if self.controls.set_playback(playback).is_ok() {
                    self.status = status;
                }
            }
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn mpris_updates_only_changed_fields_and_clears_the_last_track() {
    let (updates, mut rx) = futures::channel::mpsc::unbounded();
    let mut controls = MediaControls {
        updates,
        play_id: None,
        status: PlaybackStatus::Stopped,
    };
    let mut snap = PlaybackSnapshot {
        current_track: crate::deezer::parse_gw_track(&serde_json::json!({
            "SNG_ID":1, "SNG_TITLE":"Test", "DURATION":120
        }))
        .map(std::sync::Arc::new),
        is_playing: true,
        ..Default::default()
    };
    for id in [1, 2] {
        snap.play_id = id;
        controls.sync(&snap, false);
        let (metadata, status) = rx.try_recv().unwrap();
        let metadata = metadata.unwrap();
        assert_eq!(status, PlaybackStatus::Playing);
        assert_eq!(metadata.title(), Some("Test"));
        assert_eq!(metadata.length(), Some(Time::from_secs(120)));
        assert_eq!(
            metadata.trackid().unwrap().as_str(),
            format!("/deezer_gpui/track/{id}")
        );
        controls.sync(&snap, false);
        assert!(rx.try_recv().is_err());
    }
    snap.is_playing = false;
    controls.sync(&snap, false);
    assert_eq!(rx.try_recv().unwrap(), (None, PlaybackStatus::Paused));
    controls.sync(&PlaybackSnapshot::default(), false);
    assert_eq!(
        rx.try_recv().unwrap(),
        (Some(Metadata::new()), PlaybackStatus::Stopped)
    );
}
