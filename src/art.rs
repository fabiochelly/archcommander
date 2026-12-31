//! Les icônes des commandes, dessinées pour ArchCommander : une forme de base,
//! dans la couleur de la famille, et parfois un signe en bas à droite, dans la
//! couleur de ce qu'il fait. « Dossier » et « + » font « Nouveau dossier ».
//! Grille de 20, traits de 1,4 : toutes ont le même poids.

use crate::cmd::{Cmd, Family};
use crate::flair::legible;
use crate::theme::Theme;
use egui::{pos2, Color32, ColorImage, Id, Painter, Pos2, Rect, TextureHandle, TextureOptions};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

macro_rules! shapes {
    ($t:ident: $($v:ident $f:literal $l:literal),* $(,)?) => {
        #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
        pub enum $t { $($v),* }
        impl $t {
            /// Tracés remplis en transparence, et tracés au trait seul.
            fn paths(self) -> (&'static str, &'static str) { match self { $($t::$v => ($f, $l)),* } }
        }
    };
}

shapes! { Base:
    Folder "M2.5 5.6C2.5 4.7 3.2 4 4.1 4H7.2L9.2 6H15.9C16.8 6 17.5 6.7 17.5 7.6V14.4C17.5 15.3 16.8 16 15.9 16H4.1C3.2 16 2.5 15.3 2.5 14.4Z" "",
    Opened "M5.6 9H18L15.6 16H3.2Z" "M3 15.6C2.7 15.3 2.5 14.9 2.5 14.4V5.6C2.5 4.7 3.2 4 4.1 4H7.2L9.2 6H14.2C15.1 6 15.8 6.7 15.8 7.6V9",
    File "M11.5 2.5H6C5.2 2.5 4.5 3.2 4.5 4V16C4.5 16.8 5.2 17.5 6 17.5H14C14.8 17.5 15.5 16.8 15.5 16V6.5Z" "M11.5 2.5V6.5H15.5",
    Written "M11.5 2.5H6C5.2 2.5 4.5 3.2 4.5 4V16C4.5 16.8 5.2 17.5 6 17.5H14C14.8 17.5 15.5 16.8 15.5 16V6.5Z" "M7.3 7H9.5M7.3 10H12.7M7.3 13H10",
    Sheets "M7 9C7 7.9 7.9 7 9 7H15.5C16.6 7 17.5 7.9 17.5 9V15.5C17.5 16.6 16.6 17.5 15.5 17.5H9C7.9 17.5 7 16.6 7 15.5Z" "M13 4.2C12.8 3.2 12 2.5 11 2.5H4.5C3.4 2.5 2.5 3.4 2.5 4.5V11C2.5 12 3.2 12.8 4.2 13",
    Board "M5.5 4H14.5C15.6 4 16.5 4.9 16.5 6V15.5C16.5 16.6 15.6 17.5 14.5 17.5H5.5C4.4 17.5 3.5 16.6 3.5 15.5V6C3.5 4.9 4.4 4 5.5 4Z" "M8.2 2.4H11.8C12.5 2.4 13 2.9 13 3.6V4.6C13 5.3 12.5 5.8 11.8 5.8H8.2C7.5 5.8 7 5.3 7 4.6V3.6C7 2.9 7.5 2.4 8.2 2.4ZM6.8 9.5H13.2M6.8 12.8H10.5",
    Bin "M4.8 5.5L5.6 15.9C5.7 16.8 6.4 17.5 7.3 17.5H12.7C13.6 17.5 14.3 16.8 14.4 15.9L15.2 5.5Z" "M3 5.5H17M7.5 5.5V3.8C7.5 3.1 8 2.6 8.7 2.6H11.3C12 2.6 12.5 3.1 12.5 3.8V5.5M8.4 9V13.8M11.6 9V13.8",
    Tab "M4.3 16.5V6.7C4.3 5.2 5.5 4 7 4H13C14.5 4 15.7 5.2 15.7 6.7V16.5Z" "M1.8 16.5H18.2",
    Screen "M4.7 3.5H15.3C16.5 3.5 17.5 4.5 17.5 5.7V14.3C17.5 15.5 16.5 16.5 15.3 16.5H4.7C3.5 16.5 2.5 15.5 2.5 14.3V5.7C2.5 4.5 3.5 3.5 4.7 3.5Z" "M5.8 7.3L8.4 9.9L5.8 12.5M10.4 12.6H14",
    Prompt "" "M3.5 4.8L8.7 10L3.5 15.2M10.8 15.4H16.8",
    Star "M10 2.6L12.3 7.3L17.4 8L13.7 11.6L14.6 16.7L10 14.3L5.4 16.7L6.3 11.6L2.6 8L7.7 7.3Z" "",
    Chain "" "M8.6 11.4C9.9 12.7 11.9 12.7 13.1 11.4L16.2 8.3C17.4 7.1 17.4 5.1 16.2 3.9C14.9 2.6 12.9 2.6 11.7 3.9L10.4 5.1M11.4 8.6C10.1 7.3 8.1 7.3 6.9 8.6L3.8 11.7C2.6 12.9 2.6 14.9 3.8 16.1C5.1 17.4 7.1 17.4 8.3 16.1L9.6 14.9",
    Server "M4.1 3.4H15.9C16.8 3.4 17.5 4.1 17.5 5V7.5C17.5 8.4 16.8 9.1 15.9 9.1H4.1C3.2 9.1 2.5 8.4 2.5 7.5V5C2.5 4.1 3.2 3.4 4.1 3.4ZM4.1 10.9H15.9C16.8 10.9 17.5 11.6 17.5 12.5V15C17.5 15.9 16.8 16.6 15.9 16.6H4.1C3.2 16.6 2.5 15.9 2.5 15V12.5C2.5 11.6 3.2 10.9 4.1 10.9Z" "M5.6 6.25H5.7M8.2 6.25H8.3M5.6 13.75H5.7M8.2 13.75H8.3",
    Lens "M8.7 3A5.7 5.7 0 1 0 8.7 14.4A5.7 5.7 0 1 0 8.7 3Z" "M12.9 12.9L17.3 17.3",
    LensName "M8.7 3A5.7 5.7 0 1 0 8.7 14.4A5.7 5.7 0 1 0 8.7 3Z" "M12.9 12.9L17.3 17.3M6.6 6.8H10.8M8.7 6.8V11",
    Crate "M3.8 7.5H16.2V14.7C16.2 15.7 15.4 16.5 14.4 16.5H5.6C4.6 16.5 3.8 15.7 3.8 14.7Z" "M3.7 3.5H16.3C17 3.5 17.5 4 17.5 4.7V6.3C17.5 7 17 7.5 16.3 7.5H3.7C3 7.5 2.5 7 2.5 6.3V4.7C2.5 4 3 3.5 3.7 3.5ZM8.2 10.6H11.8",
    Pen "M3.2 16.8L4.1 13L13.3 3.8C14 3.1 15.2 3.1 16 3.9C16.8 4.7 16.9 5.9 16.2 6.6L7 15.9Z" "M11.6 5.5L14.5 8.4",
    Field "M11.4 5H4.5C3.4 5 2.5 5.9 2.5 7V13C2.5 14.1 3.4 15 4.5 15H11.4Z" "M14.5 3V17M12.6 2.8C13.6 2.8 14.5 3 14.5 4C14.5 3 15.4 2.8 16.4 2.8M12.6 17.2C13.6 17.2 14.5 17 14.5 16C14.5 17 15.4 17.2 16.4 17.2M5.2 8H8.8M7 8V12",
    Fields "M3.9 2.8H10.6C11.4 2.8 12 3.4 12 4.2V7C12 7.8 11.4 8.4 10.6 8.4H3.9C3.1 8.4 2.5 7.8 2.5 7V4.2C2.5 3.4 3.1 2.8 3.9 2.8ZM3.9 11.6H10.6C11.4 11.6 12 12.2 12 13V15.8C12 16.6 11.4 17.2 10.6 17.2H3.9C3.1 17.2 2.5 16.6 2.5 15.8V13C2.5 12.2 3.1 11.6 3.9 11.6Z" "M15.6 3V17M13.9 2.8C14.8 2.8 15.6 3 15.6 4C15.6 3 16.4 2.8 17.3 2.8M13.9 17.2C14.8 17.2 15.6 17 15.6 16C15.6 17 16.4 17.2 17.3 17.2M5 5.6H8.2M5 14.4H8.2",
    Scissors "M5.2 2.8A2.4 2.4 0 1 0 5.2 7.6A2.4 2.4 0 1 0 5.2 2.8ZM5.2 12.4A2.4 2.4 0 1 0 5.2 17.2A2.4 2.4 0 1 0 5.2 12.4Z" "M7.1 6.7L16.8 15.4M7.1 13.3L16.8 4.6",
    ArrowLeft "" "M16.5 10H3.8M9 4.8L3.8 10L9 15.2",
    ArrowRight "" "M3.5 10H16.2M11 4.8L16.2 10L11 15.2",
    Into "M10.5 3.5H14.8C16.2 3.5 17.3 4.6 17.3 6V14C17.3 15.4 16.2 16.5 14.8 16.5H10.5Z" "M2.5 10H13M9.8 6.8L13 10L9.8 13.2",
    House "M4.7 7.7V15.2C4.7 16 5.3 16.6 6.1 16.6H13.9C14.7 16.6 15.3 16 15.3 15.2V7.7L10 3Z" "M2.7 9.5L10 3L17.3 9.5M8.1 16.6V11.9H11.9V16.6",
    Address "M4.7 5H15.3C16.5 5 17.5 6 17.5 7.2V12.8C17.5 14 16.5 15 15.3 15H4.7C3.5 15 2.5 14 2.5 12.8V7.2C2.5 6 3.5 5 4.7 5Z" "M7.8 7.7L5.8 12.3M10.2 12.3H14",
    Tree "M8.7 2.8H11.3C12 2.8 12.5 3.3 12.5 4V6C12.5 6.7 12 7.2 11.3 7.2H8.7C8 7.2 7.5 6.7 7.5 6V4C7.5 3.3 8 2.8 8.7 2.8Z" "M10 7.2V10M5 12.8V11.5C5 10.7 5.7 10 6.5 10H13.5C14.3 10 15 10.7 15 11.5V12.8M3.7 12.8H6.3C7 12.8 7.5 13.3 7.5 14V16C7.5 16.7 7 17.2 6.3 17.2H3.7C3 17.2 2.5 16.7 2.5 16V14C2.5 13.3 3 12.8 3.7 12.8ZM13.7 12.8H16.3C17 12.8 17.5 13.3 17.5 14V16C17.5 16.7 17 17.2 16.3 17.2H13.7C13 17.2 12.5 16.7 12.5 16V14C12.5 13.3 13 12.8 13.7 12.8Z",
    Eye "M2 10C3.9 6.5 6.7 4.7 10 4.7C13.3 4.7 16.1 6.5 18 10C16.1 13.5 13.3 15.3 10 15.3C6.7 15.3 3.9 13.5 2 10Z" "M10 7.4A2.6 2.6 0 1 0 10 12.6A2.6 2.6 0 1 0 10 7.4Z",
    EyeOff "M2 10C3.9 6.5 6.7 4.7 10 4.7C13.3 4.7 16.1 6.5 18 10C16.1 13.5 13.3 15.3 10 15.3C6.7 15.3 3.9 13.5 2 10Z" "M10 7.4A2.6 2.6 0 1 0 10 12.6A2.6 2.6 0 1 0 10 7.4ZM4.2 16.6L15.8 3.4",
    Panels "M4.3 3.5H7.3C8.3 3.5 9.1 4.3 9.1 5.3V14.7C9.1 15.7 8.3 16.5 7.3 16.5H4.3C3.3 16.5 2.5 15.7 2.5 14.7V5.3C2.5 4.3 3.3 3.5 4.3 3.5Z" "M12.7 3.5H15.7C16.7 3.5 17.5 4.3 17.5 5.3V14.7C17.5 15.7 16.7 16.5 15.7 16.5H12.7C11.7 16.5 10.9 15.7 10.9 14.7V5.3C10.9 4.3 11.7 3.5 12.7 3.5Z",
    Even "M4.7 3.5H15.3C16.5 3.5 17.5 4.5 17.5 5.7V14.3C17.5 15.5 16.5 16.5 15.3 16.5H4.7C3.5 16.5 2.5 15.5 2.5 14.3V5.7C2.5 4.5 3.5 3.5 4.7 3.5Z" "M10 3.5V16.5M7.2 8L5.2 10L7.2 12M12.8 8L14.8 10L12.8 12",
    Swap "" "M3 6.4H16.6M13.8 3.6L16.6 6.4L13.8 9.2M17 13.6H3.4M6.2 10.8L3.4 13.6L6.2 16.4",
    Undo "" "M7 3.8L3.2 7.6L7 11.4M3.6 7.6H11.8C14.6 7.6 16.8 9.6 16.8 12C16.8 14.5 14.6 16.4 11.8 16.4H7",
    TurnLeft "M8 8.4H12V12.4H8Z" "M4.5 6.6A6.8 6.8 0 1 1 3.3 11.5M4 3V6.9H7.9",
    TurnRight "M8 8.4H12V12.4H8Z" "M15.5 6.6A6.8 6.8 0 1 0 16.7 11.5M16 3V6.9H12.1",
    Refresh "" "M15.5 6.6A6.7 6.7 0 1 0 16.7 10.8M16 3V6.9H12.1",
    Cycle "" "M3.4 9A6.7 6.7 0 0 1 15.5 6.4M15.9 2.9V6.7H12.1M16.6 11A6.7 6.7 0 0 1 4.5 13.6M4.1 17.1V13.3H7.9",
    Power "" "M6 5.4A6.6 6.6 0 1 0 14 5.4M10 2.5V9.5",
    Versus "M7.4 4H4.5C3.4 4 2.5 4.9 2.5 6V14C2.5 15.1 3.4 16 4.5 16H7.4Z" "M10 2.3V17.7M12.6 4H15.5C16.6 4 17.5 4.9 17.5 6V14C17.5 15.1 16.6 16 15.5 16H12.6",
    Branch "M5.5 2.8A2 2 0 1 0 5.5 6.8A2 2 0 1 0 5.5 2.8ZM5.5 13.2A2 2 0 1 0 5.5 17.2A2 2 0 1 0 5.5 13.2ZM14.5 4.4A2 2 0 1 0 14.5 8.4A2 2 0 1 0 14.5 4.4Z" "M5.5 6.8V13.2M14.5 8.4C14.5 11.8 6 10 5.5 13.2",
    Funnel "M3 4H17L11.9 10.4V16.2L8.1 14.3V10.4Z" "",
    Lines "" "M3 4.5H17M3 9.5H9.5M3 14.5H7.5",
    Dashes "" "M3 7V5.5C3 4.1 4.1 3 5.5 3H7M13 3H14.5C15.9 3 17 4.1 17 5.5V7M17 13V14.5C17 15.9 15.9 17 14.5 17H13M7 17H5.5C4.1 17 3 15.9 3 14.5V13M9.2 3H10.8M9.2 17H10.8M3 9.2V10.8M17 9.2V10.8",
    Half "M5.5 3H14.5C15.9 3 17 4.1 17 5.5V14.5C17 15.9 15.9 17 14.5 17H5.5C4.1 17 3 15.9 3 14.5V5.5C3 4.1 4.1 3 5.5 3Z" "M15 5L5 15M15 8.2L8.2 15M15 11.4L11.4 15M15 14.6L14.6 15",
    Disk "M2.5 11H17.5V14.2C17.5 15.2 16.7 16 15.7 16H4.3C3.3 16 2.5 15.2 2.5 14.2Z" "M2.5 11L4.9 5.3C5.2 4.5 5.9 4 6.7 4H13.3C14.1 4 14.8 4.5 15.1 5.3L17.5 11M5.6 13.5H5.7M8.4 13.5H8.5",
    Eject "M10 3.5L16.2 11H3.8Z" "M4 15.6H16",
    Globe "M10 2.7A7.3 7.3 0 1 0 10 17.3A7.3 7.3 0 1 0 10 2.7Z" "M2.7 10H17.3M10 2.7C7.9 4.8 6.9 7.2 6.9 10C6.9 12.8 7.9 15.2 10 17.3C12.1 15.2 13.1 12.8 13.1 10C13.1 7.2 12.1 4.8 10 2.7Z",
    Shield "M10 2.5L16.5 4.8V9.5C16.5 13.4 13.9 16.2 10 17.5C6.1 16.2 3.5 13.4 3.5 9.5V4.8Z" "",
    Chip "M6.8 5H13.2C14.2 5 15 5.8 15 6.8V13.2C15 14.2 14.2 15 13.2 15H6.8C5.8 15 5 14.2 5 13.2V6.8C5 5.8 5.8 5 6.8 5Z" "M8.3 8.3H11.7V11.7H8.3ZM7.5 5V2.5M12.5 5V2.5M7.5 17.5V15M12.5 17.5V15M5 7.5H2.5M5 12.5H2.5M17.5 7.5H15M17.5 12.5H15",
    Gauges "M4.7 3.6H11V8H4.7C3.5 8 2.5 7 2.5 5.8C2.5 4.6 3.5 3.6 4.7 3.6ZM4.7 12H7.5V16.4H4.7C3.5 16.4 2.5 15.4 2.5 14.2C2.5 13 3.5 12 4.7 12Z" "M11 3.6H15.3C16.5 3.6 17.5 4.6 17.5 5.8C17.5 7 16.5 8 15.3 8H11M7.5 12H15.3C16.5 12 17.5 13 17.5 14.2C17.5 15.4 16.5 16.4 15.3 16.4H7.5",
    Tiles "M4.1 2.5H9.3C10.2 2.5 10.9 3.2 10.9 4.1V15.9C10.9 16.8 10.2 17.5 9.3 17.5H4.1C3.2 17.5 2.5 16.8 2.5 15.9V4.1C2.5 3.2 3.2 2.5 4.1 2.5Z" "M14.3 2.5H15.9C16.8 2.5 17.5 3.2 17.5 4.1V8.9C17.5 9.8 16.8 10.5 15.9 10.5H14.3C13.4 10.5 12.7 9.8 12.7 8.9V4.1C12.7 3.2 13.4 2.5 14.3 2.5ZM13.9 12.4H16.3C17 12.4 17.5 12.9 17.5 13.6V16.3C17.5 17 17 17.5 16.3 17.5H13.9C13.2 17.5 12.7 17 12.7 16.3V13.6C12.7 12.9 13.2 12.4 13.9 12.4Z",
    Gauge "M3.8 3.4H15.7C16.7 3.4 17.5 3.9 17.5 5C17.5 6.1 16.7 6.6 15.7 6.6H3.8ZM3.8 8.4H11C12 8.4 12.8 8.9 12.8 10C12.8 11.1 12 11.6 11 11.6H3.8ZM3.8 13.4H7C8 13.4 8.8 13.9 8.8 15C8.8 16.1 8 16.6 7 16.6H3.8Z" "M3 2.6V17.4",
    Ribbon "M4.7 3.5H15.3C16.5 3.5 17.5 4.5 17.5 5.7V8.5H2.5V5.7C2.5 4.5 3.5 3.5 4.7 3.5Z" "M2.5 8.5V14.3C2.5 15.5 3.5 16.5 4.7 16.5H15.3C16.5 16.5 17.5 15.5 17.5 14.3V8.5M5.4 6H5.5M8.4 6H8.5M11.4 6H11.5",
    Sort "" "M3 4.5H11M3 9.5H8.8M3 14.5H7M15.5 9V3.2M13.2 5.5L15.5 3.2L17.8 5.5",
    Sliders "M7 3.9A2.3 2.3 0 1 0 7 8.5A2.3 2.3 0 1 0 7 3.9ZM13 11.5A2.3 2.3 0 1 0 13 16.1A2.3 2.3 0 1 0 13 11.5Z" "M2.8 6.2H4.7M9.3 6.2H17.2M2.8 13.8H10.7M15.3 13.8H17.2",
    Braces "" "M7.5 3.2C5.6 3.2 5.4 4.4 5.4 6.4C5.4 8.4 5 9.6 3.2 10C5 10.4 5.4 11.6 5.4 13.6C5.4 15.6 5.6 16.8 7.5 16.8M12.5 3.2C14.4 3.2 14.6 4.4 14.6 6.4C14.6 8.4 15 9.6 16.8 10C15 10.4 14.6 11.6 14.6 13.6C14.6 15.6 14.4 16.8 12.5 16.8M10 8.2H10.1M10 11.8H10.1",
    Command "M7.4 7.4H12.6V12.6H7.4Z" "M7.4 7.4V5.2A2.2 2.2 0 1 0 5.2 7.4ZM12.6 7.4V5.2A2.2 2.2 0 1 1 14.8 7.4ZM7.4 12.6V14.8A2.2 2.2 0 1 1 5.2 12.6ZM12.6 12.6V14.8A2.2 2.2 0 1 0 14.8 12.6Z",
    Question "M10 2.7A7.3 7.3 0 1 0 10 17.3A7.3 7.3 0 1 0 10 2.7Z" "M7.9 7.9C7.9 6.6 8.8 5.8 10 5.8C11.2 5.8 12.1 6.6 12.1 7.7C12.1 9.2 10 9.4 10 11.2M10 14H10.1",
    Info "M10 2.7A7.3 7.3 0 1 0 10 17.3A7.3 7.3 0 1 0 10 2.7Z" "M10 9.3V14M10 6.3H10.1",
    Pin "M8 3V8L5.3 11.7H14.7L12 8V3Z" "M6.8 3H13.2M10 11.7V17.2",
}

