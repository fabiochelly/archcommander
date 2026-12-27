//! Toutes les commandes : libellé, raccourcis, et menus. L'aide est générée
//! d'ici, elle ne peut donc pas diverger des menus.

macro_rules! cmds {
    ($($id:ident $label:literal $keys:literal),* $(,)?) => {
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        pub enum Cmd { $($id),* }
        impl Cmd {
            pub const ALL: &[Cmd] = &[$(Cmd::$id),*];
            pub fn label(self) -> &'static str { match self { $(Cmd::$id => $label),* } }
            pub fn keys(self) -> &'static str { match self { $(Cmd::$id => $keys),* } }
        }
    };
}

cmds! {
    Open "Ouvrir" "Entrée",
    OpenWith "Ouvrir avec…" "Maj+Entrée · O",
    View "Voir" "F3",
    Edit "Éditer" "F4 · e",
    EditTerm "Éditer dans le terminal" "Maj+F4",
    Copy "Copier vers l'autre panneau…" "F5 · y",
    Move "Déplacer vers l'autre panneau…" "F6 · m",
    Duplicate "Dupliquer ici" "Maj+F5",
    Mkdir "Nouveau dossier…" "F7",
    Create "Créer (fichier, ou dossier/)…" "a",
    Trash "Mettre à la corbeille" "Suppr · F8 · d",
    Delete "Supprimer définitivement" "Maj+Suppr · D",
    Rename "Renommer" "F2 · r",
    MultiRename "Renommage multiple…" "Ctrl+M",
    Undo "Annuler la dernière action" "Ctrl+Z",
    RotateLeft "Faire pivoter à gauche" "",
    RotateRight "Faire pivoter à droite" "",
    Pack "Compresser…" "Alt+F5 · C",
    UnpackHere "Extraire ici, dans un dossier" "E",
    Unpack "Extraire vers l'autre panneau…" "Alt+F9 · u",
    Link "Créer un lien dans l'autre panneau" "",
    Props "Propriétés" "Alt+Entrée · i",
    Quit "Quitter" "Échap Échap",

    SelectAll "Tout sélectionner" "Ctrl+A",
    SelectNone "Tout désélectionner" "Échap",
    Invert "Inverser la sélection" "*",
    SelectMask "Sélectionner par motif…" "+",
    UnselectMask "Désélectionner par motif…" "-",
    SelectExt "Sélectionner la même extension" "Alt++",
    CompareDirs "Comparer les deux panneaux" "Maj+F2",
    ClipCopy "Copier en mémoire" "Ctrl+C · y puis Ctrl+Y",
    ClipCut "Couper en mémoire" "Ctrl+X · x",
    ClipPaste "Coller" "Ctrl+V · p",
    ClipPasteForce "Coller en écrasant" "P",
    CopyPath "Copier le chemin" "c c",
    CopyDir "Copier le chemin du dossier" "c d",
    CopyName "Copier le nom" "c f",
    CopyStem "Copier le nom sans extension" "c n",

    Find "Rechercher…" "F · Alt+F7",
    FindName "Rechercher un nom…" "s",
    FindText "Rechercher dans les fichiers…" "S",
    Seek "Aller au nom…" "/",
    Filter "Filtrer le panneau…" "f · Ctrl+S",
    Compare "Comparer deux éléments" "=",
    CompareHead "Comparer avec git, ou fusionner un conflit" "Alt+=",
    Terminal "Nouvel onglet terminal" "t",
    TerminalWindow "Terminal dans une fenêtre" "",
    RenameTab "Renommer l'onglet terminal…" "Ctrl+Maj+R · double-clic sur l'onglet",
    Shell "Commande dans un terminal…" ":",
    ShellBg "Commande en arrière-plan…" ";",
    Sync "Synchroniser (rsync)…" "R",
    Volumes "Ordinateur : disques et montages" "Alt+F1 · M",
    Network "Réseau : partages et appareils…" "Ctrl+Maj+N",
    SshNew "Nouvelle connexion SSH…" "",
    SshEdit "Modifier la connexion SSH…" "",
    AdminOff "Rendre les droits administrateur" "",
    Memory "Mémoire du système…" "Ctrl+Maj+M",
    Jobs "Tâches en cours" "W",
    Settings "Réglages…" "Ctrl+,",
    EditConfig "Modifier settings.json" "",

    Quick "Aperçu rapide" "q · Ctrl+Q",
    Map "Carte du disque" "Q",
    Hidden "Fichiers cachés" ".",
    Bars "Barres de taille" "",
    Refresh "Actualiser" "Ctrl+R",
    SortName "Trier par nom" "Ctrl+F3 · o n",
    SortExt "Trier par extension, puis nom" "Ctrl+F4 · o e",
    SortKind "Trier par type" "o t",
    SortCount "Trier par nombre de fichiers" "o f",
    SortBtime "Trier par date de création" "o b",
    SortDate "Trier par date" "Ctrl+F5 · o m",
    SortSize "Trier par taille" "Ctrl+F6 · o s",
    NewTab "Nouvel onglet" "Ctrl+T",
    CloseTab "Fermer l'onglet" "Ctrl+W · w",
    NextTab "Onglet suivant" "Ctrl+Tab · ]",
    PrevTab "Onglet précédent" "Ctrl+Maj+Tab · [",
    Swap "Échanger les panneaux" "Ctrl+U",
    SameDir "Même dossier dans l'autre panneau" "Alt+O",
    OpenOther "Ouvrir dans l'autre panneau" "Ctrl+→ · Ctrl+←",
    EvenSplit "Panneaux égaux" "",

    Up "Dossier parent" "← · h · Retour arrière",
    Enter "Entrer / ouvrir" "→ · l",
    Back "Précédent" "Alt+← · H",
    Forward "Suivant" "Alt+→ · L",
    GoPath "Aller au chemin…" "Ctrl+L",
    GoHome "Dossier personnel" "",
    GoRoot "Racine" "Ctrl+\\",
    GoTrash "Corbeille" "T",
    EmptyTrash "Vider la corbeille…" "",
    Restore "Restaurer à sa place d'origine" "",
    Eject "Éjecter le volume ou quitter le partage" "",
    UnpackAll "Extraire toute l'archive à côté" "",
    FollowLink "Suivre le lien" "Alt+L",
    Zoxide "Saut zoxide…" "z",
    Bookmarks "Dossiers favoris…" "g · Ctrl+D",
    BookmarkHere "Ajouter ce dossier aux favoris" "B · Ctrl+Maj+D",
    BookmarkAdd "Ajouter aux favoris, en choisissant la touche…" "b a",
    BookmarkEdit "Gérer les favoris…" "b e",
    BookmarkDel "Supprimer un favori…" "b d",

    Palette "Palette de commandes…" "F1 · Ctrl+P",
    Help "Raccourcis clavier" "?",
    About "À propos" "",
}

