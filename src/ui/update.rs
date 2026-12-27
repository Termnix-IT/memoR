//! Looking for a new version and moving to it, from the settings screen. What is known is
//! kept in the window, so it stays when the settings close; `crate::update` does the work.

use std::sync::atomic::{AtomicU64, Ordering};

use super::*;
use crate::update::{self, CheckError, DownloadError, Release};

/// How long after the start memoR looks for a new version: once the window is up and the
/// tabs are read, so that neither waits for it.
const CHECK_DELAY: Duration = Duration::from_secs(3);
/// How often the percentage is drawn anew.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Clone, Debug, PartialEq)]
pub(super) enum UpdateState {
    Unknown,
    Checking,
    Latest,
    CheckFailed(CheckError),
    Available(Release),
    /// With the percentage that has come.
    Downloading(Release, u8),
    DownloadFailed(Release, DownloadError),
    /// Downloaded and checked: `MemorWindow::installer` is set.
    Ready(Release),
}

impl UpdateState {
    /// The version to move to, once there is one.
    pub fn release(&self) -> Option<&Release> {
        match self {
            Self::Available(release)
            | Self::Downloading(release, _)
            | Self::DownloadFailed(release, _)
            | Self::Ready(release) => Some(release),
            Self::Unknown | Self::Checking | Self::Latest | Self::CheckFailed(_) => None,
        }
    }

    /// Something is going on, and there is nothing to press until it ends.
    pub fn busy(&self) -> bool {
        matches!(self, Self::Checking | Self::Downloading(..))
    }

    pub fn failed(&self) -> bool {
        match self {
            // Asking went well; there is just nothing out yet.
            Self::CheckFailed(error) => *error != CheckError::NoRelease,
            Self::DownloadFailed(..) => true,
            _ => false,
        }
    }

    pub fn message(&self) -> SharedString {
        match self {
            Self::Unknown => "新しいバージョンがあるかGitHubで確認します。".into(),
            Self::Checking => "新しいバージョンがあるか確認しています。".into(),
            Self::Latest => "お使いのバージョンは最新です。".into(),
            Self::CheckFailed(CheckError::Offline) => {
                "GitHubに接続できませんでした。インターネットの接続を確かめて、もう一度お試しください。"
                    .into()
            }
            Self::CheckFailed(CheckError::NoRelease) => {
                "公開されているバージョンはまだありません。".into()
            }
            Self::CheckFailed(CheckError::TooMany) => {
                "GitHubへのアクセスが続いたため、確認できませんでした。1時間ほど待って、もう一度お試しください。"
                    .into()
            }
            Self::CheckFailed(CheckError::Failed) => {
                "新しいバージョンがあるか確認できませんでした。しばらく待って、もう一度お試しください。".into()
            }
            Self::Available(release) if release.installer.is_some() => {
                format!("memoR {}が公開されています。", release.version).into()
            }
            Self::Available(release) => format!(
                "memoR {}が公開されています。リリースのページからダウンロードしてください。",
                release.version
            )
            .into(),
            Self::Downloading(release, percent) => format!(
                "memoR {}をダウンロードしています（{percent}%）。",
                release.version
            )
            .into(),
            Self::DownloadFailed(_, DownloadError::Offline) => {
                "GitHubとの接続が切れたため、ダウンロードできませんでした。もう一度お試しください。"
                    .into()
            }
            Self::DownloadFailed(_, DownloadError::Disk) => {
                "ダウンロードしたファイルを保存できませんでした。空き容量を確かめて、もう一度お試しください。"
                    .into()
            }
            Self::DownloadFailed(_, DownloadError::Mismatch) => {
                "ダウンロードしたファイルが公開されているものと一致しないため、使わずに削除しました。"
                    .into()
            }
            Self::DownloadFailed(_, DownloadError::Failed) => {
                "新しいバージョンをダウンロードできませんでした。しばらく待って、もう一度お試しください。".into()
            }
            Self::Ready(release) => format!(
                "memoR {}の準備ができました。ボタンを押すと、memoRを閉じて更新し、開き直します。",
                release.version
            )
            .into(),
        }
    }