shapes! { Badge:
    Plus "" "M-2.7 0H2.7M0 -2.7V2.7",
    Minus "" "M-2.7 0H2.7",
    Cross "" "M-2.1 -2.1L2.1 2.1M2.1 -2.1L-2.1 2.1",
    Check "" "M-2.7 .3L-.8 2.1L2.8 -1.9",
    Right "" "M-2.8 0H2.7M.4 -2.3L2.7 0L.4 2.3",
    Left "" "M2.8 0H-2.7M-.4 -2.3L-2.7 0L-.4 2.3",
    Up "" "M0 2.8V-2.7M-2.3 -.4L0 -2.7L2.3 -.4",
    Down "" "M0 -2.8V2.7M-2.3 .4L0 2.7L2.3 .4",
    Pencil "M-2.8 2.8L-2.2 .7L1.2 -2.7L2.7 -1.2L-.7 2.2Z" "",
    Look "M-3.3 0C-1.7 -2.8 1.7 -2.8 3.3 0C1.7 2.8 -1.7 2.8 -3.3 0Z" "M0 0H.05",
    Seek "M-.6 -2.7A2.1 2.1 0 1 0 -.6 1.5A2.1 2.1 0 1 0 -.6 -2.7Z" "M1 1L2.9 2.9",
    Dots "" "M-2.7 0H-2.65M0 0H.05M2.7 0H2.75",
    Equal "" "M-2.6 -1.3H2.6M-2.6 1.3H2.6",
    Slash "" "M1.4 -2.9L-1.4 2.9",
    Dir "M-3 -2.2H-.9L.1 -1.1H3V2.5H-3Z" "",
    Tag "M-2.8 -2.7H.1L3 .2L.2 3L-2.8 0Z" "",
    Name "" "M-2.4 -2.5H2.4M0 -2.5V2.8",
    Hash "" "M-1 -2.7L-1.5 2.7M1.5 -2.7L1 2.7M-2.7 -1H2.7M-2.7 1.1H2.7",
    Clock "M0 -2.9A2.9 2.9 0 1 0 0 2.9A2.9 2.9 0 1 0 0 -2.9Z" "M0 -1.3V.2L1 .8",
    Bang "" "M0 -2.8V.5M0 2.7H.05",
    Bolt "M.7 -3L-2.2 .6H2.2L-.7 3" "",
    Key "M-2.7 -2.7H2.7V2.7H-2.7Z" "M0 0H.05",
    Note "" "M0 -.5V2.8M0 -2.8H.05",
    Kinds "M-2.9 -2.6H-.2V.1H-2.9Z" "M1.6 .1A1.4 1.4 0 1 0 1.6 2.9A1.4 1.4 0 1 0 1.6 .1Z",
    Scale "" "M-2.4 2.6V.8M0 2.6V-.9M2.4 2.6V-2.7",
}

