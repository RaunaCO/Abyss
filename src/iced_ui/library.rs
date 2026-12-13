//! Navigation, page data, session, search, sorting, the local library and
//! playlist editing. Same rules as the GPUI reference (`src/ui/mod.rs`,
//! `search_menu.rs`, `sort.rs`, `local.rs`, `library.rs`, `playlists.rs`).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use iced::Task;

use super::{blocking, App, Callback, Dialog, LoginState, Message, RemoveKind};
use crate::shared::{into_load, Load, Page};
use crate::tidal::*;

/// Pause after typing before the quick search asks TIDAL.
const DEBOUNCE: Duration = Duration::from_millis(220);

// ------------------------------------------------------------------ sorting

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SortKey {
    Added,
    Name,
    Artist,
    Album,
    Year,
    Duration,
    Count,
    Rating,
}

impl SortKey {
    /// Shorter label for narrow layouts (the Library selector).
    pub fn short_label(self) -> &'static str {
        match self {
            SortKey::Added => crate::i18n::t("sort.added"),
            SortKey::Name => crate::i18n::t("a_z"),
            SortKey::Year => crate::i18n::t("year"),
            SortKey::Count => crate::i18n::t("tracks"),
            other => other.label(),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SortKey::Added => crate::i18n::t("date_added"),
            SortKey::Name => crate::i18n::t("alphabetical"),
            SortKey::Artist => crate::i18n::t("artist"),
            SortKey::Album => crate::i18n::t("album"),
            SortKey::Year => crate::i18n::t("release_year"),
            SortKey::Duration => crate::i18n::t("duration"),
            SortKey::Count => crate::i18n::t("track_count"),
            SortKey::Rating => crate::i18n::t("rating.label"),
        }
    }
    pub fn code(self) -> &'static str {
        match self {
            SortKey::Added => "added",
            SortKey::Name => "name",
            SortKey::Artist => "artist",
            SortKey::Album => "album",
            SortKey::Year => "year",
            SortKey::Duration => "duration",
            SortKey::Count => "count",
            SortKey::Rating => "rating",
        }
    }
    pub fn from_code(s: &str) -> Self {
        match s {
            "name" => SortKey::Name,
            "artist" => SortKey::Artist,
            "album" => SortKey::Album,
            "year" => SortKey::Year,
            "duration" => SortKey::Duration,
            "count" => SortKey::Count,
            "rating" => SortKey::Rating,
            _ => SortKey::Added,
        }
    }
}

pub fn sort_options(section: &str) -> &'static [SortKey] {
    match section {
        "tracks" => &[SortKey::Added, SortKey::Name, SortKey::Artist, SortKey::Album, SortKey::Duration, SortKey::Rating],
        "albums" => &[SortKey::Added, SortKey::Name, SortKey::Artist, SortKey::Year, SortKey::Rating],
        "artists" => &[SortKey::Added, SortKey::Name],
        "playlists" => &[SortKey::Added, SortKey::Name, SortKey::Count],
        _ => &[SortKey::Added, SortKey::Name],
    }
}

fn text_key(s: &str) -> String {
    let s = s.trim().to_lowercase();
    s.strip_prefix("the ").map(str::to_string).unwrap_or(s)
}

/// Remember the API ("date added") order of a list the first time each item is seen.
fn rank<T>(ranks: &mut HashMap<String, i64>, list: &[T], id: impl Fn(&T) -> String) {
    let fresh: Vec<String> = list.iter().map(&id).filter(|k| !ranks.contains_key(k)).collect();
    if fresh.is_empty() {
        return;
    }
    if ranks.is_empty() {
        for (i, k) in list.iter().map(&id).enumerate() {
            ranks.insert(k, i as i64);
        }
    } else {
        // Items added later (e.g. a new favourite) count as the newest.
        let min = ranks.values().copied().min().unwrap_or(0);
        for (i, k) in fresh.into_iter().enumerate() {
            ranks.insert(k, min - 1 - i as i64);
        }
    }
}

/// The Library category of `page`, if it is one.
pub fn lib_section(page: &Page) -> Option<&'static str> {
    match page {
        Page::MyTracks => Some("tracks"),
        Page::MyAlbums => Some("albums"),
        Page::MyArtists => Some("artists"),
        _ => None,
    }
}

pub fn lib_page_of(section: &str) -> Page {
    match section {
        "albums" => Page::MyAlbums,
        "artists" => Page::MyArtists,
        _ => Page::MyTracks,
    }
}

/// Where position `index` lands once every entry not marked in `keep` is removed.
fn index_after_removal(keep: &[bool], index: usize) -> usize {
    keep.iter().take(index).filter(|k| **k).count()
}

fn playlist_is_editable(playlist: &Playlist, uid: Option<u64>) -> bool {
    match playlist.effective_source() {
        Source::Local => playlist.editable,
        Source::YtMusic => playlist.editable,
        Source::Tidal => match uid {
            Some(u) if u != 0 => {
                if playlist.creator_id != 0 {
                    playlist.creator_id == u
                } else {
                    playlist.editable
                }
            }
            _ => false,
        },
    }
}

#[cfg(test)]
fn library_indices<T>(items: &[T], query: &str, matches: impl Fn(&T, &str) -> bool) -> Vec<usize> {
    if query.is_empty() {
        return (0..items.len()).collect();
    }
    items.iter().enumerate().filter_map(|(i, item)| matches(item, query).then_some(i)).collect()
}

fn remove_failure<K: Eq + std::hash::Hash, T>(cache: &mut HashMap<K, Load<T>>, key: &K) {
    if matches!(cache.get(key), Some(Load::Failed(_))) {
        cache.remove(key);
    }
}

impl App {
    // -------------------------------------------------------------- session

    pub(super) fn after_login(&mut self) -> Task<Message> {
        {
            let mut s = self.settings.lock();
            if s.preferred_service == "local" {
                s.preferred_service = "tidal".into();
                s.save();
            }
        }
        self.search.clear();
        let session = self.fetch(|t| t.load_session(), |_, _| Task::none());
        Task::batch([session, self.load_page_data(), self.load_library()])
    }

    pub(super) fn reset_data(&mut self) {
        self.data_epoch = self.data_epoch.wrapping_add(1);
        self.home = Load::Idle;
        self.home_extra.clear();
        self.home_loaded = None;
        self.explore = Load::Idle;
        self.browse.clear();
        self.albums.clear();
        self.album_extra.clear();
        self.playlists.clear();
        self.artists.clear();
        self.profiles.clear();
        self.mixes.clear();
        self.search.clear();
        self.search_gen = self.search_gen.wrapping_add(1);
        self.search_open = false;
        self.search_query.clear();
        self.sort_ranks.clear();
        self.fav_ids.clear();
        self.fav_ids.extend(self.yt_like_ids.iter().copied());
        self.fav_artist_ids.clear();
        self.fav_artist_ids.extend(self.yt_artist_ids.iter().copied());
        self.fav_album_ids.clear();
        self.fav_album_ids.extend(self.yt_album_ids.iter().copied());
        self.fav_tracks = Load::Idle;
        self.fav_albums = Load::Idle;
        self.fav_artists = Load::Idle;
        self.my_playlists = Load::Idle;
        self.my_mixes = Load::Idle;
        self.local_changed();
    }

    pub fn start_login(&mut self) -> Task<Message> {
        if matches!(self.login, LoginState::Starting | LoginState::Waiting(_)) {
            return Task::none();
        }
        self.login = LoginState::Starting;
        let attempt = self.tidal.begin_session_attempt();
        self.fetch(
            move |t| t.start_device_login(attempt),
            |app, r| match r {
                Ok(code) => {
                    let _ = open::that(&code.verification_uri);
                    app.login = LoginState::Waiting(code.clone());
                    app.poll_login(code, Instant::now())
                }
                Err(e) => {
                    app.login = LoginState::Failed(format!("{e:#}"));
                    Task::none()
                }
            },
        )
    }

    /// One poll of the device login, then the next after `interval` seconds.
    fn poll_login(&mut self, code: DeviceCode, started: Instant) -> Task<Message> {
        let tidal = self.tidal.clone();
        let c = code.clone();
        Task::perform(
            blocking(move || {
                std::thread::sleep(Duration::from_secs(c.interval.max(1)));
                tidal.poll_device_login(&c)
            }),
            move |r| {
                Message::Done(Callback::new(move |app: &mut App| {
                    if !matches!(&app.login, LoginState::Waiting(active) if active.device_code == code.device_code) {
                        return Task::none();
                    }
                    match r {
                        Ok(PollResult::Done) => {
                            app.login = LoginState::Idle;
                            app.signed_in = true;
                            app.after_login()
                        }
                        Ok(PollResult::Pending) if started.elapsed() < Duration::from_secs(code.expires_in) => {
                            app.poll_login(code, started)
                        }
                        Ok(PollResult::Pending) => {
                            app.login = LoginState::Failed(crate::i18n::t("the_code_expired_try_again").into());
                            Task::none()
                        }
                        Err(e) => {
                            app.login = LoginState::Failed(format!("{e:#}"));
                            Task::none()
                        }
                    }
                }))
            },
        )
    }

    /// Sign out of TIDAL only; leaves YouTube Music and local files untouched.
    pub fn sign_out(&mut self) -> Task<Message> {
        if self.now.as_ref().is_some_and(|n| n.track.is_tidal()) {
            self.player.send(crate::audio::Cmd::Stop);
            self.now = None;
            self.resume_at = None;
            self.snap.paused = true;
        }
        // Positions into the queue move when TIDAL items leave it.
        let keep: Vec<bool> = self.queue.iter().map(|q| !q.track.is_tidal()).collect();
        if let Some(now) = &mut self.now {
            now.index = index_after_removal(&keep, now.index);
        }
        if let Some((index, _)) = &mut self.resume_at {
            *index = index_after_removal(&keep, *index);
        }
        self.queue.retain(|q| !q.track.is_tidal());
        if let Some(unsh) = &mut self.unshuffled {
            unsh.retain(|q| !q.track.is_tidal());
        }
        self.tidal.sign_out();
        self.signed_in = false;
        self.login = LoginState::Idle;
        self.login_busy = false;
        self.reset_data();
        Task::none()
    }

    /// Fetch YouTube Music account name and avatar (InnerTube `account/account_menu`).
    pub fn fetch_yt_account_profile(&mut self) -> Task<Message> {
        let (enabled, signed) = {
            let s = self.settings.lock();
            (s.ytmusic_enabled, s.ytmusic_signed_in)
        };
        if !(enabled && signed) {
            return Task::none();
        }
        let yt = self.ytmusic.clone();
        Task::perform(blocking(move || crate::ytmusic::api::account_menu(&yt)), |res| {
            Message::Done(Callback::new(move |app: &mut App| {
                let mut account_switched = false;
                if let Ok(info) = res {
                    let mut s = app.settings.lock();
                    if s.ytmusic_signed_in {
                        let old_key = s.ytmusic_account_key.clone();
                        let old_scope = crate::ytmusic::cache::scope_key(true, old_key.as_deref());
                        let legacy_name_scope = if old_key.is_none() {
                            s.ytmusic_account.as_deref().map(|n| crate::ytmusic::cache::scope_key(true, Some(n)))
                        } else {
                            None
                        };
                        let new_key = crate::ytmusic::cache::stable_account_key(info.handle.as_deref(), old_key.as_deref());
                        let new_scope = crate::ytmusic::cache::scope_key(true, Some(&new_key));
                        if old_scope != new_scope {
                            if crate::ytmusic::cache::can_migrate_key(old_key.as_deref(), &new_key) {
                                crate::ytmusic::cache::migrate_entry(&old_scope, &new_scope, "library", "all");
                                if let Some(leg) = legacy_name_scope.as_deref() {
                                    crate::ytmusic::cache::migrate_entry(leg, &new_scope, "library", "all");
                                }
                            } else {
                                // Switched to a different Google account inside WebView2: never share cache.
                                account_switched = true;
                            }
                        }
                        s.ytmusic_account_key = Some(new_key);
                        if !info.name.is_empty() {
                            s.ytmusic_account = Some(info.name);
                        }
                        if info.picture.is_some() {
                            s.ytmusic_picture = info.picture;
                        }
                        s.save();
                    }
                }
                if account_switched {
                    app.clear_yt_likes();
                    app.yt_tracks = Load::Idle;
                    app.yt_albums = Load::Idle;
                    app.yt_artists = Load::Idle;
                    app.yt_playlists = Load::Idle;
                    app.rebuild_library();
                    return app.load_yt_library_mode(true);
                }
                Task::none()
            }))
        })
    }

    pub fn load_library(&mut self) -> Task<Message> {
        self.my_playlists = Load::Loading;
        let a = self.fetch(
            |t| t.my_playlists(),
            |app, r| {
                app.my_playlists = into_load(r);
                app.apply_sorts();
                Task::none()
            },
        );
        let b = self.fetch(
            |t| t.favorite_ids(),
            |app, r| {
                if let Ok((ids, artists)) = r {
                    apply_tidal_fav_ids(&mut app.fav_ids, &app.yt_like_ids, ids);
                    apply_tidal_fav_ids(&mut app.fav_artist_ids, &app.yt_artist_ids, artists);
                }
                Task::none()
            },
        );
        let c = self.fetch(
            |t| t.favorite_albums(),
            |app, r| {
                if let Ok(a) = &r {
                    apply_tidal_fav_ids(&mut app.fav_album_ids, &app.yt_album_ids, a.iter().map(|a| a.id));
                }
                app.fav_albums = into_load(r);
                app.apply_sorts();
                Task::none()
            },
        );
        Task::batch([a, b, c])
    }

    // ----------------------------------------------------------- navigation

    pub fn navigate(&mut self, page: Page) -> Task<Message> {
        if !self.signed_in {
            match page {
                Page::Settings | Page::MyTracks | Page::MyAlbums | Page::MyArtists | Page::MyPlaylists | Page::Search(_) => {}
                Page::Playlist(ref u)
                    if crate::mixed_playlists::is_mixed_id(u) || (u.starts_with("yt:") && self.settings.lock().ytmusic_enabled) => {}
                Page::Album(ref id) | Page::Artist(ref id)
                    if id.is_local() || id.is_virtual() || (id.is_yt() && self.settings.lock().ytmusic_enabled) => {}
                Page::Home => {
                    self.player.send(crate::audio::Cmd::Pause);
                    self.ytmusic.pause();
                    self.snap.paused = true;
                }
                _ => return Task::none(),
            }
        }
        log::info!("navigate -> {page:?}");
        if page == self.page {
            if self.now_playing_open {
                return self.toggle_now_playing();
            }
            return Task::none();
        }
        let old = std::mem::replace(&mut self.page, page);
        self.back.push(old);
        self.forward.clear();
        self.menu = None;
        self.nav_dir = 1.0;
        self.page_changed()
    }

    pub fn go_back(&mut self) -> Task<Message> {
        if let Some(p) = self.back.pop() {
            let old = std::mem::replace(&mut self.page, p);
            self.forward.push(old);
            self.nav_dir = -1.0;
            return self.page_changed();
        }
        Task::none()
    }

