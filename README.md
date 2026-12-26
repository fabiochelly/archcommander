# ArchCommander

Gestionnaire de fichiers à deux panneaux pour Linux : les gestes de Total
Commander, les touches de yazi, les tailles de dossiers toujours affichées.

    cargo build --release
    ./target/release/archcommander [GAUCHE] [DROITE]

Installation pour l'utilisateur courant :

    ./install.sh            # lanceur et icône ; --retirer pour les enlever

## Touches

`?` affiche tout, avec un filtre. L'essentiel :

| | |
|---|---|
| Tab, Entrée, Retour | changer de panneau, ouvrir, remonter |
| Espace, `+` `-` `*` | cocher, par motif, inverser |
| F3 F4 F5 F6 F7 F8 | voir, éditer, copier, déplacer, dossier, corbeille |
| F2 / `r` | renommer ; plusieurs éléments cochés : un curseur dans chaque nom, la frappe va partout |
| Ctrl+M | fenêtre de renommage multiple (jetons, compteur, expressions) |
| `T` | corbeille ; boutons Restaurer et Vider au bout du chemin |
| `f` | filtrer la liste sur place : recherche approchée (« pdj » trouve Petit déjeuner), mots dans le désordre, une faute pardonnée, meilleurs résultats en tête |
| `F`, Alt+F7 | rechercher par nom et dans les fichiers |
| `/` | aller à un nom |
| Maj+Entrée, `O` | choisir le programme, d'après les openers de yazi |
| `y`, `m` | copier, déplacer vers l'autre panneau ; dans la fenêtre de copie, Ctrl+Y ou le bouton de gauche copie seulement en mémoire |
| `d` `D` `a` `x` `p` | corbeille, supprimer, créer, couper, coller |
| `w`, `W` | fermer l'onglet, tâches en cours |
| `g`, ou double-clic sur l'onglet | dossiers favoris : y aller, ajouter ou retirer le dossier affiché |
| `B`, Ctrl+Maj+D | ajouter le dossier affiché aux favoris |
| `b e` | gérer les favoris : changer la lettre, retirer |
| Icône en haut à gauche | tous les menus |
| F1, Ctrl+P | palette : toute commande, favori, emplacement ou onglet, en recherche approchée |
| `1`–`9` | emplacements : y aller en relâchant, maintenir pour mémoriser |
| `o`, `M`, `R` | trier, volumes, rsync |
| `t` | nouvel onglet terminal, dans le dossier affiché |
| `q` ou Ctrl+Q, Ctrl+T, `.` | aperçu, onglet, fichiers cachés |
| Échap deux fois de suite | quitter (le premier annule d'abord sélection, filtre ou aperçu) |

Un clic sur un en-tête trie, un second inverse : Nom, Ext (puis nom),
Fichiers, Taille, Modifié. Maj+clic coche l'intervalle,
ou le décoche si ses deux bouts sont déjà cochés.

`=` compare dans la fenêtre même, avec biomerge intégré (`crates/`) : les deux
éléments cochés du panneau, ou un de chaque côté. Textes, dossiers, PDF, docx,
JSON ; édition, reprise d'un bloc, Ctrl+S enregistre, Échap revient. `Alt+=`
compare un fichier à sa version git, ou ouvre la fusion s'il est en conflit.

`F3` et l'aperçu `q` montrent les pages des PDF (poppler) et les images :
Ctrl+molette zoome sous le pointeur, on défile ou on tire dans les deux sens.
Dans F3 : `+` `-` `0` pour le zoom, `t` pour le texte d'un PDF.

## Terminaux

`t` ouvre un terminal dans un onglet. Tout ce qu'on y tape va au programme, sauf :

| Touche | Effet |
|---|---|
| Ctrl+Tab, Ctrl+Maj+Tab | onglet suivant, précédent |
| Ctrl+Maj+← → | changer de panneau |
| Ctrl+Maj+T, Ctrl+Maj+W | nouveau terminal, fermer celui-ci |
| Ctrl+Maj+R, ou double-clic sur l'onglet | renommer (vide : titre automatique) |
| Ctrl+C | interrompre |
| Super+C | copier la sélection |
| Ctrl+V, Super+V | coller ; une image est laissée au programme (Claude) |
| Ctrl+Maj+C, Ctrl+Maj+V | copier, coller ; sélectionner à la souris copie aussi |
| F1, Ctrl+Maj+P | palette (Ctrl+P va au programme) |
| Maj+Page haut / bas | remonter dans l'historique |

Quand Claude tourne, l'icône devient la sienne, et sa couleur dit s'il faut y aller :

| Couleur | Claude | Y aller ? |
|---|---|---|
| rouge | attend une réponse ou une permission | oui |
| verte | a terminé, et ce n'est pas lu | oui |
| jaune | travaille, tâches de fond comprises | non |
| orange | c'est lu, ou rien n'est commencé | non |

Le vert passe à l'orange après 2 s à l'écran (`lecture_claude`) ou dès qu'on
lui écrit. Au survol de l'onglet : la permission demandée, ou ce qui tourne encore.
Claude annonce lui-même son état (OSC 7501, Claude Code 2.1.295 ou plus) ; pour
une version plus ancienne, il est déduit de l'écran.

Un caractère absent des polices habituelles est cherché une fois, par fontconfig,
dans toutes les polices installées. Les emojis viennent de Noto Color Emoji.

Fermer la fenêtre laisse les terminaux en marche : un petit processus
(`archcmd-guard`) les tient, et ils reviennent à la réouverture.
Fermer un onglet arrête son terminal.

L'historique est rangé sous une forme compacte dès que la sortie se calme :
10 000 lignes pèsent 2 à 4 Mo au lieu de 20.

Deux bibliothèques sont copiées dans `crates/` avec de petites modifications,
signalées en français dans le code :

- `alacritty_terminal` 0.26.0 : lignes d'historique compactes (`grid/row.rs`,
  `term/pack.rs`) ;
