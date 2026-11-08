# velqit: egui から Slint への移行 引き継ぎ

別セッションで作業を続けるための要約。開発は `dev` ブランチで行う(CLAUDE.md の運用どおり)。

## 決定事項

- GUI を **egui(eframe)から Slint に移行**する。描画は **software レンダラ(CPU 描画のみ)**。
- Slint の IME 表示だけ、**`i-slint-core` に1つパッチを当てる**(`patches/i-slint-core-1.18.1.patch`)。
- 個人利用が前提。公開(public リポジトリ)は将来の選択肢で、**ライセンスは公開する直前に決める**(下記)。
- 自作エディタ(`TextInput` + `ScrollView`)は**採用しない**。違和感があった。標準の `TextEdit` + パッチで進める。

## なぜ移行するか(測定結果)

| 構成 | 常駐メモリ |
|---|---|
| 現行 egui(glow) | 約87MB(起動直後) |
| 旧 iced(daemon + tiny-skia) | 約10MB |
| **Slint 試作(software)** | **約7MB** |

- egui が重いのは、`--hidden` でも起動時にウィンドウと GL コンテキストと CJK フォントを作るため。
- Slint は、ウィンドウなしで起動し、初回のホットキー / トレイ操作でウィンドウを作る構成で、問題なく動いた。
- iced は tiny-skia に2つのパッチ(文字が残る、エディタのクリップ)と、横スクロール用のウィジェットのフォークが必要で、パッチの負担が大きいので見送った。

## 試作で確認できたこと(`prototype/`)

- トレイ常駐、ホットキー(Ctrl+Alt+J)、`WH_KEYBOARD_LL` フックが、Slint の winit 上でも動く。
  - 起動後と、ウィンドウ作成後に `unregister_raw_input()` を呼んでいる(CLAUDE.md の注意事項と同じ理由)。`--keep-raw-input` で解除をやめて比較できる。
- ウィンドウの遅延作成、×ボタンで隠すだけ、別ウィンドウ(常に手前)の動的な作成。
- `TextEdit` の横スクロール、日本語入力、5000行の `ListView`。文字が残る不具合や、枠からのはみ出しは出ない。

## IME のパッチ

- 問題: Slint は、変換中の文字(preedit)全体を選択範囲として描くため、青い背景になる。候補を選んでいる間も同様。
- 対策: `textlayout/sharedparley.rs` の `draw_text_input` を変更し、変換中は選択色を使わず、全体に細い下線、IME が示す現在の文節に太い下線を引く。通常の選択は変更なし。
- 適用: `cd <i-slint-core-1.18.1 のコピー> && patch -p1 < patches/i-slint-core-1.18.1.patch`
  - cargo のキャッシュ(`~/.cargo/registry/src/*/`)は書き換えず、コピーしてから当てる。
  - `Cargo.toml` では `[patch.crates-io] i-slint-core = { path = "…" }` で差し替える。
- Slint を上げるときは、パッチが当たるか確認する。
- 管理方法の候補: B(このリポジトリに `.patch` を置き、スクリプトで当てる)が軽い。頻繁に追従するなら A(フォークを git 依存にする)。まだ決めていない。
- 可能なら upstream(`slint-ui/slint`)に issue を出す。**既存の同内容の issue は見つからなかった**(`gh search issues` で確認済み)。送信は未実施。`gh` は `hesuia` アカウントでログインしており、git のユーザー(`magami-tmyk`)と別なので、送る前に確認すること。

## 描画方式の切り替え

- `Cargo.toml` に、機能 `gl = ["slint/renderer-femtovg"]` を用意した(試作)。有効にすると、起動時の環境変数 `SLINT_BACKEND=winit-femtovg` で OpenGL 描画に切り替えられるはず(**未確認**)。
- 既定は software のみ。設定画面から切り替えるなら、設定ファイルを読んで、起動前に環境変数をセットし、「再起動後に反映」とする。

### 実装方針(ソースで確認済み: `i-slint-backend-selector` / `i-slint-backend-winit` 1.18.1)

