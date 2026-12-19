use crate::{
    jellyfin::{self, Error, Item, Result, Session},
    storage::Database,
};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Source {
    Jellyfin,
    Lrclib,
}
#[derive(Serialize, Deserialize)]
pub struct Line {
    pub text: String,
    pub ms: Option<u64>,
}
#[derive(Serialize, Deserialize)]
pub struct Sheet {
    pub source: Source,
    pub lines: Vec<Line>,
}
impl Sheet {
    pub fn at(&self, ms: u64) -> Option<usize> {
        self.lines
            .partition_point(|line| line.ms.is_some_and(|t| t <= ms))
            .checked_sub(1)
    }
}

fn timestamp(tag: &str) -> Option<u64> {
    let (minutes, rest) = tag.split_once(':')?;
    let (seconds, fraction) = rest.split_once('.').unwrap_or((rest, ""));
    let seconds = seconds.parse::<u64>().ok()?;
    if seconds >= 60 || fraction.len() > 3 || !fraction.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let millis = if fraction.is_empty() {
        0
    } else {
        fraction.parse::<u64>().ok()? * 10u64.pow(3 - fraction.len() as u32)
    };
    minutes
        .parse::<u64>()
        .ok()?
        .checked_mul(60000)?
        .checked_add(seconds * 1000 + millis)
}