- `eframe` 0.38.1 : seul le rectangle qui a changé est redessiné, et une image
  identique n'est pas envoyée (`native/damage.rs`). Une frappe ou une sortie de terminal ne repasse pas par
  l'interface : `App::shortcut` (`src/app.rs`) ne refait que le terminal, et une
  image complète suit au plus tard 0,5 s après. `cargo run --features verif`
  redessine tout après chaque image partielle et signale tout pixel différent.

## Archives

L'aperçu (`q`) marche aussi dans une archive : seul le fichier sous le curseur est extrait, dans un dossier temporaire effacé ensuite. Au-delà de 200 Mo, il faut le demander avec F3.

Entrée ouvre une archive comme un dossier, même imbriquée : zip, 7z, rar, tar et
ses variantes compressées, iso, deb, rpm, cab, cpio, wim, squashfs, dmg, lzh, arj…
Un fichier compressé seul (`journal.gz`, .zst, .xz, .bz2, .lz4, .lzma, .br, .Z)
s'ouvre de même et montre le fichier qu'il contient.

Dans les zip, 7z et tar (.gz, .zst, .xz, .bz2) on peut ajouter, supprimer,
renommer, créer et éditer un fichier ; l'archive est réécrite à côté puis
remplacée d'un coup. Les autres formats et les archives imbriquées sont en
lecture seule. Outils : bsdtar et bsdcat (libarchive), 7z, brotli.

`C` ou Alt+F5 compresse : format par l'extension ou les boutons, niveau, une
archive par élément (`*.7z`). `E` extrait sur place, chaque archive dans son
dossier, sans rien écraser ; `u`, `U` ou Alt+F9 extrait vers l'autre panneau.

## Mémoire du système

Ctrl+Maj+M, la palette ou le menu Commandes. La fenêtre donne la RAM totale, utilisée,
réellement utilisée, réservée au système et disponible, puis la partage en groupes sans
rien compter deux fois : applications, Omarchy (dont la barre Quickshell), bureau, Docker,
services, fichiers temporaires, swap, mémoire vidéo, noyau, cache disque. Entrée ou un clic
ouvre un groupe ; le bouton au bout d'une ligne libère, toujours après confirmation :

