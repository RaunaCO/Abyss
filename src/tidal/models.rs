//! Data types for the TIDAL catalogue, parsed leniently from JSON.

use serde_json::Value;

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or_default().to_string()
}
fn opt_s(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(Value::as_str).filter(|x| !x.is_empty()).map(str::to_string)
}
fn u(v: &Value, k: &str) -> u64 {
    match v.get(k) {
        Some(Value::Number(n)) => n.as_u64().unwrap_or(0),
        Some(Value::String(x)) => x.parse().unwrap_or(0),
        _ => 0,
    }
}
fn tags(v: &Value) -> Vec<String> {
    v.get("mediaMetadata")
        .and_then(|m| m.get("tags"))
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_default()
}

/// Image URL from a TIDAL image id (`xxxxxxxx-xxxx-...`).
pub fn image_url(id: &str, size: u32) -> String {
    // Artwork of local files: a path, read from disk by the image loader.
    if id.starts_with("local:") || id.starts_with("http") {
        return id.to_string();
    }
    format!("https://resources.tidal.com/images/{}/{size}x{size}.jpg", id.replace('-', "/"))
}

/// High bit reserved for YouTube Music hashed ids (`LOCAL_BIT` uses bit 63, TIDAL ids sit below 2^62).
pub const YT_BIT: u64 = 1 << 62;

pub fn is_yt_id(id: u64) -> bool {
    (id & crate::local::LOCAL_BIT) == 0 && (id & YT_BIT) != 0
}

/// Deterministic 64-bit key for a YouTube Music string id (videoId / browseId / channelId).
pub fn yt_hash_id(raw: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in raw.as_bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    // Keep bit 63 clear (LOCAL_BIT) and set bit 62 (YT_BIT).
    (h & ((1u64 << 62) - 1)) | YT_BIT
}

/// Origin of a track, album, artist, or playlist.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    #[default]
    Tidal,
    Local,
    YtMusic,
}

impl Source {
    pub fn is_tidal(&self) -> bool {
        *self == Source::Tidal
    }
    pub fn is_local(&self) -> bool {
        *self == Source::Local
    }
    pub fn is_yt(&self) -> bool {
        *self == Source::YtMusic
    }
}

/// Generic identifier spanning TIDAL (`u64`), Local (`u64` with `LOCAL_BIT`), and YouTube Music (`String`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub enum ItemId {
    #[default]
    Empty,
    Tidal(u64),
    Local(u64),
    YtMusic(String),
    Virtual(u64),
}

impl ItemId {
    pub fn tidal(id: u64) -> Self {
        if id == 0 {
            Self::Empty
        } else {
            Self::Tidal(id)
        }
    }

    pub fn local(id: u64) -> Self {
        if id == 0 {
            Self::Empty
        } else {
            Self::Local(id)
        }
    }

    pub fn yt(id: impl Into<String>) -> Self {
        let s = id.into();
        if s.is_empty() {
            Self::Empty
        } else {
            Self::YtMusic(s)
        }
    }

    pub fn from_u64(id: u64) -> Self {
        if id == 0 {
            Self::Empty
        } else if crate::local::is_local_id(id) {
            Self::Local(id)
        } else if crate::overlay::is_virtual_album_id(id) || crate::overlay::is_virtual_artist_id(id) {
            Self::Virtual(id)
        } else {
            Self::Tidal(id)
        }
    }

    pub fn from_parts(id: u64, source: Source, source_id: Option<&str>) -> Self {
        if crate::overlay::is_virtual_album_id(id) || crate::overlay::is_virtual_artist_id(id) {
            return Self::Virtual(id);
        }
        if let Some(ext) = source_id.filter(|s| !s.is_empty()) {
            return Self::YtMusic(ext.to_string());
        }
        match source {
            Source::Local => Self::local(id),
            Source::YtMusic => Self::Empty,
            Source::Tidal => Self::from_u64(id),
        }
    }

    pub fn is_empty(&self) -> bool {
        matches!(self, Self::Empty)
    }

    pub fn source(&self) -> Source {
        match self {
            Self::Local(_) | Self::Virtual(_) => Source::Local,
            Self::YtMusic(_) => Source::YtMusic,
            Self::Tidal(_) | Self::Empty => Source::Tidal,
        }
    }