- `SLINT_BACKEND` 環境変数、またはコードの `slint::BackendSelector::new().renderer_name("software".into()).select()` で、起動時にレンダラを選べる。ただし**ビルド時に有効にしたレンダラの間だけ**。
- 値: `software`(`sw`)、`femtovg`、`skia` など。
- **注意: 複数のレンダラを有効にすると、何も指定しない場合の既定は femtovg(OpenGL)になる**(`default_renderer_factory` の優先順位: Skia、femtovg-wgpu、femtovg、software)。そのままでは7MBの利点が失われる。
- 方針:
  1. ウィンドウを作る前に、`BackendSelector` で既定を **software に固定**する。
  2. 設定画面(`renderer: "software" | "femtovg"`)で femtovg を選んだ場合だけ、`renderer_name("femtovg")` を指定する。反映は**再起動後**(最初のウィンドウを作る前に決まるため)。
  3. 環境変数 `SLINT_BACKEND` が設定されていれば、それを優先する(デバッグ用)。
  4. femtovg の初期化に失敗したら、software に落とす。
- バイナリサイズ: software のみ10.2MB、femtovg を足すと10.9MB(試作での実測)。
- **未確認**: femtovg 選択時の常駐メモリ、femtovg での IME のパッチの見え方(パッチは描画の共通部分 `sharedparley.rs` なので効くはず)。試作の `slint-proto-gl.exe` を `SLINT_BACKEND=femtovg` 付きで起動すれば確認できる。ユーザーは「メモリ確認は後でいい」と言っているので、実装を優先してよい。

## ライセンス(公開前に確認すること)

私(AI)は法的な助言ができない。以下は一般的な整理で、公式の文書で確認すること。

- Slint は GPL / ロイヤリティフリー / 商用の選択制。
- **GPL で使う場合、velqit 全体を GPL で公開する**ことになる(パッチの有無に関係なく)。ソースだけの公開でも同じ。パッチ付きの Slint のソースも、同じ GPL で公開できる。
- MIT など緩いライセンスで公開したい場合は、GPL の Slint は使えない。ロイヤリティフリーの条件(改変が許されるか、など)を確認する。
- 「配布」は、バイナリを渡す場合も、ソースを公開する場合も該当する。自分だけが使う分には該当しない。

## 進捗(2026-11-08)

- 次にやること 1〜4 は完了(dev にコミット済み)。egui のコードは削除。CLAUDE.md も更新済み。
- 未実装: 5(Linux の扱い)、描画方式の切り替え(femtovg)、upstream への issue、main へのマージ。
- 未確認(実機で人が見る必要がある): ホットキー・リマップのフック、IME の下線、Markdown プレビューの見た目、ウィンドウを開いたときの常駐メモリ(非表示起動で約12MB、メイン+ノートのウィンドウを開いて約30MB)。

## 次にやること(提案順・元の計画)

1. 現行の `src/` のうち、UI に依存しない部分が流用できるか確認する。
   - 流用: `remap.rs`、`keys.rs`、`model.rs`、`clipboard.rs`、`platform/windows.rs`(egui の `Context` への依存を外す)。
   - 作り直し: `src/app/` 以下(各タブ、`widgets.rs`、メモのウィンドウ、`markdown.rs` のプレビュー)、`fonts.rs`。
2. `Platform::start` が `egui::Context` を受け取っている部分を、Slint の `invoke_from_event_loop` を使う形に置き換える。
3. 段階的に移植する。例: ① 枠組み(トレイ、ホットキー、ウィンドウの遅延作成)→ ② クリップボード履歴 → ③ スニペット → ④ ノート(Markdown プレビュー含む)→ ⑤ リマップ設定と設定画面。
4. CLAUDE.md の更新(Architecture、Gotchas、`eframe` の記述)。
5. Linux 側の扱いを決める(現状は GUI とデータ機能のみ。Slint は Linux でも動くが、トレイとホットキーは未対応)。

## 注意

- Windows 検証は、`/mnt/c/Users/Public/velqit-test/` に exe を置いて行う(`/windows-test` を参照)。ユーザーが自分の velqit を起動していることがあるので、**終了させる前に確認する**。
- Slint の試作のビルド: `cargo build --release --target x86_64-pc-windows-gnu`(約1分)。
- 試作の exe(参考): `slint-proto-software.exe`、`slint-proto-gl.exe`、`slint-proto-imefix2.exe`(パッチ入り)、`slint-proto-editor.exe`(自作エディタ。不採用)。
- 旧 iced 版は `~/Documents/velqit_old/velqit`(未変更)。iced の `wgpu` 版などの検証用 exe も、同じ検証フォルダにある。
