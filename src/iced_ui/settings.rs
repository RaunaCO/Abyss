//! Settings: audio, appearance, library and lyrics, connections, account,
//! about, local files and the equaliser. Same sections and settings as the
//! GPUI reference (`src/ui/settings.rs`, `equalizer.rs`).

use iced::widget::{button, column, container, row, text, text_input, Space};
use iced::{alignment, Alignment, Border, Color, Element, Length, Padding};

use super::icons::{icon, Icon};
use super::widgets::{self, switch};
use super::{theme, App, Message};
use crate::config::Quality;

pub const ACCOUNT_TAB: usize = 4;
pub const ABOUT_TAB: usize = 5;
/// Between the groups of a section: twice the 12 px between a group's
/// heading and its card, so each heading reads with the card under it.
// TODO(theme): `theme::SPACE_XL` once arte's scale is merged.
pub(super) const GROUP_GAP: f32 = 24.0;
/// Inset of a row's content inside a group card (GPUI: 4 px + 16 px).
pub(super) const ROW_X: f32 = 20.0;
pub const LOCAL_TAB: usize = 6;
pub const EQ_TAB: usize = 7;
impl App {
    pub fn set_light_theme(&mut self, light: bool) {
        let mut s = self.settings.lock();
        s.light_theme = light;
        s.save();
        theme::set_light(light);
    }

    /// The accent while the hue strip is dragged (saved when it is let go).
    pub(super) fn preview_accent(&mut self, rgb: u32) {
        theme::set_accent(rgb);
        self.settings.lock().accent = rgb;
    }

    pub fn set_accent(&mut self, rgb: u32) {
        theme::set_accent(rgb);
        let mut s = self.settings.lock();
        s.accent = rgb;
        s.save();
    }
}

/// Colour of hue `h` (0..1) for the custom accent: vivid, and light enough to
/// read on the dark theme.
pub fn hue_color(h: f32) -> u32 {
    let (s, l) = (0.85f32, 0.62f32);
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let hp = h.rem_euclid(1.0) * 6.0;
    let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
    let (r, g, b) = match hp as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    let to = |v: f32| ((v + m).clamp(0.0, 1.0) * 255.0).round() as u32;
    (to(r) << 16) | (to(g) << 8) | to(b)
}

/// The hue of a colour, 0..1.
fn hue_of(rgb: u32) -> f32 {
    let part = |shift: u32| ((rgb >> shift) & 0xff) as f32;
    let (r, g, b) = (part(16), part(8), part(0));
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    if max == min {
        return 0.0;
    }
    let d = max - min;
    let sector = if max == r {
        (g - b) / d
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (sector / 6.0).rem_euclid(1.0)
}

/// The custom accent's hue strip.
fn hue_strip<'a>(accent: u32) -> Element<'a, Message> {
    let mut rainbow = iced::gradient::Linear::new(iced::Degrees(90.0));
    for k in 0..=6 {
        let at = k as f32 / 6.0;
        rainbow = rainbow.add_stop(at, theme::rgb(hue_color(at)));
    }
    let strip = container(Space::new().width(180).height(10)).style(move |_| container::Style {
        background: Some(iced::Background::Gradient(rainbow.into())),
        border: Border { radius: 5.0.into(), ..Default::default() },
        ..Default::default()
    });
    let knob = iced::widget::slider(0.0..=0.999, hue_of(accent), Message::AccentHue)
        .step(0.001_f32)
        .on_release(Message::AccentSave)
        .width(180)
        .height(16)
        .style(|_, _| iced::widget::slider::Style {
            rail: iced::widget::slider::Rail {
                backgrounds: (iced::Color::TRANSPARENT.into(), iced::Color::TRANSPARENT.into()),
                width: 4.0,
                border: Border::default(),
            },
            handle: iced::widget::slider::Handle {
                shape: iced::widget::slider::HandleShape::Circle { radius: 7.0 },
                background: theme::accent().into(),
                border_width: 2.0,
                border_color: theme::text(),
            },
        });
    iced::widget::stack![container(strip).height(16).align_y(alignment::Vertical::Center), knob].into()
}

// ----------------------------------------------------------------- view pieces

fn row_text<'a>(label: impl text::IntoFragment<'a>, desc: Option<String>) -> Element<'a, Message> {
    column![text(label).size(13).font(widgets::semibold()).color(theme::text())]
        .push(desc.map(|d| text(d).size(12).line_height(text::LineHeight::Absolute(17.0.into())).color(theme::text_secondary())))
        .spacing(3)
        .width(Length::Fill)
        .into()
}

pub(super) fn setting<'a>(label: &'a str, desc: Option<String>, control: Element<'a, Message>) -> Element<'a, Message> {
    // GPUI: 4 px inset in the card, then 16 x 10 px inside the row.
    row![row_text(label, desc), control].spacing(12).align_y(Alignment::Center).padding([13.0, ROW_X]).into()
}

fn toggle_row<'a>(label: &'a str, desc: &'a str, on: bool, key: &'static str) -> Element<'a, Message> {
    // GPUI `toggle_row`: the whole row toggles and fades to ink 5 % under the
    // pointer. The switch is drawn only (a second button would toggle twice).
    let inner =
        row![row_text(label, Some(desc.to_string())), widgets::switch_face(on)].spacing(12).align_y(Alignment::Center).padding([10, 16]);
    let b = button(inner).width(Length::Fill).padding(0).style(widgets::still(11.0)).on_press(Message::ToggleSetting(key));
    container(super::wash::wash(b, theme::ink(0.05), 11.0)).padding([3, 4]).into()
}

fn action_row<'a>(label: &'a str, description: String, msg: Message) -> Element<'a, Message> {
    let arrow = widgets::soft_glyph(Icon::Forward, 15.0, theme::text_secondary());
    let body = row![row_text(label, Some(description)), arrow].spacing(12).align_y(Alignment::Center).padding([10, 16]);
    let b = button(body).padding(0).width(Length::Fill).style(widgets::still(11.0)).on_press(msg);
    container(super::wash::wash(b, theme::ink(0.05), 11.0)).padding([3, 4]).into()
}

pub(super) fn picker_menu_style(_: &iced::Theme) -> iced::overlay::menu::Style {
    iced::overlay::menu::Style {
        background: theme::popover().into(),
        border: Border { color: theme::popover_border(), width: 1.0, radius: 8.0.into() },
        text_color: theme::text(),
        selected_text_color: theme::text(),
        selected_background: theme::field().into(),
        shadow: theme::popover_shadow(),
    }
}

pub(super) fn group<'a>(i: Icon, t: &'a str, sub: &'a str, rows: Vec<Element<'a, Message>>) -> Element<'a, Message> {
    let mut body = column![].spacing(0);
    let n = rows.len();
    for (k, r) in rows.into_iter().enumerate() {
        body = body.push(r);
        if k + 1 < n {
            body = body.push(
                container(Space::new().width(Length::Fill).height(1))
                    .padding([0, 16])
                    .style(|_| container::Style { background: Some(theme::divider().into()), ..Default::default() }),
            );
        }
    }
    column![
        widgets::panel_heading(i, t, (!sub.is_empty()).then(|| sub.to_string())),
        container(body).width(Length::Fill).style(|_| container::Style {
            background: Some(theme::ink(0.036).into()),
            border: Border { color: theme::ink(0.09), width: 1.0, radius: 16.0.into() },
            ..Default::default()
        }),
    ]
    .spacing(12)
    .into()
}

