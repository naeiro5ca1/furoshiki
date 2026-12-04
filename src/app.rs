//! アプリケーション全体の状態と、コマンドの実行。
//!
//! ウィンドウごとの状態は `Pane`、ウィンドウの配置は `WinTree` が持つ。
//! ここにはミニバッファや入力途中のキーなど、全体で1つだけのものを置く。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use anyhow::Result;
use ratatui::crossterm::event::{KeyCode, KeyEvent};

use crate::fileops::{self, Op, Plan};
use crate::keymap::{Command, Key, Keymap, Lookup, format_seq};
use crate::killring::{Kill, KillRing};
use crate::minibuffer::{self, EditResult, LineEdit};
use crate::pane::{Pane, Sort, View};
use crate::trash::Trash;
use crate::undo::History;
use crate::window::{Split, WinTree};

/// 入力の受け付け方。
pub enum Mode {
    Normal,
    /// y / n の確認待ち
    Confirm { prompt: String, action: Action },
    /// ミニバッファで文字を入力中
    Prompt {
        prompt: String,
        edit: LineEdit,
        purpose: Purpose,
    },
}

/// 確認のあとに実行する操作
pub enum Action {
    Delete(Vec<PathBuf>),
    Transfer(Op, Plan),
    /// kill ring の `index` 番目を貼り付ける
    Yank { index: usize, op: Op, plan: Plan },
}

/// `C-u` で入力中の回数指定（universal argument）
#[derive(Default)]
pub struct PrefixArg {
    /// C-u を押した回数（C-u だけなら 4、C-u C-u なら 16）
    times: u32,
    /// C-u の後に打った数字
    digits: String,
}

impl PrefixArg {
    pub fn value(&self) -> usize {
        if self.digits.is_empty() {
            4usize.pow(self.times)
        } else {
            self.digits.parse().unwrap_or(1)
        }
    }

    /// "C-u 10" のような表示
    fn display(&self) -> String {
        let mut s = vec!["C-u"; self.times as usize].join(" ");
        if !self.digits.is_empty() {
            s = format!("{s} {}", self.digits);
        }
        s
    }
}

/// 直前のコマンドが yank だったときの情報（M-y で使う）
#[derive(Clone, Copy)]
pub struct YankState {
    /// 貼り付けた kill ring の位置
    index: usize,
    /// 貼り付けが undo 履歴に記録されたか（M-y で取り消す必要があるか）
    recorded: bool,
}

/// ミニバッファの入力を何に使うか
pub enum Purpose {
    /// コピー・移動の行き先（対象は入力を始めた時点で確定させておく）
    Transfer(Op, Vec<PathBuf>),
    Mkdir,
    FindFile,
}

/// 端末を一時的に明け渡す必要がある操作（main のイベントループが実行する）
pub enum External {
    Edit(PathBuf),
}

pub struct App {
    /// 全ペイン。番号は `tree` の葉と対応する
    pub panes: Vec<Pane>,
    /// ウィンドウの配置
    pub tree: WinTree,
    /// 選択中のペインの番号
    pub active: usize,
    /// ミニバッファに表示するメッセージ
    pub message: Option<String>,
    /// 入力途中の連続キー
    pub pending: Vec<Key>,
    pub mode: Mode,
    /// main に実行してほしい外部コマンド
    pub external: Option<External>,
    /// 削除や上書きで使うゴミ箱
    pub trash: Trash,
    /// undo 用の操作履歴
    pub history: History,
    pub kill_ring: KillRing,
    /// 直前のコマンドが yank なら Some（それ以外のキーを押すと None に戻る）
    last_yank: Option<YankState>,
    /// 入力中の C-u（回数指定）
    pub prefix_arg: Option<PrefixArg>,
    /// マクロを記録中なら、ここまでに押したキー
    pub recording: Option<Vec<Key>>,
    /// 最後に記録したマクロ
    pub last_macro: Option<Vec<Key>>,
    /// マクロを再生中か
    playing: bool,
    /// 直前のコマンドが C-x e なら true（e だけで繰り返せる）
    macro_repeatable: bool,
    /// このキー入力で何かが失敗したか（マクロの再生を止める合図）
    failed: bool,
    pub should_quit: bool,
    keymap: Keymap,
}

impl App {
    pub fn new(dir: &Path) -> Result<Self> {
        Ok(Self {
            panes: vec![Pane::open(dir, View::default())?],
            tree: WinTree::Leaf(0),
            active: 0,
            message: None,
            pending: Vec::new(),
            mode: Mode::Normal,
            external: None,
            // テストでは本物のゴミ箱を汚さないよう、一時ディレクトリを使う
            #[cfg(not(test))]
            trash: Trash::home(),
            #[cfg(test)]
            trash: Trash::at(
                std::env::temp_dir().join(format!("filer-test-trash-{}", std::process::id())),
            ),
            history: History::default(),
            kill_ring: KillRing::default(),
            last_yank: None,
            prefix_arg: None,
            recording: None,
            last_macro: None,
            playing: false,
            macro_repeatable: false,
            failed: false,
            should_quit: false,
            keymap: Keymap::emacs(),
        })
    }

    pub fn pane(&self) -> &Pane {
        &self.panes[self.active]
    }

    pub fn pane_mut(&mut self) -> &mut Pane {
        &mut self.panes[self.active]
    }

    /// 選択中の次のウィンドウ（C-x o で移る先）。
    /// コピー・移動の行き先の既定値にも使う（dired-dwim-target）。
    pub fn next_pane(&self) -> usize {
        let order = self.tree.order();
        let pos = order.iter().position(|&i| i == self.active).unwrap_or(0);
        order[(pos + 1) % order.len()]
    }

    /// エラーならミニバッファに表示する
    fn report(&mut self, result: Result<()>) {
        if let Err(err) = result {
            self.fail(format!("{err:#}"));
        }
    }

    /// 失敗を表示する。マクロの再生中なら、ここで再生を止める
    fn fail(&mut self, msg: impl Into<String>) {
        self.message = Some(msg.into());
        self.failed = true;
    }

    /// ファイル操作の結果を表示する（1件でも失敗があれば失敗扱い）
    fn finish(&mut self, out: &fileops::Outcome, done: &str) {
        let msg = out.summary(done);
        if out.errors.is_empty() {
            self.message = Some(msg);
        } else {
            self.fail(msg);
        }
    }

    // ---- キー入力 ----------------------------------------------------------

    /// 端末からのキー入力。マクロの記録中なら記録してから処理する
    pub fn handle_key(&mut self, ev: KeyEvent) {
        let key = Key::from_event(ev);
        if let Some(rec) = &mut self.recording {
            rec.push(key);
        }
        self.failed = false;
        self.dispatch(key);
    }

    /// ミニバッファに出す入力途中の表示（"C-u 10 C-x-" など）
    pub fn pending_display(&self) -> Option<String> {
        let mut parts = Vec::new();
        if let Some(arg) = &self.prefix_arg {
            parts.push(arg.display());
        }
        if !self.pending.is_empty() {
            parts.push(format_seq(&self.pending));
        }
        (!parts.is_empty()).then(|| parts.join(" ") + "-")
    }