/// Base et couleur ; signe et couleur.
pub type Art = (Base, Family, Option<(Badge, Family)>);

pub fn of(c: Cmd) -> Art {
    use Badge::*;
    use Base::*;
    use Family::{Carry, Change, Create, Find, Go, Remove, Show, System};
    let (b, s) = match c {
        Cmd::Open => (Opened, None),
        Cmd::OpenWith => (Opened, Some((Dots, Find))),
        Cmd::View => (Eye, None),
        Cmd::Up => (Folder, Some((Up, Go))),
        Cmd::Enter => (Into, None),
        Cmd::Back => (ArrowLeft, None),
        Cmd::Forward => (ArrowRight, None),
        Cmd::GoPath => (Address, None),
        Cmd::GoHome => (House, None),
        Cmd::GoRoot => (Tree, None),
        Cmd::GoTrash => (Bin, Some((Right, Go))),
        Cmd::FollowLink => (Chain, Some((Right, Go))),
        Cmd::Zoxide => (Folder, Some((Bolt, System))),
        Cmd::Bookmarks => (Star, None),
        Cmd::NextTab => (Tab, Some((Right, Go))),
        Cmd::PrevTab => (Tab, Some((Left, Go))),
        Cmd::SameDir => (Panels, Some((Equal, Create))),
        Cmd::OpenOther => (Panels, Some((Right, Carry))),

        Cmd::Mkdir => (Folder, Some((Plus, Create))),
        Cmd::Create => (File, Some((Plus, Create))),
        Cmd::Duplicate => (Sheets, Some((Plus, Create))),
        Cmd::Link => (Chain, Some((Plus, Create))),
        Cmd::Undo => (Base::Undo, None),
        Cmd::Restore => (Bin, Some((Up, Create))),
        Cmd::NewTab => (Tab, Some((Plus, Create))),
        Cmd::BookmarkHere => (Star, Some((Plus, Create))),
        Cmd::BookmarkAdd => (Star, Some((Key, Find))),
        Cmd::SshNew => (Server, Some((Plus, Create))),
        Cmd::SshClone => (Server, Some((Equal, Create))),

        // La copie garde l'original ; le déplacement le retire d'ici.
        Cmd::Copy => (Sheets, Some((Right, Carry))),
        Cmd::Move => (File, Some((Right, Change))),
        Cmd::ClipCopy => (Sheets, None),
        Cmd::ClipCut => (Scissors, None),
        Cmd::ClipPaste => (Board, None),
        Cmd::CopyPath => (Sheets, Some((Slash, Change))),
        Cmd::CopyDir => (Sheets, Some((Dir, Go))),
        Cmd::CopyName => (Sheets, Some((Tag, Find))),
        Cmd::CopyStem => (Sheets, Some((Name, Find))),
        Cmd::Pack => (Crate, Some((Down, Change))),
        Cmd::UnpackHere => (Crate, Some((Dir, Go))),
        Cmd::Unpack => (Crate, Some((Right, Carry))),
        Cmd::UnpackAll => (Crate, Some((Up, Create))),
        Cmd::Sync => (Cycle, None),

        Cmd::Edit => (Pen, None),
        Cmd::EditTerm => (Screen, Some((Pencil, Change))),
        Cmd::Rename => (Field, None),
        Cmd::MultiRename => (Fields, None),
        Cmd::RotateLeft => (TurnLeft, None),
        Cmd::RotateRight => (TurnRight, None),
        Cmd::RenameTab => (Tab, Some((Pencil, Change))),
        Cmd::SshEdit => (Server, Some((Pencil, Change))),
        Cmd::BookmarkEdit => (Star, Some((Pencil, Change))),
        Cmd::EditConfig => (Braces, None),

        Cmd::Trash => (Bin, None),
        Cmd::Delete => (File, Some((Cross, Remove))),
        Cmd::EmptyTrash => (Bin, Some((Cross, Remove))),
        Cmd::ClipPasteForce => (Board, Some((Bang, Change))),
        Cmd::CloseTab => (Tab, Some((Cross, Remove))),
        Cmd::BookmarkDel => (Star, Some((Cross, Remove))),
        Cmd::Quit => (Power, None),

        Cmd::Find => (Lens, None),
        Cmd::FindName => (LensName, None),
        Cmd::FindText => (Written, Some((Seek, Find))),
        Cmd::Seek => (Lines, Some((Right, Go))),
        Cmd::Filter => (Funnel, None),
        Cmd::Compare => (Versus, None),
        Cmd::CompareDirs => (Panels, Some((Seek, Find))),
        Cmd::CompareHead => (Branch, None),
        Cmd::SelectAll => (Dashes, Some((Check, Find))),
        Cmd::SelectNone => (Dashes, Some((Cross, Show))),
        Cmd::Invert => (Half, None),
        Cmd::SelectMask => (Dashes, Some((Plus, Create))),
        Cmd::UnselectMask => (Dashes, Some((Minus, Remove))),
        Cmd::SelectExt => (Dashes, Some((Tag, Carry))),

        Cmd::Terminal => (Screen, None),
        Cmd::TermHere => (Screen, Some((Plus, Create))),
        Cmd::NextTerm => (Screen, Some((Right, Go))),
        Cmd::PrevTerm => (Screen, Some((Left, Go))),
        Cmd::TermJoin => (Sheets, Some((Plus, Create))),
        Cmd::TermSplit => (Sheets, Some((Up, Go))),
        Cmd::TerminalWindow => (Screen, Some((Up, Go))),
        Cmd::Shell => (Prompt, None),
        Cmd::ShellBg => (Prompt, Some((Clock, Show))),
        Cmd::Volumes => (Disk, None),
        Cmd::Eject => (Base::Eject, None),
        Cmd::Network => (Globe, None),
        Cmd::AdminOff => (Shield, Some((Cross, Remove))),
        Cmd::Memory => (Chip, None),
        Cmd::Jobs => (Gauges, None),

        Cmd::Props => (Written, Some((Note, Go))),
        Cmd::Quick => (Panels, Some((Look, Go))),
        Cmd::Map => (Tiles, None),
        Cmd::Hidden => (EyeOff, None),
        Cmd::Bars => (Gauge, None),
        Cmd::Toolbar => (Ribbon, None),
        Cmd::Arrange => (Ribbon, Some((Pencil, Change))),
        Cmd::Refresh => (Base::Refresh, None),
        Cmd::SortName => (Sort, Some((Name, Go))),
        Cmd::SortExt => (Sort, Some((Tag, Carry))),
        Cmd::SortKind => (Sort, Some((Kinds, Find))),
        Cmd::SortCount => (Sort, Some((Hash, Change))),
        Cmd::SortBtime => (Sort, Some((Plus, Create))),
        Cmd::SortDate => (Sort, Some((Clock, System))),
        Cmd::SortSize => (Sort, Some((Scale, Go))),
        Cmd::Swap => (Base::Swap, None),
        Cmd::EvenSplit => (Even, None),
        Cmd::Settings => (Sliders, None),
        Cmd::Palette => (Command, None),
        Cmd::Help => (Question, None),
        Cmd::About => (Info, None),
    };
    let f = c.family();
    (b, f, s.map(|(b, own)| (b, if own == f { second(f) } else { own })))
}

