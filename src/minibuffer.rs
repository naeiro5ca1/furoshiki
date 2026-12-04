//! ミニバッファの1行入力（Emacs 風の編集キーとパス補完）。

use std::fs;
use std::path::{Component, Path, PathBuf};

use ratatui::crossterm::event::{KeyCode, KeyModifiers};
use unicode_width::UnicodeWidthChar;

use crate::keymap::Key;

pub enum EditResult {
    Continue,
    Submit,
    Cancel,
}

#[derive(Default)]
pub struct LineEdit {
    /// 日本語などの多バイト文字を扱いやすいよう、文字の配列で持つ
    chars: Vec<char>,
    /// カーソル位置（文字単位）
    pos: usize,
    /// TAB で候補が絞り切れなかったときの候補一覧（画面に表示する）
    pub completions: Vec<String>,
}

impl LineEdit {
    pub fn new(initial: &str) -> Self {
        let chars: Vec<char> = initial.chars().collect();
        Self {
            pos: chars.len(),
            chars,
            completions: Vec::new(),
        }
    }

    pub fn text(&self) -> String {
        self.chars.iter().collect()
    }

    fn set_text(&mut self, s: &str) {
        self.chars = s.chars().collect();
        self.pos = self.chars.len();
    }

    /// カーソルより前の表示幅（全角文字は2）。端末上のカーソル位置の計算に使う
    pub fn cursor_width(&self) -> usize {
        self.chars[..self.pos]
            .iter()
            .map(|c| c.width().unwrap_or(0))
            .sum()
    }

    /// 1打鍵ぶんの編集。`base` は相対パスを補完するときの基準ディレクトリ
    pub fn handle(&mut self, key: Key, base: &Path) -> EditResult {
        const N: KeyModifiers = KeyModifiers::NONE;
        const C: KeyModifiers = KeyModifiers::CONTROL;
        const M: KeyModifiers = KeyModifiers::ALT;
        use KeyCode::*;

        if key.code != Tab {
            self.completions.clear();
        }
        let len = self.chars.len();
        match (key.mods, key.code) {
            (N, Enter) => return EditResult::Submit,
            (C, Char('g')) | (N, Esc) => return EditResult::Cancel,

            (C, Char('a')) | (N, Home) => self.pos = 0,
            (C, Char('e')) | (N, End) => self.pos = len,
            (C, Char('f')) | (N, Right) => self.pos = (self.pos + 1).min(len),
            (C, Char('b')) | (N, Left) => self.pos = self.pos.saturating_sub(1),
            (M, Char('f')) => self.pos = self.word_end(),
            (M, Char('b')) => self.pos = self.word_start(),

            (N, Backspace) => {
                if self.pos > 0 {
                    self.pos -= 1;
                    self.chars.remove(self.pos);
                }
            }
            (C, Char('d')) | (N, Delete) => {
                if self.pos < len {
                    self.chars.remove(self.pos);
                }
            }
            (C, Char('k')) => self.chars.truncate(self.pos),
            (M, Backspace) | (C, Char('w')) => {
                let start = self.word_start();
                self.chars.drain(start..self.pos);
                self.pos = start;
            }
            (M, Char('d')) => {
                let end = self.word_end();
                self.chars.drain(self.pos..end);
            }

            (N, Tab) => self.complete(base),
            (N, Char(c)) => {
                self.chars.insert(self.pos, c);
                self.pos += 1;
            }
            _ => {}
        }
        EditResult::Continue
    }

    /// 単語は英数字の並び（"/" や "." で区切られる）。パスの1階層ずつ消せて便利
    fn is_word(c: char) -> bool {
        c.is_alphanumeric()
    }

    fn word_start(&self) -> usize {
        let mut i = self.pos;
        while i > 0 && !Self::is_word(self.chars[i - 1]) {
            i -= 1;
        }
        while i > 0 && Self::is_word(self.chars[i - 1]) {
            i -= 1;
        }
        i
    }

    fn word_end(&self) -> usize {
        let mut i = self.pos;
        let len = self.chars.len();
        while i < len && !Self::is_word(self.chars[i]) {
            i += 1;
        }
        while i < len && Self::is_word(self.chars[i]) {
            i += 1;
        }
        i
    }

    /// パス補完。候補が1つなら確定し、複数なら共通部分まで伸ばす。
    /// それ以上伸ばせなければ候補一覧を出す。
    fn complete(&mut self, base: &Path) {
        let text = self.text();
        let (dir_part, prefix) = match text.rfind('/') {
            Some(i) => text.split_at(i + 1),
            None => ("", text.as_str()),
        };
        let Ok(rd) = fs::read_dir(resolve(dir_part, base)) else {
            self.completions = vec!["[一致なし]".into()];
            return;
        };

        // (名前, ディレクトリか)。隠しファイルは "." を打ったときだけ候補にする
        let mut cands: Vec<(String, bool)> = rd
            .flatten()
            .filter_map(|de| {
                let name = de.file_name().to_string_lossy().into_owned();
                let show = name.starts_with(prefix) && (prefix.starts_with('.') || !name.starts_with('.'));
                show.then(|| (name, de.path().is_dir()))
            })
            .collect();
        cands.sort();

        match cands.as_slice() {
            [] => self.completions = vec!["[一致なし]".into()],
            [(name, is_dir)] => {
                let slash = if *is_dir { "/" } else { "" };
                self.set_text(&format!("{dir_part}{name}{slash}"));
            }
            _ => {
                let common = common_prefix(cands.iter().map(|(n, _)| n.as_str()));
                if common.chars().count() > prefix.chars().count() {
                    self.set_text(&format!("{dir_part}{common}"));
                } else {
                    self.completions = cands
                        .into_iter()
                        .map(|(n, d)| if d { n + "/" } else { n })
                        .collect();
                }
            }
        }
    }
}

