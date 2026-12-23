//! Picks the media session the flyout shows, and controls it. Unlike the Now Playing widget,
//! which shows whatever Windows calls the current session, this follows the player that most
//! recently started among the ones the user listed.

use serde::Serialize;
use std::collections::HashSet;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};

#[derive(Serialize, Clone, Default, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Track {
    /// Changes with the track.
    pub key: String,
    /// AppUserModelID of the player, and a friendly name for it.
    pub source: String,
    pub source_name: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub playing: bool,
    pub can_prev: bool,
    pub can_next: bool,
    pub can_seek: bool,
    /// Seconds, as of when this was read.
    pub position: f64,
    pub duration: f64,
    /// The player's own level in the volume mixer, 0..=1.
    pub volume: Option<f32>,
}

#[derive(Default)]
pub struct Tracker {
    manager: Option<Manager>,
    playing: HashSet<String>,
    last_active: Option<String>,
    /// The last source's friendly name; looking it up goes through the shell.
    name: (String, String),
    art_key: String,
    art_tries: u8,
    pub art: Option<String>,
    /// The page has the current `art`.
    pub art_sent: bool,
}

/// "Spotify, chrome " -> ["spotify", "chrome"]
fn words(sources: &str) -> Vec<String> {
    sources.split(',').map(|w| w.trim().to_lowercase()).filter(|w| !w.is_empty()).collect()
}

/// No words means every player.
fn wanted(id: &str, words: &[String]) -> bool {
    let id = id.to_lowercase();
    words.is_empty() || words.iter().any(|w| id.contains(w.as_str()))
}

/// Which of `list` (id, playing) to show: the one that most recently started playing, else any
/// that plays, else the one that last did, else the first.
fn choose(list: &[(&str, bool)], last: Option<&str>) -> Option<usize> {
    let at = |f: &dyn Fn(&(&str, bool)) -> bool| list.iter().position(f);
    at(&|(id, playing)| *playing && Some(*id) == last)
        .or_else(|| at(&|(_, playing)| *playing))
        .or_else(|| at(&|(id, _)| Some(*id) == last))
        .or(if list.is_empty() { None } else { Some(0) })
}

impl Tracker {
    fn sessions(&mut self) -> windows::core::Result<Vec<(String, Session)>> {
        if self.manager.is_none() {
            self.manager = Some(Manager::RequestAsync()?.get()?);
        }
        let list = self.manager.as_ref().unwrap().GetSessions()?;
        let mut out = Vec::new();
        for i in 0..list.Size()? {
            let Ok(s) = list.GetAt(i) else { continue };
            if let Ok(id) = s.SourceAppUserModelId() {
                out.push((id.to_string(), s));
            }
        }
        Ok(out)
    }

    /// Note which players started since the last look, and return the one to show.
    pub fn follow(&mut self, sources: &str) -> Option<(String, Session)> {
        let words = words(sources);
        let mut list: Vec<(String, Session)> = self.sessions().ok()?;
        list.retain(|(id, _)| wanted(id, &words));
        let states: Vec<(&str, bool)> = list
            .iter()
            .map(|(id, s)| (id.as_str(), s.GetPlaybackInfo().and_then(|i| i.PlaybackStatus()).is_ok_and(|p| p == Status::Playing)))
            .collect();
        let now: HashSet<String> = states.iter().filter(|(_, p)| *p).map(|(id, _)| id.to_string()).collect();
        if let Some(started) = now.iter().find(|id| !self.playing.contains(*id)) {
            self.last_active = Some(started.clone());
        }
        self.playing = now;
        let i = choose(&states, self.last_active.as_deref())?;
        if states[i].1 {
            self.last_active = Some(states[i].0.to_string());
        }
        Some(list.swap_remove(i))
    }

    pub fn read(&mut self, sources: &str) -> Option<Track> {
        let (source, s) = self.follow(sources)?;
        self.describe(source, &s).ok()
    }

