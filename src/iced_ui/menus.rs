//! Right-click menus: tracks, queue entries, albums, artists, sort options,
//! sound outputs and the application menu. Shown at the pointer, kept inside
//! the window, closed by a click anywhere else or Esc.

use std::sync::Arc;

use iced::widget::{button, column, container, mouse_area, pin, row, scrollable, stack, text, Space};
use iced::{Alignment, Color, Element, Length, Point};

use super::icons::{icon, Icon};
use super::info::InfoTarget;
use super::library::sort_options;
use super::widgets::{self, cover, line};
use super::{theme, App, Dialog, MenuTarget, Message, RemoveKind};
use crate::shared::{Load, Page};
use crate::tidal::Item;

/// GPUI's `ctxmenu::W` (the output menu is 360 px wide).
const MENU_W: f32 = 286.0;
/// GPUI's plain menus (sort, queue entries, playlists): 240 px, 14 px text.
const PLAIN_W: f32 = 240.0;

/// A menu entry and its height (design px), so the menu knows how tall it
/// will be before it is laid out and can be placed to fit the window.
struct Entry(Element<'static, Message>, f32);

/// Height of the menu header: 12 + a 44 px picture + 10.
const HEADER_H: f32 = 66.0;
/// Height of an option row (rich menus).
const OPTION_H: f32 = 34.0;
/// Height of a plain entry: a 14 px line (1.3) and 8 px above and below.
const PLAIN_H: f32 = 14.0 * 1.3 + 16.0;
/// Height of a separator: 5 px, the rule, 5 px.
const SEP_H: f32 = 11.0;

/// The item a menu is about: its picture (5 px corners), title and detail.
fn header(art: Element<'static, Message>, title: String, sub: String) -> Entry {
    let names = column![line(title, 13.5, theme::text()).font(widgets::semibold())]
        .push((!sub.is_empty()).then(|| line(sub, 11.5, theme::text_secondary())))
        .spacing(2);
    let r = row![art, container(names).width(Length::Fill).clip(true)].spacing(12).align_y(Alignment::Center).padding(iced::Padding {
        top: 12.0,
        bottom: 10.0,
        left: 12.0,
        right: 12.0,
    });
    Entry(container(r).height(HEADER_H).align_y(iced::alignment::Vertical::Center).into(), HEADER_H)
}

fn sep() -> Entry {
    let rule = container(
        container(Space::new().width(Length::Fill).height(1))
            .style(|_| container::Style { background: Some(super::wash::faded(theme::divider()).into()), ..Default::default() }),
    )
    .padding([5, 10]);
    Entry(rule.into(), SEP_H)
}

/// A vertical option (GPUI's `ctxmenu::option`): 34 px, 6 px in from the
/// edges, a 15 px glyph 10 px from 13 px text. Its wash fades in under the
/// pointer (ink 7 %, 5 % more pressed; the danger colour for Remove).
fn option(i: Icon, label: impl Into<String>, msg: Message, danger: bool) -> Entry {
    let color = if danger { theme::danger() } else { theme::text() };
    let body = row![
        icon(i, 15.0, if danger { color } else { theme::text_secondary() }),
        container(line(label.into(), 13.0, color)).width(Length::Fill).clip(true)
    ]
    .spacing(10)
    .align_y(Alignment::Center);
    let radius = theme::concentric(12.0, 7.0);
    let b = button(container(body).height(OPTION_H).align_y(iced::alignment::Vertical::Center))
        .width(Length::Fill)
        .padding([0, 10])
        .style(widgets::still(radius))
        .on_press(msg);
    let tint = if danger { theme::danger() } else { theme::ink(1.0) };
    let washed = super::wash::wash(b, Color { a: tint.a * if danger { 0.12 } else { 0.07 }, ..tint }, radius)
        .press(Color { a: tint.a * if danger { 0.06 } else { 0.05 }, ..tint });
    Entry(container(washed).padding([0, 6]).into(), OPTION_H)
}

/// An entry of a plain menu (GPUI's list menu): 14 px text, 14 x 8 padding.
fn plain(label: impl Into<String>, msg: Message) -> Entry {
    marked(None, label, msg)
}

/// A plain entry with a mark column before its label (the current order's
/// arrow in the sort menu): every label starts at the same place, marked or not.
fn marked(mark: Option<Icon>, label: impl Into<String>, msg: Message) -> Entry {
    let mark = container(mark.map(|i| icon(i, 13.0, theme::accent()))).width(16).center_y(PLAIN_H - 16.0);
    let body = row![mark, container(line(label.into(), theme::TYPE_BODY, theme::text())).width(Length::Fill).clip(true)]
        .spacing(6)
        .align_y(Alignment::Center);
    let b = button(container(body).height(PLAIN_H - 16.0).align_y(iced::alignment::Vertical::Center))
        .width(Length::Fill)
        .padding([8, 10])
        .style(widgets::still(theme::concentric(12.0, 6.0)))
        .on_press(msg);
    // The wash fades in like the rich menus' options (ink 7 %, 5 % more
    // pressed), inset like them so it never meets the menu's rounded edge.
    let washed = super::wash::wash(b, theme::ink(0.07), theme::concentric(12.0, 6.0)).press(theme::ink(0.05));
    Entry(container(washed).padding([0, 6]).into(), PLAIN_H)
}

/// A small title over a menu's list.
fn caption(label: &'static str) -> Entry {
    let c = container(text(label).size(12).font(widgets::semibold()).style(widgets::faded_text(theme::text_secondary())))
        .padding([6, 16])
        .height(28);
    Entry(c.into(), 28.0)
}

/// A device in the output menu: speaker icon, name, a trailing check when chosen.
fn device_option(label: String, selected: bool, msg: Message) -> Entry {
    let tone = if selected { theme::accent() } else { theme::text_secondary() };
    let body = row![icon(Icon::VolumeUp, 15.0, tone), container(line(label, 13.0, theme::text())).width(Length::Fill).clip(true)]
        .push(selected.then(|| icon(Icon::Check, 15.0, theme::accent())))
        .spacing(10)
        .align_y(Alignment::Center);
    let radius = theme::concentric(12.0, 7.0);
    let b = button(container(body).height(OPTION_H).align_y(iced::alignment::Vertical::Center))
        .width(Length::Fill)
        .padding([0, 10])
        .style(widgets::still(radius))
        .on_press(msg);
    let rest = if selected { theme::ink(0.06) } else { Color::TRANSPARENT };
    Entry(container(super::wash::wash(b, theme::ink(0.07), radius).rest(rest).press(theme::ink(0.05))).padding([0, 6]).into(), OPTION_H)
}

fn go_to(rows: &mut Vec<Entry>, app: &App, t: &crate::tidal::Track) {
    if let Some(a) = t.album.as_ref().filter(|a| !a.item_id().is_empty()) {
        rows.push(option(Icon::Album, crate::i18n::t("view_album"), Message::Navigate(Page::Album(a.item_id())), false));
    }
    let raw = app.raw_track_of(t);
    let nav = crate::overlay::resolve_artist_target(t, &raw, &app.metadata_overrides, &app.custom_artists, &app.virtual_artist_key_to_id);
    if let Some(primary) = nav.primary {
        rows.push(option(Icon::Artist, crate::i18n::t("view_artist"), Message::Navigate(Page::Artist(primary)), false));
    }
    if let Some((orig_name, orig_id)) = nav.original {
        rows.push(option(
            Icon::Artist,
            crate::i18n::text("artist.view_original_artist", &[orig_name]),
            Message::Navigate(Page::Artist(orig_id)),
            false,
        ));
    }
}

fn entries(app: &App, target: &MenuTarget) -> Vec<Entry> {
    let mut rows: Vec<Entry> = Vec::new();
    match target {
        MenuTarget::Track(t) | MenuTarget::PlaylistTrack { track: t, .. } | MenuTarget::VirtualAlbumTrack { track: t, .. } => {
            let provider = app.providers.for_track(t);
            let caps = provider.capabilities(&app.settings.lock());
            let local = caps.editable_metadata;
            let sub = if local { crate::i18n::t("local_file").to_string() } else { t.artist_names() };
            rows.push(header(widgets::cover_rounded(t.cover(160), 44.0, 5.0), t.display_title(), sub));
            rows.push(sep());
            // A local file's menu starts with where it lives, as in GPUI.
            if local {
                go_to(&mut rows, app, t);
            }
            rows.push(option(Icon::Play, crate::i18n::t("play"), Message::PlayTracks(Arc::new(vec![t.clone()]), 0), false));
            for twin in app.track_twins(t) {
                let label = crate::i18n::text("play_from", &[app.providers.display_name_for(twin.effective_source()).to_string()]);
                rows.push(option(Icon::Play, label, Message::PlayFromSource(twin), false));
            }
            rows.push(option(Icon::Queue, crate::i18n::t("play_next"), Message::AddToQueue(t.clone(), true), false));
            rows.push(option(Icon::Queue, crate::i18n::t("add_to_queue"), Message::AddToQueue(t.clone(), false), false));
            if caps.radio {
                rows.push(option(Icon::Radio, crate::i18n::t("start_radio"), Message::StartRadio(t.clone()), false));
            }
            if caps.like_track {
                let fav = app.fav_ids.contains(&t.id);
                let remove_label = if caps.remove_from_library {
                    crate::i18n::t("ytmusic.remove_like")
                } else {
                    crate::i18n::t("remove_from_your_collection")
                };
                rows.push(option(
                    if fav { Icon::HeartFilled } else { Icon::Heart },
                    if fav { remove_label } else { crate::i18n::t("add_to_favorites") },
                    if fav {
                        Message::OpenDialog(Dialog::ConfirmRemove(RemoveKind::FavTrack(t.clone())))
                    } else {
                        Message::ToggleFavorite(t.clone())
                    },
                    fav,
                ));
            }
            if caps.remove_from_library || caps.add_to_library {
                let lib_track = app.track_in_provider_library(t);
                let remove_source = lib_track
                    .as_ref()
                    .filter(|lt| lt.library_remove_token().is_some())
                    .or_else(|| t.library_remove_token().is_some().then_some(t));
                if let Some(lt) = remove_source {
                    rows.push(option(
                        Icon::Close,
                        crate::i18n::t("remove_from_library"),
                        Message::OpenDialog(Dialog::ConfirmRemove(RemoveKind::LibraryTrack(lt.clone()))),
                        true,
                    ));
                } else if lib_track.is_some() {
                    if let Some(album) = app.saved_album_for_track(t) {
                        rows.push(option(
                            Icon::Close,
                            crate::i18n::t("ytmusic.remove_album_from_library"),
                            Message::OpenDialog(Dialog::ConfirmRemove(RemoveKind::SavedAlbumFromTrack {
                                track_title: t.display_title(),
                                album,
                            })),
                            true,
                        ));
                    }
                } else if caps.add_to_library && t.library_add_token().is_some() {
                    rows.push(option(
                        Icon::Plus,
                        crate::i18n::t("ytmusic.add_to_library"),
                        Message::ToggleLibraryTrack(t.clone(), true),
                        false,
                    ));
                }
            }
            rows.push(sep());
            let rate_row = container(
                row![
                    super::icons::icon(Icon::Star, 14.0, theme::gold()),
                    text(crate::i18n::t("rating.rate")).size(theme::TYPE_LABEL).color(theme::text()).width(Length::Fill),
                    widgets::stars_sized(app, t.id, false, 15.0),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            )
            .padding([6, 10])
            .width(Length::Fill);
            rows.push(Entry(rate_row.into(), 32.0));
            if app.ratings.get(t.id) > 0 {
                rows.push(option(Icon::Close, crate::i18n::t("rating.clear"), Message::SetRating(t.id, 0), false));
            }
            if caps.local_overlay {
                // A track kept only for a virtual album can still be saved to the song list.
                let in_abyss = app.saved_tracks.contains(t.id) && !app.saved_tracks.is_album_only(t.id);
                let in_provider_lib = app.fav_ids.contains(&t.id)
                    || app.track_in_provider_library(t).is_some()
                    || app.fav_tracks.ready().is_some_and(|l| l.iter().any(|x| x.id == t.id));
                if in_abyss {
                    rows.push(option(
                        Icon::Close,
                        crate::i18n::t("overlay.remove_from_abyss"),
                        Message::ToggleSavedTrack(t.clone(), false),
                        false,
                    ));
                } else if !caps.editable_metadata && !in_provider_lib {
                    rows.push(option(
                        Icon::Plus,
                        crate::i18n::t("overlay.save_to_abyss"),
                        Message::ToggleSavedTrack(t.clone(), true),
                        false,
                    ));
                }
            }
            let sel_n = super::rows::selected_count_on(&app.page);
            if sel_n >= 2 {
                rows.push(option(
                    Icon::Album,
                    crate::i18n::text("overlay.make_album_count", &[sel_n.to_string()]),
                    Message::OpenMakeAlbum,
                    false,
                ));
            }
            rows.push(option(
                Icon::Plus,
                crate::i18n::t("add_to_playlist"),
                Message::OpenMenu(MenuTarget::AddToPlaylist(vec![t.clone()])),
                false,
            ));
            rows.push(sep());
            if !local {
                go_to(&mut rows, app, t);
            }
            if caps.local_overlay {
                rows.push(option(Icon::Edit, crate::i18n::t("overlay.edit_info"), Message::OpenEditInfo(t.clone()), false));
            }
            if caps.tech_info {
                rows.push(option(Icon::Track, crate::i18n::t("song_info"), Message::OpenInfo(InfoTarget::Song(t.clone())), false));
            }
            if let Some(url) = provider.track_share_url(t) {
                rows.push(option(Icon::Link, crate::i18n::t("share"), Message::CopyLink(url), false));
            } else if caps.editable_metadata {
                rows.push(option(
                    Icon::Edit,
                    crate::i18n::t("local.edit_metadata"),
                    Message::Local(super::local::LocalMsg::Edit(t.id)),
                    false,
                ));
            }
            if let MenuTarget::PlaylistTrack { uuid, index, .. } = target {
                rows.push(option(
                    Icon::Close,
                    crate::i18n::t("remove_from_playlist"),
                    Message::OpenDialog(Dialog::ConfirmRemove(RemoveKind::PlaylistTrack {
                        uuid: uuid.clone(),
                        index: *index,
                        title: t.display_title(),
                    })),
                    true,
                ));
            }
            if let MenuTarget::VirtualAlbumTrack { album_id, index, total, .. } = target {
                rows.push(sep());
                if *index > 0 {
                    rows.push(option(
                        Icon::ChevUp,
                        crate::i18n::t("artist.move_up"),
                        Message::MoveVirtualAlbumTrack(*album_id, *index, *index - 1),
                        false,
                    ));
                }
                if *index + 1 < *total {
                    rows.push(option(
                        Icon::ChevDown,
                        crate::i18n::t("artist.move_down"),
                        Message::MoveVirtualAlbumTrack(*album_id, *index, *index + 1),
                        false,
                    ));
                }
                rows.push(option(
                    Icon::Close,
                    crate::i18n::t("artist.remove_from_album"),
                    Message::RemoveTrackFromVirtualAlbum(*album_id, t.id),
                    true,
                ));
            }
        }
        MenuTarget::QueueItem(uid) => {
            if let Some(q) = app.queue.iter().find(|q| q.uid == *uid) {
                let t = &q.track;
                rows.push(header(widgets::cover_rounded(t.cover(160), 44.0, 5.0), t.display_title(), t.artist_names()));
                rows.push(sep());
                rows.push(option(Icon::Play, crate::i18n::t("play"), Message::PlayQueued(*uid), false));
                rows.push(option(
                    Icon::Plus,
                    crate::i18n::t("add_to_playlist"),
                    Message::OpenMenu(MenuTarget::AddToPlaylist(vec![t.clone()])),
                    false,
                ));
                rows.push(option(Icon::Close, crate::i18n::t("remove_from_queue"), Message::RemoveQueued(*uid), true));
                rows.push(option(Icon::Close, crate::i18n::t("clear_queue"), Message::ClearQueue, true));
                if let Some(a) = t.album.as_ref().filter(|a| !a.item_id().is_empty()) {
                    rows.push(option(Icon::Album, crate::i18n::t("view_album"), Message::Navigate(Page::Album(a.item_id())), false));
                }
            }
        }
        MenuTarget::Playlist(p) => {
            let is_mixed = crate::mixed_playlists::is_mixed_id(&p.uuid);
            let loaded_tracks = app.playlists.get(&p.uuid).and_then(Load::ready).map(|(_, t)| t.clone());
            let count = loaded_tracks.as_ref().map(|t| t.len()).unwrap_or(p.number_of_tracks as usize);
            let sub = if !p.creator.is_empty() { p.creator.clone() } else { widgets::tracks_count_text(count) };
            rows.push(header(widgets::cover_rounded(p.cover(160), 44.0, 5.0), p.title.clone(), sub));
            rows.push(sep());
            rows.push(option(Icon::Play, crate::i18n::t("play"), Message::PlayItem(Item::Playlist(p.clone())), false));
            rows.push(option(Icon::Shuffle, crate::i18n::t("shuffle"), Message::ShufflePlaylist(p.clone()), false));
            rows.push(option(Icon::Queue, crate::i18n::t("play_next"), Message::QueuePlaylist(p.clone(), true), false));
            rows.push(option(Icon::Queue, crate::i18n::t("add_to_queue"), Message::QueuePlaylist(p.clone(), false), false));
            let add_target = match loaded_tracks.as_ref().filter(|t| !t.is_empty()) {
                Some(tracks) => MenuTarget::AddToPlaylist(tracks.clone()),
                None => MenuTarget::AddPlaylistToPlaylist(p.clone()),
            };
            rows.push(option(Icon::Plus, crate::i18n::t("add_to_playlist"), Message::OpenMenu(add_target), false));
            rows.push(sep());
            if app.page != Page::Playlist(p.uuid.clone()) {
                rows.push(option(
                    Icon::Playlist,
                    crate::i18n::t("view_playlist"),
                    Message::Navigate(Page::Playlist(p.uuid.clone())),
                    false,
                ));
            }
            if let Some(pid) = p.creator_profile_id() {
                if app.providers.get(p.effective_source()).capabilities(&app.settings.lock()).user_profiles
                    && app.page != Page::Profile(pid.clone())
                {
                    rows.push(option(Icon::Artist, crate::i18n::t("profile.view"), Message::Navigate(Page::Profile(pid)), false));
                }
            }
            if app.is_own_playlist(&p.uuid) {
                rows.push(option(
                    Icon::Edit,
                    crate::i18n::t("edit_playlist"),
                    Message::OpenDialog(Dialog::EditPlaylist { uuid: p.uuid.clone() }),
                    false,
                ));
                let has_yt = is_mixed
                    && app.settings.lock().ytmusic_enabled
                    && app.settings.lock().ytmusic_signed_in
                    && app.mixed_playlists.iter().find(|mp| mp.id == p.uuid).is_some_and(|mp| !mp.yt_video_ids().is_empty());
                if has_yt {
                    rows.push(option(Icon::Sync, crate::i18n::t("playlist.sync_yt"), Message::SyncMixedToYt(p.uuid.clone()), false));
                }
                rows.push(option(
                    Icon::Close,
                    crate::i18n::t("delete"),
                    Message::OpenDialog(Dialog::DeletePlaylist { uuid: p.uuid.clone(), title: p.title.clone() }),
                    true,
                ));
            } else if app.providers.for_playlist_uuid(&p.uuid).is_some_and(|pr| pr.capabilities(&app.settings.lock()).save_playlist) {
                let saved = app.is_saved_playlist(&p.uuid);
                rows.push(option(
                    if saved { Icon::HeartFilled } else { Icon::Heart },
                    crate::i18n::t(if saved { "saved" } else { "save" }),
                    Message::ToggleSavedPlaylist(p.clone()),
                    saved,
                ));
            }
            if let Some(url) = crate::tidal::share_url_for(p.source, "playlist", p.uuid.strip_prefix("yt:").unwrap_or(&p.uuid)) {
                rows.push(option(Icon::Link, crate::i18n::t("share"), Message::CopyLink(url), false));
            }
        }
        MenuTarget::Album(a) => {
            let provider = app.providers.for_album(a);
            let caps = provider.capabilities(&app.settings.lock());
            let local = caps.editable_metadata;
            rows.push(header(widgets::cover_rounded(a.cover(160), 48.0, 5.0), a.title.clone(), a.artist_names()));
            rows.push(sep());
            rows.push(option(Icon::Play, crate::i18n::t("play"), Message::PlayItem(Item::Album(a.clone())), false));
            if let Some((_, tracks)) = app.albums.get(&a.id).and_then(Load::ready) {
                if !tracks.is_empty() {
                    rows.push(option(Icon::Shuffle, crate::i18n::t("shuffle"), Message::PlayShuffled(Arc::new(tracks.clone())), false));
                }
            }
            rows.push(option(Icon::Queue, crate::i18n::t("play_next"), Message::QueueAlbum(a.id, true), false));
            rows.push(option(Icon::Queue, crate::i18n::t("add_to_queue"), Message::QueueAlbum(a.id, false), false));
            let is_virtual = crate::overlay::is_virtual_album_id(a.id);
            rows.push(sep());
            let album_rate_row = container(
                row![
                    super::icons::icon(Icon::Star, 14.0, theme::gold()),
                    text(crate::i18n::t("rating.rate")).size(theme::TYPE_LABEL).color(theme::text()).width(Length::Fill),
                    widgets::stars_sized(app, a.id, true, 15.0),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            )
            .padding([6, 10])
            .width(Length::Fill);
            rows.push(Entry(album_rate_row.into(), 32.0));
            if app.ratings.get_album(a.id) > 0 {
                rows.push(option(Icon::Close, crate::i18n::t("rating.clear"), Message::SetAlbumRating(a.id, 0), false));
            }
            rows.push(sep());
            if caps.local_overlay {
                rows.push(option(Icon::Edit, crate::i18n::t("overlay.edit_album"), Message::OpenEditAlbum(a.clone()), false));
            }
            if is_virtual {
                rows.push(option(Icon::Artist, crate::i18n::t("artist.move_to_artist"), Message::OpenMoveAlbumToArtist(a.id), false));
                rows.push(option(
                    Icon::Close,
                    crate::i18n::t("overlay.delete_album"),
                    Message::OpenDialog(Dialog::ConfirmRemove(RemoveKind::VirtualAlbum {
                        album: a.clone(),
                        track_count: app.virtual_album_track_count(a.id),
                        delete_tracks: false,
                    })),
                    true,
                ));
            }
            if !caps.external_player && !is_virtual {
                rows.push(option(Icon::Album, crate::i18n::t("album_info"), Message::OpenInfo(InfoTarget::Album(a.clone())), false));
            }
            rows.push(option(
                Icon::Plus,
                crate::i18n::t("add_to_playlist"),
                Message::OpenMenu(MenuTarget::AddAlbumToPlaylist(a.id)),
                false,
            ));
            if caps.save_album && !is_virtual {
                let fav = app.fav_album_ids.contains(&a.id);
                rows.push(option(
                    if fav { Icon::HeartFilled } else { Icon::Heart },
                    if fav { crate::i18n::t("remove_from_your_collection") } else { crate::i18n::t("add_to_favorites") },
                    if fav {
                        Message::OpenDialog(Dialog::ConfirmRemove(RemoveKind::FavAlbum(a.clone())))
                    } else {
                        Message::ToggleFavoriteAlbum(a.clone())
                    },
                    fav,
                ));
            }
            rows.push(option(Icon::Album, crate::i18n::t("view_album"), Message::Navigate(Page::Album(a.item_id())), false));
            if !app.album_twins(a).is_empty() {
                rows.push(option(Icon::Link, crate::i18n::t("artist.separate"), Message::SeparateAlbum(a.clone()), false));
            }
            if let Some(pick) = app.album_pick.as_ref().filter(|p| p.id != a.id) {
                rows.push(option(
                    Icon::Link,
                    crate::i18n::text("artist.merge_with", std::slice::from_ref(&pick.title)),
                    Message::MergeAlbumWith(a.clone()),
                    false,
                ));
            }
            if app.album_pick.as_ref().is_none_or(|p| p.id != a.id) {
                rows.push(option(Icon::Link, crate::i18n::t("artist.merge_mark"), Message::MergeAlbumMark(a.clone()), false));
            }
            if let Some(ar) = a.artists.first().filter(|x| !x.item_id().is_empty()) {
                rows.push(option(Icon::Artist, crate::i18n::t("view_artist"), Message::Navigate(Page::Artist(ar.item_id())), false));
            }
            if local && !is_virtual {
                rows.push(option(Icon::Upload, crate::i18n::t("local_files"), Message::Local(super::local::LocalMsg::OpenSettings), false));
                rows.push(option(Icon::Close, crate::i18n::t("remove_from_library"), Message::RemoveLocalAlbum(a.id), true));
            } else if !is_virtual {
                if let Some(url) = provider.album_share_url(a) {
                    rows.push(option(Icon::Link, crate::i18n::t("share"), Message::CopyLink(url), false));
                }
            }
        }
        MenuTarget::Artist(a) => {
            let is_custom = crate::overlay::is_virtual_artist_id(a.id);
            let custom_id = app.custom_artist_id_for(a.id);
            let provider = app.providers.for_artist(a);
            let caps = provider.capabilities(&app.settings.lock());
            let local = caps.editable_metadata && !is_custom;
            rows.push(header(cover(a.picture(160), 44.0, true), a.name.clone(), crate::i18n::t("artist").into()));
            rows.push(sep());
            let on_this_artist_page = matches!(
                &app.page,
                Page::Artist(id) if id.to_u64() == a.id || app.artist_members(id.to_u64()).iter().any(|m| m.id == a.id)
            );
            let artist_tracks: Vec<crate::tidal::Track> = if on_this_artist_page {
                app.page_tracks()
            } else if is_custom {
                app.custom_artist_tracks(a.id)
            } else {
                app.artist_merged
                    .get(&a.id)
                    .map(|(_, p)| p.top_tracks.clone())
                    .or_else(|| app.artists.get(&a.id).and_then(Load::ready).map(|p| p.top_tracks.clone()))
                    .unwrap_or_default()
            };
            rows.push(option(
                Icon::Play,
                crate::i18n::t("play"),
                if on_this_artist_page && !artist_tracks.is_empty() {
                    Message::PlayAll(super::rows::Source::Page)
                } else {
                    Message::PlayItem(Item::Artist(a.clone()))
                },
                false,
            ));
            if !artist_tracks.is_empty() {
                rows.push(option(Icon::Shuffle, crate::i18n::t("shuffle"), Message::PlayShuffled(Arc::new(artist_tracks.clone())), false));
                rows.push(option(Icon::Queue, crate::i18n::t("play_next"), Message::QueueTracks(artist_tracks.clone(), true), false));
                rows.push(option(Icon::Queue, crate::i18n::t("add_to_queue"), Message::QueueTracks(artist_tracks, false), false));
            }
            if app.page != Page::Artist(a.item_id()) {
                rows.push(option(Icon::Artist, crate::i18n::t("view_artist"), Message::Navigate(Page::Artist(a.item_id())), false));
            }
            if let Some(cid) = custom_id {
                rows.push(option(
                    Icon::Plus,
                    crate::i18n::t("artist.add_album"),
                    Message::OpenTrackPicker(super::TrackPickerTarget::NewAlbum { artist_name: a.name.clone() }),
                    false,
                ));
                rows.push(option(Icon::Album, crate::i18n::t("artist.new_empty_album"), Message::OpenNewEmptyAlbum(a.name.clone()), false));
                rows.push(option(Icon::Edit, crate::i18n::t("artist.edit_artist"), Message::OpenEditArtist(cid), false));
            }
            // Same artist in several sources: one entry; the user can undo it or merge two by hand.
            if app.artist_members(a.id).len() > 1 {
                rows.push(option(Icon::Link, crate::i18n::t("artist.separate"), Message::SeparateArtist(a.clone()), false));
            }
            if let Some(pick) = app.merge_pick.as_ref().filter(|p| p.id != a.id && !app.artist_members(a.id).iter().any(|m| m.id == p.id)) {
                rows.push(option(
                    Icon::Link,
                    crate::i18n::text("artist.merge_with", std::slice::from_ref(&pick.name)),
                    Message::MergeArtistWith(a.clone()),
                    false,
                ));
            }
            if app.merge_pick.as_ref().is_none_or(|p| p.id != a.id) {
                rows.push(option(Icon::Link, crate::i18n::t("artist.merge_mark"), Message::MergeArtistMark(a.clone()), false));
            }
            if !caps.external_player && !is_custom {
                rows.push(option(Icon::Lyrics, crate::i18n::t("artist_info"), Message::OpenInfo(InfoTarget::Artist(a.clone())), false));
            }
            if local {
                rows.push(option(Icon::Upload, crate::i18n::t("local_files"), Message::Local(super::local::LocalMsg::OpenSettings), false));
            } else if !is_custom {
                if caps.follow_artist {
                    let follows = app.fav_artist_ids.contains(&a.id);
                    rows.push(option(
                        if follows { Icon::HeartFilled } else { Icon::Heart },
                        if follows { crate::i18n::t("unfollow") } else { crate::i18n::t("follow") },
                        if follows {
                            Message::OpenDialog(Dialog::ConfirmRemove(RemoveKind::Unfollow(a.clone())))
                        } else {
                            Message::ToggleFavoriteArtist(a.clone())
                        },
                        follows,
                    ));
                }
                if let Some(url) = provider.artist_share_url(a) {
                    rows.push(option(Icon::Link, crate::i18n::t("share"), Message::CopyLink(url), false));
                }
            }
        }
        MenuTarget::AddToPlaylist(tracks) => {
            // "New mixed playlist" first (works for any combination of sources).
            rows.push(plain(
                crate::i18n::t("playlist.new_mixed"),
                Message::OpenDialog(Dialog::NewPlaylist { add: tracks.clone(), target: super::PlaylistTarget::Mixed }),
            ));
            let single_source =
                tracks.first().map(|t| t.effective_source()).filter(|src| tracks.iter().all(|t| t.effective_source() == *src));
            if let Some(src) = single_source {
                let provider = app.providers.get(src);
                if provider.capabilities(&app.settings.lock()).playlists_crud {
                    let label = crate::i18n::text("playlist.create_in", &[provider.display_name().to_string()]);
                    rows.push(plain(
                        label,
                        Message::OpenDialog(Dialog::NewPlaylist { add: tracks.clone(), target: super::PlaylistTarget::Provider(src) }),
                    ));
                }
            }
            for p in app.own_playlists().into_iter().take(40) {
                let accepts = match app.providers.for_playlist_uuid(&p.uuid) {
                    None => true,
                    Some(prov) => single_source == Some(prov.source()),
                };
                if accepts {
                    rows.push(plain(p.title.clone(), Message::AddToPlaylist(p.uuid.clone(), tracks.clone())));
                }
            }
        }
        MenuTarget::AddAlbumToPlaylist(id) => {
            rows.push(caption(crate::i18n::t("add_to_playlist")));
            let album_source = if crate::local::is_local_id(*id) {
                crate::tidal::Source::Local
            } else if crate::tidal::is_yt_id(*id) {
                crate::tidal::Source::YtMusic
            } else {
                crate::tidal::Source::Tidal
            };
            let lists: Vec<_> = app
                .own_playlists()
                .into_iter()
                .filter(|p| match app.providers.for_playlist_uuid(&p.uuid) {
                    None => true,
                    Some(prov) => prov.source() == album_source,
                })
                .collect();
            if lists.is_empty() {
                rows.push(Entry(
                    container(
                        text(crate::i18n::t("you_have_no_playlists_of_your_own")).size(12).style(widgets::faded_text(theme::text_dim())),
                    )
                    .padding([8, 16])
                    .into(),
                    12.0 * 1.3 + 16.0,
                ));
            }
            for playlist in lists {
                rows.push(option(Icon::Playlist, playlist.title.clone(), Message::AlbumToPlaylist(*id, playlist.uuid.clone()), false));
            }
        }
        MenuTarget::AddPlaylistToPlaylist(src_pl) => {
            rows.push(caption(crate::i18n::t("add_to_playlist")));
            let is_mixed = crate::mixed_playlists::is_mixed_id(&src_pl.uuid);
            let lists: Vec<_> = app
                .own_playlists()
                .into_iter()
                .filter(|p| {
                    p.uuid != src_pl.uuid
                        && match app.providers.for_playlist_uuid(&p.uuid) {
                            None => true,
                            Some(prov) => !is_mixed && prov.source() == src_pl.source,
                        }
                })
                .collect();
            if lists.is_empty() {
                rows.push(Entry(
                    container(
                        text(crate::i18n::t("you_have_no_playlists_of_your_own")).size(12).style(widgets::faded_text(theme::text_dim())),
                    )
                    .padding([8, 16])
                    .into(),
                    12.0 * 1.3 + 16.0,
                ));
            }
            for playlist in lists {
                rows.push(option(
                    Icon::Playlist,
                    playlist.title.clone(),
                    Message::PlaylistToPlaylist(src_pl.clone(), playlist.uuid.clone()),
                    false,
                ));
            }
        }
        MenuTarget::Sort(section) => {
            let (cur, desc) = app.sort_of(section);
            // GPUI's plain list, the current order marked before its name.
            for &k in sort_options(section) {
                let mark = (k == cur).then_some(if desc { Icon::ChevDown } else { Icon::ChevUp });
                rows.push(marked(mark, k.label(), Message::SetSort(section, k.code().to_string())));
            }
        }
        MenuTarget::Output => {
            // GPUI `ctxmenu::output_menu`: a header with what is playing on now,
            // then the devices with a speaker icon and a check on the chosen one.
            // No exclusive-mode entry there: it lives in Settings (an entry with a
            // "+" when off and a check when on read as inverted here).
            let s = app.settings.lock().clone();
            let playing_on =
                if app.snap.output.is_empty() { crate::i18n::t("system_default").to_string() } else { app.snap.output.to_string() };
            let art = container(icon(Icon::VolumeUp, 17.0, theme::accent())).center(36).style(|_| container::Style {
                background: Some(super::wash::faded(theme::ink(0.07)).into()),
                border: iced::Border { radius: 10.0.into(), ..Default::default() },
                ..Default::default()
            });
            rows.push(header(art.into(), crate::i18n::t("output.menu_title").to_string(), playing_on));
            rows.push(sep());
            let devices = std::iter::once(None).chain(app.devices.iter().cloned().map(Some));
            for device in devices {
                let selected = device == s.output_device;
                let label = device.clone().unwrap_or_else(|| crate::i18n::t("system_default").to_string());
                rows.push(device_option(label, selected, Message::SetOutput(device, s.exclusive_mode, s.force_volume)));
            }
        }
    }
    rows
}

pub const SORT_ANCHOR: &str = "abyss-sort-button";

#[derive(Default)]
struct SortAnchor {
    bounds: Option<iced::Rectangle>,
    scroll: iced::Vector,
}

impl iced::advanced::widget::Operation<iced::Rectangle> for SortAnchor {
    fn traverse(&mut self, children: &mut dyn FnMut(&mut dyn iced::advanced::widget::Operation<iced::Rectangle>)) {
        if self.bounds.is_none() {
            children(self);
        }
    }

    fn scrollable(
        &mut self,
        id: Option<&iced::advanced::widget::Id>,
        _: iced::Rectangle,
        _: iced::Rectangle,
        translation: iced::Vector,
        _: &mut dyn iced::advanced::widget::operation::Scrollable,
    ) {
        if id == Some(&iced::advanced::widget::Id::new(super::pages::PAGE_SCROLL)) {
            self.scroll = translation;
        }
    }

    fn container(&mut self, id: Option<&iced::advanced::widget::Id>, bounds: iced::Rectangle) {
        if id == Some(&iced::advanced::widget::Id::new(SORT_ANCHOR)) {
            self.bounds = Some(bounds - self.scroll);
        }
    }

    fn finish(&self) -> iced::advanced::widget::operation::Outcome<iced::Rectangle> {
        use iced::advanced::widget::operation::Outcome;
        self.bounds.map_or(Outcome::None, Outcome::Some)
    }
}

pub(super) fn open_sort_at_button(section: &'static str) -> iced::Task<Message> {
    iced::advanced::widget::operate(SortAnchor::default()).map(move |bounds| Message::OpenSortMenu(section, bounds))
}

pub(super) fn sort_menu_origin(bounds: iced::Rectangle, window_height: f32, count: usize) -> Point {
    let height = menu_height(count, window_height);
    let below = bounds.y + bounds.height + 4.0;
    let y = if below + height + 12.0 <= window_height { below } else { bounds.y - height - 4.0 };
    Point::new(bounds.x, y)
}

fn menu_height(count: usize, window_height: f32) -> f32 {
    (count as f32 * 34.0 + 16.0).min(window_height - 24.0)
}

pub fn overlay<'a>(app: &'a App, at: Point, target: &'a MenuTarget) -> Element<'a, Message> {
    menu(app, at, target, None)
}

/// The menu that a click elsewhere just closed at `closed`, fading out over
/// [`super::motion::EXIT`]: a picture only (the click already went through).
pub fn ghost<'a>(app: &'a App, at: Point, target: &'a MenuTarget, closed: std::time::Instant) -> Element<'a, Message> {
    menu(app, at, target, Some(closed))
}

fn menu<'a>(app: &'a App, at: Point, target: &'a MenuTarget, closed: Option<std::time::Instant>) -> Element<'a, Message> {
    let entries = entries(app, target);
    // GPUI: the rich menus are 286 px (output 360) with 6 px under the last
    // option; the plain ones 240 px with 6 px above and below.
    let plain = matches!(target, MenuTarget::Sort(_) | MenuTarget::AddToPlaylist(_));
    let desired_w = match target {
        MenuTarget::Output => 360.0,
        _ if plain => PLAIN_W,
        _ => MENU_W,
    };
    let top = if plain || matches!(target, MenuTarget::AddAlbumToPlaylist(_) | MenuTarget::AddPlaylistToPlaylist(_) | MenuTarget::Output) {
        6.0
    } else {
        0.0
    };
    // Its real height: the entries, the padding and the 1 px edges.
    let est_h = entries.iter().map(|e| e.1).sum::<f32>() + top + 6.0 + 2.0;
    let rows: Vec<Element<'a, Message>> = entries.into_iter().map(|e| e.0).collect();
    let place = place_popup(at, desired_w, est_h, app.viewport, bar_top(app));
    let (x, width) = (place.x, place.width);
    let panel = container(scrollable(column(rows)).style(super::pages::scroll_style))
        .width(width)
        .max_height(place.max_height)
        .padding(iced::Padding { top, bottom: 6.0, ..Default::default() })
        .style(|_| container::Style { text_color: Some(theme::text()), ..Default::default() });
    let panel = super::liquid_glass::glass(panel, 12.0).optics(super::liquid_glass::Optics::POPOVER).shadow(theme::popover_shadow());
    let panel: Element<'a, Message> = match closed {
        // Leaving: faster than it came, and it no longer takes the pointer.
        Some(at) => super::wash::leave(panel, at, super::motion::EXIT),
        // A pane of liquid glass that fades in as GPUI's menus (`motion::enter`)
        // and grows from the corner at the pointer (a menu comes from where it
        // was asked for), over `CONTROL`: a small popover's 125-200 ms.
        None => iced::widget::opaque(super::wash::enter_from(panel, super::motion::CONTROL, pivot(at.x, x, width, place.anchor))),
    };
    let placed = match place.anchor {
        Anchor::Top(y) => pin(panel).x(x).y(y),
        // Grows upward from `bottom`: its real height, not the estimate, decides where its top lands.
        Anchor::Bottom(bottom) => pin(container(panel).height(bottom).align_y(iced::alignment::Vertical::Bottom)).x(x).y(0.0),
    };
    if closed.is_some() {
        return placed.into();
    }
    let back =
        mouse_area(Space::new().width(Length::Fill).height(Length::Fill)).on_press(Message::CloseMenu).on_right_press(Message::CloseMenu);
    stack![back, placed].width(Length::Fill).height(Length::Fill).into()
}

/// The corner of a menu at the pointer (`at_x`), for a menu `width` wide put
/// at `x`: it hangs from its top when it opens downward, rises from its
/// bottom when it opens upward.
fn pivot(at_x: f32, x: f32, width: f32, anchor: Anchor) -> super::wash::Pivot {
    let fx = if width > 0.0 { ((at_x - x) / width).clamp(0.0, 1.0) } else { 0.0 };
    super::wash::Pivot::new(fx, if matches!(anchor, Anchor::Bottom(_)) { 1.0 } else { 0.0 })
}

/// The top of the player bar, which menus never cover (the window's bottom in
/// the full-screen player, which has no bar).
fn bar_top(app: &App) -> f32 {
    if app.now_playing_open {
        app.viewport.height
    } else {
        app.viewport.height - theme::FRAME_GAP - theme::PLAYER_H
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Anchor {
    /// The menu's top edge, going down.
    Top(f32),
    /// The menu's bottom edge, going up.
    Bottom(f32),
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Placement {
    anchor: Anchor,
    max_height: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct PopupPlacement {
    x: f32,
    width: f32,
    anchor: Anchor,
    max_height: f32,
}

/// Horizontal + vertical popup placement: keeps every popup completely inside
/// the viewport for any anchor. When opening to the right of `at.x` would clip
/// the right edge, flips to the left of `at.x` so the popup does not cover the
/// button/anchor on its right; in very narrow windows clamps both `x` and `width`.
fn place_popup(at: Point, desired_w: f32, est_h: f32, viewport: iced::Size, bar_top: f32) -> PopupPlacement {
    const LEFT_MARGIN: f32 = 8.0;
    const RIGHT_MARGIN: f32 = 12.0;
    let avail_w = (viewport.width - LEFT_MARGIN - RIGHT_MARGIN).max(120.0);
    let width = desired_w.min(avail_w);
    let max_x = (viewport.width - width - RIGHT_MARGIN).max(LEFT_MARGIN);
    let x = if at.x >= LEFT_MARGIN && at.x + width + RIGHT_MARGIN <= viewport.width {
        at.x
    } else if at.x - width >= LEFT_MARGIN {
        (at.x - width).min(max_x)
    } else {
        at.x.clamp(LEFT_MARGIN, max_x)
    };
    let v = place_menu(at.y, est_h, viewport.height, bar_top);
    PopupPlacement { x, width, anchor: v.anchor, max_height: v.max_height }
}

/// Where a menu opened at height `y` (estimated `est_h` tall) goes: below the
/// pointer when it fits above the player bar, else above it (from the bar's
/// top when opened on the bar, as the volume's output menu), else wherever
/// there is more room, scrolling inside.
fn place_menu(y: f32, est_h: f32, window_h: f32, bar_top: f32) -> Placement {
    const MARGIN: f32 = 8.0;
    let floor = (bar_top - 6.0).min(window_h - 12.0).max(MARGIN + 40.0);
    let on_bar = y > floor;
    let clamped_y = y.max(MARGIN);
    let below = (floor - clamped_y).max(0.0);
    let up_from = if on_bar { floor } else { clamped_y };
    let above = (up_from - MARGIN).max(0.0);
    if !on_bar && est_h <= below {
        Placement { anchor: Anchor::Top(clamped_y), max_height: below }
    } else if est_h <= above {
        Placement { anchor: Anchor::Bottom(up_from), max_height: above }
    } else if est_h <= floor - MARGIN {
        // Fits neither side of the pointer but fits the window: slide it up
        // until it rests on the floor, whole, instead of scrolling a half.
        Placement { anchor: Anchor::Bottom(floor), max_height: floor - MARGIN }
    } else {
        // Taller than the window: as tall as it can be, scrolling inside.
        Placement { anchor: Anchor::Top(MARGIN), max_height: (floor - MARGIN).max(40.0) }
    }
}

#[cfg(test)]
mod placement_tests {
    use super::*;

    #[test]
    fn menus_open_below_the_pointer_when_they_fit() {
        let p = place_menu(100.0, 300.0, 900.0, 826.0);
        assert_eq!(p.anchor, Anchor::Top(100.0));
    }

    #[test]
    fn menus_near_the_bar_open_upward_instead_of_covering_it() {
        let p = place_menu(700.0, 300.0, 900.0, 826.0);
        assert_eq!(p.anchor, Anchor::Bottom(700.0));
    }

    #[test]
    fn menus_grow_from_the_corner_at_the_pointer() {
        let down = pivot(700.0, 700.0, 286.0, Anchor::Top(380.0));
        assert_eq!((down.x, down.y), (0.0, 0.0));
        // Pushed left by the window's edge: it still grows from the pointer.
        let pushed = pivot(1400.0, 1114.0, 286.0, Anchor::Bottom(820.0));
        assert_eq!((pushed.x, pushed.y), (1.0, 1.0));
    }

    #[test]
    fn a_menu_opened_on_the_bar_rises_from_its_top() {
        // Right click on the volume icon, inside the player bar.
        let p = place_menu(860.0, 200.0, 900.0, 826.0);
        assert_eq!(p.anchor, Anchor::Bottom(820.0));
        assert!(p.max_height <= 812.0);
    }

    #[test]
    fn popup_flips_left_of_right_edge_anchor_and_never_clips() {
        let vp = iced::Size::new(1440.0, 900.0);
        // Clicking More near the right edge of a playlist header.
        let p = place_popup(Point::new(1360.0, 260.0), MENU_W, 320.0, vp, 826.0);
        assert_eq!(p.width, MENU_W);
        assert_eq!(p.x, 1360.0 - MENU_W, "flips left of anchor instead of covering button to its right");
        assert!(p.x >= 8.0 && p.x + p.width <= vp.width - 12.0);

        // Anchor past the right edge clamps inside the right margin.
        let far_right = place_popup(Point::new(1500.0, 200.0), MENU_W, 200.0, vp, 826.0);
        assert!(far_right.x >= 8.0 && far_right.x + far_right.width <= vp.width - 12.0);

        // Anchor off the left edge clamps to the left margin.
        let far_left = place_popup(Point::new(-30.0, -10.0), MENU_W, 200.0, vp, 826.0);
        assert_eq!(far_left.x, 8.0);
        assert_eq!(far_left.anchor, Anchor::Top(8.0));

        // Narrow window shrinks popup width to fit cleanly within margins.
        let narrow = iced::Size::new(260.0, 500.0);
        let p_narrow = place_popup(Point::new(220.0, 100.0), 360.0, 200.0, narrow, 426.0);
        assert!(p_narrow.x >= 8.0 && p_narrow.x + p_narrow.width <= narrow.width - 12.0);
    }
}
