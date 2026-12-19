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