pub(super) fn small_button<'a>(label: impl text::IntoFragment<'a>, primary: bool, msg: Message) -> Element<'a, Message> {
    let b = button(container(text(label).size(12).font(widgets::semibold())).height(30).align_y(alignment::Vertical::Center))
        .padding([0, 13])
        .style(move |_, _| {
            let h = super::wash::phase().hover;
            button::Style {
                background: Some(
                    if primary { super::wash::mix(theme::button(), theme::button_hover(), h) } else { theme::ink(0.06 + 0.05 * h) }.into(),
                ),
                text_color: if primary { theme::button_text() } else { theme::text() },
                border: Border { color: if primary { theme::divider() } else { theme::ink(0.12) }, width: 1.0, radius: 15.0.into() },
                ..Default::default()
            }
        })
        .on_press(msg);
    super::wash::track(b).into()
}

fn section_summary(tab: usize) -> &'static str {
    let key = [
        "quality_sound_output_and_queue",
        "theme_accent_background_and_scale",
        "track_lists_and_lyrics_reading",
        "integrations.summary",
        "accounts.summary",
        "version_licenses_and_credits",
        "local.settings_description",
        "eq.tab_description",
    ][tab];
    crate::i18n::t(key)
}

/// A read-only status chip (the summary under a section's title).
fn chip<'a>(label: String, accent: bool) -> Element<'a, Message> {
    let mut r = row![].spacing(6).align_y(Alignment::Center);
    if accent {
        r = r.push(container(Space::new().width(7).height(7)).style(|_| container::Style {
            background: Some(theme::accent().into()),
            border: Border { radius: 3.5.into(), ..Default::default() },
            ..Default::default()
        }));
    }
    r = r.push(widgets::line(label, 11.0, theme::text_secondary_on_glass()).font(widgets::semibold()));
    container(r)
        .height(24)
        .padding([0, 10])
        .align_y(alignment::Vertical::Center)
        .style(|_| container::Style {
            background: Some(theme::ink(0.06).into()),
            border: Border { color: theme::glass_rim(0.0), width: 1.0, radius: 12.0.into() },
            ..Default::default()
        })
        .into()
}

/// What is chosen in a section, as short chips under its title.
fn settings_chips(app: &App, tab: usize) -> Vec<(String, bool)> {
    let s = app.settings.lock().clone();
    match tab {
        0 => {
            let mut chips = vec![
                (s.quality.label().to_string(), true),
                (s.output_device.clone().unwrap_or_else(|| crate::i18n::t("system_default").into()), false),
            ];
            if app.snap.output_exclusive {
                chips.push((crate::i18n::t("exclusive_mode_wasapi").into(), false));
            }
            if s.normalize {
                chips.push((crate::i18n::t("normalize_volume").into(), false));
            }
            chips
        }
        1 => vec![
            ((if s.light_theme { crate::i18n::t("light") } else { crate::i18n::t("dark") }).into(), false),
            (format!("#{:06X}", theme::accent_rgb()), true),
            (
                crate::i18n::text("format.percent_spaced", &[format!("{}", (crate::shared::zoom::user_zoom() * 100.0).round() as i32)]),
                false,
            ),
        ],
        3 => {
            let mut chips = Vec::new();
            if s.discord {
                chips.push((crate::i18n::t("discord").to_string(), true));
            }
            if s.lastfm_session.is_some() {
                chips.push((crate::i18n::t("lastfm.title").to_string(), true));
            }
            chips
        }
        4 => {
            let mut chips = Vec::new();
            for info in app.providers.account_infos(&s) {
                if info.source == crate::tidal::Source::Local {
                    if !app.local_tracks.is_empty() {
                        chips.push((info.display_name.to_string(), false));
                    }
                } else if info.signed_in {
                    let label = info.account_name.unwrap_or_else(|| info.display_name.to_string());
                    chips.push((label, true));
                }
            }
            chips
        }
        ABOUT_TAB => vec![(crate::i18n::text("app.version", &[env!("CARGO_PKG_VERSION").to_string()]), false)],
        _ => Vec::new(),
    }
}

