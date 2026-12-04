//! キーマップ：「キーの並び」→「コマンド」の対応表。
//!
//! Emacs 風の連続キー（`C-x C-c` など）を扱うため、キーは1つずつではなく
//! `Vec<Key>`（キーの並び）単位で登録・検索する。

use std::collections::{HashMap, HashSet};
use std::fmt;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// ファイラーが実行できる操作の一覧。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    NextLine,
    PrevLine,
    PageDown,
    PageUp,
    Top,
    Bottom,
    Open,
    OpenOtherWindow,
    OpenExternal,
    UpDir,
    Mark,
    Unmark,
    UnmarkBackward,
    UnmarkAll,
    ToggleMarks,
    FlagDelete,
    ExecuteFlagged,
    Undo,
    Kill,
    CopyAsKill,
    Yank,
    YankPop,
    StartMacro,
    EndMacro,
    ExecuteMacro,
    EndOrCallMacro,
    Copy,
    Rename,
    CreateDir,
    FindFile,
    Refresh,
    ToggleHidden,
    ToggleDetails,
    ToggleSort,
    SplitBelow,
    SplitRight,
    OtherWindow,
    DeleteWindow,
    DeleteOtherWindows,
    Quit,
}

/// 修飾キー込みの1打鍵。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Key {
    pub code: KeyCode,
    pub mods: KeyModifiers,
}

impl Key {
    pub const fn new(code: KeyCode, mods: KeyModifiers) -> Self {
        Self { code, mods }
    }

    pub const fn ctrl(c: char) -> Self {
        Self::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    pub const fn plain(c: char) -> Self {
        Self::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    /// 端末から来たキーイベントを、比較しやすい形に正規化する。
    /// - 文字キーの Shift は文字自体（'C' や '<'）に含まれるので外す
    /// - Ctrl+文字 は小文字にそろえる
    pub fn from_event(ev: KeyEvent) -> Self {
        let mut mods =
            ev.modifiers & (KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SHIFT);
        let code = match ev.code {
            KeyCode::Char(c) => {
                mods.remove(KeyModifiers::SHIFT);
                if mods.contains(KeyModifiers::CONTROL) {
                    KeyCode::Char(c.to_ascii_lowercase())
                } else {
                    KeyCode::Char(c)
                }
            }
            other => other,
        };
        Self { code, mods }
    }
}

/// Emacs 流の表記（"C-x"、"M-<"、"RET" など）で表示する。
impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.mods.contains(KeyModifiers::CONTROL) {
            write!(f, "C-")?;
        }
        if self.mods.contains(KeyModifiers::ALT) {
            write!(f, "M-")?;
        }
        if self.mods.contains(KeyModifiers::SHIFT) {
            write!(f, "S-")?;
        }
        match self.code {
            KeyCode::Char(' ') => write!(f, "SPC"),
            KeyCode::Char(c) => write!(f, "{c}"),
            KeyCode::Enter => write!(f, "RET"),
            KeyCode::Backspace => write!(f, "DEL"),
            KeyCode::Tab => write!(f, "TAB"),
            KeyCode::Esc => write!(f, "ESC"),
            KeyCode::Up => write!(f, "<up>"),
            KeyCode::Down => write!(f, "<down>"),
            KeyCode::Left => write!(f, "<left>"),
            KeyCode::Right => write!(f, "<right>"),
            KeyCode::Home => write!(f, "<home>"),
            KeyCode::End => write!(f, "<end>"),
            KeyCode::PageUp => write!(f, "<prior>"),
            KeyCode::PageDown => write!(f, "<next>"),
            KeyCode::F(n) => write!(f, "<f{n}>"),
            other => write!(f, "{other:?}"),
        }
    }
}

/// キーの並びを "C-x C-c" のような文字列にする。
pub fn format_seq(seq: &[Key]) -> String {
    seq.iter().map(Key::to_string).collect::<Vec<_>>().join(" ")
}

/// "C-x C-c" のような表記を Vec<Key> に変換する（将来の設定ファイル読み込み用）。
pub fn parse_seq(s: &str) -> Result<Vec<Key>, String> {
    s.split_whitespace().map(parse_key).collect()
}

fn parse_key(token: &str) -> Result<Key, String> {
    let mut mods = KeyModifiers::NONE;
    let mut rest = token;
    // "C-M-x" のように修飾キーは繰り返し付けられる。ただし "-" 単体は文字として扱う。
    // （文字列をバイト位置で切ると日本語などの途中で切れてしまうので、strip_prefix を使う）
    loop {
        let (m, after) = if let Some(r) = rest.strip_prefix("C-") {
            (KeyModifiers::CONTROL, r)
        } else if let Some(r) = rest.strip_prefix("M-") {
            (KeyModifiers::ALT, r)
        } else if let Some(r) = rest.strip_prefix("S-") {
            (KeyModifiers::SHIFT, r)
        } else {
            break;
        };
        if after.is_empty() {
            break; // "C-" だけなら、"C" と "-" ではなく不正な表記として下で弾く
        }
        mods |= m;
        rest = after;
    }
    let code = match rest {
        "RET" => KeyCode::Enter,
        "SPC" => KeyCode::Char(' '),
        "DEL" => KeyCode::Backspace,
        "TAB" => KeyCode::Tab,
        "ESC" => KeyCode::Esc,
        "<up>" => KeyCode::Up,
        "<down>" => KeyCode::Down,
        "<left>" => KeyCode::Left,
        "<right>" => KeyCode::Right,
        "<home>" => KeyCode::Home,
        "<end>" => KeyCode::End,
        "<prior>" => KeyCode::PageUp,
        "<next>" => KeyCode::PageDown,
        s if s.starts_with("<f") && s.ends_with('>') => match s[2..s.len() - 1].parse() {
            Ok(n) => KeyCode::F(n),
            Err(_) => return Err(format!("不明なキー表記: {token}")),
        },
        s => {
            let mut chars = s.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => KeyCode::Char(c),
                _ => return Err(format!("不明なキー表記: {token}")),
            }
        }
    };
    Ok(Key::new(code, mods))
}

