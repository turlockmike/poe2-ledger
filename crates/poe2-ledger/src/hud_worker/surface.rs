//! The passive HUD overlay surface: create on demand with backoff, draw, and drop when broken.

use anyhow::Result;
use poe2_core::models::{HudScene, PixelBox};
use poe2_win::overlay::win::CompositionHud;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Wait after a failed create or draw before the overlay window is created again.
const RETRY_BACKOFF: Duration = Duration::from_millis(500);

/// What the worker needs from an overlay window. Production uses [`CompositionHud`]; tests use a
/// fake so no window is ever opened.
pub(crate) trait HudSurface {
    fn draw(&mut self, scene: &HudScene) -> Result<()>;
    fn clear(&mut self);
    fn set_capture_visible(&self, visible: bool);
}

impl HudSurface for CompositionHud {
    fn draw(&mut self, scene: &HudScene) -> Result<()> {
        CompositionHud::draw(self, scene)
    }
    fn clear(&mut self) {
        CompositionHud::clear(self);
    }
    fn set_capture_visible(&self, visible: bool) {
        CompositionHud::set_capture_visible(self, visible);
    }
}

type CreateSurface = Box<dyn Fn(PixelBox, Option<&Path>) -> Result<Box<dyn HudSurface>>>;

/// Result of making sure an overlay window exists.
#[derive(Debug)]
pub(crate) enum Ensured {
    Ready,
    /// A recent failure is still backing off; nothing was attempted.
    Backoff,
    Failed(anyhow::Error),
}

/// Result of [`HudSlot::show`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Shown {
    /// No window: creating it failed or is backing off. `visible` is unchanged.
    NoSurface,
    /// The broken window was dropped and `visible` is now false.
    DrawFailed,
    /// The scene is on screen and `visible` is now true.
    Drawn,
}

/// Owner of the at-most-one overlay window.
pub(crate) struct HudSlot {
    surface: Option<Box<dyn HudSurface>>,
    /// Whether the worker considers a scene to be on screen.
    pub(crate) visible: bool,
    retry_after: Option<Instant>,
    div_icon: Option<PathBuf>,
    create: CreateSurface,
}

impl HudSlot {
    pub(crate) fn new(div_icon: Option<PathBuf>) -> Self {
        Self::with_factory(
            div_icon,
            Box::new(|client_box, icon| {
                Ok(Box::new(CompositionHud::create(client_box, icon)?) as Box<dyn HudSurface>)
            }),
        )
    }

    pub(crate) fn with_factory(div_icon: Option<PathBuf>, create: CreateSurface) -> Self {
        Self {
            surface: None,
            visible: false,
            retry_after: None,
            div_icon,
            create,
        }
    }

    /// Create the window if there is none and no backoff is running.
    pub(crate) fn ensure(&mut self, client_box: PixelBox) -> Ensured {
        if self.surface.is_some() {
            return Ensured::Ready;
        }
        if self.retry_after.is_some_and(|at| Instant::now() < at) {
            return Ensured::Backoff;
        }
        match (self.create)(client_box, self.div_icon.as_deref()) {
            Ok(created) => {
                self.surface = Some(created);
                self.retry_after = None;
                Ensured::Ready
            }
            Err(e) => {
                self.retry_after = Some(Instant::now() + RETRY_BACKOFF);
                Ensured::Failed(e)
            }
        }
    }

    /// Draw on the existing window and mark it visible. A failed draw drops the window, marks it
    /// hidden and starts the backoff. `None` when there is no window.
    pub(crate) fn draw(&mut self, scene: &HudScene) -> Option<Result<()>> {
        let result = self.surface.as_mut()?.draw(scene);
        self.visible = result.is_ok();
        if result.is_err() {
            self.surface = None;
            self.retry_after = Some(Instant::now() + RETRY_BACKOFF);
        }
        Some(result)
    }

    /// [`Self::ensure`] then [`Self::draw`], logging failures as "... failed for `what`".
    pub(crate) fn show(&mut self, client_box: PixelBox, scene: &HudScene, what: &str) -> Shown {
        if let Ensured::Failed(e) = self.ensure(client_box) {
            tracing::warn!(error = %e, "HUD create failed for {what}");
        }
        match self.draw(scene) {
            None => Shown::NoSurface,
            Some(Ok(())) => Shown::Drawn,
            Some(Err(e)) => {
                tracing::warn!(error = %e, "HUD draw failed for {what}");
                Shown::DrawFailed
            }
        }
    }

    /// Best-effort update of an existing window: never creates one, ignores draw errors, and
    /// leaves `visible` alone.
    pub(crate) fn redraw(&mut self, scene: &HudScene) {
        if let Some(h) = &mut self.surface {
            let _ = h.draw(scene);
        }
    }

    /// Blank the window. Leaves `visible` to the caller, because call sites differ.
    pub(crate) fn clear(&mut self) {
        if let Some(h) = &mut self.surface {
            h.clear();
        }
    }

    /// Destroy the window.
    pub(crate) fn release(&mut self) {
        self.surface = None;
    }