    pub fn is_local(&self) -> bool {
        matches!(self, Self::Local(_))
    }

    pub fn is_virtual(&self) -> bool {
        matches!(self, Self::Virtual(_))
    }

    pub fn is_yt(&self) -> bool {
        matches!(self, Self::YtMusic(_))
    }

    pub fn is_tidal(&self) -> bool {
        matches!(self, Self::Tidal(_))
    }

    pub fn tidal_id(&self) -> Option<u64> {
        match self {
            Self::Tidal(id) => Some(*id),
            _ => None,
        }
    }

    pub fn yt_id(&self) -> Option<&str> {
        match self {
            Self::YtMusic(s) => Some(s.as_str()),
            _ => None,
        }
    }

    /// Fast 64-bit cache/UI key matching `Track.id` / `Album.id` / `Artist.id`.
    pub fn to_u64(&self) -> u64 {
        match self {
            Self::Empty => 0,
            Self::Tidal(id) | Self::Local(id) | Self::Virtual(id) => *id,
            Self::YtMusic(s) => yt_hash_id(s),
        }
    }
}

impl From<u64> for ItemId {
    fn from(id: u64) -> Self {
        Self::from_u64(id)
    }
}

impl serde::Serialize for ItemId {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Empty => serializer.serialize_str(""),
            Self::Tidal(id) | Self::Local(id) | Self::Virtual(id) => serializer.serialize_str(&id.to_string()),
            Self::YtMusic(s) => serializer.serialize_str(&format!("yt:{s}")),
        }
    }
}

impl<'de> serde::Deserialize<'de> for ItemId {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl serde::de::Visitor<'_> for V {
            type Value = ItemId;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a u64 id or string item id")
            }
            fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<ItemId, E> {
                Ok(ItemId::from_u64(v))
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<ItemId, E> {
                if v.is_empty() || v == "0" {
                    Ok(ItemId::Empty)
                } else if let Some(yt) = v.strip_prefix("yt:") {
                    Ok(ItemId::yt(yt))
                } else if let Ok(n) = v.parse::<u64>() {
                    Ok(ItemId::from_u64(n))
                } else {
                    Ok(ItemId::yt(v))
                }
            }
        }
        deserializer.deserialize_any(V)
    }
}

/// Public TIDAL catalogue link.
pub fn share_url(kind: &str, id: &str) -> String {
    format!("https://tidal.com/browse/{kind}/{id}")
}

/// Public catalogue link for any source (`kind`: `"track"`, `"album"`, `"artist"`, `"playlist"`).
pub fn share_url_for(source: Source, kind: &str, id: &str) -> Option<String> {
    if id.is_empty() {
        return None;
    }
    match source {
        Source::Tidal => Some(share_url(kind, id)),
        Source::Local => None,
        Source::YtMusic => match kind {
            "track" => Some(format!("https://music.youtube.com/watch?v={id}")),
            "album" => Some(format!("https://music.youtube.com/browse/{id}")),
            "artist" => Some(format!("https://music.youtube.com/channel/{id}")),
            "playlist" => Some(format!("https://music.youtube.com/playlist?list={}", id.strip_prefix("VL").unwrap_or(id))),
            _ => None,
        },
    }
}

#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ArtistRef {
    pub id: u64,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<String>,
}

impl ArtistRef {
    fn parse(v: &Value) -> Self {
        Self { id: u(v, "id"), name: s(v, "name"), source_id: None }
    }

    pub fn yt(channel_id: Option<String>, name: String) -> Self {
        let source_id = channel_id.filter(|s| !s.is_empty());
        let id = source_id.as_deref().map(yt_hash_id).unwrap_or(0);
        Self { id, name, source_id }
    }