/// キーの並びを検索した結果。
pub enum Lookup {
    /// コマンドが確定した
    Command(Command),
    /// 連続キーの途中（例：`C-x` を押した直後）
    Prefix,
    /// 割り当てなし
    Undefined,
}

pub struct Keymap {
    bindings: HashMap<Vec<Key>, Command>,
    prefixes: HashSet<Vec<Key>>,
}

impl Keymap {
    fn empty() -> Self {
        Self {
            bindings: HashMap::new(),
            prefixes: HashSet::new(),
        }
    }

    /// 1つのコマンドに複数のキーを割り当てる。
    fn bind(&mut self, keys: &[&str], cmd: Command) {
        for k in keys {
            let seq = parse_seq(k).expect("組み込みキーマップの表記ミス");
            for i in 1..seq.len() {
                self.prefixes.insert(seq[..i].to_vec());
            }
            self.bindings.insert(seq, cmd);
        }
    }

    pub fn lookup(&self, seq: &[Key]) -> Lookup {
        if let Some(cmd) = self.bindings.get(seq) {
            Lookup::Command(*cmd)
        } else if self.prefixes.contains(seq) {
            Lookup::Prefix
        } else {
            Lookup::Undefined
        }
    }

    /// Emacs 風のキー割り当て。Ctrl が必須でない操作には Ctrl なしの別名も付ける。
    pub fn emacs() -> Self {
        use Command::*;
        let mut km = Self::empty();
        km.bind(&["C-n", "n", "SPC", "<down>"], NextLine);
        km.bind(&["C-p", "p", "<up>"], PrevLine);
        km.bind(&["C-v", "<next>"], PageDown);
        km.bind(&["M-v", "<prior>"], PageUp);
        km.bind(&["M-<", "<", "<home>"], Top);
        km.bind(&["M->", ">", "<end>"], Bottom);
        km.bind(&["RET", "f", "e"], Open);
        km.bind(&["o"], OpenOtherWindow);
        km.bind(&["W"], OpenExternal);
        km.bind(&["C-x C-f"], FindFile);
        km.bind(&["^"], UpDir);
        km.bind(&["m"], Mark);
        km.bind(&["u"], Unmark);
        km.bind(&["DEL"], UnmarkBackward);
        km.bind(&["U"], UnmarkAll);
        km.bind(&["t"], ToggleMarks);
        km.bind(&["d"], FlagDelete);
        km.bind(&["x"], ExecuteFlagged);
        // 多くの端末では C-/ は C-_ と同じ信号になり、crossterm はそれを C-7 として報告する
        km.bind(&["C-/", "C-_", "C-7", "C-x u"], Undo);
        // kill ring
        km.bind(&["C-w"], Kill);
        km.bind(&["M-w"], CopyAsKill);
        km.bind(&["C-y"], Yank);
        km.bind(&["M-y"], YankPop);
        // キーボードマクロ（F3 / F4 は Emacs と同じ）
        km.bind(&["C-x (", "<f3>"], StartMacro);
        km.bind(&["C-x )"], EndMacro);
        km.bind(&["C-x e"], ExecuteMacro);
        km.bind(&["<f4>"], EndOrCallMacro);
        km.bind(&["C"], Copy);
        km.bind(&["R"], Rename);
        km.bind(&["+"], CreateDir);
        km.bind(&["g"], Refresh);
        // 表示形式
        km.bind(&[".", "C-x M-o"], ToggleHidden);
        km.bind(&["("], ToggleDetails);
        km.bind(&["s"], ToggleSort);
        // ウィンドウ操作
        km.bind(&["C-x 2"], SplitBelow);
        km.bind(&["C-x 3"], SplitRight);
        km.bind(&["C-x o", "TAB"], OtherWindow);
        km.bind(&["C-x 0"], DeleteWindow);
        km.bind(&["C-x 1"], DeleteOtherWindows);
        km.bind(&["q", "C-x C-c"], Quit);
        km
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_display_roundtrip() {
        for s in ["C-x C-c", "M-<", "RET", "SPC", "^", "C-M-x", "-", "日", "M-日", "<f3>"] {
            let seq = parse_seq(s).unwrap();
            assert_eq!(format_seq(&seq), s);
        }
    }

    #[test]
    fn prefix_lookup() {
        let km = Keymap::emacs();
        assert!(matches!(km.lookup(&parse_seq("C-x").unwrap()), Lookup::Prefix));
        assert!(matches!(
            km.lookup(&parse_seq("C-x C-c").unwrap()),
            Lookup::Command(Command::Quit)
        ));
        assert!(matches!(km.lookup(&parse_seq("C-x z").unwrap()), Lookup::Undefined));
    }
}
