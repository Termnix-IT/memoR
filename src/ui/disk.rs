//! Files that other programs change, delete or move while they are open. memoR does not
//! watch files: it compares each file with what its tab last read or wrote when the window
//! comes back to the front, and again before saving over it (in `files.rs`).

use std::io;

use super::*;
use crate::document::{self, DiskState};
use files::path_key;

/// How long to wait before looking again at a file that has just become empty. A program
/// that writes a file over in place empties it first; taking that passing state would
/// replace the tab's text with nothing.
const SETTLE: Duration = Duration::from_millis(300);
/// How soon to check again a file whose new text waits for the IME to finish converting.
const RECHECK: Duration = Duration::from_millis(500);

/// One tab's file to compare, with what the tab was when the comparison started.
struct Check {
    id: String,
    path: PathBuf,
    known: FileStamp,
    started: TabState,
    /// The tab has no unsaved changes, so a changed file can replace its text.
    clean: bool,
    encoding: Option<Encoding>,
}

/// A check with what it found: the file now, and its new text for a clean tab.
type Checked = (
    Check,
    io::Result<DiskState>,
    Option<Result<Decoded, OpenError>>,
);

/// Edits, saves and reads bump these, so a check whose tab has moved on since it started
/// is dropped.
type TabState = (u64, u64, u64);

fn tab_state(tab: &Tab) -> TabState {
    (tab.version, tab.last_save, tab.generation)
}

/// What a check found in one file, for the notice.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Found {
    /// Changed, and the tab has unsaved changes, which stay.
    ChangedUnsaved,
    /// Deleted or moved; the tab keeps its text as unsaved.
    Missing,
    /// Changed into something that cannot be read as text, so the tab keeps the old text.
    Unreadable,
    /// Changed, and the tab, which had nothing unsaved, now shows the new text.
    Reloaded,
}

impl Found {
    /// The most pressing first: only one notice shows at a time.
    const BY_URGENCY: [Found; 4] = [
        Found::ChangedUnsaved,
        Found::Missing,
        Found::Unreadable,
        Found::Reloaded,
    ];
}

