//! 操作履歴と undo。
//!
//! ユーザーの1回の操作（`x`、`C`、`R`、`+`）を1件の `Record` として記録する。
//! `Record` の中身は「元に戻せる小さな手順（`Step`）」の列で、undo では逆順にたどる。
//! 例：上書きコピーは [既存の行き先をゴミ箱へ, コピー] の2手順になり、
//!     undo すると「コピーをゴミ箱へ → 既存のものをゴミ箱から戻す」となる。

use std::fs;
use std::io;
use std::path::PathBuf;

use crate::fileops;
use crate::trash::{Trash, Trashed};

#[derive(Debug, Clone)]
pub enum Step {
    /// ゴミ箱へ移した → 元の場所へ戻す
    Trashed(Trashed),
    /// コピーして作った → ゴミ箱へ（消してしまわない）
    Copied(PathBuf),
    /// 移動した → 逆向きに移動する
    Moved { src: PathBuf, dst: PathBuf },
    /// ディレクトリを作った → 空なら削除する
    Created(PathBuf),
}

impl Step {
    /// undo の時点で存在しているはずのもの
    fn current(&self) -> &PathBuf {
        match self {
            Step::Trashed(t) => &t.files_path,
            Step::Copied(p) | Step::Created(p) => p,
            Step::Moved { dst, .. } => dst,
        }
    }

    /// undo した後に元の場所に現れるもの（カーソルを合わせる先）
    pub fn restored(&self) -> Option<&PathBuf> {
        match self {
            Step::Trashed(t) => Some(&t.original),
            Step::Moved { src, .. } => Some(src),
            Step::Copied(_) | Step::Created(_) => None,
        }
    }

    fn revert(&self, trash: &Trash) -> io::Result<()> {
        match self {
            Step::Trashed(t) => trash.restore(t),
            Step::Copied(p) => trash.put(p).map(|_| ()),
            Step::Moved { src, dst } => {
                // rename は行き先にファイルがあると黙って上書きするので、先に確かめる
                if fs::symlink_metadata(src).is_ok() {
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        format!("{} は既に存在します", src.display()),
                    ));
                }
                fileops::move_path(dst, src)
            }
            // 中に何か作られていたら失敗する（中身ごと消したりはしない）
            Step::Created(p) => fs::remove_dir(p),
        }
    }
}

pub struct Record {
    /// 表示用の説明（"3 件削除" など）
    pub label: String,
    pub steps: Vec<Step>,
}

impl Record {
    /// 記録の後に外から変更されていないか（undo の対象が今もあるか）を確かめる
    fn check(&self) -> Result<(), String> {
        match self
            .steps
            .iter()
            .find(|s| fs::symlink_metadata(s.current()).is_err())
        {
            Some(s) => Err(format!(
                "{} が見つからないため元に戻せません（外部で変更された可能性があります）",
                s.current().display()
            )),
            None => Ok(()),
        }
    }

    /// 手順を逆順に戻す。失敗した手順のエラー文を返す
    fn revert(&self, trash: &Trash) -> Vec<String> {
        self.steps
            .iter()
            .rev()
            .filter_map(|s| s.revert(trash).err().map(|e| format!("{}: {e}", s.current().display())))
            .collect()
    }
}

pub struct History {
    records: Vec<Record>,
    limit: usize,
}

impl Default for History {
    fn default() -> Self {
        Self {
            records: Vec::new(),
            limit: 100,
        }
    }
}

impl History {
    /// 記録したら true（手順が空なら記録せず false）
    pub fn push(&mut self, label: String, steps: Vec<Step>) -> bool {
        if steps.is_empty() {
            return false;
        }
        self.records.push(Record { label, steps });
        if self.records.len() > self.limit {
            self.records.remove(0);
        }
        true
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// 直近の操作を元に戻す。
    /// 対象が外部で変更されていたら何もせず、履歴も残したままエラーを返す。
    pub fn undo(&mut self, trash: &Trash) -> Result<Record, String> {
        let Some(record) = self.records.last() else {
            return Err("これ以上元に戻せる操作はありません".into());
        };
        record.check()?;
        let record = self.records.pop().unwrap();
        let errors = record.revert(trash);
        if errors.is_empty() {
            Ok(record)
        } else {
            Err(format!(
                "「{}」の一部を元に戻せませんでした: {}",
                record.label,
                errors.join("; ")
            ))
        }
    }
}