    pub fn item_id(&self) -> ItemId {
        if let Some(ext) = self.source_id.as_deref().filter(|s| !s.is_empty()) {
            ItemId::YtMusic(ext.to_string())
        } else {
            ItemId::from_u64(self.id)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AlbumRef {
    pub id: u64,
    pub title: String,
    pub cover: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<String>,
}

impl AlbumRef {
    pub fn yt(browse_id: Option<String>, title: String, cover: Option<String>) -> Self {
        let source_id = browse_id.filter(|s| !s.is_empty());
        let id = source_id.as_deref().map(yt_hash_id).unwrap_or(0);
        Self { id, title, cover, source_id }
    }

    pub fn item_id(&self) -> ItemId {
        if let Some(ext) = self.source_id.as_deref().filter(|s| !s.is_empty()) {
            ItemId::YtMusic(ext.to_string())
        } else {
            ItemId::from_u64(self.id)
        }
    }
}

/// Serializable so the play queue survives a restart (`crate::queue_store`).
/// Optional provider-native action metadata attached by a provider's parser
/// (never serialized when absent, keeping legacy JSON files and TIDAL/local tracks clean).
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TrackSourceMeta {
    /// True when this item is a video result (e.g. music video or user upload) rather than a catalogue track.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_video: bool,
    /// Provider token used to add this track to the user's library (distinct from liking).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library_add_token: Option<String>,
    /// Provider token used to remove this track from the user's library.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library_remove_token: Option<String>,
    /// Per-row playlist item identifier required to remove this row from a remote playlist (e.g. YT `setVideoId`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playlist_item_id: Option<String>,
    /// Explicit liked status reported by the provider row, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_liked: Option<bool>,
}

impl TrackSourceMeta {
    pub fn is_empty(&self) -> bool {
        !self.is_video
            && self.library_add_token.is_none()
            && self.library_remove_token.is_none()
            && self.playlist_item_id.is_none()
            && self.is_liked.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Track {
    pub id: u64,
    pub title: String,
    pub version: Option<String>,
    pub duration: u32,
    pub artists: Vec<ArtistRef>,
    pub album: Option<AlbumRef>,
    pub explicit: bool,
    pub track_number: u32,
    pub volume_number: u32,
    pub audio_quality: String,
    pub tags: Vec<String>,
    pub streamable: bool,
    /// When it was added to the list it is shown in (ISO 8601).
    pub added: Option<String>,
    pub bpm: Option<u32>,
    pub local_path: Option<std::path::PathBuf>,
    #[serde(default, skip_serializing_if = "Source::is_tidal")]
    pub source: Source,
    /// Provider-native string id (YouTube Music `videoId`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<String>,
    /// Provider-native action tokens and flags (library feedback tokens, playlist row id, video flag).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_meta: Option<TrackSourceMeta>,
}

impl Track {
    /// Take the "date added" from the list entry that wraps the track.
    pub fn with_added(mut self, entry: &Value) -> Self {
        self.added = entry.get("created").or_else(|| entry.get("dateAdded")).and_then(Value::as_str).map(str::to_string);
        self
    }

    pub fn effective_source(&self) -> Source {
        if self.local_path.is_some() {
            Source::Local
        } else if self.source == Source::YtMusic || self.source_id.is_some() || is_yt_id(self.id) {
            Source::YtMusic
        } else {
            self.source
        }
    }

    pub fn is_local(&self) -> bool {
        self.effective_source() == Source::Local
    }

    pub fn is_yt(&self) -> bool {
        self.effective_source() == Source::YtMusic
    }

    pub fn is_tidal(&self) -> bool {
        self.effective_source() == Source::Tidal
    }

    pub fn yt_video_id(&self) -> Option<&str> {
        self.is_yt().then_some(self.source_id.as_deref()).flatten().filter(|s| !s.is_empty())
    }

    pub fn is_video(&self) -> bool {
        self.source_meta.as_ref().is_some_and(|m| m.is_video)
    }

    pub fn library_add_token(&self) -> Option<&str> {
        self.source_meta.as_ref().and_then(|m| m.library_add_token.as_deref()).filter(|s| !s.is_empty())
    }

    pub fn library_remove_token(&self) -> Option<&str> {
        self.source_meta.as_ref().and_then(|m| m.library_remove_token.as_deref()).filter(|s| !s.is_empty())
    }

    pub fn playlist_item_id(&self) -> Option<&str> {
        self.source_meta.as_ref().and_then(|m| m.playlist_item_id.as_deref()).filter(|s| !s.is_empty())
    }

    pub fn item_id(&self) -> ItemId {
        ItemId::from_parts(self.id, self.effective_source(), self.source_id.as_deref())
    }

    pub fn share_url(&self) -> Option<String> {
        match self.effective_source() {
            Source::Tidal => share_url_for(Source::Tidal, "track", &self.id.to_string()),
            Source::YtMusic => self.yt_video_id().and_then(|vid| share_url_for(Source::YtMusic, "track", vid)),
            Source::Local => None,
        }
    }

    pub fn parse(v: &Value) -> Option<Self> {
        let id = u(v, "id");
        if id == 0 {
            return None;
        }
        let artists = v
            .get("artists")
            .and_then(Value::as_array)
            .map(|a| a.iter().map(ArtistRef::parse).collect())
            .or_else(|| v.get("artist").map(|a| vec![ArtistRef::parse(a)]))
            .unwrap_or_default();
        let album = v.get("album").filter(|a| a.is_object()).map(|a| AlbumRef {
            id: u(a, "id"),
            title: s(a, "title"),
            cover: opt_s(a, "cover"),
            source_id: None,
        });
        Some(Self {
            id,
            title: s(v, "title"),
            version: opt_s(v, "version"),
            duration: u(v, "duration") as u32,
            artists,
            album,
            explicit: v.get("explicit").and_then(Value::as_bool).unwrap_or(false),
            track_number: u(v, "trackNumber") as u32,
            volume_number: u(v, "volumeNumber").max(1) as u32,
            audio_quality: s(v, "audioQuality"),
            tags: tags(v),
            streamable: v.get("streamReady").and_then(Value::as_bool).unwrap_or(true)
                && v.get("allowStreaming").and_then(Value::as_bool).unwrap_or(true),
            added: None,
            local_path: None,
            bpm: v.get("bpm").and_then(Value::as_u64).filter(|b| *b > 0).map(|b| b as u32),
            source: Source::Tidal,
            source_id: None,
            source_meta: None,
        })
    }

    pub fn is_hires(&self) -> bool {
        self.tags.iter().any(|t| t == "HIRES_LOSSLESS")
    }

    pub fn display_title(&self) -> String {
        match &self.version {
            Some(v) => format!("{} ({v})", self.title),
            None => self.title.clone(),
        }
    }

    pub fn artist_names(&self) -> String {
        self.artists.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", ")
    }

    pub fn cover(&self, size: u32) -> Option<String> {
        if self.local_path.is_some() {
            if let Some(cover) = crate::local::track_cover(self.id) {
                return Some(cover);
            }
        }
        self.album.as_ref()?.cover.as_deref().map(|c| image_url(c, size))
    }
}

#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Album {
    pub id: u64,
    pub title: String,
    pub cover: Option<String>,
    pub artists: Vec<ArtistRef>,
    pub release_date: String,
    pub number_of_tracks: u32,
    pub duration: u32,
    pub kind: String,
    pub explicit: bool,
    pub tags: Vec<String>,
    pub copyright: String,
    pub source: Source,
    pub source_id: Option<String>,
}

impl Album {
    pub fn effective_source(&self) -> Source {
        if crate::overlay::is_virtual_album_id(self.id) {
            self.source
        } else if crate::local::is_local_id(self.id) {
            Source::Local
        } else if self.source == Source::YtMusic || self.source_id.is_some() || is_yt_id(self.id) {
            Source::YtMusic
        } else {
            self.source
        }
    }

    pub fn item_id(&self) -> ItemId {
        ItemId::from_parts(self.id, self.effective_source(), self.source_id.as_deref())
    }

    pub fn share_url(&self) -> Option<String> {
        if crate::overlay::is_virtual_album_id(self.id) {
            return None;
        }
        match self.effective_source() {
            Source::Tidal => share_url_for(Source::Tidal, "album", &self.id.to_string()),
            Source::YtMusic => self.source_id.as_deref().and_then(|bid| share_url_for(Source::YtMusic, "album", bid)),
            Source::Local => None,
        }
    }

    pub fn parse(v: &Value) -> Option<Self> {
        let id = u(v, "id");
        if id == 0 {
            return None;
        }
        let artists = v
            .get("artists")
            .and_then(Value::as_array)
            .map(|a| a.iter().map(ArtistRef::parse).collect())
            .or_else(|| v.get("artist").map(|a| vec![ArtistRef::parse(a)]))
            .unwrap_or_default();
        Some(Self {
            id,
            title: s(v, "title"),
            cover: opt_s(v, "cover"),
            artists,
            release_date: s(v, "releaseDate"),
            number_of_tracks: u(v, "numberOfTracks") as u32,
            duration: u(v, "duration") as u32,
            kind: s(v, "type"),
            explicit: v.get("explicit").and_then(Value::as_bool).unwrap_or(false),
            tags: tags(v),
            copyright: s(v, "copyright"),
            source: Source::Tidal,
            source_id: None,
        })
    }

    pub fn artist_names(&self) -> String {
        self.artists.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", ")
    }

    pub fn cover(&self, size: u32) -> Option<String> {
        self.cover.as_deref().map(|c| image_url(c, size))
    }

    pub fn year(&self) -> &str {
        self.release_date.get(..4).unwrap_or("")
    }
}

#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Artist {
    pub id: u64,
    pub name: String,
    pub picture: Option<String>,
    pub source: Source,
    pub source_id: Option<String>,
}

impl Artist {
    pub fn effective_source(&self) -> Source {
        if crate::overlay::is_virtual_artist_id(self.id) {
            self.source
        } else if crate::local::is_local_id(self.id) {
            Source::Local
        } else if self.source == Source::YtMusic || self.source_id.is_some() || is_yt_id(self.id) {
            Source::YtMusic
        } else {
            self.source
        }
    }

