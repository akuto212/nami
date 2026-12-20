//! Jellyfin playback and original audio transport.

const APP_NAME: &str = "nami";
// Only for moving the pre-rename profile and its account-scoped credential.
const LEGACY_NAME: &str = "JellyfinMusicClient";

pub mod app;
pub mod artwork;
pub mod lyrics;
pub mod queue;
pub mod settings;
pub mod storage;
pub mod sync;

use std::{
    error::Error,
    io::{self, Read},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use reqwest::{
    Certificate, StatusCode, Url,
    blocking::{Client, RequestBuilder, Response},
    header::{self, HeaderValue},
    redirect::Policy,
};
use serde::Deserialize;

// Only fixed diagnostics cross the boundary. reqwest errors may contain a URL.
type Result<T> = std::result::Result<T, &'static str>;
const EXPIRED: &str = "session expired or invalid";

pub struct Server {
    base: Url,
    client: Client,
    auth: HeaderValue,
    expired: std::sync::Arc<AtomicBool>,
}

fn valid_id(id: &str) -> bool {
    matches!(id.len(), 32 | 36)
        && id.bytes().enumerate().all(|(i, b)| {
            if id.len() == 36 && matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

pub mod jellyfin;
fn checked_base(base: &str) -> Result<Url> {
    let base = Url::parse(base).map_err(|_| "invalid server address")?;
    if base.scheme() != "https"
        || base.host().is_none()
        || !base.username().is_empty()
        || base.password().is_some()
        || base.query().is_some()
        || base.fragment().is_some()
    {
        return Err("expected HTTPS base path without credentials, query or fragment");
    }
    Ok(base)
}

impl Server {
    pub fn expired(&self) -> bool {
        self.expired.load(Ordering::Acquire)
    }
    pub fn new(base: &str, token: &str, ca_pem: Option<&[u8]>) -> Result<Self> {
        let base = checked_base(base)?;
        if token.is_empty()
            || !token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
        {
            return Err("invalid session token");
        }
        let mut auth = HeaderValue::from_str(&format!("MediaBrowser Token=\"{token}\""))
            .map_err(|_| "invalid session token")?;
        auth.set_sensitive(true);
        let mut builder = Client::builder()
            .https_only(true)
            .redirect(Policy::none())
            .connect_timeout(Duration::from_secs(3));
        if let Some(pem) = ca_pem {
            let root = Certificate::from_pem(pem).map_err(|_| "invalid test root")?;
            builder = builder.add_root_certificate(root);
        }
        let client = builder.build().map_err(|_| "cannot initialize HTTPS")?;
        Ok(Self {
            base,
            client,
            auth,
            expired: Default::default(),
        })
    }

    fn endpoint(&self, segments: &[&str]) -> Result<Url> {
        let mut url = self.base.clone();
        url.path_segments_mut()
            .map_err(|_| "invalid base path")?
            .pop_if_empty()
            .extend(segments);
        Ok(url)
    }

    fn stream_url(&self, item: &str, source: &str) -> Result<Url> {
        let mut url = self.endpoint(&["Audio", item, "stream"])?;
        url.query_pairs_mut()
            .append_pair("static", "true")
            .append_pair("mediaSourceId", source);
        Ok(url)
    }

    fn request(&self, url: Url) -> RequestBuilder {
        self.client
            .get(url)
            // Set the deadline on the request itself to bound the complete
            // response, including a server trickling bytes between reads.
            .timeout(Duration::from_secs(5))
            .header(header::AUTHORIZATION, self.auth.clone())
    }

    fn send(&self, request: RequestBuilder) -> Result<Response> {
        // A 401 invalidates the session for every open stream, including
        // the next file that mpv may try to prefetch after a failed read.
        if self.expired.load(Ordering::Acquire) {
            return Err(EXPIRED);
        }
        let response = request.send().map_err(|e| {
            if transport_interrupted(&e) {
                INTERRUPTED
            } else {
                "HTTPS connection failed (check network and TLS)"
            }
        })?;
        match response.status().as_u16() {
            401 => {
                self.expired.store(true, Ordering::Release);
                Err(EXPIRED)
            }
            403 => Err("access denied"),
            300..=399 => Err("redirect refused"),
            502..=504 => Err(INTERRUPTED),
            200 | 206 => Ok(response),
            _ => Err("unexpected server status"),
        }
    }

    /// Resolve only the test items before the audio loop starts.
    pub fn original(&self, item: &str, choice: Option<&str>) -> Result<Original> {
        if !valid_id(item) {
            return Err("expected a Jellyfin item GUID");
        }
        let response =
            self.send(self.request(self.endpoint(&["Items", item, "PlaybackInfo"])?))?;
        if response.status() != StatusCode::OK {
            return Err("expected PlaybackInfo");
        }
        let info: PlaybackInfo = serde_json::from_reader(response.take(1024 * 1024))
            .map_err(|_| "invalid or incomplete PlaybackInfo")?;
        let session = info.play_session_id.clone();
        let source = info.select(choice)?;
        let url = self.stream_url(item, &source.id)?;
        Ok(Original {
            owner: self.expired.clone(),
            source,
            url,
            session,
            item: item.to_owned(),
        })
    }

    /// Read one bounded, validated range. Called by the demuxer, never by the
    /// thread owning the mpv context. A partial response is never published.
    pub fn read_range(&self, file: &Original, offset: u64, buf: &mut [u8]) -> Result<usize> {
        if !std::sync::Arc::ptr_eq(&self.expired, &file.owner)
            || self.base.origin() != file.url.origin()
            || offset > file.size()
        {
            return Err("invalid source or offset");
        }
        let len = (file.size() - offset).min(buf.len() as u64);
        if len == 0 {
            return Ok(0);
        }
        let end = offset + len - 1;
        let mut response = self.send(
            self.request(file.url.clone())
                .header(header::ACCEPT_ENCODING, "identity")
                .header(header::RANGE, format!("bytes={offset}-{end}")),
        )?;
        if response.status() != StatusCode::PARTIAL_CONTENT
            || response.content_length() != Some(len)
            || response.headers().contains_key(header::CONTENT_ENCODING)
        {
            return Err("expected unencoded HTTP 206 with exact length");
        }
        let range = response
            .headers()
            .get(header::CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            .ok_or("missing Content-Range")?;
        check_range(range, offset, end, file.size())?;
        response
            .read_exact(&mut buf[..len as usize])
            .map_err(|_| INTERRUPTED)?;
        if self.expired.load(Ordering::Acquire) {
            return Err(EXPIRED);
        }
        Ok(len as usize)
    }
}

pub const INTERRUPTED: &str = "stream interrupted";

fn transport_interrupted(error: &reqwest::Error) -> bool {
    // A reused connection can disappear before the next response's headers.
    // Do not classify a failed certificate validation as transient.
    if error.is_timeout() || (error.is_request() && !error.is_connect()) {
        return true;
    }
    let mut cause = error.source();
    while let Some(e) = cause {
        if let Some(io) = e.downcast_ref::<io::Error>() {
            return matches!(
                io.kind(),
                io::ErrorKind::ConnectionAborted
                    | io::ErrorKind::ConnectionReset
                    | io::ErrorKind::ConnectionRefused
                    | io::ErrorKind::NetworkUnreachable
                    | io::ErrorKind::HostUnreachable
            );
        }
        cause = e.source();
    }
    false
}

fn check_range(value: &str, start: u64, end: u64, size: u64) -> Result<()> {
    if value != format!("bytes {start}-{end}/{size}") {
        return Err("Content-Range does not match the selected source");
    }
    Ok(())
}

pub struct Original {
    owner: std::sync::Arc<AtomicBool>,
    source: Source,
    url: Url,
    item: String,
    session: Option<String>,
}

impl Original {
    pub fn size(&self) -> u64 {
        self.source.size
    }

    pub fn container(&self) -> Option<&str> {
        self.source.container.as_deref()
    }

    pub fn audio(&self) -> &Audio {
        self.source
            .audio()
            .expect("checked in PlaybackInfo::select")
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct PlaybackInfo {
    play_session_id: Option<String>,
    error_code: Option<String>,
    media_sources: Vec<Source>,
}

impl PlaybackInfo {
    fn select(self, choice: Option<&str>) -> Result<Source> {
        if self.error_code.is_some() {
            return Err("server refused playback");
        }
        let mut matches = self
            .media_sources
            .into_iter()
            .filter(|s| choice.is_none_or(|id| id == s.id));
        let source = matches.next().ok_or("source unavailable")?;
        if matches.next().is_some() {
            return Err("ambiguous sources, specify itemId:mediaSourceId");
        }
        if source.id.is_empty()
            || source.protocol != "File"
            || source.is_infinite_stream
            || source.is_remote
            || source.requires_opening
            || !source.supports_direct_play
            || !(1..=i64::MAX as u64).contains(&source.size)
            || source.audio().is_none()
        {
            return Err("expected a finite, direct-playable audio file with known size");
        }
        Ok(source)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Source {
    id: String,
    container: Option<String>,
    protocol: String,
    size: u64,
    supports_direct_play: bool,
    is_infinite_stream: bool,
    #[serde(default)]
    is_remote: bool,
    #[serde(default)]
    requires_opening: bool,
    media_streams: Vec<Audio>,
}

impl Source {
    fn audio(&self) -> Option<&Audio> {
        self.media_streams
            .iter()
            .find(|stream| stream.kind == "Audio")
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Audio {
    #[serde(rename = "Type")]
    kind: String,
    pub codec: Option<String>,
    pub bit_depth: Option<u32>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u32>,
    pub bit_rate: Option<u64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    const ITEM: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn static_request_preserves_prefix_and_keeps_secret_out_of_url() {
        let server = Server::new(
            "https://example.invalid:8443/music%20server/jellyfin/",
            "testonly",
            None,
        )
        .unwrap();
        let url = server.stream_url(ITEM, "Case+X&other=1").unwrap();
        assert_eq!(
            url.as_str(),
            "https://example.invalid:8443/music%20server/jellyfin/Audio/0123456789abcdef0123456789abcdef/stream?static=true&mediaSourceId=Case%2BX%26other%3D1"
        );
        let request = server.request(url).build().unwrap();
        assert_eq!(request.timeout(), Some(&Duration::from_secs(5)));
        assert!(request.headers()[header::AUTHORIZATION].is_sensitive());
        assert!(!format!("{request:?}").contains("testonly"));
    }

    #[test]
    fn reject_unsafe_configuration() {
        for base in [
            "file:///tmp",
            "http://example.invalid",
            "https://u:p@example.invalid",
            "https://example.invalid/?x",
            "https://example.invalid/#x",
        ] {
            assert!(Server::new(base, "testonly", None).is_err());
        }
        for token in ["", "one\r\ntwo", "bad\"value", "bad,header"] {
            assert!(Server::new("https://example.invalid", token, None).is_err());
        }
        for id in ["", "../other", "x?static=false", "not-a-guid"] {
            assert!(!valid_id(id));
        }
        assert!(valid_id(ITEM));
        assert!(valid_id("01234567-89ab-cdef-0123-456789abcdef"));
    }

    #[test]
    fn reject_wrong_range_or_another_source_size() {
        assert!(check_range("bytes 5-9/10", 5, 9, 10).is_ok());
        for value in [
            "bytes 0-4/10",
            "bytes 5-9/*",
            "bytes 5-9/11",
            "bytes 5-10/10",
            "bytes 5-8/10",
            "items 5-9/10",
        ] {
            assert!(check_range(value, 5, 9, 10).is_err());
        }
    }

    #[test]
    fn require_an_unambiguous_original_audio_source() {
        let source = r#"{"Id":"Orig","Protocol":"File","Size":1024,"SupportsDirectPlay":true,"IsInfiniteStream":false,"MediaStreams":[{"Type":"Audio","Codec":"flac","BitDepth":24,"SampleRate":96000}]}"#;
        let select = |json: &str, choice| {
            let info: PlaybackInfo =
                serde_json::from_str(&format!(r#"{{"MediaSources":[{json}]}}"#)).unwrap();
            info.select(choice)
        };
        assert_eq!(
            select(source, None).unwrap().audio().unwrap().sample_rate,
            Some(96000)
        );
        let two = format!("{source},{}", source.replace("Orig", "Second"));
        assert!(select(&two, None).is_err());
        assert_eq!(select(&two, Some("Second")).unwrap().id, "Second");
        assert!(select(source, Some("orig")).is_err());
        for invalid in [
            source.replace("File", "Http"),
            source.replace("false", "true"),
            source.replace("true", "false"),
            source.replace("Audio", "Video"),
            source.replace("1024", "0"),
            source.replace("\"Id\":", "\"IsRemote\":true,\"Id\":"),
            source.replace("\"Id\":", "\"RequiresOpening\":true,\"Id\":"),
        ] {
            assert!(select(&invalid, None).is_err());
        }
        let failed: PlaybackInfo = serde_json::from_str(&format!(
            r#"{{"ErrorCode":"NotAllowed","MediaSources":[{source}]}}"#
        ))
        .unwrap();
        assert!(failed.select(None).is_err());
    }
}
