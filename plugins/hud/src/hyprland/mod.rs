//! The HUD on Hyprland: each section a card on its own layer-shell surface,
//! over every window of the focused monitor, in Noctalia's colors, stacked
//! in the configured order as one column.
mod card;
mod dictation;
mod open;

use crate::{
    NAMESPACE, config, dictation as running,
    section::{Color, Section, Span, Text},
    sources::Source,
};
use anyhow::Result;
use muxscope_hyprland_ui::{
    panel::{self, Level, Options, Panel},
    theme::Theme,
};
use muxscope_protocol::Heartbeat;
use muxscope_ui_common::{
    icons::IconSet,
    plugin::{terminating, watch_termination},
};
use std::time::{Duration, Instant};

/// How long a failed click stays in its card's header.
const NOTICE: Duration = Duration::from_secs(5);
const WATCHDOG: Duration = Duration::from_secs(120);

/// Whether a Hyprland desktop runs for this session.
pub fn running() -> bool {
    muxscope_hyprland_ui::hyprland::display().is_ok()
}

pub fn serve(loaded: config::Loaded) -> Result<()> {
    // Before any thread starts.
    panel::init()?;
    watch_termination()?;
    let icons = IconSet::detect(loaded.icons);
    let mut panel = Panel::new(Options {
        namespace: NAMESPACE,
        level: match loaded.hud.layer {
            config::Layer::Top => Level::Top,
            config::Layer::Overlay => Level::Overlay,
        },
        monitor: loaded.hud.monitor.clone(),
        width: loaded.hud.width_px,
        opacity: loaded.hud.opacity,
        font_size: loaded.hud.font_size,
    })?;
    // The cards in their order; `placed[i]` is section i's card.
    let mut sources = Vec::new();
    let mut sections = Vec::new();
    let mut placed = Vec::new();
    let mut spoken = 0;
    let mut listed = loaded.hud.shown();
    for id in loaded.hud.order() {
        if id == running::ID {
            spoken = panel.cards.len();
            panel.add(
                running::ID,
                icons.get(running::ICON),
                running::TITLE,
                false,
                None,
            );
            continue;
        }
        let configured = listed.next().expect("each listed section has a card");
        let source = Source::new(configured)?;
        let waiting = source.waiting(&icons);
        placed.push(panel.cards.len());
        panel.add(
            configured.id(),
            &waiting.icon,
            &waiting.title,
            loaded.hud.hovers(configured.id()),
            configured.font_size(),
        );
        sections.push(waiting);
        sources.push(source);
    }
    let mut display = dictation::Display::new(&mut panel.cards[spoken], &icons)?;
    let socket = loaded.socket.clone();
    let (clicks, failed) = crate::open::clicks(move |pane| open::open(&socket, pane))?;
    let heartbeat = Heartbeat::new("HUD panel", WATCHDOG);
    let mut notices: Vec<Option<(String, Instant)>> = vec![None; sections.len()];
    let mut shown: Vec<Option<(Section, Theme)>> = vec![None; sections.len()];
    panel::run(panel, card::CSS, move |panel, theme| {
        heartbeat.beat();
        if terminating() {
            return Ok(false);
        }
        display.poll(&mut panel.cards[spoken], theme)?;
        for (source, section) in sources.iter_mut().zip(&mut sections) {
            if let Some(next) = source.poll(&icons)? {
                *section = next.clean();
            }
        }
        while let Ok((index, error)) = failed.try_recv() {
            if let Some(notice) = notices.get_mut(index) {
                *notice = Some((error, Instant::now()));
            }
        }
        for (index, &card) in placed.iter().enumerate() {
            let card = &panel.cards[card];
            let mut section = sections[index].clone();
            if let Some((error, at)) = &notices[index]
                && at.elapsed() < NOTICE
            {
                section.summary = Text::Spans(vec![Span::new(error.clone(), Color::Error)]);
            }
            if shown[index]
                .as_ref()
                .is_none_or(|(old, styled)| *old != section || styled != theme)
            {
                card::show(card, index, &section, theme, &clicks);
                shown[index] = Some((section, theme.clone()));
            }
        }
        Ok(true)
    })
}