    pub fn item_id(&self) -> ItemId {
        ItemId::from_parts(self.id, self.effective_source(), self.source_id.as_deref())
    }

    pub fn share_url(&self) -> Option<String> {
        if crate::overlay::is_virtual_artist_id(self.id) {
            return None;
        }
        match self.effective_source() {
            Source::Tidal => share_url_for(Source::Tidal, "artist", &self.id.to_string()),
            Source::YtMusic => self.source_id.as_deref().and_then(|cid| share_url_for(Source::YtMusic, "artist", cid)),
            Source::Local => None,
        }
    }

    pub fn parse(v: &Value) -> Option<Self> {
        let id = u(v, "id");
        (id != 0).then(|| Self { id, name: s(v, "name"), picture: opt_s(v, "picture"), source: Source::Tidal, source_id: None })
    }

    pub fn picture(&self, size: u32) -> Option<String> {
        self.picture.as_deref().map(|c| image_url(c, size))
    }
}

#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Playlist {
    pub uuid: String,
    pub title: String,
    pub description: String,
    pub image: Option<String>,
    pub square_image: Option<String>,
    pub number_of_tracks: u32,
    pub duration: u32,
    pub creator: String,
    pub creator_id: u64,
    /// Provider-native creator/channel identifier when not numeric (e.g. YouTube `UC...`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creator_source_id: Option<String>,
    pub kind: String,
    pub source: Source,
    /// True when the signed-in user owns this playlist and can rename, delete, or edit its tracks.
    #[serde(default)]
    pub editable: bool,
}

