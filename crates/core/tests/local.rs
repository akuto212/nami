//! The harness supplies a disposable local server and a private test CA.
use jellyfin_music_core::jellyfin::{Client, Error};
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
        let views = session.libraries().await.unwrap();
        assert_eq!(views.len(), 1);
        let page = session.tracks(&views[0].id, 0, 2).await.unwrap();
        assert_eq!(page.total_record_count, 3);
        assert_eq!(page.items.len(), 2);
        let end = session.tracks(&views[0].id, 2, 2).await.unwrap();
        assert_eq!(end.items.len(), 1);
        let first = &page.items[0].id;
        let second = &page.items[1].id;
        assert_ne!(first, &end.items[0].id);
        session.favorite(first, true).await.unwrap();
        assert!(session.tracks(&views[0].id, 0, 2).await.unwrap().items[0].favorite());
        session.favorite(first, false).await.unwrap();
        let playlist = session.create_playlist("Test", first).await.unwrap();
        session.rename_playlist(&playlist, "Test 2").await.unwrap();
        session.add_to_playlist(&playlist, second).await.unwrap();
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
