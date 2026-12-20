//! The harness supplies a disposable local server and a private test CA.
use nami_core::jellyfin::{Client, Error};
use nami_core::{queue::Queue, settings::Paths, storage::Checkpoint};
use nami_core::{storage::Database, sync::Synchronizer};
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
        let dir = std::path::PathBuf::from(env::var_os("LOCAL_TEST_DIR").unwrap());
        let paths = Paths::under(dir.clone()).unwrap();
        let mut settings = paths.load().unwrap();
        paths.save(&settings).unwrap();
        assert_eq!(settings.device, paths.load().unwrap().device);
        let client = Client::new(
            &format!("https://127.0.0.1:{port}"),
            &settings.device,
            Some(&ca),
        )
        .unwrap();
        let session = client.login("fixture", &password).await.unwrap();
        let account = session.account().clone();
        settings.account = Some(account.clone());
        paths.save(&settings).unwrap();
        assert!(paths.load().unwrap().account.as_ref() == Some(&account));
        let db = Database::open(paths.data.clone(), &account).await.unwrap();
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
        let album = page.items[0].album_id.as_deref().unwrap();
        let tag = page.items[0].album_primary_image_tag.as_deref().unwrap();
        let artwork =
            nami_core::artwork::Artwork::new(&paths, db.clone(), session.clone()).unwrap();
        // Fill the disposable cache to its byte limit before fetching a real thumbnail.
        let cache = paths.cache.join(account.scope());
        std::fs::create_dir_all(&cache).unwrap();
        let catalog = paths.data.join(account.scope()).join("catalog.sqlite3");
        let index = rusqlite::Connection::open(catalog).unwrap();
        for n in 0..32 {
            let key = format!("{n:064x}");
            std::fs::File::create_new(cache.join(&key))
                .unwrap()
                .set_len(8 * 1024 * 1024)
                .unwrap();
            index
                .execute("INSERT INTO artwork VALUES(?,8388608,?)", (&key, n))
                .unwrap();
        }
        let image = artwork.get(album, tag, 64).await.unwrap();
        assert_eq!(image.dimensions(), (64, 64));
        assert!(!cache.join(format!("{:064x}", 0)).exists());
        assert!(cache.join(format!("{:064x}", 1)).is_file());
        let disk_bytes: u64 = std::fs::read_dir(cache)
            .unwrap()
            .map(|entry| entry.unwrap().metadata().unwrap().len())
            .sum();
        let indexed: i64 = index
            .query_row("SELECT SUM(size) FROM artwork", [], |row| row.get(0))
            .unwrap();
        assert_eq!(disk_bytes, u64::try_from(indexed).unwrap());
        assert!((248 * 1024 * 1024 + 1..=256 * 1024 * 1024).contains(&indexed));
        drop(index);
        assert!(std::sync::Arc::ptr_eq(
            &image,
            &artwork.get(album, tag, 64).await.unwrap()
        ));
        drop(artwork);
        let reader_session = session.clone();
        let id = first.clone();
        let source = tokio::task::spawn_blocking(move || {
            let reader = reader_session.reader().unwrap();
            let source = reader.original(&id, None).unwrap();
            let mut buf = [0; 4096];
            reader.read_range(&source, 0, &mut buf).unwrap();
            assert_eq!(&buf[..4], b"fLaC");
            source
        })
        .await
        .unwrap();
        use nami_core::jellyfin::Report;
        session.report(&source, 0., Report::Playing).await.unwrap();
        session
            .report(
                &source,
                1.,
                Report::Progress {
                    paused: false,
                    muted: false,
                    volume: 5,
                },
            )
            .await
            .unwrap();
        session
            .report(&source, 1., Report::Stopped { failed: false })
            .await
            .unwrap();
        let key = db
            .search("песня".into(), 20)
            .await
            .unwrap()
            .into_iter()
            .find(|t| &t.id == first)
            .unwrap()
            .key;
        let sheet = nami_core::lyrics::load(&db, &session, key)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(sheet.source, nami_core::lyrics::Source::Jellyfin);
        assert_eq!(sheet.lines[0].ms, Some(500));
        assert_eq!(sheet.at(2000), Some(1));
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
        // Jellyfin 12.4 assigns the same entry identifier to both occurrences.
        // Verify that the client can detect the ambiguous edit without issuing it.
        session.add_to_playlist(&playlist, first).await.unwrap();
        sync.wait(sync.refresh()).await.unwrap();
        let duplicates = session.entries(&playlist, 0).await.unwrap().items;
        assert_eq!(duplicates.len(), 2);
        let id = duplicates[0].playlist_item_id.clone().unwrap();
        assert_eq!(
            db.unique_entry(playlist.id().to_owned(), id).await.unwrap(),
            duplicates[0].playlist_item_id != duplicates[1].playlist_item_id
        );
        session.delete_playlist(&playlist).await.unwrap();
        sync.wait(sync.refresh()).await.unwrap();
        drop(sync);
        let queue = Queue::wave(db.wave_ids().await.unwrap());
        let current = queue.current();
        db.checkpoint(Checkpoint {
            queue,
            position: 1.75,
            volume: 15.,
            muted: true,
        })
        .await
        .unwrap();
        db.close().await.unwrap();
        let reopened = Database::open(paths.data.clone(), &account).await.unwrap();
        assert_eq!(reopened.wave_ids().await.unwrap().len(), 3);
        let state = reopened.restore().await.unwrap().unwrap();
        assert_eq!(state.queue.current(), current);
        assert_eq!(state.position, 1.75);
        assert_eq!(state.volume, 15.);
        assert!(state.muted && state.queue.is_wave());
        reopened.close().await.unwrap();
        session.save().await.unwrap();
        // Emulate the previous build using only this disposable account's credential.
        let store: std::sync::Arc<keyring_core::CredentialStore> =
            windows_native_keyring_store::Store::new().unwrap();
        let scoped = |name| {
            keyring_core::Entry::new_in_store_with_modifiers(
                &store,
                name,
                &account.scope(),
                &[("persistence", "Local")].into(),
            )
            .unwrap()
        };
        let current = scoped("nami");
        let previous = scoped("JellyfinMusicClient");
        assert!(matches!(
            previous.get_password(),
            Err(keyring_core::Error::NoEntry)
        ));
        previous
            .set_password(&current.get_password().unwrap())
            .unwrap();
        current.delete_credential().unwrap();
        let restored = client.restore(account.clone()).await.unwrap();
        assert!(matches!(
            previous.get_password(),
            Err(keyring_core::Error::NoEntry)
        ));
        assert!(current.get_password().is_ok());
        assert_eq!(
            session.libraries().await.unwrap().len(),
            restored.libraries().await.unwrap().len()
        );
        restored.logout().await.unwrap();
        assert!(matches!(
            current.get_password(),
            Err(keyring_core::Error::NoEntry)
        ));
        paths.forget(&mut settings).unwrap();
        assert!(paths.load().unwrap().account.is_none());
        assert!(!paths.data.join(account.scope()).exists());
        assert!(!paths.cache.join(account.scope()).exists());
        assert!(matches!(client.restore(account).await, Err(Error::Vault)));
        assert!(matches!(session.libraries().await, Err(Error::Expired)));
    });
}
