# memoR

![memoRのウィンドウ。左にフォルダのツリー、右に開いたMarkdownのメモが表示されている](docs/images/main-window.png)

memoRは、Windows向けの「第2のメモ帳」です。Windows標準のメモ帳のようにすぐ起動して書き始められ、静かでダークな画面で文章に集中できます。設定でVaultモードをオンにすると、指定したフォルダをノート置き場として扱い、フォルダのツリーやファイル名の絞り込みからノートを開けます。

## できること

- 日本語IMEでの入力、複数のタブ、元に戻す・やり直し、自動の折り返しが使えます。
- ウィンドウを閉じても、書きかけの内容は消えません。保存していないタブの内容を自動で一時保存し、次に起動したときに復元します。
- UTF-8（BOMあり・なし）、Shift_JIS、EUC-JP、UTF-16（BOMあり）のファイルを読み書きします。開くときは文字コードを自動で判定し（BOM、UTF-8、Shift_JISの順）、保存するときは、開いたときの文字コードと改行コード（CRLF／LF）を保ちます。
- `Ctrl+F`で検索し、`Ctrl+H`で置換できます。一致箇所を強調して件数を表示します。大文字と小文字を区別するかどうかも選べます。すべて置換したあとでも、1回の`Ctrl+Z`で元に戻せます。
- Markdownのファイルでは、見出しの行を控えめに強調します。
- Vaultモードでは、フォルダのツリー、開いているファイルの場所を示すパンくず、`Ctrl+P`でのファイル名の絞り込みが使えます。
- ファイルは、ドラッグ＆ドロップ、`Ctrl+O`、コマンドラインの引数で開けます。

文字コードの判定が外れて文字化けしたときや、別の文字コードで保存し直したいときは、ステータスバーの文字コードをクリックします。開いた一覧で文字コードを選ぶと、その文字コードで開き直したり、保存したりできます。保存する文字コードで表せない文字（Shift_JISでの絵文字など）があるときは、UTF-8で保存するかどうかを確認します。

## 動作環境

Windows 11（x64）で動作を確かめています。表示は、ディスプレイの拡大率100%、125%、150%で確かめています。

## ビルドの方法

配布用の実行ファイルはまだ用意していないため、ソースコードからビルドします。

1. Visual Studio（Build Toolsでもかまいません）をインストールするときに、「C++によるデスクトップ開発」のワークロードを選びます。MSVCのコンパイラと、シェーダーのコンパイルに使うWindows SDKが入ります。
2. [rustup](https://rustup.rs/)でRustをインストールします。Rustの版は`rust-toolchain.toml`で固定してあり、リポジトリの中で`cargo`を実行すると、その版が自動で入ります。
3. リポジトリのフォルダで、次のコマンドを実行します。

   ```powershell
   cargo build --release
   ```

4. `target\release\memor.exe`ができます。アイコンなどの素材は実行ファイルに埋め込んであるので、`memor.exe`だけを好きな場所に置いて使えます。

ビルドはMSVCのツールチェーンだけを対象にしており、GNUのツールチェーン（MinGW）ではビルドを確かめていません。

## 使い方

`memor.exe`を起動すると、前回のタブを復元するか、新しいタブを1つ開きます。コマンドラインでファイルを指定すると、そのファイルをタブで開きます。

```powershell
memor.exe メモ.txt 予定.md
```

### キー操作

| 操作 | キー |
|---|---|
| 新規タブ | `Ctrl+T`、`Ctrl+N` |
| タブを閉じる | `Ctrl+W` |
| 次のタブ／前のタブ | `Ctrl+Tab`／`Ctrl+Shift+Tab` |
| ファイルを開く | `Ctrl+O` |
| 保存／名前を付けて保存 | `Ctrl+S`／`Ctrl+Shift+S` |
| サイドバーの開閉 | `Ctrl+B` |
| ファイル名で絞り込んで開く（Vaultモード） | `Ctrl+P` |
| 検索／置換 | `Ctrl+F`／`Ctrl+H` |
| 次を検索／前を検索 | `F3`／`Shift+F3` |
| 元に戻す／やり直し | `Ctrl+Z`／`Ctrl+Y`、`Ctrl+Shift+Z` |
| 切り取り・コピー・貼り付け・すべて選択 | `Ctrl+X`・`Ctrl+C`・`Ctrl+V`・`Ctrl+A` |

### 書きかけの内容の一時保存

memoRは、入力が1秒止まったとき、タブを開いたり閉じたりしたとき、ウィンドウを閉じるときに、タブの一覧と、保存していないタブの内容を`%LOCALAPPDATA%\memoR\session\`に一時保存します。そのため、ウィンドウを閉じるときに保存するかどうかを確認しません。

memoRを2つ以上起動したときは、最初に起動した1つだけが一時保存を使います。後から起動したものは一時保存を使わないため、保存していない変更があれば、ウィンドウを閉じるときに保存するかどうかを確認します。

### 設定

設定は`%APPDATA%\memoR\config.toml`に書きます。このファイルは初めて起動したときに既定の値で作られます。変更した設定は、memoRを起動し直すと反映されます。

```toml
[appearance]
font_family = "BIZ UDPGothic"
font_fallbacks = ["Noto Sans JP", "Yu Gothic UI"]
font_size = 15.0
line_height = 1.65
editor_max_width = 760

[editor]
soft_wrap = true
default_line_ending = "crlf"   # 新しいファイルの改行コード。"crlf" または "lf"

[vault]
enabled = false
root_path = ""
```

### Vaultモード

`[vault]`の`enabled`を`true`にし、`root_path`にノートを置くフォルダの絶対パスを書くと、Vaultモードで起動します。パスは、`\`をそのまま書けるシングルクォート（`'`）で囲むと簡単です。

```toml
[vault]
enabled = true
root_path = 'D:\ノート'
```

ツリーと`Ctrl+P`の絞り込みには、隠しファイルと、フォルダ内の`.gitignore`に書かれたファイルを表示しません。`root_path`のフォルダが見つからないときは、通常のメモ帳として起動し、その旨をステータスバーに表示します。

## ライセンス

[MIT License](LICENSE-MIT)と[Apache License 2.0](LICENSE-APACHE)のどちらかを選んで使えます（`MIT OR Apache-2.0`）。

## 開発者向けの情報

仕様、デザイン、技術の選び方とその理由は[DESIGN.md](DESIGN.md)に、アイコンの制作仕様は[docs/ASSETS_SPEC.md](docs/ASSETS_SPEC.md)にあります。コードを変更したときは、次のコマンドを実行し、エラーなく終わることを確かめてください。

```powershell
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```