    /// 1打鍵ぶんの処理。マクロの再生でも、記録したキーをここへ流し込む
    fn dispatch(&mut self, key: Key) {
        self.message = None;
        // M-y は「直前が yank のとき」だけ使える。どのキーを押しても一旦リセットし、
        // yank を実行したときにまた設定する。C-x e の後の e も同じ
        let last_yank = self.last_yank.take();
        let macro_repeatable = std::mem::take(&mut self.macro_repeatable);

        match &mut self.mode {
            Mode::Normal => {}
            Mode::Confirm { .. } => return self.handle_confirm(key),
            Mode::Prompt { edit, .. } => {
                match edit.handle(key, &self.panes[self.active].cwd) {
                    EditResult::Continue => {}
                    EditResult::Cancel => {
                        self.mode = Mode::Normal;
                        self.fail("Quit");
                    }
                    EditResult::Submit => {
                        if let Mode::Prompt { edit, purpose, .. } =
                            std::mem::replace(&mut self.mode, Mode::Normal)
                        {
                            self.submit(purpose, &edit.text());
                        }
                    }
                }
                return;
            }
        }

        // C-g は入力途中のキーを取り消す（keyboard-quit）。マクロの記録中なら記録も中止する
        if key == Key::ctrl('g') {
            self.pending.clear();
            self.prefix_arg = None;
            if !self.playing && self.recording.take().is_some() {
                self.fail("マクロの記録を中止しました");
            } else {
                self.fail("Quit");
            }
            return;
        }

        if self.pending.is_empty() {
            // C-x e の直後は e だけで繰り返せる
            if macro_repeatable && self.prefix_arg.is_none() && key == Key::plain('e') {
                return self.execute_macro(1);
            }
            // C-u と、その後の数字は回数指定として受け取る
            if key == Key::ctrl('u') {
                self.prefix_arg.get_or_insert_default().times += 1;
                return;
            }
            if let (Some(arg), KeyCode::Char(c @ '0'..='9')) = (&mut self.prefix_arg, key.code)
                && key.mods.is_empty()
                && arg.digits.len() < 6
            {
                arg.digits.push(c);
                return;
            }
        }

        self.pending.push(key);
        match self.keymap.lookup(&self.pending) {
            Lookup::Command(cmd) => {
                let seq_len = self.pending.len();
                self.pending.clear();
                let count = self.prefix_arg.take().map(|a| a.value());
                match cmd {
                    Command::YankPop => self.yank_pop(last_yank),
                    Command::EndMacro => self.end_macro(seq_len),
                    Command::ExecuteMacro => self.execute_macro(count.unwrap_or(1)),
                    Command::EndOrCallMacro if self.recording.is_some() => self.end_macro(seq_len),
                    Command::EndOrCallMacro => self.execute_macro(count.unwrap_or(1)),
                    cmd => self.run_counted(cmd, count),
                }
            }
            Lookup::Prefix => {} // 続きのキーを待つ
            Lookup::Undefined => {
                self.fail(format!("{} is undefined", format_seq(&self.pending)));
                self.pending.clear();
                self.prefix_arg = None;
            }
        }
    }

    /// 回数指定付きでコマンドを実行する。移動とマークだけ繰り返し、それ以外は1回
    fn run_counted(&mut self, cmd: Command, count: Option<usize>) {
        use Command::*;
        match cmd {
            NextLine | PrevLine | Mark | Unmark | FlagDelete | UnmarkBackward => {
                for _ in 0..count.unwrap_or(1) {
                    let before = self.pane().cursor();
                    self.run(cmd);
                    // 失敗したか、端で進めなくなったら止める
                    if self.failed || self.pane().cursor() == before {
                        break;
                    }
                }
            }
            _ => self.run(cmd),
        }
    }

    // ---- キーボードマクロ ----------------------------------------------------

    fn start_macro(&mut self) {
        if self.playing {
            return;
        }
        if self.recording.is_some() {
            return self.fail("既にマクロを記録中です");
        }
        self.recording = Some(Vec::new());
        self.message = Some("マクロの記録を開始しました（C-x ) で終了）".into());
    }

    /// 記録を終える。`seq_len` は終了に使ったキー（C-x ) なら2打鍵）で、記録から取り除く
    fn end_macro(&mut self, seq_len: usize) {
        if self.playing {
            return;
        }
        let Some(mut keys) = self.recording.take() else {
            return self.fail("マクロを記録していません");
        };
        keys.truncate(keys.len().saturating_sub(seq_len));
        self.message = Some(format!(
            "マクロを記録しました（{} キー、C-x e で実行）",
            keys.len()
        ));
        self.last_macro = Some(keys);
    }

    /// 最後に記録したマクロを `times` 回再生する。0 なら失敗するまで繰り返す。
    /// 途中で何かが失敗したら、そこで止める
    fn execute_macro(&mut self, times: usize) {
        if self.playing {
            return;
        }
        if self.recording.is_some() {
            return self.fail("記録中はマクロを実行できません");
        }
        let Some(keys) = self.last_macro.clone() else {
            return self.fail("マクロが記録されていません");
        };
        const MAX_REPEAT: usize = 10_000;
        let until_fail = times == 0;
        let limit = if until_fail { MAX_REPEAT } else { times };

        self.playing = true;
        let mut done = 0;
        let mut stopped = None;
        while done < limit {
            self.failed = false;
            for &k in &keys {
                self.dispatch(k);
                if self.failed || self.external.is_some() || self.should_quit {
                    break;
                }
            }
            if self.failed {
                stopped = self.message.clone();
                break;
            }
            done += 1;
            // エディタの起動や終了は、ここでマクロを抜けてから行う
            if self.external.is_some() || self.should_quit {
                break;
            }
        }
        self.playing = false;

        // 途中で止まったら、開きかけの入力欄や確認は閉じておく
        if stopped.is_some() {
            self.mode = Mode::Normal;
            self.pending.clear();
            self.prefix_arg = None;
        }
        self.macro_repeatable = true;
        match stopped {
            None => self.message = Some(format!("マクロを {done} 回実行しました（e で再実行）")),
            // 「失敗するまで繰り返す」なら、失敗で止まるのが正常な終わり方
            Some(why) if until_fail => {
                self.message = Some(format!("マクロを {done} 回実行しました（停止: {why}）"))
            }
            Some(why) => self.fail(format!("マクロを {done} 回実行したところで停止: {why}")),
        }
    }

    fn handle_confirm(&mut self, key: Key) {
        use ratatui::crossterm::event::KeyCode::Char;
        let Mode::Confirm { prompt, action } = std::mem::replace(&mut self.mode, Mode::Normal)
        else {
            return;
        };
        match key.code {
            Char('y') if key.mods.is_empty() => match action {
                Action::Delete(paths) => self.delete_paths(&paths),
                Action::Transfer(op, plan) => self.transfer(op, &plan),
                Action::Yank { index, op, plan } => self.do_yank(index, op, &plan),
            },
            Char('n') if key.mods.is_empty() => self.message = Some("取り消しました".into()),
            _ if key == Key::ctrl('g') => self.fail("Quit"),
            _ => {
                // それ以外のキーは無視して確認を続ける
                self.mode = Mode::Confirm { prompt, action };
            }
        }
    }