    pub fn go_forward(&mut self) -> Task<Message> {
        if let Some(p) = self.forward.pop() {
            let old = std::mem::replace(&mut self.page, p);
            self.back.push(old);
            self.nav_dir = 1.0;
            return self.page_changed();
        }
        Task::none()
    }

    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }
    pub fn can_go_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    fn page_changed(&mut self) -> Task<Message> {
        let mut tasks = Vec::new();
        if self.now_playing_open {
            tasks.push(self.toggle_now_playing());
        }
        self.filter.clear();
        self.artist_source_filter = super::ArtistSourceFilter::All;
        self.page_at = Instant::now();
        self.page_scroll = 0.0;
        if lib_section(&self.page).is_some() {
            self.after_library_switch();
        }
        tasks.push(self.load_page_data());
        tasks.push(iced::widget::operation::scroll_to(
            super::pages::PAGE_SCROLL,
            iced::widget::scrollable::AbsoluteOffset { x: 0.0, y: 0.0 },
        ));
        Task::batch(tasks)
    }

    /// Library as last shown (category remembered between sessions).
    pub fn library_page(&self) -> Page {
        lib_page_of(&self.settings.lock().lib_last)
    }

    /// Show `section` in Library: swapped in place from inside it, an ordinary
    /// navigation from elsewhere.
    pub fn set_library_cat(&mut self, section: &'static str) -> Task<Message> {
        let target = lib_page_of(section);
        if lib_section(&self.page).is_none() {
            return self.navigate(target);
        }
        if self.page == target {
            return Task::none();
        }
        self.page = target;
        self.after_library_switch();
        self.page_scroll = 0.0;
        Task::batch([
            self.load_page_data(),
            iced::widget::operation::scroll_to(super::pages::PAGE_SCROLL, iced::widget::scrollable::AbsoluteOffset { x: 0.0, y: 0.0 }),
        ])
    }

    fn after_library_switch(&mut self) {
        let Some(sec) = lib_section(&self.page) else { return };
        {
            let mut s = self.settings.lock();
            if s.lib_last != sec {
                s.lib_last = sec.to_string();
                s.save();
            }
        }
        // Each category keeps its own search.
        self.filter = self.lib_queries.get(sec).cloned().unwrap_or_default();
        self.refresh_lib_shown();
        self.menu = None;
        self.expanded_album = None;
    }

    /// Grid (true) or list for a category; albums and artists start as grids.
    pub fn lib_grid(&self, section: &str) -> bool {
        self.settings.lock().lib_grid.get(section).copied().unwrap_or(section != "tracks")
    }

    pub fn set_lib_grid(&mut self, section: &'static str, grid: bool) {
        if self.lib_grid(section) == grid {
            return;
        }
        let mut s = self.settings.lock();
        s.lib_grid.insert(section.to_string(), grid);
        s.save();
        drop(s);
        self.expanded_album = None;
    }

    /// Fetch one artist's page unless it is loaded (or local/virtual, which are built in memory).
    fn load_artist_page(&mut self, item_id: ItemId) -> Task<Message> {
        if self.artists.contains_key(&item_id.to_u64()) || item_id.is_local() || item_id.is_virtual() {
            return Task::none();
        }
        if let Some(id) = item_id.tidal_id() {
            self.artists.insert(id, Load::Loading);
            self.fetch(
                move |t| t.artist(id),
                move |app, mut r| {
                    if let Ok(page) = &mut r {
                        app.apply_overrides_to_artist_page(page);
                    }
                    let artist = r.as_ref().ok().map(|p| p.artist.clone());
                    app.artists.insert(id, into_load(r));
                    artist.map_or_else(Task::none, |a| app.lookup_artist_counterpart(&a))
                },
            )
        } else if let Some(cid) = item_id.yt_id().map(str::to_string) {
            let (enabled, scope, encrypt) = self.yt_cache_scope();
            if !enabled {
                return Task::none();
            }
            self.ytmusic.warm_up();
            let key = item_id.to_u64();
            let cached = crate::ytmusic::cache::get::<ArtistPage>(&scope, "artist", &cid);
            let needs_refresh = cached.needs_refresh();
            let mut tasks = Vec::new();
            if let Some(mut page) = cached.into_value() {
                self.apply_overrides_to_artist_page(&mut page);
                let artist = page.artist.clone();
                self.artists.insert(key, Load::Ready(page));
                tasks.push(self.lookup_artist_counterpart(&artist));
            } else {
                self.artists.insert(key, Load::Loading);
            }
            if needs_refresh {
                let yt = self.ytmusic.clone();
                tasks.push(Task::perform(
                    super::blocking(move || crate::ytmusic::api::artist_and_cache(&yt, &cid, &scope, encrypt)),
                    move |r| {
                        Message::Done(super::Callback::new(move |app: &mut App| {
                            if let Ok(mut page) = r {
                                app.apply_overrides_to_artist_page(&mut page);
                                let artist = page.artist.clone();
                                app.artists.insert(key, Load::Ready(page));
                                app.lookup_artist_counterpart(&artist)
                            } else if !app.artists.get(&key).is_some_and(Load::is_ready) {
                                app.artists.insert(key, into_load(r));
                                Task::none()
                            } else {
                                Task::none()
                            }
                        }))
                    },
                ));
            }
            Task::batch(tasks)
        } else {
            Task::none()
        }
    }

    /// Every source's version of the artist `id` when the Library shows them as one (the leader first).
    pub fn artist_members(&self, id: u64) -> Vec<Artist> {
        let mut out = match self.lib_artist_groups.iter().find(|g| g.members().any(|m| m.id == id)) {
            Some(group) => group.members().cloned().collect(),
            // An artist opened from outside the Library: its twin in the other source, if one was found.
            None => crate::identity::order(self.artist_lookup.get(&id).cloned().unwrap_or_default()),
        };
        // Also join a matching custom (virtual) artist when opening an unfollowed real artist from Search.
        if !crate::overlay::is_virtual_artist_id(id) {
            if let Some(Load::Ready(page)) = self.artists.get(&id) {
                if let Some((ck, _)) = self.custom_artists.canonical_key_and_name(&page.artist.name) {
                    if let Some(&va_id) = self.virtual_artist_key_to_id.get(&ck) {
                        if !out.iter().any(|m| m.id == va_id) {
                            if let Some(Load::Ready(va_page)) = self.artists.get(&va_id) {
                                if crate::identity::merge_artists(vec![page.artist.clone(), va_page.artist.clone()], &self.artist_links)
                                    .len()
                                    == 1
                                {
                                    if out.is_empty() {
                                        out.push(page.artist.clone());
                                    }
                                    out.push(va_page.artist.clone());
                                    out = crate::identity::order(out);
                                }
                            }
                        }
                    }
                }
            }
        }
        out
    }

    /// An artist opened from outside the Library groups: look for the same name in the
    /// other source (TIDAL for a YouTube Music artist and the reverse), so its page can
    /// join what both know.
    pub(super) fn lookup_artist_counterpart(&mut self, artist: &Artist) -> Task<Message> {
        let source = artist.effective_source();
        if source.is_local()
            || crate::overlay::is_virtual_artist_id(artist.id)
            || !self.artist_members(artist.id).is_empty()
            || !self.artist_lookup_started.insert(artist.id)
        {
            return Task::none();
        }
        let (artist, links, query) = (artist.clone(), self.artist_links.clone(), artist.name.clone());
        let other = if source.is_yt() { crate::tidal::Source::Tidal } else { crate::tidal::Source::YtMusic };
        let provider = self.providers.get(other);
        if !provider.is_signed_in(&self.settings.lock()) {
            return Task::none();
        }
        Task::perform(super::blocking(move || provider.search(&query)), move |r| {
            Message::Done(Callback::new(move |app: &mut App| {
                let found = r.ok().and_then(|res| crate::identity::counterpart(&artist, &res.artists, &links));
                app.adopt_counterpart(artist, found)
            }))
        })
    }

    fn adopt_counterpart(&mut self, artist: Artist, found: Option<Artist>) -> Task<Message> {
        self.artist_lookup_done.insert(artist.id);
        let Some(found) = found else { return Task::none() };
        let members = crate::identity::order(vec![artist.clone(), found.clone()]);
        self.artist_lookup.insert(artist.id, members.clone());
        self.artist_lookup.insert(found.id, members);
        // Remembered: next time both pages load at once, without searching.
        crate::identity::save_twins(&self.artist_lookup);
        self.load_artist_page(found.item_id())
    }

    /// The same song in the other sources (only known for tracks the Library lists).
    pub fn track_twins(&self, track: &Track) -> Vec<Track> {
        self.lib_track_twins.get(&track.id).cloned().unwrap_or_default()
    }

    /// The same album in the other sources: from the Library, or from any artist page already loaded.
    pub fn album_twins(&self, album: &Album) -> Vec<Album> {
        if let Some(g) = self.lib_album_groups.iter().find(|g| g.members().any(|m| m.id == album.id)) {
            return g.members().filter(|m| m.id != album.id).cloned().collect();
        }
        let mut pool: Vec<Album> = self.lib_albums.clone();
        for page in self.artists.values().filter_map(|l| l.ready()).chain(self.artist_merged.values().map(|(_, p)| p)) {
            pool.extend(page.albums.iter().chain(&page.singles).chain(&page.appears_on).cloned());
        }
        // Lists carry no track count for YT Music: the shapes learned from its pages fill them in.
        let pool: Vec<Album> = pool.into_iter().map(|a| crate::identity::with_shape(a, &self.yt_shapes)).collect();
        let album = crate::identity::with_shape(album.clone(), &self.yt_shapes);
        crate::identity::album_twin(&album, &pool, &self.artist_classes, &self.artist_links)
    }

    /// Remember the track count and length of every YT Music album page that is loaded.
    pub(super) fn learn_album_shapes(&mut self) {
        let mut learned = false;
        for (id, load) in &self.albums {
            let Some((album, tracks)) = load.ready() else { continue };
            if album.effective_source().is_yt() && !tracks.is_empty() && !self.yt_shapes.contains_key(id) {
                let secs: u32 = tracks.iter().map(|t| t.duration).sum();
                self.yt_shapes.insert(*id, (tracks.len() as u32, secs));
                learned = true;
            }
        }
        if learned {
            crate::identity::save_shapes(&self.yt_shapes);
            self.rebuild_library();
        }
    }

    /// While the Albums page is open, learn the shape of one YT Music album at a time (quietly:
    /// each is a page fetch, and it is done once per album, ever).
    pub(super) fn next_album_shape(&mut self) -> Task<Message> {
        if self.shape_inflight.is_some() || !matches!(self.page, Page::MyAlbums | Page::Artist(_) | Page::Album(_)) {
            return Task::none();
        }
        let (enabled, signed, scope, encrypt) = {
            let s = self.settings.lock();
            (
                s.ytmusic_enabled,
                s.ytmusic_signed_in,
                crate::ytmusic::cache::scope_key(s.ytmusic_signed_in, s.ytmusic_account_key.as_deref()),
                s.ytmusic_signed_in,
            )
        };
        if !(enabled && signed) {
            return Task::none();
        }
        // The YT Music albums the open page lists (or could be compared with).
        let mut shown: Vec<&Album> = Vec::new();
        match &self.page {
            Page::MyAlbums => shown.extend(self.yt_albums.ready().into_iter().flatten()),
            Page::Artist(item) => {
                let id = item.to_u64();
                let members = self.artist_members(id);
                let ids: Vec<u64> = if members.is_empty() { vec![id] } else { members.iter().map(|m| m.id).collect() };
                for page in ids.iter().filter_map(|i| self.artists.get(i).and_then(Load::ready)) {
                    shown.extend(page.albums.iter().chain(&page.singles).chain(&page.appears_on));
                }
            }
            _ => {
                for page in self.artists.values().filter_map(Load::ready) {
                    shown.extend(page.albums.iter().chain(&page.singles).chain(&page.appears_on));
                }
            }
        }
        let mut batch: Vec<(u64, String)> = Vec::new();
        let mut seen_batch = std::collections::HashSet::new();
        for a in shown {
            if !a.effective_source().is_yt() || self.yt_shapes.contains_key(&a.id) || self.shape_failed.contains(&a.id) {
                continue;
            }
            let item_id = a.item_id();
            let Some(bid) = item_id.yt_id() else { continue };
            if seen_batch.insert(a.id) {
                batch.push((a.id, bid.to_string()));
                if batch.len() >= 4 {
                    break;
                }
            }
        }
        let Some(&(first_id, _)) = batch.first() else { return Task::none() };
        self.shape_inflight = Some(first_id);
        let yt = self.ytmusic.clone();
        Task::perform(super::blocking(move || crate::ytmusic::api::album_shapes_batch(&yt, &batch, &scope, encrypt)), move |results| {
            Message::Done(super::Callback::new(move |app: &mut App| {
                app.shape_inflight = None;
                let mut learned = false;
                for (id, shape) in results {
                    match shape {
                        Some(s) => {
                            app.yt_shapes.insert(id, s);
                            learned = true;
                        }
                        None => {
                            app.shape_failed.insert(id);
                        }
                    }
                }
                if learned {
                    crate::identity::save_shapes(&app.yt_shapes);
                    app.rebuild_library();
                }
                Task::none()
            }))
        })
    }

    /// Forget the twins found for these artists (the user separated them).
    pub(super) fn forget_artist_twins(&mut self, ids: &[u64]) {
        for id in ids {
            self.artist_lookup.remove(id);
            self.artist_lookup_done.remove(id);
            self.artist_lookup_started.remove(id);
        }
        self.artist_merged.clear();
        crate::identity::save_twins(&self.artist_lookup);
    }

    /// Join the pages of a merged artist's sources once they are loaded (called from update).
    pub(super) fn cache_artist_merged(&mut self) {
        let Page::Artist(item) = &self.page else { return };
        let id = item.to_u64();
        let members = self.artist_members(id);
        if members.len() < 2 {
            return;
        }
        let ready: Vec<&ArtistPage> = members.iter().filter_map(|m| self.artists.get(&m.id).and_then(Load::ready)).collect();
        if ready.is_empty() {
            return;
        }
        let size: usize =
            ready.iter().map(|p| p.top_tracks.len() + p.albums.len() + p.singles.len() + p.appears_on.len() + p.similar.len()).sum();
        let stamp = (ready.len(), size + self.yt_shapes.len());
        if self.artist_merged.get(&id).is_some_and(|(s, _)| *s == stamp) {
            return;
        }
        let shaped: Vec<ArtistPage> = ready
            .iter()
            .map(|p| {
                let mut p = (*p).clone();
                for list in [&mut p.albums, &mut p.singles, &mut p.appears_on] {
                    *list = std::mem::take(list).into_iter().map(|a| crate::identity::with_shape(a, &self.yt_shapes)).collect();
                }
                p
            })
            .collect();
        let shaped: Vec<&ArtistPage> = shaped.iter().collect();
        if let Some(page) = crate::identity::merge_pages(&shaped) {
            self.artist_merged.insert(id, (stamp, page));
        }
    }

    /// Available source selector options for artist `id`, ordered consistently
    /// (`All · TIDAL · YouTube Music · Local · In Abyss`). Empty when the artist
    /// only has one source.
    pub fn artist_source_options(&self, id: u64) -> Vec<super::ArtistSourceFilter> {
        artist_source_options_for_members(&self.artist_members(id))
    }

    /// Active filter clamped to the options available for artist `id`.
    pub fn active_artist_filter(&self, id: u64) -> super::ArtistSourceFilter {
        let opts = self.artist_source_options(id);
        if opts.contains(&self.artist_source_filter) {
            self.artist_source_filter
        } else {
            super::ArtistSourceFilter::All
        }
    }

    /// Resolve the artist page to render (and play from) for artist `id` under `filter`.
    /// When a specific source is chosen, builds from that source's own `self.artists`
    /// entries (merging multiple members of the same source via `identity::merge_pages`),
    /// never by filtering the cross-source merged page.
    pub fn artist_page_for_filter(&self, id: u64, filter: super::ArtistSourceFilter) -> Option<ArtistPage> {
        let members = self.artist_members(id);
        match filter {
            super::ArtistSourceFilter::All => {
                if let Some((_, merged)) = self.artist_merged.get(&id) {
                    return Some(merged.clone());
                }
                if members.len() >= 2 {
                    let ready: Vec<&ArtistPage> = members.iter().filter_map(|m| self.artists.get(&m.id).and_then(Load::ready)).collect();
                    if let Some(p) = merge_shaped_artist_pages(&ready, &self.yt_shapes) {
                        return Some(p);
                    }
                }
                self.artists.get(&id).and_then(Load::ready).cloned()
            }
            super::ArtistSourceFilter::InAbyss => {
                let ready: Vec<&ArtistPage> = members
                    .iter()
                    .filter(|m| crate::overlay::is_virtual_artist_id(m.id))
                    .filter_map(|m| self.artists.get(&m.id).and_then(Load::ready))
                    .collect();
                merge_shaped_artist_pages(&ready, &self.yt_shapes)
            }
            super::ArtistSourceFilter::Source(src) => {
                let ready: Vec<&ArtistPage> = members
                    .iter()
                    .filter(|m| !crate::overlay::is_virtual_artist_id(m.id) && m.effective_source() == src)
                    .filter_map(|m| self.artists.get(&m.id).and_then(Load::ready))
                    .collect();
                merge_shaped_artist_pages(&ready, &self.yt_shapes)
            }
        }
    }

    /// First member's `Load` state matching `filter` (used when that source's page is still loading/failed).
    pub fn artist_filter_load_state(&self, id: u64, filter: super::ArtistSourceFilter) -> Option<&Load<ArtistPage>> {
        let members = self.artist_members(id);
        match filter {
            super::ArtistSourceFilter::All => self.artists.get(&id),
            super::ArtistSourceFilter::InAbyss => {
                members.iter().find(|m| crate::overlay::is_virtual_artist_id(m.id)).and_then(|m| self.artists.get(&m.id))
            }
            super::ArtistSourceFilter::Source(src) => members
                .iter()
                .find(|m| !crate::overlay::is_virtual_artist_id(m.id) && m.effective_source() == src)
                .and_then(|m| self.artists.get(&m.id)),
        }
    }

    pub fn load_page_data(&mut self) -> Task<Message> {
        let mut yt_task = Task::none();
        if matches!(self.page, Page::MyTracks | Page::MyAlbums | Page::MyArtists | Page::MyPlaylists) && self.yt_tracks.is_idle() {
            let load_yt = {
                let s = self.settings.lock();
                s.ytmusic_enabled && s.ytmusic_signed_in
            };
            if load_yt {
                yt_task = self.load_yt_library();
            }
        }
        let main = match self.page.clone() {
            Page::Home if self.home_tab == 0 && self.home.is_idle() => {
                self.home = Load::Loading;
                self.home_loaded = Some(Instant::now());
                self.fetch(
                    |t| t.home_feed("static"),
                    |app, r| {
                        app.home = into_load(r);
                        Task::none()
                    },
                )
            }
            // Coming back to Home after a while: refresh quietly, keeping what is shown.
            Page::Home if self.home_tab == 0 && self.home_loaded.is_some_and(|t| t.elapsed() > Duration::from_secs(90)) => {
                self.home_loaded = Some(Instant::now());
                self.fetch(
                    |t| t.home_feed("static"),
                    |app, r| {
                        if let Ok(rows) = r {
                            app.home = Load::Ready(rows);
                        }
                        Task::none()
                    },
                )
            }
            Page::Home if self.home_tab > 0 && !self.home_extra.contains_key(&self.home_tab) => {
                let tab = self.home_tab;
                self.load_feed_tab(tab)
            }
            Page::Explore if self.explore.is_idle() => {
                self.explore = Load::Loading;
                self.fetch(
                    |t| t.page("explore"),
                    |app, r| {
                        app.explore = into_load(r);
                        Task::none()
                    },
                )
            }
            Page::Album(item_id) if !self.albums.contains_key(&item_id.to_u64()) && !item_id.is_local() && !item_id.is_virtual() => {
                if let Some(id) = item_id.tidal_id() {
                    self.albums.insert(id, Load::Loading);
                    self.fetch(
                        move |t| t.album(id),
                        move |app, mut r| {
                            let mut task = Task::none();
                            if let Ok((album, tracks)) = &mut r {
                                app.apply_overrides_to_album(album);
                                app.apply_overrides_to_tracks(tracks);
                                if let Some(artist) = album.artists.first().map(|a| a.id) {
                                    app.album_extra.insert(id, Load::Loading);
                                    task = app.fetch(
                                        move |t| t.album_extras(artist, id),
                                        move |app, r| {
                                            app.album_extra.insert(id, into_load(r));
                                            Task::none()
                                        },
                                    );
                                }
                            }
                            app.albums.insert(id, into_load(r));
                            task
                        },
                    )
                } else if let Some(bid) = item_id.yt_id().map(str::to_string) {
                    let (enabled, scope, encrypt) = self.yt_cache_scope();
                    if !enabled {
                        return Task::none();
                    }
                    self.ytmusic.warm_up();
                    let key = item_id.to_u64();
                    let cached = crate::ytmusic::cache::get::<(Album, Vec<Track>)>(&scope, "album", &bid);
                    let needs_refresh = cached.needs_refresh();
                    if let Some(mut page) = cached.into_value() {
                        self.apply_overrides_to_album(&mut page.0);
                        self.apply_overrides_to_tracks(&mut page.1);
                        self.albums.insert(key, Load::Ready(page));
                    } else {
                        self.albums.insert(key, Load::Loading);
                    }
                    if !needs_refresh {
                        return Task::none();
                    }
                    let yt = self.ytmusic.clone();
                    Task::perform(super::blocking(move || crate::ytmusic::api::album_and_cache(&yt, &bid, &scope, encrypt)), move |r| {
                        Message::Done(super::Callback::new(move |app: &mut App| {
                            let mut r = r;
                            if let Ok((album, tracks)) = &mut r {
                                app.apply_overrides_to_album(album);
                                app.apply_overrides_to_tracks(tracks);
                            }
                            if r.is_ok() || !app.albums.get(&key).is_some_and(Load::is_ready) {
                                app.albums.insert(key, into_load(r));
                            }
                            Task::none()
                        }))
                    })
                } else {
                    Task::none()
                }
            }
            Page::Browse(path, _) if !self.browse.contains_key(&path) => {
                self.browse.insert(path.clone(), Load::Loading);
                let p = path.clone();
                self.fetch(
                    move |t| t.page(&p),
                    move |app, r| {
                        app.browse.insert(path, into_load(r));
                        Task::none()
                    },
                )
            }
            Page::Playlist(uuid) if !self.playlists.contains_key(&uuid) => {
                if crate::mixed_playlists::is_mixed_id(&uuid) {
                    if let Some(mp) = self.mixed_playlists.iter().find(|p| p.id == uuid).cloned() {
                        let mut tracks = mp.tracks.clone();
                        self.apply_overrides_to_tracks(&mut tracks);
                        self.playlists.insert(uuid, Load::Ready((mp.to_playlist(), tracks)));
                    }
                    Task::none()
                } else if uuid.starts_with("yt:") {
                    let (enabled, scope, encrypt) = self.yt_cache_scope();
                    if !enabled {
                        return Task::none();
                    }
                    self.ytmusic.warm_up();
                    let cached = crate::ytmusic::cache::get::<(Playlist, Vec<Track>)>(&scope, "playlist", &uuid);
                    let needs_refresh = cached.needs_refresh();
                    if let Some(mut page) = cached.into_value() {
                        self.apply_overrides_to_tracks(&mut page.1);
                        self.playlists.insert(uuid.clone(), Load::Ready(page));
                    } else {
                        self.playlists.insert(uuid.clone(), Load::Loading);
                    }
                    if !needs_refresh {
                        return Task::none();
                    }
                    self.load_yt_playlist_page(uuid, scope, encrypt, 0, Duration::ZERO)
                } else {
                    self.playlists.insert(uuid.clone(), Load::Loading);
                    let u = uuid.clone();
                    self.fetch(
                        move |t| t.playlist(&u),
                        move |app, mut r| {
                            if let Ok((_, tracks)) = &mut r {
                                app.apply_overrides_to_tracks(tracks);
                            }
                            app.playlists.insert(uuid, into_load(r));
                            Task::none()
                        },
                    )
                }
            }
            Page::Artist(item_id) => {
                let page_id = item_id.to_u64();
                let mut tasks = vec![self.load_artist_page(item_id)];
                for member in self.artist_members(page_id) {
                    if member.id != page_id {
                        tasks.push(self.load_artist_page(member.item_id()));
                    }
                }
                // Already loaded earlier: still look for its twin in the other source.
                if let Some(Load::Ready(p)) = self.artists.get(&page_id) {
                    let artist = p.artist.clone();
                    tasks.push(self.lookup_artist_counterpart(&artist));
                }
                Task::batch(tasks)
            }
            Page::Profile(item_id) if !self.profiles.contains_key(&item_id) => {
                let provider = self.providers.get(item_id.source());
                if !provider.capabilities(&self.settings.lock()).user_profiles {
                    self.profiles.insert(item_id, Load::Failed(crate::i18n::t("not_signed_in").into()));
                    return Task::none();
                }
                let epoch = self.data_epoch;
                if let Some(cid) = item_id.yt_id().map(str::to_string) {
                    let (_, scope, encrypt) = self.yt_cache_scope();
                    self.ytmusic.warm_up();
                    let cached = crate::ytmusic::cache::get::<UserProfile>(&scope, "profile", &cid);
                    let needs_refresh = cached.needs_refresh();
                    if let Some(prof) = cached.into_value() {
                        self.profiles.insert(item_id.clone(), Load::Ready(prof));
                    } else {
                        self.profiles.insert(item_id.clone(), Load::Loading);
                    }
                    if !needs_refresh {
                        return Task::none();
                    }
                    let yt = self.ytmusic.clone();
                    return Task::perform(
                        blocking(move || crate::ytmusic::api::user_profile_and_cache(&yt, &cid, &scope, encrypt)),
                        move |r| {
                            Message::Done(Callback::new(move |app: &mut App| {
                                if app.data_epoch != epoch {
                                    return Task::none();
                                }
                                if r.is_ok() || !app.profiles.get(&item_id).is_some_and(Load::is_ready) {
                                    app.profiles.insert(item_id, into_load(r));
                                }
                                Task::none()
                            }))
                        },
                    );
                }
                self.profiles.insert(item_id.clone(), Load::Loading);
                let fetch_id = item_id.clone();
                Task::perform(blocking(move || provider.fetch_profile(&fetch_id)), move |r| {
                    Message::Done(Callback::new(move |app: &mut App| {
                        if app.data_epoch != epoch {
                            return Task::none();
                        }
                        app.profiles.insert(item_id, into_load(r));
                        Task::none()
                    }))
                })
            }
            Page::Mix(id) if !self.mixes.contains_key(&id) => {
                self.mixes.insert(id.clone(), Load::Loading);
                let i = id.clone();
                self.fetch(
                    move |t| t.mix(&i),
                    move |app, r| {
                        app.mixes.insert(id, into_load(r));
                        Task::none()
                    },
                )
            }
            Page::Search(q) if !q.trim().is_empty() && !self.search_known(&q) => self.load_search(q),
            Page::MyTracks if self.fav_tracks.is_idle() && self.signed_in => {
                self.fav_tracks = Load::Loading;
                self.fetch(
                    |t| t.favorite_tracks(),
                    |app, r| {
                        app.fav_tracks = into_load(r);
                        app.apply_sorts();
                        Task::none()
                    },
                )
            }
            Page::MyAlbums if self.fav_albums.is_idle() && self.signed_in => {
                self.fav_albums = Load::Loading;
                self.fetch(
                    |t| t.favorite_albums(),
                    |app, r| {
                        app.fav_albums = into_load(r);
                        app.apply_sorts();
                        Task::none()
                    },
                )
            }
            Page::MyArtists if self.fav_artists.is_idle() && self.signed_in => {
                self.fav_artists = Load::Loading;
                self.fetch(
                    |t| t.favorite_artists(),
                    |app, r| {
                        app.fav_artists = into_load(r);
                        app.apply_sorts();
                        Task::none()
                    },
                )
            }
            Page::MyMixes if self.my_mixes.is_idle() => self.load_my_mixes(),
            Page::Discover => {
                let mut tasks = Vec::new();
                if self.my_mixes.is_idle() {
                    tasks.push(self.load_my_mixes());
                }
                let uploads = !self.settings.lock().hide_uploads;
                for tab in [1usize, 2] {
                    if (tab == 1 || uploads) && !self.home_extra.contains_key(&tab) {
                        tasks.push(self.load_feed_tab(tab));
                    }
                }
                Task::batch(tasks)
            }
            Page::MyPlaylists if self.my_playlists.is_idle() && self.signed_in => self.load_library(),
            Page::Settings => {
                self.devices = crate::audio::output::device_names();
                Task::none()
            }
            Page::Replay => self.replay_artist_pics(),
            _ => Task::none(),
        };
        Task::batch([main, yt_task])
    }

    pub(super) fn retry_page(&mut self) -> Task<Message> {
        match &self.page {
            Page::MyTracks if matches!(self.fav_tracks, Load::Failed(_)) => self.fav_tracks = Load::Idle,
            Page::MyAlbums if matches!(self.fav_albums, Load::Failed(_)) => self.fav_albums = Load::Idle,
            Page::MyArtists if matches!(self.fav_artists, Load::Failed(_)) => self.fav_artists = Load::Idle,
            Page::MyPlaylists if matches!(self.my_playlists, Load::Failed(_)) => self.my_playlists = Load::Idle,
            Page::MyMixes | Page::Discover => {
                if matches!(self.my_mixes, Load::Failed(_)) {
                    self.my_mixes = Load::Idle;
                }
                self.home_extra.retain(|_, state| !matches!(state, Load::Failed(_)));
            }
            Page::Home if self.home_tab == 0 && matches!(self.home, Load::Failed(_)) => self.home = Load::Idle,
            Page::Home => remove_failure(&mut self.home_extra, &self.home_tab),
            Page::Explore if matches!(self.explore, Load::Failed(_)) => self.explore = Load::Idle,
            Page::Browse(key, _) => remove_failure(&mut self.browse, key),
            Page::Album(id) => remove_failure(&mut self.albums, &id.to_u64()),
            Page::Artist(id) => remove_failure(&mut self.artists, &id.to_u64()),
            Page::Profile(id) => remove_failure(&mut self.profiles, id),
            Page::Playlist(id) => remove_failure(&mut self.playlists, id),
            Page::Mix(id) => remove_failure(&mut self.mixes, id),
            Page::Search(query) => {
                remove_failure(&mut self.search, query);
                remove_failure(&mut self.yt_search, query);
            }
            _ => {}
        }
        self.load_page_data()
    }

    pub(super) fn retry_inline_album(&mut self, album: &Album) -> Task<Message> {
        if self.expanded_album == Some(album.id) && matches!(self.albums.get(&album.id), Some(Load::Failed(_))) {
            self.albums.remove(&album.id);
            self.expanded_album = None;
            return self.toggle_album_inline(album);
        }
        Task::none()
    }

    fn load_my_mixes(&mut self) -> Task<Message> {
        self.my_mixes = Load::Loading;
        self.fetch(
            |t| t.my_mixes(),
            |app, r| {
                app.my_mixes = into_load(r);
                app.apply_sorts();
                Task::none()
            },
        )
    }

    fn load_feed_tab(&mut self, tab: usize) -> Task<Message> {
        self.home_extra.insert(tab, Load::Loading);
        let vibe = if tab == 1 { "editorial" } else { "uploads" };
        self.fetch(
            move |t| t.home_feed(vibe),
            move |app, r| {
                app.home_extra.insert(tab, into_load(r));
                Task::none()
            },
        )
    }

    pub fn open_item(&mut self, item: &Item) -> Task<Message> {
        match item {
            Item::Link(l) if l.path.starts_with('@') => match &l.path[1..] {
                "tracks" => self.set_library_cat("tracks"),
                "albums" => self.set_library_cat("albums"),
                "artists" => self.set_library_cat("artists"),
                "playlists" => self.navigate(Page::MyPlaylists),
                "mixes" => self.navigate(Page::MyMixes),
                _ => Task::none(),
            },
            Item::Link(l) => self.navigate(Page::Browse(l.path.clone(), l.title.clone())),
            Item::Promo(p) => match p.kind.as_str() {
                "PLAYLIST" => self.navigate(Page::Playlist(p.target.clone())),
                "ALBUM" => p.target.parse::<u64>().map(|id| self.navigate(Page::Album(id.into()))).unwrap_or_else(|_| Task::none()),
                "ARTIST" => p.target.parse::<u64>().map(|id| self.navigate(Page::Artist(id.into()))).unwrap_or_else(|_| Task::none()),
                _ => {
                    self.notify_toast(crate::i18n::text(
                        "this_content_is_only_available_on_the_website",
                        &[crate::i18n::t("tidal").to_string()],
                    ));
                    Task::none()
                }
            },
            // In the collection's grid, albums unfold in place (MusicBee
            // style); the list view has no room to unfold, so a row opens
            // the album's page like everywhere else.
            Item::Album(a) if self.page == Page::MyAlbums && self.lib_grid("albums") => self.toggle_album_inline(a),
            Item::Album(a) => self.navigate(Page::Album(a.item_id())),
            Item::Playlist(p) => self.navigate(Page::Playlist(p.uuid.clone())),
            Item::Artist(a) => self.navigate(Page::Artist(a.item_id())),
            Item::Mix(m) => self.navigate(Page::Mix(m.id.clone())),
            // A card in the Library's track grid plays on through the
            // Library from there, as a row of its list does (not that track alone).
            Item::Track(t) if self.page == Page::MyTracks => {
                let tracks = self.page_tracks();
                match tracks.iter().position(|x| x.id == t.id) {
                    Some(ix) => self.play_tracks(tracks, ix),
                    None => self.play_tracks(vec![t.clone()], 0),
                }
            }
            Item::Track(t) => self.play_tracks(vec![t.clone()], 0),
        }
    }

    /// Play a card's contents directly (the play button on cards).
    pub fn play_item(&mut self, item: &Item) -> Task<Message> {
        match item.clone() {
            Item::Link(_) | Item::Promo(_) => Task::none(),
            Item::Track(t) => self.play_tracks(vec![t], 0),
            Item::Album(a) => {
                if let Some((_, tracks)) = self.albums.get(&a.id).and_then(Load::ready) {
                    let t = tracks.clone();
                    self.play_tracks(t, 0)
                } else {
                    let provider = self.providers.for_album(&a);
                    let item_id = a.item_id();
                    Task::perform(super::blocking(move || provider.fetch_album(&item_id)), move |r| {
                        Message::Done(super::Callback::new(move |app: &mut App| {
                            let Ok((mut al, mut tracks)) = r else { return Task::none() };
                            app.apply_overrides_to_album(&mut al);
                            app.apply_overrides_to_tracks(&mut tracks);
                            let task = app.play_tracks(tracks.clone(), 0);
                            app.albums.insert(al.id, Load::Ready((al, tracks)));
                            task
                        }))
                    })
                }
            }
            Item::Playlist(p) => {
                let u = p.uuid.clone();
                if crate::mixed_playlists::is_mixed_id(&u) {
                    if let Some(mp) = self.mixed_playlists.iter().find(|x| x.id == u).cloned() {
                        let tracks = mp.tracks.clone();
                        self.playlists.insert(u, Load::Ready((mp.to_playlist(), tracks.clone())));
                        return self.play_tracks(tracks, 0);
                    }
                    Task::none()
                } else {
                    let src = if u.starts_with("yt:") { crate::tidal::Source::YtMusic } else { crate::tidal::Source::Tidal };
                    let provider = self.providers.get(src);
                    Task::perform(super::blocking(move || provider.fetch_playlist(&u)), |r| {
                        Message::Done(Callback::new(move |app: &mut App| {
                            let Ok((pl, tracks)) = r else { return Task::none() };
                            let task = app.play_tracks(tracks.clone(), 0);
                            app.playlists.insert(pl.uuid.clone(), Load::Ready((pl, tracks)));
                            task
                        }))
                    })
                }
            }
            Item::Mix(m) => {
                let id = m.id.clone();
                self.fetch(
                    move |t| t.mix(&id),
                    move |app, r| {
                        let Ok((mix, tracks)) = r else { return Task::none() };
                        let task = app.play_tracks(tracks.clone(), 0);
                        app.mixes.insert(mix.id.clone(), Load::Ready((mix, tracks)));
                        task
                    },
                )
            }
            Item::Artist(a) if crate::local::is_local_id(a.id) => {
                let tracks = self.artists.get(&a.id).and_then(Load::ready).map(|p| p.top_tracks.clone()).unwrap_or_default();
                self.play_tracks(tracks, 0)
            }
            Item::Artist(a) if crate::overlay::is_virtual_artist_id(a.id) => {
                let tracks = self.custom_artist_tracks(a.id);
                self.play_tracks(tracks, 0)
            }
            Item::Artist(a) => {
                if let Some(page) = self.artists.get(&a.id).and_then(Load::ready) {
                    let tracks = page.top_tracks.clone();
                    self.play_tracks(tracks, 0)
                } else {
                    let provider = self.providers.for_artist(&a);
                    let item_id = a.item_id();
                    Task::perform(super::blocking(move || provider.fetch_artist(&item_id)), move |r| {
                        Message::Done(super::Callback::new(move |app: &mut App| {
                            let Ok(page) = r else { return Task::none() };
                            let task = app.play_tracks(page.top_tracks.clone(), 0);
                            app.artists.insert(page.artist.id, Load::Ready(page));
                            task
                        }))
                    })
                }
            }
        }
    }

    /// Toggle the inline track list of an album in the collection grid.
    pub fn toggle_album_inline(&mut self, album: &Album) -> Task<Message> {
        if self.expanded_album == Some(album.id) {
            self.expanded_album = None;
            self.album_folding = Some((album.id, Instant::now()));
            return Task::none();
        }
        // Another album open folds away at once: only one moves at a time.
        self.expanded_album = Some(album.id);
        self.expanded_album_at = Instant::now();
        self.album_folding = None;
        self.expanded_album_height = 0.0;
        let id = album.id;
        if let std::collections::hash_map::Entry::Vacant(e) = self.albums.entry(id) {
            e.insert(Load::Loading);
            let provider = self.providers.for_album(album);
            let item_id = album.item_id();
            return Task::perform(super::blocking(move || provider.fetch_album(&item_id)), move |r| {
                Message::Done(super::Callback::new(move |app: &mut App| {
                    let mut r = r;
                    if let Ok((al, tracks)) = &mut r {
                        app.apply_overrides_to_album(al);
                        app.apply_overrides_to_tracks(tracks);
                    }
                    app.albums.insert(id, into_load(r));
                    Task::none()
                }))
            });
        }
        Task::none()
    }

    /// The tracks of the list a page shows (to play from a row).
    pub fn page_tracks(&self) -> Vec<Track> {
        match &self.page {
            Page::Album(id) => self.albums.get(&id.to_u64()).and_then(Load::ready).map(|(_, t)| t.clone()).unwrap_or_default(),
            Page::Playlist(u) => self.playlists.get(u).and_then(Load::ready).map(|(_, t)| t.clone()).unwrap_or_default(),
            Page::Mix(m) => self.mixes.get(m).and_then(Load::ready).map(|(_, t)| t.clone()).unwrap_or_default(),
            Page::Artist(id) => {
                let uid = id.to_u64();
                let filter = self.active_artist_filter(uid);
                let members = self.artist_members(uid);
                let is_pure_custom = crate::overlay::is_virtual_artist_id(uid) && members.len() <= 1;
                if is_pure_custom || filter == super::ArtistSourceFilter::InAbyss {
                    let cid = if is_pure_custom {
                        Some(uid)
                    } else {
                        members.iter().find(|m| crate::overlay::is_virtual_artist_id(m.id)).map(|m| m.id)
                    };
                    if let Some(cid) = cid {
                        let all = self.custom_artist_tracks(cid);
                        if !all.is_empty() {
                            return all;
                        }
                    }
                }
                self.artist_page_for_filter(uid, filter).map(|p| p.top_tracks).unwrap_or_default()
            }
            // The whole Library, also under a filter: it only hides rows (as in GPUI).
            Page::MyTracks => self.lib_tracks.clone(),
            Page::Search(q) => self.search.get(q).and_then(Load::ready).map(|r| r.tracks.clone()).unwrap_or_default(),
            _ => Vec::new(),
        }
    }

    pub fn track_matches(&self, t: &Track) -> bool {
        if self.filter.trim().is_empty() {
            return true;
        }
        self.track_matches_query(t, &crate::local::fold(self.filter.trim()))
    }

    fn track_matches_query(&self, t: &Track, q: &str) -> bool {
        match self.local_search_keys.get(&t.id) {
            Some(key) => key.contains(q),
            None => crate::local::search_key(t).contains(q),
        }
    }

    pub(super) fn yt_cache_scope(&self) -> (bool, String, bool) {
        let s = self.settings.lock();
        (s.ytmusic_enabled, crate::ytmusic::cache::scope_key(s.ytmusic_signed_in, s.ytmusic_account_key.as_deref()), s.ytmusic_signed_in)
    }

    pub fn load_yt_library(&mut self) -> Task<Message> {
        self.load_yt_library_mode(false)
    }

    pub fn load_yt_library_mode(&mut self, force_full: bool) -> Task<Message> {
        let (enabled, signed, scope, legacy_scope) = {
            let s = self.settings.lock();
            let scope = crate::ytmusic::cache::scope_key(s.ytmusic_signed_in, s.ytmusic_account_key.as_deref());
            // One-time upgrade fallback for profiles that cached under the mutable display name
            // before `ytmusic_account_key` existed.
            let legacy = if s.ytmusic_signed_in && s.ytmusic_account_key.is_none() {
                s.ytmusic_account.as_deref().map(|n| crate::ytmusic::cache::scope_key(true, Some(n))).filter(|l| l != &scope)
            } else {
                None
            };
            (s.ytmusic_enabled, s.ytmusic_signed_in, scope, legacy)
        };
        if !enabled || !signed {
            return Task::none();
        }
        // Stale-while-revalidate: hydrate from the DPAPI-encrypted library snapshot
        // immediately so YT Library items appear at startup without waiting for network.
        let cached = match crate::ytmusic::cache::get::<crate::ytmusic::api::LibrarySnapshot>(&scope, "library", "all") {
            crate::ytmusic::cache::CacheHit::Miss => legacy_scope
                .as_deref()
                .map(|leg| crate::ytmusic::cache::get::<crate::ytmusic::api::LibrarySnapshot>(leg, "library", "all"))
                .unwrap_or(crate::ytmusic::cache::CacheHit::Miss),
            hit => hit,
        };
        let cached_snap = cached.into_value();
        let hydrated_from_cache = cached_snap.is_some();
        if self.yt_tracks.is_idle() {
            if let Some(snap) = &cached_snap {
                apply_yt_likes_sync(&mut self.fav_ids, &mut self.yt_like_ids, snap.liked_ids.iter().copied().collect());
                apply_yt_likes_sync(&mut self.fav_album_ids, &mut self.yt_album_ids, snap.albums.iter().map(|a| a.id).collect());
                apply_yt_likes_sync(&mut self.fav_artist_ids, &mut self.yt_artist_ids, snap.sub_ids.iter().copied().collect());
                self.yt_tracks = Load::Ready(snap.tracks.clone());
                self.yt_albums = Load::Ready(snap.albums.clone());
                self.yt_artists = Load::Ready(snap.artists.clone());
                self.yt_playlists = Load::Ready(snap.playlists.clone());
                self.rebuild_library();
            } else {
                self.yt_tracks = Load::Loading;
                self.yt_albums = Load::Loading;
                self.yt_artists = Load::Loading;
                self.yt_playlists = Load::Loading;
            }
        } else if force_full {
            self.yt_tracks = Load::Loading;
            self.yt_albums = Load::Loading;
            self.yt_artists = Load::Loading;
            self.yt_playlists = Load::Loading;
        }
        let needs_profile = {
            let s = self.settings.lock();
            s.ytmusic_account.is_none() || s.ytmusic_picture.is_none() || s.ytmusic_account_key.is_none()
        };
        let yt = self.ytmusic.clone();
        // When hydrated from the encrypted snapshot at startup, defer the full 8-page reconciliation
        // so it never spawns WebView2 early or competes with startup or first playback, while still
        // reading the whole library afterwards so remote removals never leave ghosts.
        let defer_startup = !force_full && hydrated_from_cache;
        let profile_task = if !defer_startup && (needs_profile || force_full) { self.fetch_yt_account_profile() } else { Task::none() };
        let lib_task = Task::perform(
            blocking(move || {
                if defer_startup {
                    std::thread::sleep(Duration::from_secs(12));
                    // Yield if the user is currently starting/buffering a YouTube Music track.
                    for _ in 0..4 {
                        if !yt.is_playback_starting() {
                            break;
                        }
                        std::thread::sleep(Duration::from_secs(5));
                    }
                }
                crate::ytmusic::api::library_all(&yt, cached_snap.as_ref(), true)
            }),
            move |res| {
                Message::Done(Callback::new(move |app: &mut App| {
                    let tracks = res.tracks.map(|(list, liked)| {
                        if let Some(liked) = liked {
                            apply_yt_likes_sync(&mut app.fav_ids, &mut app.yt_like_ids, liked);
                        }
                        list
                    });
                    if let Ok(list) = &res.albums {
                        let ids = list.iter().map(|a| a.id).collect();
                        apply_yt_likes_sync(&mut app.fav_album_ids, &mut app.yt_album_ids, ids);
                    }
                    let artists = res.artists.map(|(list, subs)| {
                        if let Some(subs) = subs {
                            apply_yt_likes_sync(&mut app.fav_artist_ids, &mut app.yt_artist_ids, subs);
                        }
                        list
                    });
                    if tracks.is_ok() || !app.yt_tracks.is_ready() {
                        app.yt_tracks = into_load(tracks);
                    }
                    if res.albums.is_ok() || !app.yt_albums.is_ready() {
                        app.yt_albums = into_load(res.albums);
                    }
                    if artists.is_ok() || !app.yt_artists.is_ready() {
                        app.yt_artists = into_load(artists);
                    }
                    if res.playlists.is_ok() || !app.yt_playlists.is_ready() {
                        app.yt_playlists = into_load(res.playlists);
                    }
                    if let (Some(tr), Some(al), Some(ar), Some(pl)) =
                        (app.yt_tracks.ready(), app.yt_albums.ready(), app.yt_artists.ready(), app.yt_playlists.ready())
                    {
                        let snap = crate::ytmusic::api::LibrarySnapshot {
                            tracks: tr.clone(),
                            liked_ids: app.yt_like_ids.iter().copied().collect(),
                            albums: al.clone(),
                            artists: ar.clone(),
                            sub_ids: app.yt_artist_ids.iter().copied().collect(),
                            playlists: pl.clone(),
                        };
                        let (_, cur_scope, _) = app.yt_cache_scope();
                        crate::ytmusic::cache::put(&cur_scope, "library", "all", &snap, true);
                    }
                    app.rebuild_library();
                    if defer_startup && needs_profile {
                        return app.fetch_yt_account_profile();
                    }
                    Task::none()
                }))
            },
        );
        Task::batch([lib_task, profile_task])
    }

    /// Fetch a YouTube Music playlist page; if it was just created and YouTube Music
    /// has not finished indexing it yet, retry quietly a few times before showing an error.
    fn load_yt_playlist_page(&self, uuid: String, scope: String, encrypt: bool, attempt: u8, delay: Duration) -> Task<Message> {
        let u = uuid.clone();
        let yt = self.ytmusic.clone();
        let scope_bg = scope.clone();
        Task::perform(
            super::blocking(move || {
                if !delay.is_zero() {
                    std::thread::sleep(delay);
                }
                crate::ytmusic::api::playlist_and_cache(&yt, &u, &scope_bg, encrypt)
            }),
            move |r| {
                Message::Done(Callback::new(move |app: &mut App| {
                    let mut r = r;
                    match &mut r {
                        Ok((_, tracks)) => {
                            app.yt_just_created_playlists.remove(&uuid);
                            app.apply_overrides_to_tracks(tracks);
                            app.playlists.insert(uuid, into_load(r));
                            Task::none()
                        }
                        Err(e) => {
                            let just_created = app.yt_just_created_playlists.contains(&uuid);
                            let still_loading = matches!(app.playlists.get(&uuid), Some(Load::Loading));
                            if still_loading {
                                if let PlaylistLoadAction::Retry { next_attempt, delay } =
                                    yt_playlist_retry_decision(just_created, attempt, &format!("{e:#}"))
                                {
                                    log::debug!(
                                        "ytmusic: just-created playlist {uuid} not ready yet (attempt {}/{}); retrying in {:?}",
                                        next_attempt,
                                        YT_NEW_PLAYLIST_MAX_RETRIES,
                                        delay
                                    );
                                    return app.load_yt_playlist_page(uuid, scope, encrypt, next_attempt, delay);
                                }
                            }
                            app.yt_just_created_playlists.remove(&uuid);
                            if !app.playlists.get(&uuid).is_some_and(Load::is_ready) {
                                app.playlists.insert(uuid, into_load(r));
                            }
                            Task::none()
                        }
                    }
                }))
            },
        )
    }

    /// Forget which YouTube Music tracks, albums, and artists were saved/liked
    /// (sign-out, disable, clear data, or expired session).
    pub(super) fn clear_yt_likes(&mut self) {
        self.artist_lookup_started.clear();
        self.artist_lookup_done.clear();
        self.yt_just_created_playlists.clear();
        clear_yt_likes_from(&mut self.fav_ids, &mut self.yt_like_ids);
        clear_yt_likes_from(&mut self.fav_album_ids, &mut self.yt_album_ids);
        clear_yt_likes_from(&mut self.fav_artist_ids, &mut self.yt_artist_ids);
    }

    pub(super) fn refresh_lib_shown(&mut self) {
        let q = crate::local::fold(self.filter.trim());
        let src_ok = |src: crate::tidal::Source| match self.lib_source_filter.as_str() {
            "tidal" => src.is_tidal(),
            "local" => src.is_local(),
            "ytmusic" => src.is_yt(),
            _ => true,
        };
        let min_r = self.lib_min_rating;
        self.lib_shown = match self.page {
            Page::MyTracks => (0..self.lib_tracks.len())
                .filter(|&i| {
                    let t = &self.lib_tracks[i];
                    src_ok(t.effective_source())
                        && (min_r == 0 || self.ratings.get(t.id) >= min_r)
                        && (q.is_empty() || self.track_matches_query(t, &q))
                })
                .collect(),
            Page::MyAlbums => (0..self.lib_albums.len())
                .filter(|&i| {
                    let a = &self.lib_albums[i];
                    let others = self.lib_album_groups.iter().find(|g| g.primary.id == a.id).map(|g| g.others.as_slice()).unwrap_or(&[]);
                    let any = |f: &dyn Fn(&Album) -> bool| f(a) || others.iter().any(f);
                    any(&|x: &Album| src_ok(x.effective_source()))
                        && (min_r == 0 || any(&|x: &Album| self.ratings.get_album(x.id) >= min_r))
                        && (q.is_empty()
                            || any(&|x: &Album| {
                                crate::local::fold(&x.title).contains(&q) || crate::local::fold(&x.artist_names()).contains(&q)
                            }))
                })
                .collect(),
            Page::MyArtists => (0..self.lib_artists.len())
                .filter(|&i| {
                    let a = &self.lib_artists[i];
                    let others = self.lib_artist_groups.iter().find(|g| g.primary.id == a.id).map(|g| g.others.as_slice()).unwrap_or(&[]);
                    let any = |f: &dyn Fn(&Artist) -> bool| f(a) || others.iter().any(f);
                    any(&|x: &Artist| src_ok(x.effective_source()))
                        && (q.is_empty() || any(&|x: &Artist| crate::local::fold(&x.name).contains(&q)))
                })
                .collect(),
            _ => Vec::new(),
        };
    }

    pub fn text_matches(&self, fields: &[&str]) -> bool {
        if self.filter.trim().is_empty() {
            return true;
        }
        let q = crate::local::fold(self.filter.trim());
        fields.iter().any(|f| crate::local::fold(f).contains(&q))
    }

    // --------------------------------------------------------------- search

    /// Local tracks, albums and artists matching `query` in front of the TIDAL results.
    pub fn with_local_search(&self, query: &str, mut results: SearchResults) -> SearchResults {
        let query = crate::local::fold(query);
        let matches = |fields: &[&str]| fields.iter().any(|s| crate::local::fold(s).contains(&query));
        results.tracks.retain(|t| t.local_path.is_none());
        results.albums.retain(|a| !crate::local::is_local_id(a.id));
        results.artists.retain(|a| !crate::local::is_local_id(a.id));
        if results.top.as_ref().is_some_and(|item| match item {
            Item::Track(t) => t.local_path.is_some(),
            Item::Album(a) => crate::local::is_local_id(a.id),
            Item::Artist(a) => crate::local::is_local_id(a.id),
            _ => false,
        }) {
            results.top = None;
        }
        let mut tracks: Vec<_> = self
            .lib_tracks
            .iter()
            .filter(|t| {
                t.local_path.is_some()
                    && match self.local_search_keys.get(&t.id) {
                        Some(key) => key.contains(&query),
                        None => crate::local::search_key(t).contains(&query),
                    }
            })
            .cloned()
            .collect();
        tracks.extend(results.tracks);
        results.tracks = tracks;
        let mut albums: Vec<_> = self
            .lib_albums
            .iter()
            .filter(|a| crate::local::is_local_id(a.id) && matches(&[&a.title, &a.artist_names()]))
            .cloned()
            .collect();
        albums.extend(results.albums);
        results.albums = albums;
        let mut artists: Vec<_> =
            self.lib_artists_raw.iter().filter(|a| crate::local::is_local_id(a.id) && matches(&[&a.name])).cloned().collect();
        artists.extend(results.artists);
        results.artists = artists;
        if results.top.is_none() {
            results.top = results
                .tracks
                .first()
                .map(|t| Item::Track(t.clone()))
                .or_else(|| results.albums.first().map(|a| Item::Album(a.clone())))
                .or_else(|| results.artists.first().map(|a| Item::Artist(a.clone())));
        }
        results
    }

    pub fn load_search(&mut self, query: String) -> Task<Message> {
        let local = self.with_local_search(&query, SearchResults::default());
        let has_local = local.top.is_some();
        self.search.insert(query.clone(), if has_local || !self.signed_in { Load::Ready(local) } else { Load::Loading });
        let mut tasks = Vec::new();
        let yt_provider = self.providers.get(crate::tidal::Source::YtMusic);
        if yt_provider.capabilities(&self.settings.lock()).search
            && !query.trim().is_empty()
            && !matches!(self.yt_search.get(&query), Some(Load::Ready(_) | Load::Loading))
        {
            self.yt_search.insert(query.clone(), Load::Loading);
            self.ytmusic.warm_up();
            // Progressive search: launch each YouTube Music category independently and paint
            // results as soon as the first response arrives instead of waiting for all 7 requests.
            let spawn_chunk = |yt: crate::ytmusic::YtMusic,
                               q_yt: String,
                               query_key: String,
                               primary: bool,
                               f: fn(&crate::ytmusic::YtMusic, &str) -> anyhow::Result<SearchResults>| {
                Task::perform(super::blocking(move || f(&yt, &q_yt)), move |r| {
                    Message::Done(super::Callback::new(move |app: &mut App| {
                        match r {
                            Ok(mut part) => {
                                app.apply_overrides_to_search(&mut part);
                                match app.yt_search.get_mut(&query_key) {
                                    Some(Load::Ready(existing)) => crate::ytmusic::api::merge_search_partial(existing, part),
                                    _ => {
                                        app.yt_search.insert(query_key, Load::Ready(part));
                                    }
                                }
                            }
                            Err(e) if primary => {
                                if !app.yt_search.get(&query_key).is_some_and(Load::is_ready) {
                                    app.yt_search.insert(query_key, Load::Failed(format!("{e:#}")));
                                }
                            }
                            Err(_) => {}
                        }
                        Task::none()
                    }))
                })
            };
            tasks.push(spawn_chunk(self.ytmusic.clone(), query.clone(), query.clone(), true, crate::ytmusic::api::search_top_and_songs));
            tasks.push(spawn_chunk(self.ytmusic.clone(), query.clone(), query.clone(), false, crate::ytmusic::api::search_albums));
            tasks.push(spawn_chunk(self.ytmusic.clone(), query.clone(), query.clone(), false, crate::ytmusic::api::search_artists));
            tasks.push(spawn_chunk(self.ytmusic.clone(), query.clone(), query.clone(), false, crate::ytmusic::api::search_videos));
            tasks.push(spawn_chunk(self.ytmusic.clone(), query.clone(), query.clone(), false, crate::ytmusic::api::search_playlists));
        }
        if !self.signed_in {
            return Task::batch(tasks);
        }
        let q = query.clone();
        let query_key = query;
        tasks.push(self.fetch(
            move |t| t.search(&q),
            move |app, result| {
                let result = match result {
                    Ok(remote) => {
                        let mut combined = app.with_local_search(&query_key, remote);
                        app.apply_overrides_to_search(&mut combined);
                        Load::Ready(combined)
                    }
                    Err(error) => {
                        let local = app.with_local_search(&query_key, SearchResults::default());
                        if local.top.is_some() {
                            Load::Ready(local)
                        } else {
                            Load::Failed(format!("{error:#}"))
                        }
                    }
                };
                app.search.insert(query_key, result);
                Task::none()
            },
        ));
        Task::batch(tasks)
    }

    /// Results for `q` are there or on their way. A failed search is not:
    /// typing the same query again (or reopening its page) retries it.
    fn search_known(&self, q: &str) -> bool {
        self.search.get(q).is_some_and(|l| !matches!(l, Load::Failed(_)))
    }

    /// The text in the search box changed: show the menu and search after a short pause.
    pub fn search_typed(&mut self, text: String) -> Task<Message> {
        self.search_query = text;
        self.search_open = true;
        self.search_gen += 1;
        let gen = self.search_gen;
        let q = self.search_query.trim().to_string();
        if q.is_empty() || self.search_known(&q) || self.providers.parse_url(&q).is_some() {
            return Task::none();
        }
        Task::perform(blocking(|| std::thread::sleep(DEBOUNCE)), move |_| {
            Message::Done(Callback::new(move |app: &mut App| {
                if app.search_gen == gen && !app.search_known(&q) {
                    return app.load_search(q);
                }
                Task::none()
            }))
        })
    }

    /// Open the full results page for the query (Enter or "see all").
    pub fn search_all(&mut self, q: String) -> Task<Message> {
        let q = q.trim().to_string();
        self.search_open = false;
        if q.is_empty() {
            return Task::none();
        }
        if let Some(target_page) = self.providers.parse_url(&q) {
            self.search_query.clear();
            return self.navigate(target_page);
        }
        {
            let mut s = self.settings.lock();
            s.recent_searches.retain(|x| x != &q);
            s.recent_searches.insert(0, q.clone());
            s.recent_searches.truncate(12);
            s.save();
        }
        if let Page::Search(_) = self.page {
            self.page = Page::Search(q);
            self.page_changed()
        } else {
            self.navigate(Page::Search(q))
        }
    }

    // ------------------------------------------------------------- sorting

    pub fn sort_of(&self, section: &str) -> (SortKey, bool) {
        self.settings.lock().sorts.get(section).map(|(k, d)| (SortKey::from_code(k), *d)).unwrap_or((SortKey::Added, false))
    }

    pub fn set_sort(&mut self, section: &str, key: SortKey) {
        let (cur, desc) = self.sort_of(section);
        // Clicking the active option flips the direction.
        let desc = if cur == key { !desc } else { false };
        {
            let mut s = self.settings.lock();
            s.sorts.insert(section.to_string(), (key.code().to_string(), desc));
            s.save();
        }
        self.apply_sorts();
    }

    /// Map cross-source twins and alternate editions of the same album or track
    /// to their rated id so every source copy shows and edits the same star rating.
    fn refresh_album_aliases(&mut self) {
        fn pair_key(title: &str, artist: &str) -> Option<String> {
            let tk = crate::identity::key(title);
            let ak = crate::identity::key(artist);
            if tk.is_empty() || ak.is_empty() {
                None
            } else {
                Some(format!("{ak}|{tk}"))
            }
        }
        // --- Albums ---
        let mut known_albums: Vec<(u64, String)> = self
            .history
            .iter()
            .filter_map(|e| (e.album_id != 0).then(|| pair_key(&e.album, &e.artist).map(|k| (e.album_id, k))).flatten())
            .collect();
        let mut albums: Vec<&crate::tidal::Album> = self.fav_albums.ready().map(|v| v.iter().collect()).unwrap_or_default();
        albums.extend(self.yt_albums.ready().into_iter().flatten());
        albums.extend(self.local_albums.iter());
        albums.extend(self.lib_albums.iter());
        albums.extend(self.albums.values().filter_map(|l| l.ready().map(|(a, _)| a)));
        known_albums.extend(
            albums.iter().filter_map(|a| pair_key(&a.title, a.artists.first().map(|x| x.name.as_str()).unwrap_or("")).map(|k| (a.id, k))),
        );
        let mut rated_albums: HashMap<String, u64> = HashMap::new();
        for (id, k) in &known_albums {
            if *id != 0 && self.ratings.has_own_album_rating(*id) {
                rated_albums.entry(k.clone()).or_insert(*id);
            }
        }
        let mut album_aliases: HashMap<u64, u64> = known_albums
            .into_iter()
            .filter(|(id, _)| *id != 0 && !self.ratings.has_own_album_rating(*id))
            .filter_map(|(id, k)| rated_albums.get(&k).map(|&r| (id, r)))
            .collect();
        // Also link every cross-source album group computed by `identity`.
        for g in &self.lib_album_groups {
            let ids: Vec<u64> = std::iter::once(g.primary.id).chain(g.others.iter().map(|a| a.id)).collect();
            if let Some(&rated_id) = ids.iter().find(|&&id| self.ratings.has_own_album_rating(id)) {
                for &id in &ids {
                    if id != rated_id {
                        album_aliases.insert(id, rated_id);
                    }
                }
            }
        }
        self.ratings.set_album_aliases(album_aliases);

        // --- Tracks ---
        let mut known_tracks: Vec<(u64, String)> = Vec::new();
        let all_tracks = self
            .lib_tracks
            .iter()
            .chain(self.fav_tracks.ready().into_iter().flatten())
            .chain(self.yt_tracks.ready().into_iter().flatten())
            .chain(self.local_tracks.iter())
            .chain(self.albums.values().filter_map(|l| l.ready().map(|(_, ts)| ts.iter())).flatten())
            .chain(self.queue.iter().map(|q| &q.track));
        for t in all_tracks {
            if t.id == 0 {
                continue;
            }
            let primary_artist = t.artists.first().map(|a| a.name.as_str()).unwrap_or("");
            let clean = crate::overlay::clean_title(&t.title, primary_artist).title;
            if let Some(k) = pair_key(&clean, primary_artist) {
                known_tracks.push((t.id, k));
            }
        }
        let mut rated_tracks: HashMap<String, u64> = HashMap::new();
        for (id, k) in &known_tracks {
            if self.ratings.has_own_track_rating(*id) {
                rated_tracks.entry(k.clone()).or_insert(*id);
            }
        }
        let mut track_aliases: HashMap<u64, u64> = known_tracks
            .into_iter()
            .filter(|(id, _)| !self.ratings.has_own_track_rating(*id))
            .filter_map(|(id, k)| rated_tracks.get(&k).map(|&r| (id, r)))
            .collect();
        for (&primary_id, twins) in &self.lib_track_twins {
            let ids: Vec<u64> = std::iter::once(primary_id).chain(twins.iter().map(|t| t.id)).collect();
            if let Some(&rated_id) = ids.iter().find(|&&id| self.ratings.has_own_track_rating(id)) {
                for &id in &ids {
                    if id != rated_id {
                        track_aliases.insert(id, rated_id);
                    }
                }
            }
        }
        self.ratings.set_track_aliases(track_aliases);
    }

    pub fn apply_sorts(&mut self) {
        self.refresh_album_aliases();
        let (tk, td) = self.sort_of("tracks");
        let (ak, ad) = self.sort_of("albums");
        let (rk, rd) = self.sort_of("artists");
        let (pk, pd) = self.sort_of("playlists");
        let (mk, md) = self.sort_of("mixes");
        let ratings = self.ratings.clone();
        let dir = |o: std::cmp::Ordering, desc: bool| if desc { o.reverse() } else { o };
        if let Load::Ready(list) = &mut self.fav_tracks {
            let ranks = self.sort_ranks.entry("tracks").or_default();
            rank(ranks, list, |t| t.id.to_string());
            list.sort_by(|a, b| {
                let o = match tk {
                    SortKey::Name => text_key(&a.title).cmp(&text_key(&b.title)),
                    SortKey::Artist => text_key(&a.artist_names()).cmp(&text_key(&b.artist_names())),
                    SortKey::Album => {
                        let t = |x: &Track| x.album.as_ref().map(|a| text_key(&a.title)).unwrap_or_default();
                        t(a).cmp(&t(b)).then(a.track_number.cmp(&b.track_number))
                    }
                    SortKey::Duration => a.duration.cmp(&b.duration),
                    SortKey::Rating => ratings.get(b.id).cmp(&ratings.get(a.id)),
                    _ => ranks.get(&a.id.to_string()).cmp(&ranks.get(&b.id.to_string())),
                };
                dir(o, td)
            });
        }
        if let Load::Ready(list) = &mut self.fav_albums {
            let ranks = self.sort_ranks.entry("albums").or_default();
            rank(ranks, list, |a| a.id.to_string());
            list.sort_by(|a, b| {
                let o = match ak {
                    SortKey::Name => text_key(&a.title).cmp(&text_key(&b.title)),
                    SortKey::Artist => {
                        text_key(&a.artist_names()).cmp(&text_key(&b.artist_names())).then(a.release_date.cmp(&b.release_date))
                    }
                    SortKey::Year => b.release_date.cmp(&a.release_date),
                    SortKey::Rating => ratings.get_album(b.id).cmp(&ratings.get_album(a.id)),
                    _ => ranks.get(&a.id.to_string()).cmp(&ranks.get(&b.id.to_string())),
                };
                dir(o, ad)
            });
        }
        if let Load::Ready(list) = &mut self.fav_artists {
            let ranks = self.sort_ranks.entry("artists").or_default();
            rank(ranks, list, |a| a.id.to_string());
            list.sort_by(|a, b| {
                let o = match rk {
                    SortKey::Name => text_key(&a.name).cmp(&text_key(&b.name)),
                    _ => ranks.get(&a.id.to_string()).cmp(&ranks.get(&b.id.to_string())),
                };
                dir(o, rd)
            });
        }
        if let Load::Ready(list) = &mut self.my_playlists {
            let ranks = self.sort_ranks.entry("playlists").or_default();
            rank(ranks, list, |p| p.uuid.clone());
            list.sort_by(|a, b| {
                let o = match pk {
                    SortKey::Name => text_key(&a.title).cmp(&text_key(&b.title)),
                    SortKey::Count => b.number_of_tracks.cmp(&a.number_of_tracks),
                    _ => ranks.get(&a.uuid).cmp(&ranks.get(&b.uuid)),
                };
                dir(o, pd)
            });
        }
        if let Load::Ready(list) = &mut self.my_mixes {
            let ranks = self.sort_ranks.entry("mixes").or_default();
            rank(ranks, list, |m| m.id.clone());
            list.sort_by(|a, b| {
                let o = match mk {
                    SortKey::Name => text_key(&a.title).cmp(&text_key(&b.title)),
                    _ => ranks.get(&a.id).cmp(&ranks.get(&b.id)),
                };
                dir(o, md)
            });
        }
        self.rebuild_library();
    }

    /// Single choke point applying Abyss's metadata overlay to a track in place.
    /// Captures the un-overridden snapshot in `raw_tracks` on first sight so Edit/Reset
    /// always have the original source fields, and links virtual album ids when present.
    pub fn apply_overrides_to_track(&mut self, track: &mut Track) {
        if track.id == 0 {
            return;
        }
        self.raw_tracks.entry(track.id).or_insert_with(|| track.clone());
        crate::identity::apply_overrides(track, &self.metadata_overrides);
        if let Some(&va_id) = self.virtual_album_map.get(&track.id) {
            if let Some(Load::Ready((va, _))) = self.albums.get(&va_id) {
                track.album = Some(crate::tidal::AlbumRef { id: va.id, title: va.title.clone(), cover: va.cover.clone(), source_id: None });
            }
        }
        // Link overridden or id-less track artists to their custom artist page so every artist click navigates there.
        for a in &mut track.artists {
            if a.id == 0 {
                if let Some((ck, _)) = self.custom_artists.canonical_key_and_name(&a.name) {
                    if let Some(&vid) = self.virtual_artist_key_to_id.get(&ck) {
                        a.id = vid;
                    }
                }
            }
        }
    }

    pub fn apply_overrides_to_tracks(&mut self, tracks: &mut [Track]) {
        for t in tracks {
            self.apply_overrides_to_track(t);
        }
    }

    pub fn apply_overrides_to_album(&mut self, album: &mut Album) {
        if album.id == 0 || crate::overlay::is_virtual_album_id(album.id) {
            return;
        }
        self.raw_albums.entry(album.id).or_insert_with(|| album.clone());
        crate::identity::apply_album_overrides(album, &self.metadata_overrides);
    }

    pub fn apply_overrides_to_artist_page(&mut self, page: &mut ArtistPage) {
        self.apply_overrides_to_tracks(&mut page.top_tracks);
        for a in &mut page.albums {
            self.apply_overrides_to_album(a);
        }
        for a in &mut page.singles {
            self.apply_overrides_to_album(a);
        }
        for a in &mut page.appears_on {
            self.apply_overrides_to_album(a);
        }
    }

    pub fn raw_album_of(&self, album: &Album) -> Album {
        self.raw_albums.get(&album.id).cloned().unwrap_or_else(|| album.clone())
    }

    pub fn apply_overrides_to_search(&mut self, res: &mut SearchResults) {
        self.apply_overrides_to_tracks(&mut res.tracks);
        self.apply_overrides_to_tracks(&mut res.videos);
        for a in &mut res.albums {
            self.apply_overrides_to_album(a);
        }
        match &mut res.top {
            Some(Item::Track(t)) => self.apply_overrides_to_track(t),
            Some(Item::Album(a)) => self.apply_overrides_to_album(a),
            _ => {}
        }
    }

    /// Return the clean un-overridden source snapshot of `track` (used for Save to Abyss,
    /// diffing in Edit info…, and restoring on Reset).
    pub fn raw_track_of(&self, track: &Track) -> Track {
        self.saved_tracks.tracks.get(&track.id).or_else(|| self.raw_tracks.get(&track.id)).cloned().unwrap_or_else(|| track.clone())
    }

    /// Save or remove a track in Abyss's own `saved-tracks.json` overlay (never touches remote servers).
    pub fn toggle_saved_track(&mut self, track: &Track, save: bool) -> Task<Message> {
        let changed = if save {
            let raw = self.raw_track_of(track);
            self.saved_tracks.insert(raw)
        } else {
            // A track that leaves Abyss and has no provider copy left takes its edits with it, so
            // saving the same video again later does not silently bring them back.
            if self.track_in_provider_library(track).is_none() && self.metadata_overrides.reset(track.id) {
                self.metadata_overrides.save();
            }
            self.saved_tracks.remove(track.id)
        };
        if changed {
            self.saved_tracks.save();
            self.rebuild_library();
        }
        self.notify_toast(crate::i18n::t(if save { "overlay.saved_toast" } else { "overlay.removed_toast" }));
        Task::none()
    }

    pub fn open_edit_info(&mut self, track: &Track) -> Task<Message> {
        let base = self.raw_track_of(track);
        let existing = self.metadata_overrides.get(track.id);
        let mut shown = base.clone();
        crate::identity::apply_overrides(&mut shown, &self.metadata_overrides);
        self.edit_draft = crate::overlay::OverrideDraft::from_track(&shown, existing);
        self.edit_clean_preview = None;
        self.open_dialog(Dialog::EditInfo { base, has_override: existing.is_some() })
    }

    pub fn open_make_album(&mut self) -> Task<Message> {
        let page_tracks = self.page_tracks();
        let selected_ids = super::rows::selected_ids_on(&self.page, &page_tracks);
        let tracks: Vec<Track> = selected_ids.into_iter().filter_map(|id| page_tracks.iter().find(|t| t.id == id).cloned()).collect();
        if tracks.len() < 2 {
            self.notify_toast(crate::i18n::t("overlay.make_album_need_two"));
            return Task::none();
        }
        let first = &tracks[0];
        let first_ov = self.metadata_overrides.get(first.id);
        self.make_album_title = first.album.as_ref().map(|a| a.title.clone()).unwrap_or_default();
        self.make_album_artist = first_ov
            .and_then(|o| o.album_artist.clone())
            .unwrap_or_else(|| first.artists.first().map(|a| a.name.clone()).unwrap_or_default());
        self.make_album_year = first_ov.and_then(|o| o.year.clone()).unwrap_or_default();
        self.make_album_cover = first_ov
            .and_then(|o| o.cover.as_deref())
            .map(crate::overlay::display_cover)
            .or_else(|| first.album.as_ref().and_then(|a| a.cover.as_deref()).map(crate::overlay::display_cover))
            .unwrap_or_default();
        self.open_dialog(Dialog::MakeAlbum { tracks })
    }

    pub fn reset_edit_info(&mut self) -> Task<Message> {
        let Some(Dialog::EditInfo { base, .. }) = self.dialog.take() else {
            return Task::none();
        };
        let id = base.id;
        self.raw_tracks.insert(id, base);
        self.metadata_overrides.reset(id);
        self.metadata_overrides.save();
        self.edit_clean_preview = None;
        self.refresh_overridden_tracks(&[id]);
        self.notify_toast(crate::i18n::t("overlay.reset_toast"));
        Task::none()
    }

    fn submit_edit_info(&mut self, base: Track) -> Task<Message> {
        let id = base.id;
        self.raw_tracks.insert(id, base.clone());
        let ov = self.edit_draft.diff_against(&base, self.metadata_overrides.get(id));
        self.metadata_overrides.set(id, ov);
        self.metadata_overrides.save();
        self.edit_clean_preview = None;
        self.refresh_overridden_tracks(&[id]);
        self.notify_toast(crate::i18n::t("overlay.updated_toast"));
        Task::none()
    }

    fn submit_make_album(&mut self, tracks: Vec<Track>) -> Task<Message> {
        let album_title = self.make_album_title.trim().to_string();
        if album_title.is_empty() {
            self.notify_toast(crate::i18n::t("overlay.album_title_required"));
            return Task::none();
        }
        let album_artist = self.make_album_artist.trim().to_string();
        let year = self.make_album_year.trim().to_string();
        let cover = crate::overlay::normalize_cover(&self.make_album_cover);

        let mut ids = Vec::with_capacity(tracks.len());
        for (idx, t) in tracks.iter().enumerate() {
            let raw = self.raw_track_of(t);
            self.raw_tracks.insert(raw.id, raw.clone());
            self.saved_tracks.insert_for_album(raw);

            let mut ov = self.metadata_overrides.get(t.id).cloned().unwrap_or_default();
            ov.album = Some(album_title.clone());
            if !album_artist.is_empty() {
                ov.album_artist = Some(album_artist.clone());
            }
            if !year.is_empty() {
                ov.year = Some(year.clone());
            }
            if !cover.is_empty() {
                ov.cover = Some(cover.clone());
            }
            ov.track_number = Some((idx + 1) as u32);
            ov.disc_number = Some(1);
            self.metadata_overrides.set(t.id, ov);
            ids.push(t.id);
        }
        self.saved_tracks.save();
        self.metadata_overrides.save();
        super::rows::clear_selection();
        self.refresh_overridden_tracks(&ids);
        self.notify_toast(crate::i18n::text("overlay.album_created_toast", std::slice::from_ref(&album_title)));
        if let Some(&va_id) = ids.first().and_then(|id| self.virtual_album_map.get(id)) {
            return self.navigate(Page::Album(crate::tidal::ItemId::Virtual(va_id)));
        }
        Task::none()
    }

    /// All tracks belonging to a custom (virtual) artist: its virtual albums' tracks first, then loose tracks.
    pub fn custom_artist_tracks(&self, artist_id: u64) -> Vec<Track> {
        let Some(Load::Ready(page)) = self.artists.get(&artist_id) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for al in &page.albums {
            if let Some(Load::Ready((_, tracks))) = self.albums.get(&al.id) {
                for t in tracks {
                    if seen.insert(t.id) {
                        out.push(t.clone());
                    }
                }
            }
        }
        for t in &page.top_tracks {
            if seen.insert(t.id) {
                out.push(t.clone());
            }
        }
        out
    }

    /// Return the virtual artist id corresponding to `id` (either `id` itself or a virtual member of a merged group).
    pub fn custom_artist_id_for(&self, id: u64) -> Option<u64> {
        if crate::overlay::is_virtual_artist_id(id) {
            return Some(id);
        }
        self.artist_members(id).into_iter().find(|m| crate::overlay::is_virtual_artist_id(m.id)).map(|m| m.id)
    }

    /// Saved / library tracks that do not belong to any virtual album (or have an empty album title),
    /// offered in the "Add album…" / "Add tracks…" picker.
    pub fn albumless_tracks(&self) -> Vec<Track> {
        let q = crate::local::fold(self.picker_query.trim());
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for t in &self.lib_tracks {
            if self.virtual_album_map.contains_key(&t.id) {
                continue;
            }
            let has_real_album =
                t.album.as_ref().is_some_and(|a| !a.title.trim().is_empty() && a.id != 0 && !crate::overlay::is_virtual_album_id(a.id));
            // Include any saved-in-Abyss track not yet in a virtual album, plus any albumless track (e.g. YT videos).
            if !self.saved_tracks.contains(t.id) && has_real_album {
                continue;
            }
            if !q.is_empty() && !self.track_matches_query(t, &q) {
                continue;
            }
            if seen.insert(t.id) {
                out.push(t.clone());
            }
        }
        out
    }

    pub fn open_edit_album(&mut self, album: &Album) -> Task<Message> {
        let is_virtual = crate::overlay::is_virtual_album_id(album.id);
        let base = if is_virtual { album.clone() } else { self.raw_album_of(album) };
        let existing = if is_virtual { None } else { self.metadata_overrides.get_album(album.id) };
        let mut shown = base.clone();
        if !is_virtual {
            crate::identity::apply_album_overrides(&mut shown, &self.metadata_overrides);
        }
        self.edit_album_draft = crate::overlay::AlbumOverrideDraft::from_album(&shown, existing);
        self.open_dialog(Dialog::EditAlbum { base, is_virtual, has_override: existing.is_some(), collision: None })
    }

    fn submit_edit_album(&mut self, base: Album, is_virtual: bool, confirm_merge: bool) -> Task<Message> {
        let new_title = self.edit_album_draft.title.trim().to_string();
        if new_title.is_empty() {
            self.notify_toast(crate::i18n::t("overlay.album_title_required"));
            return Task::none();
        }
        if is_virtual {
            let member_ids: Vec<u64> =
                self.albums.get(&base.id).and_then(Load::ready).map(|(_, ts)| ts.iter().map(|t| t.id).collect()).unwrap_or_default();
            let existing_pages: HashMap<u64, (Album, Vec<Track>)> = self
                .virtual_album_ids
                .iter()
                .filter_map(|id| self.albums.get(id).and_then(Load::ready).map(|p| (*id, p.clone())))
                .collect();
            let old_artist = base.artists.first().map(|a| a.name.as_str()).unwrap_or("");
            match crate::overlay::bulk_edit_virtual_album(
                base.id,
                &member_ids,
                &base.title,
                old_artist,
                &new_title,
                &self.edit_album_draft.album_artist,
                &self.edit_album_draft.year,
                &self.edit_album_draft.cover,
                confirm_merge,
                &existing_pages,
                &mut self.metadata_overrides,
                &mut self.custom_artists,
            ) {
                Ok(new_id) => {
                    self.dialog = None;
                    self.metadata_overrides.save();
                    self.custom_artists.save();
                    self.refresh_overridden_tracks(&member_ids);
                    self.notify_toast(crate::i18n::t("overlay.album_updated_toast"));
                    if new_id != base.id && self.page == Page::Album(crate::tidal::ItemId::Virtual(base.id)) {
                        self.page = Page::Album(crate::tidal::ItemId::Virtual(new_id));
                    }
                    Task::none()
                }
                Err(collision) => {
                    if let Some(Dialog::EditAlbum { collision: slot, .. }) = &mut self.dialog {
                        *slot = Some(collision);
                    }
                    Task::none()
                }
            }
        } else {
            let id = base.id;
            self.raw_albums.insert(id, base.clone());
            let aov = self.edit_album_draft.diff_against(&base);
            self.metadata_overrides.set_album(id, aov);
            self.metadata_overrides.save();
            self.dialog = None;
            self.refresh_overridden_albums(&[id]);
            self.notify_toast(crate::i18n::t("overlay.album_updated_toast"));
            Task::none()
        }
    }

    pub fn submit_edit_album_merge(&mut self) -> Task<Message> {
        let Some(Dialog::EditAlbum { base, is_virtual, .. }) = self.dialog.clone() else {
            return Task::none();
        };
        self.submit_edit_album(base, is_virtual, true)
    }

    pub fn reset_edit_album(&mut self) -> Task<Message> {
        let Some(Dialog::EditAlbum { base, is_virtual: false, .. }) = self.dialog.take() else {
            return Task::none();
        };
        let id = base.id;
        self.raw_albums.insert(id, base);
        self.metadata_overrides.reset_album(id);
        self.metadata_overrides.save();
        self.refresh_overridden_albums(&[id]);
        self.notify_toast(crate::i18n::t("overlay.reset_toast"));
        Task::none()
    }

    /// Re-apply album overrides (or restore originals after Reset) across library, open album pages,
    /// artist shelves, search caches, queue, and now playing.
    fn refresh_overridden_albums(&mut self, ids: &[u64]) {
        self.rebuild_library();
        let id_set: std::collections::HashSet<u64> = ids.iter().copied().collect();
        let fresh_album = |app: &App, cur: &Album| -> Album {
            let mut a = app.raw_album_of(cur);
            crate::identity::apply_album_overrides(&mut a, &app.metadata_overrides);
            a
        };
        let mut updated_albums: HashMap<u64, Album> = HashMap::new();
        for &id in &id_set {
            if let Some(raw) = self.raw_albums.get(&id) {
                updated_albums.insert(id, fresh_album(self, raw));
            }
        }
        for (&aid, load) in &mut self.albums {
            if id_set.contains(&aid) {
                if let Load::Ready((al, tracks)) = load {
                    if let Some(fresh) = updated_albums.get(&aid) {
                        *al = fresh.clone();
                    }
                    for t in tracks {
                        if let Some(raw) = self.raw_tracks.get(&t.id).cloned() {
                            let mut nt = raw;
                            crate::identity::apply_overrides(&mut nt, &self.metadata_overrides);
                            *t = nt;
                        }
                    }
                }
            }
        }
        let app_ref_albums: HashMap<u64, Album> = updated_albums.clone();
        for load in self.artists.values_mut() {
            if let Load::Ready(page) = load {
                for a in page.albums.iter_mut().chain(&mut page.singles).chain(&mut page.appears_on) {
                    if let Some(fresh) = app_ref_albums.get(&a.id) {
                        *a = fresh.clone();
                    }
                }
            }
        }
        for load in self.search.values_mut().chain(self.yt_search.values_mut()) {
            if let Load::Ready(res) = load {
                for a in &mut res.albums {
                    if let Some(fresh) = app_ref_albums.get(&a.id) {
                        *a = fresh.clone();
                    }
                }
                if let Some(Item::Album(a)) = &mut res.top {
                    if let Some(fresh) = app_ref_albums.get(&a.id) {
                        *a = fresh.clone();
                    }
                }
            }
        }
        // Also refresh track.album titles/covers on queue & now playing.
        let mut affected_tracks = Vec::new();
        for q in &self.queue {
            if q.track.album.as_ref().is_some_and(|a| id_set.contains(&a.id)) {
                affected_tracks.push(q.track.id);
            }
        }
        if let Some(now) = &self.now {
            if now.track.album.as_ref().is_some_and(|a| id_set.contains(&a.id)) {
                affected_tracks.push(now.track.id);
            }
        }
        if !affected_tracks.is_empty() {
            self.refresh_overridden_tracks(&affected_tracks);
        }
    }

    pub fn open_edit_artist(&mut self, artist_id: u64) -> Task<Message> {
        let Some(va_id) = self.custom_artist_id_for(artist_id) else {
            return Task::none();
        };
        let Some(Load::Ready(page)) = self.artists.get(&va_id) else {
            return Task::none();
        };
        let old_name = page.artist.name.clone();
        let existing = self.custom_artists.resolve(&old_name);
        self.edit_artist_name = old_name.clone();
        self.edit_artist_image = existing.and_then(|(_, e)| e.image.as_deref()).map(crate::overlay::display_cover).unwrap_or_default();
        self.edit_artist_aliases = existing.map(|(_, e)| e.aliases.join(", ")).unwrap_or_default();
        self.open_dialog(Dialog::EditArtist { old_name, artist_id: va_id })
    }

    fn submit_edit_artist(&mut self, old_name: String, old_artist_id: u64) -> Task<Message> {
        let new_name = self.edit_artist_name.trim().to_string();
        if !crate::overlay::CustomArtists::is_valid_name(&new_name) {
            self.notify_toast(crate::i18n::t("artist.invalid_name"));
            return Task::none();
        }
        let image = {
            let norm = crate::overlay::normalize_cover(&self.edit_artist_image);
            (!norm.is_empty()).then_some(norm)
        };
        let aliases: Vec<String> =
            self.edit_artist_aliases.split([',', ';']).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect();
        let Some((new_id, affected)) = crate::overlay::rename_custom_artist(
            &old_name,
            &new_name,
            image,
            aliases,
            &mut self.metadata_overrides,
            &mut self.custom_artists,
        ) else {
            self.notify_toast(crate::i18n::t("artist.invalid_name"));
            return Task::none();
        };
        self.dialog = None;
        self.metadata_overrides.save();
        self.custom_artists.save();
        self.refresh_overridden_tracks(&affected);
        self.notify_toast(crate::i18n::t("artist.updated_toast"));
        if new_id != old_artist_id && self.page == Page::Artist(crate::tidal::ItemId::Virtual(old_artist_id)) {
            self.page = Page::Artist(crate::tidal::ItemId::Virtual(new_id));
        }
        Task::none()
    }

    pub fn prompt_delete_custom_artist(&mut self) -> Task<Message> {
        let Some(Dialog::EditArtist { old_name, artist_id }) = self.dialog.clone() else {
            return Task::none();
        };
        let (album_count, track_count) = self
            .artists
            .get(&artist_id)
            .and_then(Load::ready)
            .map(|p| (p.albums.len(), self.custom_artist_tracks(artist_id).len()))
            .unwrap_or((0, 0));
        self.open_dialog(Dialog::ConfirmDeleteCustomArtist { name: old_name, album_count, track_count })
    }

    fn confirm_delete_custom_artist(&mut self, name: String) -> Task<Message> {
        let va_id = self.custom_artists.canonical_key_and_name(&name).map(|(k, _)| crate::overlay::virtual_artist_id(&k));
        let affected = crate::overlay::delete_custom_artist(&name, &mut self.metadata_overrides, &mut self.custom_artists);
        self.metadata_overrides.save();
        self.custom_artists.save();
        self.refresh_overridden_tracks(&affected);
        self.notify_toast(crate::i18n::text("artist.deleted_toast", std::slice::from_ref(&name)));
        if let Some(vid) = va_id {
            if self.page == Page::Artist(crate::tidal::ItemId::Virtual(vid)) {
                return self.set_library_cat("artists");
            }
        }
        Task::none()
    }

    pub fn open_new_empty_album(&mut self, artist_name: String) -> Task<Message> {
        self.empty_album_title.clear();
        self.empty_album_year.clear();
        self.empty_album_cover.clear();
        self.open_dialog(Dialog::NewEmptyAlbum { artist_name })
    }

    fn submit_new_empty_album(&mut self, artist_name: String) -> Task<Message> {
        let title = self.empty_album_title.trim().to_string();
        if title.is_empty() {
            self.notify_toast(crate::i18n::t("overlay.album_title_required"));
            return Task::none();
        }
        let year = self.empty_album_year.trim().to_string();
        let cover = {
            let norm = crate::overlay::normalize_cover(&self.empty_album_cover);
            (!norm.is_empty()).then_some(norm)
        };
        let Some(va_id) = self.custom_artists.add_empty_album(&artist_name, &title, &year, cover) else {
            self.notify_toast(crate::i18n::t("artist.invalid_name"));
            return Task::none();
        };
        self.dialog = None;
        self.custom_artists.save();
        self.rebuild_library();
        self.notify_toast(crate::i18n::text("overlay.album_created_toast", std::slice::from_ref(&title)));
        self.navigate(Page::Album(crate::tidal::ItemId::Virtual(va_id)))
    }

    pub fn open_track_picker(&mut self, target: super::TrackPickerTarget) -> Task<Message> {
        self.picker_query.clear();
        self.picker_selected.clear();
        self.open_dialog(Dialog::PickTracksForAlbum { target })
    }

    fn submit_track_picker(&mut self, target: super::TrackPickerTarget) -> Task<Message> {
        let chosen: Vec<Track> = self.lib_tracks.iter().filter(|t| self.picker_selected.contains(&t.id)).cloned().collect();
        match target {
            super::TrackPickerTarget::NewAlbum { artist_name } => {
                if chosen.len() < 2 {
                    self.notify_toast(crate::i18n::t("overlay.make_album_need_two"));
                    return Task::none();
                }
                let first = &chosen[0];
                let first_ov = self.metadata_overrides.get(first.id);
                self.make_album_title = String::new();
                self.make_album_artist = artist_name;
                self.make_album_year = first_ov.and_then(|o| o.year.clone()).unwrap_or_default();
                self.make_album_cover = first_ov
                    .and_then(|o| o.cover.as_deref())
                    .map(crate::overlay::display_cover)
                    .or_else(|| first.album.as_ref().and_then(|a| a.cover.as_deref()).map(crate::overlay::display_cover))
                    .unwrap_or_default();
                self.open_dialog(Dialog::MakeAlbum { tracks: chosen })
            }
            super::TrackPickerTarget::ExistingVirtualAlbum { album_id, album_title, artist_name, year, cover } => {
                if chosen.is_empty() {
                    self.notify_toast(crate::i18n::t("artist.pick_at_least_one"));
                    return Task::none();
                }
                let existing_count = self
                    .albums
                    .get(&album_id)
                    .and_then(Load::ready)
                    .map(|(_, ts)| ts.iter().map(|t| t.track_number).max().unwrap_or(ts.len() as u32))
                    .unwrap_or(0);
                let norm_cover = crate::overlay::normalize_cover(&cover);
                let mut ids = Vec::with_capacity(chosen.len());
                for (idx, t) in chosen.iter().enumerate() {
                    let raw = self.raw_track_of(t);
                    self.raw_tracks.insert(raw.id, raw.clone());
                    self.saved_tracks.insert_for_album(raw);
                    let mut ov = self.metadata_overrides.get(t.id).cloned().unwrap_or_default();
                    ov.album = Some(album_title.clone());
                    if !artist_name.is_empty() {
                        ov.album_artist = Some(artist_name.clone());
                    }
                    if !year.is_empty() {
                        ov.year = Some(year.clone());
                    }
                    if !norm_cover.is_empty() {
                        ov.cover = Some(norm_cover.clone());
                    }
                    ov.track_number = Some(existing_count + idx as u32 + 1);
                    if ov.disc_number.is_none() {
                        ov.disc_number = Some(1);
                    }
                    self.metadata_overrides.set(t.id, ov);
                    ids.push(t.id);
                }
                self.dialog = None;
                self.saved_tracks.save();
                self.metadata_overrides.save();
                self.refresh_overridden_tracks(&ids);
                self.notify_toast(crate::i18n::text("artist.tracks_added_to_album", &[ids.len().to_string()]));
                Task::none()
            }
        }
    }

    pub fn remove_track_from_virtual_album_ui(&mut self, album_id: u64, track_id: u64) -> Task<Message> {
        if crate::overlay::remove_track_from_virtual_album(track_id, &mut self.metadata_overrides) {
            // A track that was here only for the album leaves Abyss with it.
            if self.saved_tracks.is_album_only(track_id) {
                if let Some(track) = self.saved_tracks.tracks.get(&track_id).cloned() {
                    if self.track_in_provider_library(&track).is_none() {
                        self.metadata_overrides.reset(track_id);
                    }
                }
                self.saved_tracks.remove(track_id);
                self.saved_tracks.save();
            }
            self.metadata_overrides.save();
            self.refresh_overridden_tracks(&[track_id]);
            self.notify_toast(crate::i18n::t("artist.track_removed_from_album"));
            if !self.virtual_album_ids.contains(&album_id) && self.page == Page::Album(crate::tidal::ItemId::Virtual(album_id)) {
                return self.set_library_cat("albums");
            }
        }
        Task::none()
    }

    pub fn virtual_album_track_count(&self, album_id: u64) -> usize {
        self.albums.get(&album_id).and_then(Load::ready).map(|(_, ts)| ts.len()).unwrap_or(0)
    }

    /// Close the YouTube Music WebView2 window, erase its persistent browser
    /// profile and cache, and reopen a clean sign-in window.
    pub fn reset_yt_sign_in(&mut self) -> Task<Message> {
        let yt = self.ytmusic.clone();
        if self.now.as_ref().is_some_and(|n| n.track.is_yt()) {
            self.ytmusic.stop();
            self.now = None;
            self.snap.paused = true;
        }
        self.queue.retain(|q| !q.track.is_yt());
        {
            let mut s = self.settings.lock();
            s.ytmusic_enabled = true;
            s.ytmusic_signed_in = false;
            s.ytmusic_account_key = None;
            s.ytmusic_account = None;
            s.ytmusic_picture = None;
            s.save();
        }
        self.clear_yt_likes();
        self.yt_tracks = Load::Idle;
        self.yt_albums = Load::Idle;
        self.yt_artists = Load::Idle;
        self.yt_playlists = Load::Idle;
        self.yt_search.clear();
        self.rebuild_library();
        Task::perform(super::blocking(move || yt.clear_data()), |res| {
            Message::Done(Callback::new(move |app: &mut App| {
                match res {
                    Ok(()) => match app.ytmusic.show_sign_in() {
                        Ok(()) => app.notify_toast(crate::i18n::t("ytmusic.sign_in_prompt")),
                        Err(e) => app.notify_toast(format!("{e:#}")),
                    },
                    Err(e) => app.notify_toast(crate::i18n::text("error", &[format!("{e:#}")])),
                }
                Task::none()
            }))
        })
    }

    pub fn delete_virtual_album_ui(&mut self, album: Album, also_delete_tracks: bool) -> Task<Message> {
        let member_ids: Vec<u64> =
            self.albums.get(&album.id).and_then(Load::ready).map(|(_, ts)| ts.iter().map(|t| t.id).collect()).unwrap_or_default();
        let album_artist = album.artists.first().map(|a| a.name.clone()).unwrap_or_default();
        let affected = crate::overlay::delete_virtual_album(
            album.id,
            &album.title,
            &album_artist,
            &member_ids,
            also_delete_tracks,
            &mut self.saved_tracks,
            &mut self.metadata_overrides,
            &mut self.custom_artists,
        );
        self.saved_tracks.save();
        self.metadata_overrides.save();
        self.custom_artists.save();
        self.refresh_overridden_tracks(&affected);
        let toast_key = if also_delete_tracks { "overlay.album_and_tracks_deleted_toast" } else { "overlay.album_deleted_toast" };
        self.notify_toast(crate::i18n::text(toast_key, std::slice::from_ref(&album.title)));
        if self.page == Page::Album(crate::tidal::ItemId::Virtual(album.id)) {
            return self.set_library_cat("albums");
        }
        Task::none()
    }

    pub fn move_virtual_album_track_ui(&mut self, album_id: u64, from: usize, to: usize) {
        let ordered_ids: Vec<u64> =
            self.albums.get(&album_id).and_then(Load::ready).map(|(_, ts)| ts.iter().map(|t| t.id).collect()).unwrap_or_default();
        if crate::overlay::reorder_virtual_album_tracks(&ordered_ids, from, to, &mut self.metadata_overrides) {
            self.metadata_overrides.save();
            self.refresh_overridden_tracks(&ordered_ids);
        }
    }

    pub fn open_move_album_to_artist(&mut self, album_id: u64) -> Task<Message> {
        let Some(Load::Ready((album, _))) = self.albums.get(&album_id) else {
            return Task::none();
        };
        let album_title = album.title.clone();
        let old_artist = album.artists.first().map(|a| a.name.clone()).unwrap_or_default();
        self.move_album_artist = old_artist.clone();
        self.open_dialog(Dialog::MoveAlbumToArtist { album_id, album_title, old_artist, collision: None })
    }

    fn submit_move_album_to_artist(
        &mut self,
        album_id: u64,
        album_title: String,
        old_artist: String,
        confirm_merge: bool,
    ) -> Task<Message> {
        let new_artist = self.move_album_artist.trim().to_string();
        if !crate::overlay::CustomArtists::is_valid_name(&new_artist) {
            self.notify_toast(crate::i18n::t("artist.invalid_name"));
            return Task::none();
        }
        let (year, cover, member_ids) = self
            .albums
            .get(&album_id)
            .and_then(Load::ready)
            .map(|(al, ts)| {
                (
                    al.release_date.clone(),
                    al.cover.as_deref().map(crate::overlay::display_cover).unwrap_or_default(),
                    ts.iter().map(|t| t.id).collect::<Vec<_>>(),
                )
            })
            .unwrap_or_default();
        let existing_pages: HashMap<u64, (Album, Vec<Track>)> =
            self.virtual_album_ids.iter().filter_map(|id| self.albums.get(id).and_then(Load::ready).map(|p| (*id, p.clone()))).collect();
        match crate::overlay::bulk_edit_virtual_album(
            album_id,
            &member_ids,
            &album_title,
            &old_artist,
            &album_title,
            &new_artist,
            &year,
            &cover,
            confirm_merge,
            &existing_pages,
            &mut self.metadata_overrides,
            &mut self.custom_artists,
        ) {
            Ok(new_id) => {
                self.dialog = None;
                self.metadata_overrides.save();
                self.custom_artists.save();
                self.refresh_overridden_tracks(&member_ids);
                self.notify_toast(crate::i18n::t("overlay.album_updated_toast"));
                if new_id != album_id && self.page == Page::Album(crate::tidal::ItemId::Virtual(album_id)) {
                    self.page = Page::Album(crate::tidal::ItemId::Virtual(new_id));
                }
                Task::none()
            }
            Err(collision) => {
                if let Some(Dialog::MoveAlbumToArtist { collision: slot, .. }) = &mut self.dialog {
                    *slot = Some(collision);
                }
                Task::none()
            }
        }
    }

    pub fn submit_move_album_merge(&mut self) -> Task<Message> {
        let Some(Dialog::MoveAlbumToArtist { album_id, album_title, old_artist, .. }) = self.dialog.clone() else {
            return Task::none();
        };
        self.submit_move_album_to_artist(album_id, album_title, old_artist, true)
    }

    /// Re-apply overrides (or restore originals after Reset) across every live UI collection:
    /// library, virtual albums, queue, now playing, search caches, playlists, and lyrics.
    fn refresh_overridden_tracks(&mut self, ids: &[u64]) {
        self.rebuild_library();
        let id_set: std::collections::HashSet<u64> = ids.iter().copied().collect();
        let fresh_for = |app: &App, cur: &Track| -> Track {
            let mut t = app.raw_track_of(cur);
            crate::identity::apply_overrides(&mut t, &app.metadata_overrides);
            if let Some(&va_id) = app.virtual_album_map.get(&t.id) {
                if let Some(Load::Ready((va, _))) = app.albums.get(&va_id) {
                    t.album = Some(crate::tidal::AlbumRef { id: va.id, title: va.title.clone(), cover: va.cover.clone(), source_id: None });
                }
            }
            for a in &mut t.artists {
                if a.id == 0 {
                    if let Some((ck, _)) = app.custom_artists.canonical_key_and_name(&a.name) {
                        if let Some(&vid) = app.virtual_artist_key_to_id.get(&ck) {
                            a.id = vid;
                        }
                    }
                }
            }
            t
        };

        let mut updated: HashMap<u64, Track> = HashMap::new();
        for &id in &id_set {
            if let Some(raw) = self.saved_tracks.tracks.get(&id).or_else(|| self.raw_tracks.get(&id)) {
                updated.insert(id, fresh_for(self, raw));
            }
        }

        let patch = |t: &mut Track| {
            if let Some(new_t) = updated.get(&t.id) {
                *t = new_t.clone();
            }
        };

        for q in &mut self.queue {
            patch(&mut q.track);
        }
        if let Some(unshuffled) = &mut self.unshuffled {
            for q in unshuffled {
                patch(&mut q.track);
            }
        }
        if let Some(now) = &mut self.now {
            if let Some(new_t) = updated.get(&now.track.id) {
                now.track = new_t.clone();
                crate::tidal::lyrics::forget_missing(&now.track);
                self.lyrics.remove(&now.track.id);
                self.lyrics_docs.remove(&now.track.id);
                self.lyrics_epoch = self.lyrics_epoch.wrapping_add(1);
            }
        }
        for (&aid, load) in &mut self.albums {
            if !self.virtual_album_ids.contains(&aid) {
                if let Load::Ready((_, list)) = load {
                    for t in list {
                        patch(t);
                    }
                }
            }
        }
        for load in self.playlists.values_mut() {
            if let Load::Ready((_, list)) = load {
                for t in list {
                    patch(t);
                }
            }
        }
        for load in self.search.values_mut().chain(self.yt_search.values_mut()) {
            if let Load::Ready(res) = load {
                for t in &mut res.tracks {
                    patch(t);
                }
                for t in &mut res.videos {
                    patch(t);
                }
                if let Some(Item::Track(t)) = &mut res.top {
                    patch(t);
                }
            }
        }
    }

    /// The Library's lists: TIDAL favourites, YouTube Music, local files, and Abyss-saved tracks together.
    pub fn rebuild_library(&mut self) {
        let (tk, td) = self.sort_of("tracks");
        let (ak, ad) = self.sort_of("albums");
        let (rk, rd) = self.sort_of("artists");
        let ratings = self.ratings.clone();
        let dir = |o: std::cmp::Ordering, desc: bool| if desc { o.reverse() } else { o };

        // 1. Build overlaid saved tracks, virtual albums, and custom (virtual) artists.
        let mut saved_overlaid: Vec<Track> = self.saved_tracks.list();
        for t in &mut saved_overlaid {
            self.raw_tracks.entry(t.id).or_insert_with(|| t.clone());
            crate::identity::apply_overrides(t, &self.metadata_overrides);
        }
        let va_out = crate::overlay::build_virtual_albums(&saved_overlaid, &self.metadata_overrides, &self.custom_artists);
        let custom_artists_out =
            crate::overlay::build_custom_artists(&saved_overlaid, &va_out, &self.metadata_overrides, &self.custom_artists);
        let (virtual_albums, virtual_pages, track_to_va) = (va_out.albums, va_out.pages, va_out.track_to_album);

        // Replace stale virtual album entries in `self.albums`.
        for old_id in self.virtual_album_ids.drain() {
            self.albums.remove(&old_id);
        }
        for (va_id, page) in virtual_pages {
            self.virtual_album_ids.insert(va_id);
            self.albums.insert(va_id, Load::Ready(page));
        }
        self.virtual_album_map = track_to_va;
        self.saved_tracks.adopt_album_members(&self.virtual_album_map);

        // Replace stale custom (virtual) artist pages in `self.artists`.
        for old_id in self.virtual_artist_ids.drain() {
            self.artists.remove(&old_id);
        }
        for (vid, page) in custom_artists_out.pages {
            self.virtual_artist_ids.insert(vid);
            self.artists.insert(vid, Load::Ready(page));
        }
        self.virtual_artist_key_to_id = custom_artists_out.key_to_id;

        // Who is who first: albums are compared through their artists (including custom artists).
        let mut raw = self.local_artists.clone();
        raw.extend(self.fav_artists.ready().cloned().unwrap_or_default());
        raw.extend(self.yt_artists.ready().cloned().unwrap_or_default());
        raw.extend(custom_artists_out.artists);
        let groups = crate::identity::merge_artists(raw.clone(), &self.artist_links);
        self.artist_classes = crate::identity::artist_classes(&groups);

        let mut every: Vec<Album> = self.local_albums.clone();
        every.extend(self.fav_albums.ready().cloned().unwrap_or_default());
        every.extend(
            self.yt_albums.ready().cloned().unwrap_or_default().into_iter().map(|a| crate::identity::with_shape(a, &self.yt_shapes)),
        );
        for al in &mut every {
            self.apply_overrides_to_album(al);
        }
        every.extend(virtual_albums);
        // One entry per record, whichever sources have it.
        let album_groups = crate::identity::merge_albums(every, &self.artist_classes, &self.artist_links);
        let mut albums: Vec<Album> = album_groups.iter().map(|g| g.primary.clone()).collect();
        let twin_albums: std::collections::HashSet<(u64, u64)> =
            album_groups.iter().flat_map(|g| g.others.iter().map(move |o| (g.primary.id, o.id))).collect();
        self.lib_album_groups = album_groups.into_iter().filter(|g| !g.others.is_empty()).collect();

        let mut every_track: Vec<Track> = self.local_tracks.clone();
        every_track.extend(self.fav_tracks.ready().cloned().unwrap_or_default());
        every_track.extend(self.yt_tracks.ready().cloned().unwrap_or_default());
        let mut seen_ids: std::collections::HashSet<u64> = every_track.iter().map(|t| t.id).collect();
        for st in saved_overlaid {
            // Saved only to build an album and not hearted: it lives in the album, not in the song list.
            let in_album_only =
                self.saved_tracks.is_album_only(st.id) && self.virtual_album_map.contains_key(&st.id) && !self.fav_ids.contains(&st.id);
            if !in_album_only && seen_ids.insert(st.id) {
                every_track.push(st);
            }
        }
        // Apply Abyss's metadata overlay in one place across every library track before merging.
        for t in &mut every_track {
            self.apply_overrides_to_track(t);
        }
        // One entry per recording; the other copies stay reachable ("Play from...").
        let track_groups = crate::identity::merge_tracks_with_links(every_track, &self.artist_classes, &twin_albums, &self.artist_links);
        let mut tracks: Vec<Track> = track_groups.iter().map(|g| g.primary.clone()).collect();
        self.lib_track_twins.clear();
        for g in track_groups.iter().filter(|g| !g.others.is_empty()) {
            for m in std::iter::once(&g.primary).chain(&g.others) {
                let rest: Vec<Track> = std::iter::once(&g.primary).chain(&g.others).filter(|o| o.id != m.id).cloned().collect();
                self.lib_track_twins.insert(m.id, rest);
            }
        }
        let ranks = self.sort_ranks.entry("lib-tracks").or_default();
        rank(ranks, &tracks, |t| t.id.to_string());
        tracks.sort_by(|a, b| {
            let o = match tk {
                SortKey::Name => text_key(&a.title).cmp(&text_key(&b.title)),
                SortKey::Artist => text_key(&a.artist_names()).cmp(&text_key(&b.artist_names())),
                SortKey::Album => {
                    let t = |x: &Track| x.album.as_ref().map(|a| text_key(&a.title)).unwrap_or_default();
                    t(a).cmp(&t(b)).then(a.volume_number.cmp(&b.volume_number)).then(a.track_number.cmp(&b.track_number))
                }
                SortKey::Duration => a.duration.cmp(&b.duration),
                SortKey::Rating => ratings.get(b.id).cmp(&ratings.get(a.id)),
                _ => b.added.cmp(&a.added).then(ranks.get(&a.id.to_string()).cmp(&ranks.get(&b.id.to_string()))),
            };
            dir(o, td)
        });
        self.lib_tracks = tracks;

        let ranks = self.sort_ranks.entry("lib-albums").or_default();
        rank(ranks, &albums, |a| a.id.to_string());
        albums.sort_by(|a, b| {
            let o = match ak {
                SortKey::Name => text_key(&a.title).cmp(&text_key(&b.title)),
                SortKey::Artist => text_key(&a.artist_names()).cmp(&text_key(&b.artist_names())).then(a.release_date.cmp(&b.release_date)),
                SortKey::Year => b.release_date.cmp(&a.release_date),
                SortKey::Rating => ratings.get_album(b.id).cmp(&ratings.get_album(a.id)),
                _ => ranks.get(&a.id.to_string()).cmp(&ranks.get(&b.id.to_string())),
            };
            dir(o, ad)
        });
        self.lib_albums = albums;

        // One entry per person, whichever sources have them.
        self.lib_artists_raw = raw;
        let mut artists: Vec<Artist> = groups.iter().map(|g| g.primary.clone()).collect();
        self.lib_artist_groups = groups.into_iter().filter(|g| !g.others.is_empty()).collect();
        self.artist_merged.clear();
        let ranks = self.sort_ranks.entry("lib-artists").or_default();
        rank(ranks, &artists, |a| a.id.to_string());
        artists.sort_by(|a, b| {
            let o = match rk {
                SortKey::Name => text_key(&a.name).cmp(&text_key(&b.name)),
                _ => ranks.get(&a.id.to_string()).cmp(&ranks.get(&b.id.to_string())),
            };
            dir(o, rd)
        });
        self.lib_artists = artists;
        self.refresh_lib_shown();
    }

    // ---------------------------------------------------------- local files

    pub fn choose_local_files(&mut self, folders: bool) -> Task<Message> {
        if self.local_busy {
            return Task::none();
        }
        let title = if folders { crate::i18n::t("add_music_folder") } else { crate::i18n::t("add_audio_files") };
        Task::perform(
            blocking(move || {
                let dialog = rfd::FileDialog::new().set_title(title);
                if folders {
                    dialog.pick_folders()
                } else {
                    dialog.add_filter("Audio", &["flac", "mp3", "m4a", "aac", "alac", "wav", "aif", "aiff", "ogg", "opus"]).pick_files()
                }
                .unwrap_or_default()
            }),
            Message::LocalAdded,
        )
    }

    /// Import files and folders (picker or drag and drop) straight into the Library.
    pub fn import_local_paths(&mut self, paths: Vec<std::path::PathBuf>) -> Task<Message> {
        if self.local_busy || paths.is_empty() {
            return Task::none();
        }
        self.local_busy = true;
        self.notify_toast(crate::i18n::t("adding_to_your_library"));
        let known = self.local_tracks.iter().filter_map(|t| t.local_path.clone()).collect();
        Task::perform(
            blocking(move || {
                let folders: Vec<_> = paths.iter().filter(|p| p.is_dir()).cloned().collect();
                crate::local::remember_folders(&folders);
                crate::local::import(paths, true, known)
            }),
            |imported| {
                Message::Done(Callback::new(move |app: &mut App| {
                    app.local_busy = false;
                    let count = app.merge_local(imported.tracks);
                    let mut parts = vec![crate::i18n::text(
                        if count == 1 { "local.track_imported" } else { "local.tracks_imported" },
                        &[count.to_string()],
                    )];
                    if imported.duplicates > 0 {
                        parts.push(crate::i18n::text("already_present", &[format!("{}", imported.duplicates)]));
                    }
                    if imported.rejected > 0 {
                        parts.push(crate::i18n::text("unsupported", &[format!("{}", imported.rejected)]));
                    }
                    app.notify_toast(parts.join(" · "));
                    if count > 0 && app.page != Page::Settings {
                        return app.set_library_cat("tracks");
                    }
                    Task::none()
                }))
            },
        )
    }

    /// Look for new files in the remembered folders (in the background).
    pub(super) fn rescan_local_folders(&mut self) -> Task<Message> {
        let folders = crate::local::folders();
        if folders.is_empty() {
            return Task::none();
        }
        let known = self.local_tracks.iter().filter_map(|t| t.local_path.clone()).collect();
        Task::perform(blocking(move || crate::local::import(folders, true, known)), |imported| {
            Message::Done(Callback::new(move |app: &mut App| {
                let count = app.merge_local(imported.tracks);
                if count > 0 {
                    app.notify_toast(crate::i18n::text("new_files_from_your_folders_added_to_the_library", &[format!("{count}")]));
                }
                Task::none()
            }))
        })
    }

    fn merge_local(&mut self, tracks: Vec<Track>) -> usize {
        let mut known: std::collections::HashSet<_> = self.local_tracks.iter().map(|t| t.id).collect();
        let tracks: Vec<_> = tracks.into_iter().filter(|t| known.insert(t.id)).collect();
        let count = tracks.len();
        if count == 0 {
            return 0;
        }
        let mut combined = self.local_tracks.clone();
        combined.extend(tracks);
        crate::local::save_async(combined.clone());
        self.local_tracks = combined;
        self.local_changed();
        count
    }

    /// Rebuild the local albums and artists (cached like TIDAL ones so their
    /// pages open) and the Library's lists.
    pub(super) fn local_changed(&mut self) {
        self.local_search_keys = self.local_tracks.iter().map(|t| (t.id, crate::local::search_key(t))).collect();
        for a in &self.local_albums {
            self.albums.remove(&a.id);
        }
        let albums = crate::local::albums(&self.local_tracks);
        self.local_albums = albums.iter().map(|(a, _)| a.clone()).collect();
        for (mut album, mut tracks) in albums {
            self.apply_overrides_to_album(&mut album);
            self.apply_overrides_to_tracks(&mut tracks);
            self.albums.insert(album.id, Load::Ready((album, tracks)));
        }
        for artist in &self.local_artists {
            self.artists.remove(&artist.id);
        }
        let artists = crate::local::artists(&self.local_tracks, &self.local_albums);
        self.local_artists = artists.iter().map(|page| page.artist.clone()).collect();
        for page in artists {
            self.artists.insert(page.artist.id, Load::Ready(page));
        }
        // Nothing left to edit once the track has left the library.
        if self.local_editor.as_ref().is_some_and(|e| !self.local_tracks.iter().any(|t| t.id == e.id)) {
            self.local_editor = None;
        }
        self.apply_sorts();
        let searches: Vec<_> = self.search.iter().filter_map(|(q, r)| r.ready().map(|r| (q.clone(), r.clone()))).collect();
        for (q, r) in searches {
            let result = self.with_local_search(&q, r);
            self.search.insert(q, Load::Ready(result));
        }
    }

    pub fn remove_local_album(&mut self, album: u64) -> Task<Message> {
        if self.local_busy {
            return Task::none();
        }
        let remaining: Vec<_> = self.local_tracks.iter().filter(|t| t.album.as_ref().map(|a| a.id) != Some(album)).cloned().collect();
        crate::local::save_async(remaining.clone());
        self.local_tracks = remaining;
        self.local_changed();
        self.albums.remove(&album);
        self.expanded_album = None;
        self.notify_toast(crate::i18n::t("album_removed_from_library_files_kept"));
        if self.page == Page::Album(album.into()) {
            return self.set_library_cat("albums");
        }
        Task::none()
    }

    pub fn remove_local_track(&mut self, id: u64) {
        if self.local_busy {
            return;
        }
        let remaining: Vec<_> = self.local_tracks.iter().filter(|t| t.id != id).cloned().collect();
        crate::local::save_async(remaining.clone());
        self.local_tracks = remaining;
        self.local_changed();
        self.notify_toast(crate::i18n::t("removed_from_library_file_kept"));
    }

    // ------------------------------------------------------------ playlists

    pub fn user_id(&self) -> Option<u64> {
        self.settings.lock().user_id
    }

    pub(super) fn invalidate_yt_cache(&self, kind: &str, id: &str) {
        let (_, scope, _) = self.yt_cache_scope();
        crate::ytmusic::cache::invalidate(&scope, kind, id);
    }

    /// Look up a track inside the user's provider library so its fresh action tokens
    /// (`source_meta`) are available even when acting from the queue or search.
    pub fn track_in_provider_library(&self, track: &Track) -> Option<Track> {
        self.yt_tracks.ready().and_then(|list| list.iter().find(|t| t.id == track.id).cloned())
    }

    /// If `track`'s album is currently saved in the user's library, return that full `Album`
    /// (with `source_id`) so the UI can offer "Remove album from library".
    pub fn saved_album_for_track(&self, track: &Track) -> Option<Album> {
        let aid = track.album.as_ref().map(|a| a.id).filter(|&id| id != 0)?;
        if !self.fav_album_ids.contains(&aid) {
            return None;
        }
        self.yt_albums
            .ready()
            .and_then(|l| l.iter().find(|a| a.id == aid).cloned())
            .or_else(|| self.albums.get(&aid).and_then(Load::ready).map(|(a, _)| a.clone()))
            .or_else(|| self.fav_albums.ready().and_then(|l| l.iter().find(|a| a.id == aid).cloned()))
    }

    pub fn own_playlists(&self) -> Vec<Playlist> {
        let mut out: Vec<Playlist> = self.mixed_playlists.iter().map(|p| p.to_playlist()).collect();
        let uid = self.user_id();
        if let Some(l) = self.my_playlists.ready() {
            out.extend(l.iter().filter(|p| playlist_is_editable(p, uid)).cloned());
        }
        if let Some(l) = self.yt_playlists.ready() {
            out.extend(l.iter().filter(|p| p.editable).cloned());
        }
        out
    }

    pub fn is_own_playlist(&self, uuid: &str) -> bool {
        if crate::mixed_playlists::is_mixed_id(uuid) {
            return self.mixed_playlists.iter().any(|p| p.id == uuid);
        }
        let uid = self.user_id();
        let check = |p: &Playlist| p.uuid == uuid && playlist_is_editable(p, uid);
        self.my_playlists.ready().map(|l| l.iter().any(check)).unwrap_or(false)
            || self.yt_playlists.ready().map(|l| l.iter().any(check)).unwrap_or(false)
            || self.playlists.get(uuid).and_then(Load::ready).map(|(p, _)| playlist_is_editable(p, uid)).unwrap_or(false)
    }

    pub fn is_saved_playlist(&self, uuid: &str) -> bool {
        crate::mixed_playlists::is_mixed_id(uuid)
            || self.my_playlists.ready().map(|l| l.iter().any(|p| p.uuid == uuid)).unwrap_or(false)
            || self.yt_playlists.ready().map(|l| l.iter().any(|p| p.uuid == uuid)).unwrap_or(false)
    }

    fn persist_mixed_playlists(&mut self) {
        if let Err(e) = crate::mixed_playlists::save(&self.mixed_playlists) {
            log::warn!("could not save mixed playlists: {e:#}");
            self.notify_toast(crate::i18n::text("error", &[format!("{e:#}")]));
        }
    }

    pub(super) fn move_mixed_playlist_track(&mut self, uuid: &str, from: usize, to: usize) {
        if let Some(mp) = self.mixed_playlists.iter_mut().find(|p| p.id == uuid) {
            if from < mp.tracks.len() && to < mp.tracks.len() {
                let t = mp.tracks.remove(from);
                mp.tracks.insert(to, t);
                let pl = mp.to_playlist();
                let tracks = mp.tracks.clone();
                self.playlists.insert(uuid.to_string(), Load::Ready((pl, tracks)));
                self.persist_mixed_playlists();
            }
        }
    }

    pub fn sync_mixed_to_yt(&mut self, uuid: String) -> Task<Message> {
        let Some(mp) = self.mixed_playlists.iter().find(|p| p.id == uuid).cloned() else {
            return Task::none();
        };
        if !self.settings.lock().ytmusic_enabled || !self.settings.lock().ytmusic_signed_in {
            self.notify_toast(crate::i18n::t("ytmusic.sign_in_hint"));
            return Task::none();
        }
        let vids = mp.yt_video_ids();
        if vids.is_empty() {
            self.notify_toast(crate::i18n::t("playlist.sync_yt_none"));
            return Task::none();
        }
        let yt = self.ytmusic.clone();
        let yt_refresh = self.ytmusic.clone();
        let cover = mp.tracks.iter().find(|t| t.is_yt()).and_then(|t| t.cover(640));
        let yt_duration: u32 = mp.tracks.iter().filter(|t| t.is_yt()).map(|t| t.duration).sum();
        let old_pid = mp.yt_playlist_id.clone();
        let count = vids.len();
        let title_done = mp.title.clone();
        let desc_done = mp.description.clone();
        let mut mp_bg = mp;
        Task::perform(
            super::blocking(move || {
                let res = sync_mixed_playlist_yt_with(
                    &mut mp_bg,
                    &vids,
                    |pid, ids| crate::ytmusic::api::add_videos_to_playlist(&yt, pid, ids),
                    |title, desc, ids| crate::ytmusic::api::create_playlist(&yt, title, desc, ids),
                );
                (res, mp_bg.yt_playlist_id)
            }),
            move |(r, updated_pid)| {
                Message::Done(Callback::new(move |app: &mut App| match r {
                    Ok(outcome) => {
                        let pid = outcome.playlist_id;
                        if let Some(mp) = app.mixed_playlists.iter_mut().find(|p| p.id == uuid) {
                            mp.yt_playlist_id = Some(pid.clone());
                            app.persist_mixed_playlists();
                        }
                        if outcome.recreated {
                            if let Some(dead_pid) = old_pid.as_deref() {
                                let dead_key = canonical_yt_playlist_id(dead_pid);
                                if let Some(list) = app.yt_playlists.ready_mut() {
                                    list.retain(|p| canonical_yt_playlist_id(&p.uuid) != dead_key);
                                }
                                app.playlists.retain(|k, _| canonical_yt_playlist_id(k) != dead_key);
                            }
                        }
                        let raw_pid = pid.strip_prefix("yt:").unwrap_or(&pid);
                        let yt_uuid = if raw_pid.starts_with("VL") { format!("yt:{raw_pid}") } else { format!("yt:VL{raw_pid}") };
                        if outcome.created_new {
                            app.yt_just_created_playlists.insert(yt_uuid.clone());
                        }
                        let synced_pl = Playlist {
                            uuid: yt_uuid.clone(),
                            title: title_done,
                            description: desc_done,
                            image: cover,
                            square_image: None,
                            number_of_tracks: count as u32,
                            duration: yt_duration,
                            creator: crate::i18n::t("ytmusic.badge").to_string(),
                            creator_id: 0,
                            creator_source_id: None,
                            kind: "YTMUSIC_OWN".into(),
                            source: crate::tidal::Source::YtMusic,
                            editable: true,
                        };
                        merge_synced_yt_playlist_load(&mut app.yt_playlists, synced_pl.clone());
                        app.playlists.remove(&yt_uuid);
                        app.invalidate_yt_cache("playlist", &yt_uuid);
                        app.invalidate_yt_cache("library", "all");
                        app.notify_toast(if count == 1 {
                            crate::i18n::t("playlist.sync_yt_done_one").to_string()
                        } else {
                            crate::i18n::text("playlist.sync_yt_done", &[count.to_string()])
                        });
                        let fallback_pl = synced_pl;
                        Task::perform(super::blocking(move || crate::ytmusic::api::library_playlists(&yt_refresh)), move |res| {
                            Message::Done(Callback::new(move |app: &mut App| {
                                if let Ok(fetched) = res {
                                    let merged = merge_refreshed_yt_playlists(fetched, &fallback_pl);
                                    app.yt_playlists = Load::Ready(merged);
                                    if let (Some(tr), Some(al), Some(ar), Some(pl)) =
                                        (app.yt_tracks.ready(), app.yt_albums.ready(), app.yt_artists.ready(), app.yt_playlists.ready())
                                    {
                                        let snap = crate::ytmusic::api::LibrarySnapshot {
                                            tracks: tr.clone(),
                                            liked_ids: app.yt_like_ids.iter().copied().collect(),
                                            albums: al.clone(),
                                            artists: ar.clone(),
                                            sub_ids: app.yt_artist_ids.iter().copied().collect(),
                                            playlists: pl.clone(),
                                        };
                                        let (_, cur_scope, _) = app.yt_cache_scope();
                                        crate::ytmusic::cache::put(&cur_scope, "library", "all", &snap, true);
                                    }
                                }
                                Task::none()
                            }))
                        })
                    }
                    Err(e) => {
                        // If a 404 already proved the stored id is gone and recreate then failed
                        // transiently, persist the cleared id so the next Sync won't loop on 404.
                        // Other errors (auth, timeout, 400) leave `yt_playlist_id` untouched.
                        if old_pid.is_some() && updated_pid.is_none() {
                            if let Some(mp) = app.mixed_playlists.iter_mut().find(|p| p.id == uuid) {
                                mp.yt_playlist_id = None;
                                app.persist_mixed_playlists();
                            }
                        }
                        app.notify_toast(crate::i18n::text("playlist.sync_yt_failed", &[format!("{e:#}")]));
                        Task::none()
                    }
                }))
            },
        )
    }

    pub fn open_dialog(&mut self, dialog: Dialog) -> Task<Message> {
        let (title, desc) = match &dialog {
            Dialog::EditPlaylist { uuid } => self
                .playlists
                .get(uuid)
                .and_then(Load::ready)
                .map(|(p, _)| (p.title.clone(), p.description.clone()))
                .or_else(|| self.mixed_playlists.iter().find(|p| p.id == *uuid).map(|p| (p.title.clone(), p.description.clone())))
                .or_else(|| {
                    self.my_playlists
                        .ready()
                        .into_iter()
                        .chain(self.yt_playlists.ready())
                        .flatten()
                        .find(|p| p.uuid == *uuid)
                        .map(|p| (p.title.clone(), p.description.clone()))
                })
                .unwrap_or_default(),
            _ => (String::new(), String::new()),
        };
        self.dlg_title = title;
        self.dlg_desc = desc;
        let has_fields = matches!(
            dialog,
            Dialog::NewPlaylist { .. }
                | Dialog::EditPlaylist { .. }
                | Dialog::EditInfo { .. }
                | Dialog::MakeAlbum { .. }
                | Dialog::EditAlbum { .. }
                | Dialog::EditArtist { .. }
                | Dialog::NewEmptyAlbum { .. }
                | Dialog::PickTracksForAlbum { .. }
                | Dialog::MoveAlbumToArtist { .. }
        );
        self.dialog = Some(dialog);
        self.menu = None;
        if has_fields {
            return iced::widget::operation::focus(super::pages::DIALOG_TITLE_ID);
        }
        Task::none()
    }

    pub fn submit_dialog(&mut self) -> Task<Message> {
        let Some(dialog) = self.dialog.clone() else { return Task::none() };
        let title = self.dlg_title.trim().to_string();
        let desc = self.dlg_desc.trim().to_string();
        let task = match dialog {
            Dialog::NewPlaylist { add, target } => {
                if title.is_empty() {
                    self.notify_toast(crate::i18n::t("enter_a_playlist_name"));
                    return Task::none();
                }
                self.create_playlist(title, desc, add, target)
            }
            Dialog::EditPlaylist { uuid } => {
                if title.is_empty() {
                    self.notify_toast(crate::i18n::t("the_name_cannot_be_empty"));
                    return Task::none();
                }
                self.edit_playlist(uuid, title, desc)
            }
            Dialog::DeletePlaylist { uuid, .. } => self.delete_playlist(uuid),
            Dialog::EditInfo { base, .. } => self.submit_edit_info(base),
            Dialog::MakeAlbum { tracks } => {
                if self.make_album_title.trim().is_empty() {
                    self.notify_toast(crate::i18n::t("overlay.album_title_required"));
                    return Task::none();
                }
                self.submit_make_album(tracks)
            }
            Dialog::EditAlbum { base, is_virtual, .. } => {
                return self.submit_edit_album(base, is_virtual, false);
            }
            Dialog::EditArtist { old_name, artist_id } => {
                return self.submit_edit_artist(old_name, artist_id);
            }
            Dialog::ConfirmDeleteCustomArtist { name, .. } => self.confirm_delete_custom_artist(name),
            Dialog::NewEmptyAlbum { artist_name } => {
                return self.submit_new_empty_album(artist_name);
            }
            Dialog::PickTracksForAlbum { target } => {
                return self.submit_track_picker(target);
            }
            Dialog::MoveAlbumToArtist { album_id, album_title, old_artist, .. } => {
                return self.submit_move_album_to_artist(album_id, album_title, old_artist, false);
            }
            Dialog::SignOut => self.sign_out(),
            Dialog::ConfirmYtResetSignIn => self.reset_yt_sign_in(),
            Dialog::DeleteStats(range) => {
                let now = crate::history::unix_now();
                let off = crate::history::local_offset();
                match crate::history::delete_range(range) {
                    Ok((_, new_gen)) => {
                        self.recorder.clear_for_delete(range, now, off, new_gen);
                        self.history.retain(|e| !range.matches_ts(e.ts, now, off));
                        *self.replay_cache.borrow_mut() = None;
                        if range == crate::history::DeleteRange::Everything {
                            crate::recents::clear(&mut self.recents);
                        }
                        self.notify_toast(crate::i18n::t("replay.delete_done"));
                    }
                    Err(e) => self.notify_toast(crate::i18n::text("error", &[format!("{e:#}")])),
                }
                Task::none()
            }
            Dialog::ConfirmRemove(k) => match k {
                RemoveKind::PlaylistTrack { uuid, index, .. } => self.remove_playlist_track(uuid, index),
                RemoveKind::FavTrack(t) if self.fav_ids.contains(&t.id) => self.toggle_favorite(&t),
                RemoveKind::LibraryTrack(t) => self.set_library_track(&t, false),
                RemoveKind::FavAlbum(a) if self.fav_album_ids.contains(&a.id) => self.toggle_favorite_album(&a),
                RemoveKind::SavedAlbumFromTrack { album, .. } if self.fav_album_ids.contains(&album.id) => {
                    self.toggle_favorite_album(&album)
                }
                RemoveKind::Unfollow(artist) if self.fav_artist_ids.contains(&artist.id) => self.toggle_favorite_artist(&artist),
                RemoveKind::VirtualAlbum { album, delete_tracks, .. } => self.delete_virtual_album_ui(album, delete_tracks),
                _ => Task::none(),
            },
        };
        self.dialog = None;
        task
    }

    fn create_playlist(&mut self, title: String, desc: String, add: Vec<Track>, target: super::PlaylistTarget) -> Task<Message> {
        let target_source = match target {
            super::PlaylistTarget::Mixed => None,
            super::PlaylistTarget::Provider(src) => {
                let can_create = self.providers.capabilities_for(src, &self.settings.lock()).playlists_crud;
                let compatible = add.iter().all(|t| t.effective_source() == src);
                (can_create && compatible).then_some(src)
            }
        };
        let Some(src) = target_source else {
            let mp = crate::mixed_playlists::MixedPlaylist::new(title, desc, add);
            let pl = mp.to_playlist();
            let uuid = mp.id.clone();
            self.playlists.insert(uuid.clone(), Load::Ready((pl.clone(), mp.tracks.clone())));
            self.mixed_playlists.insert(0, mp);
            self.persist_mixed_playlists();
            self.notify_toast(crate::i18n::text("playlist_created", std::slice::from_ref(&pl.title)));
            return self.navigate(Page::Playlist(uuid));
        };
        let provider = self.providers.get(src);
        let tracks_for_page = add.clone();
        Task::perform(super::blocking(move || provider.create_playlist(&title, &desc, &add)), move |r| {
            Message::Done(Callback::new(move |app: &mut App| match r {
                Ok(pl) => {
                    if src == crate::tidal::Source::YtMusic {
                        match &mut app.yt_playlists {
                            Load::Ready(list) => list.insert(0, pl.clone()),
                            Load::Idle => app.yt_playlists = Load::Ready(vec![pl.clone()]),
                            _ => {}
                        }
                        app.yt_just_created_playlists.insert(pl.uuid.clone());
                        app.invalidate_yt_cache("library", "all");
                    } else if let Load::Ready(list) = &mut app.my_playlists {
                        list.insert(0, pl.clone());
                    }
                    if !tracks_for_page.is_empty() && src != crate::tidal::Source::YtMusic {
                        app.playlists.insert(pl.uuid.clone(), Load::Ready((pl.clone(), tracks_for_page)));
                    }
                    app.notify_toast(crate::i18n::text("playlist_created", std::slice::from_ref(&pl.title)));
                    app.navigate(Page::Playlist(pl.uuid))
                }
                Err(e) => {
                    app.notify_toast(crate::i18n::text("could_not_create_the_playlist", &[format!("{e:#}")]));
                    Task::none()
                }
            }))
        })
    }

    fn edit_playlist(&mut self, uuid: String, title: String, desc: String) -> Task<Message> {
        let Some(provider) = self.providers.for_playlist_uuid(&uuid) else {
            if let Some(mp) = self.mixed_playlists.iter_mut().find(|p| p.id == uuid) {
                mp.title = title;
                mp.description = desc;
                let pl = mp.to_playlist();
                let tracks = mp.tracks.clone();
                self.playlists.insert(uuid, Load::Ready((pl, tracks)));
                self.persist_mixed_playlists();
                self.notify_toast(crate::i18n::t("playlist_updated"));
            }
            return Task::none();
        };
        let (u, t2, d2) = (uuid.clone(), title.clone(), desc.clone());
        let src = provider.source();
        Task::perform(super::blocking(move || provider.edit_playlist(&u, &t2, &d2)), move |r| {
            Message::Done(Callback::new(move |app: &mut App| {
                match r {
                    Ok(()) => {
                        if let Some(Load::Ready((p, _))) = app.playlists.get_mut(&uuid) {
                            p.title = title.clone();
                            p.description = desc.clone();
                        }
                        for list in [app.my_playlists.ready_mut(), app.yt_playlists.ready_mut()].into_iter().flatten() {
                            if let Some(p) = list.iter_mut().find(|p| p.uuid == uuid) {
                                p.title = title.clone();
                                p.description = desc.clone();
                            }
                        }
                        if src == crate::tidal::Source::YtMusic {
                            app.invalidate_yt_cache("playlist", &uuid);
                            app.invalidate_yt_cache("library", "all");
                        }
                        app.notify_toast(crate::i18n::t("playlist_updated"));
                    }
                    Err(e) => app.notify_toast(crate::i18n::text("could_not_edit", &[format!("{e:#}")])),
                }
                Task::none()
            }))
        })
    }

    fn delete_playlist(&mut self, uuid: String) -> Task<Message> {
        let Some(provider) = self.providers.for_playlist_uuid(&uuid) else {
            self.mixed_playlists.retain(|p| p.id != uuid);
            self.playlists.remove(&uuid);
            self.persist_mixed_playlists();
            self.notify_toast(crate::i18n::t("playlist_deleted"));
            if self.page == Page::Playlist(uuid) {
                return self.navigate(Page::MyPlaylists);
            }
            return Task::none();
        };
        let u = uuid.clone();
        let src = provider.source();
        Task::perform(super::blocking(move || provider.delete_playlist(&u)), move |r| {
            Message::Done(Callback::new(move |app: &mut App| match r {
                Ok(()) => {
                    for list in [app.my_playlists.ready_mut(), app.yt_playlists.ready_mut()].into_iter().flatten() {
                        list.retain(|p| p.uuid != uuid);
                    }
                    app.playlists.remove(&uuid);
                    app.yt_just_created_playlists.remove(&uuid);
                    if src == crate::tidal::Source::YtMusic {
                        app.invalidate_yt_cache("playlist", &uuid);
                        app.invalidate_yt_cache("library", "all");
                    }
                    app.notify_toast(crate::i18n::t("playlist_deleted"));
                    if app.page == Page::Playlist(uuid.clone()) {
                        return app.navigate(Page::MyPlaylists);
                    }
                    Task::none()
                }
                Err(e) => {
                    app.notify_toast(crate::i18n::text("could_not_delete", &[format!("{e:#}")]));
                    Task::none()
                }
            }))
        })
    }

    pub fn add_tracks_to_playlist(&mut self, uuid: String, tracks: Vec<Track>) -> Task<Message> {
        self.menu = None;
        let Some(provider) = self.providers.for_playlist_uuid(&uuid) else {
            let n = tracks.len();
            if let Some(mp) = self.mixed_playlists.iter_mut().find(|p| p.id == uuid) {
                mp.tracks.extend(tracks);
                let name = mp.title.clone();
                let pl = mp.to_playlist();
                let list = mp.tracks.clone();
                self.playlists.insert(uuid, Load::Ready((pl, list)));
                self.persist_mixed_playlists();
                self.notify_toast(if n == 1 {
                    crate::i18n::text("added_to", std::slice::from_ref(&name))
                } else {
                    crate::i18n::text("tracks_added_to", &[format!("{n}"), name])
                });
            }
            return Task::none();
        };
        let src = provider.source();
        if tracks.iter().any(|track| track.effective_source() != src) {
            self.notify_toast(crate::i18n::text("local_files_cannot_be_added_to_playlists", &[provider.display_name().to_string()]));
            return Task::none();
        }
        let name = self
            .my_playlists
            .ready()
            .into_iter()
            .chain(self.yt_playlists.ready())
            .flatten()
            .find(|p| p.uuid == uuid)
            .map(|p| p.title.clone())
            .unwrap_or_else(|| crate::i18n::t("the_playlist").into());
        let u = uuid.clone();
        let tracks_send = tracks.clone();
        Task::perform(super::blocking(move || provider.add_tracks_to_playlist(&u, &tracks_send)), move |r| {
            Message::Done(Callback::new(move |app: &mut App| {
                let mut follow_up = Task::none();
                match r {
                    Ok(()) => {
                        for all in [app.my_playlists.ready_mut(), app.yt_playlists.ready_mut()].into_iter().flatten() {
                            if let Some(p) = all.iter_mut().find(|p| p.uuid == uuid) {
                                p.number_of_tracks += tracks.len() as u32;
                            }
                        }
                        if src == crate::tidal::Source::YtMusic {
                            // Always drop the cached YT playlist rows (not just when viewing it) so the
                            // next open fetches real server-assigned `setVideoId`s for every newly added row.
                            app.invalidate_yt_cache("playlist", &uuid);
                            app.playlists.remove(&uuid);
                            if app.page == Page::Playlist(uuid.clone()) {
                                follow_up = app.load_page_data();
                            }
                        } else if let Some(Load::Ready((p, list))) = app.playlists.get_mut(&uuid) {
                            list.extend(tracks.iter().cloned());
                            p.number_of_tracks = list.len() as u32;
                            p.duration = list.iter().map(|t| t.duration).sum();
                        }
                        let n = tracks.len();
                        app.notify_toast(if n == 1 {
                            crate::i18n::text("added_to", std::slice::from_ref(&name))
                        } else {
                            crate::i18n::text("tracks_added_to", &[format!("{n}"), name.to_string()])
                        });
                    }
                    Err(e) => app.notify_toast(crate::i18n::text("could_not_add", &[format!("{e:#}")])),
                }
                follow_up
            }))
        })
    }

    pub fn remove_playlist_track(&mut self, uuid: String, index: usize) -> Task<Message> {
        let Some(provider) = self.providers.for_playlist_uuid(&uuid) else {
            if let Some(mp) = self.mixed_playlists.iter_mut().find(|p| p.id == uuid) {
                if index < mp.tracks.len() {
                    mp.tracks.remove(index);
                    let pl = mp.to_playlist();
                    let list = mp.tracks.clone();
                    self.playlists.insert(uuid, Load::Ready((pl, list)));
                    self.persist_mixed_playlists();
                    self.notify_toast(crate::i18n::t("removed_from_playlist"));
                }
            }
            return Task::none();
        };
        // Capture the removed track (including its `playlist_item_id` / `setVideoId`) before mutating optimistically.
        let removed_track = if let Some(Load::Ready((p, list))) = self.playlists.get_mut(&uuid) {
            if index < list.len() {
                let t = list.remove(index);
                p.number_of_tracks = list.len() as u32;
                p.duration = list.iter().map(|tr| tr.duration).sum();
                Some(t)
            } else {
                None
            }
        } else {
            None
        };
        let u = uuid.clone();
        let src = provider.source();
        Task::perform(super::blocking(move || provider.remove_track_from_playlist(&u, index, removed_track.as_ref())), move |r| {
            Message::Done(Callback::new(move |app: &mut App| match r {
                Ok(()) => {
                    for all in [app.my_playlists.ready_mut(), app.yt_playlists.ready_mut()].into_iter().flatten() {
                        if let Some(p) = all.iter_mut().find(|p| p.uuid == uuid) {
                            p.number_of_tracks = p.number_of_tracks.saturating_sub(1);
                        }
                    }
                    if src == crate::tidal::Source::YtMusic {
                        app.invalidate_yt_cache("playlist", &uuid);
                    }
                    app.notify_toast(crate::i18n::t("removed_from_playlist"));
                    Task::none()
                }
                Err(e) => {
                    app.playlists.remove(&uuid);
                    app.notify_toast(crate::i18n::text("could_not_remove", &[format!("{e:#}")]));
                    app.load_page_data()
                }
            }))
        })
    }

    pub fn toggle_saved_playlist(&mut self, pl: Playlist) -> Task<Message> {
        let Some(provider) = self.providers.for_playlist_uuid(&pl.uuid) else {
            return Task::none();
        };
        if !provider.capabilities(&self.settings.lock()).save_playlist {
            return Task::none();
        }
        let save = !self.is_saved_playlist(&pl.uuid);
        let src = provider.source();
        let target_list = if src == crate::tidal::Source::YtMusic { &mut self.yt_playlists } else { &mut self.my_playlists };
        match target_list {
            Load::Ready(list) => {
                if save {
                    if !list.iter().any(|p| p.uuid == pl.uuid) {
                        list.insert(0, pl.clone());
                    }
                } else {
                    list.retain(|p| p.uuid != pl.uuid);
                }
            }
            Load::Idle if save && src == crate::tidal::Source::YtMusic => {
                *target_list = Load::Ready(vec![pl.clone()]);
            }
            _ => {}
        }
        let u = pl.uuid.clone();
        let pl_clone = pl.clone();
        Task::perform(super::blocking(move || provider.set_saved_playlist(&u, save)), move |r| {
            Message::Done(Callback::new(move |app: &mut App| {
                match r {
                    Ok(()) => {
                        if src == crate::tidal::Source::YtMusic {
                            app.invalidate_yt_cache("library", "all");
                        }
                        app.notify_toast(if save {
                            crate::i18n::t("saved_to_my_collection")
                        } else {
                            crate::i18n::t("removed_from_my_collection")
                        });
                    }
                    Err(e) => {
                        let rollback_list =
                            if src == crate::tidal::Source::YtMusic { &mut app.yt_playlists } else { &mut app.my_playlists };
                        if let Load::Ready(list) = rollback_list {
                            if save {
                                list.retain(|p| p.uuid != pl_clone.uuid);
                            } else if !list.iter().any(|p| p.uuid == pl_clone.uuid) {
                                list.insert(0, pl_clone.clone());
                            }
                        }
                        app.notify_toast(crate::i18n::text("error", &[format!("{e:#}")]));
                    }
                }
                Task::none()
            }))
        })
    }

    // -------------------------------------------------------------- replay

    fn replay_artist_pics(&mut self) -> Task<Message> {
        let stats = self.replay_stats();
        // Followed artists are known already: no request for them.
        let known: Vec<(u64, Option<String>)> = self
            .fav_artists
            .ready()
            .into_iter()
            .flatten()
            .filter(|a| stats.top_artists.iter().any(|r| r.id == a.id))
            .map(|a| (a.id, a.picture(320)))
            .collect();
        for (id, picture) in known {
            self.artist_pics.entry(id).or_insert(Load::Ready(picture));
        }
        let ids: Vec<u64> =
            stats.top_artists.iter().take(10).map(|r| r.id).filter(|id| *id != 0 && !self.artist_pics.contains_key(id)).collect();
        if ids.is_empty() || !self.signed_in {
            return Task::none();
        }
        for id in &ids {
            self.artist_pics.insert(*id, Load::Loading);
        }
        self.fetch(
            move |t| Ok(ids.iter().map(|&id| (id, t.artist_basic(id).ok().and_then(|a| a.picture(320)))).collect::<Vec<_>>()),
            |app, r: anyhow::Result<Vec<(u64, Option<String>)>>| {
                if let Ok(list) = r {
                    for (id, pic) in list {
                        app.artist_pics.insert(id, Load::Ready(pic));
                    }
                }
                Task::none()
            },
        )
    }

    /// Diagnostics: `ABYSS_DEMO=<page>` opens a page at start (screenshots).
    pub(super) fn demo_from_env(&mut self) -> Task<Message> {
        let Ok(name) = std::env::var("ABYSS_DEMO").or_else(|_| std::env::var("TIDE_DEMO")) else { return Task::none() };
        match name.as_str() {
            "settings" => self.navigate(Page::Settings),
            "tracks" => self.set_library_cat("tracks"),
            "albums" => self.set_library_cat("albums"),
            "replay" => self.navigate(Page::Replay),
            "np" | "nowplaying" => {
                let tracks = self.lib_tracks.clone();
                let t = self.play_tracks(tracks, 0);
                Task::batch([t, self.toggle_now_playing()])
            }
            "lyrics" => {
                let tracks = self.lib_tracks.clone();
                let t = self.play_tracks(tracks, 0);
                self.show_lyrics = true;
                t
            }
            _ => Task::none(),
        }
    }
}

