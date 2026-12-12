//! Shared pointer intent for nested menus, including cancellable hover grace.
//!
//! Feed trigger enter/move events into `enter`/`moved`, then open immediately
//! on `Open`, or use `defer` on `Defer`. The deferred callback must check that
//! its parent and source submenu are still open and its target is still pending.
//! Call `leave` on trigger exit, `cancel` on clicks/keyboard/dismissal, and
//! `contains_pointer` from a window mouse listener to dismiss outside the safe
//! trigger → child corridor. This works for children on either side.

use gpui::{Bounds, Context, Pixels, Point, Task, px};
use std::time::Duration;

#[derive(Debug, PartialEq, Eq)]
pub enum HoverAction {
    None,
    Open,
    Defer,
}

pub struct HoverIntent<K> {
    origin: Option<Point<Pixels>>,
    pending: Option<K>,
    pointer: Option<Point<Pixels>>,
    task: Option<Task<()>>,
}

impl<K> Default for HoverIntent<K> {
    fn default() -> Self {
        Self {
            origin: None,
            pending: None,
            pointer: None,
            task: None,
        }
    }
}

impl<K: Clone + PartialEq> HoverIntent<K> {
    pub fn cancel(&mut self) {
        self.task = None;
        self.pending = None;
        self.pointer = None;
    }

    pub fn reset(&mut self) {
        self.cancel();
        self.origin = None;
    }

    pub fn record_origin(&mut self, pointer: Point<Pixels>) {
        self.origin = Some(pointer);
    }

    pub fn pending(&self) -> Option<&K> {
        self.pending.as_ref()
    }

    fn toward_child(
        &self,
        pointer: Point<Pixels>,
        bounds: Option<Bounds<Pixels>>,
        left: bool,
    ) -> bool {
        self.origin
            .zip(bounds)
            .is_some_and(|(origin, bounds)| corridor(origin, pointer, bounds, left))
    }

    pub fn enter(
        &mut self,
        current: Option<&K>,
        target: &K,
        pointer: Point<Pixels>,
        bounds: Option<Bounds<Pixels>>,
        left: bool,
    ) -> HoverAction {
        self.cancel();
        if current == Some(target) {
            self.record_origin(pointer);
            return HoverAction::None;
        }
        if current.is_some() && self.toward_child(pointer, bounds, left) {
            self.pending = Some(target.clone());
            self.pointer = Some(pointer);
            HoverAction::Defer
        } else {
            HoverAction::Open
        }
    }

    pub fn moved(
        &mut self,
        current: Option<&K>,
        target: &K,
        pointer: Point<Pixels>,
        bounds: Option<Bounds<Pixels>>,
        left: bool,
    ) -> HoverAction {
        if current == Some(target) {
            self.record_origin(pointer);
        } else if self.pending() == Some(target) {
            let forward = self.pointer.map_or(0.0, |previous| {
                f32::from(pointer.x - previous.x) * if left { -1.0 } else { 1.0 }
            });
            if !self.toward_child(pointer, bounds, left) || forward <= -2.0 {
                self.cancel();
                return HoverAction::Open;
            } else if forward >= 2.0 {
                // Renew grace while progressing toward the child; a pause switches.
                return self.enter(current, target, pointer, bounds, left);
            }
        }
        HoverAction::None
    }

    pub fn leave(&mut self, target: &K) {
        if self.pending() == Some(target) {
            self.cancel();
        }
    }

    pub fn contains_pointer(
        &mut self,
        trigger: Bounds<Pixels>,
        child: Option<Bounds<Pixels>>,
        pointer: Point<Pixels>,
        left: bool,
    ) -> bool {
        if trigger.contains(&pointer) {
            self.record_origin(pointer);
            return true;
        }
        let Some(child) = child else { return true };
        child.contains(&pointer) || self.toward_child(pointer, Some(child), left)
    }

    pub fn defer<T: 'static>(
        &mut self,
        cx: &mut Context<T>,
        apply: impl FnOnce(&mut T, &mut Context<T>) + 'static,
    ) {
        self.task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
            let _ = this.update(cx, apply);
        }));
    }
}

/// Triangle from the active trigger's last pointer position to the near child edge.
fn corridor(
    origin: Point<Pixels>,
    pointer: Point<Pixels>,
    submenu: Bounds<Pixels>,
    on_left: bool,
) -> bool {
    let edge = if on_left {
        submenu.right()
    } else {
        submenu.left()
    };
    let direction = if on_left { -1.0 } else { 1.0 };
    let distance = f32::from(edge - origin.x) * direction;
    let advance = f32::from(pointer.x - origin.x) * direction;
    if distance <= 0.0 || advance <= 0.0 || advance > distance + 8.0 {
        return false;
    }
    let fraction = (advance / distance).min(1.0);
    let top = origin.y + (submenu.top() - px(8.0) - origin.y) * fraction;
    let bottom = origin.y + (submenu.bottom() + px(8.0) - origin.y) * fraction;
    pointer.y >= top && pointer.y <= bottom
}
