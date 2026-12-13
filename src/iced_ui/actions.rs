//! What every interface message does (the rest of `App::update`).

use std::time::Instant;

use iced::Task;

use super::{App, Drag, Message, NpTab};
use crate::shared::{Load, Page};

impl App {
    pub(super) fn update_more(&mut self, message: Message) -> Task<Message> {
        match message {
            // ------------------------------------------------ navigation
            Message::Navigate(page) => self.navigate(page),
            Message::Back => self.go_back(),
            Message::Forward => self.go_forward(),
            Message::OpenItem(item) => {
                self.menu = None;
                self.search_open = false;
                self.open_item(&item)
            }
            Message::PlayItem(item) => {
                self.menu = None;
                self.search_open = false;
                self.play_item(&item)
            }
            Message::LibraryCat(section) => self.set_library_cat(section),
            Message::LibraryBarSized(height) => {
                self.lib_bar_h = height;
                Task::none()
            }
            Message::InlineAlbumSized(id, height) => {
                if self.expanded_album == Some(id) || self.album_folding.is_some_and(|(f, _)| f == id) {
                    self.expanded_album_height = height;
                }
                Task::none()
            }
            Message::RetryPage => self.retry_page(),
            Message::RetryInlineAlbum(album) => self.retry_inline_album(&album),
            Message::LibGrid(section, grid) => {
                self.set_lib_grid(section, grid);
                Task::none()
            }
            Message::Filter(text) => {
                if let Some(sec) = super::library::lib_section(&self.page) {
                    self.lib_queries.insert(sec, text.clone());
                }
                self.filter = text;
                if super::library::lib_section(&self.page).is_some() {
                    self.refresh_lib_shown();
                }
                // The matches are a new list: show it from its start.
                self.page_scroll = 0.0;
                iced::widget::operation::scroll_to(super::pages::PAGE_SCROLL, iced::widget::scrollable::AbsoluteOffset { x: 0.0, y: 0.0 })
            }
            Message::SearchInput(text) => self.search_typed(text),
            Message::SearchSubmit => {
                let q = self.search_query.clone();
                self.search_all(q)
            }
            Message::SearchClose => {
                self.search_open = false;
                Task::none()
            }
            Message::SearchRecent(q) => {
                self.search_query = q.clone();
                self.search_all(q)
            }
            Message::PageScrolled(y, h) => {
                self.page_scroll = y;
                self.page_view_h = h;
                Task::none()
            }
            Message::ToggleAlbumInline(album) => self.toggle_album_inline(&album),

            // ------------------------------------------------ playback
            Message::TogglePlay => self.toggle_play(),
            Message::Next => self.next(),
            Message::Prev => self.prev(),
            Message::SeekBy(d) => {
                if self.now.is_none() {
                    return Task::none();
                }
                let p = (self.snap.position + d).clamp(0.0, self.duration().max(0.0));
                self.seek(p)
            }
            Message::ProgressDrag(frac) => {
                if self.now.is_none() {
                    return Task::none();
                }
                if self.drag != Some(Drag::Progress) {
                    self.drag = Some(Drag::Progress);
                    self.step_spin();
                }
                self.drag_value = frac;
                self.snap.position = frac as f64 * self.duration();
                Task::none()
            }
            Message::ProgressRelease => {
                if self.drag != Some(Drag::Progress) {
                    return Task::none();
                }
                self.drag = None;
                let secs = self.drag_value as f64 * self.duration();
                let t = self.seek(secs);
                self.step_spin();
                t
            }
            Message::VolumeDrag(v) => {
                self.drag = Some(Drag::Volume);
                self.volume_tip = Some(std::time::Instant::now());
                self.set_volume(v);
                Task::none()
            }
            Message::VolumeRelease => {
                self.drag = None;
                self.volume_tip = Some(std::time::Instant::now());
                self.save_settings();
                Task::none()
            }
            Message::VolumeStep(d) => {
                let base = if self.muted { 0.0 } else { self.volume };
                let pct = ((base * 100.0).round() + (d * 100.0).round()).clamp(0.0, 100.0);
                self.set_volume(pct / 100.0);
                self.volume_tip = Some(std::time::Instant::now());
                self.save_settings();
                Task::none()
            }
            Message::ToggleMute => {
                self.toggle_mute();
                Task::none()
            }
            Message::ToggleShuffle => self.toggle_shuffle(),
            Message::CycleRepeat => {
                self.cycle_repeat();
                Task::none()
            }
            Message::PlayTracks(tracks, start) => {
                self.menu = None;
                self.search_open = false;
                self.play_tracks(tracks.as_ref().clone(), start)
            }
            Message::PlayFromSource(track) => {
                self.menu = None;
                self.search_open = false;
                if self.artist_links.set_preferred_track(&track, &self.artist_classes) {
                    self.artist_links.save();
                    self.rebuild_library();
                }
                self.play_tracks(vec![track], 0)
            }
            Message::PlayFrom(source, start) => {
                let tracks = self.source_tracks(&source);
                self.play_tracks(tracks, start)
            }
            Message::PlayAll(source) => {
                let tracks = self.source_tracks(&source);
                // Play means in order, as in GPUI; Shuffle is the button beside it.
                self.shuffle = false;
                self.play_tracks(tracks, 0)
            }
            Message::ShuffleAll(source) => {
                let tracks = self.source_tracks(&source);
                self.play_shuffled(tracks)
            }
            Message::Row(msg) => self.row_update(msg),
            Message::PlayShuffled(tracks) => {
                self.menu = None;
                self.play_shuffled(tracks.as_ref().clone())
            }
            Message::PlayQueued(uid) => {
                self.menu = None;
                match self.queue.iter().position(|q| q.uid == uid) {
                    Some(i) if self.now.as_ref().is_none_or(|n| n.index != i) => self.play_index(i, 0.0, false),
                    _ => Task::none(),
                }
            }
            Message::RemoveQueued(uid) => {
                self.menu = None;
                if let Some(i) = self.queue.iter().position(|q| q.uid == uid) {
                    self.remove_from_queue(i);
                }
                Task::none()
            }
            Message::AddToQueue(track, next) => {
                self.menu = None;
                self.add_to_queue(track, next)
            }
            Message::StartRadio(track) => {
                self.menu = None;
                self.start_radio(&track)
            }
            Message::ClearQueue => {
                self.menu = None;
                self.clear_queue();
                Task::none()
            }

            // ------------------------------------------------ panels
            Message::ToggleNowPlaying => self.toggle_now_playing(),
            Message::NpTab(tab) => {
                self.np_tab = tab;
                if tab == NpTab::Lyrics {
                    self.lyrics_follow = true;
                }
                self.load_np_data()
            }
            Message::ToggleLyrics => self.toggle_lyrics(),
            Message::ToggleQueue => {
                if self.now_playing_open {
                    self.np_tab = NpTab::Queue;
                    return self.load_np_data();
                }
                self.show_queue = !self.show_queue;
                if self.show_queue {
                    self.show_lyrics = false;
                }
                Task::none()
            }
            Message::CloseSidePanel => {
                self.show_queue = false;
                self.show_lyrics = false;
                Task::none()
            }
            Message::WideSidePanel => {
                let mut s = self.settings.lock();
                s.side_panel_width = None;
                s.wide_side_panel = !s.wide_side_panel;
                s.save();
                Task::none()
            }
            Message::LyricsManual => {
                self.lyrics_follow = false;
                self.lyrics_sync_at = None;
                Task::none()
            }
            Message::LyricsSync => {
                if self.lyrics_sync_at.is_none() {
                    self.lyrics_follow = true;
                    self.lyrics_sync_at = Some(Instant::now());
                }
                Task::none()
            }
            Message::LyricLine(at) => {
                self.lyrics_follow = true;
                self.seek(at)
            }
            Message::RetryLyrics => {
                if let Some(track) = self.now.as_ref().map(|n| n.track.clone()) {
                    crate::tidal::lyrics::forget_missing(&track);
                    self.lyrics.remove(&track.id);
                    self.lyrics_docs.remove(&track.id);
                    return self.load_lyrics(track.id);
                }
                Task::none()
            }
            Message::CoverDoubleClick => {
                let Some(track) = self.now.as_ref().map(|n| n.track.clone()) else { return Task::none() };
                if track.local_path.is_some() {
                    return Task::none();
                }
                self.heart_burst = Some(Instant::now());
                if !self.fav_ids.contains(&track.id) {
                    return self.toggle_favorite(&track);
                }
                Task::none()
            }
            Message::OpenCover(url) => {
                if !url.is_empty() {
                    self.cover_view = Some(url);
                }
                Task::none()
            }
            Message::CloseCover => {
                self.cover_view = None;
                Task::none()
            }
            Message::OpenInfo(target) => self.open_info(target),
            Message::AlbumToPlaylist(id, uuid) => self.add_album_to_playlist(id, uuid),
            Message::PlaylistToPlaylist(pl, target) => self.add_playlist_to_playlist(pl, target),
            Message::QueueAlbum(id, next) => self.queue_album(id, next),
            Message::QueuePlaylist(pl, next) => self.queue_playlist(pl, next),
            Message::ShufflePlaylist(pl) => self.shuffle_playlist(pl),
            Message::QueueTracks(tracks, next) => self.queue_tracks(tracks, next),
            Message::CloseInfo => {
                self.info_panel = None;
                Task::none()
            }

            // ------------------------------------------------ collection
            Message::ToggleFavorite(track) => {
                self.menu = None;
                self.toggle_favorite(&track)
            }
            Message::ToggleLibraryTrack(track, in_library) => {
                self.menu = None;
                self.set_library_track(&track, in_library)
            }
            Message::ToggleSavedTrack(track, save) => {
                self.menu = None;
                self.toggle_saved_track(&track, save)
            }
            Message::OpenEditInfo(track) => {
                self.menu = None;
                self.open_edit_info(&track)
            }
            Message::EditInfoField(field, value) => {
                match field {
                    0 => self.edit_draft.title = value,
                    1 => self.edit_draft.artist = value,
                    2 => self.edit_draft.album = value,
                    3 => self.edit_draft.album_artist = value,
                    4 => self.edit_draft.track_number = value,
                    5 => self.edit_draft.disc_number = value,
                    6 => self.edit_draft.year = value,
                    7 => self.edit_draft.cover = value,
                    _ => {}
                }
                Task::none()
            }
            Message::EditInfoClean => {
                self.edit_clean_preview = Some(crate::overlay::clean_title(&self.edit_draft.title, &self.edit_draft.artist));
                Task::none()
            }
            Message::EditInfoApplyClean => {
                if let Some(clean) = self.edit_clean_preview.take() {
                    self.edit_draft.title = clean.title;
                    if let Some(artist) = clean.artist {
                        self.edit_draft.artist = artist;
                    }
                }
                Task::none()
            }
            Message::EditInfoDismissClean => {
                self.edit_clean_preview = None;
                Task::none()
            }
            Message::EditInfoChooseCover => {
                let title = crate::i18n::t("local.choose_cover");
                let pick = super::blocking(move || {
                    rfd::FileDialog::new().set_title(title).add_filter("PNG, JPEG, WebP", &["png", "jpg", "jpeg", "webp"]).pick_file()
                });
                Task::perform(pick, |path| match path {
                    Some(p) => Message::EditInfoField(7, p.to_string_lossy().into_owned()),
                    None => Message::Wake,
                })
            }
            Message::EditInfoReset => self.reset_edit_info(),
            Message::OpenMakeAlbum => {
                self.menu = None;
                self.open_make_album()
            }
            Message::MakeAlbumField(field, value) => {
                match field {
                    0 => self.make_album_title = value,
                    1 => self.make_album_artist = value,
                    2 => self.make_album_year = value,
                    3 => self.make_album_cover = value,
                    _ => {}
                }
                Task::none()
            }
            Message::MakeAlbumChooseCover => {
                let title = crate::i18n::t("local.choose_cover");
                let pick = super::blocking(move || {
                    rfd::FileDialog::new().set_title(title).add_filter("PNG, JPEG, WebP", &["png", "jpg", "jpeg", "webp"]).pick_file()
                });
                Task::perform(pick, |path| match path {
                    Some(p) => Message::MakeAlbumField(3, p.to_string_lossy().into_owned()),
                    None => Message::Wake,
                })
            }
            Message::OpenEditAlbum(album) => {
                self.menu = None;
                self.open_edit_album(&album)
            }
            Message::EditAlbumField(field, value) => {
                match field {
                    0 => self.edit_album_draft.title = value,
                    1 => self.edit_album_draft.album_artist = value,
                    2 => self.edit_album_draft.year = value,
                    3 => self.edit_album_draft.cover = value,
                    _ => {}
                }
                if let Some(super::Dialog::EditAlbum { collision, .. }) = &mut self.dialog {
                    *collision = None;
                }
                Task::none()
            }
            Message::EditAlbumChooseCover => {
                let title = crate::i18n::t("local.choose_cover");
                let pick = super::blocking(move || {
                    rfd::FileDialog::new().set_title(title).add_filter("PNG, JPEG, WebP", &["png", "jpg", "jpeg", "webp"]).pick_file()
                });
                Task::perform(pick, |path| match path {
                    Some(p) => Message::EditAlbumField(3, p.to_string_lossy().into_owned()),
                    None => Message::Wake,
                })
            }
            Message::EditAlbumConfirmMerge => self.submit_edit_album_merge(),
            Message::EditAlbumReset => self.reset_edit_album(),
            Message::OpenEditArtist(artist_id) => {
                self.menu = None;
                self.open_edit_artist(artist_id)
            }
            Message::EditArtistField(field, value) => {
                match field {
                    0 => self.edit_artist_name = value,
                    1 => self.edit_artist_image = value,
                    2 => self.edit_artist_aliases = value,
                    _ => {}
                }
                Task::none()
            }
            Message::EditArtistChooseImage => {
                let title = crate::i18n::t("local.choose_cover");
                let pick = super::blocking(move || {
                    rfd::FileDialog::new().set_title(title).add_filter("PNG, JPEG, WebP", &["png", "jpg", "jpeg", "webp"]).pick_file()
                });
                Task::perform(pick, |path| match path {
                    Some(p) => Message::EditArtistField(1, p.to_string_lossy().into_owned()),
                    None => Message::Wake,
                })
            }
            Message::PromptDeleteCustomArtist => self.prompt_delete_custom_artist(),
            Message::OpenNewEmptyAlbum(artist_name) => {
                self.menu = None;
                self.open_new_empty_album(artist_name)
            }
            Message::EmptyAlbumField(field, value) => {
                match field {
                    0 => self.empty_album_title = value,
                    1 => self.empty_album_year = value,
                    2 => self.empty_album_cover = value,
                    _ => {}
                }
                Task::none()
            }
            Message::EmptyAlbumChooseCover => {
                let title = crate::i18n::t("local.choose_cover");
                let pick = super::blocking(move || {
                    rfd::FileDialog::new().set_title(title).add_filter("PNG, JPEG, WebP", &["png", "jpg", "jpeg", "webp"]).pick_file()
                });
                Task::perform(pick, |path| match path {
                    Some(p) => Message::EmptyAlbumField(2, p.to_string_lossy().into_owned()),
                    None => Message::Wake,
                })
            }
            Message::OpenTrackPicker(target) => {
                self.menu = None;
                self.open_track_picker(target)
            }
            Message::TrackPickerQuery(q) => {
                self.picker_query = q;
                Task::none()
            }
            Message::TrackPickerToggle(tid) => {
                if !self.picker_selected.remove(&tid) {
                    self.picker_selected.insert(tid);
                }
                Task::none()
            }
            Message::RemoveTrackFromVirtualAlbum(album_id, track_id) => {
                self.menu = None;
                self.remove_track_from_virtual_album_ui(album_id, track_id)
            }
            Message::MoveVirtualAlbumTrack(album_id, from, to) => {
                self.menu = None;
                self.move_virtual_album_track_ui(album_id, from, to);
                Task::none()
            }
            Message::OpenMoveAlbumToArtist(album_id) => {
                self.menu = None;
                self.open_move_album_to_artist(album_id)
            }
            Message::MoveAlbumArtistInput(value) => {
                self.move_album_artist = value;
                if let Some(super::Dialog::MoveAlbumToArtist { collision, .. }) = &mut self.dialog {
                    *collision = None;
                }
                Task::none()
            }
            Message::MoveAlbumConfirmMerge => self.submit_move_album_merge(),
            Message::ToggleFavoriteAlbum(album) => {
                self.menu = None;
                self.toggle_favorite_album(&album)
            }
            Message::ToggleFavoriteArtist(artist) => {
                self.menu = None;
                self.toggle_favorite_artist(&artist)
            }
            Message::MergeAlbumMark(album) => {
                self.menu = None;
                self.notify_toast(crate::i18n::text("album.merge_marked", std::slice::from_ref(&album.title)));
                self.album_pick = Some(album);
                Task::none()
            }
            Message::MergeAlbumWith(album) => {
                self.menu = None;
                if let Some(other) = self.album_pick.take() {
                    if self.artist_links.merge_albums(other.id, album.id) {
                        self.artist_links.save();
                        self.rebuild_library();
                        self.notify_toast(crate::i18n::t("album.merged_toast"));
                    }
                }
                Task::none()
            }
            Message::SeparateAlbum(album) => {
                self.menu = None;
                let ids: Vec<u64> = self.album_twins(&album).iter().map(|a| a.id).chain([album.id]).collect();
                self.artist_links.separate_albums(ids);
                self.artist_links.save();
                self.rebuild_library();
                self.notify_toast(crate::i18n::t("album.separated_toast"));
                Task::none()
            }
            Message::SetSourcePriority(code) => {
                {
                    let mut s = self.settings.lock();
                    s.source_priority = code.to_string();
                    s.save();
                }
                crate::identity::set_priority(code);
                self.rebuild_library();
                Task::none()
            }
            Message::MergeArtistMark(artist) => {
                self.menu = None;
                self.notify_toast(crate::i18n::text("artist.merge_marked", std::slice::from_ref(&artist.name)));
                self.merge_pick = Some(artist);
                Task::none()
            }
            Message::MergeArtistWith(artist) => {
                self.menu = None;
                if let Some(other) = self.merge_pick.take() {
                    if self.artist_links.merge(&other, &artist) {
                        self.artist_links.save();
                        self.artist_lookup_started.clear();
                        self.artist_lookup_done.clear();
                        self.rebuild_library();
                        self.notify_toast(crate::i18n::t("artist.merged_toast"));
                    }
                }
                Task::none()
            }
            Message::SeparateArtist(artist) => {
                self.menu = None;
                let members = self.artist_members(artist.id);
                self.artist_links.separate(members.iter().chain(std::iter::once(&artist)));
                self.artist_links.save();
                let ids: Vec<u64> = members.iter().map(|m| m.id).chain([artist.id]).collect();
                self.forget_artist_twins(&ids);
                self.rebuild_library();
                self.notify_toast(crate::i18n::t("artist.separated_toast"));
                Task::none()
            }
            Message::SetRating(id, halves) => {
                self.set_rating(id, halves);
                Task::none()
            }
            Message::SetAlbumRating(id, halves) => {
                self.set_album_rating(id, halves);
                Task::none()
            }
            Message::AddToPlaylist(uuid, tracks) => self.add_tracks_to_playlist(uuid, tracks),
            Message::OpenDialog(d) => self.open_dialog(d),
            Message::DialogTitle(t) => {
                self.dlg_title = t;
                Task::none()
            }
            Message::DialogDesc(t) => {
                self.dlg_desc = t;
                Task::none()
            }
            Message::DialogSubmit => self.submit_dialog(),
            Message::DialogClose => {
                self.dialog = None;
                Task::none()
            }
            Message::ToggleSavedPlaylist(playlist) => self.toggle_saved_playlist(playlist),

            // ------------------------------------------------ menus
            Message::OpenMenu(super::MenuTarget::Sort(section)) => super::menus::open_sort_at_button(section),
            Message::OpenSortMenu(section, bounds) => {
                let at = super::menus::sort_menu_origin(bounds, self.viewport.height, super::library::sort_options(section).len());
                self.menu = Some((at, super::MenuTarget::Sort(section)));
                Task::none()
            }
            Message::OpenMenu(target) => {
                if matches!(target, super::MenuTarget::Output) {
                    self.devices = crate::audio::output::device_names();
                }
                // Inside a menu (e.g. "Add to playlist") the new one opens where the old one was.
                let at = self
                    .menu
                    .as_ref()
                    .map(|(p, _)| *p)
                    .filter(|_| {
                        matches!(
                            target,
                            super::MenuTarget::AddToPlaylist(_)
                                | super::MenuTarget::AddAlbumToPlaylist(_)
                                | super::MenuTarget::AddPlaylistToPlaylist(_)
                        )
                    })
                    .unwrap_or_else(super::chrome::cursor);
                self.menu = Some((at, target));
                Task::none()
            }
            Message::CloseMenu => {
                // A click elsewhere: the menu fades out rather than vanishing
                // (a chosen option or Esc closes it at once, the answer is the action).
                self.menu_exit = self.menu.take().map(|(at, target)| (at, target, Instant::now()));
                Task::none()
            }
            Message::CopyLink(url) => {
                self.menu = None;
                self.notify_toast(crate::i18n::t("link_copied"));
                iced::clipboard::write(url)
            }
            Message::OpenUrl(url) => {
                let _ = open::that(url);
                Task::none()
            }
            Message::SidebarHover(on) => {
                // GPUI folds the sidebar only 150 ms after the pointer left.
                let delay = if on { std::time::Duration::ZERO } else { super::motion::SIDEBAR_CLOSE_DELAY };
                self.sidebar_reveal.set_after(on, delay);
                Task::none()
            }

            // ------------------------------------------------ settings
            Message::SettingsTab(tab) => {
                self.settings_tab = tab;
                if tab == super::settings::EQ_TAB {
                    let _ = self.player.take_peaks();
                    self.eq_meter = Default::default();
                }
                if tab == super::settings::ABOUT_TAB {
                    // The storage row shows the artwork cache's size (measured off the UI thread).
                    self.autostart = crate::autostart::enabled();
                    return Task::perform(super::blocking(super::images::disk_usage), Message::CacheMeasured);
                }
                Task::none()
            }
            Message::OpenSettingsTab(tab) => {
                self.settings_tab = tab;
                self.navigate(Page::Settings)
            }
            Message::TidalRefreshLibrary => {
                if self.signed_in {
                    self.load_library()
                } else {
                    Task::none()
                }
            }
            Message::SetQuality(q) => self.set_quality(q),
            Message::ToggleSetting(which) => {
                self.menu = None;
                self.toggle_setting(which)
            }
            Message::SetSleep(minutes) => {
                self.set_sleep(minutes);
                Task::none()
            }
            Message::SetSmooth(on) => {
                super::motion::set_full_rate(on);
                let mut s = self.settings.lock();
                s.smooth_motion = on;
                s.save();
                Task::none()
            }
            Message::SetMotion(preference) => {
                crate::shared::lyrics::set_motion_preference(preference);
                let mut s = self.settings.lock();
                s.motion = crate::shared::lyrics::motion_preference();
                s.save();
                Task::none()
            }
            Message::ToggleAutostart => {
                match crate::autostart::set(!self.autostart) {
                    Ok(()) => self.autostart = !self.autostart,
                    Err(e) => {
                        log::warn!("start with Windows: {e}");
                        self.notify_toast(crate::i18n::text("system.autostart_failed", &[e]));
                    }
                }
                Task::none()
            }
            Message::CacheMeasured(bytes) => {
                self.cache_bytes = Some(bytes);
                Task::none()
            }
            Message::ClearCache => {
                self.cache_bytes = None;
                Task::perform(
                    super::blocking(|| {
                        super::images::clear_disk();
                        super::images::disk_usage()
                    }),
                    Message::CacheMeasured,
                )
            }
            Message::SetLight(light) => {
                self.set_light_theme(light);
                self.paint_border();
                Task::none()
            }
            Message::SetAccent(rgb) => {
                self.set_accent(rgb);
                Task::none()
            }
            Message::StepZoom(0) => Task::none(),
            Message::StepZoom(dir) => self.step_zoom(dir),
            Message::AccentHue(hue) => {
                self.preview_accent(super::settings::hue_color(hue));
                Task::none()
            }
            Message::AccentSave => {
                self.settings.lock().save();
                Task::none()
            }
            Message::ToggleOutputList => {
                self.output_list_open = !self.output_list_open;
                Task::none()
            }
            Message::SetOutput(device, exclusive, force) => {
                self.menu = None;
                self.output_list_open = false;
                self.set_output(device, exclusive, force);
                Task::none()
            }
            Message::WelcomeBack => {
                self.welcome_step = self.welcome_step.map(|step| step.saturating_sub(1));
                Task::none()
            }
            Message::LastfmCancel => {
                self.scrobbler.cancel();
                Task::none()
            }
            Message::YtToggleEnabled => {
                let enabled = {
                    let mut s = self.settings.lock();
                    s.ytmusic_enabled = !s.ytmusic_enabled;
                    s.save();
                    s.ytmusic_enabled
                };
                if !enabled {
                    if self.now.as_ref().is_some_and(|n| n.track.is_yt()) {
                        self.ytmusic.stop();
                        self.snap.paused = true;
                    }
                    self.ytmusic.shutdown();
                    self.clear_yt_likes();
                    self.yt_tracks = Load::Idle;
                    self.yt_albums = Load::Idle;
                    self.yt_artists = Load::Idle;
                    self.yt_playlists = Load::Idle;
                    self.yt_search.clear();
                    self.rebuild_library();
                    Task::none()
                } else if self.settings.lock().ytmusic_signed_in {
                    self.load_yt_library()
                } else {
                    Task::none()
                }
            }
            Message::YtSignIn => {
                if !self.settings.lock().ytmusic_enabled {
                    let mut s = self.settings.lock();
                    s.ytmusic_enabled = true;
                    s.save();
                }
                match self.ytmusic.show_sign_in() {
                    Ok(()) => self.notify_toast(crate::i18n::t("ytmusic.sign_in_prompt")),
                    Err(e) => self.notify_toast(format!("{e:#}")),
                }
                Task::none()
            }
            Message::YtSignOut => {
                if self.now.as_ref().is_some_and(|n| n.track.is_yt()) {
                    self.ytmusic.stop();
                    self.now = None;
                    self.snap.paused = true;
                }
                self.queue.retain(|q| !q.track.is_yt());
                self.ytmusic.sign_out();
                {
                    let mut s = self.settings.lock();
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
                self.rebuild_library();
                self.notify_toast(crate::i18n::t("ytmusic.signed_out_toast"));
                Task::none()
            }
            Message::YtRefreshLibrary => Task::batch([self.load_yt_library_mode(true), self.fetch_yt_account_profile()]),
            Message::SyncMixedToYt(uuid) => self.sync_mixed_to_yt(uuid),
            Message::YtClearData => {
                let yt = self.ytmusic.clone();
                if self.now.as_ref().is_some_and(|n| n.track.is_yt()) {
                    self.ytmusic.stop();
                    self.now = None;
                    self.snap.paused = true;
                }
                self.queue.retain(|q| !q.track.is_yt());
                {
                    let mut s = self.settings.lock();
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
                    Message::Done(super::Callback::new(move |app: &mut App| {
                        match res {
                            Ok(()) => app.notify_toast(crate::i18n::t("ytmusic.clear_done")),
                            Err(e) => app.notify_toast(crate::i18n::text("error", &[format!("{e:#}")])),
                        }
                        Task::none()
                    }))
                })
            }
            Message::ArtistFilter(filter) => {
                self.artist_source_filter = filter;
                Task::none()
            }
            Message::LibSourceFilter(code) => {
                self.lib_source_filter = code.to_string();
                let yt_on = {
                    let mut s = self.settings.lock();
                    s.lib_source_filter = code.to_string();
                    s.save();
                    s.ytmusic_enabled
                };
                if code == "ytmusic" && yt_on {
                    self.ytmusic.warm_up();
                }
                self.refresh_lib_shown();
                Task::none()
            }
            Message::LibMinRating(min) => {
                self.lib_min_rating = min;
                self.refresh_lib_shown();
                Task::none()
            }
            Message::DeleteStatsRange(range) => {
                if matches!(self.dialog, Some(super::Dialog::DeleteStats(_))) {
                    self.dialog = Some(super::Dialog::DeleteStats(range));
                }
                Task::none()
            }
            Message::DeleteVirtualAlbumMode(also_tracks) => {
                if let Some(super::Dialog::ConfirmRemove(super::RemoveKind::VirtualAlbum { delete_tracks, .. })) = &mut self.dialog {
                    *delete_tracks = also_tracks;
                }
                Task::none()
            }
            Message::SetLanguage(code) => {
                {
                    let mut s = self.settings.lock();
                    s.language = code.clone();
                    s.save();
                }
                crate::i18n::set_language(code.as_deref());
                Task::none()
            }
            Message::SetSort(section, code) => {
                self.menu = None;
                self.set_sort(section, super::library::SortKey::from_code(&code));
                Task::none()
            }
            Message::ChooseLocal(folders) => {
                self.menu = None;
                self.choose_local_files(folders)
            }
            Message::LocalAdded(paths) => self.import_local_paths(paths),
            Message::RemoveLocalTrack(id) => {
                self.menu = None;
                self.remove_local_track(id);
                Task::none()
            }
            Message::RemoveLocalAlbum(id) => {
                self.menu = None;
                self.remove_local_album(id)
            }
            Message::RescanLocal => self.rescan_local_folders(),
            Message::CheckUpdates => {
                if matches!(self.update_check, Some(super::UpdateState::Checking | super::UpdateState::Downloading(_))) {
                    return Task::none();
                }
                self.update_check = Some(super::UpdateState::Checking);
                Task::perform(super::blocking(crate::updates::latest_release), |r| {
                    Message::Done(super::Callback::new(move |app: &mut App| {
                        app.update_check = Some(match r {
                            Ok(info) if crate::updates::is_newer(&info.version, env!("CARGO_PKG_VERSION")) => {
                                super::UpdateState::Available(info)
                            }
                            Ok(_) => super::UpdateState::UpToDate,
                            Err(e) => {
                                log::warn!("update check failed: {e:#}");
                                super::UpdateState::Failed { release_url: crate::updates::RELEASES_URL.to_string(), install_failed: false }
                            }
                        });
                        Task::none()
                    }))
                })
            }
            Message::InstallUpdate => {
                let Some(super::UpdateState::Available(info)) = self.update_check.clone() else {
                    return Task::none();
                };
                if !crate::updates::is_installed_copy() {
                    let _ = open::that(&info.html_url);
                    return Task::none();
                }
                self.update_check = Some(super::UpdateState::Downloading(info.clone()));
                let release = info.clone();
                Task::perform(super::blocking(move || crate::updates::download_and_verify(&release)), move |r| {
                    Message::Done(super::Callback::new(move |app: &mut App| {
                        match r {
                            Ok(installer_path) => match crate::updates::launch_installer(&installer_path) {
                                Ok(()) => {
                                    log::info!("launching verified updater: {}", installer_path.display());
                                    app.save_for_exit();
                                    app.ytmusic.shutdown();
                                    return iced::exit();
                                }
                                Err(e) => {
                                    log::warn!("failed to launch updater: {e:#}");
                                    app.update_check =
                                        Some(super::UpdateState::Failed { release_url: info.html_url.clone(), install_failed: true });
                                }
                            },
                            Err(e) => {
                                log::warn!("update download/verification failed: {e:#}");
                                app.update_check =
                                    Some(super::UpdateState::Failed { release_url: info.html_url.clone(), install_failed: true });
                            }
                        }
                        Task::none()
                    }))
                })
            }
            Message::ExportData => {
                let settings = self.settings.lock().clone();
                self.notify_toast(crate::i18n::t("export.working"));
                Task::perform(
                    super::blocking(move || {
                        let parent = dirs::document_dir().unwrap_or_else(crate::config::config_dir);
                        crate::export::export_all(&parent, &settings).map_err(|e| format!("{e:#}"))
                    }),
                    |r| {
                        Message::Done(super::Callback::new(move |app: &mut App| {
                            match r {
                                Ok(dir) => {
                                    app.notify_toast_for(crate::i18n::text("export.done", &[dir.display().to_string()]), 8);
                                    let _ = open::that(dir);
                                }
                                Err(e) => app.notify_toast(crate::i18n::text("export.failed", &[e])),
                            }
                            Task::none()
                        }))
                    },
                )
            }
            Message::Replay(msg) => self.replay_update(msg),
            Message::LastfmConnect => {
                self.lastfm_connect();
                Task::none()
            }
            Message::LastfmDisconnect => {
                self.lastfm_disconnect();
                Task::none()
            }
            Message::LastfmToggle => {
                self.lastfm_toggle();
                Task::none()
            }
            Message::LastfmSync => {
                self.lastfm_sync();
                Task::none()
            }
            Message::DiscordId(text) => {
                let id: String = text.chars().filter(|c| c.is_ascii_digit()).collect();
                {
                    let mut s = self.settings.lock();
                    s.discord_client_id = id.clone();
                    s.save();
                }
                self.discord.set_client_id(id);
                Task::none()
            }
            Message::Local(msg) => self.local_update(msg),
            Message::Eq(msg) => {
                self.eq_update(msg);
                Task::none()
            }

            // ------------------------------------------------ session
            Message::StartLogin => self.start_login(),
            Message::LosslessStart => {
                let login = self.tidal.start_pkce_login();
                let _ = open::that(&login.url);
                self.lossless_login = Some(login);
                self.lossless_paste.clear();
                self.lossless_status = None;
                Task::none()
            }
            Message::LosslessPaste(text) => {
                self.lossless_paste = text;
                Task::none()
            }
            Message::LosslessFinish => {
                let Some(login) = self.lossless_login.clone() else { return Task::none() };
                let pasted = self.lossless_paste.clone();
                self.fetch(
                    move |t| t.finish_pkce_login(&login, &pasted),
                    |app, r| {
                        app.lossless_status = Some(r.map_err(|e| format!("{e:#}")));
                        if app.lossless_status.as_ref().is_some_and(Result::is_ok) {
                            app.lossless_login = None;
                            app.lossless_paste.clear();
                        }
                        Task::none()
                    },
                )
            }
            Message::CancelLogin => {
                self.login = super::LoginState::Idle;
                Task::none()
            }
            Message::UseLocalOnly => {
                {
                    let mut s = self.settings.lock();
                    s.preferred_service = "local".into();
                    s.save();
                }
                self.page = Page::Home;
                self.load_page_data()
            }
            Message::WelcomeNext => {
                let step = self.welcome_step.unwrap_or(0);
                if step >= 1 {
                    return self.finish_welcome();
                }
                self.welcome_step = Some(step + 1);
                Task::none()
            }
            Message::WelcomeSkip => self.finish_welcome(),
            Message::WelcomeRepeat => {
                self.welcome_step = Some(0);
                self.menu = None;
                self.search_open = false;
                if self.now_playing_open {
                    return self.toggle_now_playing();
                }
                Task::none()
            }
            _ => Task::none(),
        }
    }