/// Un signe de la même famille que sa base se fondrait en elle : il prend la
/// couleur qui la complète.
fn second(f: Family) -> Family {
    match f {
        Family::Go | Family::Carry => Family::System,
        Family::Create | Family::Remove => Family::Change,
        Family::Change | Family::System | Family::Show => Family::Go,
        Family::Find => Family::Carry,
    }
}

fn svg(a: Art, ink: Color32, second: Color32) -> String {
    let hex = |c: Color32| format!("#{:02X}{:02X}{:02X}", c.r(), c.g(), c.b());
    let group = |(fill, line): (&str, &str), w: f32, c: Color32, more: &str| {
        let c = hex(c);
        format!(r#"<g stroke="{c}" stroke-width="{w}" stroke-linecap="round" stroke-linejoin="round" fill="none" {more}><path d="{fill}" fill="{c}" fill-opacity="0.24"/><path d="{line}"/></g>"#)
    };
    let mut s = String::from(r#"<svg width="20" height="20" viewBox="0 0 20 20" xmlns="http://www.w3.org/2000/svg">"#);
    match a.2 {
        // La base s'efface autour du signe, pour qu'il se détache.
        Some((b, _)) => {
            s += r#"<mask id="m" maskUnits="userSpaceOnUse" x="0" y="0" width="20" height="20"><path d="M0 0H20V20H0Z" fill="white"/><circle cx="15.6" cy="15.6" r="5" fill="black"/></mask>"#;
            s += &group(a.0.paths(), 1.4, ink, r#"mask="url(#m)""#);
            s += &group(b.paths(), 1.6, second, r#"transform="translate(15.7 15.7)""#);
        }
        None => s += &group(a.0.paths(), 1.4, ink, ""),
    }
    s + "</svg>"
}

/// Dessine l'icône centrée en `c`, lisible sur `back`. `fade` : 1, ou moins si
/// la commande n'a pas de sens maintenant.
#[allow(clippy::too_many_arguments)]
pub fn paint(p: &Painter, c: Pos2, side: f32, a: Art, th: &Theme, back: Color32, toward: Color32, fade: f32) {
    let ink = |f: Family| legible(f.color(th), back, toward);
    draw(p, c, side, a, ink(a.1), a.2.map_or(Color32::TRANSPARENT, |s| ink(s.1)), fade);
}

pub fn draw(p: &Painter, c: Pos2, side: f32, a: Art, ink: Color32, second: Color32, fade: f32) {
    type Key = (Base, Option<Badge>, usize, Color32, Color32);
    type Cache = Arc<Mutex<HashMap<Key, TextureHandle>>>;
    let ppp = p.pixels_per_point();
    let px = (side * ppp).round().max(1.0) as usize;
    let cache = p.ctx().data_mut(|d| d.get_temp_mut_or_default::<Cache>(Id::unique("commandes")).clone());
    let mut m = cache.lock().unwrap();
    let t = m.entry((a.0, a.2.map(|s| s.0), px, ink, second)).or_insert_with(|| p.ctx().load_texture("commande", ColorImage::new([px, px], crate::icons::raster(&svg(a, ink, second), px)), TextureOptions::LINEAR));
    let k = px as f32;
    let min = pos2((c.x * ppp - k / 2.0).round() / ppp, (c.y * ppp - k / 2.0).round() / ppp);
    p.image(t.id(), Rect::from_min_size(min, egui::Vec2::splat(k / ppp)), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), crate::theme::alpha(Color32::WHITE, fade));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sans libellé, l'icône et ses couleurs suffisent à distinguer deux commandes.
    #[test]
    fn toutes_distinctes_et_dessinees() {
        let mut seen = HashMap::new();
        for c in Cmd::ALL {
            assert_eq!(seen.insert(of(*c), *c), None, "{c:?}");
            let v = crate::icons::raster(&svg(of(*c), Color32::RED, Color32::BLUE), 30);
            let sum = |f: fn(&Color32) -> u8| v.iter().filter(|c| f(c) > 150).count();
            assert!(sum(|c| c.r()) > 25, "{c:?}");
            assert_eq!(sum(|c| c.b()) > 4, of(*c).2.is_some(), "{c:?}");
        }
    }

    /// AC_PLANCHE=fichier.ppm cargo test planche -- --ignored : toutes, pour l'œil.
    #[test]
    #[ignore]
    fn planche() {
        let Some(f) = std::env::var_os("AC_PLANCHE") else { return };
        let th = Theme::load();
        let px: usize = std::env::var("AC_PX").ok().and_then(|s| s.parse().ok()).unwrap_or(60);
        let (cols, cell) = (15, px + px / 3);
        let rows = Cmd::ALL.len().div_ceil(cols);
        let (w, h) = (cols * cell, rows * cell);
        let mut img = vec![th.bg; w * h];
        for (i, c) in Cmd::ALL.iter().enumerate() {
            let a = of(*c);
            let v = crate::icons::raster(&svg(a, a.1.color(&th), a.2.map_or(th.bg, |s| s.1.color(&th))), px);
            for (j, q) in v.iter().enumerate() {
                let at = &mut img[(i / cols * cell + px / 6 + j / px) * w + i % cols * cell + px / 6 + j % px];
                *at = at.blend(*q);
            }
        }
        let mut out = format!("P6 {w} {h} 255\n").into_bytes();
        img.iter().for_each(|c| out.extend([c.r(), c.g(), c.b()]));
        std::fs::write(f, out).unwrap();
    }
}
