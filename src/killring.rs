//! ファイル版の kill ring。
//!
//! `C-w`（切り取り）や `M-w`（コピー）で、ファイルの集まりを1件として積んでいく。
//! この時点ではファイルは動かさず、`C-y`（yank）した場所で初めて移動・コピーする。
//! 項目は貼り付けた後も書き換えない（undo で戻したあと、もう一度貼り付けられるように）。

use std::collections::VecDeque;
use std::path::PathBuf;

use crate::fileops::Op;

pub struct Kill {
    /// 貼り付けたときに移動するか（C-w）、コピーするか（M-w）
    pub op: Op,
    pub paths: Vec<PathBuf>,
}

impl Kill {
    /// 表示用："a.txt" または "3 件"
    pub fn label(&self) -> String {
        match self.paths.as_slice() {
            [one] => one
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            many => format!("{} 件", many.len()),
        }
    }
}

pub struct KillRing {
    /// 先頭が最新
    entries: VecDeque<Kill>,
    limit: usize,
}

impl Default for KillRing {
    fn default() -> Self {
        Self {
            entries: VecDeque::new(),
            limit: 30,
        }
    }
}

impl KillRing {
    pub fn push(&mut self, kill: Kill) {
        self.entries.push_front(kill);
        self.entries.truncate(self.limit);
    }

    /// 0 が最新、1 がその1つ前……
    pub fn get(&self, index: usize) -> Option<&Kill> {
        self.entries.get(index)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// まだ貼り付けていない「切り取り」（最新の項目が C-w のときだけ）。画面で薄く表示する
    pub fn pending_cut(&self) -> &[PathBuf] {
        match self.entries.front() {
            Some(k) if k.op == Op::Move => &k.paths,
            _ => &[],
        }
    }
}
