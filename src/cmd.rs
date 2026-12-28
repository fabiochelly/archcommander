//! Toutes les commandes : libellé, raccourcis, et menus. L'aide est générée
//! d'ici, elle ne peut donc pas diverger des menus.

macro_rules! cmds {
    ($($id:ident $label:literal $keys:literal),* $(,)?) => {
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        pub enum Cmd { $($id),* }
        impl Cmd {
            pub const ALL: &[Cmd] = &[$(Cmd::$id),*];
            pub fn label(self) -> &'static str { match self { $(Cmd::$id => tr!($label)),* } }
            fn linux_keys(self) -> &'static str { match self { $(Cmd::$id => tr!($keys)),* } }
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
    TerminalWindow "Terminal in a window" "",
    RenameTab "Rename the terminal tab…" "Ctrl+Shift+R · double-click the tab",
    Shell "Command in a terminal…" ":",
    ShellBg "Background command…" ";",
    Sync "Synchronize (rsync)…" "R",
    Volumes "Computer: disks and mounts" "Alt+F1 · M",
    Network "Network: shares and devices…" "Ctrl+Shift+N",
    SshNew "New SSH connection…" "",
    SshEdit "Edit the SSH connection…" "",
    AdminOff "Give up administrator rights" "",
    Memory "System memory…" "Ctrl+Shift+M",
    Jobs "Running tasks" "W",
    Settings "Settings…" "Ctrl+,",
    EditConfig "Edit settings.json" "",

    Quick "Quick preview" "q · Ctrl+Q",
    Map "Disk map" "Q",
    Hidden "Hidden files" ".",
    Bars "Size bars" "",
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
            Some(GoPath), Some(GoHome), Some(GoRoot), Some(FollowLink), Some(Zoxide),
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
            Some(Quick), Some(Map), Some(Hidden), Some(Bars), None,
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
            Some(Terminal), Some(RenameTab), Some(TerminalWindow), None,
            Some(Shell), Some(ShellBg),
        ],
    ),
    (
        tr_noop!("Tools"),
        &[
            Some(Network), Some(Volumes), Some(Eject), None,
            Some(SshNew), Some(SshEdit), None,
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
pub const CONTEXT_PLACES: &[Option<Cmd>] = &[Some(Open), Some(Eject), None, Some(SshNew), Some(SshEdit), None, Some(Network), Some(Refresh)];

impl Cmd {
    pub fn keys(self) -> &'static str {
        #[cfg(target_os = "macos")]
        return crate::mac::shown(self.linux_keys());
        #[cfg(not(target_os = "macos"))]
        self.linux_keys()
    }

    /// Existe sur ce système : la version macOS n'a ni mémoire, ni réseau, ni SSH.
    pub const fn here(self) -> bool {
        !cfg!(target_os = "macos") || !matches!(self, Memory | Network | SshNew | SshEdit)
    }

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
