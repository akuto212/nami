//! Account-scoped Jellyfin control plane. Transport errors never contain URLs.
use crate::{checked_base, valid_id};
use reqwest::{
    Certificate, Method, Url,
    header::{AUTHORIZATION, HeaderValue},
    redirect::Policy,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Address,
    Credentials,
    Expired,
    Denied,
    Missing,
    Transport,
    Protocol,
    Unavailable,
    Vault,
    Storage,
    Cancelled,
}
pub type Result<T> = std::result::Result<T, Error>;
pub fn new_id() -> Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::getrandom(&mut bytes).map_err(|_| Error::Storage)?;
    Ok(format!("{:032x}", u128::from_be_bytes(bytes)))
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Account {
    base: String,
    server: String,
    user: String,
    device: String,
}
impl Account {
    pub fn scope(&self) -> String {
        format!(
            "{:x}",
            Sha256::digest(format!(
                "{}\n{}\n{}\n{}",
                self.base, self.server, self.user, self.device
            ))
        )
    }
    pub fn user(&self) -> &str {
        &self.user
    }
    pub fn base(&self) -> &str {
        &self.base
    }

    #[cfg(windows)]
    async fn vault(&self, op: Vault) -> Result<String> {
        use keyring_core::{CredentialStore, Entry};
        let scope = self.scope();
        tokio::task::spawn_blocking(move || {
            let store: Arc<CredentialStore> =
                windows_native_keyring_store::Store::new().map_err(|_| Error::Vault)?;
            let scoped = |name: &str| {
                Entry::new_in_store_with_modifiers(
                    &store,
                    name,
                    &scope,
                    &[("persistence", "Local")].into(),
                )
                .map_err(|_| Error::Vault)
            };
            let entry = scoped(crate::APP_NAME)?;
            match op {
                Vault::Read => match entry.get_password() {
                    Err(keyring_core::Error::NoEntry) => {
                        let previous = scoped(crate::LEGACY_NAME)?;
                        let token = previous.get_password().map_err(|_| Error::Vault)?;
                        entry.set_password(&token).map_err(|_| Error::Vault)?;
                        previous.delete_credential().map_err(|_| Error::Vault)?;
                        Ok(token)
                    }
                    result => result,
                },
                Vault::Write(secret) => entry.set_password(&secret).map(|_| String::new()),
                Vault::Delete => match entry.delete_credential() {
                    Err(keyring_core::Error::NoEntry) | Ok(()) => Ok(String::new()),
                    Err(e) => Err(e),
                },
            }
            .map_err(|_| Error::Vault)
        })
        .await
        .map_err(|_| Error::Vault)?
    }
}

enum Vault {
    Read,
    Write(String),
    Delete,
}

#[derive(Clone)]
pub struct Client {
    test_root: Option<Arc<[u8]>>,
    http: reqwest::Client,
    base: Url,
    device: String,
}
#[derive(Clone)]
pub struct Session {
    client: Client,
    account: Account,
    token: Arc<str>,
    expired: Arc<AtomicBool>,
    playback: Arc<tokio::sync::Mutex<PlaybackWrites>>,
}

