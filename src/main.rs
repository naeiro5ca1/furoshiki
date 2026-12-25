mod app;
mod cli;
mod fileops;
mod keymap;
mod killring;
mod minibuffer;
mod pane;
mod trash;
mod ui;
mod undo;
mod window;

use std::path::Path;

use anyhow::Result;
use ratatui::DefaultTerminal;
use ratatui::crossterm::event::{self, Event, KeyEventKind};

use app::{App, External};
use cli::Cli;

fn main() -> Result<()> {
    // 引数でディレクトリを指定できる（省略時はカレントディレクトリ）
    let dir = match cli::parse(std::env::args_os().skip(1)) {
        Ok(Cli::Open(Some(dir))) => dir,
        Ok(Cli::Open(None)) => std::env::current_dir()?,
        Ok(Cli::Help) => {
            print!("{}", cli::HELP);
            return Ok(());
        }
        Ok(Cli::Version) => {
            println!("furo {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Err(msg) => {
            eprintln!("furo: {msg}\n使い方は furo --help で確認できます");
            std::process::exit(2);
        }
    };
    let mut app = App::new(&dir)?;

    // ratatui::init は raw モード・代替画面への切り替えと、
    // パニック時に端末を元に戻すフックの設定をまとめて行う
    let mut terminal = ratatui::init();
    let result = run(&mut terminal, &mut app);
    ratatui::restore();
    result
}

/// イベントループ：描画 → キー入力待ち → 状態更新 を繰り返す
fn run(terminal: &mut DefaultTerminal, app: &mut App) -> Result<()> {
    while !app.should_quit {
        terminal.draw(|f| ui::draw(f, app))?;
        if let Event::Key(key) = event::read()?
            && key.kind == KeyEventKind::Press
        {
            app.handle_key(key);
        }
        if let Some(ext) = app.external.take() {
            run_external(terminal, app, ext)?;
        }
    }
    Ok(())
}

/// 端末をいったん通常の状態に戻して外部コマンドを実行し、終わったら TUI に復帰する
fn run_external(terminal: &mut DefaultTerminal, app: &mut App, ext: External) -> Result<()> {
    ratatui::restore();
    let result = match ext {
        External::Edit(path) => edit_file(&path),
    };
    *terminal = ratatui::init();
    terminal.clear()?;
    // 編集中にファイルが増減しているかもしれないので読み直す
    app.reload_all();
    if let Err(msg) = result {
        app.message = Some(msg);
    }
    Ok(())
}

/// $VISUAL → $EDITOR → vi の順にエディタを決めて起動し、終了を待つ。
/// "code --wait" のように引数付きで設定されていても動くよう、空白で区切る。
fn edit_file(path: &Path) -> Result<(), String> {
    let editor = ["VISUAL", "EDITOR"]
        .iter()
        .find_map(|v| std::env::var(v).ok().filter(|s| !s.trim().is_empty()))
        .unwrap_or_else(|| "vi".into());
    let mut parts = editor.split_whitespace();
    let program = parts.next().unwrap_or("vi");
    let mut cmd = std::process::Command::new(program);
    cmd.args(parts).arg(path);
    if let Some(dir) = path.parent() {
        cmd.current_dir(dir);
    }
    match cmd.status() {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(format!("{editor} が異常終了しました（{s}）")),
        Err(e) => Err(format!("{editor} を起動できません: {e}")),
    }
}
