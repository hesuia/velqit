# velqit

クリップボード履歴・キーリマップ・スニペット・一時メモを 1 つにまとめた常駐ツール（Rust + Slint）。

## 機能

| 機能 | 内容 |
| --- | --- |
| クリップボード履歴 | テキストとファイルを自動記録。コピー元アプリ・ウィンドウ名、初回／最終コピー日時、回数を記録。種類・コピー元・期間・ピン・編集済みで絞り込み、本文・ウィンドウ名で検索。履歴は編集でき（元のテキストに戻せる）、スニペットやメモに変換できる。↑↓ + Enter で直前のウィンドウに貼り付け。パスワードマネージャが除外指定した内容は記録しない |
| スニペット | 定型文を登録し、検索 + Enter／ダブルクリックで貼り付け。作成・更新・使用日時と回数を記録し、名前／更新／使用回数／最近使った順で並べ替え |
| メモ | 自動保存されるメモ。検索と更新日での絞り込み。ピン留めなしのメモを N 日で自動削除する設定あり |
| キーリマップ | キーや組み合わせを別のキー／組み合わせに置換・無効化。例: `CapsLock → LCtrl`、`Henkan+H → Left`（Henkan を押している間だけ H が ←）、`Ctrl+H → Backspace`、`Muhenkan+J → Ctrl+Left`。「入力」ボタンで押したキーをそのまま登録できる |
| 常駐 | ウィンドウを閉じるとタスクトレイへ。トレイ右クリックで終了 |

リマップの修飾キーの扱い: 元キーに修飾キー（Ctrl／Alt／Shift／Win）を含むルールは、その修飾キーだけが押されているときに効きます。たとえば `Win+S → Win+PrintScreen` は Win+Shift+S には効かず、Windows の標準動作（スニップ）がそのまま使えます。`Ctrl+Shift+H` も変換したい場合は、別のルール `Ctrl+Shift+H → Shift+Backspace` を追加してください。`Henkan+H` や `H` のように元キーに修飾キーを含まないルールは、余分な修飾キーを通すので、`Shift+Henkan+H` は `Shift+Left` になります。

既定のホットキー: `Ctrl+Alt+V` 履歴 / `Ctrl+Alt+S` スニペット / `Ctrl+Alt+N` 新規メモ（設定タブで変更可）。

データは `%APPDATA%\velqit\data\` に保存されます。`settings.json`（設定）・`snippets.json`・`notes.json` 他のマシンと共有できます。`local.json`（レンダラーやバックアップなどマシン固有の設定）と `history.db`（履歴）は共有しないでください。
起動時はウィンドウを開かず、トレイ常駐のみで開始します。ホットキーかトレイのクリックでウィンドウを表示します。


## ビルド

Windows 上:

```
cargo build --release
```

WSL / Linux からのクロスビルド（`rustup target add x86_64-pc-windows-gnu` と mingw-w64 が必要）:

```
cargo build --release --target x86_64-pc-windows-gnu
```

## 対応状況

- Windows: すべての機能
- Linux: GUI・クリップボード履歴・スニペット・メモのみ。ホットキーとキーリマップは未実装（`src/platform/other.rs`）