// --------------------------------------------------------------- lyrics

impl App {
    pub(super) fn reset_lyric_follow(&mut self) {
        self.lyrics_follow = true;
        self.lyrics_sync_at = None;
        super::lyrics::reset_scroll();
    }

    pub fn wants_lyrics(&self) -> bool {
        if self.now_playing_open {
            self.np_tab == super::NpTab::Lyrics || self.now.as_ref().is_some_and(|n| n.track.local_path.is_some())
        } else {
            self.show_lyrics
        }
    }

    pub fn load_lyrics(&mut self, id: u64) -> Task<Message> {
        if matches!(self.lyrics.get(&id), Some(Load::Ready(_) | Load::Loading)) {
            return Task::none();
        }
        let epoch = self.lyrics_epoch;
        self.lyrics.insert(id, Load::Loading);
        self.lyrics_follow = true;
        let mut track = self.now.as_ref().map(|n| n.track.clone()).filter(|t| t.id == id);
        if let Some(t) = track.as_mut() {
            if t.duration == 0 {
                let real_dur = self.duration();
                if real_dur > 0.5 {
                    t.duration = real_dur.round() as u32;
                }
            }
        }
        self.fetch(
            move |t| {
                // Diagnostics: `ABYSS_TEST_LYRICS_DELAY_MS` slows the lookup (loading state).
                if let Some(ms) = std::env::var("ABYSS_TEST_LYRICS_DELAY_MS").ok().and_then(|v| v.parse().ok()) {
                    std::thread::sleep(Duration::from_millis(ms));
                }
                match track {
                    Some(track) => t.lyrics_any(&track),
                    None => t.lyrics(id),
                }
            },
            move |app, r| {
                if app.lyrics_epoch == epoch {
                    app.lyrics.insert(id, into_load(r));
                    app.lyrics_docs.remove(&id);
                }
                Task::none()
            },
        )
    }