    fn start_prompt(&mut self, prompt: String, initial: &str, purpose: Purpose) {
        self.mode = Mode::Prompt {
            prompt,
            edit: LineEdit::new(initial),
            purpose,
        };
    }

    // ---- コマンド ----------------------------------------------------------

    fn run(&mut self, cmd: Command) {
        use Command::*;
        let page = self.pane().page_height.max(1) as isize;
        match cmd {
            // 端で進めないときは失敗にする（マクロを「最後の行まで」繰り返すときの止め所になる）
            NextLine => {
                if self.pane().cursor() + 1 >= self.pane().entries.len() {
                    self.fail("最後の行です");
                } else {
                    self.pane_mut().move_cursor(1);
                }
            }
            PrevLine => {
                if self.pane().cursor() == 0 {
                    self.fail("最初の行です");
                } else {
                    self.pane_mut().move_cursor(-1);
                }
            }
            PageDown => self.pane_mut().move_cursor(page),
            PageUp => self.pane_mut().move_cursor(-page),
            Top => self.pane_mut().set_cursor(0),
            Bottom => self.pane_mut().set_cursor(usize::MAX),
            Open => self.open(),
            OpenOtherWindow => self.open_other_window(),
            OpenExternal => self.open_external(),
            UpDir => {
                let r = self.pane_mut().up_dir();
                self.report(r);
            }
            Mark => self.pane_mut().mark_and_next(crate::pane::Mark::Marked),
            Unmark => self.pane_mut().mark_and_next(crate::pane::Mark::None),
            FlagDelete => self.pane_mut().mark_and_next(crate::pane::Mark::Delete),
            UnmarkBackward => self.pane_mut().unmark_backward(),
            UnmarkAll => {
                let n = self.pane_mut().unmark_all();
                self.message = Some(format!("{n} 件のマークを外しました"));
            }
            ToggleMarks => self.pane_mut().toggle_marks(),
            ExecuteFlagged => {
                let paths = self.pane().paths_with(crate::pane::Mark::Delete);
                if paths.is_empty() {
                    self.message = Some("(削除フラグの付いたファイルはありません)".into());
                } else {
                    self.mode = Mode::Confirm {
                        prompt: format!("{} 件をゴミ箱へ移しますか？ (y or n) ", paths.len()),
                        action: Action::Delete(paths),
                    };
                }
            }
            Undo => self.undo(),
            Kill => self.kill(Op::Move),
            CopyAsKill => self.kill(Op::Copy),
            Yank => self.yank(0),
            Copy => self.start_transfer(Op::Copy),
            Rename => self.start_transfer(Op::Move),
            CreateDir => {
                let initial = dir_input(&self.pane().cwd);
                self.start_prompt("作成するディレクトリ: ".into(), &initial, Purpose::Mkdir);
            }
            FindFile => {
                let initial = dir_input(&self.pane().cwd);
                self.start_prompt("開く: ".into(), &initial, Purpose::FindFile);
            }
            Refresh => {
                let r = self.pane_mut().reload();
                self.report(r);
                if self.message.is_none() {
                    self.message = Some("再読み込みしました".into());
                }
            }
            ToggleHidden => self.change_view(|v| v.show_hidden = !v.show_hidden),
            ToggleDetails => self.change_view(|v| v.show_details = !v.show_details),
            ToggleSort => self.change_view(|v| {
                v.sort = match v.sort {
                    Sort::Name => Sort::Time,
                    Sort::Time => Sort::Name,
                }
            }),
            SplitBelow => self.split(Split::Below),
            SplitRight => self.split(Split::Right),
            OtherWindow => self.active = self.next_pane(),
            DeleteWindow => self.delete_window(),
            DeleteOtherWindows => {
                let pane = self.panes.swap_remove(self.active);
                self.panes = vec![pane];
                self.tree = WinTree::Leaf(0);
                self.active = 0;
            }
            StartMacro => self.start_macro(),
            // 以下は dispatch で直前の状態と一緒に処理する
            YankPop | EndMacro | ExecuteMacro | EndOrCallMacro => {}
            Quit => self.should_quit = true,
        }
    }

    /// 選択中のウィンドウの表示設定を変える
    fn change_view(&mut self, f: impl FnOnce(&mut View)) {
        let mut view = self.pane().view;
        f(&mut view);
        let r = self.pane_mut().set_view(view);
        self.report(r);
    }

    /// ディレクトリなら入り、ファイルならエディタで開く
    fn open(&mut self) {
        let Some(e) = self.pane().current() else { return };
        let path = e.path.clone();
        if e.is_dir {
            let r = self.pane_mut().change_dir(&path, None);
            self.report(r);
        } else {
            self.external = Some(External::Edit(path));
        }
    }

    /// dired の `o`：カーソル位置のディレクトリを別ウィンドウで開き、そちらへ移る。
    /// ウィンドウが1つしかなければ左右に分割する。ファイルならエディタで開く。
    fn open_other_window(&mut self) {
        let Some(e) = self.pane().current() else { return };
        if !e.is_dir {
            return self.open();
        }
        let path = e.path.clone();
        if self.panes.len() == 1 {
            self.split(Split::Right);
        }
        let target = self.next_pane();
        let r = self.panes[target].change_dir(&path, None);
        if r.is_ok() {
            self.active = target;
        }
        self.report(r);
    }

