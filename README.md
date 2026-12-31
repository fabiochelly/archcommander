<div align="center">

# ArchCommander

**English** · [Français](README.fr.md) · [Español](README.es.md)

**The two-panel file manager for Linux:**
**the moves of Total Commander, the keys of yazi, and a lot more.**

![Two panels side by side: a project on the left, photos on the right](docs/images/panneaux.webp)

</div>

Written in Rust, entirely usable from the keyboard or with the mouse, in the colors of the [Omarchy](https://omarchy.org) theme.
In English, French and Spanish; [other languages](lang/README.md) are easy to add.

## What it can do

### See what takes up space

The size of every folder is always shown, with no waiting. `q` shows it as rings: hover, click, and you are in the folder.

![The contents of a folder as colored rings, with the list of the heaviest](docs/images/anneaux.webp)

### Rename a hundred files at once

Ctrl+M: date taken, counter, camera, title of a track, part of the name… Each option shows what it gives on a real file.

![The multi-rename window](docs/images/renommer.webp)

Or right in the list: F2, and a cursor opens in every name. `/001` puts a counter there.

![Ten names edited at the same time, numbered from 001 to 010](docs/images/compteur.webp)

### See everything without opening anything

Images, PDFs, videos with their filmstrip, music, archives, fonts, databases, Excel sheets, Word documents: `q` opens the preview in the other panel.

![The card of a video: picture, filmstrip, tracks](docs/images/video.webp)

### Compare two files or two folders

`=` puts them side by side in the window, where you can take over a block and edit. `Alt+=` compares with the git version.

![Two files compared, with the differences linked](docs/images/comparer.webp)

### And also

| | |
|---|---|
| **Undo** | Ctrl+Z reverts copies, moves, renames and moves to the trash |
| **SSH** | the servers in `~/.ssh/config` open like a folder: copy, edit, create |
| **Network** | router disks, NAS and Windows shares found on their own, one key away |
| **Terminals** | in tabs, and they survive closing the window |
| **Claude Code** | the tab icon tells whether it is working, has finished or is waiting for an answer |
| **Archives** | zip, 7z, tar… open like a folder, and the files inside can be edited |
| **Permissions** | the administrator password is asked for when needed, then the action resumes |
| **Search** | by name and inside files; fuzzy filter that forgives a typo |
| **Photos** | lossless rotation of JPG and PNG |
| **Copying** | number of threads suited to the disk, space checked first, a single thread to a USB stick |
| **Notifications** | a long copy that is finished, failed or waiting for an answer lets you know |
| **Memory** | what is using the RAM, and the means to free it |
| **Palette** | F1 finds any command, favorite or tab in a few letters |
| **Toolbars** | pin commands from the palette (Ctrl+D): colored icons at the top, between the panels or at their foot |

## Install

### Ready-made binary

Download the archive for your machine (`x86_64` or `aarch64`) from the [releases page](https://github.com/fabiochelly/archcommander/releases/latest), then:

    tar xf archcommander-*-linux-*.tar.gz
    cd archcommander-*-linux-*/
    ./archcommander         # try it, with nothing to install
    ./install.sh            # copy to ~/.local/bin, launcher and icon; --remove to undo

It needs glibc 2.35 or later (Ubuntu 22.04, Debian 12, Fedora 36, Arch…) and a Wayland or X11 session with OpenGL.
ArchCommander opens a window: it needs a display, and does not run in a text-only console. No graphics card is needed: without one, Mesa draws with the processor.

If it says that OpenGL could not be started, the libraries are missing, as is common on a server without a desktop:

    sudo apt install libegl1 libgl1 libgl1-mesa-dri                  # Debian, Ubuntu
    sudo dnf install mesa-libEGL mesa-libGL mesa-dri-drivers         # Fedora
    sudo pacman -S mesa                                              # Arch

### From the sources

Rust is required.

    git clone https://github.com/fabiochelly/archcommander
    cd archcommander
    cargo build --release --locked
    ./install.sh            # launcher and icon; --remove to undo

Without installing: `./target/release/archcommander [LEFT] [RIGHT]`

`./package.sh` makes the archive to download.

## Contents

[Keys](#keys) · [Terminals](#terminals) · [Archives](#archives) · [Memory](#system-memory) · [Network and SSH](#network) ·
[Sizes](#folder-sizes) · [Settings](#settings) · [Language](#language) · [Computer](#computer) · [Special folders and permissions](#special-folders-and-permissions) ·
[Tabs](#tabs) · [Multi-rename](#multi-rename-ctrlm) · [Several cursors](#renaming-with-several-cursors) · [Measuring](#measuring)

## Keys

`?` shows them all, with a filter. The essentials:

| | |
|---|---|
| Tab, Enter, Backspace | switch panel, open, go up |
| Space, `+` `-` `*` | mark, by pattern, invert |
| ↑ ↓ (or `k` `j`) | held down, the arrow stops at the end of the list; pressing again jumps to the other end |
| F3 F4 F5 F6 F7 F8 | view, edit, copy, move, folder, trash |
| F2 / `r` | rename; with several marked items: a cursor in every name, typing goes everywhere |
| Ctrl+M | multi-rename: date taken, counter, part of the name, replacement… |
| `T` | trash; Restore and Empty buttons at the end of the path |
| `f` | filter the list in place: fuzzy search (“pdj” finds Petit déjeuner), words in any order, one typo forgiven, best results first |
| `F`, Alt+F7 | search by name and inside files |
| `/` | go to a name |
| Shift+Enter, `O` | choose the program, from yazi's openers |
| `y`, `m` | copy, move to the other panel; in the copy window, Ctrl+Y or the left button only copies to memory |
| `d` `D` `a` `x` `p` | trash, delete, create, cut, paste |
| Ctrl+Z | undo the last action, then the one before |
| `w`, `W` | close the tab, running tasks |
| `g`, or double-click on the tab | favorite folders: go there, add or remove the current folder |
| `B`, Ctrl+Shift+D | add the current folder to the favorites |
| `b e` | manage favorites: change the letter, remove |
| Icon at the top left | all commands, in short menus: one topic each |
| F1, Ctrl+P | palette: any command, favorite, slot or tab, by fuzzy search |
| `1`–`9` | slots: go there on release, hold to store |
| `o`, `M`, `R` | sort, “Computer” (disks, mounts, network), rsync |
| `t` | new terminal tab, in the current folder |
| `q` or Ctrl+Q, Ctrl+T, `.` | preview, tab, hidden files |
| Esc twice in a row | quit (the first one cancels the selection, filter or preview) |

The panel the mouse settles on takes focus, like windows under Hyprland: typing goes where you are looking. Crossing it
without stopping changes nothing, and after a Tab a still mouse does not interfere (setting `survol_actif`).

A click on a header sorts, a second one reverses: Name, Ext (then name),
Files, Size, Modified. Shift+click marks the range,
or unmarks it if both its ends are already marked.

`=` compares in the window itself, with biomerge built in (`crates/`): the two
marked items of the panel, or one on each side. Texts, folders, PDF, docx,
JSON; editing, taking over a block, Ctrl+S saves, Esc goes back. `Alt+=`
compares a file with its git version, or opens the merge if it is in conflict.

On a folder, `q` shows what weighs in it, as rings: each ring is one level deeper. A click on a slice or on
a row of the list goes into it (or to the file), a click in the center goes up. On “..”, it is the panel's folder.

“Map”, above the rings, or `Q`: the whole folder in the full window, one rectangle per file, larger the heavier it
is. The color tells the age, from orange (this week) to blue (more than three years): a large blue rectangle is a big
forgotten file. `T` colors by type instead, and a click in the legend keeps only one color.

- A click goes one level in, on a folder's name straight into it; `←` or the path goes up; Enter shows the item in the panel; Esc closes.
- Right-click or Space marks, across folders; the total to free is shown, and Del moves it all to the trash, after confirmation.
- What is too small to be seen is grouped (“340 others”). The age of a folder drawn as one block is the average of its files, or its own date.

`F3` and the `q` preview show the pages of PDFs (poppler) and images:
Ctrl+wheel zooms under the pointer, you scroll or drag in both directions.
From one image to the next, the previous one stays until the next is ready; the neighbors in the
list are prepared ahead (three in the direction of travel, one behind, about 256 MB at most) and photos are
turned upright according to their EXIF orientation. A JPEG is only decoded as finely as useful (libjpeg-turbo, if present), then
reduced by Magic Kernel Sharp; full detail is only computed when zooming.

Right-click on JPEGs or PNGs: “Rotate left” or “Rotate right”, saved without loss. Only the noted orientation (EXIF) of a JPEG
changes, with no recompression; a PNG keeps all its pixels, its palette and its metadata.

An Excel workbook (`.xlsx`) opens as a table: numbers, dates and currencies formatted, headings that stay at the top,
sheets at the bottom (Ctrl+Page Up / Down). The first rows appear at once while the rest is being read, up to ten million
cells per sheet. A document (`.docx`, `.odt`) keeps its headings, bold text, lists and tables, and wraps to the width of the
preview; its images are only mentioned. `/` searches both, `n` and `p` go to the next and previous match.

Other files have their card: video (picture, filmstrip of six views to hover, tracks and subtitles), sound
(cover, waveform, tags), archive (contents), program (libraries), font (sample), SQLite database (tables),
OpenDocument spreadsheet, presentation, book. An unknown binary shows its type and its first bytes. ffmpeg, readelf, sqlite3,
bsdtar and `file` are used if they are there. Neighboring videos and tracks are prepared ahead, like images.

In F3: `+` `-` `0` for zoom, `←` `→` for the views of a video, `t` for the text of a PDF or a document, the details of a workbook or of a
card (`t` again to go back), `h` for the bytes.

## Terminals

`t` opens a terminal in a tab. Everything typed there goes to the program, except:

| Key | Effect |
|---|---|
| Ctrl+Tab, Ctrl+Shift+Tab | next, previous tab |
| Ctrl+Shift+← → | switch panel |
| Ctrl+Shift+T, Ctrl+Shift+W | new terminal in the same tab, close this one |
| Ctrl+Shift+↓ ↑ | next, previous terminal in the tab |
| Ctrl+Shift+R, or double-click on the tab | rename (empty: automatic title) |
| Ctrl+C | interrupt |
| Super+C | copy the selection |
| Ctrl+V, Super+V | paste; an image is left to the program (Claude) |
| Ctrl+Shift+C, Ctrl+Shift+V | copy, paste; selecting with the mouse copies too |
| F1, Ctrl+Shift+P | palette (Ctrl+P goes to the program) |
| Shift+Page Up / Down | scroll through the history |

### Several terminals in one tab

From two terminals on, a second row shows them all: a click displays one, `+` adds one, and the others
keep running. The tab carries the project name (the git repository of the first one; double-click to
choose another), how many there are, and the icon of the most urgent Claude. Its cross closes the whole group.
`t` from a folder still opens a separate tab. The Terminal menu and the palette also merge a tab with the
neighboring terminal tab, or move a terminal to its own tab.

When Claude is running, the icon becomes its own, and its color tells whether to go there:

| Color | Claude | Go there? |
|---|---|---|
| red | is waiting for an answer or a permission | yes |
| green | has finished, and it has not been read | yes |
| yellow | is working, background tasks included | no |
| orange | it has been read, or nothing has started | no |

Green turns to orange after 2 s on screen (`lecture_claude`) or as soon as you
write to it. Hovering the tab shows the permission asked for, or what is still running.
Claude reports its own state (OSC 7501, Claude Code 2.1.295 or later); for
an older version, it is worked out from the screen.

A character missing from the usual fonts is searched for once, through fontconfig,
in all installed fonts. Emojis come from Noto Color Emoji.
No ligatures: `=>` or `!=` stay two signs, and what is typed is not redrawn.

Closing the window leaves the terminals running: a small process
(`archcmd-guard`) holds them, and they come back when it is opened again.
Closing a tab stops its terminal.
If `XDG_RUNTIME_DIR` is not `/run/user/<uid>` (a separate trial), nothing remains
after closing; `ARCHCMD_GARDER=1` keeps them anyway.

The history is stored in a compact form as soon as the output calms down:
10,000 lines take 2 to 4 MB instead of 20.

Two libraries are copied into `crates/` with small changes,
marked in French in the code:

- `alacritty_terminal` 0.26.0: compact history lines (`grid/row.rs`,
  `term/pack.rs`);
- `eframe` 0.38.1: only the rectangle that changed is redrawn, and an identical
  frame is not sent (`native/damage.rs`). A key held down is reported as such. A keystroke or terminal output does not go through
  the interface again: `App::shortcut` (`src/app.rs`) only redoes the terminal, and a
  full frame follows at most 0.5 s later. `cargo run --features verif`
  redraws everything after each partial frame and reports any differing pixel.

## Archives

The preview (`q`) also works inside an archive: only the file under the cursor is extracted, to a temporary folder deleted afterwards. Above 200 MB, it has to be asked for with F3.

Enter opens an archive like a folder, even a nested one: zip, 7z, rar, tar and
its compressed variants, iso, deb, rpm, cab, cpio, wim, squashfs, dmg, lzh, arj…
A single compressed file (`journal.gz`, .zst, .xz, .bz2, .lz4, .lzma, .br, .Z)
opens the same way and shows the file it contains.

In zip, 7z and tar (.gz, .zst, .xz, .bz2) files can be added, deleted,
renamed, created and edited; the archive is rewritten alongside, then
replaced in one go. Other formats and nested archives are
read-only. Tools: bsdtar and bsdcat (libarchive), 7z, brotli.

`C` or Alt+F5 compresses: format from the extension or the buttons, level, one
archive per item (`*.7z`). `E` extracts in place, each archive into its own
folder, overwriting nothing; `u`, `U` or Alt+F9 extracts to the other panel.

## System memory

Ctrl+Shift+M, the palette or the Tools menu. The window gives the total, used,
really used, system-reserved and available RAM, then splits it into groups without
counting anything twice: applications, Omarchy (including the Quickshell bar), desktop, Docker,
services, temporary files, swap, video memory, kernel, reclaimable cache. Enter or a click
opens a group; the button at the end of a row frees memory, always after confirmation:

- applications: windows close as they would by hand; “Force” if one resists;
- Omarchy bar, personal services and a few system services: restarted;
- Docker: one container, or the whole engine;
- `/tmp`: what is yours, that nothing uses and nothing has touched for a day;
- swap and disk cache: emptied.

Whatever touches the system asks for the password (`sudo`, not kept). Closed, the window
costs nothing: no process and no measurement in the background; behind other windows, it stops measuring.

## Network

Ctrl+Shift+N, the palette or the Tools menu. At the top, disks and shares (routers such as the Freebox, NAS, Windows
or Samba PCs); below, the other devices: name, kind, brand, address, web page if there is one.
Enter opens a share; the name and password are only asked for if needed, and go to the
desktop keyring if “Remember” is ticked. A click on a device copies its address.

- An open share is an ordinary folder: favorites, tabs, copying, preview. A favorite or a tab
  on a closed share reconnects on its own. “Disconnect” is at the end of the path bar and leads back to the list.
- `smb://server/share/folder` (or `\\server\share`) can also be typed in Ctrl+L.
- The servers in `~/.ssh/config` (and in `known_hosts`, if it is not hashed) are in this window, and those of the configuration in
  “Computer”, under “SSH servers”. Enter opens the server's home folder, then everything works as elsewhere. `ssh` makes the connection: the keys, agent, ports and
  jumps of the configuration apply. An unknown fingerprint is shown before it is accepted; a fingerprint that has changed is refused.
  `sftp://name@server:port/folder` can also be typed in Ctrl+L. gvfs does not create symbolic links there.
- In “SSH servers”, F7 creates a connection, F4 changes the one under the cursor (name, address, port, user, key, password), Shift+F5 clones it with all its options and its password, and Del
  removes it, after showing the lines that will go. Everything goes to `~/.ssh/config`, so `ssh` benefits too; the rest of the file is not touched, and `ssh` checks it before it is replaced.
- No key needed: a password will do, if the server accepts it. It goes to the desktop keyring, never to `~/.ssh/config`, where
  `ssh` does not allow it anyway: in a terminal, `ssh` will therefore still ask for it.
- A `RemoteCommand` prevents a server's folders from being opened. On the first connection, three lines added at the top of `~/.ssh/config` lift it
  for them only (OpenSSH 10 or later), and a message says so: `ssh` in a terminal keeps its command.
  If it starts with “cd /folder”, that is where you arrive; otherwise, in the home folder.
- No trash on a share: deleting is permanent there, and the window says so.
- The search happens when the window opens, on the local network only: mDNS announcements, one
  empty packet per address (510 at most), then ports 80, 443 and 445 of those that answer.

Tools: gvfs and gvfs-smb (mounting, without administrator rights), smbclient, avahi, secret-tool, and hwdata for brands.

## Folder sizes

No resident process. A cache (`~/.cache/archcommander`), read on demand without being
loaded into memory, gives sizes
immediately; they are checked again in the background when the window is
active, less often the longer the folder takes to scan. A file
with several hard links counts at each link.

`archcommander --frames` reports any frame over 8.3 ms (120 Hz).

## Settings

`Ctrl+,` (or the icon at the top left, Tools) opens the editor: every setting, with
search, explanation and return to the default value. Each change applies at once and is
written to `~/.config/archcommander/settings.json`, which only contains what has been changed. The
file can also be edited by hand: it is read again as soon as it is saved. An old
`config.toml` is taken over on first launch. Colors follow the
Omarchy theme; openers come from `yazi.toml`, and the
editor is the system's. Tools used if they are
there: 7z, bsdtar, wl-copy, zoxide, rsync, udisksctl.

## Language

English by default. French and Spanish are the first setting in `Ctrl+,` (`"langue": "fr"` or `"es"` in `settings.json`);
`archcommander --lang fr` changes it for one run. Numbers, sizes and dates follow the language.

The translations are standard gettext `.po` files, in [`lang/`](lang/). A file placed in `~/.config/archcommander/lang/` corrects a
translation or adds a language, without compiling anything: [how to](lang/README.md).

## Computer

The level above `/`: go up once more (`←`, Backspace, `..`), the icon at the start of the path, or Alt+F1, Alt+F2, `M`. The panel shows
the system, the home folder, the disks, mounted or not, with their free space, the network shares (open, or
known from a favorite), the SSH servers, grouped under a single row, the network and the trash. Enter opens, and mounts or connects if needed; the buttons at the
top follow the row: “Mount”, “Eject”, “Connect”, “Disconnect”, “Empty the trash”. A disk
plugged in or removed appears or disappears on its own. No file command acts here.

## Special folders and permissions

- At the end of the path bar: “Restore” and “Empty” in the trash, “Eject” under `/run/media`, `/media` and `/mnt`, “Extract all” in an archive.
- “Extract here” (`E`, or Shift+Enter on an archive) always creates a folder next to the archive; Windows zips with `\` in their paths are put back into folders, accents included.
- Whatever needs administrator rights asks for them (`sudo`), then resumes where it was: opening a folder such as `/boot`, viewing, editing, copying, moving, renaming, creating, extracting, changing permissions, deleting.
- The password is not kept: it starts a second process, without a window, that acts for the first. “Administrator”, at the end of the path bar, is a reminder; a click gives the rights back, as do 5 minutes without use or closing the window. Deleting always asks for confirmation again.
- A protected file is edited on a copy; once changed, the window offers to save it in place, with its permissions and its owner. What is taken out of a protected folder belongs to whoever owns the destination folder.

- A folder where a disk is mounted (even further down) is neither deleted, nor moved to the trash, nor moved to another disk: its contents would go with it. The message says which one to eject.
- A move to another disk keeps the originals until the destination disk has written everything. An original changed in the meantime, or whose copy is incomplete, stays in place.
- Space is checked before copying: if there is not enough, a question says so. A disk that fills up stops the copy at the first refusal, keeping what is finished.
- Two copies to the same USB stick, the same hard disk or the same share run one after the other; pausing the first lets the next one through.
- Pasting always follows the system clipboard: a forgotten “cut” moves nothing if something else has been copied since.
- Ctrl+Z reverts moves, copies, creations, renames, compressions, extractions and moves to the trash, from the most recent to the oldest, until closing. Nothing is destroyed: what had been created goes to the trash, and a place taken again in the meantime is not overwritten. On a share, with no trash, a copy is only deleted if it is still identical to its original. A permanent deletion, a replaced file, a changed archive or something done as administrator cannot be undone (except a rename), and the message says so.
- A desktop notification reports a long task that has finished (5 s or more), failed, or is waiting for an answer, when the window is not active (`notify-send`; setting `notifications`).
- A file opened from an archive and changed after quitting is found again at the next launch, which offers to update the archive.

## Measuring

- `--probe`: startup time. `--frames`: frames over 8.3 ms and focus losses. `--waste`: frames redrawn identically, and by whom.
- `--delays`: notes in `~/.local/state/archcommander/retards.txt` the step where a keystroke in a terminal loses time (waiting for a frame, program, display). Durations only, never what is typed.
- `AC_SOURCE=folder AC_CIBLE=folder cargo test mesure_disque -- --ignored --nocapture`: copying and deleting.
- `AC_SOURCE=folder AC_CIBLE=folder1:folder2 cargo test --release mesure_fils -- --ignored --nocapture`: copying and deleting with 1 to 16 threads. Chosen: 4 to btrfs, 8 elsewhere, a single one to a USB stick, an SD card, a spinning disk or a network share.
- `AC_PHOTO=image.jpg cargo test mesure_photo -- --ignored --nocapture`: decoding and reducing a photo.
- `./clean.sh`: deletes test and trial builds while keeping what is needed to run `./run.sh` again right away (`-n`: shows without deleting anything).

## Tabs

All tabs have the same width, reduced only when space runs out; the cross appears on hover. Double-click: favorite folders, or rename for a terminal. When they no longer fit, they scroll: `‹` `›` arrows on the right (hold to continue) or the wheel over the bar. The active tab always comes back into view.

Dragging a tab moves it, within its row or to the other panel: the others make way and a dotted outline shows where it will land. Dropped on the list of the other panel, it goes to the end; a terminal dropped on another terminal, or on the middle of its tab, joins that tab. A terminal of a group is dragged the same way: within its row to reorder it, to a row of tabs to give it its own tab, or to another terminal. Esc, or dropping it on its own panel, puts it back. A terminal keeps running. The only tab of a panel leaves its folder there.

## Multi-rename (Ctrl+M)

You write the new name and place pieces in it with a click; a second click removes them. Each tab shows the result on one of the files:
ready-made and recently used templates, part of the name (drag over the letters), counter, date (taken, file or today), camera and
dimensions for photos, track, title, artist and album for music. Below: find and replace, case, extension, accents, spaces.

Photos are read directly (EXIF, including HEIC and common RAW), videos and music through `ffprobe`. Without a date taken, the
file's date is used and the row turns yellow. Two identical names are numbered. Ctrl+Z undoes it all.

Tokens, to write them by hand (the same in every language): `[N]` `[N2:5]` `[N-4:]` `[E]` `[e]` `[P]` `[C:start:step:digits]` `[prise:Y-M-D_h-m-s]` (date taken) `[fichier:…]` (file date) `[jour:…]` (today)
`[appareil]` (camera) `[objectif]` (lens) `[W]` `[H]` `[piste]` (track) `[titre]` (title) `[artiste]` (artist) `[album]`.

## Renaming with several cursors

Cursors are placed at the end of the names, before the extension. Arrows, Ctrl+arrows, Home, End, Shift to select, Ctrl+A, Ctrl+Z / Ctrl+Y; F2 selects the name, then everything. A click puts all the cursors at the same place. A counter is written with “/”, the only sign not allowed in a name: `/1` (1, 2, 3…), `/001`, `/100`, `/a` or `/A`; the result is shown on the right while typing. If a digit must follow, a second “/” closes the counter: `/1/2024`. Pasting as many lines as there are names gives one to each. Enter or a click elsewhere confirms, Esc cancels; nothing is renamed as long as a name is in red.

## License

[MIT](LICENSE): free to use, copy, change and share, including at work. The icons and libraries from other projects keep [their own licenses](assets/icons/LICENCES.md),
all compatible; the downloaded archive lists them in `THIRD-PARTY.txt`.
