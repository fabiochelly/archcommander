//! « Ordinateur » : le niveau au-dessus de « / ». Disques, montages, partages
//! réseau et corbeille, dans le panneau même.
//!
//! Ses lignes ne sont pas des fichiers : l'onglet n'a aucun élément, aucune
//! commande de fichier ne peut donc s'y tromper de cible.

use i18n::{tr, trn, tr_noop};
use crate::app::{App, Msg};
use crate::cmd::Cmd;
use crate::icons::Icon;
use crate::net::{self, Share};
use crate::panel::{elide, Source, Tab, UP};
use crate::theme::{mix, Theme};
use crate::util::{home, human, tilde};
use egui::{pos2, vec2, Align2, Color32, FontId, Painter, Rect};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::Duration;

pub const NAME: &str = tr_noop!("Computer");
/// Le sous-ensemble où sont rangés les serveurs SSH.
pub const SERVERS: &str = tr_noop!("SSH servers");

/// Adresses de ces deux vues, pour les favoris. Relatives : aucun vrai dossier
/// de la liste ne peut leur ressembler.
const AT_COMPUTER: &str = "places:computer";
const AT_SERVERS: &str = "places:ssh";

/// Cette adresse est-elle une de ces vues ? `true` : celle des serveurs SSH.
pub fn view_of(p: &Path) -> Option<bool> {
    match p.to_str()? {
        AT_COMPUTER => Some(false),
        AT_SERVERS => Some(true),
        _ => None,
    }
}

/// L'adresse d'une vue, telle qu'on la montre.
pub fn shown(p: &Path) -> Option<String> {
    let name = i18n::tr(NAME);
    view_of(p).map(|ssh| if ssh { format!("{name} › {}", i18n::tr(SERVERS)) } else { name.into() })
}

#[derive(Clone, PartialEq, Debug)]
pub enum What {
    Root,
    Home,
    /// Périphérique, vide pour un montage réseau du système.
    Volume(String),
    Share(Share),
    /// Mène aux serveurs SSH.
    Servers,
    Network,
    Trash,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Place {
    pub what: What,
    pub label: String,
    /// Genre, puis emplacement ou état.
    pub info: String,
    /// Où c'est monté.
    pub at: Option<PathBuf>,
    /// Octets libres et en tout.
    pub space: Option<(u64, u64)>,
}

impl Place {
    fn new(what: What, label: impl Into<String>, info: impl Into<String>, at: Option<PathBuf>) -> Place {
        let space = at.as_deref().filter(|_| matches!(what, What::Root | What::Volume(_))).and_then(space);
        Place { what, label: label.into(), info: info.into(), at, space }
    }

    fn ssh(&self) -> bool {
        matches!(&self.what, What::Share(s) if s.ssh)
    }

    fn icon(&self) -> Icon {
        match self.what {
            What::Root | What::Volume(_) => Icon::Disk,
            What::Home => Icon::Folder,
            What::Share(ref s) if s.ssh => Icon::Server,
            What::Servers => Icon::Server,
            What::Share(_) | What::Network => Icon::Network,
            What::Trash => Icon::EmptyTrash,
        }
    }

    /// Volume qu'on peut démonter d'ici : jamais ceux du système.
    fn removable(&self) -> Option<crate::special::Mount> {
        match (&self.what, &self.at) {
            (What::Volume(d), Some(at)) if !d.is_empty() && crate::special::is_media(at) => Some(crate::special::Mount { dev: d.clone(), at: at.clone() }),
            _ => None,
        }
    }