impl Playlist {
    pub fn effective_source(&self) -> Source {
        if self.source == Source::YtMusic || self.uuid.starts_with("yt:") {
            Source::YtMusic
        } else if self.source == Source::Local || self.uuid.starts_with("abyss:") {
            Source::Local
        } else {
            self.source
        }
    }

    /// Identifier for navigating to the playlist creator's profile page, when known.
    pub fn creator_profile_id(&self) -> Option<ItemId> {
        match self.effective_source() {
            Source::Tidal if self.creator_id != 0 => Some(ItemId::Tidal(self.creator_id)),
            Source::YtMusic => self.creator_source_id.as_deref().filter(|s| !s.is_empty()).map(ItemId::yt),
            _ => None,
        }
    }

    pub fn parse(v: &Value) -> Option<Self> {
        let uuid = s(v, "uuid");
        if uuid.is_empty() {
            return None;
        }
        let creator = v.get("creator").cloned().unwrap_or(Value::Null);
        let mut creator_name = s(&creator, "name");
        if creator_name.is_empty() {
            creator_name = if s(v, "type") == "EDITORIAL" { "TIDAL".into() } else { String::new() };
        }
        Some(Self {
            uuid,
            title: s(v, "title"),
            description: s(v, "description"),
            image: opt_s(v, "image"),
            square_image: opt_s(v, "squareImage"),
            number_of_tracks: u(v, "numberOfTracks") as u32,
            duration: u(v, "duration") as u32,
            creator: creator_name,
            creator_id: u(&creator, "id"),
            creator_source_id: None,
            kind: s(v, "type"),
            source: Source::Tidal,
            // Ownership requires comparing `creator_id` against the signed-in user id;
            // `type == "USER"` is also true for other people's public playlists.
            editable: false,
        })
    }

