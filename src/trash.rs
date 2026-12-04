//! ゴミ箱（freedesktop.org の Trash 仕様に準拠）。
//!
//! ```text
//! ~/.local/share/Trash/
//! ├── files/a.txt             ← 捨てたもの本体
//! └── info/a.txt.trashinfo    ← 元の場所と削除日時
//! ```
//!
//! 同じ仕様に従うデスクトップ環境のゴミ箱からも見え、そちらから戻すこともできる。

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use crate::fileops;

pub struct Trash {
    root: PathBuf,
}

/// ゴミ箱に入れたもの1件（undo で戻すために覚えておく）
#[derive(Debug, Clone)]
pub struct Trashed {
    pub original: PathBuf,
    pub files_path: PathBuf,
    pub info_path: PathBuf,
}

impl Trash {
    /// `$XDG_DATA_HOME/Trash`（未設定なら `~/.local/share/Trash`）
    pub fn home() -> Self {
        let data = std::env::var_os("XDG_DATA_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
            .unwrap_or_else(|| PathBuf::from("/tmp"));
        Self::at(data.join("Trash"))
    }

    pub fn at(root: PathBuf) -> Self {
        Self { root }
    }

    #[cfg(test)]
    pub fn files_dir(&self) -> PathBuf {
        self.root.join("files")
    }

    /// `path` をゴミ箱へ移す。`path` は絶対パスであること
    pub fn put(&self, path: &Path) -> io::Result<Trashed> {
        let files_dir = self.root.join("files");
        let info_dir = self.root.join("info");
        fs::create_dir_all(&files_dir)?;
        fs::create_dir_all(&info_dir)?;

        let name = path
            .file_name()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "名前のないパスです"))?;

        // 同名のものが既にあれば a.txt.2, a.txt.3, ... と番号を付ける。
        // info ファイルを create_new（既にあれば失敗）で作ることで名前を予約する
        for n in 1u32.. {
            let mut stem = name.to_os_string();
            if n > 1 {
                stem.push(format!(".{n}"));
            }
            let mut info_name = stem.clone();
            info_name.push(".trashinfo");
            let info_path = info_dir.join(info_name);
            let files_path = files_dir.join(&stem);

            let mut info = match OpenOptions::new().write(true).create_new(true).open(&info_path) {
                Ok(f) => f,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            };
            if fs::symlink_metadata(&files_path).is_ok() {
                // info だけ消えていた場合など。この番号は使わない
                drop(info);
                fs::remove_file(&info_path)?;
                continue;
            }
            let result = write!(
                info,
                "[Trash Info]\nPath={}\nDeletionDate={}\n",
                percent_encode(path),
                chrono::Local::now().format("%Y-%m-%dT%H:%M:%S")
            )
            .and_then(|()| fileops::move_path(path, &files_path));
            if let Err(e) = result {
                let _ = fs::remove_file(&info_path);
                return Err(e);
            }
            return Ok(Trashed {
                original: path.to_path_buf(),
                files_path,
                info_path,
            });
        }
        unreachable!()
    }

    /// ゴミ箱から元の場所へ戻す。元の場所に既に何かあれば失敗する
    pub fn restore(&self, t: &Trashed) -> io::Result<()> {
        if fs::symlink_metadata(&t.original).is_ok() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("{} は既に存在します", t.original.display()),
            ));
        }
        if let Some(parent) = t.original.parent() {
            fs::create_dir_all(parent)?;
        }
        fileops::move_path(&t.files_path, &t.original)?;
        let _ = fs::remove_file(&t.info_path);
        Ok(())
    }
}

/// trashinfo の Path は URL エンコードする決まり（"/" はそのまま）
fn percent_encode(path: &Path) -> String {
    let mut out = String::new();
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn put_and_restore() {
        let base = std::env::temp_dir().join(format!("filer-trash-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let work = base.join("work");
        fs::create_dir_all(&work).unwrap();
        let trash = Trash::at(base.join("Trash"));

        // 同じ名前を2回捨てると、2つ目は番号付きになる
        let f = work.join("my file.txt");
        fs::write(&f, "1").unwrap();
        let t1 = trash.put(&f).unwrap();
        fs::write(&f, "2").unwrap();
        let t2 = trash.put(&f).unwrap();
        assert!(!f.exists());
        assert!(t1.files_path.ends_with("files/my file.txt"));
        assert!(t2.files_path.ends_with("files/my file.txt.2"));

        let info = fs::read_to_string(&t1.info_path).unwrap();
        assert!(info.contains("Path=") && info.contains("/my%20file.txt\n"));
        assert!(info.contains("DeletionDate="));

        // 戻す。元の場所が埋まっていたら戻せない
        trash.restore(&t2).unwrap();
        assert_eq!(fs::read_to_string(&f).unwrap(), "2");
        assert!(!t2.info_path.exists());
        assert!(trash.restore(&t1).is_err());
        fs::remove_dir_all(base).unwrap();
    }
}
