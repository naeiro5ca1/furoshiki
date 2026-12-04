//! 画面の描画。
//!
//! 画面全体は「ウィンドウ領域／ミニバッファ（1行）」に分かれ、
//! ウィンドウ領域は配置の木（WinTree）に従って分割する。
//! 各ウィンドウは「パス行／一覧／モードライン」の3段構成。

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use chrono::{DateTime, Local};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Cell, Clear, Paragraph, Row, Table};
use unicode_width::UnicodeWidthStr;

use crate::app::{App, Mode};
use crate::pane::{Entry, Mark, Pane, Sort};
use crate::window::{Split, WinTree};

pub fn draw(f: &mut Frame, app: &mut App) {
    let [windows, minibuf] =
        Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(f.area());

    let ctx = Ctx {
        active: app.active,
        // まだ貼り付けていない切り取り（C-w）は薄く表示する
        cut: app.kill_ring.pending_cut().iter().map(PathBuf::as_path).collect(),
        defining_macro: app.recording.is_some(),
    };
    draw_tree(f, &app.tree, &mut app.panes, &ctx, windows);

    draw_minibuffer(f, app, minibuf);
}

fn draw_minibuffer(f: &mut Frame, app: &App, area: Rect) {
    match &app.mode {
        Mode::Confirm { prompt, .. } => f.render_widget(Paragraph::new(prompt.as_str()), area),
        Mode::Prompt { prompt, edit, .. } => {
            f.render_widget(Paragraph::new(format!("{prompt}{}", edit.text())), area);
            // 端末のカーソルを入力位置に置く（全角文字は幅2で数える）
            let x = area.x as usize + prompt.width() + edit.cursor_width();
            f.set_cursor_position((x.min(u16::MAX as usize) as u16, area.y));
            if !edit.completions.is_empty() {
                draw_completions(f, &edit.completions, area);
            }
        }
        Mode::Normal => {
            let text = app
                .pending_display()
                .or_else(|| app.message.clone())
                .unwrap_or_default();
            f.render_widget(Paragraph::new(text), area);
        }
    }
}

/// 補完候補を、ミニバッファの上に枠付きで重ねて表示する
fn draw_completions(f: &mut Frame, items: &[String], minibuf: Rect) {
    const MAX_ROWS: usize = 8;
    let width = minibuf.width as usize;
    // 候補を横に詰めて並べ、幅を超えたら折り返す
    let mut lines: Vec<String> = vec![String::new()];
    for item in items {
        let line = lines.last_mut().unwrap();
        if !line.is_empty() && line.width() + 2 + item.width() > width {
            lines.push(String::new());
        }
        let line = lines.last_mut().unwrap();
        if !line.is_empty() {
            line.push_str("  ");
        }
        line.push_str(item);
    }
    if lines.len() > MAX_ROWS {
        lines.truncate(MAX_ROWS - 1);
        lines.push(format!("…（全 {} 件）", items.len()));
    }

    let height = (lines.len() as u16 + 1).min(minibuf.y);
    let area = Rect::new(minibuf.x, minibuf.y - height, minibuf.width, height);
    f.render_widget(Clear, area);
    f.render_widget(
        Paragraph::new(lines.join("\n")).block(
            Block::new()
                .borders(Borders::TOP)
                .title(" 補完候補 ")
                .border_style(Style::new().fg(Color::DarkGray)),
        ),
        area,
    );
}

/// 配置の木をたどって、葉ごとにウィンドウを描く
/// 全ウィンドウの描画で共通に使う情報
struct Ctx<'a> {
    /// 選択中のペイン番号
    active: usize,
    cut: HashSet<&'a Path>,
    /// マクロを記録中か（モードラインに Def と出す）
    defining_macro: bool,
}

