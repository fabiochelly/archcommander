<div align="center">

# ArchCommander

[English](README.md) · **Français** · [Español](README.es.md)

**Le gestionnaire de fichiers à deux panneaux pour Linux :**
**les gestes de Total Commander, les touches de yazi, et beaucoup de choses en plus.**

![Deux panneaux côte à côte : un projet à gauche, des photos à droite](docs/images/panneaux.webp)

</div>

Écrit en Rust, tout au clavier ou tout à la souris, aux couleurs du thème [Omarchy](https://omarchy.org).
En anglais, français et espagnol ; [d'autres langues](lang/README.md) s'ajoutent facilement.

## Ce qu'il sait faire

### Voir ce qui prend de la place

La taille de chaque dossier est toujours affichée, sans attendre. `q` la montre en anneaux : on survole, on clique, on est dans le dossier.

![Le contenu d'un dossier en anneaux colorés, avec la liste des plus lourds](docs/images/anneaux.webp)

### Renommer cent fichiers d'un coup

Ctrl+M : date de prise de vue, compteur, appareil photo, titre d'un morceau, partie du nom… Chaque option montre ce qu'elle donne sur un vrai fichier.

![La fenêtre de renommage multiple](docs/images/renommer.webp)

Ou directement dans la liste : F2, et un curseur s'ouvre dans chaque nom. `/001` y pose un compteur.

![Dix noms modifiés en même temps, numérotés de 001 à 010](docs/images/compteur.webp)

### Tout voir sans rien ouvrir

Images, PDF, vidéos avec leur pellicule, musique, archives, polices, bases de données, tableaux Excel, documents Word : `q` ouvre l'aperçu dans l'autre panneau.

![La fiche d'une vidéo : image, pellicule, pistes](docs/images/video.webp)

### Comparer deux fichiers ou deux dossiers

`=` les met côte à côte dans la fenêtre, avec reprise d'un bloc et édition. `Alt+=` compare à la version git.

![Deux fichiers comparés, les différences reliées](docs/images/comparer.webp)

### Et aussi

| | |
|---|---|
| **Annuler** | Ctrl+Z défait copies, déplacements, renommages et mises à la corbeille |
| **SSH** | les serveurs de `~/.ssh/config` s'ouvrent comme un dossier : copier, éditer, créer |
| **Réseau** | disques de box, NAS et partages Windows trouvés tout seuls, en une touche |
| **Terminaux** | dans des onglets, et ils survivent à la fermeture de la fenêtre |
| **Claude Code** | l'icône de l'onglet dit s'il travaille, a fini ou attend une réponse |
| **Archives** | zip, 7z, tar… s'ouvrent comme un dossier, et on y modifie les fichiers |
| **Droits** | le mot de passe administrateur est demandé quand il le faut, puis l'action reprend |
| **Recherche** | par nom et dans les fichiers ; filtre approché qui pardonne une faute |
| **Photos** | rotation sans perte des JPG et PNG |
| **Copie** | nombre de fils adapté au disque, place vérifiée avant, un seul fil vers une clé USB |
| **Notifications** | une longue copie finie, ratée ou qui attend une réponse se signale |
| **Mémoire** | qui occupe la RAM, et de quoi la libérer |
| **Palette** | F1 trouve toute commande, favori ou onglet en quelques lettres |
| **Barres d'outils** | épingler des commandes depuis la palette (Ctrl+D) : icônes en couleur en haut, entre les panneaux ou à leur pied |

## Installer

### Binaire tout prêt

Télécharger l'archive de sa machine (`x86_64` ou `aarch64`) sur la [page des versions](https://github.com/fabiochelly/archcommander/releases/latest), puis :

    tar xf archcommander-*-linux-*.tar.gz
    cd archcommander-*-linux-*/
    ./archcommander         # l'essayer, sans rien installer
    ./install.sh            # copie dans ~/.local/bin, lanceur et icône ; --remove pour les enlever

Il faut la glibc 2.35 ou plus (Ubuntu 22.04, Debian 12, Fedora 36, Arch…) et une session Wayland ou X11 avec OpenGL.
ArchCommander ouvre une fenêtre : il lui faut un affichage, et il ne tourne pas dans une console en mode texte. Une carte graphique n'est pas nécessaire : sans elle, Mesa dessine avec le processeur.

S'il dit qu'OpenGL n'a pas pu démarrer, les bibliothèques manquent, ce qui est courant sur un serveur sans bureau :

    sudo apt install libegl1 libgl1 libgl1-mesa-dri                  # Debian, Ubuntu
    sudo dnf install mesa-libEGL mesa-libGL mesa-dri-drivers         # Fedora
    sudo pacman -S mesa                                              # Arch

### Depuis les sources

Il faut Rust.

    git clone https://github.com/fabiochelly/archcommander
    cd archcommander
    cargo build --release --locked
    ./install.sh            # lanceur et icône ; --remove pour les enlever

Sans installer : `./target/release/archcommander [GAUCHE] [DROITE]`

`./package.sh` fabrique l'archive à télécharger.

## Sommaire

[Touches](#touches) · [Terminaux](#terminaux) · [Archives](#archives) · [Mémoire](#mémoire-du-système) · [Réseau et SSH](#réseau) ·
[Tailles](#tailles-des-dossiers) · [Réglages](#réglages) · [Langue](#langue) · [Ordinateur](#ordinateur) · [Dossiers spéciaux et droits](#dossiers-spéciaux-et-droits) ·
[Onglets](#onglets) · [Renommage multiple](#renommage-multiple-ctrlm) · [Plusieurs curseurs](#renommer-à-plusieurs-curseurs) · [Mesurer](#mesurer)

## Touches

`?` affiche tout, avec un filtre. L'essentiel :

| | |
|---|---|
| Tab, Entrée, Retour | changer de panneau, ouvrir, remonter |
| Espace, `+` `-` `*` | cocher, par motif, inverser |
| ↑ ↓ (ou `k` `j`) | maintenue, la flèche s'arrête au bout de la liste ; un nouvel appui passe à l'autre bout |
| F3 F4 F5 F6 F7 F8 | voir, éditer, copier, déplacer, dossier, corbeille |
| F2 / `r` | renommer ; plusieurs éléments cochés : un curseur dans chaque nom, la frappe va partout |
| Ctrl+M | renommage multiple : date de prise de vue, compteur, partie du nom, remplacement… |
| `T` | corbeille ; boutons Restaurer et Vider au bout du chemin |
| `f` | filtrer la liste sur place : recherche approchée (« pdj » trouve Petit déjeuner), mots dans le désordre, une faute pardonnée, meilleurs résultats en tête |
| `F`, Alt+F7 | rechercher par nom et dans les fichiers |
| `/` | aller à un nom |
| Maj+Entrée, `O` | choisir le programme, d'après les openers de yazi |
| `y`, `m` | copier, déplacer vers l'autre panneau ; dans la fenêtre de copie, Ctrl+Y ou le bouton de gauche copie seulement en mémoire |
| `d` `D` `a` `x` `p` | corbeille, supprimer, créer, couper, coller |
| Ctrl+Z | annuler la dernière action, puis la précédente |
| `w`, `W` | fermer l'onglet, tâches en cours |
| `g`, ou double-clic sur l'onglet | dossiers favoris : y aller, ajouter ou retirer le dossier affiché |
| `B`, Ctrl+Maj+D | ajouter le dossier affiché aux favoris |
| `b e` | gérer les favoris : changer la lettre, retirer |
| Icône en haut à gauche | toutes les commandes, en menus courts : un sujet chacun |
| F1, Ctrl+P | palette : toute commande, favori, emplacement ou onglet, en recherche approchée |
| `1`–`9` | emplacements : y aller en relâchant, maintenir pour mémoriser |
| `o`, `M`, `R` | trier, « Ordinateur » (disques, montages, réseau), rsync |
| `t` | nouvel onglet terminal, dans le dossier affiché |
| `q` ou Ctrl+Q, Ctrl+T, `.` | aperçu, onglet, fichiers cachés |
| Échap deux fois de suite | quitter (le premier annule d'abord sélection, filtre ou aperçu) |

Le panneau où se pose la souris prend la main, comme les fenêtres sous Hyprland : la frappe va là où l'on regarde. Le traverser
sans s'arrêter ne change rien, et après un Tab la souris immobile laisse faire (réglage `survol_actif`).

Un clic sur un en-tête trie, un second inverse : Nom, Ext (puis nom),
Fichiers, Taille, Modifié. Maj+clic coche l'intervalle,
ou le décoche si ses deux bouts sont déjà cochés.

`=` compare dans la fenêtre même, avec biomerge intégré (`crates/`) : les deux
éléments cochés du panneau, ou un de chaque côté. Textes, dossiers, PDF, docx,
JSON ; édition, reprise d'un bloc, Ctrl+S enregistre, Échap revient. `Alt+=`
compare un fichier à sa version git, ou ouvre la fusion s'il est en conflit.

Sur un dossier, `q` montre ce qui y pèse, en anneaux : chaque anneau est un niveau de plus. Un clic sur une part ou sur
une ligne de la liste y entre (ou va au fichier), un clic au centre remonte. Sur « .. », c'est le dossier du panneau.

« Carte », en haut des anneaux, ou `Q` : le dossier entier en pleine fenêtre, un rectangle par fichier, d'autant plus grand qu'il est
lourd. La couleur dit l'âge, de l'orange (cette semaine) au bleu (plus de trois ans) : un grand rectangle bleu est un gros
fichier oublié. `T` colore plutôt par type, et un clic dans la légende ne garde qu'une couleur.

- Un clic entre d'un niveau, sur le nom d'un dossier droit dans lui ; `←` ou le chemin remonte ; Entrée montre l'élément dans le panneau ; Échap ferme.
- Clic droit ou Espace coche, d'un dossier à l'autre ; le total à libérer s'affiche, et Suppr met le tout à la corbeille, après confirmation.
- Ce qui est trop petit pour se voir est regroupé (« 340 autres »). L'âge d'un dossier dessiné d'un bloc est la moyenne de ses fichiers, ou sa propre date.

`F3` et l'aperçu `q` montrent les pages des PDF (poppler) et les images :
Ctrl+molette zoome sous le pointeur, on défile ou on tire dans les deux sens.
D'une image à l'autre, la précédente reste affichée jusqu'à ce que la suivante soit prête ; les voisines dans la
liste sont préparées d'avance (trois dans le sens de la marche, une derrière, 256 Mo environ au plus) et les photos sont
redressées selon leur orientation EXIF. Un JPEG n'est décodé qu'à la finesse utile (libjpeg-turbo, si présente), puis
réduit par Magic Kernel Sharp ; la pleine finesse n'est calculée qu'en zoomant.

Clic droit sur des JPEG ou des PNG : « Faire pivoter à gauche » ou « à droite », enregistré sans perte. Un JPEG ne change
que d'orientation notée (EXIF), sans être recompressé ; un PNG garde tous ses pixels, sa palette et ses métadonnées.

Un classeur Excel (`.xlsx`) s'ouvre en tableau : nombres, dates et monnaies mis en forme, titres qui restent en haut,
feuilles en bas (Ctrl+Page haut / bas). Les premières lignes s'affichent aussitôt, le reste se lit pendant ce temps, jusqu'à
dix millions de cellules par feuille. Un document (`.docx`, `.odt`) garde titres, gras, listes et tableaux, et se replie à
la largeur de l'aperçu ; ses images sont seulement signalées. `/` cherche dans les deux, `n` et `p` vont au suivant, au
précédent.

Les autres fichiers ont leur fiche : vidéo (image, pellicule de six vues à survoler, pistes et sous-titres), son
(pochette, onde, étiquettes), archive (contenu), programme (bibliothèques), police (échantillon), base SQLite (tables),
classeur OpenDocument, présentation, livre. Un binaire inconnu montre son type et ses premiers octets. ffmpeg, readelf, sqlite3,
bsdtar et `file` servent s'ils sont là. Vidéos et morceaux voisins sont préparés d'avance, comme les images.

Dans F3 : `+` `-` `0` pour le zoom, `←` `→` pour les vues d'une vidéo, `t` pour le texte d'un PDF ou d'un document, le détail d'un classeur ou d'une
fiche (`t` encore pour revenir), `h` pour les octets.

## Terminaux

`t` ouvre un terminal dans un onglet. Tout ce qu'on y tape va au programme, sauf :

| Touche | Effet |
|---|---|
| Ctrl+Tab, Ctrl+Maj+Tab | onglet suivant, précédent |
| Ctrl+Maj+← → | changer de panneau |
| Ctrl+Maj+T, Ctrl+Maj+W | nouveau terminal dans le même onglet, fermer celui-ci |
| Ctrl+Maj+↓ ↑ | terminal suivant, précédent dans l'onglet |
| Ctrl+Maj+R, ou double-clic sur l'onglet | renommer (vide : titre automatique) |
| Ctrl+C | interrompre |
| Super+C | copier la sélection |
| Ctrl+V, Super+V | coller ; une image est laissée au programme (Claude) |
| Ctrl+Maj+C, Ctrl+Maj+V | copier, coller ; sélectionner à la souris copie aussi |
| F1, Ctrl+Maj+P | palette (Ctrl+P va au programme) |
| Maj+Page haut / bas | remonter dans l'historique |

### Plusieurs terminaux dans un onglet

À partir de deux terminaux, une seconde rangée les montre tous : un clic affiche l'un, `+` en ajoute un, et les
autres continuent. L'onglet porte le nom du projet (le dépôt git du premier ; double-clic pour en choisir un
autre), leur nombre, et l'icône du Claude le plus urgent. Sa croix ferme tout le groupe.
`t` depuis un dossier ouvre toujours un onglet à part. Le menu Terminal et la palette réunissent aussi un onglet
avec l'onglet terminal voisin, ou sortent un terminal dans son propre onglet.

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
Pas de ligatures : `=>` ou `!=` restent deux signes, et ce qui est tapé ne se redessine pas.

Fermer la fenêtre laisse les terminaux en marche : un petit processus
(`archcmd-guard`) les tient, et ils reviennent à la réouverture.
Fermer un onglet arrête son terminal.
Si `XDG_RUNTIME_DIR` n'est pas `/run/user/<uid>` (un essai à part), rien ne reste
après la fermeture ; `ARCHCMD_GARDER=1` les conserve quand même.

L'historique est rangé sous une forme compacte dès que la sortie se calme :
10 000 lignes pèsent 2 à 4 Mo au lieu de 20.

Deux bibliothèques sont copiées dans `crates/` avec de petites modifications,
signalées en français dans le code :

- `alacritty_terminal` 0.26.0 : lignes d'historique compactes (`grid/row.rs`,
  `term/pack.rs`) ;
- `eframe` 0.38.1 : seul le rectangle qui a changé est redessiné, et une image
  identique n'est pas envoyée (`native/damage.rs`). Une touche maintenue est signalée comme telle. Une frappe ou une sortie de terminal ne repasse pas par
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

Ctrl+Maj+M, la palette ou le menu Outils. La fenêtre donne la RAM totale, utilisée,
réellement utilisée, réservée au système et disponible, puis la partage en groupes sans
rien compter deux fois : applications, Omarchy (dont la barre Quickshell), bureau, Docker,
services, fichiers temporaires, swap, mémoire vidéo, noyau, cache récupérable. Entrée ou un clic
ouvre un groupe ; le bouton au bout d'une ligne libère, toujours après confirmation :

- applications : les fenêtres se ferment comme à la main ; « Forcer » si l'une résiste ;
- barre d'Omarchy, services personnels et quelques services système : relancés ;
- Docker : un conteneur, ou tout le moteur ;
- `/tmp` : ce qui est à toi, que rien n'utilise et que rien n'a touché depuis un jour ;
- swap et cache disque : vidés.

Ce qui touche au système demande le mot de passe (`sudo`, non conservé). Fermée, la fenêtre
ne coûte rien : aucun processus ni aucune mesure en fond ; à l'arrière-plan, elle s'arrête de mesurer.

## Réseau

Ctrl+Maj+N, la palette ou le menu Outils. En tête, les disques et partages (Freebox, NAS, PC Windows
ou Samba) ; dessous, les autres appareils : nom, genre, marque, adresse, page web s'il y en a une.
Entrée ouvre un partage ; le nom et le mot de passe ne sont demandés que s'il en faut, et vont au
trousseau du bureau si « Se souvenir » est coché. Un clic sur un appareil copie son adresse.

- Un partage ouvert est un dossier ordinaire : favoris, onglets, copie, aperçu. Un favori ou un onglet
  sur un partage fermé s'y reconnecte seul. « Déconnecter » est au bout de la barre du chemin et ramène à la liste.
- `smb://serveur/partage/dossier` (ou `\\serveur\partage`) s'écrit aussi dans Ctrl+L.
- Les serveurs de `~/.ssh/config` (et de `known_hosts`, s'il n'est pas brouillé) sont dans cette fenêtre et ceux de la configuration dans
  « Ordinateur », sous « Serveurs SSH ». Entrée ouvre le dossier personnel du serveur, puis tout s'y fait comme ailleurs. `ssh` fait la connexion : clés, agent, ports et
  rebonds de la configuration s'appliquent. Une empreinte inconnue est montrée avant d'être acceptée ; une empreinte qui a changé est refusée.
  `sftp://nom@serveur:port/dossier` s'écrit aussi dans Ctrl+L. gvfs n'y crée pas de liens symboliques.
- Dans « Serveurs SSH », F7 crée une connexion, F4 modifie celle du curseur (nom, adresse, port, utilisateur, clé, mot de passe), Maj+F5 la clone avec toutes ses options et son mot de passe, et Suppr
  la retire, après avoir montré les lignes qui partent. Tout va dans `~/.ssh/config`, donc `ssh` en profite aussi ; le reste du fichier n'est pas touché, et `ssh` le relit avant qu'il soit remplacé.
- Pas besoin de clé : un mot de passe convient, s'il est accepté par le serveur. Il va au trousseau du bureau, jamais dans `~/.ssh/config`, que
  `ssh` interdit d'ailleurs pour cela : dans un terminal, `ssh` le demandera donc encore.
- Un `RemoteCommand` empêche d'ouvrir les dossiers d'un serveur. À la première connexion, trois lignes ajoutées en tête de `~/.ssh/config` le lèvent
  pour eux seuls (OpenSSH 10 ou plus), et un message le dit : `ssh` dans un terminal garde sa commande.
  S'il commence par « cd /dossier », c'est là qu'on arrive ; sinon, dans le dossier personnel.
- Pas de corbeille sur un partage : la suppression y est définitive, et la fenêtre le dit.
- La recherche se fait à l'ouverture de la fenêtre, sur le réseau local seulement : annonces mDNS, un
  paquet vide par adresse (510 au plus), puis les ports 80, 443 et 445 de ceux qui répondent.

Outils : gvfs et gvfs-smb (montage, sans droit administrateur), smbclient, avahi, secret-tool, et hwdata pour les marques.

## Tailles des dossiers

Pas de résident. Un cache (`~/.cache/archcommander`), lu à la demande sans être
chargé en mémoire, donne les tailles
immédiatement ; elles sont revérifiées en arrière-plan quand la fenêtre est
active, d'autant moins souvent que le dossier est long à parcourir. Un fichier
à plusieurs liens physiques compte à chaque lien.

`archcommander --frames` signale toute image de plus de 8,3 ms (120 Hz).

## Réglages

`Ctrl+,` (ou icône en haut à gauche, Outils) ouvre l'éditeur : tous les paramètres, avec
recherche, explication et retour à la valeur par défaut. Chaque changement s'applique aussitôt et
s'écrit dans `~/.config/archcommander/settings.json`, qui ne contient que ce qui a été modifié. Le
fichier peut aussi s'éditer à la main : il est relu dès qu'il est enregistré. Un ancien
`config.toml` est repris au premier lancement. Les couleurs suivent le
thème Omarchy ; les ouvreurs viennent de `yazi.toml`, et
l'éditeur est celui du système. Outils utilisés s'ils sont
là : 7z, bsdtar, wl-copy, zoxide, rsync, udisksctl.

## Langue

L'anglais par défaut. Le français et l'espagnol sont le premier réglage de `Ctrl+,` (`"langue": "fr"` ou `"es"` dans `settings.json`) ;
`archcommander --lang fr` la change pour une fois. Nombres, tailles et dates suivent la langue.

Les traductions sont des fichiers `.po` standards (gettext), dans [`lang/`](lang/). Un fichier déposé dans `~/.config/archcommander/lang/` corrige une
traduction ou ajoute une langue, sans rien compiler : [mode d'emploi](lang/README.md) (en anglais).

## Ordinateur

Le niveau au-dessus de `/` : remonter encore (`←`, Retour arrière, `..`), l'icône en tête du chemin, ou Alt+F1, Alt+F2, `M`. Le panneau montre
le système, le dossier personnel, les disques montés ou non avec leur place libre, les partages réseau (ouverts, ou
connus par un favori), les serveurs SSH, rangés ensemble sous une seule ligne, le réseau et la corbeille. Entrée ouvre, et monte ou se connecte s'il le faut ; les boutons du
haut suivent la ligne : « Monter », « Éjecter », « Connecter », « Déconnecter », « Vider la corbeille ». Un disque
branché ou débranché apparaît ou disparaît seul. Aucune commande de fichier n'agit ici.

## Dossiers spéciaux et droits

- Au bout de la barre du chemin : « Restaurer » et « Vider » dans la corbeille, « Éjecter » sous `/run/media`, `/media` et `/mnt`, « Extraire tout » dans une archive.
- « Extraire ici » (`E`, ou Maj+Entrée sur une archive) crée toujours un dossier à côté de l'archive ; les zip Windows aux chemins en `\` sont remis en dossiers, accents compris.
- Ce qui réclame les droits administrateur les demande (`sudo`) puis reprend où il en était : ouvrir un dossier comme `/boot`, voir, éditer, copier, déplacer, renommer, créer, extraire, changer les droits, supprimer.
- Le mot de passe n'est pas gardé : il lance un second processus, sans fenêtre, qui agit pour la première. « Administrateur », au bout de la barre du chemin, le rappelle ; un clic rend les droits, comme 5 minutes sans servir ou la fermeture de la fenêtre. Une suppression redemande toujours confirmation.
- Un fichier protégé s'édite sur une copie ; une fois modifiée, la fenêtre propose de l'enregistrer à sa place, avec ses droits et son propriétaire. Ce qu'on sort d'un dossier protégé appartient à qui possède le dossier d'arrivée.

- Un dossier où un disque est monté (même plus bas) n'est ni supprimé, ni mis à la corbeille, ni déplacé vers un autre disque : son contenu partirait avec. Le message dit lequel éjecter.
- Un déplacement vers un autre disque garde les originaux jusqu'à ce que celui d'arrivée ait tout écrit. Un original modifié entre-temps, ou dont la copie est incomplète, reste en place.
- La place est vérifiée avant de copier : s'il en manque, une question le dit. Un disque qui se remplit arrête la copie au premier refus, en gardant ce qui est terminé.
- Deux copies vers la même clé USB, le même disque dur ou le même partage passent l'une après l'autre ; mettre la première en pause laisse passer la suivante.
- Coller suit toujours le presse-papiers du système : un « couper » oublié ne déplace rien si autre chose a été copié depuis.
- Ctrl+Z défait les déplacements, copies, créations, renommages, compressions, extractions et mises à la corbeille, du plus récent au plus ancien, jusqu'à la fermeture. Rien n'est détruit : ce qui avait été créé va à la corbeille, et une place reprise entre-temps n'est pas écrasée. Sur un partage, sans corbeille, une copie n'est supprimée que si elle est encore identique à son original. Une suppression définitive, un fichier remplacé, une archive modifiée ou un geste fait en administrateur ne s'annulent pas (sauf un renommage), et le message le dit.
- Une notification du bureau signale une tâche longue finie (5 s ou plus), ratée, ou qui attend une réponse, quand la fenêtre n'est pas active (`notify-send` ; réglage `notifications`).
- Un fichier ouvert depuis une archive et modifié après avoir quitté est retrouvé au lancement suivant, qui propose de mettre l'archive à jour.

## Mesurer

- `--probe` : temps de démarrage. `--frames` : images de plus de 8,3 ms et pertes de focus. `--waste` : images redessinées à l'identique, et par qui.
- `--delays` : note dans `~/.local/state/archcommander/retards.txt` l'étape où une frappe dans un terminal perd du temps (attente d'une image, programme, affichage). Des durées seulement, jamais ce qui est tapé.
- `AC_SOURCE=dossier AC_CIBLE=dossier cargo test mesure_disque -- --ignored --nocapture` : copie et suppression.
- `AC_SOURCE=dossier AC_CIBLE=dossier1:dossier2 cargo test --release mesure_fils -- --ignored --nocapture` : copie et suppression de 1 à 16 fils. Retenu : 4 vers btrfs, 8 ailleurs, un seul vers une clé USB, une carte SD, un disque à plateaux ou un partage réseau.
- `AC_PHOTO=image.jpg cargo test mesure_photo -- --ignored --nocapture` : décodage et réduction d'une photo.
- `./clean.sh` : supprime les compilations de test et d'essai en gardant de quoi relancer `./run.sh` tout de suite (`-n` : montre sans rien supprimer).

## Onglets

Tous les onglets ont la même largeur, réduite seulement quand la place manque ; la croix paraît au survol. Double-clic : dossiers favoris, ou renommer pour un terminal. Quand ils ne tiennent plus, ils défilent : flèches `‹` `›` à droite (rester appuyé continue) ou molette sur la barre. L'onglet actif revient toujours à l'écran.

Tirer un onglet le déplace, dans sa rangée ou vers l'autre panneau : les autres s'écartent et un contour en pointillés montre où il tombera. Lâché sur la liste de l'autre panneau, il se met au bout ; un terminal lâché sur un autre terminal, ou au milieu de son onglet, devient un de ses sous-onglets. Un sous-onglet se tire de même : dans sa rangée pour le ranger, vers une rangée d'onglets pour en faire un onglet, ou vers un autre terminal. Échap, ou le lâcher sur son propre panneau, le repose. Un terminal continue de tourner. Le seul onglet d'un panneau y laisse son dossier.

## Renommage multiple (Ctrl+M)

On écrit le nouveau nom et on y pose des morceaux d'un clic ; un second clic les retire. Chaque onglet montre ce que ça donne sur un des fichiers :
modèles tout prêts et derniers utilisés, partie du nom (glisser sur les lettres), compteur, date (prise de vue, fichier ou jour même), appareil et
dimensions pour les photos, piste, titre, artiste et album pour la musique. Dessous : chercher et remplacer, casse, extension, accents, espaces.

Les photos sont lues directement (EXIF, y compris HEIC et RAW courants), les vidéos et la musique par `ffprobe`. Sans date de prise de vue, celle du
fichier est prise et la ligne passe en jaune. Deux noms semblables sont numérotés. Ctrl+Z défait le tout.

Jetons, pour les écrire à la main : `[N]` `[N2:5]` `[N-4:]` `[E]` `[e]` `[P]` `[C:début:pas:chiffres]` `[prise:Y-M-D_h-m-s]` `[fichier:…]` `[jour:…]`
`[appareil]` `[objectif]` `[W]` `[H]` `[piste]` `[titre]` `[artiste]` `[album]`.

## Renommer à plusieurs curseurs

Curseurs posés à la fin des noms, avant l'extension. Flèches, Ctrl+flèches, Début, Fin, Maj pour sélectionner, Ctrl+A, Ctrl+Z / Ctrl+Y ; F2 sélectionne le nom, puis tout. Un clic place tous les curseurs au même endroit. Un compteur s'écrit avec « / », le seul signe interdit dans un nom : `/1` (1, 2, 3…), `/001`, `/100`, `/a` ou `/A` ; le résultat s'affiche à droite pendant la frappe. Si un chiffre doit suivre, un second « / » ferme le compteur : `/1/2024`. Coller autant de lignes que de noms en donne une à chacun. Entrée ou un clic ailleurs valide, Échap annule ; rien n'est renommé tant qu'un nom est en rouge.

## Licence

[MIT](LICENSE) : libre à utiliser, copier, modifier et partager, y compris au travail. Les icônes et bibliothèques venues d'autres projets gardent [leur licence](assets/icons/LICENCES.md),
toutes compatibles ; l'archive à télécharger en donne la liste dans `THIRD-PARTY.txt`.
