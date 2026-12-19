BEGIN IMMEDIATE;
CREATE TABLE IF NOT EXISTS metadata (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS libraries (id TEXT PRIMARY KEY, name TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS tracks (
    key INTEGER PRIMARY KEY AUTOINCREMENT, id TEXT NOT NULL UNIQUE,
    title TEXT NOT NULL, artists TEXT NOT NULL, album TEXT NOT NULL,
    album_id TEXT, favorite INTEGER NOT NULL, payload TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS by_title ON tracks(title,key);
CREATE INDEX IF NOT EXISTS by_album ON tracks(album_id,key);
CREATE INDEX IF NOT EXISTS by_favorite ON tracks(favorite,title,key);
CREATE TABLE IF NOT EXISTS membership (
    library TEXT REFERENCES libraries(id) ON DELETE CASCADE,
    track INTEGER REFERENCES tracks(key) ON DELETE CASCADE,
    PRIMARY KEY(library,track)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS by_track ON membership(track);
CREATE TABLE IF NOT EXISTS artists(id TEXT PRIMARY KEY,name TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS albums(id TEXT PRIMARY KEY,name TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS credits(
    track INTEGER REFERENCES tracks(key) ON DELETE CASCADE,
    artist TEXT REFERENCES artists(id), album_credit INTEGER NOT NULL,
    PRIMARY KEY(track,artist,album_credit)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS by_artist ON credits(artist,track);
CREATE VIRTUAL TABLE IF NOT EXISTS search USING fts5(title,artists,album,tokenize='unicode61');
CREATE TRIGGER IF NOT EXISTS search_insert AFTER INSERT ON tracks BEGIN
    INSERT INTO search(rowid,title,artists,album) VALUES(new.key,new.title,new.artists,new.album);
END;
CREATE TRIGGER IF NOT EXISTS search_update AFTER UPDATE OF title,artists,album ON tracks BEGIN
    UPDATE search SET title=new.title,artists=new.artists,album=new.album WHERE rowid=new.key;
END;
CREATE TRIGGER IF NOT EXISTS search_delete AFTER DELETE ON tracks BEGIN
    DELETE FROM search WHERE rowid=old.key;
END;
CREATE TABLE IF NOT EXISTS playlists(id TEXT PRIMARY KEY,title TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS playlist_entries(
    playlist TEXT REFERENCES playlists(id) ON DELETE CASCADE,
    position INTEGER NOT NULL, entry TEXT NOT NULL, track INTEGER REFERENCES tracks(key) ON DELETE CASCADE,
    PRIMARY KEY(playlist,position)
) WITHOUT ROWID;
CREATE VIRTUAL TABLE IF NOT EXISTS playlist_search USING fts5(title,tokenize='unicode61');
CREATE TABLE IF NOT EXISTS lyrics(
    track INTEGER PRIMARY KEY REFERENCES tracks(key) ON DELETE CASCADE,
    checked INTEGER NOT NULL, source TEXT NOT NULL, payload TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS artwork(
    key TEXT PRIMARY KEY, size INTEGER NOT NULL, accessed INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS by_access ON artwork(accessed);
CREATE TABLE IF NOT EXISTS playback(id INTEGER PRIMARY KEY CHECK(id=1), snapshot TEXT NOT NULL);
PRAGMA user_version=1;
COMMIT;