    /// Boutons du haut pour cette ligne : icône, texte, bulle, commande.
    pub fn actions(&self) -> Option<(Icon, &'static str, &'static str, Cmd)> {
        Some(match &self.what {
            What::Volume(_) if self.at.is_none() => (Icon::Disk, tr!("Mount"), tr!("Mounts this volume and opens it"), Cmd::Enter),
            What::Volume(_) if self.removable().is_some() => (Icon::Eject, tr!("Eject"), tr!("Unmounts the volume so that it can be unplugged"), Cmd::Eject),
            What::Share(s) if s.ssh && self.at.is_none() => (Icon::Network, tr!("Connect"), tr!("Opens this server's folders"), Cmd::Enter),
            What::Share(s) if s.ssh => (Icon::Eject, tr!("Disconnect"), tr!("Closes the connection to this server"), Cmd::Eject),
            What::Share(_) if self.at.is_some() => (Icon::Eject, tr!("Disconnect"), tr!("Leaves this network share"), Cmd::Eject),
            What::Share(_) => (Icon::Network, tr!("Connect"), tr!("Opens this network share"), Cmd::Enter),
            What::Servers => (Icon::Add, tr!("New connection…"), tr!("Adds a connection to ~/.ssh/config"), Cmd::SshNew),
            What::Trash => (Icon::EmptyTrash, tr!("Empty the trash"), tr!("Permanently deletes everything in it, after confirmation"), Cmd::EmptyTrash),
            _ => return None,
        })
    }
}

fn space(p: &Path) -> Option<(u64, u64)> {
    rustix::fs::statvfs(p).ok().filter(|s| s.f_blocks > 0).map(|s| (s.f_bavail * s.f_frsize, s.f_blocks * s.f_frsize))
}

/// Disques montés ou non, d'après une ligne de `lsblk -P`.
fn volume(l: &str, root: &str) -> Option<Place> {
    let get = |k: &str| {
        let i = l.find(&format!("{k}=\""))? + k.len() + 2;
        Some(l[i..].split('"').next()?.replace("\\x20", " ")).filter(|s| !s.is_empty())
    };
    let (fs, dev) = (get("FSTYPE")?, get("NAME")?);
    let at = get("MOUNTPOINT");
    // Le disque du système a déjà sa ligne, sous quelque dossier que ce soit.
    if matches!(fs.as_str(), "swap" | "crypto_LUKS" | "LVM2_member" | "linux_raid_member") || dev == root || at.as_deref().is_some_and(|m| m == "/" || m == "[SWAP]") {
        return None;
    }
    let label = get("LABEL").unwrap_or_else(|| dev.trim_start_matches("/dev/").trim_start_matches("mapper/").into());
    let size = get("SIZE").unwrap_or_default();
    let info = match &at {
        Some(m) => format!("{fs}, {m}"),
        None => tr!("{fs}, {size}, not mounted"),
    };
    Some(Place::new(What::Volume(dev), label, info, at.map(Into::into)))
}

/// Partages montés par le système lui-même (fstab), depuis `mountinfo`.
fn remote(table: &str) -> Vec<(String, PathBuf, String)> {
    table
        .lines()
        .filter_map(|l| {
            let (a, b) = l.split_once(" - ")?;
            let (fs, dev) = b.split_once(' ')?;
            let at = a.split(' ').nth(4)?.replace("\\040", " ");
            let known = matches!(fs, "nfs" | "nfs4" | "cifs" | "smb3" | "9p" | "fuse.sshfs" | "fuse.rclone");
            known.then(|| (dev.split(' ').next().unwrap_or(dev).replace("\\040", " "), at.into(), fs.trim_start_matches("fuse.").into()))
        })
        .collect()
}

fn root_device(table: &str) -> String {
    let of = |l: &str| {
        let (a, b) = l.split_once(" - ")?;
        (a.split(' ').nth(4)? == "/").then(|| b.split(' ').nth(1).unwrap_or("").to_string())
    };
    table.lines().filter_map(of).next_back().unwrap_or_default()
}

/// Partages réseau, puis serveurs SSH : ouverts, en favori ou configurés.
fn shares(marks: &[(String, PathBuf)]) -> Vec<Place> {
    let up = net::mounts();
    let mut shares: Vec<Share> = up.iter().map(|m| m.0.clone()).collect();
    for s in marks.iter().filter_map(|m| net::split(&m.1)).map(|x| x.0) {
        if !shares.iter().any(|x| x.same(&s)) {
            shares.push(s);
        }
    }
    // Les serveurs SSH après les partages, dans l'ordre de leur configuration.
    let servers = crate::ssh::configured(&crate::ssh::dir());
    let extra: Vec<Share> = servers.iter().map(|s| s.share()).filter(|s| !shares.iter().any(|x| x.same(s))).collect();
    shares.extend(extra);
    let rank = |s: &Share| {
        let i = servers.iter().position(|x| x.share().same(s));
        (s.ssh, i.is_none(), i)
    };
    shares.sort_by_key(rank);
    let place = |s: Share| {
        let at = up.iter().find(|m| m.0.same(&s)).map(|m| m.1.clone());
        let state = if at.is_some() { tr!("connected") } else { tr!("disconnected") };
        // Un favori posé sur le partage lui donne son nom.
        let named = marks.iter().find(|m| net::split(&m.1).is_some_and(|(x, rest)| x.same(&s) && rest.as_os_str().is_empty()));
        if s.ssh {
            let d = servers.iter().find(|x| x.share().same(&s)).map(|x| x.detail()).filter(|d| !d.is_empty());
            let info = d.map_or(String::new(), |d| format!(", {d}")) + if at.is_some() { tr!(", connected") } else { "" };
            return Place::new(What::Share(s.clone()), named.map_or_else(|| s.label(), |m| m.0.clone()), format!("SSH{info}"), at);
        }
        match named {
            Some(m) => Place::new(What::Share(s.clone()), m.0.clone(), format!("{}, {state}", s.label()), at),
            None => Place::new(What::Share(s.clone()), s.label(), tr!("network share, {state}"), at),
        }
    };
    shares.into_iter().map(place).collect()
}

/// Tout ce qu'il y a à montrer, les deux niveaux ensemble (voir `level`).
/// `marks` : partages connus par les favoris.
fn gather(marks: &[(String, PathBuf)]) -> Vec<Place> {
    let table = std::fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
    let root = root_device(&table);
    let mut v = vec![
        Place::new(What::Root, tr!("System"), "/", Some("/".into())),
        Place::new(What::Home, tr!("Home folder"), tilde(&home()), Some(home())),
    ];
    let o = Command::new("lsblk").args(["-Ppo", "NAME,LABEL,SIZE,FSTYPE,MOUNTPOINT,TYPE"]).output();
    v.extend(o.iter().flat_map(|o| std::str::from_utf8(&o.stdout).unwrap_or("").lines()).filter_map(|l| volume(l, &root)));
    // Ni place libre ni lecture : un serveur muet bloquerait tout.
    v.extend(remote(&table).into_iter().map(|(dev, at, fs)| {
        let info = format!("{fs}, {}", at.display());
        Place { what: What::Volume(String::new()), label: dev, info, at: Some(at), space: None }
    }));
    let (ssh, shares): (Vec<_>, Vec<_>) = shares(marks).into_iter().partition(Place::ssh);
    v.extend(shares);
    {
        let (n, on) = (ssh.len(), ssh.iter().filter(|p| p.at.is_some()).count());
        let info = if n == 0 { tr!("no saved connections").into() } else { trn!(n, "{n} server", "{n} servers") + &if on > 0 { trn!(on, ", {on} connected", ", {on} connected") } else { String::new() } };
        v.push(Place::new(What::Servers, i18n::tr(SERVERS), info, None));
    }
    v.push(Place::new(What::Network, tr!("Network"), tr!("nearby devices and shares"), None));
    v.push(Place::new(What::Trash, tr!("Trash"), "", None));
    v.extend(ssh);
    v
}

/// Ce qui change quand un disque arrive, part, se monte ou se démonte.
fn stamp() -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = rustc_hash::FxHasher::default();
    std::fs::read("/proc/self/mountinfo").unwrap_or_default().hash(&mut h);
    let mut d: Vec<_> = std::fs::read_dir("/sys/class/block").into_iter().flatten().flatten().map(|e| e.file_name()).collect();
    d.sort();
    d.hash(&mut h);
    let mut n: Vec<_> = net::mounts().into_iter().map(|m| m.1).collect();
    n.sort();
    n.hash(&mut h);
    std::fs::metadata(crate::ssh::dir().join("config")).and_then(|m| m.modified()).ok().hash(&mut h);
    h.finish() | 1
}