fn sections() -> [(&'static str, Icon); 8] {
    [
        (crate::i18n::t("audio"), Icon::VolumeUp),
        (crate::i18n::t("appearance"), Icon::Sun),
        (crate::i18n::t("library_and_lyrics"), Icon::Library),
        (crate::i18n::t("privacy"), Icon::Link),
        (crate::i18n::t("accounts.tab"), Icon::Artist),
        (crate::i18n::t("about"), Icon::Track),
        (crate::i18n::t("local_files"), Icon::Upload),
        (crate::i18n::t("eq.title"), Icon::Stats),
    ]
}

pub fn view(app: &App, width: f32) -> Element<'_, Message> {
    let tab = app.settings_tab.min(EQ_TAB);
    let groups: [(&str, &[usize]); 4] = [
        (crate::i18n::t("settings.group.listening"), &[0, EQ_TAB]),
        (crate::i18n::t("interface"), &[1, 2, LOCAL_TAB]),
        (crate::i18n::t("settings.group.connections"), &[3, 4]),
        (crate::i18n::t("settings.group.app"), &[ABOUT_TAB]),
    ];
    // GPUI: 42 px entries, the icon in a 28 px tile, 13 px semibold labels.
    let entry = |i: usize| -> Element<'_, Message> {
        let (label, ic) = sections()[i];
        let active = i == tab;
        // GPUI's settings tabs: the colour brightens with the eased hover and
        // the icon grows 7 % (sinks 10 % pressed); the selection glides.
        let tone = move |p: super::wash::Phase| {
            super::wash::mix(super::wash::mix(theme::text_secondary(), theme::text(), p.hover), theme::text(), p.active)
        };
        let glyph = super::icons::glyph(ic, 15.0, theme::text_secondary())
            .live(move |p, _| {
                super::wash::mix(super::wash::mix(theme::text_secondary(), theme::text(), p.hover), theme::accent(), p.active)
            })
            .scale(|p| 1.0 + 0.07 * p.hover - 0.1 * p.press);
        let tile = container(glyph).center(28).style(move |_| container::Style {
            background: Some(
                super::wash::faded({
                    let p = super::wash::phase();
                    super::wash::mix(theme::ink(0.05 + 0.03 * p.hover), theme::accent_dim(), p.active)
                })
                .into(),
            ),
            border: Border { radius: 8.0.into(), ..Default::default() },
            ..Default::default()
        });
        let name = widgets::line(label, 13.0, theme::text_secondary()).font(widgets::semibold()).live(move |_| tone(super::wash::phase()));
        let b = button(container(row![tile, name].spacing(10).align_y(Alignment::Center)).center_y(Length::Fill))
            .width(Length::Fill)
            .height(42)
            .padding([0, 8])
            .style(move |_, _| {
                let p = super::wash::phase();
                button::Style {
                    background: Some(theme::ink(0.07 * p.hover * (1.0 - p.active) + (0.10 + 0.03 * p.hover) * p.active).into()),
                    text_color: theme::text(),
                    border: Border { radius: theme::concentric(18.0, 11.0).into(), ..Default::default() },
                    ..Default::default()
                }
            })
            .on_press(Message::SettingsTab(i));
        super::wash::track(b).active(active).into()
    };
    let wide = width >= 900.0;
    let nav: Element<'_, Message> = if wide {
        // GPUI: a 236 px flat panel, 10 px inside, the groups' names in capitals.
        let mut nav = column![].spacing(2);
        for (g, (title, tabs)) in groups.into_iter().enumerate() {
            // On glass: the secondary level, not the dimmest (vibrancy, AA).
            let label = text(title.to_uppercase()).size(11).font(widgets::semibold()).color(theme::text_secondary());
            nav = nav.push(container(label).padding(iced::Padding {
                top: if g == 0 { 4.0 } else { 14.0 },
                bottom: 5.0,
                left: 10.0,
                right: 10.0,
            }));
            nav = nav.extend(tabs.iter().map(|&i| entry(i)));
        }
        // Navigation is structure, not a floating pane: the quiet surface of
        // the groups' cards, so the section's glass header is the one slab of
        // glass (two slabs side by side competed on the accent field).
        container(nav)
            .width(236)
            .padding(10)
            .style(|_| container::Style {
                background: Some(theme::ink(0.036).into()),
                border: Border { color: theme::ink(0.09), width: 1.0, radius: super::liquid_glass::PANEL_R.into() },
                ..Default::default()
            })
            .into()
    } else {
        let pills = groups.iter().flat_map(|(_, tabs)| tabs.iter().copied()).map(|i| {
            let (label, glyph) = sections()[i];
            widgets::pill(label, Some(glyph), i == tab, Some(Message::SettingsTab(i)))
        });
        row(pills).spacing(8).wrap().into()
    };
    let body = match tab {
        0 => audio(app),
        1 => appearance(app),
        2 => library(app),
        3 => connections(app),
        4 => account(app),
        ABOUT_TAB => about(app),
        LOCAL_TAB => super::local::view(app),
        _ => super::equalizer::view(app),
    };
    let (title, glyph) = sections()[tab];
    let badge = container(icon(glyph, 22.0, theme::accent())).center(48).style(|_| container::Style {
        background: Some(theme::accent_dim().into()),
        border: Border { color: theme::ink(0.08), width: 1.0, radius: 14.0.into() },
        ..Default::default()
    });
    let mut heading = column![
        text(title).size(22).font(widgets::bold()).color(theme::text()),
        text(section_summary(tab)).size(13).color(theme::text_secondary()),
    ]
    .spacing(4);
    let chips = settings_chips(app, tab);
    if !chips.is_empty() {
        heading = heading.push(
            container(row(chips.into_iter().map(|(label, accent)| chip(label, accent))).spacing(6).wrap())
                .padding(iced::Padding { top: 6.0, ..Default::default() }),
        );
    }
    // The section's header is a pane of glass, as every page header.
    let hero = super::liquid_glass::glass(
        container(row![badge, heading].spacing(16).align_y(Alignment::Center)).width(Length::Fill).padding([18, 20]),
        super::liquid_glass::PANEL_R,
    )
    .shadow(theme::popover_shadow());
    // GPUI: the 32 px title 22 px above the navigation and the section, which
    // sit 12 px apart, as do the hero and the section's groups.
    column![text(crate::i18n::t("settings")).size(32).font(widgets::bold()).color(theme::text()), {
        let page = column![hero, body].spacing(12).width(Length::Fill);
        let split: Element<'_, Message> = if wide { row![nav, page].spacing(12).into() } else { column![nav, page].spacing(12).into() };
        split
    },]
    .spacing(22)
    .padding(iced::Padding { top: 4.0, bottom: 12.0, ..Default::default() })
    .into()
}

fn audio(app: &App) -> Element<'_, Message> {
    let s = app.settings.lock().clone();
    let quality = |q: Quality, desc: &'static str| -> Element<'_, Message> {
        let selected = s.quality == q;
        // The accent, as every other selection (gold stays the MAX badge's).
        let ring = if selected { theme::accent() } else { theme::ink(0.28) };
        let inner = container(Space::new().width(8).height(8)).style(move |_| container::Style {
            background: selected.then(|| theme::accent().into()),
            border: Border { radius: 4.0.into(), ..Default::default() },
            ..Default::default()
        });
        let dot = container(inner).center(18).style(move |_| container::Style {
            background: Some(if selected { theme::accent_dim() } else { theme::field() }.into()),
            border: Border { color: ring, width: 2.0, radius: 9.0.into() },
            ..Default::default()
        });
        let mut r = row![dot, row_text(q.label(), Some(desc.to_string()))].spacing(14).align_y(Alignment::Center).padding([13.0, ROW_X]);
        if q == Quality::Low {
            r = r.push(small_button(crate::i18n::t("aac_320_kbps"), false, Message::SetQuality(q)));
        }
        widgets::soft(button(r).padding(0).width(Length::Fill).on_press(Message::SetQuality(q)), 10.0)
    };
    let quality_rows = vec![
        quality(Quality::Low, crate::i18n::t("balance_audio_quality_and_data_usage")),
        quality(Quality::High, Quality::High.description()),
        quality(Quality::Max, Quality::Max.description()),
    ];
    let (exclusive, force) = (s.exclusive_mode, s.force_volume);
    // As GPUI: a pill with the device and a chevron; the list unfolds in the card.
    let device_label = s.output_device.clone().unwrap_or_else(|| crate::i18n::t("system_default").to_string());
    let open = app.output_list_open;
    let pick = row![
        container(widgets::line(device_label, 12.0, theme::text())).max_width(280),
        super::icons::icon(if open { Icon::ChevUp } else { Icon::ChevDown }, 12.0, theme::text_secondary()),
    ]
    .spacing(6)
    .align_y(Alignment::Center);
    let device = button(container(pick).height(30).align_y(alignment::Vertical::Center))
        .padding([0, 13])
        .style(move |_, _| {
            let h = if open { 1.0 } else { super::wash::phase().hover };
            button::Style {
                background: Some(theme::ink(0.06 + 0.05 * h).into()),
                text_color: theme::text(),
                border: Border { color: theme::ink(0.12), width: 1.0, radius: 15.0.into() },
                ..Default::default()
            }
        })
        .on_press(Message::ToggleOutputList);
    let device_list: Option<Element<'_, Message>> = open.then(|| {
        let current = s.output_device.clone();
        let entries = std::iter::once(None).chain(app.devices.iter().cloned().map(Some)).map(|d| {
            let selected = d == current;
            let label = d.clone().unwrap_or_else(|| crate::i18n::t("system_default").to_string());
            let body = row![
                super::icons::icon(Icon::VolumeUp, 14.0, if selected { theme::accent() } else { theme::text_dim() }),
                widgets::line(label, theme::TYPE_LABEL, theme::text()),
            ]
            .spacing(10)
            .align_y(Alignment::Center)
            .padding([8.0, ROW_X - 10.0]);
            let b = button(body)
                .width(Length::Fill)
                .padding(0)
                .style(move |_, _| button::Style {
                    background: selected.then(|| theme::hover().into()),
                    border: Border { radius: 6.0.into(), ..Default::default() },
                    ..Default::default()
                })
                .on_press(Message::SetOutput(d, exclusive, force));
            super::wash::wash(b, theme::field(), 6.0).into()
        });
        container(iced::widget::Column::with_children(entries)).padding(Padding { left: 10.0, right: 10.0, bottom: 8.0, top: 0.0 }).into()
    });
    let status = if app.snap.output.is_empty() {
        crate::i18n::t("current_output_opens_on_playback").to_string()
    } else if app.snap.output_rate > 0 {
        crate::i18n::text("current_output_khz", &[app.snap.output.clone(), format!("{}", app.snap.output_rate as f32 / 1000.0)])
    } else {
        crate::i18n::text("current_output", std::slice::from_ref(&app.snap.output))
    };
    let output_rows = vec![
        toggle_row(
            crate::i18n::t("normalize_volume"),
            crate::i18n::t("match_track_volumes_using_tidal_gain_data"),
            s.normalize,
            "normalize",
        ),
        setting(
            crate::i18n::t("sound_output"),
            Some(crate::i18n::t("output.right_click_tip").to_string()),
            super::wash::track(device).into(),
        ),
    ];
    let mut output_rows = output_rows;
    if let Some(list) = device_list {
        output_rows.push(list);
    }
    output_rows.extend([
        toggle_row(
            crate::i18n::t("exclusive_mode_wasapi"),
            crate::i18n::t("audio.exclusive_description"),
            s.exclusive_mode,
            "exclusive_mode",
        ),
        toggle_row(crate::i18n::t("force_volume"), crate::i18n::t("audio.force_volume_description"), s.force_volume, "force_volume"),
        // The output actually open, quietly at the end (GPUI).
        container(text(status).size(11).color(theme::text_dim())).padding([10.0, ROW_X]).into(),
    ]);
    let queue = vec![
        toggle_row(crate::i18n::t("autoplay"), crate::i18n::t("play_similar_songs_when_the_queue_ends"), s.autoplay, "autoplay"),
        sleep_row(app),
    ];
    column![
        group(Icon::Track, crate::i18n::t("audio_quality"), crate::i18n::t("streaming_format_and_quality"), quality_rows),
        group(Icon::VolumeUp, crate::i18n::t("audio_output"), crate::i18n::t("device_volume_and_exclusive_mode"), output_rows),
        group(Icon::Play, crate::i18n::t("playback"), crate::i18n::t("queue_behavior"), queue),
    ]
    .spacing(GROUP_GAP)
    .into()
}