    /// Parse one wrapper item from TIDAL's `/users/{uid}/playlistsAndFavoritePlaylists`.
    /// Saved playlists created by other users (or editorial) are never marked editable.
    pub fn parse_library_item(item: &Value, signed_in_uid: u64) -> Option<Self> {
        let mut pl = Self::parse(item.get("playlist")?)?;
        let wrapper_type = s(item, "type");
        let is_fav = wrapper_type.eq_ignore_ascii_case("USER_FAVORITE") || wrapper_type.eq_ignore_ascii_case("FAVORITE");
        pl.editable = !is_fav
            && ((signed_in_uid != 0 && pl.creator_id == signed_in_uid)
                || (pl.creator_id == 0 && wrapper_type.eq_ignore_ascii_case("USER_CREATED")));
        Some(pl)
    }

    pub fn cover(&self, size: u32) -> Option<String> {
        if let Some(url) = self.image.as_deref().filter(|i| i.starts_with("http")) {
            return Some(url.to_string());
        }
        if let Some(sq) = &self.square_image {
            let sz = [160, 320, 480, 640, 750, 1080].into_iter().find(|&x| x >= size).unwrap_or(1080);
            return Some(format!("https://resources.tidal.com/images/{}/{sz}x{sz}.jpg", sq.replace('-', "/")));
        }
        self.image.as_deref().map(|i| format!("https://resources.tidal.com/images/{}/480x320.jpg", i.replace('-', "/")))
    }
}

/// Public profile of a user / channel on a source, with their public playlists.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct UserProfile {
    pub id: ItemId,
    pub source: Source,
    pub name: String,
    pub picture: Option<String>,
    pub playlists: Vec<Playlist>,
}

