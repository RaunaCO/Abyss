//! The bottom bar, laid out like the official app: track info with like and
//! menu on the left; shuffle / previous / play / next / repeat with the time
//! and progress line below them in the centre; queue, lyrics, volume and the
//! full-screen button on the right. `controls` is shared with Now Playing.

use iced::widget::{button, column, container, mouse_area, row, slider, text};
use iced::{alignment, Alignment, Border, Color, Element, Length, Shadow, Vector};

use super::icons::Icon;
use super::widgets::{cover, explicit_badge, fmt_time, icon_button, line, stars};
use super::{theme, App, Drag, MenuTarget, Message, NpTab};
use crate::config::Repeat;
use crate::shared::Page;

pub fn view(app: &App) -> Element<'_, Message> {
    let width = app.viewport.width - 2.0 * theme::FRAME_GAP;
    let compact = width < 1150.0;
    let wing = (width * 0.28).min(400.0);
    let now = app.now.as_ref().map(|n| n.track.clone());
    let left: Element<'_, Message> = match now {
        None => super::widgets::panel_heading(Icon::Track, crate::i18n::t("nothing_playing"), None),
        Some(track) => {
            let fav = app.fav_ids.contains(&track.id);
            let caps = app.providers.capabilities_for(track.effective_source(), &app.settings.lock());
            let has_badge = app.providers.for_track(&track).badge_label().is_some();
            let yt_ad = caps.external_player && app.ytmusic.snapshot().is_ad;
            let album_id = track.album.as_ref().map(|a| a.item_id()).filter(|id| !id.is_empty());
            let artist_id = track.artists.first().map(|a| a.item_id()).filter(|id| !id.is_empty());
            let link = |s: String, size: f32, color: Color, bold: bool, target: Option<Page>| -> Element<'_, Message> {
                let t = line(s, size, color);
                let t = if bold { t.font(super::widgets::bold()) } else { t };
                match target {
                    Some(p) => mouse_area(super::wash::track(t.brighten_on_hover(theme::text())))
                        .on_press(Message::Navigate(p))
                        .interaction(iced::mouse::Interaction::Pointer)
                        .into(),
                    None => t.into(),
                }
            };
            let album = track.album.as_ref().map(|a| a.title.clone()).filter(|t| !t.trim().is_empty());
            let artists = track.artist_names();
            let sub = row![]
                .push(album.map(|a| link(a, 11.0, theme::text_secondary(), false, album_id.clone().map(Page::Album))))
                .push((track.album.is_some() && !artists.is_empty()).then(|| text("·").size(11).color(theme::text_secondary())))
                .push(link(artists, 11.0, theme::text_secondary(), false, artist_id.map(Page::Artist)))
                .spacing(5)
                .align_y(Alignment::Center);
            // A long title leaves room for the explicit badge (else the "…"
            // title squeezes it to a sliver), as the track rows do.
            let name = link(track.display_title(), 12.0, theme::text(), true, album_id.map(Page::Album));
            let is_video = track.is_video();
            let reserve =
                (if has_badge { 68.0 } else { 0.0 }) + (if is_video { 48.0 } else { 0.0 }) + (if track.explicit { 20.0 } else { 0.0 });
            let name = if reserve > 0.0 { super::widgets::leave_room(name, reserve) } else { name };
            let title = row![name]
                .push(track.explicit.then(explicit_badge))
                .push(is_video.then(super::widgets::video_badge))
                .push(super::widgets::source_badge(track.effective_source()))
                .push(yt_ad.then(|| super::widgets::badge(crate::i18n::t("ytmusic.ad_playing"), theme::gold(), theme::gold_bg())))
                .spacing(6)
                .align_y(Alignment::Center);
            // GPUI `heart_scale`: the heart pops after a like (paint scale, drawn per frame).
            let pop = app.heart_pop.filter(|(id, _)| *id == track.id).map(|(_, at)| at);
            // GPUI: a new track slides its title in, once per track
            // (`opacity(0.7 + 0.3 t).left((1 - t) * 3)` over `FAST`).
            let names = super::wash::appear(column![title, sub].spacing(3).width(Length::Fill), super::motion::FAST, track.id, 0.7, 3.0);
            // The cover opens the cover itself, full size (not the full-screen player).
            let big = track.cover(1280).or_else(|| track.cover(640)).unwrap_or_default();
            let art = super::widgets::cover_gesture(
                crossfaded_cover(track.cover(160), 42.0),
                42.0,
                super::widgets::cover_radius(42.0),
                Message::OpenCover(big),
            );
            let can_like = caps.like_track;
            row![art, names]
                .push(can_like.then(|| {
                    super::widgets::glyph_button(
                        super::widgets::soft_glyph(
                            if fav { Icon::HeartFilled } else { Icon::Heart },
                            15.0,
                            if fav { theme::text() } else { theme::text_secondary() },
                        )
                        .pop(pop),
                        15.0,
                        Message::ToggleFavorite(track.clone()),
                    )
                }))
                .push(icon_button(Icon::More, 15.0, theme::text_secondary(), Message::OpenMenu(MenuTarget::Track(track.clone()))))
                // Local files are rated like any track (the rows show their stars too).
                .push((!compact && app.settings.lock().show_ratings).then(|| stars(app, track.id, false)))
                .spacing(10)
                .align_y(Alignment::Center)
                .into()
        }
    };
    let bar = row![container(left).width(wing), controls(app, false, width)]
        .spacing(if compact { 10 } else { 18 })
        .align_y(Alignment::Center)
        .padding([0, 16])
        .height(theme::PLAYER_H);
    let palette = app.palette.now();
    let lights = app.now.as_ref().and_then(|n| n.track.cover(640)).and_then(|_| palette.try_into().ok());
    super::liquid_glass::glass(bar.width(Length::Fill), theme::PANEL_R - 1.0).player_bar(lights).into()
}

