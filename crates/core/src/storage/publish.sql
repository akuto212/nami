-- Only reached after every enabled library and playlist has been fully read.
CREATE INDEX temp.incoming_id ON incoming(id);
DELETE FROM tracks WHERE NOT EXISTS(SELECT 1 FROM incoming i WHERE i.id=tracks.id);
DELETE FROM lyrics WHERE track IN (
    SELECT t.key FROM tracks t JOIN incoming i ON t.id=i.id
    WHERE (t.title,t.artists,t.album) IS NOT (i.title,i.artists,i.album)
);
INSERT INTO tracks(id,title,artists,album,album_id,favorite,payload)
SELECT id,title,artists,album,album_id,favorite,payload FROM incoming WHERE true GROUP BY id
ON CONFLICT(id) DO UPDATE SET title=excluded.title,artists=excluded.artists,
    album=excluded.album,album_id=excluded.album_id,favorite=excluded.favorite,payload=excluded.payload
WHERE tracks.payload IS NOT excluded.payload;

INSERT INTO membership SELECT i.library,t.key FROM incoming i JOIN tracks t ON t.id=i.id;
DELETE FROM albums;
INSERT INTO albums SELECT album_id,album FROM tracks WHERE album_id IS NOT NULL GROUP BY album_id;
DELETE FROM credits;
DELETE FROM artists;
INSERT OR IGNORE INTO artists
    SELECT json_extract(a.value,'$.Id'),json_extract(a.value,'$.Name')
    FROM tracks t,json_each(t.payload,'$.ArtistItems') a
    UNION ALL SELECT json_extract(a.value,'$.Id'),json_extract(a.value,'$.Name')
    FROM tracks t,json_each(t.payload,'$.AlbumArtists') a;
INSERT OR IGNORE INTO credits
    SELECT t.key,json_extract(a.value,'$.Id'),0 FROM tracks t,json_each(t.payload,'$.ArtistItems') a
    UNION ALL SELECT t.key,json_extract(a.value,'$.Id'),1 FROM tracks t,json_each(t.payload,'$.AlbumArtists') a;
DELETE FROM album_search;
INSERT INTO album_search(rowid,name) SELECT rowid,name FROM albums;
DELETE FROM artist_search;
INSERT INTO artist_search(rowid,name) SELECT rowid,name FROM artists;
DELETE FROM playlists;
INSERT INTO playlists SELECT id,title FROM lists;
INSERT INTO playlist_entries SELECT e.playlist,e.position,e.entry,t.key
    FROM entries e JOIN tracks t ON t.id=e.track;
DELETE FROM playlist_search;
INSERT INTO playlist_search(rowid,title) SELECT rowid,title FROM playlists;
INSERT OR REPLACE INTO metadata VALUES('last_sync',unixepoch());
DROP TABLE incoming;
DROP TABLE entries;
DROP TABLE lists;
