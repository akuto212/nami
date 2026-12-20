use super::*;
use jellyfin_music_core::{
    settings::Section,
    storage::browse::{Card, Query, Shelf},
};
use slint::Model;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::{sync::OnceCell, task::JoinSet};

#[derive(Clone, Default)]
pub(super) struct Route {
    pub page: i32,
    id: String,
    title: String,
    term: String,
    descending: bool,
    subtitle: String,
    liked: bool,
}
impl Route {
    pub fn new(page: i32) -> Self {
        Self {
            page,
            title: match page {
                1 => tr("Треки", "Tracks"),
                3 => tr("Альбомы", "Albums"),
                4 => tr("Исполнители", "Artists"),
                5 => tr("Избранное", "Favorites"),
                6 => tr("Плейлисты", "Playlists"),
                7 => tr("Поиск", "Search"),
                _ => "",
            }
            .into(),
            ..Default::default()
        }
    }
    fn section(&self) -> Option<Section> {
        match self.page {
            3 => Some(Section::Albums),
            4 => Some(Section::Artists),
            _ => None,
        }
    }
    fn shelves(&self) -> Vec<Shelf> {
        use Shelf::*;
        match self.page {
            1 => vec![Tracks],
            3 => vec![Albums],
            4 => vec![Artists],
            5 => vec![Favorites],
            6 => vec![Playlists],
            7 if !self.term.trim().is_empty() => vec![Tracks, Albums, Artists, Playlists],
            9 => vec![Album(self.id.clone())],
            10 => vec![ArtistAlbums(self.id.clone()), ArtistTracks(self.id.clone())],
            11 => vec![Playlist(self.id.clone())],
            _ => vec![],
        }
    }
    fn query(&self, shelf: Shelf) -> Query {
        Query {
            shelf,
            term: self.term.clone(),
            descending: self.descending,
        }
    }
    fn tracks(&self) -> Query {
        self.query(match self.page {
            5 => Shelf::Favorites,
            9 => Shelf::Album(self.id.clone()),
            10 => Shelf::ArtistTracks(self.id.clone()),
            11 => Shelf::Playlist(self.id.clone()),
            _ => Shelf::Tracks,
        })
    }
}
pub(super) enum Action {
    Search(String),
    Playlist(String, String, String),
    Range(usize, usize),
    Back,
    Sort,
    View,
    Open(Route),
    Play(Option<u64>, usize, bool),
    Add(u64, bool),
    Favorite(String, bool),
}
pub(super) fn wire(ui: &AppWindow, v: &View) {
    let lib = ui.global::<Library>();
    let view = v.clone();
    lib.on_playlist(move |op, row, value| {
        let id = if matches!(op.as_str(), "up" | "down" | "remove") {
            row.entry
        } else {
            row.id
        };
        view.send(Intent::Library(Action::Playlist(
            op.into(),
            id.into(),
            value.into(),
        )));
    });
    let view = v.clone();
    lib.on_range(move |first, size| {
        view.send(Intent::Library(Action::Range(
            first.max(0) as usize,
            size.clamp(16, 200) as usize,
        )))
    });
    let view = v.clone();
    lib.on_search(move |term| view.send(Intent::Library(Action::Search(term.into()))));
    let view = v.clone();
    lib.on_action(move |what, row| {
        let key = row.key.parse::<u64>().ok();
        let event = match what.as_str() {
            "back" => Action::Back,
            "sort" => Action::Sort,
            "view" => Action::View,
            "favorite" => Action::Favorite(row.id.into(), !row.liked),
            "play" | "shuffle" => {
                Action::Play(key, row.position.max(0) as usize, what == "shuffle")
            }
            "append" | "next" => {
                let Some(key) = key else { return };
                Action::Add(key, what == "next")
            }
            "open" | "album" | "artist" => {
                let (page, id, title) = match what.as_str() {
                    "album" => (9, row.album_id, row.album),
                    "artist" => (10, row.artist_id, row.artist),
                    _ => (row.kind, row.id, row.title),
                };
                if id.is_empty() || !(9..=11).contains(&page) {
                    return;
                }
                Action::Open(Route {
                    page,
                    id: id.into(),
                    title: title.into(),
                    subtitle: row.subtitle.into(),
                    liked: row.liked,
                    ..Default::default()
                })
            }
            _ => return,
        };
        view.send(Intent::Library(event))
    });
}
#[cfg(test)]
pub(super) static CATALOG_READS: AtomicU64 = AtomicU64::new(0);

