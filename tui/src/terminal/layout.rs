//! Arbre de division des terminaux d'un onglet. Une division peut avoir autant
//! d'enfants que l'on veut : diviser trois fois à droite donne trois colonnes égales.
//! Les séparateurs se déplacent à la souris (poids relatifs de chaque enfant).

use ratatui::layout::Rect;

use crate::terminal::pane::PaneId;

pub(crate) const UNIT: u32 = 1000;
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

    /// Ajoute `new` en colonne à droite de tout l'onglet, large de `new_cells` colonnes à côté
    /// des `left_cells` colonnes déjà occupées (place de la colonne d'aperçu qu'il remplace).
    pub fn attach_right(&mut self, new: PaneId, left_cells: u16, new_cells: u16) {
        let (left, right) = (left_cells.max(1) as u64, new_cells.max(1) as u64);
        match self {
            Node::Split { dir: Dir::Horizontal, children, weights } => {
                let sum: u64 = weights.iter().map(|w| *w as u64).sum::<u64>().max(1);
                let w = ((sum as u128 * right as u128) / left as u128).clamp(1, u32::MAX as u128) as u32;
                weights.push(w);
                children.push(Node::Leaf(new));
            }
            _ => {
                let old = std::mem::replace(self, Node::Leaf(new));
                let unit = 2 * UNIT as u64;
                let weights = vec![(unit * left / (left + right)).max(1) as u32, (unit * right / (left + right)).max(1) as u32];
                *self = Node::Split { dir: Dir::Horizontal, children: vec![old, Node::Leaf(new)], weights };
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

    /// Échange deux feuilles dans l'arbre sans modifier les poids ni la structure.
    pub fn swap(&mut self, a: PaneId, b: PaneId) -> bool {
        if a == b {
            return false;
        }
        let panes = self.panes();
        if !panes.contains(&a) || !panes.contains(&b) {
            return false;
        }
        self.swap_unchecked(a, b);
        true
    }

    fn swap_unchecked(&mut self, a: PaneId, b: PaneId) {
        match self {
            Node::Leaf(id) if *id == a => *id = b,
            Node::Leaf(id) if *id == b => *id = a,
            Node::Leaf(_) => {}
            Node::Split { children, .. } => {
                for c in children {
                    c.swap_unchecked(a, b);
                }
            }
        }
    }

    /// Chemin d'indices d'enfants depuis la racine jusqu'à la feuille `target`.
    fn find_path(&self, target: PaneId, out: &mut Vec<usize>) -> bool {
        match self {
            Node::Leaf(id) => *id == target,
            Node::Split { children, .. } => {
                for (i, child) in children.iter().enumerate() {
                    out.push(i);
                    if child.find_path(target, out) {
                        return true;
                    }
                    out.pop();
                }
                false
            }
        }
    }

    /// Nombre minimal de cellules nécessaires à ce sous-arbre le long de `dir`.
    fn min_extent(&self, dir: Dir) -> u16 {
        match self {
            Node::Leaf(_) => MIN_CELLS,
            Node::Split { dir: d, children, .. } if *d == dir => {
                let seps = (children.len() as u16).saturating_sub(1);
                children.iter().map(|c| c.min_extent(dir)).sum::<u16>().saturating_add(seps)
            }
            Node::Split { children, .. } => children.iter().map(|c| c.min_extent(dir)).max().unwrap_or(MIN_CELLS),
        }
    }

    /// Agrandit (`grow = true`) ou rétrécit (`grow = false`) le panneau `pane` de 10 %
    /// dans la division la plus proche orientée selon `dir`, sans descendre sous `MIN_CELLS`.
    /// Prend ou rend les poids aux frères proportionnellement.
    pub fn resize(&mut self, pane: PaneId, dir: Dir, grow: bool, area: Rect) -> bool {
        let mut leaf_path = Vec::new();
        if !self.find_path(pane, &mut leaf_path) {
            return false;
        }
        // Recherche de l'ancêtre Split le plus proche dans le sens `dir`.
        let mut target_split: Option<(Vec<usize>, usize)> = None;
        let mut node = &*self;
        for (depth, &child_idx) in leaf_path.iter().enumerate() {
            let Node::Split { dir: d, children, .. } = node else { break };
            if *d == dir {
                target_split = Some((leaf_path[..depth].to_vec(), child_idx));
            }
            node = &children[child_idx];
        }
        let Some((split_path, idx)) = target_split else {
            return false;
        };
        let Some(split_area) = self.area_at(&split_path, area) else {
            return false;
        };
        let total = match dir {
            Dir::Horizontal => split_area.width,
            Dir::Vertical => split_area.height,
        };
        let Some(Node::Split { children, weights, .. }) = self.node_at_mut(&split_path) else {
            return false;
        };
        let n = weights.len();
        if n < 2 || idx >= n {
            return false;
        }
        let usable = total.saturating_sub((n as u16).saturating_sub(1)) as u64;
        if usable == 0 {
            return false;
        }
        // Normalise des poids trop petits (ex. session éditée à la main) pour garder la précision.
        let raw_sum: u64 = weights.iter().map(|&w| w as u64).sum();
        if raw_sum == 0 {
            *weights = vec![UNIT; n];
        } else if raw_sum < (n as u64) * 100 {
            let scale = ((n as u64) * UNIT as u64 / raw_sum).max(1);
            for w in weights.iter_mut() {
                *w = ((*w as u64) * scale).max(1) as u32;
            }
        }
        let sum: u64 = weights.iter().map(|&w| w as u64).sum();
        let step = (sum / 10).max(1);

        // Poids minimal de chaque enfant pour garantir au moins `min_extent(dir)` cellules.
        let min_w: Vec<u64> = children
            .iter()
            .enumerate()
            .map(|(j, child)| {
                let min_cells = child.min_extent(dir) as u64;
                let needed = (min_cells * sum).div_ceil(usable);
                needed.min(weights[j] as u64)
            })
            .collect();

        let mut new_w: Vec<u64> = weights.iter().map(|&w| w as u64).collect();
        if grow {
            let total_slack: u64 = (0..n).filter(|&j| j != idx).map(|j| new_w[j].saturating_sub(min_w[j])).sum();
            let delta = step.min(total_slack);
            if delta == 0 {
                return false;
            }
            let mut remaining = delta;
            while remaining > 0 {
                let eligible_sum: u64 = (0..n).filter(|&j| j != idx && new_w[j] > min_w[j]).map(|j| new_w[j]).sum();
                if eligible_sum == 0 {
                    break;
                }
                let mut taken = 0u64;
                for j in 0..n {
                    if j == idx || new_w[j] <= min_w[j] {
                        continue;
                    }
                    let avail = new_w[j] - min_w[j];
                    let share = (remaining * new_w[j] / eligible_sum).min(avail);
                    new_w[j] -= share;
                    taken += share;
                }
                remaining -= taken;
                if taken == 0 {
                    for j in 0..n {
                        if remaining == 0 {
                            break;
                        }
                        if j != idx && new_w[j] > min_w[j] {
                            new_w[j] -= 1;
                            remaining -= 1;
                        }
                    }
                }
            }
            let gained = delta - remaining;
            if gained == 0 {
                return false;
            }
            new_w[idx] += gained;
        } else {
            let avail = new_w[idx].saturating_sub(min_w[idx]);
            let delta = step.min(avail);
            if delta == 0 {
                return false;
            }
            new_w[idx] -= delta;
            let sib_sum: u64 = (0..n).filter(|&j| j != idx).map(|j| new_w[j]).sum();
            let mut given = 0u64;
            if sib_sum > 0 {
                for j in 0..n {
                    if j == idx {
                        continue;
                    }
                    let share = delta * new_w[j] / sib_sum;
                    new_w[j] += share;
                    given += share;
                }
            }
            let mut rem = delta - given;
            for j in 0..n {
                if rem == 0 {
                    break;
                }
                if j != idx {
                    new_w[j] += 1;
                    rem -= 1;
                }
            }
        }
        for (dst, src) in weights.iter_mut().zip(new_w) {
            *dst = src as u32;
        }
        true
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
        let Some(Node::Split { dir, children, weights }) = self.node_at_mut(&sep.path) else { return };
        let (origin, total) = match dir {
            Dir::Horizontal => (area_of_split.x, area_of_split.width),
            Dir::Vertical => (area_of_split.y, area_of_split.height),
        };
        let ext = extents(total, weights);
        let i = sep.index;
        if i + 1 >= ext.len() || i + 1 >= children.len() {
            return;
        }
        let (start_a, len_a) = ext[i];
        let (_, len_b) = ext[i + 1];
        let combined = len_a + len_b;
        let min_a = children[i].min_extent(*dir);
        let min_b = children[i + 1].min_extent(*dir);
        let (lo, hi) = if combined >= min_a.saturating_add(min_b) {
            (min_a, combined - min_b)
        } else if combined >= MIN_CELLS * 2 {
            (MIN_CELLS, combined - MIN_CELLS)
        } else {
            return;
        };
        let wanted = pos.saturating_sub(origin + start_a).clamp(lo, hi);
        let pair = weights[i] as u64 + weights[i + 1] as u64;
        if pair < 2 {
            return;
        }
        let wa = (pair * wanted as u64 / combined as u64).clamp(1, pair - 1);
        let wb = pair - wa;
        weights[i] = wa.min(u32::MAX as u64) as u32;
        weights[i + 1] = wb.min(u32::MAX as u64) as u32;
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
    fn attach_right_takes_the_given_width() {
        // Un seul terminal : 60 colonnes à gauche, 39 pour le nouveau (+ 1 de séparateur).
        let mut root = Node::Leaf(1);
        root.attach_right(2, 60, 39);
        let mut panes = Vec::new();
        root.layout(Rect::new(0, 0, 100, 10), &mut panes, &mut Vec::new());
        assert_eq!(panes.iter().map(|(id, r)| (*id, r.width)).collect::<Vec<_>>(), vec![(1, 60), (2, 39)]);
        // Déjà deux colonnes : le nouveau devient la troisième, à droite.
        let mut root = Node::Leaf(1);
        root.split(1, 2, Dir::Horizontal);
        root.attach_right(3, 61, 38);
        let mut panes = Vec::new();
        root.layout(Rect::new(0, 0, 100, 10), &mut panes, &mut Vec::new());
        assert_eq!(panes.iter().map(|(id, _)| *id).collect::<Vec<_>>(), vec![1, 2, 3]);
        assert!((37..=39).contains(&panes[2].1.width), "largeur {}", panes[2].1.width);
        // Division verticale : elle passe à gauche, le nouveau à droite sur toute la hauteur.
        let mut root = Node::Leaf(1);
        root.split(1, 2, Dir::Vertical);
        root.attach_right(3, 50, 49);
        let mut panes = Vec::new();
        root.layout(Rect::new(0, 0, 100, 10), &mut panes, &mut Vec::new());
        assert_eq!(panes[2], (3, Rect::new(51, 0, 49, 10)));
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

    #[test]
    fn swap_exchanges_leaves_preserving_weights() {
        let mut root = Node::Split {
            dir: Dir::Horizontal,
            weights: vec![1300, 700],
            children: vec![
                Node::Leaf(1),
                Node::Split {
                    dir: Dir::Vertical,
                    weights: vec![400, 600],
                    children: vec![Node::Leaf(2), Node::Leaf(3)],
                },
            ],
        };
        assert!(root.swap(1, 3));
        assert_eq!(root.panes(), vec![3, 2, 1]);
        match &root {
            Node::Split { weights, children, .. } => {
                assert_eq!(weights, &vec![1300, 700]);
                match &children[1] {
                    Node::Split { weights: inner_w, .. } => assert_eq!(inner_w, &vec![400, 600]),
                    _ => panic!("division verticale attendue"),
                }
            }
            _ => panic!("division horizontale attendue"),
        }
        assert!(!root.swap(1, 1));
        assert!(!root.swap(1, 99));
    }

    #[test]
    fn resize_grows_shrinks_clamps_to_min_and_ignores_missing_dir() {
        let area = Rect::new(0, 0, 101, 41);
        let mut root = Node::Leaf(1);
        root.split(1, 2, Dir::Horizontal);

        // Pas de division verticale : rien ne change.
        assert!(!root.resize(1, Dir::Vertical, true, area));

        // Agrandir de 10 % (50 → 60) puis rétrécir (60 → 50).
        assert!(root.resize(1, Dir::Horizontal, true, area));
        let mut panes = Vec::new();
        root.layout(area, &mut panes, &mut Vec::new());
        assert_eq!(panes[0].1.width, 60);
        assert_eq!(panes[1].1.width, 40);

        assert!(root.resize(1, Dir::Horizontal, false, area));
        panes.clear();
        root.layout(area, &mut panes, &mut Vec::new());
        assert_eq!(panes[0].1.width, 50);
        assert_eq!(panes[1].1.width, 50);

        // Agrandir jusqu'à buter sur MIN_CELLS pour le frère.
        for _ in 0..20 {
            root.resize(1, Dir::Horizontal, true, area);
        }
        assert!(!root.resize(1, Dir::Horizontal, true, area));
        panes.clear();
        root.layout(area, &mut panes, &mut Vec::new());
        assert_eq!(panes[1].1.width, MIN_CELLS);
        assert_eq!(panes[0].1.width, 100 - MIN_CELLS);

        // Rétrécir jusqu'à buter sur MIN_CELLS pour le panneau actif.
        for _ in 0..20 {
            root.resize(1, Dir::Horizontal, false, area);
        }
        assert!(!root.resize(1, Dir::Horizontal, false, area));
        panes.clear();
        root.layout(area, &mut panes, &mut Vec::new());
        assert_eq!(panes[0].1.width, MIN_CELLS);
        assert_eq!(panes[1].1.width, 100 - MIN_CELLS);
    }

    #[test]
    fn resize_three_panes_redistributes_proportionally_and_nested_uses_nearest_dir() {
        let area = Rect::new(0, 0, 92, 41);
        let mut root = Node::Leaf(1);
        root.split(1, 2, Dir::Horizontal);
        root.split(2, 3, Dir::Horizontal);

        // Agrandir le panneau 1 de 10 % prend également aux deux frères (150 chacun).
        assert!(root.resize(1, Dir::Horizontal, true, area));
        if let Node::Split { weights, .. } = &root {
            assert_eq!(weights, &vec![1300, 850, 850]);
        } else {
            panic!("division attendue");
        }

        // Division verticale imbriquée dans le panneau 2 : ↑/↓ agit sur la division verticale,
        // ←/→ agit sur la division horizontale parente.
        root.split(2, 4, Dir::Vertical);
        assert!(root.resize(2, Dir::Vertical, true, area));
        let mut panes = Vec::new();
        root.layout(area, &mut panes, &mut Vec::new());
        let h2 = panes.iter().find(|(id, _)| *id == 2).unwrap().1.height;
        let h4 = panes.iter().find(|(id, _)| *id == 4).unwrap().1.height;
        assert!(h2 > h4);

        let w2_before = panes.iter().find(|(id, _)| *id == 2).unwrap().1.width;
        assert!(root.resize(2, Dir::Horizontal, true, area));
        panes.clear();
        root.layout(area, &mut panes, &mut Vec::new());
        let w2_after = panes.iter().find(|(id, _)| *id == 2).unwrap().1.width;
        assert!(w2_after > w2_before);
    }

    #[test]
    fn drag_separator_handles_large_weights_and_nested_min_extent() {
        let area = Rect::new(0, 0, 81, 20);
        // Grands poids u32 : pas de débordement ni de poids nul.
        let mut big = Node::Split {
            dir: Dir::Horizontal,
            children: vec![Node::Leaf(1), Node::Leaf(2)],
            weights: vec![u32::MAX - 10, u32::MAX - 20],
        };
        let mut seps = Vec::new();
        big.layout(area, &mut Vec::new(), &mut seps);
        big.drag_separator(&seps[0], area, 5);
        if let Node::Split { weights, .. } = &big {
            assert!(weights[0] > 0 && weights[1] > 0);
        } else {
            panic!("division attendue");
        }

        // Sous-arbre horizontal imbriqué : drag ne l'écrase pas sous son min_extent.
        let mut nested = Node::Split {
            dir: Dir::Horizontal,
            children: vec![
                Node::Split {
                    dir: Dir::Horizontal,
                    children: vec![Node::Leaf(1), Node::Leaf(2), Node::Leaf(3)],
                    weights: vec![UNIT, UNIT, UNIT],
                },
                Node::Leaf(4),
            ],
            weights: vec![UNIT, UNIT],
        };
        seps.clear();
        nested.layout(area, &mut Vec::new(), &mut seps);
        let root_sep = seps.iter().find(|s| s.path.is_empty()).unwrap().clone();
        nested.drag_separator(&root_sep, area, 1);
        let mut panes = Vec::new();
        nested.layout(area, &mut panes, &mut Vec::new());
        let left_total: u16 = panes.iter().filter(|(id, _)| *id <= 3).map(|(_, r)| r.width).sum::<u16>() + 2;
        assert!(left_total >= 3 * MIN_CELLS + 2, "sous-arbre écrasé : {left_total}");
    }
}
