use jellyfin_music_core::{
    jellyfin::{Client, Error},
    storage::Database,
    sync::Synchronizer,
};
use std::env;

#[test]
#[ignore = "run with scripts/test_api.py"]
fn partial_sync_and_expiry() {
    let port = env::var("MOCK_PORT").unwrap().parse::<u16>().unwrap();
    let dir = std::path::PathBuf::from(env::var_os("MOCK_DIR").unwrap());
    let root = std::fs::read(dir.join("root.pem")).unwrap();
    let device = "c".repeat(32);
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let client = Client::new(
            &format!("https://127.0.0.1:{port}/music/jellyfin/"),
            &device,
            Some(&root),
        )
        .unwrap();
        let session = client
            .login("test", &env::var("MOCK_PASSWORD").unwrap())
            .await
            .unwrap();
        let db = Database::open(dir, session.account()).await.unwrap();
        let sync = Synchronizer::start(db.clone(), session.clone(), None).unwrap();
        sync.wait(1).await.unwrap();
        let original = db.wave_ids().await.unwrap();
        assert_eq!(original.len(), 2);
        assert_eq!(sync.wait(sync.refresh()).await, Err(Error::Protocol));
        assert_eq!(db.wave_ids().await.unwrap(), original);
        assert_eq!(
            session.favorite(&"1".repeat(32), true).await,
            Err(Error::Unavailable)
        );
        assert_eq!(sync.wait(sync.refresh()).await, Err(Error::Expired));
        assert!(matches!(session.libraries().await, Err(Error::Expired)));
        assert_eq!(db.wave_ids().await.unwrap(), original);
        drop(sync);
        db.close().await.unwrap();
    });
}