    fn describe(&mut self, source: String, s: &Session) -> windows::core::Result<Track> {
        let props = s.TryGetMediaPropertiesAsync()?.get()?;
        let text = |t: windows::core::Result<windows::core::HSTRING>| t.map(|t| t.to_string()).unwrap_or_default();
        let (title, artist, album) = (text(props.Title()), text(props.Artist()), text(props.AlbumTitle()));

        let key = format!("{source}|{title}|{artist}|{album}");
        if self.art_key != key {
            self.art_key = key.clone();
            self.art = None;
            self.art_tries = 0;
            self.art_sent = false;
        }
        // Players often publish the cover a moment after the title.
        if self.art.is_none() && self.art_tries < 8 {
            self.art_tries += 1;
            self.art = props.Thumbnail().ok().and_then(|t| crate::media::read_art(&t).ok());
            self.art_sent = self.art.is_none() && self.art_sent;
        }
        if self.name.0 != source {
            self.name = (source.clone(), crate::media::source_name(&source));
        }

        let info = s.GetPlaybackInfo()?;
        let playing = info.PlaybackStatus()? == Status::Playing;
        let controls = info.Controls()?;
        let line = s.GetTimelineProperties()?;
        let secs = |ticks: i64| ticks as f64 / 10_000_000.0;
        let start = line.StartTime()?.Duration;
        let duration = secs(line.EndTime()?.Duration - start).max(0.0);
        let mut position = secs(line.Position()?.Duration - start);
        let updated = line.LastUpdatedTime()?.UniversalTime;
        if playing && updated > 0 {
            // Players report their position only now and then: add the time since.
            position += (crate::media::now_ms() - crate::media::unix_ms(updated)).max(0.0) / 1000.0;
        }
        position = position.max(0.0);
        if duration > 0.0 {
            position = position.min(duration);
        }

        let volume = crate::audio::app_volume(source.clone()).map(|v| if v.muted { 0.0 } else { v.volume });
        Ok(Track {
            key,
            source_name: self.name.1.clone(),
            source,
            title,
            artist,
            album,
            playing,
            can_prev: controls.IsPreviousEnabled().unwrap_or(true),
            can_next: controls.IsNextEnabled().unwrap_or(true),
            can_seek: duration > 0.0 && controls.IsPlaybackPositionEnabled().unwrap_or(false),
            position,
            duration,
            volume,
        })
    }

    /// Play/pause, next or prev, on the player the page was showing.
    pub fn command(&mut self, source: &str, action: &str) -> windows::core::Result<()> {
        let Some((_, s)) = self.sessions()?.into_iter().find(|(id, _)| id == source) else { return Ok(()) };
        match action {
            "playPause" => s.TryTogglePlayPauseAsync()?.get()?,
            "next" => s.TrySkipNextAsync()?.get()?,
            "prev" => s.TrySkipPreviousAsync()?.get()?,
            _ => false,
        };
        Ok(())
    }

    pub fn seek(&mut self, source: &str, seconds: f64) -> windows::core::Result<()> {
        let Some((_, s)) = self.sessions()?.into_iter().find(|(id, _)| id == source) else { return Ok(()) };
        let start = s.GetTimelineProperties()?.StartTime()?.Duration;
        s.TryChangePlaybackPositionAsync(start + (seconds.max(0.0) * 10_000_000.0) as i64)?.get()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_players() {
        let w = words(" Spotify, chrome,, ");
        assert_eq!(w, vec!["spotify", "chrome"]);
        assert!(wanted("Spotify.exe", &w));
        assert!(!wanted("MSEdge", &w));
        assert!(wanted("MSEdge", &words(" ")));
    }

    #[test]
    fn follows_the_latest_player() {
        // Two play: the one that started last. One plays: that one, even if another was last.
        assert_eq!(choose(&[("a", true), ("b", true)], Some("b")), Some(1));
        assert_eq!(choose(&[("a", true), ("b", false)], Some("b")), Some(0));
        // Nothing plays: the last one that did, else the first.
        assert_eq!(choose(&[("a", false), ("b", false)], Some("b")), Some(1));
        assert_eq!(choose(&[("a", false), ("b", false)], None), Some(0));
        assert_eq!(choose(&[], Some("b")), None);
    }
}
