use std::time::{Duration, Instant};

use iced::advanced::widget::{tree, Operation, Tree};
use iced::advanced::{layout, overlay, renderer, Clipboard, Layout, Shell, Widget};
use iced::{mouse, window, Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector};

use super::motion;

pub use motion::{CONTROL, PANEL};

#[derive(Clone, Copy)]
pub struct Reveal {
    from: f32,
    target: bool,
    started: Instant,
    duration: Duration,
}

impl Reveal {
    pub fn closed(duration: Duration) -> Self {
        Self { from: 0.0, target: false, started: Instant::now() - duration, duration }
    }

    pub fn set(&mut self, open: bool) {
        self.set_after(open, Duration::ZERO);
    }

    /// Head for `open`, but only start moving after `delay` (the sidebar
    /// folds 150 ms after the pointer left, GPUI's `CLOSE_DELAY`). Turning
    /// back during the delay leaves it where it is.
    pub fn set_after(&mut self, open: bool, delay: Duration) {
        self.set_at(open, delay, Instant::now());
    }

    /// [`Self::set_after`] at `now`. Turning round mid-way starts from the
    /// width it has at `now` (reversible: no jump, no restart from an end).
    pub fn set_at(&mut self, open: bool, delay: Duration, now: Instant) {
        if open != self.target {
            self.from = self.progress(now, false);
            self.started = now + delay;
            self.target = open;
        }
    }

    /// The eased fraction open at `now` (1 open, 0 closed).
    pub fn fraction_at(self, now: Instant) -> f32 {
        self.progress(now, crate::shared::lyrics::reduced_motion())
    }

    pub fn visible(self) -> bool {
        self.target || self.fraction() > 0.0
    }

    pub fn fraction(self) -> f32 {
        self.fraction_at(Instant::now())
    }

    fn progress(self, now: Instant, reduced: bool) -> f32 {
        let target = f32::from(self.target);
        if reduced {
            return target;
        }
        let t = motion::progress(self.started, now, self.duration);
        self.from + (target - self.from) * motion::ease_out(t)
    }
}