static SEEN: AtomicU64 = AtomicU64::new(0);

/// Relit à côté ; `always` : même si rien n'a bougé.
fn refresh(marks: Vec<(String, PathBuf)>, always: bool, tx: Sender<Msg>, ctx: egui::Context) {
    std::thread::spawn(move || {
        let s = stamp();
        if SEEN.swap(s, Relaxed) != s || always {
            let _ = tx.send(Msg::Places(gather(&marks)));
            ctx.request_repaint();
        }
    });
}

fn mount(dev: String, slot: usize, tx: Sender<Msg>, ctx: egui::Context) {
    std::thread::spawn(move || {
        let m = match Command::new("udisksctl").args(["mount", "-b", &dev]).output() {
            Ok(o) if o.status.success() => {
                let s = String::from_utf8_lossy(&o.stdout).trim().trim_end_matches('.').to_string();
                match s.split_once(" at ") {
                    Some((_, p)) => Msg::Go(slot, p.into()),
                    _ => Msg::Toast(tr!("{dev} is mounted"), false),
                }
            }
            Ok(o) => Msg::Toast(String::from_utf8_lossy(&o.stderr).lines().next().unwrap_or(tr!("failed")).into(), true),
            Err(_) => Msg::Toast(tr!("udisksctl not found (package udisks2)").into(), true),
        };
        let _ = tx.send(m);
        ctx.request_repaint();
    });
}

