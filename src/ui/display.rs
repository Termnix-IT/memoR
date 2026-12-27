//! How the body text is shown. Its zoom and whether long lines wrap apply to every tab; the
//! session keeps the zoom and config.toml the wrapping. What the bar over the text sets, the edit
//! lock and the full width, belongs to one tab and stays with it in the session.

use gpui::{
    AnyElement, DispatchPhase, PinchEvent, ScrollDelta, ScrollEvent, TouchPhase, canvas, px,
};

use super::action_bar::{ActionBar, BarButton};
use super::*;
use crate::assets::icon::{EDIT_LOCK, EDIT_UNLOCK, FULL_WIDTH};
use crate::theme::zoom;

const EDIT_LOCKED: &str = "編集ロック中です。Alt+Lで解除できます。";

impl MemorWindow {
    pub(super) fn zoom_in(&mut self, _: &ZoomIn, _: &mut Window, cx: &mut Context<Self>) {
        self.step_zoom(true, cx);
    }

    pub(super) fn zoom_out(&mut self, _: &ZoomOut, _: &mut Window, cx: &mut Context<Self>) {
        self.step_zoom(false, cx);
    }

    pub(super) fn reset_zoom(&mut self, _: &ResetZoom, _: &mut Window, cx: &mut Context<Self>) {
        self.wheel_zoom = 0.;
        self.pinch_zoom = 0.;
        self.set_zoom(zoom::DEFAULT, cx);
    }

    fn step_zoom(&mut self, zoom_in: bool, cx: &mut Context<Self>) {
        let current = Theme::global(cx).zoom;
        self.set_zoom(zoom::step(current, zoom_in), cx);
    }

    pub(super) fn set_zoom(&mut self, value: u16, cx: &mut Context<Self>) {
        let value = zoom::clamp(value);
        let theme = Theme::global_mut(cx);
        if theme.zoom == value {
            return;
        }
        theme.zoom = value;
        self.schedule_session_save(cx);
        cx.notify();
    }

    pub(super) fn toggle_soft_wrap(
        &mut self,
        _: &ToggleSoftWrap,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.closing {
            return;
        }
        let soft_wrap = !self.config.editor.soft_wrap;
        self.change_config(Change::SoftWrap(soft_wrap), window, cx);
        // Alt+Z is easy to press by mistake, and nothing else on screen says what changed.
        let message = if soft_wrap {
            "折り返しをオンにしました。"
        } else {
            "折り返しをオフにしました。"
        };
        self.show_notice(Notice::info(message), cx);
    }

    /// Wraps the open texts as the settings say. Tabs not loaded yet do so when their editor is
    /// made.
    pub(super) fn apply_soft_wrap(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let soft_wrap = self.config.editor.soft_wrap;
        for tab in &self.tabs {
            if let Some(editor) = tab.editor() {
                editor.update(cx, |editor, cx| editor.set_soft_wrap(soft_wrap, window, cx));
            }
        }
        cx.notify();
    }

    pub(super) fn toggle_edit_lock(
        &mut self,
        _: &ToggleEditLock,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Text the IME is still converting was typed before the lock, so it goes in.
        self.finish_composing(self.active, window, cx);
        let Some(tab) = self.active_view_tab() else {
            return;
        };
        let locked = !tab.view.locked;
        tab.view.locked = locked;
        if let Some(editor) = tab.editor() {
            editor.update(cx, |editor, cx| editor.set_locked(locked, cx));
        }
        self.drop_edit_locked_notice();
        self.schedule_session_save(cx);
        cx.notify();
    }

    /// Typing that goes nowhere looks like a fault unless something says why.
    pub(super) fn tell_edit_locked(&mut self, cx: &mut Context<Self>) {
        self.show_notice(Notice::info(EDIT_LOCKED), cx);
    }

    /// Once the text is unlocked or another tab is open, the notice would speak of a text that
    /// can be changed.
    pub(super) fn drop_edit_locked_notice(&mut self) {
        if (self.notice.as_ref()).is_some_and(|notice| notice.text() == EDIT_LOCKED) {
            self.notice = None;
        }
    }

    pub(super) fn toggle_full_width(
        &mut self,
        _: &ToggleFullWidth,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(tab) = self.active_view_tab() {
            tab.view.full_width = !tab.view.full_width;
            self.schedule_session_save(cx);
            cx.notify();
        }
    }

    /// The open tab, if it has a text to show. Its keys do nothing where its buttons are not
    /// there to show what they did.
    fn active_view_tab(&mut self) -> Option<&mut Tab> {
        (self.tabs.get_mut(self.active)).filter(|tab| !matches!(tab.body, Body::Unreadable))
    }