/// How long the volume's percentage stays up after it changed.
pub const VOLUME_TIP: std::time::Duration = std::time::Duration::from_millis(1100);

/// A thin slider: 4 px line, a knob `knob` px wide shown while hovered or
/// dragged, in a hit area `height` px tall (GPUI: progress 20 / 12, volume 14 / 10).
fn line_slider<'a>(
    value: f32,
    on_change: impl Fn(f32) -> Message + 'a,
    on_release: Message,
    dragging: bool,
    height: f32,
    knob: f32,
) -> iced::widget::Slider<'a, f32, Message> {
    slider(0.0..=1.0, value.clamp(0.0, 1.0), on_change).step(0.0005_f32).on_release(on_release).height(height).style(move |_, status| {
        let active = dragging || !matches!(status, slider::Status::Active);
        slider::Style {
            rail: slider::Rail {
                // Over the glass bar GPUI's opaque `active` greys vanish: an
                // ink of the text colour keeps the empty rail readable on any backdrop.
                backgrounds: (theme::text().into(), theme::ink(if active { 0.26 } else { 0.18 }).into()),
                width: 4.0,
                border: Border { radius: 2.0.into(), ..Default::default() },
            },
            handle: slider::Handle {
                shape: slider::HandleShape::Circle { radius: if active { knob / 2.0 } else { 0.0 } },
                background: theme::text().into(),
                border_width: 0.0,
                border_color: Color::TRANSPARENT,
            },
        }
    })
}

