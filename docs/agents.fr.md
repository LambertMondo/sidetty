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

### 2.2 Regarder un agent travailler (vue « discussion »)

- Un clic ouvre (ou ramène au premier plan) un **onglet** `◆ <nom>`, comme les onglets de diff.
- L'onglet suit le journal **en direct** : les nouvelles entrées arrivent en bas ; le défilement
  automatique s'arrête quand on remonte et reprend quand on revient en bas.
- À l'ouverture, seuls les **2 derniers Mio** du journal sont lus ; ensuite, lecture incrémentale à
  partir du dernier octet lu (toutes les 250 à 500 ms, seulement pour les onglets ouverts).
  Chaque lecture traite au plus 2 Mio. Une ligne de plus de 2 Mio est signalée puis ignorée
  jusqu’au prochain saut de ligne. Le fichier sur disque reste intact. Si le
  fichier suivi rétrécit (réécriture), la vue repart de zéro (détection comprise). Au-delà de 5 000
  entrées gardées dans un onglet, les plus anciennes sont retirées pour revenir à 4 000.
- L'onglet reste ouvert quand l'agent se termine ; une dernière entrée indique le résultat
  (`✓ Terminé en 12 min`, `✗ Code de sortie 1`, `? Plus de nouvelles depuis 20 min`).
- **Modèle d'entrées commun** (identique dans les deux versions) : le lecteur produit des entrées
  typées indépendantes de la largeur (`prompt`, `thinking`, `text`, `tool`, `result`, `error`,
  `plain`, `end`), que chaque interface dessine ensuite à sa façon :
  - **Consigne (`prompt`)** : titre `▶ Consigne` (accent, gras) suivi de la consigne rendue en
    Markdown. Repliée par défaut aux **8 premières lignes source** avec une ligne grisée
    `… (N lignes de plus · e : tout afficher)`. La touche **`e`** (et le bouton bascule de la barre
    d'outils en GTK) déplie ou replie toutes les consignes de l'onglet.
  - **Réflexions (`thinking`)** : `· réflexion` si le contenu est vide, sinon le texte en italique
    grisé, aligné sous un retrait de 2 colonnes.
  - **Réponses (`text`)** : rendu Markdown complet (titres, listes, cases à cocher, code, citations,
    tableaux) via le moteur Markdown commun (police proportionnelle en GTK).
  - **Appels d'outils (`tool`)** : `⚙ <outil>` en gras + résumé (en jaune/ambre, chasse fixe en
    GTK), avec les espaces multiples repliés et la longueur bornée à 200 caractères. Les outils de
    suivi de tâches (`TodoWrite`, `update_steps`) s'affichent en liste de tâches (`✓`, `▸`, `○`,
    jusqu'à 30 tâches puis `… (N tâches de plus)`).
  - **Résultats d'outils (`result` / `error`)** : `↳ ` puis les 12 premières lignes nettoyées (en-têtes
    `Created At:` / `Completed At:` retirés, ANSI retiré) puis `… (N lignes de plus)` ; gris ou rouge
    en cas d'erreur, police à chasse fixe en GTK.
  - **Texte brut (`plain`)** : ligne telle quelle (ANSI retiré, `\r` géré, 4 000 caractères au plus,
    chasse fixe en GTK).
  - Les longues lignes reviennent à la ligne en conservant leur retrait ; une ligne vide sépare les
    entrées `prompt`, `thinking`, `text` et `end` de ce qui précède.
