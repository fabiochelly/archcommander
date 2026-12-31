//! Toutes les commandes : libellé, raccourcis, et menus. L'aide est générée
//! d'ici, elle ne peut donc pas diverger des menus.

macro_rules! cmds {
    ($($id:ident $label:literal $keys:literal),* $(,)?) => {
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        pub enum Cmd { $($id),* }
        impl Cmd {
            pub const ALL: &[Cmd] = &[$(Cmd::$id),*];
            /// Son nom, le même dans toutes les langues : pour l'enregistrer.
            pub fn name(self) -> &'static str { match self { $(Cmd::$id => stringify!($id)),* } }
            pub fn named(s: &str) -> Option<Cmd> { match s { $(stringify!($id) => Some(Cmd::$id),)* _ => None } }
            pub fn label(self) -> &'static str { match self { $(Cmd::$id => tr!($label)),* } }
            pub fn keys(self) -> &'static str { match self { $(Cmd::$id => tr!($keys)),* } }
        }
    };
}

cmds! {
    Open "Open" "Enter",
    OpenWith "Open with…" "Shift+Enter · O",
    View "View" "F3",
    Edit "Edit" "F4 · e",
    EditTerm "Edit in the terminal" "Shift+F4",
    Copy "Copy to the other panel…" "F5 · y",
    Move "Move to the other panel…" "F6 · m",
    Duplicate "Duplicate here" "Shift+F5",
    Mkdir "New folder…" "F7",
    Create "Create (file, or folder/)…" "a",
    Trash "Move to trash" "Del · F8 · d",
    Delete "Delete permanently" "Shift+Del · D",
    Rename "Rename" "F2 · r",
    MultiRename "Multi-rename…" "Ctrl+M",
    Undo "Undo the last action" "Ctrl+Z",
    RotateLeft "Rotate left" "",
    RotateRight "Rotate right" "",
    Pack "Compress…" "Alt+F5 · C",
    UnpackHere "Extract here, into a folder" "E",
    Unpack "Extract to the other panel…" "Alt+F9 · u",
    Link "Create a link in the other panel" "",
    Props "Properties" "Alt+Enter · i",
    Quit "Quit" "Esc Esc",

    SelectAll "Select all" "Ctrl+A",
    SelectNone "Deselect all" "Esc",
    Invert "Invert selection" "*",
    SelectMask "Select by pattern…" "+",
    UnselectMask "Deselect by pattern…" "-",
    SelectExt "Select the same extension" "Alt++",
    CompareDirs "Compare the two panels" "Shift+F2",
    ClipCopy "Copy to memory" "Ctrl+C · y then Ctrl+Y",
    ClipCut "Cut to memory" "Ctrl+X · x",
    ClipPaste "Paste" "Ctrl+V · p",
    ClipPasteForce "Paste, overwriting" "P",
    CopyPath "Copy path" "c c",
    CopyDir "Copy folder path" "c d",
    CopyName "Copy name" "c f",
    CopyStem "Copy name without extension" "c n",

    Find "Search…" "F · Alt+F7",
    FindName "Search for a name…" "s",
    FindText "Search in files…" "S",
    Seek "Go to name…" "/",
    Filter "Filter the panel…" "f · Ctrl+S",
    Compare "Compare two items" "=",
    CompareHead "Compare with git, or merge a conflict" "Alt+=",
    Terminal "New terminal tab" "t",
    TermHere "New terminal in this tab" "Ctrl+Shift+T",
    NextTerm "Next terminal in the tab" "Ctrl+Shift+↓",
    PrevTerm "Previous terminal in the tab" "Ctrl+Shift+↑",
    TermJoin "Merge into the neighboring terminal tab" "",
    TermSplit "Move this terminal to its own tab" "",
    TerminalWindow "Terminal in a window" "",
    RenameTab "Rename the terminal tab…" "Ctrl+Shift+R · double-click the tab",
    Shell "Command in a terminal…" ":",
    ShellBg "Background command…" ";",
    Sync "Synchronize (rsync)…" "R",
    Volumes "Computer: disks and mounts" "Alt+F1 · M",
    Network "Network: shares and devices…" "Ctrl+Shift+N",
    SshNew "New SSH connection…" "",
    SshEdit "Edit the SSH connection…" "",
    SshClone "Clone the SSH connection…" "",
    AdminOff "Give up administrator rights" "",
    Memory "System memory…" "Ctrl+Shift+M",
    Jobs "Running tasks" "W",
    Settings "Settings…" "Ctrl+,",
    EditConfig "Edit settings.json" "",

    Quick "Quick preview" "q · Ctrl+Q",
    Map "Disk map" "Q",
    Hidden "Hidden files" ".",
    Bars "Size bars" "",
    Toolbar "Toolbar" "",
    Arrange "Arrange the toolbars…" "",
    Refresh "Refresh" "Ctrl+R",
    SortName "Sort by name" "Ctrl+F3 · o n",
    SortExt "Sort by extension, then name" "Ctrl+F4 · o e",
    SortKind "Sort by type" "o t",
    SortCount "Sort by number of files" "o f",
    SortBtime "Sort by creation date" "o b",
    SortDate "Sort by date" "Ctrl+F5 · o m",
    SortSize "Sort by size" "Ctrl+F6 · o s",
    NewTab "New tab" "Ctrl+T",
    CloseTab "Close tab" "Ctrl+W · w",
    NextTab "Next tab" "Ctrl+Tab · ]",
    PrevTab "Previous tab" "Ctrl+Shift+Tab · [",
    Swap "Swap panels" "Ctrl+U",
    SameDir "Same folder in the other panel" "Alt+O",
    OpenOther "Open in the other panel" "Ctrl+→ · Ctrl+←",
    EvenSplit "Equal panels" "",

    Up "Parent folder" "← · h · Backspace",
    Enter "Enter / open" "→ · l",
    Back "Back" "Alt+← · H",
    Forward "Forward" "Alt+→ · L",
    GoPath "Go to path…" "Ctrl+L",
    GoHome "Home folder" "",
    GoRoot "Root" "Ctrl+\\",
    GoTrash "Trash" "T",
    EmptyTrash "Empty the trash…" "",
    Restore "Restore to its original place" "",
    Eject "Eject the volume or leave the share" "",
    UnpackAll "Extract the whole archive next to it" "",
    FollowLink "Follow the link" "Alt+L",
    Zoxide "zoxide jump…" "z",
    Bookmarks "Favorite folders…" "g · Ctrl+D",
    BookmarkHere "Add this folder to favorites" "B · Ctrl+Shift+D",
    BookmarkAdd "Add to favorites, choosing the key…" "b a",
    BookmarkEdit "Manage favorites…" "b e",
    BookmarkDel "Delete a favorite…" "b d",

    Palette "Command palette…" "F1 · Ctrl+P",
    Help "Keyboard shortcuts" "?",
    About "About" "",
}