    /// The lyrics of `id` as the GPU view lays them out (built once per load).
    pub fn lyrics_doc(&self, id: u64) -> Option<std::sync::Arc<super::lyrics::LyricsDoc>> {
        if let Some(doc) = self.lyrics_docs.get(&id) {
            return Some(doc.clone());
        }
        let l = self.lyrics.get(&id)?.ready()?;
        Some(std::sync::Arc::new(super::lyrics::LyricsDoc::new(id, l, self.settings.lock().lyrics_romanize)))
    }

    /// Cache the laid-out lyrics of the playing track (called from update).
    pub(super) fn cache_lyrics_doc(&mut self) {
        let Some(id) = self.now.as_ref().map(|n| n.track.id) else { return };
        if self.lyrics_docs.contains_key(&id) {
            return;
        }
        if let Some(doc) = self.lyrics_doc(id) {
            if self.lyrics_docs.len() > 8 {
                self.lyrics_docs.clear();
            }
            self.lyrics_docs.insert(id, doc);
        }
    }

    /// Fetch what the visible Now Playing tab needs for the playing track.
    pub fn load_np_data(&mut self) -> Task<Message> {
        let Some(id) = self.now.as_ref().map(|n| n.track.id) else { return Task::none() };
        if !self.now_playing_open {
            return Task::none();
        }
        if self.now.as_ref().is_some_and(|n| n.track.local_path.is_some()) {
            return self.load_lyrics(id);
        }
        match self.np_tab {
            super::NpTab::Lyrics => self.load_lyrics(id),
            super::NpTab::Queue => Task::none(),
            super::NpTab::Credits => self.load_credits(id),
            super::NpTab::Similar => {
                if let std::collections::hash_map::Entry::Vacant(e) = self.similar.entry(id) {
                    e.insert(Load::Loading);
                    return self.fetch(
                        move |t| t.track_radio(id),
                        move |app, r| {
                            app.similar.insert(id, into_load(r));
                            Task::none()
                        },
                    );
                }
                Task::none()
            }
        }
    }