    /// The bar over the top right corner of the open tab's text.
    pub(super) fn action_bar(&self, cx: &mut Context<Self>) -> Option<ActionBar> {
        let tab = self.tabs.get(self.active)?;
        if matches!(tab.body, Body::Unreadable) {
            return None;
        }
        let TabView { locked, full_width } = tab.view;
        let (width, lock) = (cx.entity(), cx.entity());
        Some(ActionBar::new(vec![
            BarButton {
                id: "action-full-width",
                icon: FULL_WIDTH,
                tooltip: if full_width {
                    "読みやすい幅に戻す（Alt+W）"
                } else {
                    "ウィンドウの幅いっぱいに表示する（Alt+W）"
                },
                on: full_width,
                on_click: Rc::new(move |window, cx| {
                    width.update(cx, |this, cx| {
                        this.toggle_full_width(&ToggleFullWidth, window, cx)
                    });
                }),
            },
            BarButton {
                id: "action-edit-lock",
                icon: if locked { EDIT_LOCK } else { EDIT_UNLOCK },
                tooltip: if locked {
                    "編集ロックを解除する（Alt+L）"
                } else {
                    "編集をロックする（Alt+L）"
                },
                on: locked,
                on_click: Rc::new(move |window, cx| {
                    lock.update(cx, |this, cx| {
                        this.toggle_edit_lock(&ToggleEditLock, window, cx)
                    });
                }),
            },
        ]))
    }

    /// Ctrl+wheel zooms: a notch of a mouse wheel is a step, and so is every
    /// [`zoom::TOUCHPAD_STEP`] of touchpad scrolling.
    fn zoom_by_wheel(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let steps = match event.delta {
            ScrollDelta::Lines(lines) => {
                self.wheel_zoom = 0.;
                if lines.y == 0. {
                    0
                } else {
                    lines.y.signum() as i32
                }
            }
            ScrollDelta::Pixels(pixels) => {
                // What is left from an earlier gesture does not count towards this one.
                if event.touch_phase == TouchPhase::Started {
                    self.wheel_zoom = 0.;
                }
                self.wheel_zoom += f32::from(pixels.y);
                let steps = (self.wheel_zoom / zoom::TOUCHPAD_STEP).trunc();
                self.wheel_zoom -= steps * zoom::TOUCHPAD_STEP;
                steps as i32
            }
        };
        for _ in 0..steps.unsigned_abs() {
            self.step_zoom(steps > 0, cx);
        }
    }

    /// A touchpad pinch zooms a step each time it grows or shrinks by [`zoom::PINCH_STEP`].
    /// Windows does not turn the pinch into Ctrl+wheel for GPUI, which takes touchpad
    /// gestures itself.
    fn zoom_by_pinch(&mut self, event: &PinchEvent, cx: &mut Context<Self>) {
        if event.phase == TouchPhase::Started {
            self.pinch_zoom = 0.;
        }
        // Each event tells how much the pinch has grown since the last one, as a factor less
        // one, so the logarithms add up.
        let factor = 1. + event.delta;
        if !factor.is_finite() || factor <= 0. {
            self.pinch_zoom = 0.;
            return;
        }
        self.pinch_zoom += factor.ln();
        let step = zoom::PINCH_STEP.ln();
        let steps = (self.pinch_zoom / step).trunc();
        self.pinch_zoom -= steps * step;
        // No gesture goes further than the whole range at once.
        let most = i32::from((zoom::MAX - zoom::MIN) / zoom::STEP);
        let steps = (steps as i32).clamp(-most, most);
        for _ in 0..steps.unsigned_abs() {
            self.step_zoom(steps > 0, cx);
        }
        // What is left counts towards nothing once the fingers are lifted.
        if matches!(event.phase, TouchPhase::Ended | TouchPhase::Cancelled) {
            self.pinch_zoom = 0.;
        }
    }

    /// Catches Ctrl+wheel before the text or a list scrolls with it, and touchpad pinches.
    /// Put it in the window before anything that scrolls: listeners hear the wheel first in
    /// the order they were added.
    pub(super) fn wheel_zoom_listener(&self, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.weak_entity();
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let wheel = this.clone();
                window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                    // A sideways scroll (a tilted wheel, or Shift with the wheel) still scrolls.
                    let vertical = match event.delta {
                        ScrollDelta::Lines(lines) => lines.y != 0.,
                        ScrollDelta::Pixels(pixels) => pixels.y != px(0.),
                    };
                    if phase != DispatchPhase::Capture
                        || !event.modifiers.control
                        || !vertical
                        || window.has_active_prompt()
                    {
                        return;
                    }
                    cx.stop_propagation();
                    wheel
                        .update(cx, |this, cx| this.zoom_by_wheel(event, cx))
                        .ok();
                });
                let pinch = this.clone();
                window.on_mouse_event(move |event: &PinchEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    if window.has_active_prompt() {
                        // A pinch begun behind a dialog starts afresh.
                        pinch.update(cx, |this, _| this.pinch_zoom = 0.).ok();
                        return;
                    }
                    cx.stop_propagation();
                    pinch
                        .update(cx, |this, cx| this.zoom_by_pinch(event, cx))
                        .ok();
                });
            },
        )
        .absolute()
        .size_full()
        .into_any_element()
    }
}
