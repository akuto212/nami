//! Exercise only the session owned by this integration test binary.
use super::*;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};

pub fn check(title: String) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let _apartment = platform::Apartment::worker().unwrap();
        let manager = Manager::RequestAsync().unwrap().join().unwrap();
        let exe = env::current_exe().unwrap();
        let filename = exe.file_name().unwrap().to_string_lossy().to_lowercase();
        let until = Instant::now() + Duration::from_secs(8);
        let mut playing = false;
        while Instant::now() < until {
            std::thread::sleep(Duration::from_millis(100));
            let sessions = manager.GetSessions().unwrap();
            for index in 0..sessions.Size().unwrap() {
                let session = sessions.GetAt(index).unwrap();
                if !session
                    .SourceAppUserModelId()
                    .unwrap()
                    .to_string()
                    .to_lowercase()
                    .ends_with(&filename)
                {
                    continue;
                }
                let props = session
                    .TryGetMediaPropertiesAsync()
                    .unwrap()
                    .join()
                    .unwrap();
                if props.Title().unwrap() != title.as_str()
                    || props.Artist().unwrap() != "Исполнитель"
                {
                    continue;
                }
                let Ok(cover) = props.Thumbnail() else {
                    continue;
                };
                assert!(
                    cover
                        .OpenReadAsync()
                        .unwrap()
                        .join()
                        .unwrap()
                        .Size()
                        .unwrap()
                        > 0
                );
                let state = session.GetPlaybackInfo().unwrap().PlaybackStatus().unwrap();
                if !playing && state == Status::Paused {
                    assert!(session.TryPlayAsync().unwrap().join().unwrap());
                    playing = true;
                } else if playing && state == Status::Playing {
                    std::thread::sleep(Duration::from_millis(500));
                    assert!(session.TryPauseAsync().unwrap().join().unwrap());
                    return;
                }
            }
        }
        panic!(
            "own SMTC session, metadata, artwork or playback state missing (play sent: {playing})"
        );
    })
}
