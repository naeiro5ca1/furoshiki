//! ファイル操作（コピー・移動・ゴミ箱への削除・ディレクトリ作成）。
//! 画面のことは知らない処理だけを置く。どの操作も undo 用の手順（Step）を返す。

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::trash::Trash;
use crate::undo::Step;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Copy,
    Move,
}

impl Op {
    pub fn verb(self) -> &'static str {
        match self {
            Op::Copy => "コピー",
            Op::Move => "移動",
        }
    }
}

/// (移動元, 行き先) の組
pub type Plan = Vec<(PathBuf, PathBuf)>;

/// 行き先の決め方は dired と同じ：
/// - 行き先が既存のディレクトリなら、その中へ同じ名前で置く
/// - そうでなく対象が1つなら、行き先の名前にする（リネーム）
/// - 対象が複数なのに行き先がディレクトリでなければエラー
///
/// 上書きでは行き先を先にゴミ箱へ移すので、移動元まで巻き込む組み合わせはここで断る。
pub fn plan(sources: &[PathBuf], target: &Path) -> Result<Plan, String> {
    let into_dir = target.is_dir();
    if !into_dir && sources.len() > 1 {
        return Err(format!(
            "{}: 複数の行き先にはディレクトリを指定してください",
            target.display()
        ));
    }
    if !into_dir && !target.parent().is_some_and(Path::is_dir) {
        return Err(format!("{}: 親ディレクトリがありません", target.display()));
    }

    let mut plan = Vec::new();
    for src in sources {
        let dst = if into_dir {
            let Some(name) = src.file_name() else {
                return Err(format!("{}: 名前のないパスです", src.display()));
            };
            target.join(name)
        } else {
            target.to_path_buf()
        };
        // シンボリックリンク経由の別名でも見分けられるよう、実際の場所で比べる
        let (real_src, real_dst) = (real_location(src), real_location(&dst));
        if real_dst == real_src {
            return Err(format!("{}: 移動元と行き先が同じです", src.display()));
        }
        if is_real_dir(src) && real_dst.starts_with(&real_src) {
            return Err(format!(
                "{}: ディレクトリを自分自身の中には置けません",
                src.display()
            ));
        }
        // 行き先がリンクのときは、移動元のパスがそのリンクを通る場合も巻き込まれる
        if real_src.starts_with(&real_dst) || src.starts_with(&dst) {
            return Err(format!(
                "{}: 移動元を含むディレクトリは上書きできません",
                dst.display()
            ));
        }
        plan.push((src.clone(), dst));
    }
    Ok(plan)
}

/// 行き先に既に何かある組の数
pub fn conflicts(plan: &Plan) -> usize {
    plan.iter().filter(|(_, d)| exists(d)).count()
}

/// 実行結果：成功数、undo 用の手順、失敗したもののエラー文
#[derive(Default)]
pub struct Outcome {
    pub ok: usize,
    pub steps: Vec<Step>,
    pub errors: Vec<String>,
}

impl Outcome {
    /// "3 件をコピーしました" / "2 件をコピーしました（1 件失敗: ...）" のような要約。
    /// `done` には "コピーしました" のような完了形を渡す
    pub fn summary(&self, done: &str) -> String {
        let done = format!("{} 件を{done}", self.ok);
        if self.errors.is_empty() {
            done
        } else {
            format!("{done}（{} 件失敗: {}）", self.errors.len(), self.errors.join("; "))
        }
    }
}

/// 計画を実行する。
/// 行き先に既にあるものはゴミ箱へ移してから置く（上書きの確認は呼び出し側で済ませておくこと）。
pub fn execute(op: Op, plan: &Plan, trash: &Trash) -> Outcome {
    let mut out = Outcome::default();
    for (src, dst) in plan {
        if exists(dst) {
            match trash.put(dst) {
                Ok(t) => out.steps.push(Step::Trashed(t)),
                Err(e) => {
                    out.errors.push(format!("{}: {e}", dst.display()));
                    continue;
                }
            }
        }
        let res = match op {
            Op::Copy => copy_recursive(src, dst).map(|()| Step::Copied(dst.clone())),
            Op::Move => move_path(src, dst).map(|()| Step::Moved {
                src: src.clone(),
                dst: dst.clone(),
            }),
        };
        match res {
            Ok(step) => {
                out.ok += 1;
                out.steps.push(step);
            }
            Err(e) => out.errors.push(format!("{}: {e}", src.display())),
        }
    }
    out
}

