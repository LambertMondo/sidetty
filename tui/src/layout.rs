//! Arbre de division des terminaux d'un onglet. Une division peut avoir autant
//! d'enfants que l'on veut : diviser trois fois à droite donne trois colonnes égales.
//! Les séparateurs se déplacent à la souris (poids relatifs de chaque enfant).

use ratatui::layout::Rect;

use crate::pane::PaneId;

const UNIT: u32 = 1000;
const MIN_CELLS: u16 = 4;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Dir {
    /// Côte à côte (séparateur vertical).
    Horizontal,
    /// L'un sous l'autre (séparateur horizontal).
    Vertical,
}

#[derive(Clone, Debug)]
pub enum Node {
    Leaf(PaneId),
    Split { dir: Dir, children: Vec<Node>, weights: Vec<u32> },
}

/// Un séparateur dessiné, avec de quoi retrouver la division qu'il règle.
#[derive(Clone, Debug)]
pub struct Sep {
    pub rect: Rect,
    pub dir: Dir,
    pub path: Vec<usize>,
    pub index: usize,
}

/// Début et longueur de chaque enfant le long de la division.
fn extents(total: u16, weights: &[u32]) -> Vec<(u16, u16)> {
    let n = weights.len() as u16;
    let usable = total.saturating_sub(n.saturating_sub(1)) as u64;
    let sum: u64 = weights.iter().map(|w| *w as u64).sum::<u64>().max(1);
    let mut acc = 0u64;
    let mut out = Vec::with_capacity(weights.len());
    for (i, w) in weights.iter().enumerate() {
        let start = (usable * acc / sum) as u16;
        acc += *w as u64;
        let end = (usable * acc / sum) as u16;
        out.push((start + i as u16, end - start));
    }
    out
}

impl Node {
    pub fn panes(&self) -> Vec<PaneId> {
        match self {
            Node::Leaf(id) => vec![*id],
            Node::Split { children, .. } => children.iter().flat_map(|c| c.panes()).collect(),
        }
    }

    /// Ajoute `new` à côté de `target`. Si le parent est déjà divisé dans le même
    /// sens, le nouveau terminal devient un frère et toutes les parts redeviennent égales.
    pub fn split(&mut self, target: PaneId, new: PaneId, dir: Dir) -> bool {
        match self {
            Node::Leaf(id) if *id == target => {
                *self = Node::Split { dir, children: vec![Node::Leaf(target), Node::Leaf(new)], weights: vec![UNIT, UNIT] };
                true
            }
            Node::Leaf(_) => false,
            Node::Split { dir: d, children, weights } => {
                if *d == dir {
                    if let Some(i) = children.iter().position(|c| matches!(c, Node::Leaf(id) if *id == target)) {
                        children.insert(i + 1, Node::Leaf(new));
                        *weights = vec![UNIT; children.len()];
                        return true;
                    }
                }
                children.iter_mut().any(|c| c.split(target, new, dir))
            }
        }
    }

    /// Retire un terminal ; renvoie false si l'arbre devient vide.
    pub fn remove(&mut self, target: PaneId) -> bool {
        match self {
            Node::Leaf(id) => *id != target,
            Node::Split { children, weights, .. } => {
                let mut i = 0;
                while i < children.len() {
                    if children[i].remove(target) {
                        i += 1;
                    } else {
                        children.remove(i);
                        weights.remove(i);
                    }
                }
                match children.len() {
                    0 => false,
                    1 => {
                        *self = children.pop().unwrap();
                        true
                    }
                    _ => true,
                }
            }
        }
    }

    /// Remet toutes les parts à égalité.
    pub fn equalize(&mut self) {
        if let Node::Split { children, weights, .. } = self {
            *weights = vec![UNIT; children.len()];
            children.iter_mut().for_each(Node::equalize);
        }
    }

    fn node_at_mut(&mut self, path: &[usize]) -> Option<&mut Node> {
        match path.split_first() {
            None => Some(self),
            Some((first, rest)) => match self {
                Node::Split { children, .. } => children.get_mut(*first)?.node_at_mut(rest),
                Node::Leaf(_) => None,
            },
        }
    }

    /// Rectangles des terminaux et des séparateurs (1 cellule entre deux enfants).
    pub fn layout(&self, area: Rect, panes: &mut Vec<(PaneId, Rect)>, seps: &mut Vec<Sep>) {
        self.layout_at(area, &mut Vec::new(), panes, seps);
    }

