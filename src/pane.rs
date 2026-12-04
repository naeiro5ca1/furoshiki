//! ペイン：1つのウィンドウに表示されるディレクトリ一覧と、その中のカーソル・マーク。
//!
//! Emacs のウィンドウに相当する。ウィンドウごとに独立した状態はここに置き、
//! 全体で共有する状態（ミニバッファ、kill ring など）は App に置く。

use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{Context, Result};
use ratatui::widgets::TableState;

/// 各エントリのマーク状態（dired の `*` と `D`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    None,
    Marked,
    Delete,
}

pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    /// リンク先も含めてディレクトリか
    pub is_dir: bool,
    /// シンボリックリンクならリンク先
    pub link_target: Option<PathBuf>,
    pub size: u64,
    pub mode: u32,
    pub modified: Option<SystemTime>,
    pub mark: Mark,
}

/// 並び順
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sort {
    /// 名前順（ディレクトリが先）
    Name,
    /// 更新日時の新しい順（ディレクトリも混ぜる。dired の `ls -t` と同じ）
    Time,
}

/// ウィンドウごとの表示設定
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct View {
    /// ドットファイルを表示するか（dired-omit-mode の逆）
    pub show_hidden: bool,
    /// パーミッション・サイズ・日時を表示するか（dired-hide-details-mode の逆）
    pub show_details: bool,
    pub sort: Sort,
}

impl Default for View {
    fn default() -> Self {
        Self {
            show_hidden: false,
            show_details: true,
            sort: Sort::Name,
        }
    }
}

pub struct Pane {
    pub cwd: PathBuf,
    pub view: View,
    pub entries: Vec<Entry>,
    pub table_state: TableState,
    /// 一覧部分の表示行数（描画時に更新、ページ送りに使う）
    pub page_height: usize,
}

impl Pane {
    pub fn open(dir: &Path, view: View) -> Result<Self> {
        let cwd = dir
            .canonicalize()
            .with_context(|| format!("{} を開けません", dir.display()))?;
        let entries = read_entries(&cwd, view)?;
        let mut pane = Self {
            cwd,
            view,
            entries,
            table_state: TableState::default(),
            page_height: 20,
        };
        pane.set_cursor(0);
        Ok(pane)
    }

    // ---- カーソル ----------------------------------------------------------

    pub fn cursor(&self) -> usize {
        self.table_state.selected().unwrap_or(0)
    }

    /// 範囲外を指定したら端に寄せる
    pub fn set_cursor(&mut self, i: usize) {
        if self.entries.is_empty() {
            self.table_state.select(None);
        } else {
            self.table_state.select(Some(i.min(self.entries.len() - 1)));
        }
    }

    pub fn move_cursor(&mut self, delta: isize) {
        self.set_cursor(self.cursor().saturating_add_signed(delta));
    }

    pub fn current(&self) -> Option<&Entry> {
        self.entries.get(self.cursor())
    }

    pub fn select_name(&mut self, name: &str) -> bool {
        match self.entries.iter().position(|e| e.name == name) {
            Some(i) => {
                self.set_cursor(i);
                true
            }
            None => false,
        }
    }

    // ---- マーク ------------------------------------------------------------

    pub fn mark_and_next(&mut self, mark: Mark) {
        let cur = self.cursor();
        if let Some(e) = self.entries.get_mut(cur) {
            e.mark = mark;
            self.set_cursor(cur + 1);
        }
    }

    pub fn unmark_backward(&mut self) {
        let cur = self.cursor();
        if cur > 0 {
            self.set_cursor(cur - 1);
            self.entries[cur - 1].mark = Mark::None;
        }
    }

    /// 外したマークの数を返す
    pub fn unmark_all(&mut self) -> usize {
        self.entries
            .iter_mut()
            .filter(|e| e.mark != Mark::None)
            .map(|e| e.mark = Mark::None)
            .count()
    }

    /// 指定した種類のマークだけを外す
    pub fn clear_marks(&mut self, mark: Mark) {
        for e in self.entries.iter_mut().filter(|e| e.mark == mark) {
            e.mark = Mark::None;
        }
    }

    /// `*` だけを反転し、`D` はそのまま
    pub fn toggle_marks(&mut self) {
        for e in &mut self.entries {
            e.mark = match e.mark {
                Mark::None => Mark::Marked,
                Mark::Marked => Mark::None,
                Mark::Delete => Mark::Delete,
            };
        }
    }