- **Navigation et actions dans l'onglet** :
  - **`e`** (bouton bascule en GTK) : déplie ou replie les consignes longues.
  - **`c`** (bouton bascule dans la barre d'outils en GTK) : **mode compact** (par onglet, non
    mémorisé). Masque les entrées `result` tout en conservant le reste (consigne, réflexions,
    réponses, appels d'outils et entrées `error`). Ajoute « · compact » à l'en-tête de l'onglet et
    conserve la position sur l'entrée en haut de la zone.
  - **`n` / `N`** : saute au **repère** suivant / précédent (`prompt`, `text`, `error`) et le place
    en haut de la zone. Remonter coupe le suivi automatique du bas ; atteindre le bas le rétablit.
  - **`x`** (bouton `process-stop-symbolic` en GTK, affiché uniquement si l'agent est arrêtable) :
    demande l'arrêt de l'agent (§2.5).
- **Détection automatique et décodeurs** :
  - **Sous-agents Claude Code** (source A, `.jsonl`) : premier message `user` → `prompt` (les
    suivants → `text`) ; blocs `thinking` (contenu affiché), `text`, `tool_use` (`Bash` → commande,
    `Read`/`Edit`/`Write` → chemin, `Grep`/`Glob` → motif, `WebFetch` → URL, `Agent` → description,
    `TodoWrite` → liste de tâches, autres → JSON compact trié) et `tool_result` ; `attachment`,
    `api-request*` et types inconnus ignorés.
  - **Agents génériques** (`output.log`) : le format est **détecté automatiquement** d'après le
    premier événement reconnu parmi les 50 premières lignes non vides (au plus 1 Mio) — l'indication
    `log_format` n'est plus nécessaire pour la mise en forme. Une CLI peut écrire des avertissements
    avant le début de son flux : ils s'affichent en texte brut tant que rien d'autre n'est arrivé,
    puis la vue repart de zéro avec le bon décodeur :
    - `{"type": "system", "subtype": "init", …}` → **flux `claude -p --output-format stream-json
      --verbose`** : mêmes blocs `assistant`/`user` que Claude Code, modèle lu dans `init`, gestion
      des événements `result` (erreur ou repli texte si la dernière entrée n'est pas `text`),
      consigne tirée de `command` dans `agent.json` ;
    - `{"event": "init", "conversation_id": "…", …}` → **agent `agy --output-format stream-json`** :
      modèle lu dans `init.model`. Si un transcript existe dans
      `~/.gemini/antigravity-cli/brain/<conversation_id>/.system_generated/logs/`
      (`transcript_full.jsonl`, ou à défaut `transcript.jsonl`), la vue lit ce transcript en lecture
      seule (consigne `USER_INPUT`, réflexions et réponses `PLANNER_RESPONSE`, résultats `GENERIC`,
      erreurs `ERROR_MESSAGE`) ; sinon, après 10 s ou dès la fin de l'agent, elle bascule sur le flux
      `output.log` (consigne tirée de `command`, accumulation des `text_delta`, outils et résultats).
      Dans les deux cas, si l'agent échoue, la raison portée par le dernier événement `result` de
      `output.log` (crédits épuisés, réseau, interruption…) s'affiche comme `error` ;
    - `{"type": "thread.started", "thread_id": "…"}` → **flux `codex exec --json`** : `agent_message`
      → `text`, `reasoning` → `thinking`, `command_execution` (enveloppe du shell retirée),
      `file_change`, `mcp_tool_call`, `collab_tool_call`, `web_search` et `todo_list` → `tool`, leur
      sortie → `result` / `error`, `error` et `turn.failed` → `error` ; consigne tirée de `command` ;
    - tout autre contenu → **texte brut** (`plain`), avec consigne tirée de `command` si présente.
  - Le modèle détecté dans la ligne d'init s'affiche dans l'en-tête de l'onglet si `agent.model`
    n'est pas renseigné.

### 2.3 Autres projets

Dans la liste « Projets », un projet **non actif** qui a des agents actifs affiche un badge `⚙ N`.

### 2.4 Historique

Entrée de palette « Agents : historique du projet » : les 20 derniers agents du projet (tous
états), pour rouvrir un journal même quand le carré est caché.

### 2.5 Arrêter un agent

Un agent peut être arrêté depuis sidetty (touche **`x`** dans son onglet, bouton d'arrêt en GTK, ou
entrée de palette « Agents : arrêter « … » » pour chaque agent arrêtable du projet actif)
**uniquement** lorsque toutes ces conditions sont réunies :

- source **générique** (les sous-agents Claude Code n'exposent pas de PID exploitable) ;
- état `running` ;
- `pid` et `pid_start` présents dans `agent.json`, avec `2 <= pid <= 2^31 - 1` et différent du PID
  de sidetty ;
- le processus existe encore et son champ 22 (`starttime`) dans `/proc/<pid>/stat` vaut toujours
  `pid_start` (vérifié juste avant l'envoi du signal pour écarter toute réutilisation de PID).

Le signal est toujours envoyé à ce PID précis, jamais à un groupe de processus, et toujours après
confirmation :

1. Première demande : confirmation puis envoi de **`SIGTERM`**. Le lanceur `agent` relaie la fin du
   processus et passe la fiche à l'état `cancelled` (« ■ Arrêté par l'utilisateur »).
2. Nouvelle demande avant **5 s** : simple message indiquant que l'arrêt est déjà demandé.
3. Nouvelle demande après **5 s** ou plus si l'agent tourne encore : confirmation pour forcer l'arrêt
   par **`SIGKILL`**.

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
  "project": "/home/utilisateur/projets/sidetty",
  "cwd": "/home/utilisateur/projets/sidetty",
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
| `log_format` | non | `text` (défaut) ou `stream-json` (conservé pour compatibilité : le format est détecté automatiquement depuis le journal). |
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
  sous-dossier de l'agent. **Exception documentée** : lorsqu'un journal générique est reconnu comme
  flux `agy` avec un `conversation_id` strictement conforme à `^[0-9A-Za-z-]{1,64}$`, sidetty peut
  lire en lecture seule le transcript (`transcript_full.jsonl` ou `transcript.jsonl`) à
  l'emplacement construit `~/.gemini/antigravity-cli/brain/<conversation_id>/.system_generated/logs/`,
  à condition que le chemin canonique reste sous le dossier `brain` canonique (tout lien symbolique
  sortant est refusé) et avec les mêmes bornes de lecture (2 derniers Mio puis lecture incrémentale).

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
   standard vers la sienne **et** vers le journal. Le journal ne reçoit que des lignes entières :
   tant qu'un des deux flux est au milieu d'une ligne, les lignes de l'autre attendent qu'elle se
   termine, si bien qu'une ligne de la sortie et une ligne d'erreur ne se mélangent jamais. Une ligne
   de plus de 64 Kio est écrite en plusieurs morceaux, et l'autre flux attend quand même sa fin. Une
   dernière ligne sans retour à la ligne en reçoit un à la fermeture du flux. L'appelant (par ex.
   l'outil Bash d'une IA) voit donc la sortie comme d'habitude.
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

The user reads the agent's output live in a tab. sidetty turns these event streams into a
readable conversation, so always launch these CLIs with exactly these output options:

    claude -p "<task>" --output-format stream-json --verbose
    codex exec --json "<task>"
    agy --print "<task>" --output-format stream-json

Other formats leave the tab empty until the end, or fill it with raw JSON. Any other program
should print plain text as it works. Launch one agent per call, directly: a script that runs
several agents, or filters or hides their output, breaks the display. If the stream is too
long for you, redirect the launcher's own output (`… -- agy … > run.jsonl 2>&1`) and read the
end of the file: the tab still shows everything.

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
  Gemini), `~/.gemini/config/GEMINI.md` (CLI Antigravity, `agy`) ; rien n'est écrit sans confirmation ; si les marqueurs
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
