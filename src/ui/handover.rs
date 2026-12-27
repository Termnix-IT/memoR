//! Files handed over by memoR started again (see `instance.rs`).

use super::*;

/// How often to look again whether the dialog that holds back handed-over files has closed.
const DIALOG_POLL: Duration = Duration::from_millis(200);

impl MemorWindow {
    /// Opens the files that later starts hand over, bringing the window to the front each
    /// time, also when a start brings no files.
    pub(super) fn receive_handovers(
        &self,
        inbox: Rc<Inbox>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        cx.spawn_in(window, async move |this, cx| {
            while let Some(paths) = inbox.recv().await {
                let received = this.update_in(cx, |this, window, cx| {
                    platform::bring_to_front(window, cx);
                    this.handed_over.extend(paths);
                    this.open_handed_over(window, cx);
                });
                if received.is_err() {
                    return;
                }
            }
        })
    }

    /// Opens the handed-over files, unless a dialog is waiting for an answer or the window
    /// is closing: tabs opening behind a dialog would change what it asks about. They then
    /// open once the dialog has closed.
    pub(super) fn open_handed_over(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.handed_over.is_empty() {
            return;
        }
        if !self.holds_handovers(window) {
            let paths = std::mem::take(&mut self.handed_over);
            self.open_paths(paths, window, cx);
            return;
        }
        if std::mem::replace(&mut self.handover_waiting, true) {
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(DIALOG_POLL).await;
                let waiting = this.update_in(cx, |this, window, cx| {
                    let waiting = this.holds_handovers(window);
                    if !waiting {
                        this.handover_waiting = false;
                        this.open_handed_over(window, cx);
                    }
                    waiting
                });
                if !matches!(waiting, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    /// A dialog is waiting for an answer (memoR's own or one of Windows' file dialogs), or
    /// the window is closing, if only once the settings are written, a file operation is done
    /// or the running check of the files ends.
    fn holds_handovers(&self, window: &Window) -> bool {
        window.has_active_prompt()
            || self.native_dialogs.get() > 0
            || self.closing
            || self.close_after_config
            || self.close_after_file_op
            || (self.after_check.iter()).any(|after| matches!(after, AfterCheck::CloseWindow))
    }
}
