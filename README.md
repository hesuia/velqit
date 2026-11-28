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

初回のみ、Slint のパッチを当てます（`vendor/` に i-slint-core を取得してパッチを当てる。git では管理しません）:

```
scripts/apply-slint-patch.sh
```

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
- Linux: X11 のセッションでほぼすべての機能。Wayland のセッションでは貼り付け・前景ウィンドウの追跡・コピー元アプリの記録が使えません。詳細は下の「Linux」を参照

## Linux

### 機能の対応

| 機能 | X11 | Wayland |
| --- | --- | --- |
| クリップボード履歴・スニペット・メモ | 動作 | クリップボードは XWayland 経由のみ（純 Wayland のアプリのコピーは拾えないことがあります） |
| キーリマップ・ホットキー | 動作（権限が必要） | 動作（権限が必要） |
| トレイ | 動作（StatusNotifierItem。GNOME は AppIndicator 拡張が必要） | 同左 |
| 履歴からの貼り付け（直前のウィンドウに Ctrl+V） | 動作 | 未対応 |
| 前景ウィンドウの追跡（`hide_on_blur`）・前面化・中央配置 | 動作 | 未対応 |
| コピー元アプリ名の記録 | 動作 | 未対応 |
| 自動起動・多重起動の防止・ウィンドウの移動 | 動作 | 動作 |

### 動作環境

- x86_64、glibc 2.39 以降（配布用バイナリをビルドした Ubuntu 24.04 の版。ソースからビルドすれば、その環境の glibc で動きます）
- fontconfig / freetype（デスクトップ環境には通常入っています）と日本語フォント
- 追加のライブラリは不要です（X11 との通信は純 Rust です）

### 権限（リマップとホットキーに必要）

リマップとホットキーは、キーボードの入力を直接読み取る（evdev）ため、次の権限が必要です。権限がないと、キー記録の開始時やリマップの適用時に、ステータスにエラーが出ます。

1. `input` グループに入り、ログインし直す

   ```
   sudo usermod -aG input $USER
   ```

   確認: `id -nG | tr ' ' '\n' | grep -x input`

2. `/dev/uinput` に書き込めるようにする（再送出用の仮想キーボード）。`ls -l /dev/uinput` で、グループが `input` で `rw-rw----` なら不要です。
   - `No such file` の場合: `sudo modprobe uinput`（常時読み込むには `echo uinput | sudo tee /etc/modules-load.d/uinput.conf`）
   - グループが `input` でない場合: udev のルールを追加します。

     ```
     echo 'KERNEL=="uinput", SUBSYSTEM=="misc", GROUP="input", MODE="0660"' | sudo tee /etc/udev/rules.d/99-velqit.rules
     sudo udevadm control --reload && sudo udevadm trigger
     ```

確認: `test -w /dev/uinput && echo OK`

`input` グループに入ると、そのユーザーで動くすべてのプログラムがキー入力を読めるようになります。X11 では元々どのプログラムも読めるので影響は小さいですが、Wayland では保護が弱まります。外すには `sudo gpasswd -d $USER input`（ログインし直しが必要）。

リマップとホットキーを使わなければ、権限は不要です。

### 使い方

- 起動してもウィンドウは開きません。ホットキー・トレイのアイコン・もう一度 `velqit` を実行する、のいずれかで開きます。
- ホットキーを使わない場合や、権限を与えたくない場合は、`velqit --action clipboard`（`snippets` / `new-note` も可）を、デスクトップ環境のキーボードショートカットに登録できます。起動中の velqit に要求を渡して終了します。
- 設定タブの自動起動で、`~/.config/autostart/velqit.desktop` を作成・削除します。
- データは `~/.local/share/velqit/` に保存されます（`XDG_DATA_HOME` に従います）。
- 日本語配列（JIS）のキーボードを前提にしています。US 配列では記号キーの位置がずれます。

### トラブルシュート

| 症状 | 確認すること |
| --- | --- |
| 起動時に `GLIBC_2.39 not found` | glibc が古い環境です。その環境でソースからビルドしてください |
| 「`/dev/input/event*` と `/dev/uinput` へのアクセス権限が必要です」 | 上の「権限」を確認してください |
| トレイのアイコンが出ない | 通知領域（Xfce）や AppIndicator 拡張（GNOME）を有効にしてください。アイコンがなくても、他の機能は使えます |
| 文字が豆腐になる | 日本語フォント（例: fonts-noto-cjk）を入れてください |
| 貼り付けられない | Wayland のセッションでは未対応です。X11 のセッションで使ってください |

### ビルド

```
scripts/apply-slint-patch.sh   # 初回のみ（vendor/ に i-slint-core を取得してパッチを当てる）
cargo build --release
```

fontconfig の開発パッケージ（例: `libfontconfig1-dev`）と C コンパイラが必要です。

## ライセンス

[GPL-3.0](LICENSE)（GPL-3.0-only）。

- UI ツールキットの [Slint](https://slint.dev/) は GPL-3.0 のもとで使っています。`patches/` のパッチは Slint（i-slint-core）への変更で、同じく GPL-3.0 です。
- 依存クレートのライセンスは、配布物に同梱の `THIRD-PARTY-LICENSES.html` にまとめています（`cargo about generate about.hbs -o THIRD-PARTY-LICENSES.html` で生成）。