/// Shared playback controls.
pub fn controls(app: &App, over_fullscreen: bool, width: f32) -> Element<'_, Message> {
    let compact = width < 1150.0;
    let wing = (width * 0.28).min(400.0);
    let duration = app.duration().max(0.0);
    let position =
        if app.drag == Some(Drag::Progress) { app.drag_value as f64 * duration } else { app.display_position().clamp(0.0, duration) };
    let frac = if duration > 0.0 { (position / duration) as f32 } else { 0.0 };
    let playing = app.now.is_some() && !app.snap.paused && !app.ended;
    // While music plays the ambient drift never comes to rest (`motion::AMBIENT_IDLE`).
    super::motion::note_playing(app.is_playing());
    let shuffle_color = if app.shuffle { theme::accent() } else { theme::text_secondary() };
    let repeat_icon = if app.repeat == Repeat::One { Icon::RepeatOne } else { Icon::Repeat };
    let repeat_color = if app.repeat == Repeat::Off { theme::text_secondary() } else { theme::accent() };
    let big = over_fullscreen;
    let pp = if big { 52.0 } else { 38.0 };
    // GPUI: play and pause dissolve into each other and the glyph sinks and
    // springs back on click (`haptics::press_spring`).
    let glyph =
        super::icons::glyph(if playing { Icon::PauseRound } else { Icon::PlayRound }, if big { 28.0 } else { 24.0 }, theme::button_text())
            .swap()
            .scale(|p| p.pulse);
    let play = button(container(glyph).center(pp))
        .padding(0)
        .style(move |_, _| {
            let phase = super::wash::phase();
            let fill = theme::lerp(theme::button(), theme::button_hover(), phase.hover);
            button::Style {
                background: Some(theme::lerp(fill, theme::button_pressed(), phase.press).into()),
                border: Border { radius: (pp / 2.0).into(), ..Default::default() },
                shadow: Shadow { color: Color { a: 0.25, ..Color::BLACK }, offset: Vector::new(0.0, 2.0), blur_radius: 8.0 },
                ..Default::default()
            }
        })
        .on_press(Message::TogglePlay);
    let play = super::wash::track(play).pulse();
    use super::widgets::transport_button;
    let transport = row![
        transport_button(Icon::Shuffle, 15.0, shuffle_color, Message::ToggleShuffle),
        transport_button(Icon::Prev, 18.0, theme::text(), Message::Prev),
        play,
        transport_button(Icon::Next, 18.0, theme::text(), Message::Next),
        transport_button(repeat_icon, 15.0, repeat_color, Message::CycleRepeat),
    ]
    .spacing(if big {
        18
    } else if compact {
        5
    } else {
        9
    })
    .align_y(Alignment::Center);
    let progress =
        mouse_area(line_slider(frac, Message::ProgressDrag, Message::ProgressRelease, app.drag == Some(Drag::Progress), 20.0, 12.0))
            .on_scroll(|delta| {
                let dy = match delta {
                    iced::mouse::ScrollDelta::Lines { y, .. } => y,
                    iced::mouse::ScrollDelta::Pixels { y, .. } => y / 40.0,
                };
                Message::SeekBy(5.0 * dy.signum() as f64)
            });
    let time = row![
        container(text(fmt_time(position)).size(10.5).color(theme::text_secondary())).width(34).align_x(alignment::Horizontal::Right),
        container(progress).width(Length::Fill),
        container(text(fmt_time(duration)).size(10.5).color(theme::text_secondary())).width(34),
    ]
    .spacing(10)
    .align_y(Alignment::Center);
    let time = container(time).max_width(580);
    let center = if big {
        column![time, transport].spacing(12).align_x(Alignment::Center).width(Length::Fill)
    } else {
        column![transport, time].spacing(1).align_x(Alignment::Center).width(Length::Fill)
    };

    let vol = if app.muted { 0.0 } else { app.volume };
    let volume = mouse_area(
        container(line_slider(vol, Message::VolumeDrag, Message::VolumeRelease, app.drag == Some(Drag::Volume), 14.0, 10.0)).width(84),
    )
    .on_scroll(|delta| {
        let dy = match delta {
            iced::mouse::ScrollDelta::Lines { y, .. } => y,
            iced::mouse::ScrollDelta::Pixels { y, .. } => y / 12.0,
        };
        Message::VolumeStep(dy.signum() * 0.01)
    });
    // GPUI's bar toggles: the hover colour fades over the rest one (85 %),
    // the glyph grows 6 % under the pointer and sinks 9 % while held.
    let toggle = |i: Icon, on: bool, msg: Message| -> Element<'_, Message> {
        let g = super::icons::glyph(i, 16.0, if on { theme::accent() } else { theme::text_secondary() })
            .swap()
            .scale(|p| 1.0 + 0.06 * p.hover - 0.09 * p.press);
        let b = button(container(g).center(30)).padding(0).style(|_, _| button::Style::default()).on_press(msg);
        let rest = if on { theme::elevated() } else { theme::with_alpha(theme::elevated(), 0.0) };
        super::wash::surface(b, move |p| super::wash::Look {
            background: Some(super::wash::mix(rest, theme::hover(), p.hover * 0.85).into()),
            border: Border { radius: 8.0.into(), ..Default::default() },
            ..Default::default()
        })
        .into()
    };
    // While the volume changes (dragged or scrolled) its percentage floats
    // over the slider in a tooltip's bubble, for `VOLUME_TIP` after the change.
    let show_pct = app.drag == Some(Drag::Volume) || app.volume_tip.is_some_and(|at| at.elapsed() < VOLUME_TIP);
    let volume: Element<'_, Message> = if show_pct {
        let pct = crate::i18n::text("format.percent", &[format!("{}", (vol * 100.0).round() as i32)]);
        // Over the slider's knob, kept inside the slider's width.
        let bubble = container(super::widgets::tip_bubble(pct)).center_x(Length::Fill).height(30).align_y(alignment::Vertical::Center);
        let bubble = iced::widget::float(bubble).translate(|_, _| Vector::new(0.0, -32.0));
        iced::widget::stack![container(volume).height(30).align_y(alignment::Vertical::Center), bubble].width(84).into()
    } else {
        container(volume).height(30).align_y(alignment::Vertical::Center).into()
    };
    // As GPUI, every toggle names itself in a tooltip.
    let right = row![
        tip_above(
            toggle(Icon::Queue, if big { app.np_tab == NpTab::Queue } else { app.show_queue }, Message::ToggleQueue),
            crate::i18n::t("queue"),
        ),
        tip_above(
            toggle(Icon::Lyrics, if big { app.np_tab == NpTab::Lyrics } else { app.show_lyrics }, Message::ToggleLyrics),
            crate::i18n::t("lyrics"),
        ),
        mouse_area(icon_button(
            if vol <= 0.001 { Icon::VolumeOff } else { Icon::VolumeUp },
            16.0,
            theme::text_secondary(),
            Message::ToggleMute
        ))
        .on_right_press(Message::OpenMenu(MenuTarget::Output)),
        volume,
        tip_above(
            toggle(if big { Icon::ExitFullscreen } else { Icon::Fullscreen }, big, Message::ToggleNowPlaying),
            if big { crate::i18n::t("exit_full_screen_esc") } else { crate::i18n::t("full_screen") },
        ),
    ]
    .spacing(4)
    .align_y(Alignment::Center);
    if big {
        column![center, container(right).width(Length::Fill).align_x(alignment::Horizontal::Center)].spacing(16).width(Length::Fill).into()
    } else {
        row![container(center).width(Length::Fill), container(right).width(wing).align_x(alignment::Horizontal::Right)]
            .spacing(if compact { 10 } else { 18 })
            .align_y(Alignment::Center)
            .width(Length::Fill)
            .into()
    }
}