use i18n::{tr, tr_noop};
use Cmd::*;
/// Un sujet par menu, dix commandes au plus. `None` = séparateur.
pub const MENUS: &[(&str, &[Option<Cmd>])] = &[
    (
        tr_noop!("File"),
        &[
            Some(Open), Some(OpenWith), Some(View), Some(Edit), Some(EditTerm), None,
            Some(Mkdir), Some(Create), None,
            Some(Props), None,
            Some(Quit),
        ],
    ),
    (
        tr_noop!("Organize"),
        &[
            Some(Copy), Some(Move), Some(Duplicate), Some(Link), None,
            Some(Rename), Some(MultiRename), Some(Undo), None,
            Some(RotateLeft), Some(RotateRight),
        ],
    ),
    (
        tr_noop!("Clipboard"),
        &[
            Some(ClipCopy), Some(ClipCut), Some(ClipPaste), Some(ClipPasteForce), None,
            Some(CopyPath), Some(CopyDir), Some(CopyName), Some(CopyStem),
        ],
    ),
    (
        tr_noop!("Trash"),
        &[
            Some(Trash), Some(Delete), None,
            Some(GoTrash), Some(Restore), Some(EmptyTrash),
        ],
    ),
    (
        tr_noop!("Archives"),
        &[
            Some(Pack), None,
            Some(UnpackHere), Some(Unpack), Some(UnpackAll),
        ],
    ),
    (
        tr_noop!("Selection"),
        &[
            Some(SelectAll), Some(SelectNone), Some(Invert), None,
            Some(SelectMask), Some(UnselectMask), Some(SelectExt),
        ],
    ),
    (
        tr_noop!("Search, compare"),
        &[
            Some(Find), Some(FindName), Some(FindText), None,
            Some(Seek), Some(Filter), None,
            Some(Compare), Some(CompareDirs), Some(CompareHead), Some(Sync),
        ],
    ),
    (
        tr_noop!("Go"),
        &[
            Some(Up), Some(Enter), Some(Back), Some(Forward), None,
            Some(GoPath), Some(GoHome), Some(GoRoot), Some(Volumes), Some(FollowLink), Some(Zoxide),
        ],
    ),
    (
        tr_noop!("Favorites"),
        &[
            Some(Bookmarks), None,
            Some(BookmarkHere), Some(BookmarkAdd), None,
            Some(BookmarkDel), Some(BookmarkEdit),
        ],
    ),
    (
        tr_noop!("Tabs and panels"),
        &[
            Some(NewTab), Some(CloseTab), Some(NextTab), Some(PrevTab), None,
            Some(Swap), Some(SameDir), Some(OpenOther), Some(EvenSplit),
        ],
    ),
    (
        tr_noop!("Display"),
        &[
            Some(Quick), Some(Map), Some(Hidden), Some(Bars), Some(Toolbar), Some(Arrange), None,
            Some(Refresh),
        ],
    ),
    (
        tr_noop!("Sorting"),
        &[
            Some(SortName), Some(SortExt), Some(SortKind), None,
            Some(SortSize), Some(SortCount), None,
            Some(SortDate), Some(SortBtime),
        ],
    ),
    (
        tr_noop!("Terminal"),
        &[
            Some(Terminal), Some(TermHere), Some(RenameTab), Some(TerminalWindow), None,
            Some(NextTerm), Some(PrevTerm), Some(TermJoin), Some(TermSplit), None,
            Some(Shell), Some(ShellBg),
        ],
    ),
    (
        tr_noop!("Tools"),
        &[
            Some(Network), Some(Eject), None,
            Some(SshNew), Some(SshEdit), Some(SshClone), None,
            Some(Memory), Some(Jobs), Some(AdminOff), None,
            Some(Settings), Some(EditConfig),
        ],
    ),
    (
        tr_noop!("Help"),
        &[
            Some(Palette), Some(Help), Some(About),
        ],
    ),
];