    /// dired の `W`：既定のアプリ（xdg-open）で開く。終了は待たない
    fn open_external(&mut self) {
        let Some(e) = self.pane().current() else { return };
        let name = e.name.clone();
        let spawned = std::process::Command::new("xdg-open")
            .arg(&e.path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        match spawned {
            Ok(_) => self.message = Some(format!("{name} を既定のアプリで開きました")),
            Err(err) => self.fail(format!("xdg-open を起動できません: {err}")),
        }
    }

    /// `C` / `R`：行き先を尋ねる。既定値は次のウィンドウのディレクトリ（dired-dwim-target）
    fn start_transfer(&mut self, op: Op) {
        let sources = self.pane().targets();
        let label = match sources.as_slice() {
            [] => return,
            [one] => one
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            many => format!("{} 件", many.len()),
        };
        let dest = if self.panes.len() > 1 {
            &self.panes[self.next_pane()].cwd
        } else {
            &self.pane().cwd
        };
        let initial = dir_input(dest);
        self.start_prompt(
            format!("{label} の{}先: ", op.verb()),
            &initial,
            Purpose::Transfer(op, sources),
        );
    }

    /// ミニバッファの入力が確定した
    fn submit(&mut self, purpose: Purpose, text: &str) {
        if text.trim().is_empty() {
            self.fail("入力が空です");
            return;
        }
        let target = minibuffer::resolve(text, &self.pane().cwd);
        match purpose {
            Purpose::Transfer(op, sources) => match fileops::plan(&sources, &target) {
                Err(e) => self.fail(e),
                Ok(plan) => match fileops::conflicts(&plan) {
                    0 => self.transfer(op, &plan),
                    n => {
                        self.mode = Mode::Confirm {
                            prompt: format!(
                                "{n} 件が行き先に既にあります。上書きしますか？（既存のものはゴミ箱へ） (y or n) "
                            ),
                            action: Action::Transfer(op, plan),
                        }
                    }
                },
            },
            Purpose::Mkdir => {
                if target.exists() {
                    self.fail(format!("{} は既に存在します", target.display()));
                    return;
                }
                // dired と同じく、途中のディレクトリもまとめて作る
                match fileops::make_dirs(&target) {
                    Ok(steps) => {
                        self.history.push(format!("{} を作成", target.display()), steps);
                        self.reload_all();
                        self.focus_toward(&target);
                        self.message = Some(format!("作成しました: {}", target.display()));
                    }
                    Err(e) => self.fail(format!("{}: {e}", target.display())),
                }
            }
            Purpose::FindFile => self.find_file(&target),
        }
    }

    /// `C-x C-f`：ディレクトリならそこへ移動、ファイルならその場所へ移動してエディタで開く。
    /// 存在しないファイルも（親ディレクトリがあれば）新規ファイルとしてエディタで開く。
    fn find_file(&mut self, target: &Path) {
        if target.is_dir() {
            let r = self.pane_mut().change_dir(target, None);
            return self.report(r);
        }
        let Some(parent) = target.parent().filter(|p| p.is_dir()) else {
            self.fail(format!("{}: 親ディレクトリがありません", target.display()));
            return;
        };
        let name = target.file_name().map(|n| n.to_string_lossy().into_owned());
        let r = self.pane_mut().change_dir(parent, name.as_deref());
        self.report(r);
        self.external = Some(External::Edit(target.to_path_buf()));
    }

    fn transfer(&mut self, op: Op, plan: &Plan) {
        let out = fileops::execute(op, plan, &self.trash);
        self.history
            .push(format!("{} 件の{}", out.ok, op.verb()), out.steps.clone());
        self.reload_all();
        // 1件だけなら、行き先が今のディレクトリにある場合はそこへカーソルを移す（リネーム時に便利）
        if let [(_, dst)] = plan.as_slice() {
            self.focus_if_here(dst);
        }
        self.finish(&out, &format!("{}しました", op.verb()));
    }

    // ---- kill ring ---------------------------------------------------------

    /// `C-w` / `M-w`：対象を kill ring に積む（ファイルはまだ動かさない）
    fn kill(&mut self, op: Op) {
        let paths = self.pane().targets();
        if paths.is_empty() {
            return;
        }
        let kill = Kill { op, paths };
        let label = kill.label();
        self.kill_ring.push(kill);
        // Emacs で kill するとリージョンが解除されるのと同じく、マークを外す
        self.pane_mut().clear_marks(crate::pane::Mark::Marked);
        self.message = Some(match op {
            Op::Move => format!("{label} を切り取りました（貼り付け先で C-y）"),
            Op::Copy => format!("{label} をコピー対象にしました（貼り付け先で C-y）"),
        });
    }

    /// `C-y`：kill ring の `index` 番目を、選択中のウィンドウのディレクトリへ貼り付ける
    fn yank(&mut self, index: usize) {
        let Some(kill) = self.kill_ring.get(index) else {
            self.fail("kill ring は空です");
            return;
        };
        let (op, paths, label) = (kill.op, kill.paths.clone(), kill.label());
        // 失敗しても M-y でさらに古い項目へ進めるようにしておく
        let failed = YankState {
            index,
            recorded: false,
        };

        if let Some(missing) = paths.iter().find(|p| fs::symlink_metadata(p).is_err()) {
            self.last_yank = Some(failed);
            self.fail(format!(
                "{} が見つかりません（移動済みか削除された可能性があります）",
                missing.display()
            ));
            return;
        }
        let dest = self.pane().cwd.clone();
        match fileops::plan(&paths, &dest) {
            Err(e) => {
                self.last_yank = Some(failed);
                self.fail(format!("{label} を貼り付けられません: {e}"));
            }
            Ok(plan) => match fileops::conflicts(&plan) {
                0 => self.do_yank(index, op, &plan),
                n => {
                    self.mode = Mode::Confirm {
                        prompt: format!(
                            "{n} 件が既にあります。上書きしますか？（既存のものはゴミ箱へ） (y or n) "
                        ),
                        action: Action::Yank { index, op, plan },
                    }
                }
            },
        }
    }

    fn do_yank(&mut self, index: usize, op: Op, plan: &Plan) {
        let out = fileops::execute(op, plan, &self.trash);
        let recorded = self
            .history
            .push(format!("{} 件の貼り付け（{}）", out.ok, op.verb()), out.steps.clone());
        self.last_yank = Some(YankState { index, recorded });
        self.reload_all();
        if let Some((_, dst)) = plan.first() {
            self.focus_if_here(dst);
        }
        let done = format!("貼り付けました（{}）", op.verb());
        self.finish(&out, &done);
        let pos = format!("[{}/{}] ", index + 1, self.kill_ring.len());
        self.message = self.message.take().map(|m| pos + &m);
    }

    /// `M-y`：直前の貼り付けを取り消し、kill ring の1つ古い項目を貼り付け直す
    fn yank_pop(&mut self, last: Option<YankState>) {
        let Some(state) = last else {
            self.fail("直前のコマンドが貼り付け（C-y）ではありません");
            return;
        };
        if state.recorded
            && let Err(e) = self.history.undo(&self.trash)
        {
            self.reload_all();
            self.fail(e);
            return;
        }
        self.yank((state.index + 1) % self.kill_ring.len());
    }

    /// 直近のファイル操作を元に戻す
    fn undo(&mut self) {
        match self.history.undo(&self.trash) {
            Ok(record) => {
                self.reload_all();
                if let Some(p) = record.steps.iter().find_map(|s| s.restored()) {
                    self.focus_if_here(p);
                }
                self.message = Some(format!("元に戻しました: {}", record.label));
            }
            Err(e) => {
                // 一部だけ戻った可能性もあるので、どちらにしても読み直す
                self.reload_all();
                self.fail(e);
            }
        }
    }

    /// `path` が今のディレクトリの直下にあれば、そこへカーソルを合わせる。
    /// （サブディレクトリへコピーしたときなどは動かさない）
    fn focus_if_here(&mut self, path: &Path) {
        if path.parent() == Some(self.pane().cwd.as_path()) {
            self.focus_toward(path);
        }
    }

    /// `path` が今のディレクトリの中にあれば、その入口（直下の項目）にカーソルを合わせる。
    /// 例：今 /a にいて /a/x/y を作ったら x に合わせる
    fn focus_toward(&mut self, path: &Path) {
        let Ok(rest) = path.strip_prefix(&self.pane().cwd) else {
            return;
        };
        if let Some(first) = rest.components().next() {
            let name = first.as_os_str().to_string_lossy().into_owned();
            self.pane_mut().select_name(&name);
        }
    }

    /// 選択中のウィンドウを分割する。新しいウィンドウには同じディレクトリを表示し、
    /// 選択は元のウィンドウに残す（Emacs と同じ）。
    fn split(&mut self, split: Split) {
        let cur = self.pane();
        let (cwd, cursor, view) = (cur.cwd.clone(), cur.cursor(), cur.view);
        // 表示設定は元のウィンドウから引き継ぐ
        match Pane::open(&cwd, view) {
            Ok(mut pane) => {
                pane.set_cursor(cursor);
                self.panes.push(pane);
                self.tree.split(self.active, self.panes.len() - 1, split);
            }
            Err(err) => self.fail(format!("{err:#}")),
        }
    }

    /// 選択中のウィンドウを閉じ、次のウィンドウを選択する
    fn delete_window(&mut self) {
        let order = self.tree.order();
        let pos = order.iter().position(|&i| i == self.active).unwrap_or(0);
        if !self.tree.remove(self.active) {
            self.fail("唯一のウィンドウは閉じられません");
            return;
        }
        self.panes.remove(self.active);
        let order = self.tree.order();
        self.active = order[pos.min(order.len() - 1)];
    }

    /// ゴミ箱へ移す（undo で戻せる）
    fn delete_paths(&mut self, paths: &[PathBuf]) {
        let out = fileops::trash_all(paths, &self.trash);
        self.history
            .push(format!("{} 件の削除", out.ok), out.steps.clone());
        self.reload_all();
        self.finish(&out, "ゴミ箱へ移しました");
    }

    /// ファイル操作の後は、別ウィンドウに同じ場所が出ていることもあるので全ペインを読み直す
    pub fn reload_all(&mut self) {
        for i in 0..self.panes.len() {
            let r = self.panes[i].reload();
            self.report(r);
        }
    }
}

/// ディレクトリを入力欄の初期値にする形（"~/foo/" のように末尾に / を付ける）
fn dir_input(dir: &Path) -> String {
    let s = minibuffer::abbreviate(dir);
    if s.ends_with('/') { s } else { s + "/" }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pane::Mark;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::crossterm::event::{KeyCode, KeyModifiers};

    /// テスト用の一時ディレクトリ（テストごとに別名）
    fn fixture(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("filer-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("sub/inner")).unwrap();
        fs::write(dir.join("a.txt"), "a").unwrap();
        fs::write(dir.join("b.txt"), "b").unwrap();
        std::os::unix::fs::symlink("a.txt", dir.join("link")).unwrap();
        // 隠しファイル（初期状態では表示されない）
        fs::write(dir.join(".hidden"), "h").unwrap();
        dir
    }

    fn press(app: &mut App, keys: &str) {
        for k in crate::keymap::parse_seq(keys).unwrap() {
            app.handle_key(KeyEvent::new(k.code, k.mods));
        }
    }

    /// ミニバッファに文字列を打ち込む
    fn type_text(app: &mut App, text: &str) {
        for c in text.chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
    }

    fn prompt_text(app: &App) -> String {
        match &app.mode {
            Mode::Prompt { edit, .. } => edit.text(),
            _ => panic!("ミニバッファで入力中ではありません"),
        }
    }

    fn screen(app: &mut App, width: u16, height: u16) -> String {
        let mut term = Terminal::new(TestBackend::new(width, height)).unwrap();
        term.draw(|f| crate::ui::draw(f, app)).unwrap();
        let buf = term.backend().buffer();
        (0..buf.area.height)
            .map(|y| {
                // 全角文字は2マスを使い、2マス目は空白として入っているので読み飛ばす
                let mut line = String::new();
                let mut x = 0;
                while x < buf.area.width {
                    let sym = buf[(x, y)].symbol();
                    line.push_str(sym);
                    x += unicode_width::UnicodeWidthStr::width(sym).max(1) as u16;
                }
                line.trim_end().to_string()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn names(pane: &Pane) -> Vec<&str> {
        pane.entries.iter().map(|e| e.name.as_str()).collect()
    }

    #[test]
    fn listing_and_marks() {
        let dir = fixture("marks");
        let mut app = App::new(&dir).unwrap();
        // 並び順：sub（ディレクトリ）, a.txt, b.txt, link
        assert_eq!(names(app.pane()), ["sub", "a.txt", "b.txt", "link"]);

        // C-n で次の行へ。m でマーク、d で削除フラグ（どちらも付けた後に次の行へ進む）
        press(&mut app, "C-n m d");
        let e = &app.pane().entries;
        assert_eq!((e[1].mark, e[2].mark), (Mark::Marked, Mark::Delete));
        assert_eq!(app.pane().cursor(), 3);

        // t は * だけを反転し、D はそのまま
        press(&mut app, "t");
        let e = &app.pane().entries;
        assert_eq!(
            [e[0].mark, e[1].mark, e[2].mark],
            [Mark::Marked, Mark::None, Mark::Delete]
        );

        let s = screen(&mut app, 70, 10);
        println!("{s}");
        assert!(s.contains("link -> a.txt"));
        assert!(s.contains("*2 D1"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn prefix_and_undefined_keys() {
        let dir = fixture("prefix");
        let mut app = App::new(&dir).unwrap();
        press(&mut app, "C-x");
        assert!(screen(&mut app, 70, 10).ends_with("C-x-"));
        press(&mut app, "z");
        assert_eq!(app.message.as_deref(), Some("C-x z is undefined"));
        press(&mut app, "C-x C-g");
        assert!(app.pending.is_empty());
        press(&mut app, "C-x C-c");
        assert!(app.should_quit);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn enter_and_leave_directory() {
        let dir = fixture("nav");
        let mut app = App::new(&dir).unwrap();
        press(&mut app, "RET");
        assert_eq!(app.pane().cwd, dir.canonicalize().unwrap().join("sub"));
        press(&mut app, "^");
        // 戻ったら、元いた sub にカーソルが合う
        assert_eq!(app.pane().current().unwrap().name, "sub");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn delete_flagged_with_confirmation() {
        let dir = fixture("del");
        let mut app = App::new(&dir).unwrap();
        // sub と link に D を付ける。link を消してもリンク先の a.txt は残る
        press(&mut app, "d n n d x");
        assert!(matches!(app.mode, Mode::Confirm { action: Action::Delete(ref p), .. } if p.len() == 2));
        // 無関係なキーでは確定しない
        press(&mut app, "z");
        assert!(matches!(app.mode, Mode::Confirm { .. }));
        press(&mut app, "y");
        assert_eq!(names(app.pane()), ["a.txt", "b.txt"]);
        assert!(dir.join("a.txt").exists());

        // n で取り消し
        press(&mut app, "d x n");
        assert_eq!(app.pane().entries.len(), 2);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn split_switch_and_close_windows() {
        let dir = fixture("win");
        let mut app = App::new(&dir).unwrap();

        // C-x 3 で左右に分割。選択は元のウィンドウ（0）に残る
        press(&mut app, "C-x 3");
        assert_eq!((app.panes.len(), app.active), (2, 0));

        // 右側に移って sub に入る。左側は元の場所のまま
        press(&mut app, "TAB RET");
        assert_eq!(app.active, 1);
        assert!(app.pane().cwd.ends_with("sub"));
        assert!(!app.panes[0].cwd.ends_with("sub"));

        // 右側をさらに上下に分割 → 3 枚。C-x o で 0 → 1 → 2 → 0 と巡る
        press(&mut app, "C-x 2");
        assert_eq!(app.tree.order(), [0, 1, 2]);
        press(&mut app, "C-x o");
        assert_eq!(app.active, 2);
        press(&mut app, "C-x o");
        assert_eq!(app.active, 0);

        let s = screen(&mut app, 100, 12);
        println!("{s}");
        assert_eq!(s.matches("-:---").count(), 3);

        // C-x 0 で左を閉じると、右側の 2 枚が残る
        press(&mut app, "C-x 0");
        assert_eq!(app.panes.len(), 2);
        assert!(app.panes.iter().all(|p| p.cwd.ends_with("sub")));

        // C-x 1 で選択中だけを残す
        press(&mut app, "C-x 1");
        assert_eq!((app.panes.len(), app.active), (1, 0));
        assert_eq!(app.tree, WinTree::Leaf(0));
        press(&mut app, "C-x 0");
        assert_eq!(app.message.as_deref(), Some("唯一のウィンドウは閉じられません"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn open_in_other_window() {
        let dir = fixture("other");
        let mut app = App::new(&dir).unwrap();
        // ウィンドウが1つなら分割してから、sub を右側で開いてそちらへ移る
        press(&mut app, "o");
        assert_eq!((app.panes.len(), app.active), (2, 1));
        assert!(app.pane().cwd.ends_with("sub"));
        assert!(!app.panes[0].cwd.ends_with("sub"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn deletion_refreshes_other_windows() {
        let dir = fixture("sync");
        let mut app = App::new(&dir).unwrap();
        // 両方のウィンドウに同じディレクトリを表示し、左で b.txt を削除
        press(&mut app, "C-x 3 n n d x y");
        assert_eq!(names(&app.panes[1]), ["sub", "a.txt", "link"]);

        // 右で sub に入ってから、左で sub 自体を削除 → 右は存在する親へ戻る
        press(&mut app, "TAB M-< RET TAB M-< d x y");
        assert_eq!(app.panes[1].cwd, dir.canonicalize().unwrap());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rename_in_place() {
        let dir = fixture("rename");
        let mut app = App::new(&dir).unwrap();
        // a.txt で R。初期値は今のディレクトリ（末尾 /）なので、名前を打つだけでリネーム
        press(&mut app, "n R");
        assert!(prompt_text(&app).ends_with('/'));
        type_text(&mut app, "renamed.txt");
        press(&mut app, "RET");
        assert_eq!(app.message.as_deref(), Some("1 件を移動しました"));
        assert!(dir.join("renamed.txt").exists() && !dir.join("a.txt").exists());
        // カーソルはリネーム後のファイルに合う
        assert_eq!(app.pane().current().unwrap().name, "renamed.txt");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn copy_marked_to_other_window_with_overwrite_confirmation() {
        let dir = fixture("copy");
        let mut app = App::new(&dir).unwrap();
        // 右ウィンドウで sub に入り、左に戻って a.txt と b.txt をマーク
        press(&mut app, "C-x 3 TAB RET TAB n m m");
        press(&mut app, "C");
        // 行き先の既定値は右ウィンドウのディレクトリ
        assert!(prompt_text(&app).ends_with("/sub/"));
        press(&mut app, "RET");
        assert_eq!(app.message.as_deref(), Some("2 件をコピーしました"));
        assert_eq!(names(&app.panes[1]), ["inner", "a.txt", "b.txt"]);

        // もう一度コピーすると上書きの確認が出る。n で取り消せる
        press(&mut app, "C RET");
        assert!(matches!(app.mode, Mode::Confirm { .. }));
        press(&mut app, "n");
        assert_eq!(app.message.as_deref(), Some("取り消しました"));
        // y なら上書き
        fs::write(dir.join("a.txt"), "new").unwrap();
        press(&mut app, "C RET y");
        assert_eq!(fs::read_to_string(dir.join("sub/a.txt")).unwrap(), "new");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn prompt_editing_completion_and_cancel() {
        let dir = fixture("prompt");
        let mut app = App::new(&dir).unwrap();
        // C-x C-f で入力欄を開き、全部消して "s" + TAB → "sub/" に補完 → 移動
        press(&mut app, "C-x C-f C-a C-k");
        type_text(&mut app, "s");
        press(&mut app, "TAB");
        assert_eq!(prompt_text(&app), "sub/");
        press(&mut app, "RET");
        assert!(app.pane().cwd.ends_with("sub"));

        // + でディレクトリ作成（途中のディレクトリもまとめて）
        press(&mut app, "+");
        type_text(&mut app, "x/y");
        press(&mut app, "RET");
        assert!(dir.join("sub/x/y").is_dir());
        assert_eq!(app.pane().current().unwrap().name, "x");

        // C-g で取り消すと何も起きない
        press(&mut app, "R");
        type_text(&mut app, "zzz");
        press(&mut app, "C-g");
        assert!(matches!(app.mode, Mode::Normal));
        assert!(!dir.join("sub/zzz").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn completion_candidates_are_drawn() {
        let dir = fixture("cands");
        let mut app = App::new(&dir).unwrap();
        press(&mut app, "C-x C-f");
        press(&mut app, "TAB");
        let s = screen(&mut app, 70, 12);
        println!("{s}");
        assert!(s.contains("補完候補"));
        assert!(s.contains("a.txt  b.txt  link  sub/"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn open_file_requests_editor() {
        let dir = fixture("edit");
        let mut app = App::new(&dir).unwrap();
        press(&mut app, "n RET");
        assert!(matches!(&app.external, Some(External::Edit(p)) if p.ends_with("a.txt")));

        // C-x C-f で存在しないファイルを指定すると、新規ファイルとして開く
        app.external = None;
        press(&mut app, "C-x C-f");
        type_text(&mut app, "sub/new.txt");
        press(&mut app, "RET");
        assert!(matches!(&app.external, Some(External::Edit(p)) if p.ends_with("sub/new.txt")));
        assert!(app.pane().cwd.ends_with("sub"));
        fs::remove_dir_all(dir).unwrap();
    }

    /// 本物のゴミ箱は絶対に使わない
    #[test]
    fn tests_never_use_real_trash() {
        let dir = fixture("realtrash");
        let mut app = App::new(&dir).unwrap();
        press(&mut app, "n d x y");
        let real = Trash::home();
        assert!(app.trash.files_dir() != real.files_dir());
        assert!(app.trash.files_dir().starts_with(std::env::temp_dir()));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn undo_delete_with_every_key() {
        let dir = fixture("undodel");
        let mut app = App::new(&dir).unwrap();
        // C-/ と同じ信号の C-_ / C-7、それに C-x u のどれでも undo できる
        for undo_key in ["C-/", "C-_", "C-7", "C-x u"] {
            press(&mut app, "M-< n d x y");
            assert!(!dir.join("a.txt").exists());
            press(&mut app, undo_key);
            assert_eq!(fs::read_to_string(dir.join("a.txt")).unwrap(), "a", "{undo_key}");
            // 戻したファイルにカーソルが合う
            assert_eq!(app.pane().current().unwrap().name, "a.txt");
        }
        press(&mut app, "C-/");
        assert_eq!(app.message.as_deref(), Some("これ以上元に戻せる操作はありません"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn undo_overwriting_copy_restores_original() {
        let dir = fixture("undoover");
        let mut app = App::new(&dir).unwrap();
        fs::write(dir.join("sub/a.txt"), "old").unwrap();
        // a.txt を sub へ上書きコピー
        press(&mut app, "n C C-e");
        type_text(&mut app, "sub");
        press(&mut app, "RET y");
        assert_eq!(fs::read_to_string(dir.join("sub/a.txt")).unwrap(), "a");
        // undo → コピーは消え、上書きされた "old" が戻る
        press(&mut app, "C-/");
        assert_eq!(fs::read_to_string(dir.join("sub/a.txt")).unwrap(), "old");
        assert!(app.message.as_deref().unwrap().starts_with("元に戻しました"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn undo_rename_and_mkdir_in_order() {
        let dir = fixture("undomv");
        let mut app = App::new(&dir).unwrap();
        press(&mut app, "n R");
        type_text(&mut app, "renamed.txt");
        press(&mut app, "RET +");
        type_text(&mut app, "x/y");
        press(&mut app, "RET");
        assert!(dir.join("x/y").is_dir() && dir.join("renamed.txt").exists());

        // 新しい操作から順に戻る：まず x/y（x ごと）、次にリネーム
        press(&mut app, "C-/");
        assert!(!dir.join("x").exists());
        press(&mut app, "C-/");
        assert!(dir.join("a.txt").exists() && !dir.join("renamed.txt").exists());
        assert_eq!(app.pane().current().unwrap().name, "a.txt");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn undo_refuses_when_changed_externally() {
        let dir = fixture("undoext");
        let mut app = App::new(&dir).unwrap();
        press(&mut app, "n R");
        type_text(&mut app, "renamed.txt");
        press(&mut app, "RET");
        // 外部でリネーム後のファイルを消す → undo は何もせず、履歴も残る
        fs::remove_file(dir.join("renamed.txt")).unwrap();
        press(&mut app, "C-/");
        assert!(app.message.as_deref().unwrap().contains("元に戻せません"));
        assert_eq!(app.history.len(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn kill_and_yank_moves_and_undo_restores() {
        let dir = fixture("kill");
        let mut app = App::new(&dir).unwrap();
        // a.txt と b.txt をマークして C-w。この時点ではまだ動かない
        press(&mut app, "n m m C-w");
        assert!(dir.join("a.txt").exists());
        assert_eq!(app.pane().count(Mark::Marked), 0); // マークは外れる
        assert_eq!(app.kill_ring.pending_cut().len(), 2);

        // sub に入って C-y → 移動
        press(&mut app, "M-< RET C-y");
        assert!(dir.join("sub/a.txt").exists() && !dir.join("a.txt").exists());
        assert_eq!(app.message.as_deref(), Some("[1/1] 2 件を貼り付けました（移動）"));
        // もう一度 C-y しても、移動元がないので何もしない
        press(&mut app, "C-y");
        assert!(app.message.as_deref().unwrap().contains("見つかりません"));

        // undo で元の場所へ
        press(&mut app, "C-/");
        assert!(dir.join("a.txt").exists() && !dir.join("sub/a.txt").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn yank_pop_replaces_with_older_kill() {
        let dir = fixture("yankpop");
        let mut app = App::new(&dir).unwrap();
        // 古い順に a.txt、b.txt を M-w（コピー対象）
        press(&mut app, "n M-w n M-w");
        press(&mut app, "M-< RET C-y");
        // 最新（b.txt）が貼り付けられる
        assert_eq!(names(app.pane()), ["inner", "b.txt"]);
        // M-y で b.txt の貼り付けを取り消し、1つ古い a.txt を貼り付ける
        press(&mut app, "M-y");
        assert_eq!(names(app.pane()), ["inner", "a.txt"]);
        assert!(app.message.as_deref().unwrap().starts_with("[2/2]"));
        // さらに M-y → 一周して b.txt に戻る
        press(&mut app, "M-y");
        assert_eq!(names(app.pane()), ["inner", "b.txt"]);
        // 元のファイルはコピーなのでそのまま
        assert!(dir.join("a.txt").exists() && dir.join("b.txt").exists());

        // 間に別のコマンドを挟むと M-y は使えない
        press(&mut app, "n M-y");
        assert_eq!(
            app.message.as_deref(),
            Some("直前のコマンドが貼り付け（C-y）ではありません")
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn yank_errors_and_conflicts() {
        let dir = fixture("yankerr");
        let mut app = App::new(&dir).unwrap();
        press(&mut app, "C-y");
        assert_eq!(app.message.as_deref(), Some("kill ring は空です"));

        // 同じディレクトリにコピーで貼り付けはできない
        press(&mut app, "n M-w C-y");
        assert!(app.message.as_deref().unwrap().contains("同じです"));

        // 同名のものがある場所へは確認してから上書き。上書き後も M-y は使える
        fs::write(dir.join("sub/a.txt"), "old").unwrap();
        press(&mut app, "M-< RET C-y");
        assert!(matches!(app.mode, Mode::Confirm { .. }));
        press(&mut app, "y");
        assert_eq!(fs::read_to_string(dir.join("sub/a.txt")).unwrap(), "a");
        press(&mut app, "C-/");
        assert_eq!(fs::read_to_string(dir.join("sub/a.txt")).unwrap(), "old");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn cut_entries_are_dimmed() {
        let dir = fixture("dim");
        let mut app = App::new(&dir).unwrap();
        press(&mut app, "n C-w");
        let mut term = Terminal::new(TestBackend::new(70, 10)).unwrap();
        term.draw(|f| crate::ui::draw(f, &mut app)).unwrap();
        let buf = term.backend().buffer();
        // 1 行目がパス、2 行目が sub、3 行目が a.txt
        let dim = |y| buf[(20, y)].modifier.contains(ratatui::style::Modifier::DIM);
        assert!(!dim(1));
        assert!(dim(2));
        assert!(!dim(3));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn toggle_hidden_files_keeps_cursor() {
        let dir = fixture("hidden");
        let mut app = App::new(&dir).unwrap();
        assert_eq!(names(app.pane()), ["sub", "a.txt", "b.txt", "link"]);
        assert!(screen(&mut app, 80, 10).contains("(Dired by name Omit)"));

        // b.txt をマークして（カーソルは次へ進むので p で戻す）. → 隠しファイルが出ても b.txt のまま
        press(&mut app, "n n m p .");
        assert_eq!(names(app.pane()), ["sub", ".hidden", "a.txt", "b.txt", "link"]);
        assert_eq!(app.pane().current().unwrap().name, "b.txt");
        assert_eq!(app.pane().count(Mark::Marked), 1); // マークも残る
        assert!(screen(&mut app, 80, 10).contains("(Dired by name)"));

        // C-x M-o でも切り替えられる
        press(&mut app, "C-x M-o");
        assert_eq!(app.pane().entries.len(), 4);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn toggle_details_shows_names_only() {
        let dir = fixture("details");
        let mut app = App::new(&dir).unwrap();
        assert!(screen(&mut app, 80, 10).contains("rw-r--r--"));
        press(&mut app, "(");
        let s = screen(&mut app, 80, 10);
        println!("{s}");
        assert!(!s.contains("rw-r--r--"));
        assert!(s.contains("  a.txt") && s.contains("link -> a.txt"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn sort_by_time_newest_first() {
        use std::time::{Duration, SystemTime};
        let dir = fixture("sort");
        let set_mtime = |name: &str, secs_ago: u64| {
            // ディレクトリは書き込みモードで開けないので、読み取りで開いて日時を変える
            let f = fs::File::open(dir.join(name)).unwrap();
            f.set_modified(SystemTime::now() - Duration::from_secs(secs_ago)).unwrap();
        };
        set_mtime("a.txt", 10);
        set_mtime("b.txt", 1000);
        set_mtime("sub", 100);
        // link はリンク自体の日時（作成直後）なので一番新しい
        let mut app = App::new(&dir).unwrap();
        press(&mut app, "s");
        // ディレクトリも混ぜて新しい順
        assert_eq!(names(app.pane()), ["link", "a.txt", "sub", "b.txt"]);
        assert!(screen(&mut app, 80, 10).contains("(Dired by date Omit)"));
        press(&mut app, "s");
        assert_eq!(names(app.pane()), ["sub", "a.txt", "b.txt", "link"]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn view_is_per_window_and_inherited_on_split() {
        let dir = fixture("viewwin");
        let mut app = App::new(&dir).unwrap();
        press(&mut app, ". C-x 3");
        // 分割したウィンドウは設定を引き継ぐ
        assert!(app.panes[1].view.show_hidden);
        // 右だけ詳細を隠す。左はそのまま
        press(&mut app, "TAB (");
        assert!(!app.panes[1].view.show_details);
        assert!(app.panes[0].view.show_details);
        // ディレクトリを移動しても設定は保たれる
        press(&mut app, "M-< RET");
        assert!(!app.pane().view.show_details && app.pane().view.show_hidden);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn narrow_window_drops_columns() {
        let dir = fixture("narrow");
        let mut app = App::new(&dir).unwrap();
        // 左を2回分割すると「狭い・狭い・広い」の3枚になる
        press(&mut app, "C-x 3 C-x 3");
        let s = screen(&mut app, 120, 10);
        println!("{s}");
        let row: Vec<&str> = s.lines().nth(1).unwrap().split('│').collect();
        // 狭いウィンドウでは日時とパーミッションが省かれ、広いウィンドウでは全部出る
        assert!(row[0].contains("sub") && !row[0].contains(':') && !row[0].contains("drwx"));
        assert!(row[2].contains("drwx") && row[2].contains(':'));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn macro_copies_every_file_until_the_end() {
        let dir = fixture("macro");
        let mut app = App::new(&dir).unwrap();
        // 右ウィンドウで sub を開いて左へ戻り、a.txt にカーソルを置く
        press(&mut app, "C-x 3 TAB M-< RET TAB n");
        // 記録：「右ウィンドウへコピーして次の行へ」。記録中も実際に実行される
        press(&mut app, "C-x (");
        assert!(screen(&mut app, 120, 10).contains("Def)"));
        press(&mut app, "C RET n C-x )");
        assert_eq!(app.last_macro.as_ref().unwrap().len(), 3); // C RET n
        assert!(!screen(&mut app, 120, 10).contains("Def)"));
        assert!(dir.join("sub/a.txt").exists());

        // C-u 0 C-x e：失敗するまで繰り返す。b.txt と link をコピーし、最後の行で止まる
        press(&mut app, "C-u 0 C-x e");
        assert_eq!(names(&app.panes[1]), ["inner", "a.txt", "b.txt", "link"]);
        let msg = app.message.clone().unwrap();
        assert!(msg.starts_with("マクロを 1 回実行しました") && msg.contains("最後の行です"), "{msg}");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn macro_repeat_count_and_e_to_repeat() {
        let dir = fixture("macrocount");
        let mut app = App::new(&dir).unwrap();
        // 「マークして次へ」を記録（m は自動で次の行へ進む）
        press(&mut app, "<f3> m <f4>");
        assert_eq!(app.pane().count(Mark::Marked), 1);
        press(&mut app, "U M-<");
        // C-u 2 C-x e → 2回、続けて e → さらに1回
        press(&mut app, "C-u 2 C-x e");
        assert_eq!(app.pane().count(Mark::Marked), 2);
        assert_eq!(app.message.as_deref(), Some("マクロを 2 回実行しました（e で再実行）"));
        press(&mut app, "e");
        assert_eq!(app.pane().count(Mark::Marked), 3);
        // F4 は記録中でなければ実行
        press(&mut app, "<f4>");
        assert_eq!(app.pane().count(Mark::Marked), 4);
        // 別のコマンドを挟むと e は通常の「開く」に戻る
        press(&mut app, "M-< e");
        assert!(app.pane().cwd.ends_with("sub"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn macro_stops_on_error_and_cancel() {
        let dir = fixture("macroerr");
        let mut app = App::new(&dir).unwrap();
        press(&mut app, "C-x e");
        assert_eq!(app.message.as_deref(), Some("マクロが記録されていません"));

        // 記録中の C-g は記録を中止する
        press(&mut app, "C-x ( n C-g");
        assert!(app.recording.is_none() && app.last_macro.is_none());
        assert_eq!(app.message.as_deref(), Some("マクロの記録を中止しました"));

        // 「2行下へ」のマクロを 5 回 → 4 行しかないので 1 回目の途中で止まる
        press(&mut app, "M-< C-x ( n n C-x ) M-<");
        press(&mut app, "C-u 5 C-x e");
        let msg = app.message.clone().unwrap();
        assert!(msg.contains("1 回実行したところで停止") && msg.contains("最後の行です"), "{msg}");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn prefix_argument_repeats_motion_and_marks() {
        let dir = fixture("cu");
        let mut app = App::new(&dir).unwrap();
        press(&mut app, "C-u 1");
        assert_eq!(app.pending_display().as_deref(), Some("C-u 1-"));
        press(&mut app, "0");
        assert_eq!(app.pending_display().as_deref(), Some("C-u 10-"));
        press(&mut app, "C-g");
        assert!(app.prefix_arg.is_none());

        press(&mut app, "C-u 2 n");
        assert_eq!(app.pane().cursor(), 2);
        // C-u だけなら 4 回。端に着いたらそこで止まる
        press(&mut app, "M-< C-u m");
        assert_eq!(app.pane().count(Mark::Marked), 4);
        // C-u C-u は 16。数字は C-u の後でだけ回数になる
        press(&mut app, "C-u C-u");
        assert_eq!(app.prefix_arg.as_ref().unwrap().value(), 16);
        fs::remove_dir_all(dir).unwrap();
    }

    /// サブディレクトリへコピーしても、カーソルはその場に残る
    #[test]
    fn cursor_stays_after_copy_into_subdir() {
        let dir = fixture("stay");
        let mut app = App::new(&dir).unwrap();
        press(&mut app, "n C C-e");
        type_text(&mut app, "sub");
        press(&mut app, "RET");
        assert!(dir.join("sub/a.txt").exists());
        assert_eq!(app.pane().current().unwrap().name, "a.txt");
        fs::remove_dir_all(dir).unwrap();
    }
}