/// Un des deux niveaux : les serveurs SSH, ou tout le reste.
fn level(v: &[Place], servers: bool) -> Vec<Place> {
    v.iter().filter(|p| p.ssh() == servers).cloned().collect()
}

/// Ligne à mettre sous le curseur en venant de ce dossier.
fn row_of(v: &[Place], from: &Path) -> usize {
    let deep = |p: &Place| match (&p.what, &p.at) {
        (What::Trash | What::Network, _) | (_, None) => None,
        (_, Some(at)) => from.starts_with(at).then(|| at.as_os_str().len()),
    };
    (0..v.len()).filter_map(|i| Some((deep(&v[i])?, i))).max().map_or(0, |x| x.1)
}

impl Tab {
    pub fn places(&self) -> Option<&Arc<Vec<Place>>> {
        if let Source::Places(v) = &self.src { Some(v) } else { None }
    }

    pub fn place(&self) -> Option<&Place> {
        self.places()?.get(self.cur)
    }

    /// Au niveau des serveurs SSH, sous « Ordinateur ».
    pub fn in_servers(&self) -> bool {
        self.places().is_some_and(|v| v.first().is_some_and(Place::ssh))
    }

    /// Adresse de la vue affichée, voir `view_of`.
    pub fn view_path(&self) -> &'static Path {
        Path::new(if self.in_servers() { AT_SERVERS } else { AT_COMPUTER })
    }

    fn set_places(&mut self, v: Arc<Vec<Place>>, cur: usize) {
        self.view = vec![UP; v.len()];
        self.cur = cur.min(v.len().saturating_sub(1));
        self.src = Source::Places(v);
    }
}

/// Commandes de fichiers : sans objet ici.
pub fn blocked(c: Cmd) -> bool {
    use Cmd::*;
    matches!(
        c,
        OpenWith | View | Edit | EditTerm | Copy | Move | Duplicate | Mkdir | Create | Trash | Delete | Rename | MultiRename | Pack | Unpack | UnpackHere | UnpackAll | Link | Props
            | ClipCopy | ClipCut | ClipPaste | ClipPasteForce | CopyPath | CopyDir | CopyName | CopyStem | Seek | Filter | Compare | CompareHead | CompareDirs | Sync | Restore
            | SelectMask | UnselectMask | RotateLeft | RotateRight
    )
}