/// A row whose choices sit under its label as small buttons (they wrap).
fn choice_row<'a>(label: &'a str, desc: String, choices: Vec<(String, bool, Message)>) -> Element<'a, Message> {
    let buttons = choices.into_iter().map(|(name, on, msg)| small_button(name, on, msg));
    column![row_text(label, Some(desc)), iced::widget::Row::with_children(buttons).spacing(6).wrap().vertical_spacing(6)]
        .spacing(10)
        .padding([13.0, ROW_X])
        .into()
}

/// Settings > Audio > Playback: pause after a while or at the end of the track.
fn sleep_row(app: &App) -> Element<'_, Message> {
    use super::playback::Sleep;
    let desc = match app.sleep {
        None => crate::i18n::t("sleep.desc").to_string(),
        Some(Sleep::EndOfTrack) => crate::i18n::t("sleep.at_end").to_string(),
        Some(Sleep::At(..)) => crate::i18n::text("sleep.in_minutes", &[app.sleep_minutes_left().unwrap_or(0).to_string()]),
    };
    let timed = |m: u32| matches!(app.sleep, Some(Sleep::At(_, chosen)) if chosen == m);
    let mut choices = vec![(crate::i18n::t("sleep.off").to_string(), app.sleep.is_none(), Message::SetSleep(None))];
    for m in [15u32, 30, 45, 60, 90] {
        choices.push((crate::i18n::text("sleep.minutes", &[m.to_string()]), timed(m), Message::SetSleep(Some(m))));
    }
    choices.push((crate::i18n::t("sleep.end_of_track").to_string(), app.sleep == Some(Sleep::EndOfTrack), Message::SetSleep(Some(0))));
    choice_row(crate::i18n::t("sleep.title"), desc, choices)
}

/// "123 MB" / "1.4 GB".
fn fmt_bytes(bytes: u64) -> String {
    let mb = bytes as f64 / (1024.0 * 1024.0);
    if mb >= 1024.0 {
        format!("{:.1} GB", mb / 1024.0)
    } else {
        format!("{} MB", mb.round() as u64)
    }
}

/// A keyboard shortcut drawn as key caps ("Ctrl" "→").
fn keys<'a>(combo: &'a str) -> Element<'a, Message> {
    let caps = combo.split(" / ").map(|alt| {
        let parts = alt.split('+').map(|k| {
            container(text(k).size(11).font(widgets::semibold()).color(theme::text()))
                .padding([3, 8])
                .style(|_| container::Style {
                    background: Some(theme::ink(0.06).into()),
                    border: Border { color: theme::ink(0.14), width: 1.0, radius: 6.0.into() },
                    ..Default::default()
                })
                .into()
        });
        iced::widget::Row::with_children(parts).spacing(4).align_y(Alignment::Center).into()
    });
    let mut out: Vec<Element<'a, Message>> = Vec::new();
    for (i, cap) in caps.enumerate() {
        if i > 0 {
            out.push(text("/").size(11).color(theme::text_dim()).into());
        }
        out.push(cap);
    }
    iced::widget::Row::with_children(out).spacing(6).align_y(Alignment::Center).into()
}

