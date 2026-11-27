# sidetty — carré « Agents » et protocole d'enregistrement des agents

Statut : **version 1**. Version anglaise : [agents.md](agents.md).

## 1. But

Voir d'un coup d'œil les agents IA qui travaillent pour le projet actif (sous-agents de Claude Code,
CLI d'IA lancées en arrière-plan comme `agy`, `codex exec`, `claude -p`…) et, d'un clic, les regarder
travailler en direct.

Principes :
- **Fonctionne sans coopération** pour le cas le plus courant (sous-agents de Claude Code, lus là où
  Claude Code les écrit déjà).
- **Protocole ouvert et minimal** pour tout le reste : des fichiers dans un dossier, rien d'autre
  (pas de serveur, pas de socket, pas de dépendance), utilisable par n'importe quel outil.
- **Un lanceur fourni par sidetty** pour que les IA n'aient qu'une règle à suivre : préfixer leurs
  commandes. Elles n'écrivent jamais le format à la main.
- **Parité stricte** : les deux versions lisent les mêmes sources, avec les mêmes règles, et
  fournissent le même lanceur.
- **Léger** : un balayage de dossiers par seconde, lecture incrémentale des journaux, rien en
  arrière-plan quand aucun agent ne tourne.

## 2. Interface

### 2.1 Le carré

- Place : dans la barre latérale, **entre « Projets » et « Git »**, dans les deux versions.
- Visible **seulement quand le projet actif a au moins un agent actif** (définition au §5). Il
  disparaît quand le dernier agent actif s'arrête, après un délai de grâce de **30 s** pour qu'on
  voie le résultat final (✓ / ✗) et qu'on puisse encore cliquer.
- Tant qu'il est visible, il liste aussi les agents du projet terminés depuis moins de 10 minutes.
- Une ligne par agent : état, nom, outil, durée.
  ```
  ╭ Agents (2) ─────────────────────────╮
  │ ⠹ Relecture du parseur  codex 12 min │
  │ ⠼ Relecture sécurité    claude 3 min │
  │ ✓ Lire le README        claude  40 s │
  ╰──────────────────────────────────────╯
  ```
  États : indicateur animé = en cours ; `✓` = réussi ; `✗` = échec ; `■` = arrêté par l'utilisateur ;
  `?` = interrompu ou sans nouvelles (§5). Tri : en cours d'abord, puis du plus récent au plus ancien.
- Hauteur : une ligne par agent, **5 lignes au maximum**, défilement au-delà.
- Clavier (TUI) : la section rejoint le cycle `Tab` de la barre latérale (Projets → Agents → Git →
  Graphe ; sautée quand le carré est caché) ; `↑ ↓` pour choisir, `Entrée` pour ouvrir. Souris : clic
  sur une ligne. GTK : clic sur une ligne. Une entrée de palette « Agents : … » par agent visible.
- Raccourci **`Alt+Maj+A`** (les deux versions) : va au carré des agents (TUI : focus sur la section ;
  GTK : focus sur la liste) ; sans agent actif, ouvre l'historique (§2.4).

### 2.2 Regarder un agent travailler

- Un clic ouvre (ou ramène au premier plan) un **onglet** `◆ <nom>`, comme les onglets de diff.
- L'onglet suit le journal **en direct** : les nouvelles lignes arrivent en bas ; le défilement
  automatique s'arrête quand on remonte et reprend quand on revient en bas.
- À l'ouverture, seuls les **2 derniers Mio** du journal sont lus ; ensuite, lecture incrémentale à
  partir du dernier octet lu (toutes les 250 à 500 ms, seulement pour les onglets ouverts).
- L'onglet reste ouvert quand l'agent se termine ; une dernière ligne indique le résultat
  (`✓ Terminé en 12 min`, `✗ Code de sortie 1`, `? Plus de nouvelles depuis 20 min`).
- Mise en forme (identique dans les deux versions) :
  - **Journal Claude Code** (`.jsonl`) :
    - première ligne `user` (texte) → `▶ Consigne`, suivie du texte ;
    - bloc `text` de l'assistant → le texte ;
    - bloc `thinking` → une ligne discrète `· réflexion` (le contenu n'est pas affiché) ;
    - bloc `tool_use` → `⚙ <outil> <résumé>` ; résumé : `Bash` → la commande ; `Read`/`Edit`/`Write`
      → le chemin ; `Grep`/`Glob` → le motif ; `WebFetch` → l'URL ; `Agent` → la description ;
      autres → le JSON d'entrée compacté, tronqué à 200 caractères ;
    - bloc `tool_result` → `↳ ` + les 12 premières lignes, puis `… (N lignes de plus)` ; en rouge si
      `is_error` ;
    - lignes `attachment`, `api-request*` et types inconnus → ignorées.
  - **Journal texte** (protocole générique) : le texte tel quel, séquences ANSI retirées, `\r`
    géré (on garde le dernier segment de la ligne), lignes de plus de 4 000 caractères tronquées.
  - Indication `log_format = "stream-json"` : en v1, affiché comme du texte ; des mises en forme
    propres à certains outils pourront venir plus tard sans changer le protocole.

### 2.3 Autres projets

Dans la liste « Projets », un projet **non actif** qui a des agents actifs affiche un badge `⚙ N`.

### 2.4 Historique

Entrée de palette « Agents : historique du projet » : les 20 derniers agents du projet (tous
états), pour rouvrir un journal même quand le carré est caché.

## 3. Source A — sous-agents de Claude Code (lecture seule, aucune coopération)

Constat sur un poste réel (Claude Code récent) :

- Dossier racine : `$CLAUDE_CONFIG_DIR` s'il est défini, sinon `~/.claude`.
- Par session : `<racine>/projects/<chemin encodé>/<id de session>/subagents/` contient, pour chaque
  sous-agent, `agent-<id>.meta.json` et `agent-<id>.jsonl`.
- `<chemin encodé>` : le dossier de lancement de Claude Code, où chaque caractère non
  alphanumérique devient `-` (`/home/a/.config/x` → `-home-a--config-x`). **L'encodage est ambigu**
  (`/` et `.` donnent tous deux `-`) : il ne sert qu'à présélectionner, le champ `cwd` des lignes du
  journal fait foi.
- `meta.json` (champs observés) : `agentType` (ex. `code-reviewer`, `web-fetch`, `fork`),
  `description` (texte court, idéal pour le nom), `requestShape` (`foreground` / `background`),
  `model` ou `pickedEffortModel`, `toolUseId`, `spawnDepth`, `isFork`, et quand c'est fini
  `finished: true` (plus `stoppedByUser: true` si l'utilisateur l'a arrêté). **`finished` est absent
  tant que le sous-agent tourne**, mais aussi quand la session a été tuée : d'où la règle de
  fraîcheur du §5.
- `.jsonl` : une ligne JSON par événement, complétée au fur et à mesure ; chaque ligne porte
  `type`, `timestamp`, `cwd`, `sessionId`, `agentId`, et `message.content` (chaîne, ou liste de blocs
  `text` / `thinking` / `tool_use` / `tool_result`).

Rattachement à un projet sidetty `P` :
1. présélection : dossiers de `<racine>/projects/` dont le nom commence par `encode(P)` (couvre les
   sessions lancées dans un sous-dossier de `P`) ;
2. seules les sessions modifiées dans les dernières 24 h sont examinées ;
3. vérification : le `cwd` de la première ligne du journal est `P` ou un chemin à l'intérieur de `P`
   (comparaison par composants de chemin, pas par préfixe de chaîne) ;
4. si plusieurs projets ouverts conviennent (projets imbriqués), le plus profond l'emporte.

Correspondance vers le modèle commun : nom = `description` ; outil = `claude` (+ `agentType` en
info-bulle ou en sous-titre) ; modèle = `model` / `pickedEffortModel` ; début = `timestamp` de la
première ligne ; fin = date de modification du `.meta.json` quand `finished` est vrai.

*Ce format n'est pas une interface publique de Claude Code : le lecteur doit être tolérant (champs
absents, types inconnus ignorés) et isolé dans un module dédié, facile à adapter.*

## 4. Source B — protocole générique sidetty, version 1

### 4.1 Emplacement

- Dossier : `$SIDETTY_AGENTS_DIR` s'il est défini, sinon `$XDG_STATE_HOME/sidetty/agents`, sinon
  `~/.local/state/sidetty/agents`. Créé avec les droits `0700` ; fichiers en `0600`.
- Un sous-dossier par agent, nommé par son identifiant : `AAAAMMJJTHHMMSSZ-<6 hexadécimaux
  aléatoires>` (ex. `20261127T201530Z-4f3a9c`) : unique et trié chronologiquement.
- Contenu du sous-dossier :
  - `agent.json` : la fiche (obligatoire) ;
  - `output.log` : le journal, en ajout seul (obligatoire, éventuellement vide).

### 4.2 Fiche `agent.json`

```json
{
  "protocol": 1,
  "id": "20261127T201530Z-4f3a9c",
  "name": "Relecture du parseur",
  "tool": "codex",
  "model": "example-model",
  "project": "/home/mondo/Bureau/PERSONAL/terminux",
  "cwd": "/home/mondo/Bureau/PERSONAL/terminux",
  "command": ["codex", "exec", "…"],
  "pid": 123456,
  "pid_start": 98765432,
  "started_at": "2026-11-27T20:15:30Z",
  "state": "running",
  "ended_at": null,
  "exit_code": null,
  "log": "output.log",
  "log_format": "text",
  "parent": { "tool": "claude-code", "session": "cecb2f0c-…" }
}
```

| Champ | Obligatoire | Sens |
|---|---|---|
| `protocol` | oui | `1`. Un lecteur ignore les fiches d'une version majeure plus récente. |
| `id` | oui | Identique au nom du sous-dossier. |
| `name` | oui | Court (≤ 60 caractères affichés), dit **ce que fait** l'agent. |
| `project` | oui | Chemin absolu du projet (rattachement : mêmes règles qu'au §3, étapes 3 et 4). |
| `started_at` | oui | Date RFC 3339 en UTC (`Z`). |
| `state` | oui | `running`, `succeeded`, `failed` ou `cancelled`. |
| `log` | oui | Nom de fichier **dans** le sous-dossier (pas de `/`, pas de `..`). |
| `tool`, `model` | non | Programme et modèle, pour l'affichage. |
| `cwd`, `command` | non | Dossier et argv (tronqué à 20 arguments / 2 000 caractères). |
| `pid` | non* | Processus à surveiller. *Fortement recommandé quand `state = running`. |
| `pid_start` | non | Champ 22 de `/proc/<pid>/stat` au lancement : évite de confondre avec un PID réutilisé. |
| `ended_at`, `exit_code` | non | Remplis à la fin. |
| `log_format` | non | `text` (défaut) ou `stream-json` (indication d'affichage seulement). |
| `parent` | non | Qui a lancé l'agent (outil, session), pour information. |

Règles d'écriture :
- Toujours **atomique** : écrire `agent.json.tmp` puis le renommer en `agent.json`.
- Ne jamais retirer un champ inconnu lors d'une mise à jour (relire, modifier, réécrire).
- Le journal est en **ajout seul** ; on ne le tronque pas et on ne le réécrit pas.

Règles de lecture :
- Fiche illisible ou incomplète (écriture en cours) → ignorée à ce tour, relue au suivant.
- Champs inconnus ignorés ; valeurs de mauvais type → champ considéré comme absent.
- Textes affichés nettoyés : caractères de contrôle retirés, longueur bornée.
- sidetty n'exécute jamais rien qui vienne de ces fichiers et ne lit que des fichiers situés dans le
  sous-dossier de l'agent.

### 4.3 Nettoyage

sidetty supprime les sous-dossiers des agents terminés (ou interrompus) depuis plus de
`agents_retention_days` jours (défaut **7**), au démarrage puis toutes les heures. Il ne supprime
jamais un agent en cours dont le processus est vivant. Plusieurs instances (GTK et TUI ouvertes en
même temps) peuvent nettoyer en parallèle : les erreurs (dossier déjà supprimé) sont ignorées.

## 5. État « actif »

| Source | Actif si… | Sinon affiché comme |
|---|---|---|
| Claude Code | pas de `finished: true` **et** journal ou fiche modifié depuis moins de **15 min** | `?` « sans nouvelles depuis … » |
| Générique | `state = running` **et** le processus `pid` existe (et `pid_start` correspond, si fourni) | `?` « interrompu » |
| Générique sans `pid` | `state = running` **et** journal ou fiche modifié depuis moins de 15 min | `?` « sans nouvelles depuis … » |

Le seuil de 15 min tient compte des longues commandes silencieuses (tests, compilations) lancées par
un agent ; il est le même pour les deux versions.

## 6. Le lanceur `agent`

Fourni par les deux versions, avec exactement les mêmes options et le même comportement :
`sidetty-tui agent …` et `sidetty agent …`.

```
agent [run] [--name NOM] [--tool OUTIL] [--model MODELE] [--project DOSSIER]
            [--format text|stream-json] -- COMMANDE [ARGUMENTS…]
agent start --name NOM [--tool …] [--model …] [--project …] [--format …] [--pid PID]
agent finish ID [--exit-code N] [--state succeeded|failed|cancelled]
agent instructions
```

### 6.1 `agent [run] … -- COMMANDE`

1. Résout le dossier (§4.1), crée le sous-dossier ; valeurs par défaut : `name` = nom du programme ;
   `project` = `$SIDETTY_PROJECT`, sinon la racine git du dossier courant, sinon le dossier courant ;
   `tool` = nom du programme.
2. Lance la commande : entrée standard **héritée** ; sortie et erreur standard sur deux tubes ;
   l'enfant reçoit `SIGTERM` si le lanceur meurt (`PR_SET_PDEATHSIG`).
3. Écrit la fiche (`state = running`, `pid` et `pid_start` de l'enfant).
4. **Recopie** : la sortie standard de l'enfant vers la sienne **et** vers le journal ; l'erreur
   standard vers la sienne **et** vers le journal (écritures du journal par lignes, sous verrou, pour
   ne pas mélanger deux lignes). L'appelant (par ex. l'outil Bash d'une IA) voit donc la sortie
   comme d'habitude.
5. Relaie `SIGINT`, `SIGTERM` et `SIGHUP` à l'enfant.
6. À la fin : `state` = `succeeded` (code 0), `failed` (code ≠ 0) ou `cancelled` (tué par
   `SIGINT`/`SIGTERM`/`SIGHUP`) ; `ended_at`, `exit_code` ; puis **sort avec le même code** que
   l'enfant (128 + numéro du signal s'il a été tué).
7. Si l'enregistrement échoue (dossier non inscriptible…), le lanceur l'écrit une fois sur l'erreur
   standard et **exécute quand même la commande** : l'affichage ne doit jamais empêcher le travail.

### 6.2 `agent start` / `agent finish`

Pour les outils qui ne peuvent pas être enveloppés (agent interne à un programme qui tourne déjà) :
- `start` crée la fiche (`state = running`, `pid` = `--pid` s'il est donné) et écrit sur la sortie
  standard `ID<TAB>chemin absolu du journal` ; l'outil ajoute lui-même au journal ;
- `finish ID` met à jour la fiche (état déduit de `--exit-code` si `--state` n'est pas donné).

### 6.3 `agent instructions`

Écrit sur la sortie standard le texte destiné aux IA (§8).

## 7. Variables d'environnement posées par sidetty dans ses terminaux

| Variable | Valeur |
|---|---|
| `SIDETTY` | version de sidetty (ex. `0.1.0`) : indique qu'on tourne dans sidetty |
| `SIDETTY_PROJECT` | chemin du projet auquel appartient le terminal |
| `SIDETTY_AGENTS_DIR` | dossier des agents (§4.1) |
| `SIDETTY_AGENT_CMD` | commande du lanceur, prête à l'emploi : chemin absolu de l'exécutable de la version en cours suivi de ` agent` |

Ces variables s'ajoutent à l'environnement des shells ; le nettoyage existant des variables héritées
(`CLAUDECODE`, `VSCODE_*`…) ne change pas.

## 8. Instructions pour les IA

Texte (en anglais, lu par des modèles), entouré de marqueurs pour pouvoir être mis à jour ou retiré
sans toucher au reste du fichier :

```markdown
<!-- sidetty:agents:start -->
## Agents visible in sidetty

When the environment variable `SIDETTY_AGENT_CMD` is set, you are running inside sidetty.
Launch every long-running or background agent (another AI CLI in print mode, a sub-agent
script, a long autonomous task) through it, so the user can watch it work:

    $SIDETTY_AGENT_CMD --name "<what it does, max 40 chars>" -- <command> <args…>

Output still reaches you as usual and the exit code is preserved. Do not use it for short
commands (builds, tests, git). Claude Code sub-agents are detected automatically: no wrapper
needed for them.
<!-- sidetty:agents:end -->
```

Diffusion — **jamais automatique** :
- entrée de palette « Agents : instructions pour les IA » : affiche le texte avec deux actions,
  *Copier* et *Ajouter à…* ;
- *Ajouter à…* propose les fichiers d'instructions **utilisateur** connus qui existent :
  `~/.claude/CLAUDE.md` (Claude Code), `~/.codex/AGENTS.md` (Codex), `~/.gemini/GEMINI.md` (CLI
  Gemini) ; rien n'est écrit sans confirmation ; si les marqueurs
  existent déjà, le bloc est remplacé, sinon il est ajouté à la fin ;
- `agent instructions` (§6.3) pour le faire à la main.

## 9. Réglages (`config.toml`, les deux versions)

```toml
agents = true                 # false : ni carré, ni balayage, ni variables d'environnement
agents_retention_days = 7     # nettoyage des agents terminés
```

## 10. Décisions retenues

1. Délai de grâce de **30 s** avant que le carré disparaisse quand le dernier agent actif s'arrête.
2. Badge **`⚙ N`** sur les projets non actifs qui ont des agents actifs (§2.3).
3. **Historique** du projet dans la palette (§2.4).
4. Seuil de **15 min** sans nouvelles avant de considérer un agent comme inactif (§5).
5. Lanceur **`agent`** (sous-commande des deux exécutables) et variable **`SIDETTY_AGENT_CMD`**.
6. Rétention de **7 jours** (`agents_retention_days`).
7. Raccourci **`Alt+Maj+A`** dans les deux versions (§2.1).

## 11. Découpage

1. **Sous-agents de Claude Code** : lecteur (module dédié + tests sur des fichiers d'exemple),
   carré entre Projets et Git, onglet en direct, dans les deux versions.
2. **Protocole générique** : lecteur, lanceur `agent` (run / start / finish / instructions) dans les
   deux exécutables, variables d'environnement, nettoyage, `docs/agents*.md`.
3. **Confort** : instructions pour les IA dans la palette, badge sur les projets, historique.

Chaque étape : tests unitaires (analyse des fiches et journaux, rattachement aux projets, états,
codes de sortie et signaux du lanceur), un test du lanceur avec `sh -c 'echo …; sleep 1; exit 3'`,
textes passés par `tr()`, et un commit séparé.