/// まとめてゴミ箱へ移す
pub fn trash_all(paths: &[PathBuf], trash: &Trash) -> Outcome {
    let mut out = Outcome::default();
    for p in paths {
        match trash.put(p) {
            Ok(t) => {
                out.ok += 1;
                out.steps.push(Step::Trashed(t));
            }
            Err(e) => out.errors.push(format!("{}: {e}", p.display())),
        }
    }
    out
}

/// 途中のディレクトリもまとめて作る。undo 用に、新しく作ったものを上の階層から順に返す
pub fn make_dirs(target: &Path) -> io::Result<Vec<Step>> {
    let mut missing: Vec<PathBuf> = target
        .ancestors()
        .take_while(|p| !exists(p))
        .map(Path::to_path_buf)
        .collect();
    missing.reverse();
    fs::create_dir_all(target)?;
    Ok(missing.into_iter().map(Step::Created).collect())
}

/// ファイル・ディレクトリ・シンボリックリンクのどれでも削除する。
/// シンボリックリンクはリンク先をたどらず、リンク自体を消す。
fn remove_any(p: &Path) -> io::Result<()> {
    if is_real_dir(p) {
        fs::remove_dir_all(p)
    } else {
        fs::remove_file(p)
    }
}

/// シンボリックリンクもリンク自体の存在で判定する（リンク切れも「ある」）
fn exists(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok()
}

/// 途中のシンボリックリンクを解決した場所。
/// 最後の要素はたどらない（リンク自体を操作の対象とするため）。まだ存在しなくてもよい
fn real_location(p: &Path) -> PathBuf {
    match (p.parent(), p.file_name()) {
        (Some(parent), Some(name)) => parent
            .canonicalize()
            .map_or_else(|_| p.to_path_buf(), |d| d.join(name)),
        _ => p.to_path_buf(),
    }
}

/// リンクをたどらずにディレクトリか
fn is_real_dir(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| m.is_dir())
}

/// ディレクトリは中身ごと、シンボリックリンクはリンクとしてコピーする
fn copy_recursive(src: &Path, dst: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(src)?;
    if meta.file_type().is_symlink() {
        std::os::unix::fs::symlink(fs::read_link(src)?, dst)
    } else if meta.is_dir() {
        fs::create_dir(dst)?;
        for de in fs::read_dir(src)? {
            let de = de?;
            copy_recursive(&de.path(), &dst.join(de.file_name()))?;
        }
        fs::set_permissions(dst, meta.permissions())
    } else {
        fs::copy(src, dst).map(|_| ())
    }
}