fn appearance<'a>(app: &'a App) -> Element<'a, Message> {
    let s = app.settings.lock().clone();
    // GPUI: a small preview of each theme (frame, a heading, a panel).
    let theme_swatch = |label: &'a str, light: bool| {
        let selected = s.light_theme == light;
        let (bg, frame, ink) = if light { (0xf6f6f8, theme::LIGHT_FRAME, 0x14141a) } else { (0x000000, theme::DARK_FRAME, 0xffffff) };
        let fill = move |rgb: u32, r: f32| {
            move |_: &iced::Theme| container::Style {
                background: Some(theme::rgb(rgb).into()),
                border: Border { radius: r.into(), ..Default::default() },
                ..Default::default()
            }
        };
        let preview = row![
            container(Space::new().width(14).height(Length::Fill)).style(fill(frame, 0.0)),
            column![
                container(Space::new().width(20).height(3)).style(fill(ink, 1.5)),
                container(Space::new().width(Length::Fill).height(12)).style(fill(frame, 2.0)),
            ]
            .spacing(4)
            .padding(5),
        ];
        thumbnail(container(preview).style(fill(bg, 0.0)).into(), label, selected, theme::ink(0.12), Some(Message::SetLight(light)))
    };
    let theme_row = setting(
        crate::i18n::t("theme"),
        Some(crate::i18n::t("appearance.theme_description").to_string()),
        row![theme_swatch(crate::i18n::t("dark"), false), theme_swatch(crate::i18n::t("light"), true)].spacing(12).into(),
    );
    let accents = row(theme::accent_presets().into_iter().map(|(rgb, name)| {
        let active = s.accent == rgb;
        let swatch = button(Space::new().width(22).height(22))
            .padding(0)
            .style(move |_, _| button::Style {
                background: Some(theme::rgb(rgb).into()),
                border: Border {
                    color: if active { theme::text() } else { theme::ink(0.10 + 0.25 * super::wash::phase().hover) },
                    width: 2.0,
                    radius: 11.0.into(),
                },
                ..Default::default()
            })
            .on_press(Message::SetAccent(rgb));
        widgets::tip(super::wash::track(swatch), name)
    }))
    .spacing(8);
    let custom = !theme::accent_presets().iter().any(|(c, _)| *c == s.accent);
    let reset = (s.accent != theme::DEFAULT_ACCENT).then(|| {
        let label = widgets::line(crate::i18n::t("reset"), 11.0, theme::text_secondary()).brighten_on_hover(theme::text());
        super::wash::track(button(label).padding(0).style(widgets::still(0.0)).on_press(Message::SetAccent(theme::DEFAULT_ACCENT)))
    });
    let picker = row![hue_strip(s.accent)]
        .push(custom.then(|| text(crate::i18n::t("custom")).size(11).color(theme::text_dim())))
        .push(reset)
        .spacing(10)
        .align_y(Alignment::Center);
    let accent_row = setting(
        crate::i18n::t("accent_color"),
        Some(crate::i18n::t("appearance.accent_description").to_string()),
        column![accents, picker].spacing(10).align_x(alignment::Horizontal::Right).into(),
    );
    // GPUI: every language as a small button, wrapping under the label.
    let chips = std::iter::once((None, crate::i18n::t("system")))
        .chain(crate::i18n::LANGUAGES.iter().map(|(code, name)| (Some(*code), *name)))
        .map(|(code, name)| small_button(name, s.language.as_deref() == code, Message::SetLanguage(code.map(str::to_string))));
    let lang_row: Element<'_, Message> = column![
        row_text(crate::i18n::t("language"), Some(crate::i18n::t("interface_language").to_string())),
        iced::widget::Row::with_children(chips).spacing(6).wrap().vertical_spacing(6),
    ]
    .spacing(10)
    .padding([13.0, ROW_X])
    .into();
    let zoom = crate::shared::zoom::user_zoom();
    let zoom_row = setting(
        crate::i18n::t("interface_zoom"),
        Some(crate::i18n::t("also_with_ctrl_ctrl_ctrl_0_or_ctrl_wheel").to_string()),
        row![
            small_button("−", false, Message::StepZoom(-1)),
            text(crate::i18n::text("format.percent_spaced", &[format!("{}", (zoom * 100.0).round() as i32)]))
                .size(13)
                .width(56)
                .align_x(alignment::Horizontal::Center),
            small_button("+", false, Message::StepZoom(1)),
        ]
        .spacing(6)
        .align_y(Alignment::Center)
        .into(),
    );
    // GPUI: the playing track's colour, and its cover blurred (here its
    // colours flowing into each other, which is what the blur shows).
    let ambient = app.ambient.now();
    let palette = app.palette.now();
    let color_preview = container(Space::new().width(Length::Fill).height(Length::Fill))
        .style(move |_| container::Style { background: Some(ambient.into()), ..Default::default() });
    let blur_preview = container(Space::new().width(Length::Fill).height(Length::Fill)).style(move |_| {
        let background = match palette.as_slice() {
            [a, b, c, ..] if app.now.is_some() => {
                iced::gradient::Linear::new(0.6).add_stop(0.0, *a).add_stop(0.55, *b).add_stop(1.0, *c).into()
            }
            _ => theme::control().into(),
        };
        container::Style { background: Some(background), ..Default::default() }
    });
    let set_blur = |blur: bool| (s.np_blur != blur).then_some(Message::ToggleSetting("np_blur"));
    let bg_row = setting(
        crate::i18n::t("player_background"),
        Some(crate::i18n::t("choose_the_full_screen_player_background").to_string()),
        row![
            thumbnail(color_preview.into(), crate::i18n::t("color"), !s.np_blur, Color::TRANSPARENT, set_blur(false)),
            thumbnail(blur_preview.into(), crate::i18n::t("blur"), s.np_blur, Color::TRANSPARENT, set_blur(true)),
        ]
        .spacing(12)
        .into(),
    );
    let welcome = setting(
        crate::i18n::t("welcome.repeat"),
        Some(crate::i18n::t("welcome.repeat_help").to_string()),
        small_button(crate::i18n::t("welcome.open"), false, Message::WelcomeRepeat),
    );
    let motion = {
        use crate::shared::lyrics::{motion_preference, MOTION_FULL, MOTION_REDUCED, MOTION_SYSTEM};
        let now = motion_preference();
        choice_row(
            crate::i18n::t("motion.title"),
            crate::i18n::t("motion.desc").to_string(),
            [(MOTION_SYSTEM, "motion.system"), (MOTION_REDUCED, "motion.reduced"), (MOTION_FULL, "motion.full")]
                .into_iter()
                .map(|(p, key)| (crate::i18n::t(key).to_string(), now == p, Message::SetMotion(p)))
                .collect(),
        )
    };
    let smooth = {
        let on = super::motion::full_rate();
        let hz = super::motion::refresh_hz();
        choice_row(
            crate::i18n::t("smooth.title"),
            crate::i18n::t("smooth.desc").to_string(),
            vec![
                (crate::i18n::text("smooth.display", &[hz.to_string()]), on, Message::SetSmooth(true)),
                (crate::i18n::t("smooth.saver").to_string(), !on, Message::SetSmooth(false)),
            ],
        )
    };
    column![
        group(
            Icon::Sun,
            crate::i18n::t("interface"),
            crate::i18n::t("theme_accent_and_control_size"),
            vec![lang_row, theme_row, accent_row, zoom_row, motion, smooth, welcome]
        ),
        group(Icon::Fullscreen, crate::i18n::t("full_screen"), crate::i18n::t("playback_background"), vec![bg_row]),
    ]
    .spacing(GROUP_GAP)
    .into()
}

/// A 52 x 36 preview with a 2 px frame (the text colour when chosen) over a
/// bold label: GPUI's theme and player background swatches.
fn thumbnail<'a>(preview: Element<'a, Message>, label: &'a str, selected: bool, idle: Color, msg: Option<Message>) -> Element<'a, Message> {
    let frame = container(
        container(preview)
            .width(48)
            .height(32)
            .clip(true)
            .style(|_| container::Style { border: Border { radius: 6.0.into(), ..Default::default() }, ..Default::default() }),
    )
    .padding(2)
    .style(move |_| container::Style {
        border: Border { color: if selected { theme::text() } else { idle }, width: 2.0, radius: 8.0.into() },
        ..Default::default()
    });
    let label = text(label).size(11).font(widgets::bold()).color(if selected { theme::text() } else { theme::text_secondary() });
    let body = column![frame, label].spacing(6).align_x(Alignment::Center);
    super::wash::track(button(body).padding(0).style(widgets::still(8.0)).on_press_maybe(msg)).into()
}