impl App {
    fn shares_known(&self) -> Vec<(String, PathBuf)> {
        self.st.bookmarks.iter().filter(|b| net::split(&b.path).is_some()).map(|b| (b.name.clone(), b.path.clone())).collect()
    }

    /// Affiche « Ordinateur » dans ce panneau.
    pub fn computer(&mut self, slot: usize) {
        if self.panels[slot].tab().term().is_some() {
            // Un terminal reste un terminal : un onglet s'ouvre à côté.
            self.new_tab_at(slot, "/".into(), None);
        }
        // Un instant suffit d'ordinaire : la liste arrive complète, d'un coup.
        let (tx, rx) = std::sync::mpsc::channel();
        refresh(self.shares_known(), true, tx, self.ctx.clone());
        let v = match rx.recv_timeout(Duration::from_millis(80)) {
            Ok(Msg::Places(v)) => v,
            _ => {
                refresh(self.shares_known(), true, self.tx.clone(), self.ctx.clone());
                vec![Place::new(What::Root, tr!("System"), "/", Some("/".into()))]
            }
        };
        // Un serveur SSH, ou leur liste, est derrière une seule ligne.
        let t = self.panels[slot].tab();
        let row = row_of(&v, &t.dir);
        let outer = level(&v, false);
        let row = if t.in_servers() || v[row].ssh() { outer.iter().position(|p| p.what == What::Servers).unwrap_or(0) } else { outer.iter().position(|p| *p == v[row]).unwrap_or(0) };
        self.show_places(slot, outer, row);
    }

    /// Affiche les serveurs SSH, un niveau sous « Ordinateur ».
    pub fn servers(&mut self, slot: usize) {
        let v = level(&shares(&self.shares_known()), true);
        if v.is_empty() {
            self.computer(slot);
            return self.say(tr!("No SSH servers: “New connection…” adds one"));
        }
        if self.panels[slot].tab().term().is_some() {
            self.new_tab_at(slot, "/".into(), None);
        }
        let row = row_of(&v, &self.panels[slot].tab().dir);
        self.show_places(slot, v, row);
    }

    fn show_places(&mut self, slot: usize, v: Vec<Place>, row: usize) {
        self.drop_listing(slot);
        let p = &mut self.panels[slot];
        (p.rename, p.multi, p.path_edit) = (None, None, None);
        let t = p.tab_mut();
        let old = std::mem::replace(&mut t.dir, "/".into());
        if let Some(e) = t.current().map(|e| e.name.clone()) {
            t.mem.insert(old.clone(), e);
        }
        if old != t.dir {
            t.back.push(old);
            t.fwd.clear();
        }
        t.replace(Default::default());
        t.marks.clear();
        t.filter.clear();
        (t.stale, t.sorting, t.loaded, t.admin, t.remote, t.space, t.top) = (false, false, true, false, false, None, 0.0);
        t.set_places(Arc::new(v), row);
        self.attach(slot);
    }

    pub fn on_places(&mut self, v: Vec<Place>) {
        let [outer, servers] = [false, true].map(|s| Arc::new(level(&v, s)));
        for t in self.panels.iter_mut().flat_map(|p| &mut p.tabs) {
            let Some(was) = t.place().map(|p| p.what.clone()).or_else(|| t.places().map(|_| What::Root)) else { continue };
            // Le dernier serveur retiré, il ne reste que le niveau du dessus.
            let v = if t.in_servers() && !servers.is_empty() { &servers } else { &outer };
            let cur = v.iter().position(|p| p.what == was).unwrap_or(t.cur);
            t.set_places(v.clone(), cur);
        }
    }

    pub fn reload_places(&self) {
        refresh(self.shares_known(), true, self.tx.clone(), self.ctx.clone());
    }

    /// À chaque image : tant que la vue est affichée, un coup d'œil par seconde.
    pub fn watch_places(&mut self) {
        const EVERY: Duration = Duration::from_secs(1);
        if !self.panels.iter().any(|p| p.tab().places().is_some()) {
            return;
        }
        if self.places_at.elapsed() >= EVERY {
            self.places_at = std::time::Instant::now();
            refresh(self.shares_known(), false, self.tx.clone(), self.ctx.clone());
        }
        self.ctx.request_repaint_after(EVERY.saturating_sub(self.places_at.elapsed()).max(Duration::from_millis(20)));
    }

