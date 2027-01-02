//! Opt-in Discord Rich Presence for public catalog playback.
use super::*;
use nuvio_discord::{DiscordActivity, DiscordPresenceManager, PresenceSnapshot};
use nuvio_trackers::WatchProgressPlaybackSession;

mod poster;

const GPUI_PRESENCE: &str = "gpui_discord_rich_presence";
// The previous "true" opt-in explicitly promised to hide the title.
const PLAYBACK_DETAILS: &str = "playback_details";

pub(super) fn allowed(data: &Data) -> Result<bool> {
    Ok(data
        .db
        .get_setting(&nuvio_storage::profile_setting_key(GPUI_PRESENCE, data.profile))
        .map_err(|_| "Could not read the Discord preference.")?
        .as_deref()
        == Some(PLAYBACK_DETAILS))
}
pub(super) fn set_allowed(data: &Data, enabled: bool) -> Result<bool> {
    data.db
        .set_setting(
            &nuvio_storage::profile_setting_key(GPUI_PRESENCE, data.profile),
            if enabled { PLAYBACK_DETAILS } else { "false" },
        )
        .map_err(|_| "Could not save the Discord preference.")?;
    Ok(enabled)
}

struct PublicPlayback {
    title: String,
    episode_label: Option<String>,
    poster_url: Option<String>,
}

fn public_playback(session: &WatchProgressPlaybackSession) -> Option<PublicPlayback> {
    if nuvio_core::library::is_server_item_id(Some(&session.parent_meta_id))
        || !matches!(session.content_type.as_str(), "movie" | "series" | "tv" | "anime")
        || session.title.trim().is_empty()
    {
        return None;
    }
    let poster_url = poster::activity_poster(
        session.poster.as_deref(),
        session.imdb_id.as_deref(),
        &session.parent_meta_id,
    )?;
    Some(PublicPlayback {
        title: session.title.clone(),
        episode_label: episode_label(session),
        poster_url: Some(poster_url),
    })
}

pub(super) fn episode_label(session: &WatchProgressPlaybackSession) -> Option<String> {
    let (season, episode) = session.season_number.zip(session.episode_number)?;
    let label = format!("S{season}E{episode}");
    Some(match session.episode_title.as_deref().map(str::trim) {
        Some(title) if !title.is_empty() => format!("{label} - {title}"),
        _ => label,
    })
}

/// One without a key of the user in it.
pub(super) fn public_poster(session: &WatchProgressPlaybackSession) -> Option<String> {
    session.poster.as_deref().and_then(poster::public_poster)
}

#[derive(Clone, Copy)]
struct PlaybackClock {
    paused: bool,
    start_ms: i64,
    duration_ms: i64,
}

impl PlaybackClock {
    // Discord advances its own clock. Ignore normal jitter between frame and wall time,
    // but resync after a seek or when the player learns the duration.
    fn matches(self, other: Self) -> bool {
        if self.paused || other.paused {
            return self.paused == other.paused;
        }
        self.start_ms.abs_diff(other.start_ms) < 2_000
            && self.duration_ms / 1_000 == other.duration_ms / 1_000
    }
}