- applications : les fenêtres se ferment comme à la main ; « Forcer » si l'une résiste ;
- barre d'Omarchy, services personnels et quelques services système : relancés ;
- Docker : un conteneur, ou tout le moteur ;
- `/tmp` : ce qui est à toi, que rien n'utilise et que rien n'a touché depuis un jour ;
- swap et cache disque : vidés.

Ce qui touche au système demande le mot de passe (`sudo`, non conservé). Fermée, la fenêtre
ne coûte rien : aucun processus ni aucune mesure en fond ; à l'arrière-plan, elle s'arrête de mesurer.

## Tailles des dossiers

Pas de résident. Un cache (`~/.cache/archcommander`), lu à la demande sans être
chargé en mémoire, donne les tailles
immédiatement ; elles sont revérifiées en arrière-plan quand la fenêtre est
active, d'autant moins souvent que le dossier est long à parcourir. Un fichier
à plusieurs liens physiques compte à chaque lien.

`archcommander --images` signale toute image de plus de 8,3 ms (120 Hz).

## Réglages

`Ctrl+,` (ou icône en haut à gauche, Commandes) ouvre l'éditeur : tous les paramètres, avec
recherche, explication et retour à la valeur par défaut. Chaque changement s'applique aussitôt et
s'écrit dans `~/.config/archcommander/settings.json`, qui ne contient que ce qui a été modifié. Le
fichier peut aussi s'éditer à la main : il est relu dès qu'il est enregistré. Un ancien
`config.toml` est repris au premier lancement. Les couleurs suivent le
thème Omarchy ; les ouvreurs viennent de `yazi.toml`. Outils utilisés s'ils sont
là : 7z, bsdtar, wl-copy, zoxide, rsync, udisksctl.

## Dossiers spéciaux et droits

- Au bout de la barre du chemin : « Restaurer » et « Vider » dans la corbeille, « Éjecter » sous `/run/media`, `/media` et `/mnt`, « Extraire tout » dans une archive.
- « Extraire ici » (`E`, ou Maj+Entrée sur une archive) crée toujours un dossier à côté de l'archive ; les zip Windows aux chemins en `\` sont remis en dossiers, accents compris.
- Une suppression qui demande les droits administrateur les demande avant de commencer (`sudo`, mot de passe non conservé).

## Mesurer

- `--probe` : temps de démarrage. `--images` : images de plus de 8,3 ms et pertes de focus. `--inutiles` : images redessinées à l'identique, et par qui.
- `AC_SOURCE=dossier AC_CIBLE=dossier cargo test mesure_disque -- --ignored --nocapture` : copie et suppression.
- `./clean.sh` : supprime les compilations de test et d'essai en gardant de quoi relancer `./run.sh` tout de suite (`-n` : montre sans rien supprimer).

## Onglets

Tous les onglets ont la même largeur, réduite seulement quand la place manque ; la croix paraît au survol. Double-clic : dossiers favoris, ou renommer pour un terminal. Quand ils ne tiennent plus, ils défilent : flèches `‹` `›` à droite (rester appuyé continue) ou molette sur la barre. L'onglet actif revient toujours à l'écran.

Tirer un onglet le déplace, dans sa rangée ou vers l'autre panneau : les autres s'écartent et un contour en pointillés montre où il tombera. Lâché sur la liste de l'autre panneau, il se met au bout. Échap, ou le lâcher sur son propre panneau, le repose. Un terminal continue de tourner. Le seul onglet d'un panneau y laisse son dossier.

## Renommer à plusieurs curseurs

Curseurs posés à la fin des noms, avant l'extension. Flèches, Ctrl+flèches, Début, Fin, Maj pour sélectionner, Ctrl+A, Ctrl+Z / Ctrl+Y ; F2 sélectionne le nom, puis tout. Un clic place tous les curseurs au même endroit. Coller autant de lignes que de noms en donne une à chacun. Entrée ou un clic ailleurs valide, Échap annule ; rien n'est renommé tant qu'un nom est en rouge.