    /// Entrée sur une ligne.
    pub fn open_place(&mut self) {
        let s = self.focus;
        let Some(p) = self.tab().place().cloned() else { return };
        match (p.what, p.at) {
            (What::Servers, _) => self.servers(s),
            (What::Network, _) => self.run(Cmd::Network),
            (What::Trash, _) => self.run(Cmd::GoTrash),
            (What::Share(sh), Some(_)) if sh.ssh => self.join(s, sh, PathBuf::new(), None, false),
            (_, Some(at)) => self.go(s, at, None),
            (What::Share(sh), None) => self.join(s, sh, PathBuf::new(), None, false),
            (What::Volume(dev), None) => {
                self.say(tr!("Mounting “{}”…", p.label));
                mount(dev, s, self.tx.clone(), self.ctx.clone());
            }
            _ => {}
        }
    }

    /// Éjecte ou déconnecte la ligne du curseur.
    pub fn eject_place(&mut self) {
        let Some(p) = self.tab().place().cloned() else { return };
        match (p.removable(), p.what, p.at) {
            (Some(m), ..) => self.eject(m),
            (_, What::Share(s), Some(_)) => self.leave_share(s),
            (_, What::Volume(_) | What::Share(_), None) => self.say(tr!("“{}” is not mounted", p.label)),
            _ => self.say(tr!("Nothing to eject here: choose a removable volume or a share")),
        }
    }
}

