//! The harness supplies a disposable local server and a private test CA.
use jellyfin_music_core::jellyfin::{Client, Error};
use jellyfin_music_core::{storage::Database, sync::Synchronizer};
use std::env;

#[test]
#[ignore = "run only through scripts/test_jellyfin.py --temporary-server"]
fn isolated_account() {
    let port = env::var("LOCAL_TEST_PORT").unwrap().parse::<u16>().unwrap();
    let ca = std::fs::read(env::var_os("LOCAL_TEST_CA").unwrap()).unwrap();
    let password = env::var("LOCAL_TEST_PASSWORD").unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let client = Client::new(
            &format!("https://127.0.0.1:{port}"),
            &env::var("LOCAL_TEST_DEVICE").unwrap(),
            Some(&ca),
        )
        .unwrap();
        let session = client.login("fixture", &password).await.unwrap();
        let account = session.account().clone();
        let dir = std::path::PathBuf::from(env::var_os("LOCAL_TEST_DIR").unwrap());
        let db = Database::open(dir.clone(), &account).await.unwrap();
        let sync = Synchronizer::start(db.clone(), session.clone(), None).unwrap();
        sync.wait(1).await.unwrap();
        assert_eq!(db.search("песн".into(), 20).await.unwrap().len(), 3);
        assert_eq!(db.search("ИСПОЛ".into(), 20).await.unwrap().len(), 3);
        sync.wait(sync.select(Default::default())).await.unwrap();
        assert!(db.wave_ids().await.unwrap().is_empty());
        let views = session.libraries().await.unwrap();
        assert_eq!(views.len(), 1);
        sync.wait(sync.select([views[0].id.clone()].into()))
            .await
            .unwrap();
        assert_eq!(db.wave_ids().await.unwrap().len(), 3);
        for (marker, count) in [("added", 4), ("removed", 3)] {
            std::fs::write(dir.join(format!("request-{marker}")), []).unwrap();
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(45);
            while !dir.join(marker).is_file() {
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "timeout on fixture change"
                );
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
            sync.wait(sync.refresh()).await.unwrap();
            assert_eq!(db.wave_ids().await.unwrap().len(), count);
            let hits = db.search("песня".into(), 20).await.unwrap();
            assert_eq!(hits.iter().filter(|t| t.favorite).count(), count - 3);
            assert_eq!(
                db.playlists("External".into()).await.unwrap().len(),
                count - 3
            );
        }
        let page = session.tracks(&views[0].id, 0, 2).await.unwrap();
        assert_eq!(page.total_record_count, 3);
        assert_eq!(page.items.len(), 2);
        let end = session.tracks(&views[0].id, 2, 2).await.unwrap();
        assert_eq!(end.items.len(), 1);
        let first = &page.items[0].id;
        let second = &page.items[1].id;
        assert_ne!(first, &end.items[0].id);
        session.favorite(first, true).await.unwrap();
        for _ in 0..10 {
            sync.refresh();
        }
        sync.wait(sync.refresh()).await.unwrap();
        assert!(
            db.search("песня".into(), 20)
                .await
                .unwrap()
                .iter()
                .any(|t| t.favorite && &t.id == first)
        );
        assert!(session.tracks(&views[0].id, 0, 2).await.unwrap().items[0].favorite());
        session.favorite(first, false).await.unwrap();
        let playlist = session.create_playlist("Test", first).await.unwrap();
        session.rename_playlist(&playlist, "Test 2").await.unwrap();
        session.add_to_playlist(&playlist, second).await.unwrap();
        sync.wait(sync.refresh()).await.unwrap();
        assert_eq!(
            db.playlists("Test".into()).await.unwrap(),
            vec![(playlist.id().to_owned(), "Test 2".into())]
        );
        assert!(
            db.search("песня".into(), 20)
                .await
                .unwrap()
                .iter()
                .all(|t| !t.favorite)
        );
        let items = session.entries(&playlist, 0).await.unwrap();
        assert_eq!(items.items.len(), 2);
        let entry = items.items[1].playlist_item_id.as_deref().unwrap();
        session.move_entry(&playlist, entry, 0).await.unwrap();
        assert_eq!(
            session.entries(&playlist, 0).await.unwrap().items[0].id,
            *second
        );
        session.remove_entry(&playlist, entry).await.unwrap();
        assert_eq!(session.entries(&playlist, 0).await.unwrap().items.len(), 1);
        session.delete_playlist(&playlist).await.unwrap();
        sync.wait(sync.refresh()).await.unwrap();
        drop(sync);
        db.close().await.unwrap();
        let reopened = Database::open(dir, &account).await.unwrap();
        assert_eq!(reopened.wave_ids().await.unwrap().len(), 3);
        reopened.close().await.unwrap();
        session.save().await.unwrap();
        let restored = client.restore(account.clone()).await.unwrap();
        assert_eq!(
            session.libraries().await.unwrap().len(),
            restored.libraries().await.unwrap().len()
        );
        restored.logout().await.unwrap();
        assert!(matches!(client.restore(account).await, Err(Error::Vault)));
        assert!(matches!(session.libraries().await, Err(Error::Expired)));
    });
}