fn library(app: &App) -> Element<'_, Message> {
    let s = app.settings.lock().clone();
    column![
        group(
            Icon::Library,
            crate::i18n::t("library_and_lists"),
            "",
            vec![
                toggle_row(
                    crate::i18n::t("audio_metadata"),
                    crate::i18n::t("show_extra_fields_e_g_bpm_in_track_lists"),
                    s.audio_metadata,
                    "audio_metadata"
                ),
                toggle_row(
                    crate::i18n::t("ratings"),
                    crate::i18n::t("show_the_star_column_in_track_lists"),
                    s.show_ratings,
                    "show_ratings"
                ),
                toggle_row(
                    crate::i18n::t("hide_uploads"),
                    crate::i18n::t("remove_uploads_from_mixes_new_releases"),
                    s.hide_uploads,
                    "hide_uploads"
                ),
            ]
        ),
        group(
            Icon::Lyrics,
            crate::i18n::t("lyrics"),
            "",
            vec![
                toggle_row(
                    crate::i18n::t("lyrics_from_other_providers"),
                    crate::i18n::t("lyrics.external_privacy"),
                    s.external_lyrics,
                    "external_lyrics"
                ),
                toggle_row(
                    crate::i18n::t("lyrics_pronunciation"),
                    crate::i18n::t("lyrics.romanization_description"),
                    s.lyrics_romanize,
                    "lyrics_romanize"
                ),
            ]
        ),
    ]
    .spacing(GROUP_GAP)
    .into()
}

fn connections(app: &App) -> Element<'_, Message> {
    let s = app.settings.lock().clone();
    let discord_id = text_input(crate::i18n::t("discord_application_id"), &s.discord_client_id)
        .on_input(Message::DiscordId)
        .size(13)
        .padding([7, 10])
        .width(220)
        .style(super::pages::field_style);
    let connect = vec![
        toggle_row(crate::i18n::t("discord"), crate::i18n::t("discord.presence_description"), s.discord, "discord"),
        setting(
            crate::i18n::t("discord_application_id"),
            Some(crate::i18n::t("discord.application_required").to_string()),
            discord_id.into(),
        ),
    ];
    let phase = app.scrobbler.status.lock().phase;
    let connected = app.lastfm_connected();
    let action = match (phase, connected) {
        (crate::scrobble::worker::Phase::Connecting, _) => small_button(crate::i18n::t("cancel"), false, Message::LastfmCancel),
        (_, true) => small_button(crate::i18n::t("lastfm.disconnect"), false, Message::LastfmDisconnect),
        (_, false) => small_button(crate::i18n::t("lastfm.connect"), true, Message::LastfmConnect),
    };
    let mut lastfm = vec![setting(crate::i18n::t("lastfm.title"), Some(app.lastfm_status_text()), action)];
    if connected {
        lastfm.push(setting(
            crate::i18n::t("lastfm.scrobble"),
            Some(crate::i18n::t("lastfm.scrobble_help").to_string()),
            switch(s.lastfm_enabled, Message::LastfmToggle),
        ));
        let sync = if app.scrobbler.status.lock().phase == crate::scrobble::worker::Phase::Syncing {
            small_button(crate::i18n::t("cancel"), false, Message::LastfmCancel)
        } else {
            small_button(crate::i18n::t("lastfm.sync"), false, Message::LastfmSync)
        };
        lastfm.push(setting(crate::i18n::t("lastfm.sync"), Some(crate::i18n::t("lastfm.sync_help").to_string()), sync));
    }
    let privacy_rows = vec![
        toggle_row(
            crate::i18n::t("privacy.record_history"),
            crate::i18n::t("privacy.record_history_help"),
            s.record_history,
            "record_history",
        ),
        setting(
            crate::i18n::t("replay.delete_stats"),
            Some(crate::i18n::t("replay.delete_stats_help").to_string()),
            small_button(
                crate::i18n::t("replay.delete_stats"),
                false,
                Message::OpenDialog(super::Dialog::DeleteStats(crate::history::DeleteRange::Last30Days)),
            ),
        ),
    ];
    column![
        group(Icon::Stats, crate::i18n::t("privacy.statistics_group"), crate::i18n::t("privacy.statistics_desc"), privacy_rows),
        group(Icon::Link, crate::i18n::t("integrations"), "", connect),
        group(Icon::Link, crate::i18n::t("lastfm.title"), crate::i18n::t("lastfm.description"), lastfm),
    ]
    .spacing(GROUP_GAP)
    .into()
}

fn provider_avatar<'a>(avatar_url: Option<String>, fallback_label: &str) -> Element<'a, Message> {
    match avatar_url {
        Some(url) => widgets::cover(Some(url), 44.0, true),
        None => {
            let initial = fallback_label.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_else(|| "?".into());
            container(text(initial).size(16).font(widgets::bold()).color(theme::text()))
                .center(44)
                .style(|_| container::Style {
                    background: Some(theme::control().into()),
                    border: Border { radius: 22.0.into(), ..Default::default() },
                    ..Default::default()
                })
                .into()
        }
    }
}