impl UserProfile {
    pub fn avatar(&self, size: u32) -> Option<String> {
        self.picture.as_deref().map(|p| image_url(p, size))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Mix {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub image: Option<String>,
}

impl Mix {
    pub fn parse(v: &Value) -> Option<Self> {
        let id = s(v, "id");
        if id.is_empty() {
            return None;
        }
        let images = v.get("images");
        let image = ["MEDIUM", "LARGE", "SMALL"].iter().find_map(|k| images?.get(*k)?.get("url")?.as_str().map(str::to_string));
        Some(Self { id, title: s(v, "title"), subtitle: s(v, "subTitle"), image })
    }
}

impl Mix {
    /// A mix as the home feed describes it (v2 API: text infos and image list).
    pub fn parse_feed(v: &Value) -> Option<Self> {
        let id = s(v, "id");
        if id.is_empty() {
            return None;
        }
        let text = |k: &str| v.get(k).and_then(|t| t.get("text")).and_then(Value::as_str).unwrap_or("").to_string();
        let images = v.get("mixImages").and_then(Value::as_array);
        let image = ["MEDIUM", "LARGE", "SMALL"].iter().find_map(|size| {
            images?.iter().find(|i| i.get("size").and_then(Value::as_str) == Some(*size))?.get("url")?.as_str().map(str::to_string)
        });
        Some(Self { id, title: text("titleTextInfo"), subtitle: text("subtitleTextInfo"), image })
    }
}

/// One card in a horizontal row (home page, artist page, ...).
#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    Album(Album),
    Playlist(Playlist),
    Artist(Artist),
    Mix(Mix),
    Track(Track),
    /// A link to an editorial page (genre, mood, decade...).
    Link(Link),
    /// A featured promotion with its category label.
    Promo(Promo),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Link {
    pub title: String,
    /// Page name for `/pages/{path}`.
    pub path: String,
    pub icon: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Promo {
    pub label: String,
    pub title: String,
    pub subtitle: String,
    pub image: Option<String>,
    pub kind: String,
    pub target: String,
}

impl Promo {
    pub fn image_url(&self) -> Option<String> {
        self.image.as_ref().map(|i| format!("https://resources.tidal.com/images/{}/550x400.jpg", i.replace('-', "/")))
    }
}

impl Item {
    pub fn parse_typed(kind: &str, v: &Value) -> Option<Self> {
        match kind {
            "ALBUM" | "ALBUM_LIST" => Album::parse(v).map(Item::Album),
            "PLAYLIST" | "PLAYLIST_LIST" | "USER_PLAYLIST" => Playlist::parse(v).map(Item::Playlist),
            "ARTIST" | "ARTIST_LIST" => Artist::parse(v).map(Item::Artist),
            "MIX" | "MIX_LIST" => Mix::parse(v).map(Item::Mix),
            "TRACK" | "TRACK_LIST" => Track::parse(v).map(Item::Track),
            _ => None,
        }
    }
}

/// How a row is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKind {
    Cards,
    /// Rounded chips (genres, moods, decades).
    Chips,
    /// Plain links with an icon.
    Links,
    /// Big promotion cards with a category label.
    Featured,
    /// The 3x2 grid of quick links at the top of "For you".
    Shortcuts,
}

/// A titled row of items.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub title: String,
    pub items: Vec<Item>,
    pub kind: RowKind,
}

#[derive(Debug, Clone, Default)]
pub struct SearchResults {
    pub top: Option<Item>,
    pub tracks: Vec<Track>,
    pub videos: Vec<Track>,
    pub albums: Vec<Album>,
    pub artists: Vec<Artist>,
    pub playlists: Vec<Playlist>,
}

/// Where the audio of a track comes from.
#[derive(Debug, Clone)]
pub enum StreamSource {
    /// One progressive file (FLAC or MP4/AAC).
    Single(String),
    /// DASH: init segment followed by media segments, fragmented MP4.
    Segments(Vec<String>),
}

#[derive(Debug, Clone)]
pub struct StreamInfo {
    pub source: StreamSource,
    /// DASH only: seconds per media segment, used to jump straight to a position.
    pub seg_secs: Vec<f64>,
    pub codec: String,
    pub audio_quality: String,
    pub bit_depth: Option<u32>,
    pub sample_rate: Option<u32>,
    /// Loudness normalisation: gain in dB and sample peak (linear) of the track.
    pub replay_gain: Option<f32>,
    pub peak: Option<f32>,
    /// Fetches fresh signed links for the same stream when these expire.
    pub renew: Option<Renewer>,
}

/// Callback that resolves the same stream again (new signed URLs).
#[derive(Clone)]
pub struct Renewer(pub crate::audio::stream::Renew);

impl std::fmt::Debug for Renewer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Renewer")
    }
}

impl StreamInfo {
    /// Text for the quality badge, e.g. "24-BIT 96 kHz FLAC".
    pub fn detail(&self) -> String {
        let mut parts = Vec::new();
        if let Some(b) = self.bit_depth {
            parts.push(crate::i18n::text("audio.bit_depth", &[b.to_string()]));
        }
        if let Some(r) = self.sample_rate {
            let khz = r as f32 / 1000.0;
            parts.push(if khz.fract() == 0.0 {
                crate::i18n::text("khz", &[format!("{khz:.0}")])
            } else {
                crate::i18n::text("khz", &[format!("{khz:.1}")])
            });
        }
        parts.push(self.codec.to_uppercase());
        parts.join(" ")
    }