/// A toggle's name over it: the bar sits at the window's bottom edge, where a
/// tooltip below would be pushed back up over the button it names.
fn tip_above<'a>(content: impl Into<Element<'a, Message>>, label: &'a str) -> Element<'a, Message> {
    iced::widget::tooltip(content, super::widgets::tip_bubble(label), iced::widget::tooltip::Position::Top)
        .padding(0)
        .gap(6)
        .delay(std::time::Duration::from_millis(450))
        .into()
}

// ------------------------------------------------------------------ cover

/// The bar's cover, cross-fading from the previous track's: on a skip the
/// old cover holds until the new one has arrived (at most [`HOLD`]), then
/// fades out over it in [`super::motion::COVER_FADE`], instead of blinking to
/// the note placeholder for the frames the new artwork takes to load.
/// Skipping several tracks fast fades from the cover that is on screen,
/// never stacking.
fn crossfaded_cover<'a>(url: Option<String>, size: f32) -> Element<'a, Message> {
    let side = super::images::snap(size);
    let ready = url.as_deref().and_then(|u| super::images::sized(u, side, side));
    Element::new(CoverFade { child: cover(url.clone(), size, false), url, ready, side })
}

/// How long the previous cover waits for the new one before giving way.
const HOLD: std::time::Duration = std::time::Duration::from_millis(600);