use Cmd::*;
/// Un sujet par menu, dix commandes au plus. `None` = séparateur.
pub const MENUS: &[(&str, &[Option<Cmd>])] = &[
    (
        "Fichier",
        &[
            Some(Open), Some(OpenWith), Some(View), Some(Edit), Some(EditTerm), None,
            Some(Mkdir), Some(Create), None,
            Some(Props), None,
            Some(Quit),
        ],
    ),
    (
        "Organiser",
        &[
            Some(Copy), Some(Move), Some(Duplicate), Some(Link), None,
            Some(Rename), Some(MultiRename), Some(Undo), None,
            Some(RotateLeft), Some(RotateRight),
        ],
    ),
    (
        "Presse-papiers",
        &[
            Some(ClipCopy), Some(ClipCut), Some(ClipPaste), Some(ClipPasteForce), None,
            Some(CopyPath), Some(CopyDir), Some(CopyName), Some(CopyStem),
        ],
    ),
    (
        "Corbeille",
        &[
            Some(Trash), Some(Delete), None,
            Some(GoTrash), Some(Restore), Some(EmptyTrash),
        ],
    ),
    (
        "Archives",
        &[
            Some(Pack), None,
            Some(UnpackHere), Some(Unpack), Some(UnpackAll),
        ],
    ),
    (
        "Sélection",
        &[
            Some(SelectAll), Some(SelectNone), Some(Invert), None,
            Some(SelectMask), Some(UnselectMask), Some(SelectExt),
        ],
    ),
    (
        "Rechercher, comparer",
        &[
            Some(Find), Some(FindName), Some(FindText), None,
            Some(Seek), Some(Filter), None,
            Some(Compare), Some(CompareDirs), Some(CompareHead), Some(Sync),
        ],
    ),
    (
        "Aller",
        &[
            Some(Up), Some(Enter), Some(Back), Some(Forward), None,
            Some(GoPath), Some(GoHome), Some(GoRoot), Some(FollowLink), Some(Zoxide),
        ],
    ),
    (
        "Favoris",
        &[
            Some(Bookmarks), None,
            Some(BookmarkHere), Some(BookmarkAdd), None,
            Some(BookmarkDel), Some(BookmarkEdit),
        ],
    ),
    (
        "Onglets et panneaux",
        &[
            Some(NewTab), Some(CloseTab), Some(NextTab), Some(PrevTab), None,
            Some(Swap), Some(SameDir), Some(OpenOther), Some(EvenSplit),
        ],
    ),
    (
        "Affichage",
        &[
            Some(Quick), Some(Map), Some(Hidden), Some(Bars), None,
            Some(Refresh),
        ],
    ),
    (
        "Tri",
        &[
            Some(SortName), Some(SortExt), Some(SortKind), None,
            Some(SortSize), Some(SortCount), None,
            Some(SortDate), Some(SortBtime),
        ],
    ),
    (
        "Terminal",
        &[
            Some(Terminal), Some(RenameTab), Some(TerminalWindow), None,
            Some(Shell), Some(ShellBg),
        ],
    ),
    (
        "Outils",
        &[
            Some(Network), Some(Volumes), Some(Eject), None,
            Some(SshNew), Some(SshEdit), None,
            Some(Memory), Some(Jobs), Some(AdminOff), None,
            Some(Settings), Some(EditConfig),
        ],
    ),
    (
        "Aide",
        &[
            Some(Palette), Some(Help), Some(About),
        ],
    ),
];