/// Menus précédés d'un trait : fichiers, puis choisir, se déplacer, le reste.
pub const SPLITS: &[&str] = &[tr_noop!("Selection"), tr_noop!("Go"), tr_noop!("Terminal")];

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
pub const CONTEXT_PLACES: &[Option<Cmd>] = &[Some(Open), Some(Eject), None, Some(SshNew), Some(SshEdit), Some(SshClone), None, Some(Network), Some(Refresh)];

/// Ce que fait une commande au fond ; sa couleur le dit avant son nom.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Family {
    /// Aller quelque part, ouvrir, regarder.
    Go,
    /// Faire apparaître, ou revenir.
    Create,
    /// Porter ailleurs, sans rien abîmer.
    Carry,
    /// Modifier ce qui existe.
    Change,
    /// Retirer, écraser, fermer.
    Remove,
    /// Chercher, choisir, comparer.
    Find,
    /// Terminaux, disques, réseau, tâches.
    System,
    /// Seulement la présentation : rien ne change sur le disque.
    Show,
}

impl Family {
    /// Prises au thème, pour rester dans ses tons.
    pub fn color(self, th: &crate::theme::Theme) -> egui::Color32 {
        match self {
            Family::Go => th.accent,
            Family::Create => th.green,
            Family::Carry => th.cyan,
            Family::Change => th.yellow,
            Family::Remove => th.red,
            Family::Find => th.magenta,
            Family::System => th.orange,
            Family::Show => crate::theme::mix(th.accent, th.text, 0.7),
        }
    }
}

impl Cmd {
    /// Sans cas général : une nouvelle commande doit choisir sa famille.
    pub fn family(self) -> Family {
        match self {
            Open | OpenWith | View | Up | Enter | Back | Forward | GoPath | GoHome | GoRoot | GoTrash | FollowLink | Zoxide | Bookmarks | NextTab | PrevTab | NextTerm | PrevTerm | SameDir | OpenOther => Family::Go,
            Mkdir | Create | Duplicate | Link | Undo | Restore | NewTab | BookmarkHere | BookmarkAdd | SshNew | SshClone => Family::Create,
            Copy | Move | ClipCopy | ClipCut | ClipPaste | CopyPath | CopyDir | CopyName | CopyStem | Pack | UnpackHere | Unpack | UnpackAll | Sync => Family::Carry,
            Edit | EditTerm | Rename | MultiRename | RotateLeft | RotateRight | RenameTab | SshEdit | BookmarkEdit | EditConfig => Family::Change,
            Trash | Delete | EmptyTrash | ClipPasteForce | CloseTab | BookmarkDel | Quit => Family::Remove,
            Find | FindName | FindText | Seek | Filter | Compare | CompareDirs | CompareHead | SelectAll | SelectNone | Invert | SelectMask | UnselectMask | SelectExt => Family::Find,
            Terminal | TermHere | TermJoin | TermSplit | TerminalWindow | Shell | ShellBg | Volumes | Eject | Network | AdminOff | Memory | Jobs => Family::System,
            Props | Quick | Map | Hidden | Bars | Toolbar | Arrange | Refresh | SortName | SortExt | SortKind | SortCount | SortBtime | SortDate | SortSize | Swap | EvenSplit | Settings | Palette | Help | About => Family::Show,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noms() {
        assert!(Cmd::ALL.iter().all(|c| Cmd::named(c.name()) == Some(*c)));
    }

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
