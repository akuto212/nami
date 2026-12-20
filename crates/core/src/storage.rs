//! Account-local SQLite connection, owned by a single blocking worker.
pub mod browse;
use crate::jellyfin::{Account, Error, Item, Result};
use rusqlite::{Connection, OptionalExtension, params};
use std::{path::PathBuf, thread, time::Duration};
use tokio::sync::{mpsc, oneshot};

impl From<rusqlite::Error> for Error {
    fn from(_: rusqlite::Error) -> Self {
        Error::Storage
    }
}

fn migrate(db: &Connection) -> Result<()> {
    db.busy_timeout(Duration::from_secs(3))?;
    db.execute_batch(
        "PRAGMA foreign_keys=ON; PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;",
    )?;
    let version: i64 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    db.create_collation("catalog_order", |a, b| {
        a.chars()
            .flat_map(char::to_lowercase)
            .cmp(b.chars().flat_map(char::to_lowercase))
    })?;
    match version {
        0 => db.execute_batch(include_str!("storage/schema.sql"))?,
        1 | 2 => {}
        _ => return Err(Error::Storage),
    }
    if version < 2 {
        db.execute_batch(include_str!("storage/browse.sql"))?;
    }
    Ok(())
}

pub struct Hit {
    pub key: u64,
    pub id: String,
    pub title: String,
    pub album: String,
    pub artists: String,
    pub favorite: bool,
}

