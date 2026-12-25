# furoshiki

[![CI](https://github.com/naeiro5ca1/furoshiki/actions/workflows/ci.yml/badge.svg)](https://github.com/naeiro5ca1/furoshiki/actions/workflows/ci.yml)

日本語 | [English](README.en.md)

Emacs の dired の操作感を持つ、端末で動くファイラーです（Rust + [ratatui](https://ratatui.rs/)）。
コマンド名は `fusi`（ふし）です。訓令式のつづり **fu**ro**si**ki から取りました。

名前は風呂敷から。あちこちのディレクトリからファイルを拾って包み（`C-w` / `M-w`）、
運んだ先で広げる（`C-y`）という、このファイラーの kill ring の使い方を表しています。

dired を再現するだけでなく、**Emacs の考え方をファイル操作に持ち込む**ことを目指しています。
kill ring、undo、キーボードマクロ、ウィンドウ分割といった Emacs の道具が、ファイルに対してそのまま使えます。

画面のイメージ（左右に分割し、マクロを記録中）：

```
  ~/src/furoshiki:                          │  ~/src/furoshiki/src:
  drwxr-xr-x   4.0K Dec 05 01:25 src        │  -rw-r--r--    52K Dec 05 01:30 app.rs
* -rw-r--r--    256 Dec 05 01:24 Cargo.toml │  -rw-r--r--   8.1K Dec 05 01:20 fileops.rs
D -rw-r--r--    31K Dec 05 01:24 Cargo.lock │  -rw-r--r--   9.6K Dec 05 01:26 keymap.rs
  -rw-r--r--   3.0K Dec 05 01:40 README.md  │  -rw-r--r--   3.1K Dec 05 01:20 main.rs
 -:--- furoshiki  2/4  *1 D1  (Dired by n… │ -:--- src  1/11  *0 D0  (Dired by name …
マクロの記録を開始しました（C-x ) で終了）
```

## 特徴

| 機能 | 内容 |
|---|---|
| dired 互換の操作 | `m` でマーク、`d` → `x` で削除、`C` コピー、`R` 移動・リネーム、`+` ディレクトリ作成など |
| Emacs 風のキー + Ctrl なしの別名 | `C-n` と `n` のように、Ctrl が必須でない操作は Ctrl なしでも使える |
| ウィンドウ分割 | `C-x 2` / `C-x 3` で Emacs と同じように入れ子に分割。コピー・移動の行き先の既定値は次のウィンドウ |
| ゴミ箱と undo | 削除や上書きは XDG のゴミ箱へ。ファイル操作は `C-/` で1操作ずつ元に戻せる |
| ファイル版 kill ring | `C-w` で切り取り、`M-w` でコピー対象に。移動先で `C-y`、`M-y` で古い候補に差し替え |
| キーボードマクロ | `C-x (` … `C-x )` で記録、`C-x e` で再生。`C-u 0 C-x e` で最後の行まで繰り返す |
| 表示の切り替え | `.` 隠しファイル、`(` 詳細、`s` 名前順 / 日時順。ウィンドウごとに設定でき、狭いウィンドウでは列を自動で省く |
| ミニバッファ | Emacs 風の編集キーと `TAB` によるパス補完 |

## 必要なもの

- Linux（ゴミ箱は freedesktop.org の仕様、ファイルを外部で開くのに `xdg-open` を使います）
- Rust 1.88 以降（edition 2024）
- 端末内で動くエディタ（`$VISUAL` → `$EDITOR` → `vi` の順に使います）

## インストール

```sh
cargo install --locked --git https://github.com/naeiro5ca1/furoshiki
```

`~/.cargo/bin/fusi` に入ります。同じコマンドをもう一度実行すると、最新版に更新できます。
アンインストールは `cargo uninstall furoshiki` です。

## 起動

```sh
fusi              # カレントディレクトリを開く
fusi ~/Documents
fusi --help       # 使い方（--version でバージョン）
```

## 基本操作

| やりたいこと | キー |
|---|---|
| 上下に移動 | `n` / `p`（`C-n` / `C-p`、`↓` / `↑`） |
| ディレクトリに入る / ファイルを開く | `RET` |
| 親ディレクトリへ | `^` |
| マークする / 外す | `m` / `u` |
| 削除（ゴミ箱へ） | `d` で印を付けて `x` |
| コピー / 移動・リネーム | `C` / `R` |
| 元に戻す | `C-/`（`C-_`、`C-x u`） |
| 左右に分割 / ウィンドウ移動 | `C-x 3` / `TAB` |
| 中断 | `C-g` |
| 終了 | `q` |

すべてのキーは [docs/keybindings.md](docs/keybindings.md) にあります。

## 使い方の例

**あちこちのファイルを 1 か所に集める（kill ring）**

```
~/Downloads で  m m C-w     ← 2 件を切り取り（まだ動かない。薄く表示される）
~/Pictures で   m M-w       ← 1 件をコピー対象に
~/Archive へ移動して C-y    ← 最新の Pictures の 1 件をコピー
                M-y         ← Downloads の 2 件の移動に差し替え
                C-/         ← やっぱりやめる
```

**全ファイルを隣のウィンドウへ 1 件ずつ処理する（キーボードマクロ）**

```
C-x 3 TAB …（右で行き先を開く）… TAB
C-x (  C RET n  C-x )       ← 「隣へコピーして次の行へ」を記録
C-u 0 C-x e                 ← 最後の行まで繰り返す
```

## ドキュメント

- [docs/keybindings.md](docs/keybindings.md): キー操作の一覧
- [docs/architecture.md](docs/architecture.md): 内部の設計とモジュール構成、テストの方針
- [docs/roadmap.md](docs/roadmap.md): 実装済みの機能、既知の制限、今後の予定

## 開発

```sh
git clone https://github.com/naeiro5ca1/furoshiki
cd furoshiki
cargo run -- ~/Documents     # ビルドして起動
cargo test                   # 自動テスト（本物のゴミ箱は使いません）
cargo clippy --all-targets   # 静的解析
```

## ライセンス

次のどちらかを選んで利用できます（デュアルライセンス）。

- MIT License（[LICENSE-MIT](LICENSE-MIT)）
- Apache License, Version 2.0（[LICENSE-APACHE](LICENSE-APACHE)）

特に明記しない限り、このプロジェクトへの貢献は、Apache-2.0 ライセンスの定義に従い、
追加の条件なしに上記のデュアルライセンスで提供されるものとします。