#[derive(Default)]
struct PlaybackWrites {
    current: Option<String>,
    favorite: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Login {
    user: Identity,
    server_id: String,
    access_token: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Identity {
    id: String,
}

#[derive(Deserialize, Clone)]
#[serde(rename_all = "PascalCase")]
pub struct Library {
    pub id: String,
    pub name: String,
    collection_type: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Views {
    items: Vec<Library>,
}

fn parse<T: DeserializeOwned>(data: &[u8]) -> Result<T> {
    serde_json::from_slice(data).map_err(|_| Error::Protocol)
}

impl Client {
    pub fn new(base: &str, device: &str, test_root: Option<&[u8]>) -> Result<Self> {
        let mut base = checked_base(base).map_err(|_| Error::Address)?;
        base.path_segments_mut()
            .map_err(|_| Error::Address)?
            .pop_if_empty();
        if !valid_id(device) {
            return Err(Error::Credentials);
        }
        let mut builder = reqwest::Client::builder()
            .https_only(true)
            .redirect(Policy::none())
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(12))
            .connect_timeout(Duration::from_secs(4));
        if let Some(pem) = test_root {
            builder = builder
                .add_root_certificate(Certificate::from_pem(pem).map_err(|_| Error::Address)?);
        }
        Ok(Self {
            test_root: test_root.map(Arc::from),
            http: builder.build().map_err(|_| Error::Transport)?,
            base,
            device: device.into(),
        })
    }
    fn request(
        &self,
        verb: Method,
        path: &[&str],
        secret: Option<&str>,
    ) -> Result<reqwest::RequestBuilder> {
        let mut url = self.base.clone();
        url.path_segments_mut()
            .map_err(|_| Error::Address)?
            .pop_if_empty()
            .extend(path);
        let mut auth = format!(
            r#"MediaBrowser Client="{}", Device="Windows", DeviceId="{}", Version="{}""#,
            crate::APP_NAME,
            self.device,
            env!("CARGO_PKG_VERSION")
        );
        if let Some(token) = secret {
            if token.is_empty()
                || !token
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.~".contains(&b))
            {
                return Err(Error::Credentials);
            }
            auth.push_str(&format!(r#", Token="{token}""#));
        }
        let mut value = HeaderValue::from_str(&auth).map_err(|_| Error::Credentials)?;
        value.set_sensitive(true);
        Ok(self.http.request(verb, url).header(AUTHORIZATION, value))
    }
    pub async fn login(&self, user: &str, password: &str) -> Result<Session> {
        let req = self.request(Method::POST, &["Users", "AuthenticateByName"], None)?;
        let data = req
            .header("content-type", "application/json")
            .body(json!({"Username":user,"Pw":password}).to_string())
            .send()
            .await
            .map_err(|_| Error::Transport)?;
        let login: Login = parse(&read(data, 1024 * 1024).await.map_err(|e| {
            if e == Error::Expired {
                Error::Credentials
            } else {
                e
            }
        })?)?;
        if !valid_id(&login.user.id) || !valid_id(&login.server_id) {
            return Err(Error::Protocol);
        }
        let account = Account {
            base: self.base.to_string(),
            server: login.server_id,
            user: login.user.id,
            device: self.device.clone(),
        };
        self.session(account, login.access_token)
    }
    fn session(&self, account: Account, secret: String) -> Result<Session> {
        let _ = self.request(Method::GET, &["Users", "Me"], Some(&secret))?;
        Ok(Session {
            client: self.clone(),
            account,
            token: secret.into(),
            expired: Arc::default(),
            playback: Arc::default(),
        })
    }
    pub async fn restore(&self, account: Account) -> Result<Session> {
        if self.device != account.device || self.base.as_str() != account.base {
            return Err(Error::Credentials);
        }
        let token = account.vault(Vault::Read).await?;
        self.session(account, token)
    }
}

pub(crate) async fn read(mut response: reqwest::Response, limit: usize) -> Result<Vec<u8>> {
    match response.status().as_u16() {
        200 | 201 | 204 => {}
        401 => return Err(Error::Expired),
        403 => return Err(Error::Denied),
        404 => return Err(Error::Missing),
        502..=504 => return Err(Error::Unavailable),
        _ => return Err(Error::Protocol),
    }
    if response
        .content_length()
        .is_some_and(|len| len > limit as u64)
    {
        return Err(Error::Protocol);
    }
    let mut data = Vec::new();
    while let Some(bytes) = response.chunk().await.map_err(|_| Error::Transport)? {
        if data.len() + bytes.len() > limit {
            return Err(Error::Protocol);
        }
        data.extend_from_slice(&bytes);
    }
    Ok(data)
}

impl Session {
    pub(crate) async fn primary(&self, item: &str, tag: &str, size: u32) -> Result<Vec<u8>> {
        let px = size.to_string();
        self.call(
            Method::GET,
            &["Items", guid(item)?, "Images", "Primary"],
            &[
                ("tag", tag),
                ("maxWidth", &px),
                ("maxHeight", &px),
                ("format", "Jpg"),
            ],
            None,
            8 * 1024 * 1024,
        )
        .await
    }
    pub(crate) async fn lyrics(&self, item: &str) -> Result<Vec<u8>> {
        self.call(
            Method::GET,
            &["Audio", guid(item)?, "Lyrics"],
            &[],
            None,
            1024 * 1024,
        )
        .await
    }
    pub fn account(&self) -> &Account {
        &self.account
    }
    pub async fn save(&self) -> Result<()> {
        if self.expired.load(Ordering::Acquire) {
            return Err(Error::Expired);
        }
        self.account
            .vault(Vault::Write(self.token.to_string()))
            .await?;
        Ok(())
    }
    pub async fn logout(&self) -> Result<()> {
        let already = self.expired.swap(true, Ordering::AcqRel);
        let deleted = self.account.vault(Vault::Delete).await;
        if !already {
            let request =
                self.client
                    .request(Method::POST, &["Sessions", "Logout"], Some(&self.token))?;
            let result = request.timeout(Duration::from_secs(3)).send().await;
            deleted?;
            match read(result.map_err(|_| Error::Transport)?, 65536).await {
                Ok(_) | Err(Error::Expired) => {}
                Err(e) => return Err(e),
            }
        } else {
            deleted?;
        }
        Ok(())
    }
    async fn call(
        &self,
        verb: Method,
        path: &[&str],
        query: &[(&str, &str)],
        body: Option<Value>,
        limit: usize,
    ) -> Result<Vec<u8>> {
        let attempts = if verb == Method::GET { 3 } else { 1 };
        for n in 0..attempts {
            if self.expired.load(Ordering::Acquire) {
                return Err(Error::Expired);
            }
            let mut req = self.client.request(verb.clone(), path, Some(&self.token))?;
            if !query.is_empty() {
                req = req.query(query)
            }
            if let Some(value) = &body {
                req = req
                    .header("content-type", "application/json")
                    .body(value.to_string())
            }
            let result = match req.send().await {
                Ok(response) => read(response, limit).await,
                Err(_) => Err(Error::Transport),
            };
            if result == Err(Error::Expired) {
                self.expired.store(true, Ordering::Release)
            }
            if self.expired.load(Ordering::Acquire) {
                return Err(Error::Expired);
            }
            if matches!(result, Err(Error::Transport | Error::Unavailable)) && n + 1 < attempts {
                tokio::time::sleep(Duration::from_millis(250 << n)).await;
                continue;
            }
            return result;
        }
        Err(Error::Unavailable)
    }
    async fn get<T: DeserializeOwned>(&self, path: &[&str], query: &[(&str, &str)]) -> Result<T> {
        parse(
            &self
                .call(Method::GET, path, query, None, 4 * 1024 * 1024)
                .await?,
        )
    }
    pub async fn libraries(&self) -> Result<Vec<Library>> {
        let views: Views = self
            .get(&["UserViews"], &[("userId", self.account.user())])
            .await?;
        Ok(views
            .items
            .into_iter()
            .filter(|v| valid_id(&v.id) && v.collection_type.as_deref() == Some("music"))
            .collect())
    }
}

#[derive(Deserialize, Clone)]
#[serde(rename_all = "PascalCase")]
pub struct Page {
    pub items: Vec<Item>,
    pub total_record_count: usize,
    pub start_index: usize,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "PascalCase")]
pub struct Artist {
    pub id: String,
    pub name: String,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "PascalCase")]
pub struct UserData {
    pub is_favorite: bool,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "PascalCase")]
pub struct Item {
    pub id: String,
    pub name: String,
    #[serde(rename = "Type")]
    pub kind: String,
    pub album: Option<String>,
    pub album_id: Option<String>,
    pub run_time_ticks: Option<i64>,
    pub production_year: Option<i32>,
    pub index_number: Option<u32>,
    pub parent_index_number: Option<u32>,
    #[serde(default)]
    pub artist_items: Vec<Artist>,
    #[serde(default)]
    pub album_artists: Vec<Artist>,
    pub playlist_item_id: Option<String>,
    pub user_data: Option<UserData>,
    #[serde(default)]
    pub image_tags: std::collections::BTreeMap<String, String>,
    pub album_primary_image_tag: Option<String>,
}
impl Item {
    pub fn favorite(&self) -> bool {
        self.user_data.as_ref().is_some_and(|u| u.is_favorite)
    }
}

pub struct Playlist {
    id: String,
    scope: String,
    pub title: String,
    created: Option<tokio::time::Instant>,
}
impl Playlist {
    pub fn id(&self) -> &str {
        &self.id
    }
}

fn guid(value: &str) -> Result<&str> {
    valid_id(value).then_some(value).ok_or(Error::Protocol)
}

impl Session {
    pub async fn tracks(&self, library: &str, offset: usize, limit: usize) -> Result<Page> {
        if !(1..=250).contains(&limit) {
            return Err(Error::Protocol);
        }
        let page: Page = self
            .get(
                &["Items"],
                &[
                    ("parentId", guid(library)?),
                    ("userId", self.account.user()),
                    ("includeItemTypes", "Audio"),
                    ("startIndex", &offset.to_string()),
                    ("limit", &limit.to_string()),
                    ("recursive", "true"),
                    ("enableUserData", "true"),
                    ("enableTotalRecordCount", "true"),
                    ("sortBy", "SortName,Id"),
                    ("sortOrder", "Ascending"),
                    ("fields", "DateCreated,SortName"),
                ],
            )
            .await?;
        if page.items.len() > limit
            || page.start_index != offset
            || page
                .items
                .iter()
                .any(|i| i.kind != "Audio" || !valid_id(&i.id) || i.user_data.is_none())
        {
            return Err(Error::Protocol);
        }
        Ok(page)
    }
    /// Fetch user state and image tags for the visible album/artist IDs in one request.
    pub async fn details(&self, ids: &[String]) -> Result<Vec<Item>> {
        if ids.is_empty() || ids.len() > 100 || ids.iter().any(|id| !valid_id(id)) {
            return Err(Error::Protocol);
        }
        let page: Page = self
            .get(
                &["Items"],
                &[
                    ("userId", self.account.user()),
                    ("ids", &ids.join(",")),
                    ("enableImages", "true"),
                    ("enableUserData", "true"),
                    ("limit", &ids.len().to_string()),
                ],
            )
            .await?;
        if page.items.len() > ids.len() || page.items.iter().any(|i| !ids.contains(&i.id)) {
            return Err(Error::Protocol);
        }
        Ok(page.items)
    }
    pub async fn favorite(&self, item: &str, on: bool) -> Result<()> {
        let mut writes = self.playback.lock().await;
        self.set_favorite(item, on).await?;
        if writes.current.as_deref() == Some(item) {
            writes.favorite = Some(on);
        }
        Ok(())
    }
    async fn read_favorite(&self, id: &str) -> Result<bool> {
        let dto: Item = self
            .get(&["Items", guid(id)?], &[("userId", self.account.user())])
            .await?;
        if dto.id != id || dto.kind != "Audio" {
            return Err(Error::Protocol);
        }
        Ok(dto.user_data.ok_or(Error::Protocol)?.is_favorite)
    }
    async fn set_favorite(&self, item: &str, on: bool) -> Result<()> {
        let data = self
            .call(
                if on { Method::POST } else { Method::DELETE },
                &["UserFavoriteItems", guid(item)?],
                &[("userId", self.account.user())],
                None,
                64 * 1024,
            )
            .await?;
        if parse::<UserData>(&data)?.is_favorite != on {
            return Err(Error::Protocol);
        }
        Ok(())
    }
    pub async fn playlists(&self, offset: usize) -> Result<(Vec<Playlist>, usize)> {
        let page: Page = self
            .get(
                &["Items"],
                &[
                    ("userId", self.account.user()),
                    ("recursive", "true"),
                    ("includeItemTypes", "Playlist"),
                    ("startIndex", &offset.to_string()),
                    ("limit", "100"),
                ],
            )
            .await?;
        if page.start_index != offset {
            return Err(Error::Protocol);
        }
        let mut playlists = Vec::new();
        for item in page.items {
            if item.kind != "Playlist" {
                return Err(Error::Protocol);
            }
            playlists.push(Playlist {
                created: None,
                id: guid(&item.id)?.into(),
                scope: self.account.scope(),
                title: item.name,
            });
        }
        Ok((playlists, page.total_record_count))
    }
    pub async fn playlist_details(&self, id: &str) -> Result<Playlist> {
        let item: Item = self
            .get(&["Items", guid(id)?], &[("userId", self.account.user())])
            .await?;
        if item.kind != "Playlist" || item.id != id {
            return Err(Error::Denied);
        }
        Ok(Playlist {
            created: None,
            id: item.id,
            scope: self.account.scope(),
            title: item.name,
        })
    }
    pub async fn create_playlist(&self, title: &str, first: &str) -> Result<Playlist> {
        let body = json!({"Name":title,"Ids":[guid(first)?],"UserId":self.account.user(),"MediaType":"Audio","IsPublic":false});
        let data = self
            .call(Method::POST, &["Playlists"], &[], Some(body), 65536)
            .await?;
        let result: Identity = parse(&data)?;
        Ok(Playlist {
            created: Some(tokio::time::Instant::now()),
            id: guid(&result.id)?.into(),
            scope: self.account.scope(),
            title: title.to_owned(),
        })
    }
    fn playlist<'a>(&self, p: &'a Playlist) -> Result<&'a str> {
        if self.account.scope() != p.scope {
            return Err(Error::Denied);
        }
        Ok(&p.id)
    }
    pub async fn entries(&self, p: &Playlist, offset: usize) -> Result<Page> {
        self.get(
            &["Playlists", self.playlist(p)?, "Items"],
            &[
                ("userId", self.account.user()),
                ("startIndex", &offset.to_string()),
                ("limit", "100"),
                ("enableUserData", "true"),
            ],
        )
        .await
    }
    pub async fn rename_playlist(&self, p: &Playlist, title: &str) -> Result<()> {
        let id = self.playlist(p)?;
        // Jellyfin 12.4 queues a metadata refresh when creating the first
        // entry. It can overwrite a rename that immediately follows creation.
        if let Some(created) = p.created {
            tokio::time::sleep_until(created + Duration::from_secs(1)).await;
        }
        self.call(
            Method::POST,
            &["Playlists", id],
            &[],
            Some(json!({"Name":title})),
            65536,
        )
        .await?;
        let actual: Item = self
            .get(&["Items", id], &[("userId", self.account.user())])
            .await?;
        if actual.name != title || actual.kind != "Playlist" {
            return Err(Error::Protocol);
        }
        Ok(())
    }
    pub async fn delete_playlist(&self, p: &Playlist) -> Result<()> {
        self.call(
            Method::DELETE,
            &["Items", self.playlist(p)?],
            &[],
            None,
            65536,
        )
        .await?;
        Ok(())
    }
    pub async fn add_to_playlist(&self, p: &Playlist, id: &str) -> Result<()> {
        self.call(
            Method::POST,
            &["Playlists", self.playlist(p)?, "Items"],
            &[("userId", self.account.user()), ("ids", guid(id)?)],
            None,
            65536,
        )
        .await?;
        Ok(())
    }
    pub async fn move_entry(&self, p: &Playlist, entry: &str, index: usize) -> Result<()> {
        self.call(
            Method::POST,
            &[
                "Playlists",
                self.playlist(p)?,
                "Items",
                guid(entry)?,
                "Move",
                &index.to_string(),
            ],
            &[],
            None,
            65536,
        )
        .await?;
        Ok(())
    }
    pub async fn remove_entry(&self, p: &Playlist, entry: &str) -> Result<()> {
        self.call(
            Method::DELETE,
            &["Playlists", self.playlist(p)?, "Items"],
            &[("entryIds", guid(entry)?)],
            None,
            65536,
        )
        .await?;
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub enum Report {
    Playing,
    Progress {
        paused: bool,
        muted: bool,
        volume: u8,
    },
    Stopped {
        failed: bool,
    },
}

impl Session {
    /// Construct and drop this blocking reader on the audio/network side.
    pub fn reader(&self) -> Result<crate::Server> {
        if self.expired.load(Ordering::Acquire) {
            return Err(Error::Expired);
        }
        let mut reader = crate::Server::new(
            self.account.base(),
            &self.token,
            self.client.test_root.as_deref(),
        )
        .map_err(|_| Error::Transport)?;
        reader.expired = self.expired.clone();
        Ok(reader)
    }
    pub async fn report(
        &self,
        source: &crate::Original,
        seconds: f64,
        report: Report,
    ) -> Result<()> {
        if !seconds.is_finite()
            || !(0.0..=i64::MAX as f64 / 1e7).contains(&seconds)
            || source.url.origin() != self.client.base.origin()
            || !Arc::ptr_eq(&source.owner, &self.expired)
        {
            return Err(Error::Protocol);
        }
        // Jellyfin 12.4 reuses FullNowPlayingItem, including its initial
        // UserData. A progress/stop report can undo a later favorite change.
        // Serialize the two mutations and stop protecting the local edit as
        // soon as another client has changed it before a report.
        let mut writes = self.playback.lock().await;
        if matches!(report, Report::Playing) {
            writes.current = Some(source.item.clone());
            writes.favorite = None;
        }
        let desired = writes
            .favorite
            .filter(|_| writes.current.as_ref() == Some(&source.item));
        let preserve = if let Some(value) = desired {
            match self.read_favorite(&source.item).await {
                Ok(actual) if actual == value => Some(value),
                Ok(_) => {
                    writes.favorite = None;
                    None
                }
                Err(Error::Expired) => return Err(Error::Expired),
                Err(_) => None,
            }
        } else {
            None
        };
        let mut body = json!({"ItemId":source.item,"MediaSourceId":source.source.id,
            "PlaySessionId":source.session,"PositionTicks":(seconds*1e7).round() as i64});
        let mut path = vec!["Sessions", "Playing"];
        match report {
            Report::Stopped { failed } => {
                path.push("Stopped");
                body["Failed"] = json!(failed);
            }
            other => {
                body["CanSeek"] = json!(true);
                body["PlayMethod"] = json!("DirectPlay");
                if let Report::Progress {
                    paused,
                    muted,
                    volume,
                } = other
                {
                    if volume > 100 {
                        return Err(Error::Protocol);
                    }
                    path.push("Progress");
                    body["IsPaused"] = json!(paused);
                    body["IsMuted"] = json!(muted);
                    body["VolumeLevel"] = json!(volume);
                }
            }
        }
        let result = tokio::time::timeout(
            Duration::from_secs(3),
            self.call(Method::POST, &path, &[], Some(body), 65536),
        )
        .await
        .map_err(|_| Error::Transport)?;
        if matches!(report, Report::Stopped { .. }) {
            *writes = PlaybackWrites::default();
        }
        result?;
        if let Some(value) = preserve
            && self.read_favorite(&source.item).await? != value
        {
            self.set_favorite(&source.item, value).await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn separate_scope_for_every_server_user_path_and_device() {
        let account = Account {
            base: "https://example.invalid/jf".into(),
            user: "1".repeat(32),
            server: "a".repeat(32),
            device: "b".repeat(32),
        };
        let other = account.clone();
        let scopes = [
            account.clone(),
            Account {
                base: "https://example.invalid/j".into(),
                ..other.clone()
            },
            Account {
                server: "f".repeat(32),
                ..other.clone()
            },
            Account {
                user: "c".repeat(32),
                ..other.clone()
            },
            Account {
                device: "e".repeat(32),
                ..other
            },
        ];
        let keys: std::collections::HashSet<_> = scopes.iter().map(Account::scope).collect();
        assert_eq!(keys.len(), scopes.len());
        let client = Client::new(account.base(), &account.device, None).unwrap();
        let request = client
            .request(Method::GET, &["UserViews"], Some("mocksecret"))
            .unwrap()
            .build()
            .unwrap();
        assert_eq!(request.url().path(), "/jf/UserViews");
        assert!(request.headers()[AUTHORIZATION].is_sensitive());
        assert!(
            request.headers()[AUTHORIZATION]
                .as_bytes()
                .starts_with(b"MediaBrowser Client=\"nami\",")
        );
        assert!(!format!("{request:?}").contains("mocksecret"));
    }
}
