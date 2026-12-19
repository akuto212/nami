use super::*;

#[test]
fn repeated_timestamps_sort_unicode_and_apply_signed_offset() {
    let lyrics =
        parse_lrc("[01:02.30][00:01.050]Привет\n[00:00.1]🎵\n[offset:-200]\n[00:80]invalid")
            .unwrap();
    assert_eq!(
        lyrics.lines.iter().map(|l| l.ms).collect::<Vec<_>>(),
        [Some(0), Some(850), Some(62100)]
    );
    assert_eq!(lyrics.lines[1].text, "Привет");
    assert_eq!(lyrics.at(849), Some(0));
    assert_eq!(lyrics.at(850), Some(1));
    assert_eq!(
        parse_lrc("[offset:+12]\n[00:03]Старт").unwrap().at(3011),
        None
    );
    assert!(parse_lrc("[ar:test]\n[99:98.1]invalid").is_none());
}
#[test]
fn plain_jellyfin_lyrics_are_terminal_and_have_no_seek() {
    let response = br#"{"Lyrics":[{"Text":"one","Start":null},{"Text":"two"}]}"#;
    let sheet = from_server(response).unwrap().unwrap();
    assert_eq!(sheet.source, Source::Jellyfin);
    assert_eq!(sheet.at(80000), None);
    assert_eq!(sheet.lines.len(), 2);
}
#[test]
fn reject_ambiguous_match() {
    let candidate = Response {
        artist_name: "A".into(),
        track_name: "B".into(),
        album_name: Some("C".into()),
        duration: 10.,
        synced_lyrics: None,
        plain_lyrics: Some("abc".into()),
    };
    assert!(!candidate.matches("X", "B", "C", 10));
    assert!(!candidate.matches("A", "B", "C", 13));
    assert!(candidate.matches("a", "B", "C", 12));
}