fn account(app: &App) -> Element<'_, Message> {
    let s = app.settings.lock().clone();
    let infos = app.providers.account_infos(&s);
    let mut cards: Vec<Element<'_, Message>> = Vec::new();

    for info in infos {
        match info.source {
            crate::tidal::Source::Tidal => {
                let status_label = if info.signed_in {
                    crate::i18n::t("accounts.status_connected")
                } else {
                    crate::i18n::t("accounts.status_disconnected")
                };
                let display = info.account_name.clone().unwrap_or_else(|| status_label.to_string());
                let avatar = provider_avatar(info.avatar_url.clone(), info.account_name.as_deref().unwrap_or(info.display_name));
                let mut actions = row![].spacing(8).align_y(Alignment::Center);
                if info.signed_in {
                    actions = actions.push(small_button(crate::i18n::t("accounts.sync"), false, Message::TidalRefreshLibrary));
                    if let Some(url) = info.manage_url {
                        actions = actions.push(small_button(crate::i18n::t("manage"), false, Message::OpenUrl(url.into())));
                    }
                    actions = actions.push(small_button(crate::i18n::t("sign_out"), false, Message::OpenDialog(super::Dialog::SignOut)));
                } else {
                    actions = actions.push(small_button(crate::i18n::t("sign_in_to_tidal"), true, Message::StartLogin));
                }
                let head: Element<'_, Message> =
                    row![avatar, container(row_text(display, info.account_subtitle.clone())).width(Length::Fill), actions,]
                        .spacing(12)
                        .align_y(Alignment::Center)
                        .padding([14.0, ROW_X])
                        .into();

                let mut rows = vec![head];
                if info.signed_in {
                    rows.push(setting(
                        crate::i18n::t("lossless.title"),
                        Some(crate::i18n::t("lossless.desc").to_string()),
                        small_button(crate::i18n::t("lossless.start"), false, Message::LosslessStart),
                    ));
                    if app.lossless_login.is_some() {
                        let field = text_input(crate::i18n::t("lossless.paste"), &app.lossless_paste)
                            .on_input(Message::LosslessPaste)
                            .on_submit(Message::LosslessFinish)
                            .padding([8, 10])
                            .size(13)
                            .width(Length::Fill);
                        rows.push(
                            row![field, small_button(crate::i18n::t("lossless.finish"), true, Message::LosslessFinish)]
                                .spacing(10)
                                .align_y(Alignment::Center)
                                .padding([10.0, ROW_X])
                                .into(),
                        );
                    }
                    match &app.lossless_status {
                        Some(Ok(())) => rows.push(setting(crate::i18n::t("lossless.done"), None, Space::new().into())),
                        Some(Err(e)) => rows.push(setting(crate::i18n::t("lossless.failed"), Some(e.clone()), Space::new().into())),
                        None => {}
                    }
                }
                if let (Some(terms), Some(privacy)) = (info.terms_url, info.privacy_url) {
                    rows.push(setting(
                        crate::i18n::t("privacy_and_terms"),
                        None,
                        row![
                            small_button(crate::i18n::t("terms_and_conditions"), false, Message::OpenUrl(terms.into())),
                            small_button(crate::i18n::t("privacy_notice"), false, Message::OpenUrl(privacy.into())),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center)
                        .into(),
                    ));
                }
                cards.push(group(Icon::Artist, info.display_name, status_label, rows));
            }
            crate::tidal::Source::YtMusic => {
                let status_label = if !info.enabled {
                    crate::i18n::t("accounts.status_disabled")
                } else if info.signed_in {
                    crate::i18n::t("accounts.status_connected")
                } else {
                    crate::i18n::t("accounts.status_disconnected")
                };
                let mut rows = vec![setting(
                    crate::i18n::t("ytmusic.enable"),
                    Some(crate::i18n::t("ytmusic.enable_help").to_string()),
                    switch(s.ytmusic_enabled, Message::YtToggleEnabled),
                )];
                if crate::ytmusic::runtime_version().is_none() {
                    rows.push(setting(
                        crate::i18n::t("ytmusic.title"),
                        Some(crate::i18n::t("ytmusic.runtime_missing").to_string()),
                        small_button(
                            crate::i18n::t("ytmusic.download_runtime"),
                            true,
                            Message::OpenUrl(crate::ytmusic::WEBVIEW2_DOWNLOAD_URL.to_string()),
                        ),
                    ));
                } else if info.enabled {
                    let display = info.account_name.clone().unwrap_or_else(|| status_label.to_string());
                    let avatar = provider_avatar(info.avatar_url.clone(), info.account_name.as_deref().unwrap_or(info.display_name));
                    let mut actions = row![].spacing(8).align_y(Alignment::Center);
                    if info.signed_in {
                        actions = actions.push(small_button(crate::i18n::t("ytmusic.sync"), false, Message::YtRefreshLibrary));
                        if let Some(url) = info.manage_url {
                            actions = actions.push(small_button(crate::i18n::t("manage"), false, Message::OpenUrl(url.into())));
                        }
                        actions = actions.push(small_button(crate::i18n::t("ytmusic.sign_out"), false, Message::YtSignOut));
                    } else {
                        actions = actions.push(small_button(crate::i18n::t("ytmusic.sign_in"), true, Message::YtSignIn));
                        actions = actions.push(small_button(
                            crate::i18n::t("ytmusic.reset_sign_in"),
                            false,
                            Message::OpenDialog(super::Dialog::ConfirmYtResetSignIn),
                        ));
                    }
                    rows.push(
                        row![avatar, container(row_text(display, None)).width(Length::Fill), actions]
                            .spacing(12)
                            .align_y(Alignment::Center)
                            .padding([14.0, ROW_X])
                            .into(),
                    );
                    rows.push(toggle_row(
                        crate::i18n::t("ytmusic.keep_ready"),
                        crate::i18n::t("ytmusic.keep_ready_help"),
                        s.ytmusic_keep_ready,
                        "ytmusic_keep_ready",
                    ));
                    rows.push(setting(
                        crate::i18n::t("ytmusic.clear_data"),
                        Some(crate::i18n::t("ytmusic.clear_data_help").to_string()),
                        small_button(crate::i18n::t("ytmusic.clear_data"), false, Message::YtClearData),
                    ));
                }
                if let (Some(terms), Some(privacy)) = (info.terms_url, info.privacy_url) {
                    rows.push(setting(
                        crate::i18n::t("privacy_and_terms"),
                        None,
                        row![
                            small_button(crate::i18n::t("terms_and_conditions"), false, Message::OpenUrl(terms.into())),
                            small_button(crate::i18n::t("privacy_notice"), false, Message::OpenUrl(privacy.into())),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center)
                        .into(),
                    ));
                }
                cards.push(group(Icon::Link, info.display_name, crate::i18n::t("ytmusic.description"), rows));
            }
            crate::tidal::Source::Local => {
                let folder_count = crate::local::folders().len();
                let summary = crate::i18n::text("accounts.local_summary", &[folder_count.to_string(), app.local_tracks.len().to_string()]);
                let actions = row![
                    small_button(crate::i18n::t("add_music_folder"), false, Message::ChooseLocal(true)),
                    small_button(crate::i18n::t("local.manage_folders"), false, Message::SettingsTab(LOCAL_TAB)),
                ]
                .spacing(8)
                .align_y(Alignment::Center)
                .into();
                let rows = vec![setting(crate::i18n::t("local_files"), Some(summary), actions)];
                cards.push(group(Icon::Upload, info.display_name, crate::i18n::t("local.settings_description"), rows));
            }
        }
    }

    // Source priority lives with the accounts.
    let lead = s.source_priority.as_str();
    let priority_choices: Vec<(String, bool, Message)> = app
        .providers
        .priority_options()
        .into_iter()
        .enumerate()
        .map(|(idx, (id, label))| {
            let selected = if idx == 0 { app.providers.by_id(lead).is_none_or(|p| p.id() == id) } else { lead == id };
            (label.to_string(), selected, Message::SetSourcePriority(id))
        })
        .collect();
    cards.push(group(
        Icon::Library,
        crate::i18n::t("priority.title"),
        crate::i18n::t("priority.desc"),
        vec![choice_row(crate::i18n::t("priority.title"), crate::i18n::t("priority.desc").to_string(), priority_choices)],
    ));

    iced::widget::Column::with_children(cards).spacing(GROUP_GAP).into()
}

pub(crate) fn update_row_action(state: Option<&super::UpdateState>, installed: bool) -> (String, Message) {
    match state {
        None => (crate::i18n::t("about.update_idle").to_string(), Message::CheckUpdates),
        Some(super::UpdateState::Checking) => (crate::i18n::t("about.update_checking").to_string(), Message::CheckUpdates),
        Some(super::UpdateState::UpToDate) => {
            (crate::i18n::text("about.update_latest", &[env!("CARGO_PKG_VERSION").to_string()]), Message::CheckUpdates)
        }
        Some(super::UpdateState::Available(info)) if installed => {
            (crate::i18n::text("about.update_newer_install", std::slice::from_ref(&info.version)), Message::InstallUpdate)
        }
        Some(super::UpdateState::Available(info)) => {
            (crate::i18n::text("about.update_newer", std::slice::from_ref(&info.version)), Message::OpenUrl(info.html_url.clone()))
        }
        Some(super::UpdateState::Downloading(info)) => {
            (crate::i18n::text("about.update_downloading", std::slice::from_ref(&info.version)), Message::CheckUpdates)
        }
        Some(super::UpdateState::Failed { install_failed: false, .. }) => {
            (crate::i18n::t("about.update_failed").to_string(), Message::CheckUpdates)
        }
        Some(super::UpdateState::Failed { release_url, install_failed: true }) => {
            (crate::i18n::t("about.update_install_failed").to_string(), Message::OpenUrl(release_url.clone()))
        }
    }
}