/// Une ligne : icône, nom, détail, et à droite la place occupée.
pub fn row(p: &Painter, th: &Theme, r: Rect, x: f32, place: &Place, size: f32, solid: bool) {
    let (cy, small) = (r.center().y, FontId::proportional(size - 1.5));
    let soft = if solid { mix(th.dim, th.bright, 0.5) } else { th.dim };
    // Un serveur SSH est toujours prêt : c'est « connecté » qui se remarque.
    let off = place.at.is_none() && !place.ssh() && matches!(place.what, What::Volume(_) | What::Share(_));
    let live = place.at.is_some() && place.ssh();
    crate::icons::paint(p, pos2(r.left() + 25.0, cy), place.icon(), th, if off { 0.45 } else { 1.0 });
    let mut right = r.right() - 18.0;
    if let Some((free, all)) = place.space {
        let used = 1.0 - free as f32 / all.max(1) as f32;
        let g = p.layout_no_wrap(human(all), small.clone(), soft);
        p.galley(pos2(right - g.size().x, cy - g.size().y / 2.0), g, soft);
        right -= 5.6 * size;
        if r.width() > 380.0 {
            let s = tr!("{} free", human(free));
            p.text(pos2(right, cy), Align2::RIGHT_CENTER, s, small.clone(), if solid { th.bright } else { th.text });
            right -= 8.0 * size;
        }
        if r.width() > 520.0 {
            let b = Rect::from_min_size(pos2(right - 90.0, cy - 3.0), vec2(90.0, 6.0));
            p.rect_filled(b, 3.0, mix(th.bg, th.text, 0.16));
            p.rect_filled(b.with_max_x(b.left() + (b.width() * used).max(4.0)), 3.0, if used > 0.92 { th.red } else { th.accent });
            right -= 104.0;
        }
    }
    let ink: Color32 = if off && !solid { th.dim } else { th.bright };
    let g = elide(p, &place.label, FontId::proportional(size), ink, right - x);
    let w = g.size().x;
    p.galley(pos2(x, cy - g.size().y / 2.0), g, ink);
    let left = x + w + 14.0;
    if right - left > 50.0 && !place.info.is_empty() {
        let ink = if live { th.green } else { soft };
        let g = elide(p, &place.info, small, ink, right - left);
        p.galley(pos2(left, cy - g.size().y / 2.0), g, ink);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volumes_lus() {
        let v = volume(r#"NAME="/dev/sda1" LABEL="MA CLE" SIZE="14,9G" FSTYPE="vfat" MOUNTPOINT="/run/media/f/MA CLE" TYPE="part""#, "/dev/x").unwrap();
        assert_eq!((v.label.as_str(), v.removable().map(|m| m.dev).as_deref(), v.actions().unwrap().1), ("MA CLE", Some("/dev/sda1"), "Éjecter"));
        let v = volume(r#"NAME="/dev/sdb1" LABEL="" SIZE="1T" FSTYPE="ext4" MOUNTPOINT="" TYPE="part""#, "/dev/x").unwrap();
        assert_eq!((v.label.as_str(), v.info.as_str(), v.actions().unwrap().1), ("sdb1", "ext4, 1T, non monté", "Monter"));
        // Une partition du système ne s'éjecte pas ; son disque n'a qu'une ligne.
        let v = volume(r#"NAME="/dev/nvme0n1p4" LABEL="EFI" SIZE="2G" FSTYPE="vfat" MOUNTPOINT="/boot" TYPE="part""#, "/dev/x").unwrap();
        assert!(v.removable().is_none() && v.actions().is_none());
        assert!(volume(r#"NAME="/dev/mapper/r" LABEL="R" SIZE="1T" FSTYPE="btrfs" MOUNTPOINT="/home" TYPE="crypt""#, "/dev/mapper/r").is_none());
        assert!(volume(r#"NAME="/dev/a" LABEL="" SIZE="1G" FSTYPE="crypto_LUKS" MOUNTPOINT="" TYPE="part""#, "").is_none());
        assert!(volume(r#"NAME="/dev/sdb" LABEL="" SIZE="1G" FSTYPE="" MOUNTPOINT="" TYPE="disk""#, "").is_none());
    }

    #[test]
    fn table_des_montages() {
        let t = "30 1 0:26 /@ / rw shared:1 - btrfs /dev/mapper/r rw\n40 30 0:50 / /mnt/mon\\040nas rw - nfs4 nas:/films rw\n41 30 0:51 / /proc rw - proc proc rw\n";
        assert_eq!(root_device(t), "/dev/mapper/r");
        assert_eq!(remote(t), [("nas:/films".to_string(), PathBuf::from("/mnt/mon nas"), "nfs4".to_string())]);
    }

    #[test]
    fn adresses_des_vues() {
        assert_eq!([AT_COMPUTER, AT_SERVERS, "/", "/places:ssh"].map(|p| view_of(Path::new(p))), [Some(false), Some(true), None, None]);
        let mut t = Tab::new("/".into(), crate::listing::Sort::Name, false);
        for (w, ssh) in [(What::Root, false), (What::Share(Share::ssh("web", None, None)), true)] {
            t.set_places(Arc::new(vec![Place { what: w, label: String::new(), info: String::new(), at: None, space: None }]), 0);
            assert_eq!(view_of(&t.folder().unwrap().1), Some(ssh));
        }
    }

    #[test]
    fn serveurs_a_part() {
        let p = |w| Place { what: w, label: String::new(), info: String::new(), at: None, space: None };
        let v = [p(What::Root), p(What::Share(Share::new("nas", None, "films"))), p(What::Servers), p(What::Trash), p(What::Share(Share::ssh("web", None, None)))];
        assert_eq!(level(&v, false), v[..4]);
        assert_eq!(level(&v, true), v[4..]);
    }

    #[test]
    fn retour_sur_la_bonne_ligne() {
        let p = |w, at: &str| Place { what: w, label: String::new(), info: String::new(), at: Some(at.into()), space: None };
        let v = [p(What::Root, "/"), p(What::Home, "/home/f"), p(What::Volume("/dev/s".into()), "/run/media/f/CLE")];
        let at = |d: &str| row_of(&v, Path::new(d));
        assert_eq!((at("/"), at("/etc"), at("/home/f/a"), at("/run/media/f/CLE/x")), (0, 0, 1, 2));
    }
}
