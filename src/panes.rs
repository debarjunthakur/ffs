use crate::gpu::Rect;

/// How the panes of a tab share its space. They go by the id of their session.
#[derive(Debug, Clone, PartialEq)]
pub enum Tree {
    Pane(u64),
    Cut { down: bool, part: f32, sides: Box<[Tree; 2]> },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bar {
    pub down: bool,
    /// What the bar divides.
    pub area: Rect,
    pub line: Rect,
}

pub fn cut([x, y, w, h]: Rect, down: bool, part: f32) -> (Rect, Rect, Bar) {
    let (a, b, line) = if down {
        let top = (h * part).round();
        ([x, y, w, top], [x, y + top, w, h - top], [x, y + top - 1.0, w, 1.0])
    } else {
        let left = (w * part).round();
        ([x, y, left, h], [x + left, y, w - left, h], [x + left - 1.0, y, 1.0, h])
    };
    (a, b, Bar { down, area: [x, y, w, h], line })
}

impl Tree {
    pub fn split(&mut self, at: u64, new: u64, down: bool) {
        match self {
            Tree::Pane(id) if *id == at => {
                *self = Tree::Cut { down, part: 0.5, sides: Box::new([Tree::Pane(at), Tree::Pane(new)]) };
            }
            Tree::Pane(_) => {}
            Tree::Cut { sides, .. } => sides.iter_mut().for_each(|side| side.split(at, new, down)),
        }
    }

    pub fn without(self, gone: u64) -> Option<Tree> {
        match self {
            Tree::Pane(id) => (id != gone).then_some(self),
            Tree::Cut { down, part, sides } => {
                let [a, b] = *sides;
                match (a.without(gone), b.without(gone)) {
                    (Some(a), Some(b)) => Some(Tree::Cut { down, part, sides: Box::new([a, b]) }),
                    (a, b) => a.or(b),
                }
            }
        }
    }

    pub fn place(&self, area: Rect, panes: &mut Vec<(u64, Rect)>, bars: &mut Vec<Bar>) {
        match self {
            Tree::Pane(id) => panes.push((*id, area)),
            Tree::Cut { down, part, sides } => {
                let (a, b, bar) = cut(area, *down, *part);
                bars.push(bar);
                sides[0].place(a, panes, bars);
                sides[1].place(b, panes, bars);
            }
        }
    }

    /// Moves a bar, counted like `place` lists them. Returns how many are still to go.
    pub fn drag(&mut self, i: usize, to: f32) -> Option<usize> {
        let Tree::Cut { part, sides, .. } = self else { return Some(i) };
        if i == 0 {
            *part = to;
            return None;
        }
        let i = sides[0].drag(i - 1, to)?;
        sides[1].drag(i, to)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn places(tree: &Tree) -> (Vec<(u64, Rect)>, Vec<Bar>) {
        let (mut panes, mut bars) = Default::default();
        tree.place([0.0, 0.0, 100.0, 80.0], &mut panes, &mut bars);
        (panes, bars)
    }

    #[test]
    fn panes_split_close_and_resize() {
        let mut tree = Tree::Pane(1);
        tree.split(1, 2, false);
        tree.split(2, 3, true);
        tree.split(1, 4, true);
        let (panes, bars) = places(&tree);
        let want = [
            (1, [0.0, 0.0, 50.0, 40.0]),
            (4, [0.0, 40.0, 50.0, 40.0]),
            (2, [50.0, 0.0, 50.0, 40.0]),
            (3, [50.0, 40.0, 50.0, 40.0]),
        ];
        assert_eq!(panes, want);
        assert_eq!(bars.iter().map(|b| b.down).collect::<Vec<_>>(), [false, true, true]);

        assert_eq!(tree.drag(2, 0.25), None);
        assert_eq!(places(&tree).0[3], (3, [50.0, 20.0, 50.0, 60.0]));
        assert_eq!(tree.drag(3, 0.9), Some(0));

        let tree = tree.without(2).unwrap().without(1).unwrap();
        assert_eq!(places(&tree).0, [(4, [0.0, 0.0, 50.0, 80.0]), (3, [50.0, 0.0, 50.0, 80.0])]);
        assert_eq!(tree.without(4).unwrap().without(3), None);
    }
}