#[derive(Default)]
pub(super) struct Presence {
    manager: Option<DiscordPresenceManager>,
    eligible: Option<PublicPlayback>,
    visible: Option<PlaybackClock>,
    #[cfg(test)]
    injected: Option<std::sync::mpsc::Sender<Option<DiscordActivity>>>,
}
impl Presence {
    pub(super) fn begin(&mut self, consented: bool, session: &WatchProgressPlaybackSession) {
        self.end();
        self.eligible = consented.then(|| public_playback(session)).flatten();
    }
    pub(super) fn observe(
        &mut self,
        snapshot: &nuvio_core::PlayerPlaybackSnapshot,
        real_frame: bool,
        closing: bool,
        now_ms: i64,
    ) {
        if closing || snapshot.ended {
            self.end();
            return;
        }
        let Some(media) = &self.eligible else { return };
        if !real_frame || snapshot.loading {
            self.clear();
            return;
        }
        let position_ms = snapshot.reached_ms().max(0);
        let duration_ms = snapshot.duration_ms.max(0);
        let next = PlaybackClock {
            paused: snapshot.paused,
            start_ms: now_ms - position_ms,
            duration_ms,
        };
        if self.visible.is_some_and(|last| last.matches(next)) {
            return;
        }
        self.visible = Some(next);
        let activity = PresenceSnapshot::Player {
            title: media.title.clone(),
            episode_label: media.episode_label.clone(),
            poster_url: media.poster_url.clone(),
            is_playing: !snapshot.paused,
            position_ms,
            duration_ms,
        }
        .to_discord_activity(now_ms);
        self.publish(Some(activity));
    }
    pub(super) fn end(&mut self) {
        self.eligible = None;
        self.clear();
    }
    fn clear(&mut self) {
        if self.visible.take().is_some() {
            self.publish(None);
        }
    }
    fn publish(&mut self, activity: Option<DiscordActivity>) {
        #[cfg(test)]
        if let Some(sink) = &self.injected {
            let _ = sink.send(activity);
            return;
        }
        if activity.is_some() && self.manager.is_none() {
            self.manager = Some(DiscordPresenceManager::new_explicit());
        }
        if let Some(manager) = &self.manager {
            manager.publish_explicit(activity);
        }
    }
    pub(super) fn release(&mut self) -> Option<DiscordPresenceManager> {
        self.end();
        self.manager.take()
    }
}
impl Drop for Presence {
    fn drop(&mut self) {
        if let Some(manager) = self.release() {
            // Profile change/sign-out must not wait on a stalled local pipe on the UI thread.
            let _ = std::thread::Builder::new()
                .name("nuvio-discord-teardown".into())
                .spawn(move || manager.shutdown());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nuvio_core::PlayerPlaybackSnapshot;
    use serde_json::json;
    use std::sync::mpsc;

    fn capture() -> (Presence, mpsc::Receiver<Option<DiscordActivity>>) {
        let (send, receive) = mpsc::channel();
        let mut presence = Presence::default();
        presence.injected = Some(send);
        (presence, receive)
    }

    fn movie() -> WatchProgressPlaybackSession {
        WatchProgressPlaybackSession {
            parent_meta_id: "tt1234567".into(),
            video_id: "http://secret.invalid/private token".into(),
            content_type: "movie".into(),
            title: "Dune".into(),
            poster: Some("https://img.example/poster.jpg".into()),
            provider_name: Some("Private provider".into()),
            last_source_url: Some("https://secret.invalid/stream".into()),
            ..Default::default()
        }
    }

    fn playing() -> PlayerPlaybackSnapshot {
        PlayerPlaybackSnapshot {
            paused: false,
            loading: false,
            position_ms: 10_000,
            duration_ms: 60_000,
            ..Default::default()
        }
    }

    #[test]
    fn movie_shares_only_display_metadata_and_resyncs_after_seek_pause_and_resume() {
        let (mut presence, events) = capture();
        let mut p = playing();
        presence.begin(true, &movie());
        presence.observe(&p, true, false, 100_000);
        assert_eq!(
            json!(events.try_recv().unwrap()),
            json!({
                "type": 3, "name": "Dune", "details": "Dune",
                "timestamps": { "start": 90, "end": 150 },
                "assets": { "large_image": "https://img.example/poster.jpg", "large_text": "Dune" }
            })
        );
        p.position_ms += 1_050;
        presence.observe(&p, true, false, 101_000);
        assert!(events.try_recv().is_err());
        p.position_ms = 42_000;
        presence.observe(&p, true, false, 102_000);
        let seek = events.try_recv().unwrap().unwrap();
        assert_eq!(json!(seek.timestamps), json!({"start": 60, "end": 120}));
        p.paused = true;
        presence.observe(&p, true, false, 102_000);
        presence.observe(&p, true, false, 105_000);
        let paused = events.try_recv().unwrap().unwrap();
        assert_eq!(paused.state.as_deref(), Some("Paused"));
        assert_eq!(paused.assets, seek.assets);
        assert!(paused.timestamps.is_none());
        p.paused = false;
        presence.observe(&p, true, false, 110_000);
        let resumed = events.try_recv().unwrap().unwrap();
        assert_eq!(json!(resumed.timestamps), json!({"start": 68, "end": 128}));
        presence.observe(&p, true, true, 111_000);
        presence.observe(&p, true, false, 112_000); // late player update after stop
        assert_eq!(events.try_recv().unwrap(), None);
        assert!(events.try_recv().is_err());
    }

    #[test]
    fn series_includes_episode_and_adds_end_time_when_duration_arrives() {
        let (mut presence, events) = capture();
        let session = WatchProgressPlaybackSession {
            content_type: "series".into(),
            title: "The Show".into(),
            season_number: Some(1),
            episode_number: Some(2),
            episode_title: Some("Pilot".into()),
            ..movie()
        };
        let mut p = playing();
        p.duration_ms = 0;
        presence.begin(true, &session);
        presence.observe(&p, true, false, 100_000);
        let episode = events.try_recv().unwrap().unwrap();
        assert_eq!(episode.details.as_deref(), Some("The Show"));
        assert_eq!(episode.state.as_deref(), Some("S1, E2: Pilot"));
        assert_eq!(json!(episode.timestamps), json!({"start": 90}));
        p.duration_ms = 60_000;
        presence.observe(&p, true, false, 100_000);
        assert_eq!(
            events.try_recv().unwrap().unwrap().timestamps.unwrap().end,
            Some(150)
        );
        p.paused = true;
        presence.observe(&p, true, false, 101_000);
        let paused = events.try_recv().unwrap().unwrap();
        assert_eq!(paused.state.as_deref(), Some("S1, E2: Pilot • Paused"));
        assert!(paused.timestamps.is_none());
        p.ended = true;
        presence.observe(&p, true, false, 102_000);
        assert_eq!(events.try_recv().unwrap(), None);
    }

    #[test]
    fn native_presence_requires_consent_and_real_public_playback_and_clears() {
        let (mut presence, events) = capture();
        let mut p = playing();
        presence.begin(false, &movie());
        presence.observe(&p, true, false, 100_000);
        let server = WatchProgressPlaybackSession {
            parent_meta_id: "srv1:private".into(),
            imdb_id: Some("tt1234567".into()),
            ..movie()
        };
        presence.begin(true, &server);
        presence.observe(&p, true, false, 100_000);
        presence.begin(true, &movie());
        presence.observe(&p, false, false, 100_000);
        p.loading = true;
        presence.observe(&p, true, false, 100_000);
        assert!(events.try_recv().is_err());
        p.loading = false;
        presence.observe(&p, true, false, 100_000);
        assert!(events.try_recv().unwrap().is_some());
        presence.end(); // consent revoked or profile changed
        presence.observe(&p, true, false, 101_000);
        assert_eq!(events.try_recv().unwrap(), None);
        assert!(events.try_recv().is_err());
    }

    #[test]
    fn native_discord_consent_is_opt_in_and_profile_local() {
        let db = Arc::new(nuvio_storage::Database::open_in_memory().unwrap());
        db.set_setting("discord_rich_presence_enabled", "true").unwrap(); // unrelated legacy/global setting
        db.set_setting(&nuvio_storage::profile_setting_key(GPUI_PRESENCE, 1), "true")
            .unwrap();
        let data = crate::services::library::test_profile_data(db.clone(), 1).unwrap();
        let other = crate::services::library::test_profile_data(db, 2).unwrap();
        assert!(!allowed(&data).unwrap());
        assert!(set_allowed(&data, true).unwrap());
        assert!(allowed(&data).unwrap());
        assert!(!allowed(&other).unwrap());
        assert!(!set_allowed(&data, false).unwrap());
        assert!(!allowed(&data).unwrap());
    }
}