fn common_prefix<'a>(mut names: impl Iterator<Item = &'a str>) -> String {
    let Some(first) = names.next() else {
        return String::new();
    };
    let mut common: Vec<char> = first.chars().collect();
    for n in names {
        let same = common.iter().zip(n.chars()).take_while(|(a, b)| **a == *b).count();
        common.truncate(same);
    }
    common.into_iter().collect()
}

/// 入力されたパスを絶対パスにする。`~` はホームディレクトリ、相対パスは `base` 基準。
/// `..` や `.` は文字列上で整理する（比較で同じ場所だと判定できるように）。
pub fn resolve(input: &str, base: &Path) -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let expanded = match (input.strip_prefix('~'), home) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with('/') => {
            home.join(rest.trim_start_matches('/'))
        }
        _ => PathBuf::from(input),
    };
    let joined = base.join(expanded); // expanded が絶対パスならそちらが使われる
    let mut out = PathBuf::new();
    for c in joined.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

/// 表示用：ホームディレクトリ以下なら `~` で始める
pub fn abbreviate(path: &Path) -> String {
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from)
        && let Ok(rest) = path.strip_prefix(&home)
    {
        return if rest.as_os_str().is_empty() {
            "~".into()
        } else {
            format!("~/{}", rest.display())
        };
    }
    path.display().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keymap::parse_seq;

    fn keys(edit: &mut LineEdit, seq: &str, base: &Path) {
        for k in parse_seq(seq).unwrap() {
            edit.handle(k, base);
        }
    }

    #[test]
    fn emacs_editing_keys() {
        let base = Path::new("/");
        let mut e = LineEdit::new("/usr/local/bin");
        keys(&mut e, "M-DEL", base);
        assert_eq!(e.text(), "/usr/local/");
        keys(&mut e, "C-a C-f C-f C-f C-f C-k", base);
        assert_eq!(e.text(), "/usr");
        keys(&mut e, "C-a C-d", base);
        assert_eq!(e.text(), "usr");
        // 日本語は全角なので幅2として数える
        keys(&mut e, "C-e / 日 本", base);
        assert_eq!(e.text(), "usr/日本");
        assert_eq!(e.cursor_width(), 8);
        keys(&mut e, "M-b", base);
        assert_eq!(e.cursor_width(), 4);
    }

    #[test]
    fn path_completion() {
        let dir = std::env::temp_dir().join(format!("filer-mb-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("photos")).unwrap();
        fs::write(dir.join("report-2025.txt"), "").unwrap();
        fs::write(dir.join("report-2026.txt"), "").unwrap();
        fs::write(dir.join(".hidden"), "").unwrap();

        // 候補が1つなら確定。ディレクトリには / を付ける
        let mut e = LineEdit::new("ph");
        keys(&mut e, "TAB", &dir);
        assert_eq!(e.text(), "photos/");

        // 複数なら共通部分まで伸ばし、それ以上伸びなければ候補を出す
        let mut e = LineEdit::new("re");
        keys(&mut e, "TAB", &dir);
        assert_eq!(e.text(), "report-202");
        keys(&mut e, "TAB", &dir);
        assert_eq!(e.completions, ["report-2025.txt", "report-2026.txt"]);

        // 空のときは隠しファイルを候補に出さない
        let mut e = LineEdit::new("");
        keys(&mut e, "TAB", &dir);
        assert_eq!(e.text(), "");
        assert_eq!(e.completions, ["photos/", "report-2025.txt", "report-2026.txt"]);

        // 絶対パスでも補完できる
        let mut e = LineEdit::new(&format!("{}/.h", dir.display()));
        keys(&mut e, "TAB", Path::new("/"));
        assert!(e.text().ends_with("/.hidden"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn resolve_paths() {
        let base = Path::new("/a/b");
        assert_eq!(resolve("c", base), Path::new("/a/b/c"));
        assert_eq!(resolve("../c/./d", base), Path::new("/a/c/d"));
        assert_eq!(resolve("/x/y/", base), Path::new("/x/y"));
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        assert_eq!(resolve("~/docs", base), home.join("docs"));
        assert_eq!(resolve("~", base), home);
        assert_eq!(abbreviate(&home.join("docs")), "~/docs");
    }
}
