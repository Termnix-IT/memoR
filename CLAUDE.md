# memoR 開発ガイド（エージェント向け）

memoRは、純Rust＋GPUIで作るWindows向けの「第2のメモ帳」です。仕様、デザイン、技術選定の理由は`DESIGN.md`にあり、実装で迷ったときは`DESIGN.md`を正とします。仕様を変えたら、`DESIGN.md`の該当箇所を書き換えます。

## ビルドと検証

Rustの版は`rust-toolchain.toml`で1.100.1に固定しています。リポジトリ内で`cargo`を実行すると、rustupがこの版を自動で使います。

```powershell
cargo check
cargo build --release
cargo run -- path\to\file.txt
cargo clippy --all-targets -- -D warnings
cargo fmt --check
cargo test
```

- 各Phaseの終わりには、少なくとも上の一覧の`cargo check`、`cargo clippy`（警告をエラーとして扱う）、`cargo fmt --check`、`cargo build`を通します。テストがあるPhaseでは`cargo test`も通します。UIを変えたときは、実際にアプリを起動してウィンドウの表示を確かめます。
- 日本語IMEの動作は、自動テストでは確かめられません。エディタまわりを変えたときは、実機でIMEをONにして、変換中の下線、候補窓の位置、確定後の文字列を確かめます。
- 起動時間はReleaseビルドで測ります。Debugビルドは最適化されていないため、起動時間の判断には使いません。

## 依存クレートの決まり

- `gpui`、`gpui_platform`、`gpui-base`は、`Cargo.toml`で`=`を使って版を固定しています。`gpui-base`は`gpui`の版を完全一致で要求するため、`gpui`の版を上げるときは3つを同時に上げ、Rustの版も見直します。`gpui-base`だけを上げるのは、要求する`gpui`の版が変わらないときに限ります。
- 新しいクレートは、そのクレートを使い始めるPhaseで追加します。追加する前に、GPUIや標準ライブラリで足りないかを確かめ、採用の理由を`DESIGN.md`の「採用するクレート」に書きます。
- SQLiteなどのデータベースは入れません（`DESIGN.md`の「やらないこと」）。

## 実装の決まり

- `gpui-base`のAPI（`Textarea`、`TextareaState`、`Scrollbar`など）を呼ぶのは`src/ui/editor.rs`だけにします。`gpui-base`の版が変わったときに、直す場所を1か所にとどめるためです。
- 色、フォント、寸法は`src/theme.rs`の定数を使い、UIのコードに値を直接書きません。
- ファイルの読み書きやフォルダの走査は、描画のスレッドではなくGPUIのバックグラウンドタスクで処理します。
- ファイルを保存するときは、同じフォルダの一時ファイルに書いてから元のファイルと置き換えます。利用者の文章を失わないことを、ほかのどの都合よりも優先します。

## 役割分担とPhaseの進め方

| 担当 | 役割 |
|---|---|
| Claude Code | 設計、Rust／GPUIの実装、ビルドと動作の検証 |
| Codex | アプリアイコンとUI用SVGの制作（仕様は`docs/ASSETS_SPEC.md`） |
| Antigravity | 各Phaseのコードレビューと採用判断 |

- 開発は`DESIGN.md`の「開発フェーズ」の順に進め、1つのPhaseを終えたらユーザーの承認を待ってから次へ進みます。
- Phaseを終えたら、Antigravityがレビューしやすいよう、「変更の概要」「設計の判断と理由」「懸念点と未確認の項目」「検証の結果」をまとめて報告します。

## Windowsでの注意

- リポジトリのパスには日本語が含まれます。Phase 0で、GPUIのビルド（シェーダーのコンパイルを含む）が日本語を含むパスで通ることを確かめています。
- PowerShellでの操作を前提とします。シェルのコマンドを文書に書くときは、PowerShellの書き方にします。