struct Group {
    query: Query,
    start: usize,
    count: usize,
    label: &'static str,
    kind: i32,
    slice: tokio::sync::Mutex<(usize, Vec<Card>)>,
}
impl Group {
    async fn read(&self, db: &Database, start: usize, limit: usize) -> Result<Vec<Card>> {
        let mut previous = self.slice.lock().await;
        let (old, rows) = &*previous;
        let end = start + limit;
        let left = start.max(*old);
        let right = end.min(*old + rows.len());
        #[cfg(test)]
        if left >= right || start < left || right < end {
            CATALOG_READS.fetch_add(1, Ordering::Relaxed);
        }
        let next = if left >= right {
            db.page(self.query.clone(), start, limit).await?
        } else {
            let mut page = Vec::with_capacity(limit);
            if start < left {
                page.extend(db.page(self.query.clone(), start, left - start).await?);
            }
            page.extend_from_slice(&rows[left - *old..right - *old]);
            if right < end {
                page.extend(db.page(self.query.clone(), right, end - right).await?);
            }
            page
        };
        *previous = (start, next.clone());
        Ok(next)
    }
}
#[derive(Default)]
pub(super) struct Browser {
    route: Route,
    history: Vec<Route>,
    groups: Arc<OnceCell<Vec<Group>>>,
    generation: Arc<AtomicU64>,
    task: Option<JoinHandle<()>>,
    first: usize,
    capacity: usize,
    grid: bool,
}
impl Drop for Browser {
    fn drop(&mut self) {
        self.cancel();
    }
}
impl Browser {
    fn cancel(&mut self) {
        self.generation.fetch_add(1, Ordering::Relaxed);
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
    pub fn visit(&mut self, route: Route, settings: &Settings, remember: bool) {
        self.cancel();
        if remember && (self.route.page != route.page || self.route.id != route.id) {
            if self.history.len() >= 32 {
                self.history.remove(0);
            }
            self.history.push(self.route.clone());
        }
        self.grid = route
            .section()
            .is_some_and(|s| !settings.list_views.contains(&s));
        self.route = route;
        self.first = 0;
        self.groups = Arc::default();
    }
}

impl Connected {
    pub(super) async fn navigate(
        &mut self,
        view: &View,
        route: Route,
        settings: &Settings,
        remember: bool,
    ) -> Result<()> {
        self.page = route.page;
        self.browser.visit(route, settings, remember);
        let page = self.page;
        view.show(move |ui| {
            ui.set_page(page);
            ui.set_error("".into());
            if page != 2 {
                ui.set_lyrics(ModelRc::default());
            }
        });
        self.render(view, true);
        if page == 2 {
            self.lyric_page(view);
        } else if let Some(task) = self.lyric_job.take() {
            task.abort();
        }
        Ok(())
    }
    pub(super) async fn library(
        &mut self,
        view: &View,
        action: Action,
        paths: &Paths,
        settings: &mut Settings,
    ) -> Result<()> {
        use Action::*;
        let browser = &mut self.browser;
        match action {
            Playlist(op, id, value) => return self.edit_list(view, settings, &op, id, value).await,
            Open(route) => return self.navigate(view, route, settings, true).await,
            Back => {
                let prev = browser.history.pop().unwrap_or_default();
                return self.navigate(view, prev, settings, false).await;
            }
            Search(term) if self.page == 7 => {
                browser.route.term = term;
                browser.first = 0;
            }
            Search(_) => return Ok(()),
            Range(first, capacity) => {
                if (first != browser.first || capacity != browser.capacity)
                    && !matches!(self.page, 0 | 2 | 8)
                {
                    browser.first = first;
                    browser.capacity = capacity;
                    self.render(view, false);
                }
                return Ok(());
            }
            Sort => {
                browser.route.descending = !browser.route.descending;
                browser.first = 0;
            }
            View => {
                let Some(section) = browser.route.section() else {
                    return Ok(());
                };
                if browser.grid {
                    settings.list_views.insert(section);
                } else {
                    settings.list_views.remove(&section);
                }
                paths.save(settings)?;
                browser.grid = !browser.grid;
                browser.first = 0;
            }
            Play(key, index, shuffle) => {
                let ids = self.db.keys(browser.route.tracks()).await?;
                if ids.is_empty() {
                    return Err(Error::Missing);
                }
                let start = match key {
                    Some(k) if ids.get(index) == Some(&k) => index,
                    Some(k) => ids.iter().position(|v| *v == k).ok_or(Error::Missing)?,
                    None => 0,
                };
                let queue = Queue::collection(ids.into_iter().skip(start), shuffle);
                return self.request(Request::Start(queue));
            }
            Add(key, next) => return self.request(Request::Control(Command::Enqueue(key, next))),
            Favorite(id, on) => {
                self.session.favorite(&id, on).await?;
                if self.browser.route.page == 9 && self.browser.route.id == id {
                    self.browser.route.liked = on;
                    view.show(move |ui| {
                        let lib = ui.global::<Library>();
                        let mut row = lib.get_heading();
                        if row.id == id {
                            row.liked = on;
                            lib.set_heading(row);
                        }
                    });
                } else {
                    self.sync.refresh();
                }
                return Ok(());
            }
        }
        browser.groups = Arc::default();
        self.render(view, true);
        Ok(())
    }
    async fn edit_list(
        &mut self,
        view: &View,
        settings: &Settings,
        op: &str,
        id: String,
        value: String,
    ) -> Result<()> {
        let value = value.trim();
        match op {
            "lists" => {
                let offset = value.parse::<usize>().unwrap_or_default();
                let query = Query::new(Shelf::Playlists);
                let mut cards = self.db.page(query, offset, 41).await?;
                let more = cards.len() > 40;
                cards.truncate(40);
                view.show(move |ui| {
                    let lib = ui.global::<Library>();
                    lib.set_choices(model(
                        cards
                            .into_iter()
                            .map(|card| LibraryRow {
                                title: card.title.into(),
                                id: card.id.into(),
                                ..Default::default()
                            })
                            .collect(),
                    ));
                    lib.set_more_lists(more);
                    lib.set_list_start(offset as i32);
                });
                return Ok(());
            }
            "create" if !value.is_empty() => {
                self.session.create_playlist(value, &id).await?;
            }
            "add" => {
                let list = self.session.playlist_details(value).await?;
                self.session.add_to_playlist(&list, &id).await?;
            }
            _ if self.page == 11 => {
                let current = self.browser.route.id.clone();
                if matches!(op, "remove" | "up" | "down")
                    && !self.db.unique_entry(current.clone(), id.clone()).await?
                {
                    view.error(tr(
                        "Jellyfin не различает повторы трека. Изменение отменено.",
                        "Jellyfin cannot distinguish duplicate entries. No changes made.",
                    ));
                    return Ok(());
                }
                let list = self.session.playlist_details(&current).await?;
                match op {
                    "delete" if id == current => {
                        self.session.delete_playlist(&list).await?;
                        self.navigate(view, Route::new(6), settings, false).await?;
                    }
                    "rename" if id == current && !value.is_empty() => {
                        self.session.rename_playlist(&list, value).await?;
                        self.browser.route.title = value.into();
                        let name = value.to_string();
                        view.show(move |ui| {
                            let lib = ui.global::<Library>();
                            let mut header = lib.get_heading();
                            header.title = name.into();
                            lib.set_heading(header);
                        });
                    }
                    "remove" => self.session.remove_entry(&list, &id).await?,
                    "up" | "down" => {
                        let pos = self
                            .db
                            .adjacent_position(current, id.clone(), op == "down")
                            .await?;
                        self.session.move_entry(&list, &id, pos).await?;
                    }
                    _ => return Err(Error::Denied),
                }
            }
            _ => return Err(Error::Denied),
        }
        self.sync.refresh();
        Ok(())
    }
    pub(super) fn request(&self, req: Request) -> Result<()> {
        if self.worker.send(req) {
            Ok(())
        } else {
            Err(Error::Unavailable)
        }
    }
    pub(super) fn reload(&mut self, view: &View) {
        self.browser.groups = Arc::default();
        self.render(view, false)
    }
    fn render(&mut self, view: &View, reset: bool) {
        let b = &mut self.browser;
        b.cancel();
        let generation = b.generation.clone();
        let current = generation.load(Ordering::Relaxed);
        let route = b.route.clone();
        let page = route.page;
        let grid = b.grid;
        let first = b.first;
        let term = route.term.clone();
        let (id, title, subtitle, liked, descending) = (
            route.id.clone(),
            route.title.clone(),
            route.subtitle.clone(),
            route.liked,
            route.descending,
        );
        let empty = matches!(page, 0 | 2 | 8) || (page == 7 && term.trim().is_empty());
        if reset {
            view.show(move |ui| {
                let lib = ui.global::<Library>();
                lib.set_rows(ModelRc::default());
                lib.set_count(0);
                lib.set_offset(0);
                lib.set_grid(grid);
                lib.set_loading(!empty);
                lib.set_problem("".into());
                lib.set_descending(descending);
                if lib.get_term() != term {
                    lib.set_term(term.into());
                }
                lib.set_heading(LibraryRow {
                    kind: page,
                    id: id.into(),
                    title: title.into(),
                    subtitle: subtitle.into(),
                    liked,
                    ..Default::default()
                });
                lib.set_revision(lib.get_revision().wrapping_add(1));
            });
        }
        if empty {
            return;
        }
        let fetch = Fetch {
            route,
            first,
            capacity: b.capacity.clamp(24, 200),
            grid,
            db: self.db.clone(),
            art: self.art.clone(),
            session: self.session.clone(),
            view: view.clone(),
            groups: b.groups.clone(),
            generation,
            current,
        };
        b.task = Some(tokio::spawn(async move {
            if reset && page == 7 {
                tokio::time::sleep(Duration::from_millis(180)).await;
            }
            if let Err(e) = fetch.load().await {
                fetch.show(move |ui| {
                    let lib = ui.global::<Library>();
                    lib.set_loading(false);
                    lib.set_problem(error_text(e).into());
                });
            }
        }));
    }
}

struct Fetch {
    route: Route,
    first: usize,
    capacity: usize,
    grid: bool,
    db: Database,
    art: Arc<Artwork>,
    session: Session,
    view: View,
    groups: Arc<OnceCell<Vec<Group>>>,
    generation: Arc<AtomicU64>,
    current: u64,
}
struct Cell {
    card: Card,
    kind: i32,
    index: usize,
}

fn subtitle(item: &Item, album: bool) -> String {
    if !album {
        return artist(item);
    }
    let mut name = if item.album_artists.is_empty() {
        artist(item)
    } else {
        item.album_artists
            .iter()
            .map(|a| a.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    if let Some(year) = item.production_year {
        name.push_str(&format!(" · {year}"));
    }
    name
}
fn row(cell: Cell) -> LibraryRow {
    let Cell { card, kind, index } = cell;
    let item = card.item;
    let mut result = LibraryRow {
        kind,
        id: card.id.into(),
        title: card.title.into(),
        key: card.key.map(|v| v.to_string()).unwrap_or_default().into(),
        position: index as i32,
        entry: card.entry.unwrap_or_default().into(),
        ..Default::default()
    };
    if let Some(item) = item {
        result.subtitle = subtitle(&item, kind == 9).into();
        if kind == 1 {
            result.time = item
                .run_time_ticks
                .map(|t| clock(t as f64 / 1e7))
                .unwrap_or_default()
                .into();
            result.artist_id = item
                .artist_items
                .first()
                .map(|a| a.id.as_str())
                .unwrap_or_default()
                .into();
            result.artist = item
                .artist_items
                .first()
                .map(|a| a.name.as_str())
                .unwrap_or_default()
                .into();
            result.number = item
                .index_number
                .map(|v| v.to_string())
                .unwrap_or_default()
                .into();
            result.liked = item.favorite();
            result.album_id = item.album_id.unwrap_or_default().into();
            result.album = item.album.unwrap_or_default().into();
        }
    } else if kind > 0 {
        result.subtitle = format!("{} · {}", tr("Треков", "Tracks"), card.count).into();
    }
    result
}
impl Fetch {
    fn show(&self, f: impl FnOnce(AppWindow) + Send + 'static) {
        let generation = self.generation.clone();
        let current = self.current;
        self.view.show(move |ui| {
            if generation.load(Ordering::Relaxed) == current {
                f(ui)
            }
        });
    }
    async fn groups(&self) -> Result<Vec<Group>> {
        let mut start = 0;
        let mut groups = Vec::new();
        let shelves = self.route.shelves();
        let grouped = shelves.len() > 1;
        for shelf in shelves {
            let (kind, label) = match shelf {
                Shelf::Albums | Shelf::ArtistAlbums(_) => (9, tr("Альбомы", "Albums")),
                Shelf::Artists => (10, tr("Исполнители", "Artists")),
                Shelf::Playlists => (11, tr("Плейлисты", "Playlists")),
                _ => (1, tr("Треки", "Tracks")),
            };
            let query = self.route.query(shelf);
            #[cfg(test)]
            CATALOG_READS.fetch_add(1, Ordering::Relaxed);
            let count = self.db.count(query.clone()).await?;
            if count == 0 {
                continue;
            }
            if grouped {
                start += 1;
            }
            groups.push(Group {
                query,
                slice: Default::default(),
                start,
                count,
                kind,
                label: if grouped { label } else { "" },
            });
            start += count;
        }
        Ok(groups)
    }
    async fn load(&self) -> Result<()> {
        let groups = self.groups.get_or_try_init(|| self.groups()).await?;
        let total = groups.last().map_or(0, |g| g.start + g.count);
        let first = self.first.min(total.saturating_sub(1));
        let end = (first + self.capacity).min(total);
        let mut cells = Vec::new();
        for group in groups {
            if !group.label.is_empty() && (first..end).contains(&(group.start - 1)) {
                cells.push(Cell {
                    kind: -1,
                    index: 0,
                    card: Card {
                        id: String::new(),
                        title: group.label.into(),
                        key: None,
                        item: None,
                        entry: None,
                        position: None,
                        count: 0,
                    },
                });
            }
            let start = group.start.max(first);
            let limit = (group.start + group.count).min(end).saturating_sub(start);
            if limit == 0 {
                continue;
            }
            let offset = start - group.start;
            let cards = group.read(&self.db, offset, limit).await?;
            cells.extend(cards.into_iter().enumerate().map(|(i, card)| Cell {
                card,
                index: offset + i,
                kind: group.kind,
            }));
        }
        let count = groups.iter().find(|g| g.kind == 1).map_or(0, |g| g.count);
        let mut heading = None;
        if first == 0 && self.route.page >= 9 {
            let mut title = String::new();
            if self.route.page == 9
                && let Some(item) = cells.first().and_then(|c| c.card.item.as_ref())
            {
                title = subtitle(item, true) + " · ";
            }
            heading = Some(format!("{title}{} · {count}", tr("Треков", "Tracks")));
        }
        let mut covers = Vec::new();
        let mut details = Vec::new();
        for (i, cell) in cells.iter().enumerate() {
            if cell.kind == 10 {
                details.push((Some(i), cell.card.id.clone()));
            }
            if let Some(item) = &cell.card.item {
                let track = cell.kind == 1;
                let image = item
                    .image_tags
                    .get("Primary")
                    .filter(|_| track)
                    .map(|t| (&item.id, t))
                    .or_else(|| {
                        item.album_id
                            .as_ref()
                            .zip(item.album_primary_image_tag.as_ref())
                    })
                    .or_else(|| item.image_tags.get("Primary").map(|t| (&item.id, t)));
                if let Some((id, tag)) = image {
                    covers.push((Some(i), id.clone(), tag.clone()));
                    if i == 0 && first == 0 && self.route.page == 9 {
                        covers.push((None, id.clone(), tag.clone()));
                    }
                }
            }
        }
        if first == 0 && matches!(self.route.page, 9 | 10) {
            details.push((None, self.route.id.clone()));
        }
        self.show(move |ui| {
            let lib = ui.global::<Library>();
            lib.set_offset(first as i32);
            lib.set_rows(model(cells.into_iter().map(row).collect()));
            lib.set_count(total as i32);
            lib.set_loading(false);
            lib.set_problem("".into());
            if let Some(subtitle) = heading {
                let mut header = lib.get_heading();
                header.subtitle = subtitle.into();
                lib.set_heading(header);
            }
        });
        if !details.is_empty() {
            let ids: Vec<_> = details.iter().map(|(_, id)| id.clone()).collect();
            for chunk in ids.chunks(100) {
                let Ok(items) = self.session.details(chunk).await else {
                    continue;
                };
                for item in items {
                    let Some((index, _)) = details.iter().find(|(_, id)| *id == item.id) else {
                        continue;
                    };
                    if index.is_none()
                        && let Some(data) = item.user_data
                    {
                        self.show(move |ui| {
                            let lib = ui.global::<Library>();
                            let mut header = lib.get_heading();
                            header.liked = data.is_favorite;
                            lib.set_heading(header);
                        });
                    }
                    if let Some(tag) = item.image_tags.get("Primary") {
                        covers.push((*index, item.id, tag.clone()));
                    }
                }
            }
        }
        let mut jobs = JoinSet::new();
        for (index, id, tag) in covers {
            let art = self.art.clone();
            let size = if index.is_none() {
                208
            } else if self.grid {
                312
            } else {
                80
            };
            jobs.spawn(async move {
                let image = art.get(&id, &tag, size).await.ok()?;
                Some((
                    index,
                    SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                        image.as_raw(),
                        image.width(),
                        image.height(),
                    ),
                ))
            });
        }
        while let Some(out) = jobs.join_next().await {
            if let Ok(Some((index, pixels))) = out {
                self.show(move |ui| {
                    let lib = ui.global::<Library>();
                    let cover = Image::from_rgba8(pixels);
                    if let Some(i) = index {
                        let rows = lib.get_rows();
                        if let Some(mut row) = rows.row_data(i) {
                            row.cover = cover;
                            rows.set_row_data(i, row);
                        }
                    } else {
                        let mut row = lib.get_heading();
                        row.cover = cover;
                        lib.set_heading(row);
                    }
                })
            }
        }
        Ok(())
    }
}