/// A child laid out at the animated width itself, as GPUI's sidebar, whose
/// width changes continuously (rows, rounded corners and borders follow).
pub fn fluid<'a, Message: 'a>(child: Element<'a, Message>, motion: Reveal, closed: f32, expanded: f32) -> Element<'a, Message> {
    Element::new(Panel { child, motion, closed, expanded, mode: Mode::Fluid })
}

/// GPUI's side panel: the room opens with the eased fraction while the
/// fixed-width panel, anchored to the right edge, slides in with it and fades
/// with the same fraction (`.opacity(t)`). Iced has no group opacity: the fade
/// is drawn as a veil of the backdrop's colour `under`, which composes to
/// exactly the same pixels over a plain backdrop.
pub fn sliding<'a, Message: 'a>(child: Element<'a, Message>, motion: Reveal, expanded: f32, under: iced::Color) -> Element<'a, Message> {
    Element::new(Panel { child, motion, closed: 0.0, expanded, mode: Mode::Slide(under) })
}

#[derive(Clone, Copy)]
enum Mode {
    Fluid,
    Slide(iced::Color),
}

struct Panel<'a, Message> {
    child: Element<'a, Message>,
    motion: Reveal,
    closed: f32,
    expanded: f32,
    mode: Mode,
}

impl<Message> Widget<Message, Theme, Renderer> for Panel<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<bool>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(false)
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(self.child.as_widget())]
    }

    fn diff(&self, tree: &mut Tree) {
        self.child.as_widget().diff(&mut tree.children[0]);
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(self.closed + (self.expanded - self.closed) * self.motion.fraction()), Length::Fill)
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        let now = Instant::now();
        let reduced = crate::shared::lyrics::reduced_motion();
        let progress = self.motion.progress(now, reduced);
        *tree.state.downcast_mut::<bool>() = reduced || now >= self.motion.started + self.motion.duration;
        let width = Length::Fixed(self.closed + (self.expanded - self.closed) * progress);
        let visible = limits.resolve(width, Length::Fill, Size::ZERO);
        let inner = match self.mode {
            Mode::Fluid => visible,
            _ => Size::new(self.expanded, visible.height),
        };
        let mut child = self.child.as_widget_mut().layout(&mut tree.children[0], renderer, &layout::Limits::new(inner, inner));
        if let Mode::Slide(_) = self.mode {
            child = child.move_to(iced::Point::new(visible.width - inner.width, 0.0));
        }
        layout::Node::with_children(visible, vec![child])
    }

    fn operate(&mut self, tree: &mut Tree, layout: Layout<'_>, renderer: &Renderer, operation: &mut dyn Operation) {
        self.child.as_widget_mut().operate(&mut tree.children[0], layout.child(0), renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        if let Event::Window(window::Event::RedrawRequested(at)) = event {
            let end = self.motion.started + self.motion.duration;
            if !crate::shared::lyrics::reduced_motion() && *at < self.motion.started {
                // Waiting out a delay: one wake-up when it ends, no frames meanwhile.
                shell.request_redraw_at(self.motion.started);
            } else if !crate::shared::lyrics::reduced_motion() && *at < end {
                shell.invalidate_layout();
                // Next vsync, as GPUI: a fixed 8.3 ms timer beats against the
                // display's refresh and makes the slide judder.
                shell.request_redraw();
            } else if !*tree.state.downcast_ref::<bool>() {
                shell.invalidate_layout();
                shell.request_redraw();
            }
        }
        let Some(clip) = bounds.intersection(viewport) else { return };
        let cursor = if cursor.is_over(clip) { cursor } else { mouse::Cursor::Unavailable };
        self.child.as_widget_mut().update(&mut tree.children[0], event, layout.child(0), cursor, renderer, clipboard, shell, &clip);
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        match layout.bounds().intersection(viewport).filter(|clip| cursor.is_over(*clip)) {
            Some(clip) => self.child.as_widget().mouse_interaction(&tree.children[0], layout.child(0), cursor, &clip, renderer),
            None => mouse::Interaction::None,
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        if let Some(clip) = layout.bounds().intersection(viewport) {
            let cursor = if cursor.is_over(clip) { cursor } else { mouse::Cursor::Unavailable };
            renderer::Renderer::with_layer(renderer, clip, |renderer| {
                self.child.as_widget().draw(&tree.children[0], renderer, theme, style, layout.child(0), cursor, &clip);
                if let Mode::Slide(under) = self.mode {
                    let veil = 1.0 - self.motion.fraction();
                    if veil > 0.002 {
                        renderer::Renderer::fill_quad(
                            renderer,
                            renderer::Quad { bounds: layout.bounds(), ..Default::default() },
                            iced::Color { a: under.a * veil, ..under },
                        );
                    }
                }
            });
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        let clip = layout.bounds().intersection(viewport)?;
        self.child.as_widget_mut().overlay(&mut tree.children[0], layout.child(0), renderer, &clip, translation)
    }
}

/// Content drawn `distance` px to the side at `started`, easing back into
/// place over `duration` (GPUI's page entrance: `left((1 - t) * 26 * dir)`).
/// Only the drawing moves; layout and hit-testing stay where the page rests.
pub fn slide<'a, Message: 'a>(content: Element<'a, Message>, started: Instant, duration: Duration, distance: f32) -> Element<'a, Message> {
    Element::new(Slide { content, started, duration, distance })
}

struct Slide<'a, Message> {
    content: Element<'a, Message>,
    started: Instant,
    duration: Duration,
    distance: f32,
}

impl<Message> Slide<'_, Message> {
    fn offset(&self, now: Instant) -> f32 {
        // Reduced motion keeps the page's fade (see `pages::PageFade`) and drops the slide.
        if motion::reduced() {
            return 0.0;
        }
        (1.0 - motion::ease_out(motion::progress(self.started, now, self.duration))) * self.distance
    }
}

impl<Message> Widget<Message, Theme, Renderer> for Slide<'_, Message> {
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        self.content.as_widget_mut().layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(&mut self, tree: &mut Tree, layout: Layout<'_>, renderer: &Renderer, operation: &mut dyn Operation) {
        self.content.as_widget_mut().operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        if let Event::Window(window::Event::RedrawRequested(at)) = event {
            if self.offset(*at).abs() > 0.05 {
                shell.request_redraw();
            }
        }
        self.content.as_widget_mut().update(&mut tree.children[0], event, layout, cursor, renderer, clipboard, shell, viewport);
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let dx = self.offset(Instant::now());
        if dx.abs() < 0.05 {
            self.content.as_widget().draw(&tree.children[0], renderer, theme, style, layout, cursor, viewport);
            return;
        }
        use iced::advanced::Renderer as _;
        renderer.with_layer(layout.bounds(), |renderer| {
            renderer.with_translation(Vector::new(dx, 0.0), |renderer| {
                self.content.as_widget().draw(&tree.children[0], renderer, theme, style, layout, cursor, viewport);
            });
        });
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(&tree.children[0], layout, cursor, viewport, renderer)
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        self.content.as_widget_mut().overlay(&mut tree.children[0], layout, renderer, viewport, translation)
    }
}

/// Content that unfolds downwards (the collection's album under its row):
/// its height grows from nothing to its own while it drops a few px into
/// place, clipped to the room it has so far; `open == false` folds it away.
/// At rest it draws unclipped (the pane's shadow reaches past its bounds).
pub fn unfold<'a, Message: 'a>(content: Element<'a, Message>, started: Instant, open: bool) -> Element<'a, Message> {
    Element::new(Unfold { content, started, open })
}

struct Unfold<'a, Message> {
    content: Element<'a, Message>,
    started: Instant,
    open: bool,
}