fn draw_tree(f: &mut Frame, tree: &WinTree, panes: &mut [Pane], ctx: &Ctx, area: Rect) {
    match tree {
        WinTree::Leaf(i) => draw_pane(f, &mut panes[*i], *i == ctx.active, ctx, area),
        WinTree::Node {
            split: Split::Below,
            first,
            second,
        } => {
            let [a, b] = Layout::vertical([Constraint::Fill(1); 2]).areas(area);
            draw_tree(f, first, panes, ctx, a);
            draw_tree(f, second, panes, ctx, b);
        }
        WinTree::Node {
            split: Split::Right,
            first,
            second,
        } => {
            // 左右の間に縦線を引く（Emacs の縦の区切り線）
            let [a, sep, b] = Layout::horizontal([
                Constraint::Fill(1),
                Constraint::Length(1),
                Constraint::Fill(1),
            ])
            .areas(area);
            draw_tree(f, first, panes, ctx, a);
            f.render_widget(
                Block::new()
                    .borders(Borders::LEFT)
                    .border_style(Style::new().fg(Color::DarkGray)),
                sep,
            );
            draw_tree(f, second, panes, ctx, b);
        }
    }
}

fn draw_pane(f: &mut Frame, pane: &mut Pane, is_active: bool, ctx: &Ctx, area: Rect) {
    let [header, list, modeline] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .areas(area);

    // パス行（dired の "  /path/to/dir:" に相当）
    f.render_widget(
        Paragraph::new(format!("  {}:", pane.cwd.display()))
            .style(Style::new().add_modifier(Modifier::BOLD)),
        header,
    );

    // 一覧。カーソル行の強調は選択中のウィンドウだけ強くする
    pane.page_height = list.height as usize;
    let highlight = if is_active {
        Style::new().bg(Color::DarkGray)
    } else {
        Style::new().add_modifier(Modifier::UNDERLINED)
    };
    let cols = columns(list.width, pane.view.show_details);
    let table = Table::new(
        pane.entries
            .iter()
            .map(|e| entry_row(e, ctx.cut.contains(e.path.as_path()), &cols)),
        cols.iter().map(|c| c.constraint()),
    )
    .row_highlight_style(highlight);
    f.render_stateful_widget(table, list, &mut pane.table_state);

    // モードライン。選択中は反転、それ以外は灰色
    let dir_name = pane
        .cwd
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "/".into());
    let pos = if pane.entries.is_empty() {
        "0/0".to_string()
    } else {
        format!("{}/{}", pane.cursor() + 1, pane.entries.len())
    };
    // Emacs と同じく、並び順と Omit（隠しファイルを隠している）をモード名に添える
    let sort = match pane.view.sort {
        Sort::Name => "by name",
        Sort::Time => "by date",
    };
    let omit = if pane.view.show_hidden { "" } else { " Omit" };
    let def = if ctx.defining_macro { " Def" } else { "" };
    let ml = format!(
        " -:--- {dir_name}    {pos}    *{} D{}    (Dired {sort}{omit}{def})",
        pane.count(Mark::Marked),
        pane.count(Mark::Delete)
    );
    let ml_style = if is_active {
        Style::new().add_modifier(Modifier::REVERSED)
    } else {
        Style::new().bg(Color::DarkGray).fg(Color::Gray)
    };
    f.render_widget(Paragraph::new(ml).style(ml_style), modeline);
}

/// 一覧の列
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Col {
    Mark,
    Perm,
    Size,
    Time,
    Name,
}

impl Col {
    fn width(self) -> u16 {
        match self {
            Col::Mark => 1,
            Col::Perm => 10,
            Col::Size => 6,
            Col::Time => 12,
            Col::Name => 0, // 残り全部
        }
    }

    fn constraint(self) -> Constraint {
        match self {
            Col::Name => Constraint::Fill(1),
            c => Constraint::Length(c.width()),
        }
    }
}

/// 名前の欄に最低限確保したい幅
const MIN_NAME_WIDTH: u16 = 20;

/// 表示する列を決める。詳細を出す設定でも、幅が足りなければ
/// 日時 → パーミッション → サイズ の順に省いて名前の欄を確保する。
fn columns(width: u16, show_details: bool) -> Vec<Col> {
    let mut details = if show_details {
        vec![Col::Perm, Col::Size, Col::Time]
    } else {
        vec![]
    };
    let used = |d: &[Col]| -> u16 {
        // マークの列と、各列の間の空白（1桁ずつ）
        Col::Mark.width() + 1 + d.iter().map(|c| c.width() + 1).sum::<u16>()
    };
    for drop in [Col::Time, Col::Perm, Col::Size] {
        if width.saturating_sub(used(&details)) >= MIN_NAME_WIDTH {
            break;
        }
        details.retain(|c| *c != drop);
    }
    let mut cols = vec![Col::Mark];
    cols.extend(details);
    cols.push(Col::Name);
    cols
}