/// Menus précédés d'un trait : fichiers, puis choisir, se déplacer, le reste.
pub const SPLITS: &[&str] = &["Sélection", "Aller", "Terminal"];

pub const CONTEXT: &[Option<Cmd>] = &[
    Some(Open), Some(OpenWith), Some(View), Some(Edit), None,
    Some(Copy), Some(Move), Some(ClipCopy), Some(ClipCut), Some(ClipPaste), None,
    Some(Rename), Some(Pack), Some(UnpackHere), Some(CopyPath), None,
    Some(Terminal), Some(Props), None, Some(Trash),
];

/// Clic droit sur un JPEG ou un PNG.
pub const CONTEXT_IMAGE: &[Option<Cmd>] = &[
    Some(Open), Some(OpenWith), Some(View), Some(Edit), None,
    Some(RotateLeft), Some(RotateRight), None,
    Some(Copy), Some(Move), Some(ClipCopy), Some(ClipCut), Some(ClipPaste), None,
    Some(Rename), Some(Pack), Some(CopyPath), None,
    Some(Terminal), Some(Props), None, Some(Trash),
];

/// Clic droit dans « Ordinateur ».
pub const CONTEXT_PLACES: &[Option<Cmd>] = &[Some(Open), Some(Eject), None, Some(SshNew), Some(SshEdit), None, Some(Network), Some(Refresh)];

