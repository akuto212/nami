use super::*;
use jellyfin_music_core::settings::{Accent, Section, Theme};

fn sections() -> [(Section, &'static str); 8] {
    [
        (Section::Tracks, tr("Треки", "Tracks")),
        (Section::Albums, tr("Альбомы", "Albums")),
        (Section::Artists, tr("Исполнители", "Artists")),
        (Section::Favorites, tr("Избранное", "Favorites")),
        (Section::Playlists, tr("Плейлисты", "Playlists")),
        (Section::Search, tr("Поиск", "Search")),
        (Section::Lyrics, tr("Текст", "Lyrics")),
        (Section::Queue, tr("Очередь", "Queue")),
    ]
}
pub(super) fn wire(ui: &AppWindow, v: &View) {
    let prefs = ui.global::<Prefs>();
    let view = v.clone();
    prefs.on_change(move |name, value| view.send(Intent::Setting(name.into(), value.into())));
    let view = v.clone();
    prefs.on_logout(move || view.send(Intent::Logout));
}
pub(super) fn apply(view: &View, settings: &Settings, sync: &Synchronizer) {
    let sections = sections().map(|(key, name)| (name, !settings.hidden.contains(&key)));
    let (theme, accent) = (settings.theme as i32, settings.accent as i32);
    let libraries: Vec<_> = sync
        .libraries()
        .into_iter()
        .map(|(key, name)| {
            let selected = settings
                .enabled_libraries
                .as_ref()
                .is_none_or(|ids| ids.contains(&key));
            (key, name, selected)
        })
        .collect();
    let no_libraries = !libraries.is_empty() && libraries.iter().all(|l| !l.2);
    view.show(move |ui| {
        let style = ui.global::<Style>();
        style.set_theme(theme);
        style.set_accent_index(accent);
        let prefs = ui.global::<Prefs>();
        prefs.set_no_library(no_libraries);
        prefs.set_sections(model(
            sections
                .into_iter()
                .enumerate()
                .map(|(i, (title, selected))| OptionRow {
                    key: i.to_string().into(),
                    title: title.into(),
                    selected,
                })
                .collect(),
        ));
        prefs.set_libraries(model(
            libraries
                .into_iter()
                .map(|(key, title, selected)| OptionRow {
                    key: key.into(),
                    title: title.into(),
                    selected,
                })
                .collect(),
        ));
    });
}
pub(super) fn status(view: &View, state: Status) {
    view.show(move |ui| {
        let prefs = ui.global::<Prefs>();
        prefs.set_syncing(matches!(state, Status::Running(_)));
        prefs.set_status(
            match state {
                Status::Running(_) => tr("Обновление медиатеки…", "Syncing library…"),
                Status::Finished(_, Ok(())) => tr("Медиатека обновлена", "Library up to date"),
                Status::Finished(_, Err(Error::Cancelled)) => {
                    tr("Обновление медиатеки…", "Syncing library…")
                }
                Status::Finished(_, Err(e)) => error_text(e),
            }
            .into(),
        );
    });
}
pub(super) fn change(
    view: &View,
    name: &str,
    value: String,
    paths: &Paths,
    settings: &mut Settings,
    sync: &Synchronizer,
) -> Result<()> {
    let i = value.parse::<usize>().unwrap_or(usize::MAX);
    let mut next = settings.clone();
    match name {
        "theme" => {
            next.theme = *[Theme::System, Theme::Dark, Theme::Light]
                .get(i)
                .ok_or(Error::Protocol)?
        }
        "accent" => {
            next.accent = *[
                Accent::Violet,
                Accent::Blue,
                Accent::Green,
                Accent::Red,
                Accent::Orange,
                Accent::Gray,
            ]
            .get(i)
            .ok_or(Error::Protocol)?
        }
        "section" => {
            let section = sections().get(i).ok_or(Error::Protocol)?.0;
            if !next.hidden.remove(&section) {
                next.hidden.insert(section);
            }
        }
        "library" => {
            let libraries = sync.libraries();
            if !libraries.iter().any(|(id, _)| id == &value) {
                return Err(Error::Missing);
            }
            let ids = next
                .enabled_libraries
                .get_or_insert_with(|| libraries.into_iter().map(|(id, _)| id).collect());
            if !ids.remove(&value) {
                ids.insert(value);
            }
        }
        "refresh" => {
            sync.refresh();
            return Ok(());
        }
        _ => return Err(Error::Protocol),
    }
    paths.save(&next)?;
    *settings = next;
    if name == "library"
        && let Some(ids) = &settings.enabled_libraries
    {
        sync.select(ids.iter().cloned().collect());
    }
    apply(view, settings, sync);
    Ok(())
}