    pub(crate) fn finish_welcome(&mut self) -> Task<Message> {
        let (has_tidal, has_yt, has_local, pref) = {
            let mut s = self.settings.lock();
            let has_tidal = self.signed_in || s.signed_in();
            let has_yt = s.ytmusic_signed_in;
            let has_local = !self.local_tracks.is_empty();
            let pref = preferred_service_for(has_tidal, has_yt, has_local);
            s.welcome_complete = true;
            s.preferred_service = pref.clone();
            if has_yt {
                s.ytmusic_enabled = true;
            }
            s.save();
            (has_tidal, has_yt, has_local, pref)
        };
        self.welcome_step = None;
        if pref.is_empty() {
            return Task::none();
        }
        let mut tasks = Vec::new();
        self.page = Page::Home;
        if has_tidal {
            if !self.signed_in {
                self.signed_in = true;
                tasks.push(self.after_login());
            } else {
                tasks.push(self.load_page_data());
            }
        }
        if has_yt {
            tasks.push(self.load_yt_library());
        }
        if !has_tidal && (has_yt || has_local) {
            tasks.push(self.load_page_data());
        }
        Task::batch(tasks)
    }
}

/// Choose `preferred_service` from the sources actually connected in the guide.
/// Whenever TIDAL is connected (alone or alongside other sources), returns
/// `"tidal"` so startup never drops `signed_in` (`App::boot` skips TIDAL when
/// `preferred_service == "local"`).
pub fn preferred_service_for(has_tidal: bool, has_yt: bool, has_local: bool) -> String {
    if has_tidal {
        "tidal".into()
    } else if has_yt {
        "ytmusic".into()
    } else if has_local {
        "local".into()
    } else {
        String::new()
    }
}

#[cfg(test)]
mod welcome_tests {
    use super::preferred_service_for;

    #[test]
    fn preferred_service_covers_every_source_combination() {
        // Only TIDAL
        assert_eq!(preferred_service_for(true, false, false), "tidal");
        // Only YouTube Music
        assert_eq!(preferred_service_for(false, true, false), "ytmusic");
        // Only local files
        assert_eq!(preferred_service_for(false, false, true), "local");
        // Multiple sources: TIDAL always wins over "local" so startup keeps TIDAL signed in
        assert_eq!(preferred_service_for(true, true, false), "tidal");
        assert_eq!(preferred_service_for(true, false, true), "tidal");
        assert_eq!(preferred_service_for(true, true, true), "tidal");
        assert_eq!(preferred_service_for(false, true, true), "ytmusic");
        // None connected
        assert_eq!(preferred_service_for(false, false, false), "");
    }
}
