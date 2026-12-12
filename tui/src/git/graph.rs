//! Graphe des commits en caractères (│ ╭ ╮ ╯ ╰ ─ ●), une ligne par commit.

use crate::git::Commit;

const TOP: u8 = 0;
const MID: u8 = 1;
const BOTTOM: u8 = 2;

const UP: u8 = 1;
const DOWN: u8 = 2;
const LEFT: u8 = 4;
const RIGHT: u8 = 8;

pub const MAX_LANES: usize = 8;

#[derive(Clone, Copy, Default)]
pub struct GraphCell {
    pub ch: char,
    pub color: usize,
}

pub struct GraphRow {
    pub commit: Commit,
    pub cells: Vec<GraphCell>, // 2 cellules par couloir
    pub node_col: usize,
}

/// Calcule les couloirs (même algorithme que la version graphique), puis les
/// traduit en caractères de dessin de boîte.
pub fn build(commits: Vec<Commit>) -> (Vec<GraphRow>, usize) {
    let mut lanes: Vec<Option<(String, usize)>> = Vec::new();
    let mut next_color = 0usize;
    let mut rows = Vec::with_capacity(commits.len());
    let mut max_width = 1;

    fn free_slot(lanes: &mut Vec<Option<(String, usize)>>) -> usize {
        if let Some(i) = lanes.iter().position(|l| l.is_none()) {
            return i;
        }
        lanes.push(None);
        lanes.len() - 1
    }

    for commit in commits {
        let found = lanes.iter().position(|l| l.as_ref().is_some_and(|(s, _)| *s == commit.sha));
        let starts_here = found.is_none();
        let col = match found {
            Some(c) => c,
            None => {
                let c = free_slot(&mut lanes);
                lanes[c] = Some((commit.sha.clone(), next_color));
                next_color += 1;
                c
            }
        };
        let color = lanes[col].as_ref().map(|l| l.1).unwrap_or(0);
        let before = lanes.clone();
        // (colonne départ, y départ, colonne arrivée, y arrivée, couleur)
        let mut segments: Vec<(usize, u8, usize, u8, usize)> = Vec::new();

        for (j, lane) in before.iter().enumerate() {
            let Some((sha, lane_color)) = lane else { continue };
            if *sha == commit.sha {
                if j != col {
                    segments.push((j, TOP, col, MID, *lane_color));
                    lanes[j] = None;
                } else if !starts_here {
                    segments.push((j, TOP, col, MID, color));
                }
            } else {
                segments.push((j, TOP, j, BOTTOM, *lane_color));
            }
        }

        if let Some(first) = commit.parents.first() {
            lanes[col] = Some((first.clone(), color));
            segments.push((col, MID, col, BOTTOM, color));
            for parent in commit.parents.iter().skip(1) {
                let k = match lanes.iter().position(|l| l.as_ref().is_some_and(|(s, _)| s == parent)) {
                    Some(k) => k,
                    None => {
                        let k = free_slot(&mut lanes);
                        lanes[k] = Some((parent.clone(), next_color));
                        next_color += 1;
                        k
                    }
                };
                let c = lanes[k].as_ref().map(|l| l.1).unwrap_or(0);
                segments.push((col, MID, k, BOTTOM, c));
            }
        } else {
            lanes[col] = None;
        }
        while lanes.last().is_some_and(|l| l.is_none()) {
            lanes.pop();
        }
        let width = before.len().max(lanes.len()).max(col + 1);
        max_width = max_width.max(width);

        // Traduction en directions par cellule (2 cellules par couloir).
        let ncells = width * 2;
        let mut dirs = vec![0u8; ncells];
        let mut colors = vec![0usize; ncells];
        let x = |c: usize| c * 2;
        for (c1, y1, c2, y2, seg_color) in segments {
            if c1 == c2 {
                let d = match (y1, y2) {
                    (TOP, BOTTOM) => UP | DOWN,
                    (TOP, MID) => UP,
                    _ => DOWN,
                };
                dirs[x(c1)] |= d;
                colors[x(c1)] = seg_color;
                continue;
            }
            // Le couloir « extérieur » est celui qui n'est pas le nœud.
            let (outer, vertical) = if y1 == TOP { (c1, UP) } else { (c2, DOWN) };
            let node = if y1 == TOP { c2 } else { c1 };
            let toward = if node < outer { LEFT } else { RIGHT };
            dirs[x(outer)] |= vertical | toward;
            colors[x(outer)] = seg_color;
            let (a, b) = (x(node.min(outer)), x(node.max(outer)));
            for (cell, cell_color) in dirs.iter_mut().zip(colors.iter_mut()).take(b).skip(a + 1) {
                *cell |= LEFT | RIGHT;
                *cell_color = seg_color;
            }
            if node < outer {
                dirs[x(node)] |= RIGHT;
            } else {
                dirs[x(node)] |= LEFT;
            }
        }
        let mut cells: Vec<GraphCell> = dirs
            .iter()
            .zip(&colors)
            .map(|(d, c)| GraphCell { ch: box_char(*d), color: *c })
            .collect();
        let node_char = if commit.parents.len() > 1 { '◎' } else { '●' };
        cells[x(col)] = GraphCell { ch: node_char, color };
        rows.push(GraphRow { commit, cells, node_col: col });
    }
    (rows, max_width.min(MAX_LANES))
}

