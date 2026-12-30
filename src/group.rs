//! Terminaux réunis dans un même onglet : un seul est affiché, les autres
//! continuent. À partir de deux, une seconde rangée les montre tous.

use crate::panel::name_of;
use crate::term::{Agent, Shell};
use std::path::{Path, PathBuf};

pub struct Terms {
    /// Jamais vide.
    list: Vec<Shell>,
    on: usize,
    /// Nom donné à la main au groupe ; il remplace celui du projet.
    pub name: Option<String>,
    /// Dossier du premier terminal, et la racine de son projet.
    base: (PathBuf, PathBuf),
}

/// Le dépôt git qui contient `dir`, sinon `dir`. Le dossier personnel n'est pas
/// un projet, même suivi par git.
fn project(dir: &Path) -> PathBuf {
    let home = crate::util::home();
    dir.ancestors().take_while(|d| *d != home).find(|d| d.join(".git").exists()).unwrap_or(dir).into()
}

/// S'il faut y aller, et à quel point : même ordre que les couleurs de l'icône.
fn urgency(agent: Agent, unseen: bool) -> u8 {
    match agent {
        Agent::None => 0,
        Agent::Blocked => 4,
        _ if unseen => 3,
        Agent::Working => 2,
        Agent::Idle => 1,
    }
}

/// Rang affiché une fois l'élément `i` retiré d'une liste qui en garde `left`.
fn after(on: usize, i: usize, left: usize) -> usize {
    (if on > i { on - 1 } else { on }).min(left.saturating_sub(1))
}

impl Terms {
    pub fn one(s: Shell) -> Terms {
        Terms { list: vec![s], on: 0, name: None, base: Default::default() }
    }
    /// `None` s'il n'y a aucun terminal.
    pub fn of(list: Vec<Shell>, on: usize, name: Option<String>) -> Option<Terms> {
        let on = on.min(list.len().checked_sub(1)?);
        let mut t = Terms { list, on, name, base: Default::default() };
        t.settle();
        Some(t)
    }

    pub fn shells(&self) -> &[Shell] {
        &self.list
    }
    pub fn shells_mut(&mut self) -> &mut [Shell] {
        &mut self.list
    }
    pub fn into_shells(self) -> Vec<Shell> {
        self.list
    }
    pub fn many(&self) -> bool {
        self.list.len() > 1
    }
    pub fn on(&self) -> usize {
        self.on
    }
    pub fn shown(&self) -> &Shell {
        &self.list[self.on]
    }
    pub fn shown_mut(&mut self) -> &mut Shell {
        &mut self.list[self.on]
    }
    pub fn select(&mut self, i: usize) {
        self.on = i % self.list.len();
    }

    /// Ajoute un terminal après celui affiché, et l'affiche.
    pub fn add(&mut self, s: Shell) {
        self.on += 1;
        self.list.insert(self.on, s);
        self.settle();
    }
    /// Reprend au bout les terminaux d'un autre onglet.
    pub fn join(&mut self, t: Terms) {
        self.on = self.list.len() + t.on;
        self.list.extend(t.list);
        self.name = self.name.take().or(t.name);
        self.settle();
    }
    /// Retire un terminal ; jamais le dernier.
    pub fn take(&mut self, i: usize) -> Option<Shell> {
        if !self.many() || i >= self.list.len() {
            return None;
        }
        let s = self.list.remove(i);
        self.on = after(self.on, i, self.list.len());
        self.settle();
        Some(s)
    }

    /// Met le terminal `i` au rang `at`, compté une fois lui retiré.
    pub fn shift(&mut self, i: usize, at: usize) {
        if i >= self.list.len() {
            return;
        }
        let shown = self.shown().id.clone();
        let s = self.list.remove(i);
        self.list.insert(at.min(self.list.len()), s);
        self.on = self.list.iter().position(|s| s.id == shown).unwrap_or(0);
        self.settle();
    }

    /// Un groupe d'un seul n'en est plus un ; le projet suit le premier terminal.
    pub fn settle(&mut self) {
        if !self.many() {
            self.name = None;
        } else if self.base.0 != self.list[0].dir {
            let d = self.list[0].dir.clone();
            self.base = (d.clone(), project(&d));
        }
    }