impl MemorWindow {
    /// Compares every open file whose tab knows how it was read or written with what is on
    /// disk now. A tab with nothing unsaved takes the new text; otherwise the user is told,
    /// and saving asks before overwriting.
    pub(super) fn check_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing || self.closed {
            return;
        }
        // Replacing the task drops the running check, which then never ends on its own.
        self.disk_check = None;
        let checks: Vec<Check> = self
            .tabs
            .iter()
            // A save still writing would look like a change; its tab is checked next time.
            .filter(|tab| tab.writing.get() == 0)
            .filter_map(|tab| {
                Some(Check {
                    id: tab.id.clone(),
                    path: tab.path.clone()?,
                    known: tab.disk?,
                    started: tab_state(tab),
                    clean: !tab.dirty,
                    encoding: tab.read_encoding(),
                })
            })
            .collect();
        if checks.is_empty() {
            self.finish_check(window, cx);
            return;
        }
        self.checking = true;
        let default_line_ending = self.config.editor.default_line_ending;
        let executor = cx.background_executor().clone();
        self.disk_check = Some(cx.spawn_in(window, async move |this, cx| {
            let results = cx
                .background_spawn(async move {
                    let mut results: Vec<Checked> = Vec::with_capacity(checks.len());
                    for check in checks {
                        let mut state = document::probe(&check.path, &check.known);
                        if check.known.len > 0
                            && matches!(&state, Ok(DiskState::Changed(_, bytes)) if bytes.is_empty())
                        {
                            executor.timer(SETTLE).await;
                            state = document::probe(&check.path, &check.known);
                        }
                        // A clean tab takes the new text, so decode it here, off the UI
                        // thread. The text is all it needs, so the bytes are let go.
                        let reread = match &mut state {
                            Ok(DiskState::Changed(stamp, bytes)) => {
                                let bytes = std::mem::take(bytes);
                                check.clean.then(|| {
                                    document::decode_file(
                                        &bytes,
                                        *stamp,
                                        check.encoding,
                                        default_line_ending,
                                    )
                                })
                            }
                            _ => None,
                        };
                        results.push((check, state, reread));
                    }
                    results
                })
                .await;
            this.update_in(cx, |this, window, cx| this.take_checks(results, window, cx))
                .ok();
        }));
    }

    /// Ends a check: does what waited for it.
    fn finish_check(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.checking = false;
        for after in std::mem::take(&mut self.after_check) {
            match after {
                AfterCheck::CloseTab(id) => {
                    if let Some(index) = self.index_of(&id) {
                        self.request_close_tab(index, window, cx);
                    }
                }
                AfterCheck::SettleTab(id) => self.close_clean_tab(id, window, cx),
                AfterCheck::CloseWindow => self.close_window(window, cx),
            }
        }
    }

    /// Whether closing this tab should wait for the running check: it has nothing unsaved,
    /// but the check may find its file gone, which makes the text the only copy.
    pub(super) fn waits_for_check(&self, tab: &Tab) -> bool {
        self.checking && !tab.dirty && tab.disk.is_some()
    }

    fn take_checks(&mut self, results: Vec<Checked>, window: &mut Window, cx: &mut Context<Self>) {
        let mut found: Vec<(Found, SharedString)> = Vec::new();
        let mut marked_unsaved = false;
        let mut recheck = false;
        // A clean tab edited during the check and undone back: its file is read again.
        let mut rerun = false;
        for (check, state, reread) in results {
            let Some(index) = self.index_of(&check.id) else {
                continue;
            };
            let tab = &mut self.tabs[index];
            // Saved, read again or saved under another name since the check started: what it
            // found is out of date.
            let (version, last_save, generation) = check.started;
            let same_file = tab.path.as_deref().map(path_key) == Some(path_key(&check.path));
            if (tab.last_save, tab.generation) != (last_save, generation)
                || tab.writing.get() > 0
                || !same_file
            {
                continue;
            }
            // Only edited since: the file is still as found, but text read from it must not
            // replace the edits.
            let edited = tab.version != version;
            let name = tab.title();
            match state {
                // Could not tell (the file is locked, say); the next return tries again.
                Err(_) => {}
                Ok(DiskState::Same(stamp)) => {
                    tab.disk = Some(stamp);
                    tab.external = None;
                }
                Ok(DiskState::Missing) => {
                    if tab.external == Some(External::Missing) {
                        continue;
                    }
                    tab.external = Some(External::Missing);
                    // Even when edits were undone back to the old text during the check.
                    marked_unsaved |= tab.keep_as_only_copy(cx);
                    found.push((Found::Missing, name));
                }
                Ok(DiskState::Changed(stamp, _)) => {
                    if tab.external == Some(External::Changed(stamp)) {
                        continue;
                    }
                    let reread = match reread {
                        // Text that could not be read is not text to replace the edits with:
                        // it tells that the old text is the only readable copy.
                        reread @ Some(Err(_)) => reread,
                        // The tab was clean when the check started (or it would not have
                        // read the file), and its edits have been undone since, so it is
                        // clean again: a check started now reads the file for it.
                        _ if edited && !tab.dirty => {
                            rerun = true;
                            continue;
                        }
                        // Edited, or marked unsaved meanwhile (a save called off): the text
                        // stays, as in a tab that had unsaved changes from the start.
                        _ if edited || tab.dirty => None,
                        reread => reread,
                    };
                    match reread {
                        Some(Ok(_))
                            if tab
                                .editor()
                                .is_some_and(|editor| editor.read(cx).is_composing(cx)) =>
                        {
                            // Replacing the editor now would throw away what the IME is
                            // converting. By the next look it is typed in, which makes the
                            // tab unsaved, or called off.
                            recheck = true;
                        }
                        Some(Ok(decoded)) if tab.editor().is_some() => {
                            // Text that did not all decode has its own notice, which matters
                            // more than this one.
                            let lossy = decoded.lossy;
                            self.reload_tab(index, decoded, false, window, cx);
                            if !lossy {
                                found.push((Found::Reloaded, name));
                            }
                        }
                        None => {
                            tab.external = Some(External::Changed(stamp));
                            // Undoing back to the old text no longer matches the file.
                            if let Some(editor) = tab.editor() {
                                editor.update(cx, |editor, _| editor.forget_saved());
                            }
                            found.push((Found::ChangedUnsaved, name));
                        }
                        Some(_) => {
                            tab.external = Some(External::Changed(stamp));
                            marked_unsaved |= tab.keep_as_only_copy(cx);
                            found.push((Found::Unreadable, name));
                        }
                    }
                }
            }
        }
        if marked_unsaved {
            self.save_session_now(cx);
            cx.notify();
        }
        if let Some(notice) = notice_for(&found) {
            self.show_notice(notice, cx);
        }
        if rerun {
            // Still checking: closing a tab or the window keeps waiting for that check.
            cx.spawn_in(window, async move |this, cx| {
                this.update_in(cx, |this, window, cx| this.check_files(window, cx))
                    .ok();
            })
            .detach();
            return;
        }
        if recheck {
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(RECHECK).await;
                this.update_in(cx, |this, window, cx| this.check_files(window, cx))
                    .ok();
            })
            .detach();
        }
        self.finish_check(window, cx);
    }
}

/// Tells the most pressing of what was found, naming the first file it happened to.
fn notice_for(found: &[(Found, SharedString)]) -> Option<Notice> {
    let kind = Found::BY_URGENCY
        .into_iter()
        .find(|kind| found.iter().any(|(found, _)| found == kind))?;
    let names: Vec<&SharedString> = found
        .iter()
        .filter(|(found, _)| *found == kind)
        .map(|(_, name)| name)
        .collect();
    let subject = match names.as_slice() {
        [one] => format!("「{one}」"),
        [first, ..] => format!("「{first}」など{}件のファイル", names.len()),
        [] => return None,
    };
    Some(match kind {
        Found::ChangedUnsaved => Notice::error(format!(
            "{subject}がほかのアプリで変更されました。保存すると、その変更を上書きします。"
        )),
        Found::Missing => Notice::error(format!(
            "{subject}がほかのアプリで削除されたか、移動されました。保存すると、元の場所に作り直します。"
        )),
        Found::Unreadable => Notice::error(format!(
            "{subject}がほかのアプリで変更されましたが、読み直せませんでした。"
        )),
        Found::Reloaded => Notice::info(format!(
            "{subject}がほかのアプリで変更されたため、読み直しました。"
        )),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(notice: Option<Notice>) -> String {
        notice
            .map(|notice| notice.text().to_string())
            .unwrap_or_default()
    }

    #[test]
    fn the_notice_tells_the_most_pressing_news() {
        assert!(notice_for(&[]).is_none());
        let found = [
            (Found::Reloaded, SharedString::from("a.txt")),
            (Found::ChangedUnsaved, SharedString::from("b.txt")),
            (Found::Reloaded, SharedString::from("c.txt")),
        ];
        assert_eq!(
            text(notice_for(&found)),
            "「b.txt」がほかのアプリで変更されました。保存すると、その変更を上書きします。"
        );
        assert_eq!(
            text(notice_for(&[found[0].clone(), found[2].clone()])),
            "「a.txt」など2件のファイルがほかのアプリで変更されたため、読み直しました。"
        );
    }
}