/// rename できない（別のファイルシステムへの移動）ときは、コピーしてから元を消す
pub fn move_path(src: &Path, dst: &Path) -> io::Result<()> {
    match fs::rename(src, dst) {
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {
            copy_recursive(src, dst)?;
            remove_any(src)
        }
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("filer-ops-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src/deep")).unwrap();
        fs::write(dir.join("src/deep/f.txt"), "hello").unwrap();
        std::os::unix::fs::symlink("deep/f.txt", dir.join("src/link")).unwrap();
        fs::create_dir(dir.join("dest")).unwrap();
        dir
    }

    #[test]
    fn plan_rules() {
        let d = tmp("plan");
        let src = vec![d.join("src")];
        // 既存ディレクトリへ → 中に同名で
        assert_eq!(plan(&src, &d.join("dest")).unwrap()[0].1, d.join("dest/src"));
        // 存在しない名前 → リネーム
        assert_eq!(plan(&src, &d.join("new")).unwrap()[0].1, d.join("new"));
        // 自分自身の中へは置けない
        assert!(plan(&src, &d.join("src/deep")).is_err());
        // 複数なのに行き先がディレクトリでない
        let two = vec![d.join("src"), d.join("dest")];
        assert!(plan(&two, &d.join("nope")).is_err());
        // 親ディレクトリがない
        assert!(plan(&src, &d.join("no/such")).is_err());
        fs::remove_dir_all(d).unwrap();
    }

    /// x/x を x の親へ置くと、行き先の x は移動元を含んでいる。
    /// 上書きすると移動元ごとゴミ箱へ移ってしまうので、計画の時点で断る
    #[test]
    fn plan_refuses_to_overwrite_ancestor_of_source() {
        let d = tmp("ancestor");
        fs::create_dir_all(d.join("x/x")).unwrap();
        fs::write(d.join("x/x/f.txt"), "hello").unwrap();
        assert!(plan(&[d.join("x/x")], &d).is_err());
        // ファイルでも同じ
        fs::create_dir(d.join("y")).unwrap();
        fs::write(d.join("y/y"), "hello").unwrap();
        assert!(plan(&[d.join("y/y")], &d).is_err());
        // 同名でも移動元を含まないディレクトリなら上書きできる
        fs::create_dir(d.join("dest/x")).unwrap();
        assert!(plan(&[d.join("x/x")], &d.join("dest")).is_ok());
        fs::remove_dir_all(d).unwrap();
    }

    /// 文字列としては違うパスでも、シンボリックリンク経由で同じ場所を指していれば断る
    #[test]
    fn plan_sees_through_symlinked_directories() {
        let d = tmp("symlink");
        std::os::unix::fs::symlink(&d, d.join("alias")).unwrap();
        let src = vec![d.join("src")];
        // 移動元と同じ場所
        assert!(plan(&src, &d.join("alias")).is_err());
        assert!(plan(&src, &d.join("alias/src")).is_err());
        // 自分自身の中
        assert!(plan(&src, &d.join("alias/src/deep")).is_err());
        // 移動元を含むディレクトリの上書き
        fs::create_dir_all(d.join("x/x")).unwrap();
        assert!(plan(&[d.join("x/x")], &d.join("alias")).is_err());
        // リンク自体はリンク先と別物なので、別の名前にリネームできる
        assert!(plan(&[d.join("alias")], &d.join("alias2")).is_ok());
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn copy_and_move_directories() {
        let d = tmp("exec");
        let trash = Trash::at(d.join("Trash"));
        let p = plan(&[d.join("src")], &d.join("dest")).unwrap();
        let out = execute(Op::Copy, &p, &trash);
        assert_eq!((out.ok, out.errors.len()), (1, 0));
        assert_eq!(fs::read_to_string(d.join("dest/src/deep/f.txt")).unwrap(), "hello");
        // シンボリックリンクはリンクのままコピーされる
        assert!(fs::symlink_metadata(d.join("dest/src/link")).unwrap().file_type().is_symlink());

        // 同じ場所へもう一度コピー → 衝突として数えられ、既存のものはゴミ箱へ
        assert_eq!(conflicts(&p), 1);
        let out = execute(Op::Copy, &p, &trash);
        assert!(matches!(out.steps.as_slice(), [Step::Trashed(_), Step::Copied(_)]));
        assert!(d.join("Trash/files/src/deep/f.txt").exists());

        let p = plan(&[d.join("src")], &d.join("moved")).unwrap();
        assert_eq!(execute(Op::Move, &p, &trash).ok, 1);
        assert!(!d.join("src").exists());
        assert!(d.join("moved/deep/f.txt").exists());
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn make_dirs_reports_only_new_ones() {
        let d = tmp("mkdir");
        let steps = make_dirs(&d.join("dest/x/y")).unwrap();
        let created: Vec<_> = steps
            .iter()
            .map(|s| match s {
                Step::Created(p) => p.strip_prefix(&d).unwrap().to_path_buf(),
                _ => panic!(),
            })
            .collect();
        // dest は既にあったので含まれない。上の階層から順に並ぶ
        assert_eq!(created, [PathBuf::from("dest/x"), PathBuf::from("dest/x/y")]);
        fs::remove_dir_all(d).unwrap();
    }
}
