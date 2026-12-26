//! How the body text is shown: its zoom and whether long lines wrap. Both apply to every
//! tab; the session keeps the zoom and config.toml the wrapping.

use gpui::{
    AnyElement, DispatchPhase, PinchEvent, ScrollDelta, ScrollEvent, TouchPhase, canvas, px,
};

use super::*;
use crate::theme::zoom;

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