fn about(app: &App) -> Element<'_, Message> {
    let (update_desc, update_msg) = update_row_action(app.update_check.as_ref(), crate::updates::is_installed_copy());
    let header = row![
        iced::widget::image(super::images::logo()).width(56).height(56),
        // As GPUI: the version as the title, what the app is under it.
        row_text(
            crate::i18n::text("app.version", &[env!("CARGO_PKG_VERSION").to_string()]),
            Some(crate::i18n::t("unofficial_tidal_client_built_with_rust_and_iced").to_string()),
        ),
    ]
    .spacing(16)
    .align_y(Alignment::Center)
    .padding([16.0, ROW_X]);
    let data_dir = crate::config::config_dir().display().to_string();
    let help = vec![
        action_row(crate::i18n::t("check_for_updates"), update_desc, update_msg),
        action_row(
            crate::i18n::t("about.report_problem"),
            crate::i18n::t("about.report_problem_desc").to_string(),
            Message::OpenUrl("https://github.com/RaunaCO/Abyss/issues/new".into()),
        ),
        action_row(crate::i18n::t("about.open_data_folder"), data_dir.clone(), Message::OpenUrl(data_dir)),
        action_row(crate::i18n::t("about.export_data"), crate::i18n::t("about.export_desc").to_string(), Message::ExportData),
    ];
    let credits: Vec<Element<'_, Message>> = [
        ("Iced 0.14 + wgpu 27", crate::i18n::t("mit_apache_2_0_interface")),
        (crate::i18n::t("credits.symphonia"), crate::i18n::t("mpl_2_0_flac_and_aac_decoding")),
        (crate::i18n::t("credits.rubato"), crate::i18n::t("mit_sinc_resampling")),
        (crate::i18n::t("credits.audio_output"), crate::i18n::t("apache_2_0_mit_audio_output")),
        (crate::i18n::t("credits.network"), crate::i18n::t("credits.mit_apache")),
        (crate::i18n::t("credits.lofty"), crate::i18n::t("credits.mit_apache")),
        (crate::i18n::t("credits.lindera"), crate::i18n::t("mit_ipadic_license_kanji_readings_romaji")),
        (crate::i18n::t("credits.pinyin"), crate::i18n::t("mit_chinese_pinyin")),
        (crate::i18n::t("credits.inter"), crate::i18n::t("sil_ofl_1_1_typeface")),
        (crate::i18n::t("credits.icons"), crate::i18n::t("apache_2_0_icons")),
    ]
    .into_iter()
    .map(|(n, l)| setting(n, Some(l.to_string()), Space::new().into()))
    .collect();
    let independent =
        setting(crate::i18n::t("independent_project"), Some(crate::i18n::t("about.unofficial_notice").to_string()), Space::new().into());
    let storage_desc = match app.cache_bytes {
        Some(bytes) => crate::i18n::text("system.cache_desc", &[fmt_bytes(bytes)]),
        None => crate::i18n::t("system.cache_measuring").to_string(),
    };
    let system = vec![
        setting(
            crate::i18n::t("system.autostart"),
            Some(crate::i18n::t("system.autostart_desc").to_string()),
            switch(app.autostart, Message::ToggleAutostart),
        ),
        setting(
            crate::i18n::t("system.cache"),
            Some(storage_desc),
            small_button(crate::i18n::t("system.cache_clear"), false, Message::ClearCache),
        ),
    ];
    let shortcuts: Vec<Element<'_, Message>> = [
        ("shortcut.play_pause", crate::i18n::t("shortcut.key_space")),
        ("shortcut.next_previous", "Ctrl+→ / Ctrl+←"),
        ("shortcut.seek", "→ / ←"),
        ("shortcut.volume", "Ctrl+↑ / Ctrl+↓"),
        ("shortcut.mute", "M"),
        ("shortcut.shuffle", "Ctrl+S"),
        ("shortcut.search", "Ctrl+F"),
        ("shortcut.back_forward", "Alt+← / Alt+→"),
        ("shortcut.home", "Ctrl+H"),
        ("shortcut.settings", "Ctrl+P"),
        ("shortcut.zoom", "Ctrl+= / Ctrl+- / Ctrl+0"),
        ("shortcut.close", "Esc"),
    ]
    .into_iter()
    .map(|(label, combo)| {
        row![row_text(crate::i18n::t(label), None), keys(combo)].spacing(12).align_y(Alignment::Center).padding([9.0, ROW_X]).into()
    })
    .collect();
    column![
        group(Icon::Track, crate::i18n::t("installed_version"), "", vec![header.into()]),
        group(Icon::Settings, crate::i18n::t("system.title"), "", system),
        group(Icon::List, crate::i18n::t("shortcut.title"), crate::i18n::t("shortcut.subtitle"), shortcuts),
        group(Icon::Link, crate::i18n::t("about.help_and_data"), "", help),
        group(Icon::List, crate::i18n::t("licenses_and_credits"), crate::i18n::t("about.components"), credits),
        group(Icon::Link, crate::i18n::t("about_the_project"), "", vec![independent]),
    ]
    .spacing(GROUP_GAP)
    .into()
}

#[cfg(test)]
mod update_row_tests {
    use super::update_row_action;
    use crate::iced_ui::{Message, UpdateState};
    use crate::updates::{ReleaseInfo, RELEASES_URL};

    fn sample_release() -> ReleaseInfo {
        ReleaseInfo {
            version: "1.9.2".into(),
            tag: "v1.9.2".into(),
            html_url: "https://github.com/RaunaCO/Abyss/releases/tag/v1.9.2".into(),
            setup_url: "https://github.com/RaunaCO/Abyss/releases/download/v1.9.2/Abyss-1.9.2-win-x64-setup.exe".into(),
            sums_url: "https://github.com/RaunaCO/Abyss/releases/download/v1.9.2/SHA256SUMS.txt".into(),
        }
    }

    #[test]
    fn update_row_retries_check_on_check_error_and_opens_release_on_install_error() {
        // Check failure: clicking retries CheckUpdates instead of opening a browser page.
        let check_err = UpdateState::Failed { release_url: RELEASES_URL.into(), install_failed: false };
        let (_, msg) = update_row_action(Some(&check_err), true);
        assert!(matches!(msg, Message::CheckUpdates), "check error must retry CheckUpdates");

        // Download / verification / install failure: clicking opens the release page.
        let release = sample_release();
        let install_err = UpdateState::Failed { release_url: release.html_url.clone(), install_failed: true };
        let (_, msg) = update_row_action(Some(&install_err), true);
        assert!(matches!(msg, Message::OpenUrl(ref u) if u == &release.html_url), "install error must open the release page");

        // Available: installed copy installs in one click; portable copy opens the release page.
        let avail = UpdateState::Available(release.clone());
        let (_, msg_installed) = update_row_action(Some(&avail), true);
        assert!(matches!(msg_installed, Message::InstallUpdate));
        let (_, msg_portable) = update_row_action(Some(&avail), false);
        assert!(matches!(msg_portable, Message::OpenUrl(ref u) if u == &release.html_url));
    }
}