    pub fn tier(&self) -> &'static str {
        match self.audio_quality.as_str() {
            "HI_RES_LOSSLESS" | "HI_RES" => "MAX",
            "LOSSLESS" => "HIGH",
            _ => "LOW",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yt_hash_ids_are_disjoint_from_local_and_tidal() {
        let id = yt_hash_id("IluRBvnYMoY");
        assert!(is_yt_id(id));
        assert!(!crate::local::is_local_id(id));
        assert_eq!(id, yt_hash_id("IluRBvnYMoY"));
        assert_ne!(id, yt_hash_id("ajGKWk0auOc"));
        assert!(!is_yt_id(123_456_789));
        assert!(!is_yt_id(crate::local::LOCAL_BIT | 42));
    }

    #[test]
    fn item_id_round_trips_legacy_u64_and_yt_strings() {
        let legacy: ItemId = serde_json::from_str("12345").unwrap();
        assert_eq!(legacy, ItemId::Tidal(12345));
        let zero: ItemId = serde_json::from_str("0").unwrap();
        assert_eq!(zero, ItemId::Empty);

        let local_raw = crate::local::LOCAL_BIT | 99;
        let local_id: ItemId = serde_json::from_str(&local_raw.to_string()).unwrap();
        assert_eq!(local_id, ItemId::Local(local_raw));

        let yt = ItemId::yt("MPREb_K8qWMWVqXGi");
        let encoded = serde_json::to_string(&yt).unwrap();
        assert_eq!(encoded, "\"yt:MPREb_K8qWMWVqXGi\"");
        let decoded: ItemId = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, yt);
        assert!(is_yt_id(decoded.to_u64()));
    }

    #[test]
    fn legacy_local_track_without_source_field_resolves_to_local() {
        let json = r#"{"id":9223372036854775809,"title":"Local Song","streamable":true,"local_path":"C:/music/a.flac"}"#;
        let track: Track = serde_json::from_str(json).unwrap();
        assert_eq!(track.effective_source(), Source::Local);
        assert!(track.is_local());
        assert!(!track.is_tidal());
    }

    #[test]
    fn yt_track_round_trips_with_source_and_share_url() {
        let t = Track {
            id: yt_hash_id("IluRBvnYMoY"),
            title: "Give Life Back to Music".into(),
            duration: 283,
            streamable: true,
            source: Source::YtMusic,
            source_id: Some("IluRBvnYMoY".into()),
            ..Default::default()
        };
        let encoded = serde_json::to_string(&t).unwrap();
        assert!(encoded.contains("\"yt_music\""));
        let back: Track = serde_json::from_str(&encoded).unwrap();
        assert_eq!(back, t);
        assert_eq!(back.effective_source(), Source::YtMusic);
        assert_eq!(back.yt_video_id(), Some("IluRBvnYMoY"));
        assert_eq!(back.share_url().as_deref(), Some("https://music.youtube.com/watch?v=IluRBvnYMoY"));
    }

    #[test]
    fn tidal_playlist_ownership_distinguishes_own_other_saved_and_editorial() {
        let me = 42u64;
        let own = serde_json::json!({
            "type": "USER_CREATED",
            "playlist": {
                "uuid": "pl-own",
                "title": "My Mix",
                "type": "USER",
                "creator": { "id": 42, "name": "Me" }
            }
        });
        let other_public = serde_json::json!({
            "uuid": "pl-other",
            "title": "Someone Else's Mix",
            "type": "USER",
            "creator": { "id": 99, "name": "Alice" }
        });
        let saved_other = serde_json::json!({
            "type": "USER_FAVORITE",
            "playlist": other_public.clone()
        });
        let editorial = serde_json::json!({
            "type": "USER_FAVORITE",
            "playlist": {
                "uuid": "pl-ed",
                "title": "TIDAL Rising",
                "type": "EDITORIAL",
                "creator": { "id": 0 }
            }
        });

        let p_own = Playlist::parse_library_item(&own, me).unwrap();
        assert!(p_own.editable, "own playlist must be editable");
        assert_eq!(p_own.creator_profile_id(), Some(ItemId::Tidal(42)));

        let p_other = Playlist::parse(&other_public).unwrap();
        assert!(!p_other.editable, "raw USER playlist must not default to editable");
        assert_eq!(p_other.creator_profile_id(), Some(ItemId::Tidal(99)));

        let p_saved_other = Playlist::parse_library_item(&saved_other, me).unwrap();
        assert!(!p_saved_other.editable, "saved playlist from another user must not be editable");

        let p_ed = Playlist::parse_library_item(&editorial, me).unwrap();
        assert!(!p_ed.editable, "editorial playlist must not be editable");
        assert_eq!(p_ed.creator_profile_id(), None);
    }
}