    pub fn toggle_now_playing(&mut self) -> Task<Message> {
        self.now_playing_open = !self.now_playing_open;
        self.menu = None;
        let mode = self.set_fullscreen(self.now_playing_open);
        if self.now_playing_open {
            self.lyrics_follow = true;
            return Task::batch([mode, self.load_np_data()]);
        }
        // The page is built again on leaving full screen: put it back where it was.
        let back = iced::widget::operation::scroll_to(
            super::pages::PAGE_SCROLL,
            iced::widget::scrollable::AbsoluteOffset { x: 0.0, y: self.page_scroll },
        );
        if self.show_lyrics {
            if let Some(id) = self.now.as_ref().map(|n| n.track.id) {
                return Task::batch([mode, back, self.load_lyrics(id)]);
            }
        }
        Task::batch([mode, back])
    }

    pub fn toggle_lyrics(&mut self) -> Task<Message> {
        if self.now_playing_open {
            self.np_tab = super::NpTab::Lyrics;
            return self.load_np_data();
        }
        self.show_lyrics = !self.show_lyrics;
        if self.show_lyrics {
            self.show_queue = false;
            self.lyrics_follow = true;
            if let Some(id) = self.now.as_ref().map(|n| n.track.id) {
                return self.load_lyrics(id);
            }
        }
        Task::none()
    }
}

