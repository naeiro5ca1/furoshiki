//! コマンドライン引数の解析。

use std::ffi::OsString;
use std::path::PathBuf;

pub const HELP: &str = "\
Emacs の dired 風に操作する、端末で動くファイラー

使い方: furo [オプション] [--] [ディレクトリ]

ディレクトリを省略すると、カレントディレクトリを開きます。

オプション:
  -h, --help     この説明を表示して終了
  -V, --version  バージョンを表示して終了
";

#[derive(Debug, PartialEq, Eq)]
pub enum Cli {
    /// ディレクトリを開く（None ならカレントディレクトリ）
    Open(Option<PathBuf>),
    Help,
    Version,
}

/// `args` にはコマンド名を除いた引数を渡す。
/// `-` で始まるディレクトリは `--` の後に書くか、`./-name` のように書く。
pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Cli, String> {
    let mut dir = None;
    let mut only_paths = false;
    for arg in args {
        if !only_paths {
            match arg.to_str() {
                Some("-h" | "--help") => return Ok(Cli::Help),
                Some("-V" | "--version") => return Ok(Cli::Version),
                Some("--") => {
                    only_paths = true;
                    continue;
                }
                _ if arg.as_encoded_bytes().starts_with(b"-") => {
                    return Err(format!("不明なオプション: {}", arg.to_string_lossy()));
                }
                _ => {}
            }
        }
        if dir.is_some() {
            return Err("ディレクトリは1つだけ指定してください".into());
        }
        dir = Some(PathBuf::from(arg));
    }
    Ok(Cli::Open(dir))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(args: &[&str]) -> Result<Cli, String> {
        parse(args.iter().map(OsString::from))
    }

    #[test]
    fn parse_arguments() {
        assert_eq!(p(&[]), Ok(Cli::Open(None)));
        assert_eq!(p(&["dir"]), Ok(Cli::Open(Some("dir".into()))));
        for a in ["-h", "--help"] {
            assert_eq!(p(&[a]), Ok(Cli::Help));
        }
        for a in ["-V", "--version"] {
            assert_eq!(p(&[a]), Ok(Cli::Version));
        }
        // -- の後はオプションとして扱わない
        assert_eq!(p(&["--", "--help"]), Ok(Cli::Open(Some("--help".into()))));
        assert!(p(&["--unknown"]).is_err());
        assert!(p(&["a", "b"]).is_err());
    }
}