impl<Message> Unfold<'_, Message> {
    const DROP: f32 = 18.0;

    fn duration(&self) -> Duration {
        if self.open {
            motion::UNFOLD
        } else {
            motion::FOLD
        }
    }

    /// The share of its height shown at `now` (1 at rest when open).
    fn fraction(&self, now: Instant) -> f32 {
        let target = f32::from(self.open);
        if motion::reduced() {
            return target;
        }
        let e = motion::ease_out_soft(motion::progress(self.started, now, self.duration()));
        if self.open {
            e
        } else {
            1.0 - e
        }
    }

    fn moving(&self, now: Instant) -> bool {
        !motion::reduced() && now < self.started + self.duration()
    }
}

impl<Message> Widget<Message, Theme, Renderer> for Unfold<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<bool>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(false)
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        Size::new(self.content.as_widget().size().width, Length::Shrink)
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        let now = Instant::now();
        *tree.state.downcast_mut::<bool>() = !self.moving(now);
        let child = self.content.as_widget_mut().layout(&mut tree.children[0], renderer, limits);
        let full = child.size();
        layout::Node::with_children(Size::new(full.width, full.height * self.fraction(now)), vec![child])
    }

    fn operate(&mut self, tree: &mut Tree, layout: Layout<'_>, renderer: &Renderer, operation: &mut dyn Operation) {
        self.content.as_widget_mut().operate(&mut tree.children[0], layout.child(0), renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        if let Event::Window(window::Event::RedrawRequested(at)) = event {
            if self.moving(*at) {
                shell.invalidate_layout();
                shell.request_redraw();
            } else if !*tree.state.downcast_ref::<bool>() {
                // One last layout at the resting height.
                shell.invalidate_layout();
                shell.request_redraw();
            }
        }
        let Some(clip) = layout.bounds().intersection(viewport) else { return };
        let cursor = if cursor.is_over(clip) { cursor } else { mouse::Cursor::Unavailable };
        self.content.as_widget_mut().update(&mut tree.children[0], event, layout.child(0), cursor, renderer, clipboard, shell, &clip);
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        match layout.bounds().intersection(viewport).filter(|clip| cursor.is_over(*clip)) {
            Some(clip) => self.content.as_widget().mouse_interaction(&tree.children[0], layout.child(0), cursor, &clip, renderer),
            None => mouse::Interaction::None,
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let now = Instant::now();
        let f = self.fraction(now);
        let child = layout.child(0);
        if !self.moving(now) {
            if f > 0.0 {
                self.content.as_widget().draw(&tree.children[0], renderer, theme, style, child, cursor, viewport);
            }
            return;
        }
        let bounds = layout.bounds();
        if bounds.height < 0.5 {
            return;
        }
        // Clipped to the room so far; wide enough for the pane's side shadow.
        let room = Rectangle { x: bounds.x - 40.0, width: bounds.width + 80.0, ..bounds };
        let Some(clip) = room.intersection(viewport) else { return };
        let dy = -(1.0 - f) * Self::DROP;
        use iced::advanced::Renderer as _;
        renderer.with_layer(clip, |renderer| {
            renderer.with_translation(Vector::new(0.0, dy), |renderer| {
                self.content.as_widget().draw(&tree.children[0], renderer, theme, style, child, mouse::Cursor::Unavailable, &clip);
            });
        });
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        self.content.as_widget_mut().overlay(&mut tree.children[0], layout.child(0), renderer, viewport, translation)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggling_fast_reverses_from_where_it_is_and_never_accumulates() {
        let t0 = Instant::now();
        let mut r = Reveal::closed(PANEL);
        let mut now = t0;
        let mut last = r.progress(now, false);
        // Open/close every 40 ms, ten times: each turn starts where the panel is.
        for i in 0..10 {
            now += Duration::from_millis(40);
            let before = r.progress(now, false);
            r.set_at(i % 2 == 0, Duration::ZERO, now);
            let after = r.progress(now, false);
            assert!((after - before).abs() < 1e-6, "turn {i}: jumped {before} -> {after}");
            assert!((0.0..=1.0).contains(&after));
            last = after;
        }
        // Last asked for: closed (i = 9). It gets there within one PANEL, from where it was.
        assert!(last > 0.0);
        assert_eq!(r.progress(now + PANEL, false), 0.0);
        let mid = r.progress(now + PANEL / 4, false);
        assert!(mid < last, "heads for closed at once: {mid} vs {last}");
    }

    #[test]
    fn revealing_and_closing_follow_the_same_curve_and_reduced_motion_snaps() {
        let at = Instant::now();
        let open = Reveal { from: 0.0, target: true, started: at, duration: PANEL };
        assert_eq!(open.progress(at, false), 0.0);
        assert_eq!(open.progress(at, true), 1.0);
        let halfway = open.progress(at + PANEL / 2, false);
        assert!((halfway - 0.9375).abs() < 0.0001);
        let closing = Reveal { from: halfway, target: false, started: at, duration: PANEL };
        assert_eq!(closing.progress(at, false), halfway);
        assert_eq!(closing.progress(at + PANEL, false), 0.0);
        assert_eq!(closing.progress(at, true), 0.0);
    }
}