pub(super) fn apply_tidal_fav_ids(
    fav_ids: &mut std::collections::HashSet<u64>,
    yt_like_ids: &std::collections::HashSet<u64>,
    tidal_ids: impl IntoIterator<Item = u64>,
) {
    *fav_ids = tidal_ids.into_iter().collect();
    fav_ids.extend(yt_like_ids.iter().copied());
}

pub(super) fn clear_yt_likes_from(fav_ids: &mut std::collections::HashSet<u64>, yt_like_ids: &mut std::collections::HashSet<u64>) {
    for id in yt_like_ids.drain() {
        fav_ids.remove(&id);
    }
}

pub(super) fn apply_yt_likes_sync(
    fav_ids: &mut std::collections::HashSet<u64>,
    yt_like_ids: &mut std::collections::HashSet<u64>,
    new_yt_likes: std::collections::HashSet<u64>,
) {
    clear_yt_likes_from(fav_ids, yt_like_ids);
    *yt_like_ids = new_yt_likes;
    fav_ids.extend(yt_like_ids.iter().copied());
}

pub(super) fn apply_yt_like_toggle(
    fav_ids: &mut std::collections::HashSet<u64>,
    yt_like_ids: &mut std::collections::HashSet<u64>,
    id: u64,
    liked: bool,
) {
    if liked {
        fav_ids.insert(id);
        yt_like_ids.insert(id);
    } else {
        fav_ids.remove(&id);
        yt_like_ids.remove(&id);
    }
}