fn box_char(d: u8) -> char {
    match d {
        0 => ' ',
        x if x == UP | DOWN => '│',
        x if x == UP || x == DOWN => '│',
        x if x == LEFT | RIGHT || x == LEFT || x == RIGHT => '─',
        x if x == UP | LEFT => '╯',
        x if x == UP | RIGHT => '╰',
        x if x == DOWN | LEFT => '╮',
        x if x == DOWN | RIGHT => '╭',
        x if x == UP | DOWN | LEFT => '┤',
        x if x == UP | DOWN | RIGHT => '├',
        x if x == LEFT | RIGHT | UP => '┴',
        x if x == LEFT | RIGHT | DOWN => '┬',
        _ => '┼',
    }
}

/// Nombre de couloirs à afficher pour `rows` (les lignes visibles) : le plus à droite qu'elles
/// dessinent, et non le maximum de tout l'historique chargé, pour ne pas laisser un grand vide
/// entre le graphe et les messages quand d'anciennes branches étaient nombreuses. Au plus
/// `MAX_LANES`, pour laisser de la place aux messages.
pub fn visible_lanes(rows: &[GraphRow]) -> usize {
    rows.iter()
        .map(|row| row.cells.iter().rposition(|c| c.ch != ' ').map_or(1, |i| i / 2 + 1))
        .max()
        .unwrap_or(1)
        .clamp(1, MAX_LANES)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commit(sha: &str, parents: &[&str]) -> Commit {
        Commit {
            sha: sha.into(),
            parents: parents.iter().map(|s| s.to_string()).collect(),
            author: "Alice".into(),
            date: 1_700_000_000,
            refs: Vec::new(),
            subject: format!("commit {sha}"),
        }
    }

    #[test]
    fn linear_history_uses_one_lane() {
        let commits = vec![commit("c3", &["c2"]), commit("c2", &["c1"]), commit("c1", &[])];
        let (rows, lanes) = build(commits);
        assert_eq!(rows.len(), 3);
        assert_eq!(lanes, 1);
        assert!(rows.iter().all(|r| r.node_col == 0));
        assert_eq!(rows[0].cells[0].ch, '●');
    }

    #[test]
    fn merge_commit_opens_second_lane() {
        let commits = vec![
            commit("m", &["a", "b"]),
            commit("b", &["base"]),
            commit("a", &["base"]),
            commit("base", &[]),
        ];
        let (rows, lanes) = build(commits);
        assert_eq!(rows.len(), 4);
        assert!(lanes >= 2);
        assert_eq!(rows[0].node_col, 0);
        assert_eq!(rows[0].cells[0].ch, '◎');
        assert_ne!(rows[1].node_col, rows[2].node_col);
    }

    #[test]
    fn parallel_branches_stay_on_distinct_lanes() {
        let commits = vec![
            commit("tip_a", &["base"]),
            commit("tip_b", &["base"]),
            commit("base", &[]),
        ];
        let (rows, lanes) = build(commits);
        assert_eq!(rows.len(), 3);
        assert!(lanes >= 2);
        assert_eq!(rows[0].node_col, 0);
        assert_eq!(rows[1].node_col, 1);
    }

    #[test]
    fn visible_lanes_counts_only_the_rows_shown() {
        // Deux branches parallèles en haut, puis une histoire linéaire.
        let commits = vec![
            commit("tip_a", &["base"]),
            commit("tip_b", &["base"]),
            commit("base", &["c1"]),
            commit("c1", &["c0"]),
            commit("c0", &[]),
        ];
        let (rows, lanes) = build(commits);
        assert!(lanes >= 2);
        assert_eq!(visible_lanes(&rows), lanes);
        assert_eq!(visible_lanes(&rows[3..]), 1, "partie linéaire : un seul couloir");
        assert_eq!(visible_lanes(&[]), 1);

        // Beaucoup de branches parallèles : le graphe garde sa limite de couloirs.
        let mut commits: Vec<Commit> = (0..MAX_LANES + 4).map(|i| commit(&format!("tip{i}"), &["base"])).collect();
        commits.push(commit("base", &[]));
        let (rows, _) = build(commits);
        assert!(rows.iter().any(|r| r.cells.len() > MAX_LANES * 2), "cas de test sans assez de couloirs");
        assert_eq!(visible_lanes(&rows), MAX_LANES);
    }
}