    /// Nom de l'onglet.
    pub fn title(&self, dir: &Path) -> String {
        if !self.many() {
            return self.shown().title(dir);
        }
        self.name.clone().unwrap_or_else(|| name_of(&self.base.1))
    }

    /// Nom d'un terminal dans la seconde rangée. À la racine du projet, le nom
    /// du dossier répéterait celui de l'onglet : le shell dit le sien.
    pub fn label(&self, i: usize) -> String {
        let s = &self.list[i];
        s.resting().filter(|_| s.dir == self.base.1).unwrap_or_else(|| s.title(&s.dir))
    }

    /// Celui dont l'état compte le plus : l'icône de l'onglet est la sienne.
    pub fn urgent(&self) -> &Shell {
        self.list.iter().max_by_key(|s| urgency(s.agent(), s.unseen())).unwrap_or(self.shown())
    }

    /// Où en sont les Claude, un par ligne.
    pub fn status(&self) -> Option<String> {
        let v: Vec<String> = (0..self.list.len()).filter_map(|i| {
            let s = self.list[i].status()?;
            Some(if self.many() { format!("{} — {s}", self.label(i)) } else { s })
        }).collect();
        (!v.is_empty()).then(|| v.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retirer_garde_le_bon() {
        // Avant, après, lui-même, et lui-même au bout.
        assert_eq!((after(2, 0, 3), after(1, 2, 3), after(1, 1, 3), after(3, 3, 3)), (1, 1, 1, 2));
    }

    #[test]
    fn le_plus_urgent() {
        use Agent::*;
        let mut v = [(None, false), (Working, false), (Idle, true), (Blocked, false), (Idle, false)];
        v.sort_by_key(|x| std::cmp::Reverse(urgency(x.0, x.1)));
        assert_eq!(v, [(Blocked, false), (Idle, true), (Working, false), (Idle, false), (None, false)]);
    }

    #[test]
    fn racine_du_projet() {
        let d = std::env::temp_dir().join(format!("ac-projet-{}", std::process::id()));
        std::fs::create_dir_all(d.join("a/.git")).unwrap();
        std::fs::create_dir_all(d.join("a/b/c")).unwrap();
        assert_eq!(project(&d.join("a/b/c")), d.join("a"));
        assert_eq!(project(&d), d);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// De vrais shells : réunir, séparer, nommer.
    #[test]
    fn groupe() {
        let (ctx, th) = (egui::Context::default(), crate::theme::Theme::load());
        let sh = |d: &str| Shell::open(&ctx, Path::new(d), 10, &th).unwrap();
        let mut t = Terms::one(sh("/usr"));
        assert!(!t.many() && t.take(0).is_none());
        t.add(sh("/etc"));
        assert_eq!((t.on(), t.title(Path::new("/etc")).as_str(), t.label(1).as_str()), (1, "usr", "etc"));
        t.join(Terms::one(sh("/tmp")));
        t.name = Some("à moi".into());
        assert_eq!((t.on(), t.shells().len(), t.title(Path::new("/")).as_str()), (2, 3, "à moi"));
        // Le terminal affiché le reste, qu'on le déplace ou qu'un autre le dépasse.
        t.shift(2, 0);
        assert_eq!((t.on(), t.shown().dir.as_path()), (0, Path::new("/tmp")));
        t.shift(1, 0);
        assert_eq!((t.on(), t.shells()[0].dir.as_path()), (1, Path::new("/usr")));
        t.shift(1, 9);
        assert_eq!((t.on(), t.shells()[1].dir.as_path()), (2, Path::new("/etc")));
        assert_eq!(t.take(0).unwrap().dir, Path::new("/usr"));
        assert_eq!((t.on(), t.shown().dir.as_path()), (1, Path::new("/tmp")));
        t.take(1);
        assert_eq!((t.on(), t.name.is_none(), t.title(Path::new("/etc")).as_str()), (0, true, "etc"));
    }
}