    /// What pressing the button does next.
    pub fn action(&self) -> &'static str {
        match self {
            Self::Unknown | Self::Latest | Self::CheckFailed(_) => "今すぐ確認",
            Self::Checking => "確認中",
            Self::Available(release) if release.installer.is_none() => "リリースのページを開く",
            Self::Available(_) => "ダウンロード",
            Self::Downloading(..) => "ダウンロード中",
            Self::DownloadFailed(..) => "もう一度ダウンロード",
            Self::Ready(_) => "再起動して更新",
        }
    }
}

impl MemorWindow {
    /// A little after the start, clears away an installer that has served and, if the
    /// settings say so, looks for a new version.
    pub(super) fn start_updates(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(CHECK_DELAY).await;
            cx.background_spawn(async { update::clean_up() }).await;
            this.update(cx, |this, cx| {
                // With config.toml unreadable, whether to go online is not known.
                if this.config.update.check_on_start
                    && !this.config_broken
                    && this.update_state == UpdateState::Unknown
                {
                    this.check_for_update(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// The button in the settings: whatever comes next.
    pub(super) fn update_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.update_state.clone() {
            UpdateState::Unknown | UpdateState::Latest | UpdateState::CheckFailed(_) => {
                self.check_for_update(cx);
            }
            UpdateState::Available(release) | UpdateState::DownloadFailed(release, _) => {
                self.download_update(release, cx);
            }
            UpdateState::Ready(_) => {
                self.install_on_close = true;
                self.close_window(window, cx);
            }
            UpdateState::Checking | UpdateState::Downloading(..) => {}
        }
    }

    fn set_update_state(&mut self, state: UpdateState, cx: &mut Context<Self>) {
        if self.update_state != state {
            self.update_state = state;
            self.update_settings(cx);
            cx.notify();
        }
    }

    fn check_for_update(&mut self, cx: &mut Context<Self>) {
        self.set_update_state(UpdateState::Checking, cx);
        let checking = cx.background_spawn(async { update::check() });
        cx.spawn(async move |this, cx| {
            let state = match checking.await {
                Ok(Some(release)) => UpdateState::Available(release),
                Ok(None) => UpdateState::Latest,
                Err(error) => UpdateState::CheckFailed(error),
            };
            this.update(cx, |this, cx| this.set_update_state(state, cx))
                .ok();
        })
        .detach();
    }

    fn download_update(&mut self, release: Release, cx: &mut Context<Self>) {
        let Some(asset) = release.installer.clone() else {
            cx.open_url(update::RELEASE_PAGE);
            return;
        };
        self.set_update_state(UpdateState::Downloading(release.clone(), 0), cx);
        let (size, came) = (asset.size, Arc::new(AtomicU64::new(0)));
        let downloading = cx.background_spawn({
            let came = came.clone();
            async move { update::download(&asset, &came) }
        });
        let progress = cx.spawn({
            let release = release.clone();
            async move |this, cx| {
                loop {
                    cx.background_executor().timer(PROGRESS_INTERVAL).await;
                    let percent = percent(came.load(Ordering::Relaxed), size);
                    let state = UpdateState::Downloading(release.clone(), percent);
                    if (this.update(cx, |this, cx| this.set_update_state(state, cx))).is_err() {
                        return;
                    }
                }
            }
        });
        cx.spawn(async move |this, cx| {
            let result = downloading.await;
            drop(progress);
            this.update(cx, |this, cx| {
                let state = match result {
                    Ok(installer) => {
                        this.installer = Some(installer);
                        UpdateState::Ready(release)
                    }
                    Err(error) => UpdateState::DownloadFailed(release, error),
                };
                this.set_update_state(state, cx);
            })
            .ok();
        })
        .detach();
    }

    /// The window goes for good: its text is saved, or given up by the user.
    pub(super) fn finish_close(&mut self, window: &mut Window) {
        self.closed = true;
        if self.install_on_close
            && let Some(installer) = self.installer.take()
        {
            update::install_on_exit(installer);
        }
        window.remove_window();
    }
}

fn percent(came: u64, size: u64) -> u8 {
    (came.min(size) * 100).checked_div(size).unwrap_or(0) as u8
}

#[cfg(test)]
mod tests {
    use super::percent;

    #[test]
    fn the_percentage_stays_within_bounds() {
        assert_eq!(percent(0, 3), 0);
        assert_eq!(percent(2, 3), 66);
        assert_eq!(percent(3, 3), 100);
        assert_eq!(percent(9, 3), 100);
        assert_eq!(percent(1, 0), 0);
    }
}
