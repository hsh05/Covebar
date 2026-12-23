//! Synced lyrics from LRCLIB (https://lrclib.net), a free service that needs no key.
//! `Ok(None)` means it doesn't have the song, `Err` that it couldn't be reached.

use serde_json::Value;
use std::time::{Duration, Instant};

/// The whole lookup gives up after about this long.
const BUDGET: Duration = Duration::from_secs(12);
const STEP_MS: i32 = 5000;

/// Percent-encode a query value.
fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn url(path: &str, query: &[(&str, &str)]) -> String {
    let q: Vec<String> = query.iter().map(|(k, v)| format!("{k}={}", encode(v))).collect();
    format!("https://lrclib.net/api/{path}?{}", q.join("&"))
}

/// `Ok(None)` when the server answered without a result.
fn get(url: &str) -> Result<Option<Value>, String> {
    let r = crate::net::get(url, &[], STEP_MS)?;
    match r.status {
        200 => serde_json::from_slice(&r.body).map(Some).map_err(|e| e.to_string()),
        429 | 500.. => Err(format!("HTTP {}", r.status)),
        _ => Ok(None),
    }
}

fn synced(v: &Value) -> Option<String> {
    v["syncedLyrics"].as_str().filter(|s| !s.is_empty()).map(String::from)
}

/// "Song (Official Video) [HD] - Remastered 2011" -> "Song"
fn clean_title(t: &str) -> String {
    let mut out = String::new();
    let mut depth = 0;
    for c in t.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = (depth - 1).max(0),
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out.split(" - ").next().unwrap_or("").trim().to_string()
}

pub fn fetch(artist: &str, title: &str, album: &str, duration_s: u32) -> Result<Option<String>, String> {
    let started = Instant::now();
    // YouTube Music's auto-generated channels are called "Artist - Topic".
    let artist = artist.trim().trim_end_matches(" - Topic");

    let mut tries = Vec::new();
    // An exact match first, then a search with the title as it is and without "(Official Video)".
    if duration_s > 0 {
        let d = duration_s.to_string();
        tries.push(url("get-cached", &[("artist_name", artist), ("track_name", title), ("album_name", album), ("duration", &d)]));
    }
    tries.push(url("search", &[("track_name", title), ("artist_name", artist)]));
    let cleaned = clean_title(title);
    if !cleaned.is_empty() && cleaned != title {
        tries.push(url("search", &[("track_name", &cleaned), ("artist_name", artist)]));
    }

    let mut reached = false;
    let mut error = "timed out".to_string();
    for u in tries {
        if started.elapsed() > BUDGET {
            break;
        }
        match get(&u) {
            Ok(v) => {
                reached = true;
                let hit = v.and_then(|v| match v.as_array() {
                    Some(list) => list.iter().find_map(synced),
                    None => synced(&v),
                });
                if hit.is_some() {
                    return Ok(hit);
                }
            }
            Err(e) => error = e,
        }
    }
    if reached { Ok(None) } else { Err(error) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_titles() {
        assert_eq!(clean_title("Song (Official Video) [HD] - Remastered 2011"), "Song");
        assert_eq!(clean_title("Plain"), "Plain");
        assert_eq!(clean_title("(Intro)"), "");
    }

    #[test]
    fn encodes_queries() {
        assert_eq!(url("search", &[("track_name", "Déjà & Vu")]), "https://lrclib.net/api/search?track_name=D%C3%A9j%C3%A0%20%26%20Vu");
    }
}