    pub fn count(&self, mark: Mark) -> usize {
        self.entries.iter().filter(|e| e.mark == mark).count()
    }

    pub fn paths_with(&self, mark: Mark) -> Vec<PathBuf> {
        self.entries
            .iter()
            .filter(|e| e.mark == mark)
            .map(|e| e.path.clone())
            .collect()
    }

    /// 操作の対象（dired と同じ）：`*` マークがあればそれら、なければカーソル位置
    pub fn targets(&self) -> Vec<PathBuf> {
        let marked = self.paths_with(Mark::Marked);
        if marked.is_empty() {
            self.current().map(|e| vec![e.path.clone()]).unwrap_or_default()
        } else {
            marked
        }
    }

    /// 表示設定を変えて読み直す（マークとカーソル位置は名前で引き継ぐ）
    pub fn set_view(&mut self, view: View) -> Result<()> {
        self.view = view;
        self.reload()
    }

    // ---- ディレクトリの移動と再読み込み --------------------------------------

    /// `focus` を指定すると、その名前のエントリにカーソルを合わせる
    pub fn change_dir(&mut self, dir: &Path, focus: Option<&str>) -> Result<()> {
        let entries = read_entries(dir, self.view)?;
        self.cwd = dir.to_path_buf();
        self.entries = entries;
        self.table_state = TableState::default();
        if !focus.is_some_and(|name| self.select_name(name)) {
            self.set_cursor(0);
        }
        Ok(())
    }

    /// 親ディレクトリへ。今までいたディレクトリにカーソルを合わせる（dired と同じ挙動）
    pub fn up_dir(&mut self) -> Result<()> {
        let Some(parent) = self.cwd.parent().map(Path::to_path_buf) else {
            return Ok(());
        };
        let from = self
            .cwd
            .file_name()
            .map(|s| s.to_string_lossy().into_owned());
        self.change_dir(&parent, from.as_deref())
    }

    /// 現在のディレクトリを読み直す。マークとカーソル位置はファイル名で引き継ぐ。
    /// ディレクトリ自体が消えていたら、存在する一番近い親へ移る。
    pub fn reload(&mut self) -> Result<()> {
        if !self.cwd.is_dir() {
            let mut dir = self.cwd.clone();
            while !dir.is_dir() && dir.pop() {}
            return self.change_dir(&dir, None);
        }

        let marks: HashMap<String, Mark> = self
            .entries
            .iter()
            .filter(|e| e.mark != Mark::None)
            .map(|e| (e.name.clone(), e.mark))
            .collect();
        let cur_name = self.current().map(|e| e.name.clone());
        let cur = self.cursor();

        let mut entries = read_entries(&self.cwd, self.view)?;
        for e in &mut entries {
            if let Some(m) = marks.get(&e.name) {
                e.mark = *m;
            }
        }
        self.entries = entries;
        if !cur_name.is_some_and(|n| self.select_name(&n)) {
            self.set_cursor(cur);
        }
        Ok(())
    }
}

/// ディレクトリの中身を読み、表示設定に従って絞り込み・並べ替えて返す。
fn read_entries(dir: &Path, view: View) -> Result<Vec<Entry>> {
    let mut entries = Vec::new();
    let rd = fs::read_dir(dir).with_context(|| format!("{} を読めません", dir.display()))?;
    for de in rd.flatten() {
        let path = de.path();
        // 1件の失敗（直後に消えた等）で全体を失敗にしない
        let Ok(lmeta) = fs::symlink_metadata(&path) else {
            continue;
        };
        let link_target = if lmeta.file_type().is_symlink() {
            fs::read_link(&path).ok()
        } else {
            None
        };
        let is_dir = fs::metadata(&path).map(|m| m.is_dir()).unwrap_or(false);
        entries.push(Entry {
            name: de.file_name().to_string_lossy().into_owned(),
            path,
            is_dir,
            link_target,
            size: lmeta.len(),
            mode: lmeta.permissions().mode(),
            modified: lmeta.modified().ok(),
            mark: Mark::None,
        });
    }
    if !view.show_hidden {
        entries.retain(|e| !e.name.starts_with('.'));
    }
    match view.sort {
        Sort::Name => {
            entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.cmp(&b.name)))
        }
        Sort::Time => entries.sort_by(|a, b| {
            b.modified
                .cmp(&a.modified)
                .then_with(|| a.name.cmp(&b.name))
        }),
    }
    Ok(entries)
}
