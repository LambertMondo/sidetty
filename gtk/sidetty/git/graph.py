"""Calcul des « couloirs » du graphe de commits (à la git log --graph).

Chaque ligne reçoit la colonne de son nœud et une liste de segments à tracer :
(colonne_départ, y_départ, colonne_arrivée, y_arrivée, couleur) où y vaut
0 (haut de la ligne), 1 (milieu, là où se trouve le nœud) ou 2 (bas).
"""

from dataclasses import dataclass

TOP, MID, BOTTOM = 0, 1, 2


@dataclass
class GraphRow:
    commit: object
    col: int
    color: int
    segments: list
    width: int

    @property
    def is_merge(self):
        return len(self.commit.parents) > 1


def visible_lanes(rows):
    """Nombre de couloirs à afficher pour `rows` (les lignes visibles) : le plus à droite qu'elles
    dessinent, et non le maximum de tout l'historique chargé, pour ne pas laisser un grand vide
    entre le graphe et les messages quand d'anciennes branches étaient nombreuses."""
    widest = 0
    for row in rows:
        widest = max([widest, row.col] + [max(c1, c2) for c1, _y1, c2, _y2, _color in row.segments])
    return widest + 1


def build_graph(commits):
    lanes = []  # par colonne : (sha attendu, couleur) ou None
    next_color = 0
    rows = []
    max_width = 1

    def free_slot():
        for index, lane in enumerate(lanes):
            if lane is None:
                return index
        lanes.append(None)
        return len(lanes) - 1

    for commit in commits:
        col = next((i for i, lane in enumerate(lanes) if lane and lane[0] == commit.sha), None)
        starts_here = col is None
        if starts_here:
            col = free_slot()
            lanes[col] = (commit.sha, next_color)
            next_color += 1
        color = lanes[col][1]
        before = list(lanes)
        segments = []

        for j, lane in enumerate(before):
            if lane is None:
                continue
            if lane[0] == commit.sha:
                if j != col:
                    segments.append((j, TOP, col, MID, lane[1]))
                    lanes[j] = None
                elif not starts_here:
                    segments.append((j, TOP, col, MID, color))
            else:
                segments.append((j, TOP, j, BOTTOM, lane[1]))

        if commit.parents:
            lanes[col] = (commit.parents[0], color)
            segments.append((col, MID, col, BOTTOM, color))
            for parent in commit.parents[1:]:
                k = next((i for i, lane in enumerate(lanes) if lane and lane[0] == parent), None)
                if k is None:
                    k = free_slot()
                    lanes[k] = (parent, next_color)
                    next_color += 1
                segments.append((col, MID, k, BOTTOM, lanes[k][1]))
        else:
            lanes[col] = None

        while lanes and lanes[-1] is None:
            lanes.pop()
        width = max(len(before), len(lanes), col + 1)
        max_width = max(max_width, width)
        rows.append(GraphRow(commit, col, color, segments, width))

    return rows, max_width