impl Cmd {
    /// Icône Codicon (celles de VS Code), prise dans une police Nerd.
    pub fn icon(self) -> Option<char> {
        Some(match self {
            Open | Enter => '\u{eaf7}',
            OpenWith => '\u{eb14}',
            View => '\u{ea70}',
            Edit => '\u{ea73}',
            EditTerm | Terminal | TerminalWindow => '\u{ea85}',
            Copy | OpenOther => '\u{eb56}',
            Move => '\u{eae0}',
            Duplicate => '\u{eaf0}',
            Mkdir => '\u{ea80}',
            Create => '\u{ea7f}',
            Trash | GoTrash | EmptyTrash => '\u{ea81}',
            Delete => '\u{ea87}',
            Rename | RenameTab => '\u{ea93}',
            MultiRename => '\u{eb3c}',
            Undo | Restore => '\u{eae2}',
            RotateLeft => '\u{f0e2}',
            RotateRight => '\u{f01e}',
            Pack => '\u{eaef}',
            Unpack | UnpackHere | UnpackAll => '\u{ea98}',
            Link | FollowLink => '\u{eb15}',
            Props | About => '\u{ea74}',
            Quit => '\u{ea6e}',
            SelectAll => '\u{eab3}',
            SelectNone => '\u{eabf}',
            Invert => '\u{eac6}',
            SelectMask | UnselectMask => '\u{eb38}',
            SelectExt => '\u{ea66}',
            CompareDirs | Compare | CompareHead => '\u{eae1}',
            ClipCopy | CopyPath | CopyDir | CopyName | CopyStem => '\u{ebcc}',
            ClipCut => '\u{f0c4}',
            ClipPaste | ClipPasteForce => '\u{eac0}',
            Find | FindName => '\u{ea6d}',
            FindText => '\u{ea94}',
            Seek => '\u{ebf8}',
            Filter => '\u{eaf1}',
            Shell | ShellBg => '\u{ea86}',
            Sync => '\u{ea77}',
            Volumes | Eject => '\u{eace}',
            SshNew => '\u{ea60}',
            SshEdit => '\u{ea73}',
            Network => '\u{ebaa}',
            AdminOff => '\u{ea75}',
            Memory => '\u{f035b}',
            Jobs => '\u{eb31}',
            SortSize | Bars => '\u{eb03}',
            Settings => '\u{eb51}',
            EditConfig => '\u{eaf8}',
            Quick => '\u{eb28}',
            Map => '\u{ec05}',
            Hidden => '\u{eae7}',
            Refresh => '\u{eb37}',
            SortName => '\u{eab1}',
            SortExt => '\u{eb69}',
            SortKind => '\u{eb63}',
            SortCount => '\u{eb16}',
            SortDate => '\u{ea82}',
            SortBtime => '\u{eab0}',
            NewTab => '\u{ea60}',
            CloseTab => '\u{eab8}',
            NextTab | Forward => '\u{ea9c}',
            PrevTab | Back => '\u{ea9b}',
            Swap => '\u{ebcb}',
            SameDir | EvenSplit => '\u{eb23}',
            Up => '\u{eaa1}',
            GoPath => '\u{eb20}',
            GoHome => '\u{eb06}',
            GoRoot => '\u{eb50}',
            Zoxide => '\u{eb44}',
            Bookmarks | BookmarkHere | BookmarkAdd | BookmarkDel => '\u{eaa5}',
            BookmarkEdit => '\u{eb51}',
            Palette => '\u{ea6d}',
            Help => '\u{ea65}',
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Chaque commande est dans un menu et un seul, et aucun menu n'est trop long.
    #[test]
    fn menus() {
        for c in Cmd::ALL {
            assert_eq!(MENUS.iter().flat_map(|m| m.1).filter(|x| **x == Some(*c)).count(), 1, "{c:?}");
        }
        for (n, v) in MENUS {
            assert!(v.iter().flatten().count() <= 10, "{n}");
        }
        assert!(SPLITS.iter().all(|s| MENUS.iter().any(|m| m.0 == *s)));
    }
}