type Handle = iced::widget::image::Handle;

struct CoverFade<'a> {
    child: Element<'a, Message>,
    url: Option<String>,
    ready: Option<Handle>,
    side: f32,
}

#[derive(Default)]
struct Fading {
    /// The URL the child draws, and its image once it has one.
    url: Option<String>,
    shown: Option<Handle>,
    /// The cover being faded out, and since when the new one is waiting.
    previous: Option<Handle>,
    changed: Option<std::time::Instant>,
    /// When the new cover arrived and the fade-out began.
    fading: Option<std::time::Instant>,
}

impl Fading {
    /// Opacity of the previous cover over the new one at `now` (0 when none).
    fn veil(&self, now: std::time::Instant) -> f32 {
        use super::motion::{ease_out, progress, COVER_FADE};
        if self.previous.is_none() {
            return 0.0;
        }
        match (self.fading, self.changed) {
            (Some(at), _) => 1.0 - ease_out(progress(at, now, COVER_FADE)),
            // Still waiting for the new artwork: hold the old one, then let it go.
            (None, Some(at)) if now.saturating_duration_since(at) < HOLD => 1.0,
            (None, Some(at)) => 1.0 - ease_out(progress(at + HOLD, now, COVER_FADE)),
            (None, None) => 0.0,
        }
    }

    /// The view now shows `url`, drawn with `ready` once it has loaded.
    fn see(&mut self, url: &Option<String>, ready: &Option<Handle>, now: std::time::Instant) {
        if *url != self.url {
            // What is on screen right now fades out: the old cover while it
            // still mostly covers the new one, else the new one (no stacking).
            let on_screen = if self.veil(now) > 0.5 { self.previous.clone() } else { None };
            self.previous = on_screen.or_else(|| self.shown.clone());
            self.url = url.clone();
            self.shown = None;
            self.changed = Some(now);
            self.fading = None;
        }
        if self.shown.is_none() {
            if let Some(h) = ready {
                self.shown = Some(h.clone());
                if self.changed.is_some() && self.fading.is_none() {
                    self.fading = Some(now);
                }
            }
        }
    }
}