    fn layout_at(&self, area: Rect, path: &mut Vec<usize>, panes: &mut Vec<(PaneId, Rect)>, seps: &mut Vec<Sep>) {
        match self {
            Node::Leaf(id) => panes.push((*id, area)),
            Node::Split { dir, children, weights } => {
                let total = match dir {
                    Dir::Horizontal => area.width,
                    Dir::Vertical => area.height,
                };
                let ext = extents(total, weights);
                for (i, (child, (start, len))) in children.iter().zip(ext).enumerate() {
                    let rect = match dir {
                        Dir::Horizontal => Rect::new(area.x + start, area.y, len, area.height),
                        Dir::Vertical => Rect::new(area.x, area.y + start, area.width, len),
                    };
                    path.push(i);
                    child.layout_at(rect, path, panes, seps);
                    path.pop();
                    if i + 1 < children.len() {
                        let sep = match dir {
                            Dir::Horizontal => Rect::new(area.x + start + len, area.y, 1, area.height),
                            Dir::Vertical => Rect::new(area.x, area.y + start + len, area.width, 1),
                        };
                        seps.push(Sep { rect: sep, dir: *dir, path: path.clone(), index: i });
                    }
                }
            }
        }
    }

    /// Déplace le séparateur `sep` à la position absolue `pos` (colonne ou ligne),
    /// sachant que la division occupe `area`.
    pub fn drag_separator(&mut self, sep: &Sep, area_of_split: Rect, pos: u16) {
        let Some(Node::Split { dir, weights, .. }) = self.node_at_mut(&sep.path) else { return };
        let (origin, total) = match dir {
            Dir::Horizontal => (area_of_split.x, area_of_split.width),
            Dir::Vertical => (area_of_split.y, area_of_split.height),
        };
        let ext = extents(total, weights);
        let i = sep.index;
        if i + 1 >= ext.len() {
            return;
        }
        let (start_a, len_a) = ext[i];
        let (_, len_b) = ext[i + 1];
        let combined = len_a + len_b;
        if combined < MIN_CELLS * 2 {
            return;
        }
        let wanted = pos.saturating_sub(origin + start_a).clamp(MIN_CELLS, combined - MIN_CELLS);
        let pair = weights[i] + weights[i + 1];
        weights[i] = (pair as u64 * wanted as u64 / combined as u64) as u32;
        weights[i + 1] = pair - weights[i];
    }

    /// Zone occupée par la division au chemin `path`, si `area` est la zone de la racine.
    pub fn area_at(&self, path: &[usize], area: Rect) -> Option<Rect> {
        match path.split_first() {
            None => Some(area),
            Some((first, rest)) => match self {
                Node::Split { dir, children, weights } => {
                    let total = match dir {
                        Dir::Horizontal => area.width,
                        Dir::Vertical => area.height,
                    };
                    let (start, len) = *extents(total, weights).get(*first)?;
                    let rect = match dir {
                        Dir::Horizontal => Rect::new(area.x + start, area.y, len, area.height),
                        Dir::Vertical => Rect::new(area.x, area.y + start, area.width, len),
                    };
                    children.get(*first)?.area_at(rest, rect)
                }
                Node::Leaf(_) => None,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_equal_columns() {
        let mut root = Node::Leaf(1);
        root.split(1, 2, Dir::Horizontal);
        root.split(2, 3, Dir::Horizontal);
        let mut panes = Vec::new();
        let mut seps = Vec::new();
        root.layout(Rect::new(0, 0, 92, 10), &mut panes, &mut seps);
        let widths: Vec<u16> = panes.iter().map(|(_, r)| r.width).collect();
        assert_eq!(widths, vec![30, 30, 30]);
        assert_eq!(seps.len(), 2);
    }

    #[test]
    fn drag_moves_separator() {
        let mut root = Node::Leaf(1);
        root.split(1, 2, Dir::Horizontal);
        let area = Rect::new(0, 0, 101, 10);
        let mut panes = Vec::new();
        let mut seps = Vec::new();
        root.layout(area, &mut panes, &mut seps);
        root.drag_separator(&seps[0], area, 30);
        let mut panes = Vec::new();
        root.layout(area, &mut panes, &mut Vec::new());
        assert_eq!(panes[0].1.width, 30);
        assert_eq!(panes[1].1.width, 70);
    }
}
