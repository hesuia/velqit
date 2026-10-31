# velqit

クリップボード履歴・キーリマップ・スニペット・一時メモを 1 つにまとめた常駐ツール（Rust + egui）。

## 機能

| 機能 | 内容 |
| --- | --- |
| クリップボード履歴 | テキストを自動記録。検索、ピン留め、↑↓ + Enter で直前のウィンドウに貼り付け。パスワードマネージャが除外指定した内容は記録しない |
| スニペット | 定型文を登録し、検索 + Enter／ダブルクリックで貼り付け |
| メモ | 自動保存されるメモ。ピン留めなしのメモを N 日で自動削除する設定あり |
| キーリマップ | キーや組み合わせを別のキー／組み合わせに置換・無効化。例: `CapsLock → LCtrl`、`Henkan+H → Left`（Henkan を押している間だけ H が ←）、`Ctrl+H → Backspace`、`Muhenkan+J → Ctrl+Left`。「入力」ボタンで押したキーをそのまま登録できる |
| 常駐 | ウィンドウを閉じるとタスクトレイへ。トレイ右クリックで終了 |

既定のホットキー: `Ctrl+Alt+V` 履歴 / `Ctrl+Alt+S` スニペット / `Ctrl+Alt+N` 新規メモ（設定タブで変更可）。

データは `%APPDATA%\velqit\data\data.json` に保存されます。`--hidden` を付けて起動するとトレイ常駐のみで開始します（スタートアップ登録向け）。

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