impl iced::advanced::Widget<Message, iced::Theme, iced::Renderer> for CoverFade<'_> {
    fn tag(&self) -> iced::advanced::widget::tree::Tag {
        iced::advanced::widget::tree::Tag::of::<Fading>()
    }

    fn state(&self) -> iced::advanced::widget::tree::State {
        // The first cover just appears (with its own fade-in on first load).
        iced::advanced::widget::tree::State::new(Fading { url: self.url.clone(), shown: self.ready.clone(), ..Default::default() })
    }

    fn children(&self) -> Vec<iced::advanced::widget::Tree> {
        vec![iced::advanced::widget::Tree::new(&self.child)]
    }

    fn diff(&self, tree: &mut iced::advanced::widget::Tree) {
        tree.state.downcast_mut::<Fading>().see(&self.url, &self.ready, std::time::Instant::now());
        tree.diff_children(std::slice::from_ref(&self.child));
    }

    fn size(&self) -> iced::Size<Length> {
        self.child.as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        renderer: &iced::Renderer,
        limits: &iced::advanced::layout::Limits,
    ) -> iced::advanced::layout::Node {
        self.child.as_widget_mut().layout(&mut tree.children[0], renderer, limits)
    }

    fn update(
        &mut self,
        tree: &mut iced::advanced::widget::Tree,
        event: &iced::Event,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn iced::advanced::Clipboard,
        shell: &mut iced::advanced::Shell<'_, Message>,
        viewport: &iced::Rectangle,
    ) {
        if let iced::Event::Window(iced::window::Event::RedrawRequested(now)) = event {
            let state = tree.state.downcast_mut::<Fading>();
            if state.previous.is_some() {
                match (state.fading, state.changed) {
                    _ if state.veil(*now) <= 0.0 => {
                        state.previous = None;
                        state.changed = None;
                        state.fading = None;
                    }
                    // Holding: one wake-up when the hold ends, no frames meanwhile.
                    (None, Some(at)) if now.saturating_duration_since(at) < HOLD => shell.request_redraw_at(at + HOLD),
                    _ => shell.request_redraw(),
                }
            }
        }
        self.child.as_widget_mut().update(&mut tree.children[0], event, layout, cursor, renderer, clipboard, shell, viewport);
    }

    fn draw(
        &self,
        tree: &iced::advanced::widget::Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &iced::advanced::renderer::Style,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::mouse::Cursor,
        viewport: &iced::Rectangle,
    ) {
        self.child.as_widget().draw(&tree.children[0], renderer, theme, style, layout, cursor, viewport);
        let state = tree.state.downcast_ref::<Fading>();
        let veil = state.veil(std::time::Instant::now());
        if let Some(previous) = state.previous.clone().filter(|_| veil > 0.002) {
            use iced::advanced::image::Renderer as _;
            let b = layout.bounds();
            let bounds = iced::Rectangle { x: b.x, y: b.y, width: self.side, height: self.side };
            let image = iced::advanced::image::Image {
                handle: previous,
                filter_method: iced::advanced::image::FilterMethod::Linear,
                rotation: iced::Radians(0.0),
                border_radius: 4.0.into(),
                opacity: super::wash::fade() * veil,
                snap: true,
            };
            renderer.draw_image(image, bounds, bounds);
        }
    }

    fn mouse_interaction(
        &self,
        tree: &iced::advanced::widget::Tree,
        layout: iced::advanced::Layout<'_>,
        cursor: iced::mouse::Cursor,
        viewport: &iced::Rectangle,
        renderer: &iced::Renderer,
    ) -> iced::mouse::Interaction {
        self.child.as_widget().mouse_interaction(&tree.children[0], layout, cursor, viewport, renderer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn handle(n: u8) -> Handle {
        Handle::from_rgba(1, 1, vec![n, n, n, 255])
    }

    #[test]
    fn a_skip_holds_the_old_cover_until_the_new_one_arrives_then_cross_fades() {
        let fade = super::super::motion::COVER_FADE;
        let t0 = Instant::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        let (a, b) = (Some("a".to_string()), Some("b".to_string()));
        let mut f = Fading { url: a.clone(), shown: Some(handle(1)), ..Default::default() };
        assert_eq!(f.veil(t0), 0.0);
        // Skip: B is not loaded yet, A holds.
        f.see(&b, &None, ms(10));
        assert_eq!(f.veil(ms(50)), 1.0);
        // B arrives: A fades out over COVER_FADE.
        f.see(&b, &Some(handle(2)), ms(80));
        assert!(f.veil(ms(80)) > 0.99);
        let mid = f.veil(ms(80) + fade / 3);
        assert!(mid > 0.0 && mid < 0.7, "{mid}");
        assert_eq!(f.veil(ms(80) + fade), 0.0);
        // B never arrives: A lets go after HOLD rather than stay on the wrong track.
        let mut g = Fading { url: a, shown: Some(handle(1)), ..Default::default() };
        g.see(&b, &None, t0);
        assert_eq!(g.veil(t0 + HOLD + fade), 0.0);
    }

    #[test]
    fn skipping_fast_fades_from_what_is_on_screen_without_stacking() {
        let fade = super::super::motion::COVER_FADE;
        let t0 = Instant::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        let a = handle(1);
        let mut f = Fading { url: Some("a".into()), shown: Some(a.clone()), ..Default::default() };
        f.see(&Some("b".into()), &None, ms(0));
        // C before B ever showed: A (on screen) is still what fades, once.
        f.see(&Some("c".into()), &None, ms(40));
        assert_eq!(f.previous, Some(a));
        f.see(&Some("c".into()), &Some(handle(3)), ms(60));
        assert!(f.veil(ms(60)) > 0.99);
        assert_eq!(f.veil(ms(60) + fade), 0.0);
    }
}