pub fn parse_lrc(text: &str) -> Option<Sheet> {
    let mut offset = 0i64;
    let mut lines = Vec::new();
    for row in text.trim_start_matches('\u{feff}').lines() {
        let mut rest = row.trim();
        let mut times = Vec::new();
        while let Some((tag, tail)) = rest.strip_prefix('[').and_then(|v| v.split_once(']')) {
            if let Some(value) = tag.strip_prefix("offset:") {
                offset = value.trim().parse().unwrap_or(0);
            } else if let Some(stamp) = timestamp(tag) {
                times.push(stamp)
            } else if !times.is_empty() {
                break;
            }
            rest = tail.trim_start();
        }
        // Avoid unbounded expansion of repeated tags from untrusted responses.
        if times.len() > 64 || lines.len() + times.len() > 20_000 || rest.len() > 4096 {
            return None;
        }
        for t in times {
            lines.push(Line {
                text: rest.into(),
                ms: Some(t),
            });
        }
    }
    if !lines.iter().any(|l| !l.text.is_empty()) {
        return None;
    }
    for l in &mut lines {
        l.ms = l.ms.map(|n| n.saturating_add_signed(offset));
    }
    lines.sort_by_key(|l| l.ms);
    Some(Sheet {
        source: Source::Lrclib,
        lines,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ServerLine {
    text: String,
    start: Option<i64>,
}
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ServerLyrics {
    lyrics: Vec<ServerLine>,
}
fn from_server(bytes: &[u8]) -> Result<Option<Sheet>> {
    if bytes.is_empty() {
        return Ok(None);
    }
    let lyrics: ServerLyrics = serde_json::from_slice(bytes).map_err(|_| Error::Protocol)?;
    if !lyrics
        .lyrics
        .iter()
        .any(|line| !line.text.trim().is_empty())
    {
        return Ok(None);
    }
    let mut lines: Vec<_> = lyrics
        .lyrics
        .into_iter()
        .map(|l| Line {
            text: l.text,
            ms: l.start.map(|n| n.max(0) as u64 / 10000),
        })
        .collect();
    if lines.iter().all(|l| l.ms.is_some()) {
        lines.sort_by_key(|l| l.ms)
    } else {
        for line in &mut lines {
            line.ms = None;
        }
    }
    Ok(Some(Sheet {
        source: Source::Jellyfin,
        lines,
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Response {
    artist_name: String,
    track_name: String,
    album_name: Option<String>,
    duration: f64,
    synced_lyrics: Option<String>,
    plain_lyrics: Option<String>,
}
impl Response {
    fn matches(&self, artist: &str, title: &str, album: &str, duration: u64) -> bool {
        let same = |a: &str, b: &str| a.trim().to_lowercase() == b.trim().to_lowercase();
        same(&self.artist_name, artist)
            && same(&self.track_name, title)
            && (album.is_empty() || self.album_name.as_deref().is_some_and(|v| same(v, album)))
            && (self.duration - duration as f64).abs() <= 2.
    }
}

async fn fallback(item: &Item) -> Result<Option<Sheet>> {
    let Some(artist) = item.artist_items.first().map(|v| v.name.trim()) else {
        return Ok(None);
    };
    let title = item.name.trim();
    let album = item.album.as_deref().unwrap_or_default().trim();
    let duration = item.run_time_ticks.unwrap_or_default().max(0) as u64 / 10_000_000;
    if !(1..=3600).contains(&duration)
        || title.is_empty()
        || artist.is_empty()
        || [artist, title, album]
            .iter()
            .any(|s| s.contains("://") || s.len() > 512)
    {
        return Ok(None);
    }
    // No Jellyfin URL, credentials, default headers or test CA cross this boundary.
    let http = reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(8))
        .user_agent(concat!("JellyfinMusicClient/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|_| Error::Transport)?;
    let mut req = http.get("https://lrclib.net/api/get").query(&[
        ("artist_name", artist),
        ("track_name", title),
        ("duration", &duration.to_string()),
    ]);
    if !album.is_empty() {
        req = req.query(&[("album_name", album)])
    }
    let response = req.send().await.map_err(|_| Error::Transport)?;
    let data = match jellyfin::read(response, 1024 * 1024).await {
        Err(Error::Missing) => return Ok(None),
        other => other?,
    };
    let result: Response = serde_json::from_slice(&data).map_err(|_| Error::Protocol)?;
    if !result.matches(artist, title, album, duration) {
        return Ok(None);
    }
    if let Some(sheet) = result.synced_lyrics.as_deref().and_then(parse_lrc) {
        return Ok(Some(sheet));
    }
    Ok(result
        .plain_lyrics
        .filter(|v| !v.trim().is_empty())
        .map(|text| Sheet {
            source: Source::Lrclib,
            lines: text
                .lines()
                .map(|v| Line {
                    text: v.into(),
                    ms: None,
                })
                .collect(),
        }))
}

pub async fn load(db: &Database, session: &Session, key: u64) -> Result<Option<Sheet>> {
    if session.account().scope() != db.scope() {
        return Err(Error::Denied);
    }
    let Some(item) = db.track(key).await? else {
        return Err(Error::Missing);
    };
    let cached:Option<String>=db.call(move|db|{
        Ok(db.query_row("SELECT payload FROM lyrics WHERE track=? AND checked>unixepoch()-CASE source WHEN 'Jellyfin' THEN 86400 ELSE 3600 END",[key as i64],|r|r.get(0)).optional()?)
    }).await?;
    if let Some(payload) = cached {
        return serde_json::from_str(&payload).map_err(|_| Error::Storage);
    }
    let response = match session.lyrics(&item.id).await {
        Ok(data) => from_server(&data)?,
        Err(Error::Missing) => None,
        Err(e) => return Err(e),
    };
    let sheet = match response {
        Some(data) => Some(data),
        None => fallback(&item).await?,
    };
    let payload = serde_json::to_string(&sheet).map_err(|_| Error::Storage)?;
    let source = match sheet.as_ref().map(|s| s.source) {
        Some(Source::Jellyfin) => "Jellyfin",
        Some(Source::Lrclib) => "LRCLIB",
        None => "missing",
    };
    db.call(move |db| {
        db.execute(
            "INSERT OR REPLACE INTO lyrics(track,checked,source,payload)
            SELECT key,unixepoch(),?,? FROM tracks WHERE key=? AND title=? AND album=?",
            (
                source,
                payload,
                key as i64,
                item.name,
                item.album.unwrap_or_default(),
            ),
        )?;
        Ok(())
    })
    .await?;
    Ok(sheet)
}
#[cfg(test)]
mod tests;
