//! Fetch bounded pages of metadata. Only playback needs a complete list of keys.
use super::{Connection, Database, Error, Item, Result, fts};
use rusqlite::params_from_iter;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shelf {
    Tracks,
    Favorites,
    Albums,
    Artists,
    Playlists,
    Album(String),
    ArtistAlbums(String),
    ArtistTracks(String),
    Playlist(String),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Query {
    pub shelf: Shelf,
    pub term: String,
    pub descending: bool,
}
#[derive(Clone)]
pub struct Card {
    pub id: String,
    pub title: String,
    pub key: Option<u64>,
    pub item: Option<Item>,
    pub entry: Option<String>,
    pub position: Option<usize>,
    pub count: usize,
}
struct Selection {
    from: String,
    args: Vec<String>,
    columns: &'static str,
    order: String,
}

impl Query {
    pub fn new(shelf: Shelf) -> Self {
        Self {
            shelf,
            term: String::new(),
            descending: false,
        }
    }
    fn selection(&self) -> Selection {
        use Shelf::*;
        let (table, name, fts_table, columns) = match self.shelf {
            Albums | ArtistAlbums(_) => (
                "albums",
                "name",
                "album_search",
                "t.id,t.name,NULL,(SELECT payload FROM tracks WHERE album_id=t.id ORDER BY key LIMIT 1),NULL,NULL,(SELECT count(*) FROM tracks WHERE album_id=t.id)",
            ),
            Artists => (
                "artists",
                "name",
                "artist_search",
                "t.id,t.name,NULL,NULL,NULL,NULL,(SELECT count(DISTINCT track) FROM credits WHERE artist=t.id)",
            ),
            Playlists => (
                "playlists",
                "title",
                "playlist_search",
                "t.id,t.title,NULL,NULL,NULL,NULL,(SELECT count(*) FROM playlist_entries WHERE playlist=t.id)",
            ),
            Playlist(_) => (
                "tracks",
                "title",
                "search",
                "t.id,t.title,t.key,t.payload,p.entry,p.position,0",
            ),
            _ => (
                "tracks",
                "title",
                "search",
                "t.id,t.title,t.key,t.payload,NULL,NULL,0",
            ),
        };
        let direction = if self.descending { "DESC" } else { "ASC" };
        let tie = if table == "tracks" { "key" } else { "id" };
        let mut order = format!("t.{name} COLLATE catalog_order {direction},t.{tie} {direction}");
        let mut from = format!("FROM {table} t");
        let mut args = Vec::new();
        let mut filters = Vec::new();
        match &self.shelf {
            Album(id) => {
                filters.push("t.album_id=?");
                args.push(id.clone());
                order="coalesce(json_extract(t.payload,'$.ParentIndexNumber'),1),json_extract(t.payload,'$.IndexNumber'),t.key".into();
            }
            ArtistTracks(id) => {
                filters.push("t.key IN (SELECT track FROM credits WHERE artist=?)");
                args.push(id.clone());
            }
            ArtistAlbums(id) => {
                filters.push("t.id IN (SELECT a.album_id FROM credits c JOIN tracks a ON a.key=c.track WHERE c.artist=?)");
                args.push(id.clone());
            }
            Playlist(id) => {
                from.push_str(" JOIN playlist_entries p ON p.track=t.key");
                filters.push("p.playlist=?");
                args.push(id.clone());
                order = "p.position".into();
            }
            Favorites => filters.push("t.favorite=1"),
            _ => {}
        }
        let query = fts(&self.term);
        let search = format!("{fts_table} MATCH ?");
        if !self.term.trim().is_empty() {
            if query.is_empty() {
                filters.push("0");
            } else {
                from.push_str(&format!(" JOIN {fts_table} ON {fts_table}.rowid=t.rowid"));
                filters.push(&search);
                args.push(query);
            }
        }
        if !filters.is_empty() {
            from.push_str(" WHERE ");
            from.push_str(&filters.join(" AND "));
        }
        Selection {
            from,
            args,
            columns,
            order,
        }
    }
    pub(super) fn count_in(&self, db: &Connection) -> Result<usize> {
        let Selection { from, args, .. } = self.selection();
        Ok(db.query_row(
            &format!("SELECT count(*) {from}"),
            params_from_iter(args),
            |r| Ok(r.get::<_, i64>(0)? as usize),
        )?)
    }
    pub(super) fn read(&self, db: &Connection, offset: usize, limit: usize) -> Result<Vec<Card>> {
        if !(1..=200).contains(&limit) || offset > i64::MAX as usize {
            return Err(Error::Protocol);
        }
        let Selection {
            columns,
            from,
            order,
            args,
        } = self.selection();
        let mut stmt = db.prepare(&format!(
            "SELECT {columns} {from} ORDER BY {order} LIMIT ? OFFSET ?"
        ))?;
        let mut rows = stmt.query(params_from_iter(
            args.into_iter()
                .chain([limit.to_string(), offset.to_string()]),
        ))?;
        let mut out = Vec::with_capacity(limit);
        while let Some(row) = rows.next()? {
            let payload: Option<String> = row.get(3)?;
            let item = payload
                .map(|s| serde_json::from_str(&s))
                .transpose()
                .map_err(|_| Error::Storage)?;
            out.push(Card {
                id: row.get(0)?,
                title: row.get(1)?,
                key: row.get::<_, Option<i64>>(2)?.map(|v| v as u64),
                item,
                entry: row.get(4)?,
                position: row.get::<_, Option<i64>>(5)?.map(|v| v as usize),
                count: row.get::<_, i64>(6)? as usize,
            });
        }
        Ok(out)
    }
    pub(super) fn keys_in(&self, db: &Connection) -> Result<Vec<u64>> {
        if matches!(
            self.shelf,
            Shelf::Artists | Shelf::Albums | Shelf::ArtistAlbums(_) | Shelf::Playlists
        ) {
            return Err(Error::Protocol);
        }
        let Selection {
            from, order, args, ..
        } = self.selection();
        let mut stmt = db.prepare(&format!("SELECT t.key {from} ORDER BY {order}"))?;
        Ok(stmt
            .query_map(params_from_iter(args), |r| Ok(r.get::<_, i64>(0)? as u64))?
            .collect::<rusqlite::Result<_>>()?)
    }
}
impl Database {
    /// Some Jellyfin versions reuse the track ID across repeated entries.
    pub async fn unique_entry(&self, playlist: String, entry: String) -> Result<bool> {
        self.call(move |db| {
            Ok(db.query_row(
                "SELECT count(*)=1 FROM playlist_entries WHERE playlist=? AND entry=?",
                (playlist, entry),
                |r| r.get(0),
            )?)
        })
        .await
    }
    /// Reordering is expressed in server positions, including any entries
    /// outside the current music-library selection.
    pub async fn adjacent_position(
        &self,
        playlist: String,
        entry: String,
        down: bool,
    ) -> Result<usize> {
        self.call(move|db|{
            let sql=if down {
                "SELECT min(position) FROM playlist_entries WHERE playlist=?1 AND position>(SELECT position FROM playlist_entries WHERE playlist=?1 AND entry=?2)"
            }else{
                "SELECT max(position) FROM playlist_entries WHERE playlist=?1 AND position<(SELECT position FROM playlist_entries WHERE playlist=?1 AND entry=?2)"
            };
            let pos:Option<i64>=db.query_row(sql,(playlist,entry),|r|r.get(0))?;
            pos.map(|v|v as usize).ok_or(Error::Missing)
        }).await
    }
    pub async fn count(&self, q: Query) -> Result<usize> {
        self.call(move |db| q.count_in(db)).await
    }
    pub async fn page(&self, q: Query, offset: usize, limit: usize) -> Result<Vec<Card>> {
        self.call(move |db| q.read(db, offset, limit)).await
    }
    pub async fn keys(&self, q: Query) -> Result<Vec<u64>> {
        self.call(move |db| q.keys_in(db)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_and_search_use_order_indexes_and_fts() {
        let db = Connection::open_in_memory().unwrap();
        super::super::migrate(&db).unwrap();
        for (shelf, index) in [
            (Shelf::Tracks, "tracks_order"),
            (Shelf::Favorites, "favorites_order"),
            (Shelf::Artists, "artists_order"),
            (Shelf::Albums, "albums_order"),
            (Shelf::Playlists, "playlists_order"),
        ] {
            let mut query = Query::new(shelf);
            for (term, descending) in [("", false), ("", true), ("песня", false)] {
                query.term = term.into();
                query.descending = descending;
                let Selection {
                    columns,
                    from,
                    order,
                    args,
                } = query.selection();
                let mut stmt=db.prepare(&format!("EXPLAIN QUERY PLAN SELECT {columns} {from} ORDER BY {order} LIMIT 100 OFFSET 8000")).unwrap();
                let plan = stmt
                    .query_map(params_from_iter(args), |r| r.get::<_, String>(3))
                    .unwrap()
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .unwrap()
                    .join("\n");
                if term.is_empty() {
                    assert!(
                        plan.contains(index) && !plan.contains("TEMP B-TREE FOR ORDER BY"),
                        "{plan}"
                    );
                } else {
                    assert!(plan.contains("VIRTUAL TABLE INDEX"), "{plan}");
                }
            }
        }
    }
}
