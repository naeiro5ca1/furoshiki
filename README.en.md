# furoshiki

[![CI](https://github.com/naeiro5ca1/furoshiki/actions/workflows/ci.yml/badge.svg)](https://github.com/naeiro5ca1/furoshiki/actions/workflows/ci.yml)

[日本語](README.md) | English

A terminal file manager that feels like Emacs dired, written in Rust with [ratatui](https://ratatui.rs/).
The command is `fusi`, from **fu**ro**si**ki, an alternative romanization of the name.

A *furoshiki* is a Japanese wrapping cloth. You pick up files from here and there and wrap them (`C-w` / `M-w`),
then unwrap them wherever you carry them (`C-y`). That is how the kill ring works in this file manager.

The goal is not only to reproduce dired but to **bring Emacs ideas to file operations**:
the kill ring, undo, keyboard macros and window splitting all work directly on files.

> **Note:** The messages, prompts and `--help` output are currently in Japanese only, as are the documents under `docs/`.

A sketch of the screen, split side by side while recording a macro (the bottom line says "Started recording a macro; `C-x )` to finish"):

```
  ~/src/furoshiki:                          │  ~/src/furoshiki/src:
  drwxr-xr-x   4.0K Dec 05 01:25 src        │  -rw-r--r--    52K Dec 05 01:30 app.rs
* -rw-r--r--    256 Dec 05 01:24 Cargo.toml │  -rw-r--r--   8.1K Dec 05 01:20 fileops.rs
D -rw-r--r--    31K Dec 05 01:24 Cargo.lock │  -rw-r--r--   9.6K Dec 05 01:26 keymap.rs
  -rw-r--r--   3.0K Dec 05 01:40 README.md  │  -rw-r--r--   3.1K Dec 05 01:20 main.rs
 -:--- furoshiki  2/4  *1 D1  (Dired by n… │ -:--- src  1/11  *0 D0  (Dired by name …
マクロの記録を開始しました（C-x ) で終了）
```

## Features

| Feature | Description |
|---|---|
| dired-style operations | `m` to mark, `d` then `x` to delete, `C` to copy, `R` to move or rename, `+` to create a directory, and more |
| Emacs keys, plus Ctrl-free aliases | Where Ctrl is not essential, a plain key works too: `n` as well as `C-n` |
| Window splitting | Nested splits with `C-x 2` / `C-x 3`, as in Emacs. Copy and move default to the next window's directory |
| Trash and undo | Deleted and overwritten files go to the XDG trash. `C-/` undoes file operations one at a time |
| Kill ring for files | `C-w` to cut, `M-w` to copy, `C-y` to paste at the destination, `M-y` to swap in an older entry |
| Keyboard macros | Record with `C-x (` … `C-x )`, replay with `C-x e`. `C-u 0 C-x e` repeats until the last line |
| View toggles | `.` hidden files, `(` details, `s` sort by name or date. Set per window; narrow windows drop columns automatically |
| Minibuffer | Emacs-style editing keys and path completion with `TAB` |

## Requirements

- Linux (it uses the freedesktop.org trash specification, and `xdg-open` to open files in other applications)
- Rust 1.88 or later (edition 2024)
- An editor that runs in the terminal (`$VISUAL`, then `$EDITOR`, then `vi`)

## Installation

```sh
cargo install --locked --git https://github.com/naeiro5ca1/furoshiki
```

This installs `~/.cargo/bin/fusi`. Run the same command again to update to the latest version.
To uninstall, run `cargo uninstall furoshiki`.

## Usage

```sh
fusi              # open the current directory
fusi ~/Documents
fusi --help       # show help (--version for the version)
```

## Basic keys

| Action | Key |
|---|---|
| Move down / up | `n` / `p` (`C-n` / `C-p`, `↓` / `↑`) |
| Enter a directory / open a file | `RET` |
| Go to the parent directory | `^` |
| Mark / unmark | `m` / `u` |
| Delete (move to the trash) | flag with `d`, then `x` |
| Copy / move or rename | `C` / `R` |
| Undo | `C-/` (`C-_`, `C-x u`) |
| Split side by side / switch windows | `C-x 3` / `TAB` |
| Cancel | `C-g` |
| Quit | `q` |

See [docs/keybindings.md](docs/keybindings.md) (in Japanese) for every key.

## Examples

**Gather files from several places (kill ring)**

```
in ~/Downloads:  m m C-w     <- cut 2 files (nothing moves yet; they are dimmed)
in ~/Pictures:   m M-w       <- copy 1 file
in ~/Archive:    C-y         <- paste the latest entry: copies the file from Pictures
                 M-y         <- replace that with moving the 2 files from Downloads
                 C-/         <- change your mind
```

**Process every file into the next window, one by one (keyboard macro)**

```
C-x 3 TAB ... (open the destination on the right) ... TAB
C-x (  C RET n  C-x )       <- record "copy to the next window, then go to the next line"
C-u 0 C-x e                 <- repeat until the last line
```

## Documentation

These documents are in Japanese.

- [docs/keybindings.md](docs/keybindings.md): all key bindings
- [docs/architecture.md](docs/architecture.md): internal design, modules and testing approach
- [docs/roadmap.md](docs/roadmap.md): implemented features, known limitations and plans

## Development

```sh
git clone https://github.com/naeiro5ca1/furoshiki
cd furoshiki
cargo run -- ~/Documents     # build and run
cargo test                   # automated tests (they never touch your real trash)
cargo clippy --all-targets   # lints
```

## License

Licensed under either of the following, at your option:

- MIT License ([LICENSE-MIT](LICENSE-MIT))
- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this project by you,
as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