    /// The window when a scene is on screen, i.e. when a capture has to exclude it.
    pub(crate) fn on_screen(&self) -> Option<&dyn HudSurface> {
        if self.visible {
            self.surface.as_deref()
        } else {
            None
        }
    }
}

/// Fake overlay for worker tests.
#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    /// Shared record of what a fake overlay was asked to do, plus switches to make it fail.
    #[derive(Default)]
    pub(crate) struct FakeLog {
        pub(crate) created: Cell<u32>,
        pub(crate) dropped: Cell<u32>,
        pub(crate) cleared: Cell<u32>,
        pub(crate) scenes: RefCell<Vec<HudScene>>,
        pub(crate) fail_create: Cell<bool>,
        pub(crate) fail_draw: Cell<bool>,
    }

    struct FakeSurface(Rc<FakeLog>);

    impl HudSurface for FakeSurface {
        fn draw(&mut self, scene: &HudScene) -> Result<()> {
            if self.0.fail_draw.get() {
                anyhow::bail!("fake draw failure");
            }
            self.0.scenes.borrow_mut().push(scene.clone());
            Ok(())
        }
        fn clear(&mut self) {
            self.0.cleared.set(self.0.cleared.get() + 1);
        }
        fn set_capture_visible(&self, _visible: bool) {}
    }

    impl Drop for FakeSurface {
        fn drop(&mut self) {
            self.0.dropped.set(self.0.dropped.get() + 1);
        }
    }

    pub(crate) fn fake_slot() -> (HudSlot, Rc<FakeLog>) {
        let log = Rc::new(FakeLog::default());
        let for_factory = Rc::clone(&log);
        let slot = HudSlot::with_factory(
            None,
            Box::new(move |_, _| {
                for_factory.created.set(for_factory.created.get() + 1);
                if for_factory.fail_create.get() {
                    anyhow::bail!("fake create failure");
                }
                Ok(Box::new(FakeSurface(Rc::clone(&for_factory))) as Box<dyn HudSurface>)
            }),
        );
        (slot, log)
    }
}

#[cfg(test)]
mod tests {
    use super::fake::fake_slot;
    use super::*;
    use crate::hud_worker::decide::empty_scene;

    const BOX: PixelBox = PixelBox {
        x: 0,
        y: 0,
        width: 2560,
        height: 1440,
    };

    fn scene() -> HudScene {
        empty_scene(BOX, &Default::default())
    }

    #[test]
    fn one_window_is_created_lazily_and_reused() {
        let (mut slot, log) = fake_slot();
        slot.redraw(&scene());
        slot.clear();
        assert_eq!(
            log.created.get(),
            0,
            "redraw and clear must never open a window"
        );
        assert_eq!(slot.show(BOX, &scene(), "test"), Shown::Drawn);
        assert_eq!(slot.show(BOX, &scene(), "test"), Shown::Drawn);
        assert!(slot.visible && slot.on_screen().is_some());
        assert_eq!((log.created.get(), log.scenes.borrow().len()), (1, 2));
    }

    #[test]
    fn failed_create_backs_off_and_keeps_the_visible_flag() {
        let (mut slot, log) = fake_slot();
        log.fail_create.set(true);
        slot.visible = true;
        assert_eq!(slot.show(BOX, &scene(), "test"), Shown::NoSurface);
        assert!(matches!(slot.ensure(BOX), Ensured::Backoff));
        assert_eq!(log.created.get(), 1, "no second attempt during the backoff");
        assert!(slot.visible);

        slot.retry_after = Some(Instant::now());
        log.fail_create.set(false);
        assert_eq!(slot.show(BOX, &scene(), "test"), Shown::Drawn);
        assert!(slot.retry_after.is_none());
    }

    #[test]
    fn failed_draw_drops_the_window_and_backs_off() {
        let (mut slot, log) = fake_slot();
        assert_eq!(slot.show(BOX, &scene(), "test"), Shown::Drawn);
        log.fail_draw.set(true);
        assert_eq!(slot.show(BOX, &scene(), "test"), Shown::DrawFailed);
        assert!(!slot.visible && slot.on_screen().is_none());
        assert_eq!(log.dropped.get(), 1);
        let left = slot.retry_after.unwrap() - Instant::now();
        assert!(left > Duration::from_millis(300) && left <= RETRY_BACKOFF);
        assert_eq!(slot.show(BOX, &scene(), "test"), Shown::NoSurface);
    }

    #[test]
    fn failed_redraw_keeps_the_window_and_the_visible_flag() {
        let (mut slot, log) = fake_slot();
        slot.show(BOX, &scene(), "test");
        log.fail_draw.set(true);
        slot.redraw(&scene());
        assert!(slot.visible);
        assert_eq!(log.dropped.get(), 0);
    }

    #[test]
    fn clear_and_release_leave_the_visible_flag_to_the_caller() {
        let (mut slot, log) = fake_slot();
        slot.show(BOX, &scene(), "test");
        slot.clear();
        assert!(slot.visible);
        assert_eq!((log.cleared.get(), log.dropped.get()), (1, 0));
        slot.release();
        assert!(slot.visible && slot.on_screen().is_none());
        assert_eq!(log.dropped.get(), 1);
    }
}