fn entry_row<'a>(e: &'a Entry, is_cut: bool, cols: &[Col]) -> Row<'a> {
    let (mark, row_style) = match e.mark {
        Mark::None => (" ", Style::new()),
        Mark::Marked => ("*", Style::new().fg(Color::Yellow)),
        Mark::Delete => ("D", Style::new().fg(Color::Red)),
    };

    let name_style = if e.link_target.is_some() {
        Style::new().fg(Color::Cyan)
    } else if e.is_dir {
        Style::new().fg(Color::Blue).add_modifier(Modifier::BOLD)
    } else {
        Style::new()
    };
    let mut name = vec![Span::styled(e.name.as_str(), name_style)];
    if let Some(t) = &e.link_target {
        name.push(Span::raw(format!(" -> {}", t.display())));
    }

    let mut name = Some(Line::from(name));
    let cells = cols.iter().map(|c| match c {
        Col::Mark => Cell::from(mark),
        Col::Perm => Cell::from(perm_string(e)),
        Col::Size => Cell::from(Line::from(human_size(e.size)).right_aligned()),
        Col::Time => Cell::from(format_time(e.modified)),
        Col::Name => Cell::from(name.take().unwrap_or_default()),
    });
    Row::new(cells.collect::<Vec<_>>())
    .style(if is_cut {
        row_style.add_modifier(Modifier::DIM)
    } else {
        row_style
    })
}

/// "drwxr-xr-x" 形式
fn perm_string(e: &Entry) -> String {
    let kind = if e.link_target.is_some() {
        'l'
    } else if e.is_dir {
        'd'
    } else {
        '-'
    };
    let mut s = String::with_capacity(10);
    s.push(kind);
    for shift in [6, 3, 0] {
        let bits = (e.mode >> shift) & 0o7;
        s.push(if bits & 4 != 0 { 'r' } else { '-' });
        s.push(if bits & 2 != 0 { 'w' } else { '-' });
        s.push(if bits & 1 != 0 { 'x' } else { '-' });
    }
    s
}

/// `ls -h` 風のサイズ表記
fn human_size(n: u64) -> String {
    const UNITS: [&str; 6] = ["K", "M", "G", "T", "P", "E"];
    if n < 1024 {
        return n.to_string();
    }
    let mut v = n as f64 / 1024.0;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if v < 10.0 {
        format!("{v:.1}{}", UNITS[i])
    } else {
        format!("{v:.0}{}", UNITS[i])
    }
}

/// `ls -l` 風：半年以内なら時刻、それより古ければ年を表示
fn format_time(t: Option<SystemTime>) -> String {
    let Some(t) = t else { return "?".into() };
    let dt: DateTime<Local> = t.into();
    let half_year = Duration::from_secs(60 * 60 * 24 * 182);
    let recent = SystemTime::now()
        .duration_since(t)
        .map(|d| d < half_year)
        .unwrap_or(true);
    if recent {
        dt.format("%b %d %H:%M").to_string()
    } else {
        dt.format("%b %d  %Y").to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_shrink_with_width() {
        use Col::*;
        // 十分広ければ全部（1+1 + 11+7+13 = 33 桁 + 名前 20 桁）
        assert_eq!(columns(80, true), [Mark, Perm, Size, Time, Name]);
        assert_eq!(columns(53, true), [Mark, Perm, Size, Time, Name]);
        // 狭くなると 日時 → パーミッション → サイズ の順に省く
        assert_eq!(columns(52, true), [Mark, Perm, Size, Name]);
        assert_eq!(columns(39, true), [Mark, Size, Name]);
        assert_eq!(columns(28, true), [Mark, Name]);
        // 詳細を隠す設定なら、幅に関係なく名前だけ
        assert_eq!(columns(200, false), [Mark, Name]);
    }
}