pub(crate) struct Catalog<'a>(&'a mut Connection);
impl<'a> Catalog<'a> {
    pub(crate) fn new(db: &'a mut Connection) -> Self {
        Self(db)
    }
    pub fn begin(&self) -> Result<()> {
        self.0.execute_batch(
            "DROP TABLE IF EXISTS temp.incoming;
        DROP TABLE IF EXISTS temp.lists; DROP TABLE IF EXISTS temp.entries;
        CREATE TEMP TABLE incoming(library TEXT,id TEXT,title TEXT,artists TEXT,album TEXT,
        album_id TEXT,favorite INTEGER,payload TEXT,PRIMARY KEY(library,id)) WITHOUT ROWID;
        CREATE TEMP TABLE lists(id TEXT PRIMARY KEY,title TEXT);
        CREATE TEMP TABLE entries(playlist TEXT,position INTEGER,entry TEXT,track TEXT,
        PRIMARY KEY(playlist,position)) WITHOUT ROWID;",
        )?;
        Ok(())
    }
    pub fn stage(&mut self, library: &str, items: &[Item]) -> Result<()> {
        let tx = self.0.transaction()?;
        {
            let mut stmt = tx.prepare("INSERT INTO incoming VALUES(?,?,?,?,?,?,?,?)")?;
            for i in items {
                let payload = serde_json::to_string(i).map_err(|_| Error::Protocol)?;
                let names = i
                    .artist_items
                    .iter()
                    .map(|a| a.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                stmt.execute(params![
                    library,
                    i.id,
                    i.name,
                    names,
                    i.album.as_deref().unwrap_or_default(),
                    i.album_id,
                    i.favorite(),
                    payload
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }
    pub fn stage_playlist(
        &mut self,
        id: &str,
        title: &str,
        offset: usize,
        items: &[Item],
    ) -> Result<()> {
        let tx = self.0.transaction()?;
        if offset == 0 {
            tx.execute("INSERT INTO lists VALUES(?,?)", (id, title))?;
        }
        for (index, item) in items.iter().enumerate() {
            let entry = item.playlist_item_id.as_deref().ok_or(Error::Protocol)?;
            tx.execute(
                "INSERT INTO entries VALUES(?,?,?,?)",
                (id, (index + offset) as i64, entry, &item.id),
            )?;
        }
        tx.commit()?;
        Ok(())
    }
    pub fn publish(
        &mut self,
        libraries: &[(String, String)],
        current: impl FnOnce() -> bool,
    ) -> Result<()> {
        let tx = self.0.transaction()?;
        tx.execute("DELETE FROM libraries", [])?;
        for (id, name) in libraries {
            tx.execute("INSERT INTO libraries VALUES(?,?)", (id, name))?;
        }
        tx.execute_batch(include_str!("storage/publish.sql"))?;
        if !current() {
            return Err(Error::Cancelled);
        }
        tx.commit()?;
        Ok(())
    }
    pub fn search(&self, term: &str, limit: usize) -> Result<Vec<Hit>> {
        let query = fts(term);
        if query.is_empty() {
            return Ok(vec![]);
        }
        let mut stmt=self.0.prepare("SELECT t.key,t.id,t.title,t.album,t.artists,t.favorite
            FROM search JOIN tracks t ON t.key=search.rowid WHERE search MATCH ? ORDER BY rank,t.key LIMIT ?")?;
        let rows = stmt.query_map((query, limit.min(200) as i64), |r| {
            Ok(Hit {
                key: r.get::<_, i64>(0)? as u64,
                id: r.get(1)?,
                title: r.get(2)?,
                album: r.get(3)?,
                artists: r.get(4)?,
                favorite: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

fn fts(term: &str) -> String {
    term.split_whitespace()
        .take(12)
        .filter(|w| w.chars().any(char::is_alphanumeric))
        .map(|w| {
            format!(
                "\"{}\"*",
                w.chars().take(80).collect::<String>().replace('"', "\"\"")
            )
        })
        .collect::<Vec<_>>()
        .join(" AND ")
}

type Job = Box<dyn FnOnce(&mut Connection) + Send>;
enum Task {
    Run(Job),
    Close(oneshot::Sender<()>),
}

#[derive(Clone)]
pub struct Database {
    tx: mpsc::Sender<Task>,
    scope: String,
}

impl Database {
    pub async fn open(root: PathBuf, account: &Account) -> Result<Self> {
        let scope = account.scope();
        let data = root.join(&scope);
        let (tx, mut rx) = mpsc::channel::<Task>(16);
        let (started, ready) = oneshot::channel();
        thread::Builder::new()
            .name("catalog".into())
            .spawn(move || {
                let init = || -> Result<Connection> {
                    std::fs::create_dir_all(&data).map_err(|_| Error::Storage)?;
                    let conn = Connection::open(data.join("catalog.sqlite3"))?;
                    migrate(&conn)?;
                    Ok(conn)
                };
                let mut conn = match init() {
                    Ok(conn) => conn,
                    Err(e) => {
                        let _ = started.send(Err(e));
                        return;
                    }
                };
                if started.send(Ok(())).is_err() {
                    return;
                }
                while let Some(task) = rx.blocking_recv() {
                    match task {
                        Task::Run(run) => run(&mut conn),
                        Task::Close(done) => {
                            drop(conn);
                            let _ = done.send(());
                            return;
                        }
                    }
                }
            })
            .map_err(|_| Error::Storage)?;
        ready.await.map_err(|_| Error::Storage)??;
        Ok(Self { tx, scope })
    }
    pub fn scope(&self) -> &str {
        &self.scope
    }
    pub(crate) async fn call<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let (done, result) = oneshot::channel();
        self.tx
            .send(Task::Run(Box::new(move |db| {
                let _ = done.send(f(db));
            })))
            .await
            .map_err(|_| Error::Cancelled)?;
        result.await.map_err(|_| Error::Cancelled)?
    }
    pub async fn close(self) -> Result<()> {
        let (done, closed) = oneshot::channel();
        self.tx
            .send(Task::Close(done))
            .await
            .map_err(|_| Error::Cancelled)?;
        closed.await.map_err(|_| Error::Storage)
    }
    pub async fn search(&self, term: String, limit: usize) -> Result<Vec<Hit>> {
        self.call(move |db| Catalog::new(db).search(&term, limit))
            .await
    }
    pub async fn track(&self, key: u64) -> Result<Option<Item>> {
        self.call(move |db| {
            let row: Option<String> = db
                .query_row(
                    "SELECT payload FROM tracks WHERE key=?",
                    [key as i64],
                    |r| r.get(0),
                )
                .optional()?;
            row.map(|v| serde_json::from_str(&v).map_err(|_| Error::Storage))
                .transpose()
        })
        .await
    }
    pub async fn wave_ids(&self) -> Result<Vec<u64>> {
        self.call(|db| {
            let mut stmt = db.prepare("SELECT key FROM tracks ORDER BY key")?;
            Ok(stmt
                .query_map([], |r| Ok(r.get::<_, i64>(0)? as u64))?
                .collect::<rusqlite::Result<_>>()?)
        })
        .await
    }
    pub async fn items(&self, keys: Vec<u64>) -> Result<Vec<(u64, Item)>> {
        self.call(move |db| {
            let mut query = db.prepare("SELECT payload FROM tracks WHERE key=?")?;
            let mut out = Vec::with_capacity(keys.len());
            for key in keys {
                let value: Option<String> =
                    query.query_row([key as i64], |r| r.get(0)).optional()?;
                if let Some(value) = value {
                    out.push((
                        key,
                        serde_json::from_str(&value).map_err(|_| Error::Storage)?,
                    ));
                }
            }
            Ok(out)
        })
        .await
    }
    pub async fn playlists(&self, term: String) -> Result<Vec<(String, String)>> {
        self.call(move |db| {
            let mut stmt = db.prepare(
                "SELECT p.id,p.title FROM playlist_search f JOIN playlists p ON p.rowid=f.rowid
                WHERE playlist_search MATCH ? ORDER BY rank LIMIT 100",
            )?;
            let query = fts(&term);
            if query.is_empty() {
                return Ok(vec![]);
            }
            Ok(stmt
                .query_map([query], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?)
        })
        .await
    }
}
#[cfg(test)]
mod tests;

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Checkpoint {
    pub queue: crate::queue::Queue,
    pub position: f64,
    pub volume: f64,
    pub muted: bool,
}
impl Checkpoint {
    pub fn restore<E: crate::app::AudioEngine>(
        self,
        app: &mut crate::app::Controller<E>,
    ) -> crate::app::Result {
        use crate::app::Command;
        app.command(Command::Volume(self.volume))?;
        app.command(Command::Mute(self.muted))?;
        app.start(self.queue, self.position, false)
    }
}
impl Database {
    pub async fn checkpoint(&self, state: Checkpoint) -> Result<()> {
        if !state.position.is_finite()
            || state.position < 0.
            || !(0.0..=100.0).contains(&state.volume)
        {
            return Err(Error::Storage);
        }
        self.call(move|db|{
            let text=serde_json::to_string(&state).map_err(|_|Error::Storage)?;
            db.execute("INSERT INTO playback VALUES(1,?) ON CONFLICT(id) DO UPDATE SET snapshot=excluded.snapshot WHERE playback.snapshot<>excluded.snapshot",[text])?;
            Ok(())
        }).await
    }
    pub async fn restore(&self) -> Result<Option<Checkpoint>> {
        self.call(|db| {
            let text: Option<String> = db
                .query_row("SELECT snapshot FROM playback WHERE id=1", [], |row| {
                    row.get(0)
                })
                .optional()?;
            let Some(text) = text else { return Ok(None) };
            let mut state: Checkpoint = serde_json::from_str(&text).map_err(|_| Error::Storage)?;
            let mut stmt = db.prepare("SELECT key FROM tracks")?;
            let available = stmt
                .query_map([], |r| Ok(r.get::<_, i64>(0)? as u64))?
                .collect::<rusqlite::Result<_>>()?;
            state.queue.reconcile(&available, false);
            Ok(state.queue.current().map(|_| state))
        })
        .await
    }
}
