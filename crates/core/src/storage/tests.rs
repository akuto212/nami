use super::*;

fn track(id: &str, title: &str) -> Item {
    serde_json::from_value(
        serde_json::json!({"Id":id,"Name":title,"Type":"Audio","Album":"Альбом",
        "ArtistItems":[{"Id":"artist","Name":"Музыкант"}],"UserData":{"IsFavorite":true}}),
    )
    .unwrap()
}

#[test]
fn partial_or_cancelled_sync_preserves_committed_catalog() {
    let mut db = Connection::open_in_memory().unwrap();
    migrate(&db).unwrap();
    migrate(&db).unwrap();
    let mut c = Catalog::new(&mut db);
    c.begin().unwrap();
    c.stage("a", &[track("1", "Песня"), track("2", "Песня")])
        .unwrap();
    c.stage("b", &[track("1", "Песня")]).unwrap();
    c.publish(
        &[("a".into(), "A".into()), ("b".into(), "B".into())],
        || true,
    )
    .unwrap();
    let hits = c.search("пеСН", 10).unwrap();
    assert_eq!(hits.len(), 2);
    assert_eq!(c.search("музык", 1).unwrap().len(), 1);
    assert!(c.search("\" OR *", 10).unwrap().is_empty());
    c.begin().unwrap();
    c.stage("a", &[track("1", "Новое")]).unwrap();
    assert!(c.stage("a", &[track("1", "Новое")]).is_err());
    assert_eq!(c.search("песня", 10).unwrap().len(), 2);
    c.begin().unwrap();
    c.stage("b", &[track("1", "Новое")]).unwrap();
    c.publish(&[("b".into(), "B".into())], || true).unwrap();
    assert!(c.search("песня", 10).unwrap().is_empty());
    assert_eq!(
        c.search("Новое", 10).unwrap()[0].key,
        hits.iter().find(|h| h.id == "1").unwrap().key
    );
    c.begin().unwrap();
    assert_eq!(c.publish(&[], || false), Err(Error::Cancelled));
    assert_eq!(c.search("Новое", 10).unwrap().len(), 1);
    c.begin().unwrap();
    c.publish(&[], || true).unwrap();
    assert!(c.search("новое", 10).unwrap().is_empty());
}

#[test]
fn reject_future_schema() {
    let db = Connection::open_in_memory().unwrap();
    db.pragma_update(None, "user_version", 999).unwrap();
    assert!(migrate(&db).is_err());
}

#[test]
fn restored_checkpoint_loads_muted_on_pause() {
    use crate::{
        app::{Action, AudioEngine, Controller},
        queue::Queue,
    };
    struct Capture(Vec<Action>);
    impl AudioEngine for Capture {
        fn apply(&mut self, action: Action) -> crate::app::Result {
            self.0.push(action);
            Ok(())
        }
    }
    let mut app = Controller::new(Capture(Vec::new()));
    let checkpoint = Checkpoint {
        queue: Queue::collection([1, 2], false),
        position: 30.,
        volume: 42.,
        muted: true,
    };
    checkpoint.restore(&mut app).unwrap();
    let key = app.active().unwrap();
    assert_eq!(
        app.engine().0,
        vec![
            Action::Volume(42.),
            Action::Mute(true),
            Action::Load(key, 30., true)
        ]
    );
    assert!(!app.wants_play());
}

#[test]
fn catalog_pages_and_search_keep_album_order_and_playlist_occurrences() {
    use browse::{Query, Shelf::*};
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("schema.sql")).unwrap();
    migrate(&db).unwrap();
    let mut cat = Catalog::new(&mut db);
    cat.begin().unwrap();
    for start in (0..10000).step_by(200) {
        let page: Vec<_> = (start..start + 200)
            .map(|i| {
                let mut item = track(&format!("id{i}"), &format!("Поле {i:05}"));
                item.album_id = Some(format!("album{}", i / 10));
                item.index_number = Some(10 - i % 10);
                item.user_data.as_mut().unwrap().is_favorite = i % 2 == 1;
                item
            })
            .collect();
        cat.stage("a", &page).unwrap();
    }
    let entries: Vec<_> = ["id4", "id2", "id4"]
        .iter()
        .enumerate()
        .map(|(i, id)| {
            let mut item = track(id, "");
            item.playlist_item_id = Some(i.to_string());
            item
        })
        .collect();
    cat.stage_playlist("list", "Подборка", 0, &entries).unwrap();
    cat.publish(&[("a".into(), "A".into())], || true).unwrap();
    let mut q = Query::new(Tracks);
    assert_eq!(q.count_in(&db).unwrap(), 10000);
    let tail = q.read(&db, 9997, 32).unwrap();
    assert_eq!(tail.len(), 3);
    assert_eq!(tail[2].id, "id9999");
    q.descending = true;
    assert_eq!(q.read(&db, 0, 1).unwrap()[0].id, tail[2].id);
    assert!(q.read(&db, 0, 5000).is_err());
    assert_eq!(Query::new(Favorites).count_in(&db).unwrap(), 5000);
    for (shelf, term, count) in [
        (Albums, "аЛЬБ", 1000),
        (Artists, "МУЗЫК", 1),
        (Playlists, "подБ", 1),
        (Tracks, "поЛе 00001", 1),
        (Tracks, "\" OR *", 0),
    ] {
        let mut q = Query::new(shelf);
        q.term = term.into();
        assert_eq!(q.count_in(&db).unwrap(), count);
        assert_eq!(q.read(&db, 0, 1).unwrap().len(), count.min(1));
    }
    let q = Query::new(Album("album5".into()));
    assert_eq!(q.read(&db, 0, 1).unwrap()[0].id, "id59");
    assert_eq!(q.keys_in(&db).unwrap().len(), 10);
    assert_eq!(
        Query::new(ArtistAlbums("artist".into()))
            .count_in(&db)
            .unwrap(),
        1000
    );
    assert_eq!(
        Query::new(ArtistTracks("artist".into()))
            .count_in(&db)
            .unwrap(),
        10000
    );
    let q = Query::new(Playlist("list".into()));
    let keys = q.keys_in(&db).unwrap();
    assert_eq!(keys.len(), 3);
    assert_eq!(keys[0], keys[2]);
    assert_ne!(keys[0], keys[1]);
    let rows = q.read(&db, 0, 3).unwrap();
    assert_eq!(rows[2].entry.as_deref(), Some("2"));
    assert_eq!(rows[1].item.as_ref().unwrap().id, "id2");
}