fn canonical_yt_playlist_id(uuid: &str) -> &str {
    let s = uuid.strip_prefix("yt:").unwrap_or(uuid);
    s.strip_prefix("VL").unwrap_or(s)
}

pub(super) fn merge_synced_yt_playlist_load(slot: &mut Load<Vec<Playlist>>, synced: Playlist) {
    match slot {
        Load::Ready(list) => {
            let key = canonical_yt_playlist_id(&synced.uuid).to_string();
            if let Some(existing) = list.iter_mut().find(|p| canonical_yt_playlist_id(&p.uuid) == key) {
                existing.title = synced.title;
                existing.description = synced.description;
                if synced.image.is_some() {
                    existing.image = synced.image;
                }
                existing.number_of_tracks = synced.number_of_tracks;
                existing.duration = synced.duration;
                existing.editable = true;
                existing.kind = "YTMUSIC_OWN".into();
            } else {
                list.insert(0, synced);
            }
        }
        Load::Idle | Load::Failed(_) => *slot = Load::Ready(vec![synced]),
        Load::Loading => {}
    }
}

pub(super) fn merge_refreshed_yt_playlists(mut fetched: Vec<Playlist>, fallback: &Playlist) -> Vec<Playlist> {
    let key = canonical_yt_playlist_id(&fallback.uuid);
    if let Some(found) = fetched.iter_mut().find(|p| canonical_yt_playlist_id(&p.uuid) == key) {
        found.editable = true;
        found.kind = "YTMUSIC_OWN".into();
        if found.image.is_none() {
            found.image = fallback.image.clone();
        }
        return fetched;
    }
    fetched.insert(0, fallback.clone());
    fetched
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SyncYtOutcome {
    pub playlist_id: String,
    pub recreated: bool,
    pub created_new: bool,
}

/// Sync a mixed playlist's YouTube Music tracks via injected `add` / `create` operations:
/// - If `mp.yt_playlist_id` is set, tries `add(&old_id, vids)`.
/// - If `add` fails with a not-found error (`is_not_found_error`, e.g. HTTP 404 after the
///   linked YT playlist was deleted), clears `mp.yt_playlist_id`, creates a fresh playlist
///   with `create`, stores the new id on `mp`, and returns `recreated: true`.
/// - Other errors (auth, timeout, network, HTTP 400) keep `mp.yt_playlist_id` intact.
pub(super) fn sync_mixed_playlist_yt_with<FAdd, FCreate>(
    mp: &mut crate::mixed_playlists::MixedPlaylist,
    vids: &[String],
    mut add: FAdd,
    mut create: FCreate,
) -> anyhow::Result<SyncYtOutcome>
where
    FAdd: FnMut(&str, &[String]) -> anyhow::Result<()>,
    FCreate: FnMut(&str, &str, &[String]) -> anyhow::Result<String>,
{
    if let Some(pid) = mp.yt_playlist_id.clone() {
        match add(&pid, vids) {
            Ok(()) => return Ok(SyncYtOutcome { playlist_id: pid, recreated: false, created_new: false }),
            Err(e) if crate::ytmusic::api::is_not_found_error(&format!("{e:#}")) => {
                log::info!("ytmusic: linked playlist {pid} no longer exists ({e:#}); clearing id and creating a fresh one");
                mp.yt_playlist_id = None;
                let new_pid = create(&mp.title, &mp.description, vids)?;
                mp.yt_playlist_id = Some(new_pid.clone());
                return Ok(SyncYtOutcome { playlist_id: new_pid, recreated: true, created_new: true });
            }
            Err(e) => return Err(e),
        }
    }
    let new_pid = create(&mp.title, &mp.description, vids)?;
    mp.yt_playlist_id = Some(new_pid.clone());
    Ok(SyncYtOutcome { playlist_id: new_pid, recreated: false, created_new: true })
}

/// Maximum background retries when opening a YouTube Music playlist that was just created.
pub(super) const YT_NEW_PLAYLIST_MAX_RETRIES: u8 = 3;
pub(super) const YT_NEW_PLAYLIST_RETRY_DELAY: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PlaylistLoadAction {
    Retry { next_attempt: u8, delay: Duration },
    Fail,
}

/// Pure retry policy for newly created YouTube Music playlist pages:
/// - Only retries when `just_created` is true and `attempt < YT_NEW_PLAYLIST_MAX_RETRIES`.
/// - Never retries authentication errors or playlists the user did not just create.
pub(super) fn yt_playlist_retry_decision(just_created: bool, attempt: u8, err_msg: &str) -> PlaylistLoadAction {
    if !just_created || attempt >= YT_NEW_PLAYLIST_MAX_RETRIES {
        return PlaylistLoadAction::Fail;
    }
    if crate::ytmusic::classify_error(err_msg) == crate::ytmusic::ErrorKind::AuthExpired {
        return PlaylistLoadAction::Fail;
    }
    PlaylistLoadAction::Retry { next_attempt: attempt + 1, delay: YT_NEW_PLAYLIST_RETRY_DELAY }
}

/// Pure helper computing the ordered source selector options for a set of artist members.
/// Returns empty when the artist belongs to at most one source bucket.
pub fn artist_source_options_for_members(members: &[Artist]) -> Vec<super::ArtistSourceFilter> {
    let mut has_tidal = false;
    let mut has_yt = false;
    let mut has_local = false;
    let mut has_abyss = false;
    for m in members {
        if crate::overlay::is_virtual_artist_id(m.id) {
            has_abyss = true;
        } else {
            match m.effective_source() {
                crate::tidal::Source::Tidal => has_tidal = true,
                crate::tidal::Source::YtMusic => has_yt = true,
                crate::tidal::Source::Local => has_local = true,
            }
        }
    }
    let mut buckets = Vec::new();
    if has_tidal {
        buckets.push(super::ArtistSourceFilter::Source(crate::tidal::Source::Tidal));
    }
    if has_yt {
        buckets.push(super::ArtistSourceFilter::Source(crate::tidal::Source::YtMusic));
    }
    if has_local {
        buckets.push(super::ArtistSourceFilter::Source(crate::tidal::Source::Local));
    }
    if has_abyss {
        buckets.push(super::ArtistSourceFilter::InAbyss);
    }
    if buckets.len() <= 1 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(buckets.len() + 1);
    out.push(super::ArtistSourceFilter::All);
    out.extend(buckets);
    out
}

fn merge_shaped_artist_pages(ready: &[&ArtistPage], yt_shapes: &crate::identity::Shapes) -> Option<ArtistPage> {
    if ready.is_empty() {
        return None;
    }
    if ready.len() == 1 {
        return Some(ready[0].clone());
    }
    let shaped: Vec<ArtistPage> = ready
        .iter()
        .map(|p| {
            let mut p = (*p).clone();
            for list in [&mut p.albums, &mut p.singles, &mut p.appears_on] {
                *list = std::mem::take(list).into_iter().map(|a| crate::identity::with_shape(a, yt_shapes)).collect();
            }
            p
        })
        .collect();
    let refs: Vec<&ArtistPage> = shaped.iter().collect();
    crate::identity::merge_pages(&refs)
}

#[cfg(test)]
mod index_tests {
    use super::{
        apply_tidal_fav_ids, apply_yt_like_toggle, apply_yt_likes_sync, clear_yt_likes_from, library_indices, merge_refreshed_yt_playlists,
        merge_synced_yt_playlist_load, sync_mixed_playlist_yt_with, yt_playlist_retry_decision, Load, Playlist, PlaylistLoadAction,
        SyncYtOutcome, YT_NEW_PLAYLIST_MAX_RETRIES, YT_NEW_PLAYLIST_RETRY_DELAY,
    };
    use std::collections::HashSet;

    #[test]
    fn filtered_indices_keep_collection_order_and_original_positions() {
        let titles = ["Alpha", "Beta", "Amber", "Alpha"];
        assert_eq!(library_indices(&titles, "A", |title, q| title.starts_with(q)), [0, 2, 3]);
        assert_eq!(library_indices(&titles, "", |_, _| panic!("empty query should match all")), [0, 1, 2, 3]);
    }

    #[test]
    fn yt_likes_survive_tidal_reload_resync_and_clear_cleanly() {
        let tidal_a = 100u64;
        let tidal_b = 200u64;
        let yt_liked = crate::tidal::yt_hash_id("liked_vid");
        let yt_liked2 = crate::tidal::yt_hash_id("liked_vid_2");
        let yt_album_only = crate::tidal::yt_hash_id("album_only_vid");

        let mut fav_ids = HashSet::new();
        let mut yt_like_ids = HashSet::new();

        // 1) YT sync finishes before TIDAL reload.
        apply_yt_likes_sync(&mut fav_ids, &mut yt_like_ids, [yt_liked].into_iter().collect());
        assert!(fav_ids.contains(&yt_liked));
        assert!(!fav_ids.contains(&yt_album_only));

        // 2) TIDAL reload arrives afterwards: YT likes must survive.
        apply_tidal_fav_ids(&mut fav_ids, &yt_like_ids, [tidal_a]);
        assert!(fav_ids.contains(&tidal_a));
        assert!(fav_ids.contains(&yt_liked));

        // 3) User likes a second YT track and unlikes the first.
        apply_yt_like_toggle(&mut fav_ids, &mut yt_like_ids, yt_liked2, true);
        apply_yt_like_toggle(&mut fav_ids, &mut yt_like_ids, yt_liked, false);
        assert!(!fav_ids.contains(&yt_liked));
        assert!(fav_ids.contains(&yt_liked2));

        // 4) Another TIDAL reload keeps yt_liked2 and updates TIDAL ids.
        apply_tidal_fav_ids(&mut fav_ids, &yt_like_ids, [tidal_a, tidal_b]);
        assert!(fav_ids.contains(&tidal_a) && fav_ids.contains(&tidal_b));
        assert!(fav_ids.contains(&yt_liked2));
        assert!(!fav_ids.contains(&yt_liked));

        // 5) YT resync replaces YT likes with fresh VLLM set while keeping TIDAL favs.
        apply_yt_likes_sync(&mut fav_ids, &mut yt_like_ids, [yt_liked].into_iter().collect());
        assert!(fav_ids.contains(&tidal_a) && fav_ids.contains(&tidal_b));
        assert!(fav_ids.contains(&yt_liked));
        assert!(!fav_ids.contains(&yt_liked2));

        // 6) Sign-out / disable / clear data drops only YT likes, never TIDAL favs.
        clear_yt_likes_from(&mut fav_ids, &mut yt_like_ids);
        assert!(yt_like_ids.is_empty());
        assert!(!fav_ids.contains(&yt_liked));
        assert!(fav_ids.contains(&tidal_a) && fav_ids.contains(&tidal_b));
    }

    #[test]
    fn yt_albums_and_artists_survive_tidal_reload_resync_and_clear_cleanly() {
        let tidal_album = 10u64;
        let yt_album_saved = crate::tidal::yt_hash_id("MPREb_mA4HnP97N02");
        let yt_album_new = crate::tidal::yt_hash_id("MPREb_K8qWMWVqXGi");

        let mut fav_album_ids = HashSet::new();
        let mut yt_album_ids = HashSet::new();

        // YT library sync loads already-saved album.
        apply_yt_likes_sync(&mut fav_album_ids, &mut yt_album_ids, [yt_album_saved].into_iter().collect());
        assert!(fav_album_ids.contains(&yt_album_saved));
        assert!(!fav_album_ids.contains(&yt_album_new));

        // TIDAL favorite_albums reload arrives later and must preserve YT saved albums.
        apply_tidal_fav_ids(&mut fav_album_ids, &yt_album_ids, [tidal_album]);
        assert!(fav_album_ids.contains(&tidal_album));
        assert!(fav_album_ids.contains(&yt_album_saved));

        // User saves a new YT album from search, then removes the old one.
        apply_yt_like_toggle(&mut fav_album_ids, &mut yt_album_ids, yt_album_new, true);
        apply_yt_like_toggle(&mut fav_album_ids, &mut yt_album_ids, yt_album_saved, false);
        assert!(fav_album_ids.contains(&yt_album_new));
        assert!(!fav_album_ids.contains(&yt_album_saved));

        // Another TIDAL reload preserves the toggled YT album state.
        apply_tidal_fav_ids(&mut fav_album_ids, &yt_album_ids, [tidal_album]);
        assert!(fav_album_ids.contains(&yt_album_new));
        assert!(!fav_album_ids.contains(&yt_album_saved));

        // Sign-out / disable / clear-data removes YT albums without touching TIDAL albums.
        clear_yt_likes_from(&mut fav_album_ids, &mut yt_album_ids);
        assert!(yt_album_ids.is_empty());
        assert!(!fav_album_ids.contains(&yt_album_new));
        assert!(fav_album_ids.contains(&tidal_album));

        // Same invariants hold for YT followed artists.
        let tidal_artist = 42u64;
        let yt_artist = crate::tidal::yt_hash_id("UCrnwh2L8Umgyn1wBQS_ig1Q");
        let mut fav_artist_ids = HashSet::new();
        let mut yt_artist_ids = HashSet::new();

        apply_yt_like_toggle(&mut fav_artist_ids, &mut yt_artist_ids, yt_artist, true);
        apply_tidal_fav_ids(&mut fav_artist_ids, &yt_artist_ids, [tidal_artist]);
        assert!(fav_artist_ids.contains(&tidal_artist));
        assert!(fav_artist_ids.contains(&yt_artist));

        clear_yt_likes_from(&mut fav_artist_ids, &mut yt_artist_ids);
        assert!(yt_artist_ids.is_empty());
        assert!(!fav_artist_ids.contains(&yt_artist));
        assert!(fav_artist_ids.contains(&tidal_artist));
    }

    fn yt_playlist_fixture(uuid: &str, title: &str, editable: bool) -> Playlist {
        Playlist {
            uuid: uuid.to_string(),
            title: title.to_string(),
            description: String::new(),
            image: None,
            square_image: None,
            number_of_tracks: 1,
            duration: 180,
            creator: "YT Music".into(),
            creator_id: 0,
            creator_source_id: None,
            kind: if editable { "YTMUSIC_OWN".into() } else { "YTMUSIC".into() },
            source: crate::tidal::Source::YtMusic,
            editable,
        }
    }

    #[test]
    fn synced_yt_playlist_appears_immediately_and_deduplicates_on_refresh() {
        let mut slot = Load::Ready(vec![yt_playlist_fixture("yt:VLPLold", "Old List", true)]);
        let synced = yt_playlist_fixture("yt:VLPLsynced123", "Mixed Synced", true);

        // Immediate optimistic insert puts the newly synced playlist at the front and editable.
        merge_synced_yt_playlist_load(&mut slot, synced.clone());
        let list = slot.ready().unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].uuid, "yt:VLPLsynced123");
        assert!(list[0].editable);

        // Re-syncing updates in place without duplicating.
        let mut updated = synced.clone();
        updated.number_of_tracks = 3;
        merge_synced_yt_playlist_load(&mut slot, updated);
        let list = slot.ready().unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].number_of_tracks, 3);

        // If YT Music's library_playlists lags behind right after creation, the synced playlist is preserved.
        let lagged = merge_refreshed_yt_playlists(vec![yt_playlist_fixture("yt:VLPLold", "Old List", true)], &synced);
        assert_eq!(lagged.len(), 2);
        assert_eq!(lagged[0].uuid, "yt:VLPLsynced123");
        assert!(lagged[0].editable);

        // Once YT Music returns the new playlist (even without `VL` prefix), it is deduplicated and editable.
        let fresh = merge_refreshed_yt_playlists(
            vec![yt_playlist_fixture("yt:PLsynced123", "Mixed Synced", false), yt_playlist_fixture("yt:VLPLold", "Old List", true)],
            &synced,
        );
        assert_eq!(fresh.len(), 2);
        assert!(fresh[0].editable);
    }

    #[test]
    fn sync_mixed_recovers_from_404_and_preserves_id_on_other_errors() {
        let vids = vec!["vid_abc".to_string()];

        // 1) Deleted linked playlist (HTTP 404) -> clears dead id, creates fresh playlist, stores new id.
        let mut mp = crate::mixed_playlists::MixedPlaylist::new("Road Trip".into(), "Desc".into(), vec![]);
        mp.yt_playlist_id = Some("PL_DELETED_1".into());
        let mut add_calls = Vec::new();
        let mut create_calls = Vec::new();
        let out = sync_mixed_playlist_yt_with(
            &mut mp,
            &vids,
            |pid, _| {
                add_calls.push(pid.to_string());
                Err(anyhow::anyhow!("INNERTUBE_HTTP_ERROR: HTTP 404"))
            },
            |title, desc, ids| {
                create_calls.push((title.to_string(), desc.to_string(), ids.to_vec()));
                Ok("PL_FRESH_2".into())
            },
        )
        .expect("404 should recover by recreating");
        assert_eq!(add_calls, vec!["PL_DELETED_1"]);
        assert_eq!(create_calls, vec![("Road Trip".into(), "Desc".into(), vids.clone())]);
        assert_eq!(out, SyncYtOutcome { playlist_id: "PL_FRESH_2".into(), recreated: true, created_new: true });
        assert_eq!(mp.yt_playlist_id.as_deref(), Some("PL_FRESH_2"));

        // 2) Timeout / network / auth / 400 errors must NOT clear the stored id or call create.
        for err_msg in [
            "WebView2 bridge timed out",
            "INNERTUBE_NETWORK: TypeError: Failed to fetch",
            "AUTH_REQUIRED: missing SAPISID",
            "INNERTUBE_HTTP_ERROR: HTTP 401",
            "INNERTUBE_HTTP_ERROR: HTTP 400",
        ] {
            let mut mp_keep = crate::mixed_playlists::MixedPlaylist::new("Keep".into(), String::new(), vec![]);
            mp_keep.yt_playlist_id = Some("PL_LIVE_99".into());
            let mut created = false;
            let res = sync_mixed_playlist_yt_with(
                &mut mp_keep,
                &vids,
                |_, _| Err(anyhow::anyhow!("{err_msg}")),
                |_, _, _| {
                    created = true;
                    Ok("PL_SHOULD_NOT_CREATE".into())
                },
            );
            assert!(res.is_err(), "error {err_msg} must propagate");
            assert!(!created, "error {err_msg} must not recreate the playlist");
            assert_eq!(mp_keep.yt_playlist_id.as_deref(), Some("PL_LIVE_99"), "error {err_msg} must preserve stored id");
        }

        // 3) If 404 proves the id is dead and recreate then fails transiently, the dead id stays cleared.
        let mut mp_half = crate::mixed_playlists::MixedPlaylist::new("Half".into(), String::new(), vec![]);
        mp_half.yt_playlist_id = Some("PL_GONE".into());
        let res = sync_mixed_playlist_yt_with(
            &mut mp_half,
            &vids,
            |_, _| Err(anyhow::anyhow!("INNERTUBE_HTTP_ERROR: HTTP 404")),
            |_, _, _| Err(anyhow::anyhow!("WebView2 bridge timed out")),
        );
        assert!(res.is_err());
        assert_eq!(mp_half.yt_playlist_id, None, "dead id stays cleared so next sync creates directly");
    }

    #[test]
    fn just_created_yt_playlist_retries_bounded_times_and_normal_playlists_do_not() {
        let parse_err = "Could not parse YouTube Music playlist VLPLnew123";

        // Just-created playlist retries attempts 0 -> 1 -> 2 -> 3 with fixed 1 s delay, then fails.
        for attempt in 0..YT_NEW_PLAYLIST_MAX_RETRIES {
            assert_eq!(
                yt_playlist_retry_decision(true, attempt, parse_err),
                PlaylistLoadAction::Retry { next_attempt: attempt + 1, delay: YT_NEW_PLAYLIST_RETRY_DELAY }
            );
        }
        assert_eq!(yt_playlist_retry_decision(true, YT_NEW_PLAYLIST_MAX_RETRIES, parse_err), PlaylistLoadAction::Fail);
        assert_eq!(yt_playlist_retry_decision(true, YT_NEW_PLAYLIST_MAX_RETRIES + 1, parse_err), PlaylistLoadAction::Fail);

        // Auth errors never retry even for just-created playlists.
        assert_eq!(yt_playlist_retry_decision(true, 0, "AUTH_REQUIRED: missing SAPISID"), PlaylistLoadAction::Fail);
        assert_eq!(yt_playlist_retry_decision(true, 0, "INNERTUBE_HTTP_ERROR: HTTP 401"), PlaylistLoadAction::Fail);

        // Playlists the user did NOT just create never retry.
        assert_eq!(yt_playlist_retry_decision(false, 0, parse_err), PlaylistLoadAction::Fail);
        assert_eq!(yt_playlist_retry_decision(false, 0, "INNERTUBE_HTTP_ERROR: HTTP 404"), PlaylistLoadAction::Fail);
    }

    #[test]
    fn a_queue_position_follows_its_track_when_a_source_is_removed() {
        use super::index_after_removal;
        // TIDAL, YT (playing), TIDAL, local: the YT track moves from 1 to 0.
        let keep = [false, true, false, true];
        assert_eq!(index_after_removal(&keep, 1), 0);
        assert_eq!(index_after_removal(&keep, 3), 1);
        assert_eq!(index_after_removal(&[true, true], 1), 1);
    }

    #[test]
    fn playlist_is_editable_checks_true_ownership_for_all_playlist_kinds() {
        use super::playlist_is_editable;
        use crate::tidal::Source;
        let me = Some(42u64);
        let tidal_own = Playlist {
            uuid: "t-own".into(),
            creator_id: 42,
            kind: "USER".into(),
            source: Source::Tidal,
            editable: true,
            ..Default::default()
        };
        let tidal_other_user = Playlist {
            uuid: "t-other".into(),
            creator_id: 99,
            kind: "USER".into(),
            source: Source::Tidal,
            editable: false,
            ..Default::default()
        };
        let tidal_saved_other = Playlist {
            uuid: "t-saved".into(),
            creator_id: 99,
            kind: "USER".into(),
            source: Source::Tidal,
            editable: false,
            ..Default::default()
        };
        let tidal_editorial = Playlist {
            uuid: "t-ed".into(),
            creator_id: 0,
            kind: "EDITORIAL".into(),
            source: Source::Tidal,
            editable: false,
            ..Default::default()
        };
        assert!(playlist_is_editable(&tidal_own, me));
        assert!(!playlist_is_editable(&tidal_own, None), "signed-out user owns no TIDAL playlists");
        assert!(!playlist_is_editable(&tidal_other_user, me));
        assert!(!playlist_is_editable(&tidal_saved_other, me));
        assert!(!playlist_is_editable(&tidal_editorial, me));

        let yt_own = yt_playlist_fixture("yt:VLPL1", "Mine", true);
        let yt_saved_other = yt_playlist_fixture("yt:VLPL2", "Friend's", false);
        assert!(playlist_is_editable(&yt_own, me));
        assert!(!playlist_is_editable(&yt_saved_other, me));
    }

    #[test]
    fn artist_source_options_hides_single_source_and_orders_multi_source() {
        use crate::tidal::{Artist, Source};
        let tidal = Artist { id: 1, name: "Mili".into(), picture: None, source: Source::Tidal, source_id: None };
        let yt = Artist { id: 2, name: "Mili".into(), picture: None, source: Source::YtMusic, source_id: Some("UC123".into()) };
        let custom = Artist {
            id: crate::overlay::virtual_artist_id("mili"),
            name: "Mili".into(),
            picture: None,
            source: Source::Tidal,
            source_id: None,
        };
        assert!(super::artist_source_options_for_members(std::slice::from_ref(&tidal)).is_empty());
        assert!(super::artist_source_options_for_members(&[tidal.clone(), Artist { id: 3, ..tidal.clone() }]).is_empty());
        assert_eq!(
            super::artist_source_options_for_members(&[yt.clone(), custom.clone(), tidal.clone()]),
            vec![
                super::super::ArtistSourceFilter::All,
                super::super::ArtistSourceFilter::Source(Source::Tidal),
                super::super::ArtistSourceFilter::Source(Source::YtMusic),
                super::super::ArtistSourceFilter::InAbyss,
            ]
        );
    }
}
