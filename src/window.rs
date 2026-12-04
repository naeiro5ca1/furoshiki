//! ウィンドウの配置（Emacs と同じく二分木で表す）。
//!
//! 葉がペインの番号、節が「上下に分割」か「左右に分割」。
//! 例：C-x 3 してから右側で C-x 2 すると
//!
//! ```text
//! Split(Right)
//! ├── Leaf(0)          ┌───┬───┐
//! └── Split(Below)     │   │ 1 │
//!     ├── Leaf(1)      │ 0 ├───┤
//!     └── Leaf(2)      │   │ 2 │
//!                      └───┴───┘
//! ```

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Split {
    /// 上下に分割（C-x 2）
    Below,
    /// 左右に分割（C-x 3）
    Right,
}

#[derive(Debug, PartialEq, Eq)]
pub enum WinTree {
    Leaf(usize),
    Node {
        split: Split,
        first: Box<WinTree>,
        second: Box<WinTree>,
    },
}

impl WinTree {
    /// 左上から順に並べたペイン番号（C-x o で巡る順番）
    pub fn order(&self) -> Vec<usize> {
        let mut out = Vec::new();
        self.collect(&mut out);
        out
    }

    fn collect(&self, out: &mut Vec<usize>) {
        match self {
            WinTree::Leaf(i) => out.push(*i),
            WinTree::Node { first, second, .. } => {
                first.collect(out);
                second.collect(out);
            }
        }
    }

    /// `target` の葉を分割し、後ろ側に `new` を置く
    pub fn split(&mut self, target: usize, new: usize, split: Split) -> bool {
        match self {
            WinTree::Leaf(i) if *i == target => {
                *self = WinTree::Node {
                    split,
                    first: Box::new(WinTree::Leaf(target)),
                    second: Box::new(WinTree::Leaf(new)),
                };
                true
            }
            WinTree::Leaf(_) => false,
            WinTree::Node { first, second, .. } => {
                first.split(target, new, split) || second.split(target, new, split)
            }
        }
    }

    /// `target` の葉を取り除き、空いた場所は兄弟が引き継ぐ。
    /// 取り除いた後、番号が `target` より大きいペインは1つ詰める
    /// （ペインは Vec で持っているので、番号がずれるのに合わせる）。
    /// 最後の1枚は取り除けない（false を返す）。
    pub fn remove(&mut self, target: usize) -> bool {
        if *self == WinTree::Leaf(target) {
            return false;
        }
        let removed = self.remove_inner(target);
        if removed {
            self.renumber(target);
        }
        removed
    }

    fn remove_inner(&mut self, target: usize) -> bool {
        let WinTree::Node { first, second, .. } = self else {
            return false;
        };
        let survivor = if **first == WinTree::Leaf(target) {
            std::mem::replace(second.as_mut(), WinTree::Leaf(0))
        } else if **second == WinTree::Leaf(target) {
            std::mem::replace(first.as_mut(), WinTree::Leaf(0))
        } else {
            return first.remove_inner(target) || second.remove_inner(target);
        };
        *self = survivor;
        true
    }

    fn renumber(&mut self, removed: usize) {
        match self {
            WinTree::Leaf(i) if *i > removed => *i -= 1,
            WinTree::Leaf(_) => {}
            WinTree::Node { first, second, .. } => {
                first.renumber(removed);
                second.renumber(removed);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_and_remove() {
        let mut t = WinTree::Leaf(0);
        assert!(t.split(0, 1, Split::Right));
        assert!(t.split(1, 2, Split::Below));
        assert_eq!(t.order(), [0, 1, 2]);

        // 左の 0 を消すと、右側の上下分割が画面全体を引き継ぎ、番号が詰まる
        assert!(t.remove(0));
        assert_eq!(t.order(), [0, 1]);
        assert!(matches!(t, WinTree::Node { split: Split::Below, .. }));

        assert!(t.remove(1));
        assert_eq!(t, WinTree::Leaf(0));
        // 最後の1枚は消せない
        assert!(!t.remove(0));
    }
}
