//! Créer ou modifier une connexion SSH, dans `~/.ssh/config`.
//!
//! Seules les lignes changées sont réécrites : commentaires, ordre et options
//! inconnues restent en place. `ssh` relit le résultat avant qu'il ne remplace
//! le fichier.

use i18n::tr;
use crate::app::{App, Msg};
use crate::dialogs::{modal, wipe, Dialog};
use crate::flair;
use crate::icons::Icon;
use crate::net::{self, Login, Share};
use crate::ssh::{self, words, Server};
use crate::theme::Theme;
use egui::{vec2, Align, Context, Key, Layout, RichText, Ui};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Clone, Default, PartialEq, Debug)]
struct Fields {
    alias: String,
    host: String,
    user: String,
    port: String,
    key: String,
}

const KEYS: [&str; 4] = ["HostName", "User", "Port", "IdentityFile"];

impl Fields {
    fn values(&self) -> [&str; 4] {
        [&self.host, &self.user, &self.port, &self.key]
    }

    fn trimmed(&self) -> Fields {
        let t = |s: &String| s.trim().to_string();
        Fields { alias: t(&self.alias), host: t(&self.host), user: t(&self.user), port: t(&self.port), key: t(&self.key) }
    }

    fn check(&self) -> Result<(), String> {
        let plain = |s: &str| !s.starts_with('-') && !s.chars().any(|c| c.is_whitespace() || c.is_control() || "\"'#\\".contains(c));
        if !ssh::safe(&self.alias) {
            return Err(tr!("Name: letters without accents, digits, and “.”, “-” or “_”").into());
        }
        if self.host.is_empty() || !plain(&self.host) {
            return Err(tr!("Address: a host name or an IP address, without spaces").into());
        }
        if !plain(&self.user) {
            return Err(tr!("User: no spaces or quotes").into());
        }
        if !self.port.is_empty() && !self.port.parse::<u16>().is_ok_and(|p| p > 0) {
            return Err(tr!("Port: a number from 1 to 65535").into());
        }
        if self.key.chars().any(|c| c == '"' || c.is_control()) {
            return Err(tr!("Key: a path without quotes").into());
        }
        Ok(())
    }
}

fn key_of(l: &str) -> String {
    words(l).first().map_or(String::new(), |k| k.to_ascii_lowercase())
}

/// Lignes du bloc de cet alias : celle de `Host`, puis la fin.
fn block(lines: &[String], alias: &str) -> Option<(usize, usize)> {
    let at = lines.iter().position(|l| key_of(l) == "host" && words(l)[1..].iter().any(|h| h == alias))?;
    let end = (at + 1..lines.len()).find(|i| matches!(key_of(&lines[*i]).as_str(), "host" | "match")).unwrap_or(lines.len());
    Some((at, end))
}

fn value(l: &str) -> String {
    words(l).get(1..).unwrap_or_default().join(" ")
}

fn load(text: &str, alias: &str) -> Option<Fields> {
    let lines: Vec<String> = text.lines().map(Into::into).collect();
    let (at, end) = block(&lines, alias)?;
    let get = |k: &str| lines[at + 1..end].iter().find(|l| key_of(l) == k.to_ascii_lowercase()).map_or(String::new(), |l| value(l));
    let [host, user, port, key] = KEYS.map(get);
    Some(Fields { alias: alias.into(), host, user, port, key })
}

/// Le fichier avec cette connexion : modifiée si `old` la nomme, sinon ajoutée.
fn written(text: &str, old: Option<&str>, f: &Fields) -> Result<String, String> {
    let mut lines: Vec<String> = text.lines().map(Into::into).collect();
    if old != Some(&f.alias) && block(&lines, &f.alias).is_some() {
        return Err(tr!("“{}” already exists", f.alias));
    }
    let line = |k: &str, v: &str| if v.contains([' ', '#']) { format!("{k} \"{v}\"") } else { format!("{k} {v}") };
    let Some(old) = old else {
        let mut new = vec![format!("Host {}", f.alias)];
        new.extend(KEYS.iter().zip(f.values()).filter(|x| !x.1.is_empty()).map(|(k, v)| format!("    {}", line(k, v))));
        // La première valeur l'emporte : passer devant un « Host * » qui en impose une.
        let all = |l: &String| (key_of(l) == "host" && words(l)[1..].iter().any(|h| h == "*")) || (key_of(l) == "match" && value(l).eq_ignore_ascii_case("all"));
        let rival = (0..lines.len()).filter(|i| all(&lines[*i])).find(|i| {
            let body = lines[i + 1..].iter().take_while(|l| !matches!(key_of(l).as_str(), "host" | "match"));
            body.into_iter().any(|l| KEYS.iter().any(|k| key_of(l) == k.to_ascii_lowercase()))
        });
        if let Some(mut i) = rival {
            while i > 0 && lines[i - 1].trim_start().starts_with('#') {
                i -= 1;
            }
            new.push(String::new());
            lines.splice(i..i, new);
        } else {
            while lines.last().is_some_and(|l| l.trim().is_empty()) {
                lines.pop();
            }
            if !lines.is_empty() {
                lines.push(String::new());
            }
            lines.extend(new);
        }
        return Ok(lines.join("\n") + "\n");
    };
    let (at, mut end) = block(&lines, old).ok_or_else(|| tr!("“{old}” is no longer in this file"))?;
    if old != f.alias {
        // Les autres noms de la même ligne restent.
        let names: Vec<String> = words(&lines[at])[1..].iter().map(|h| if h == old { f.alias.clone() } else { h.clone() }).collect();
        let pad: String = lines[at].chars().take_while(|c| c.is_whitespace()).collect();
        lines[at] = format!("{pad}Host {}", names.join(" "));
    }
    let pad = lines[at + 1..end].iter().find(|l| !key_of(l).is_empty()).map_or("    ".into(), |l| l.chars().take_while(|c| c.is_whitespace()).collect::<String>());
    let mut put = at + 1;
    for (k, v) in KEYS.iter().zip(f.values()) {
        match (at + 1..end).find(|i| key_of(&lines[*i]) == k.to_ascii_lowercase()) {
            Some(i) if v.is_empty() => {
                lines.remove(i);
                end -= 1;
            }
            Some(i) => {
                if value(&lines[i]) != v {
                    lines[i] = format!("{pad}{}", line(k, v));
                }
                put = i + 1;
            }
            None if v.is_empty() => {}
            None => {
                lines.insert(put, format!("{pad}{}", line(k, v)));
                (put, end) = (put + 1, end + 1);
            }
        }
    }
    Ok(lines.join("\n") + "\n")
}

/// Le fichier avec, sous le bloc de `from`, sa copie au nom de `alias` : les
/// options que la fenêtre ne montre pas suivent aussi.
fn cloned(text: &str, from: &str, alias: &str) -> Result<String, String> {
    let mut lines: Vec<String> = text.lines().map(Into::into).collect();
    if block(&lines, alias).is_some() {
        return Err(tr!("“{}” already exists", alias));
    }
    let (at, end) = block(&lines, from).ok_or_else(|| tr!("“{old}” is no longer in this file", old = from))?;
    // Les commentaires de la fin parlent du bloc suivant.
    let to = (at..end).rev().find(|&i| !key_of(&lines[i]).is_empty()).map_or(at + 1, |i| i + 1);
    let pad: String = lines[at].chars().take_while(|c| c.is_whitespace()).collect();
    let mut new = vec![String::new(), format!("{pad}Host {alias}")];
    new.extend_from_slice(&lines[at + 1..to]);
    if lines.get(to).is_some_and(|l| !l.trim().is_empty()) {
        new.push(String::new());
    }
    lines.splice(to..to, new);
    Ok(lines.join("\n") + "\n")
}

/// Premier nom libre : « web-2 », « web-3 »… En minuscules, comme gvfs les veut.
fn free_name(alias: &str, taken: &[Server]) -> String {
    let a = alias.to_lowercase();
    (2..).map(|n| format!("{a}-{n}")).find(|n| !taken.iter().any(|s| s.alias == *n)).unwrap_or_default()
}

/// Le fichier sans cette connexion, et les lignes qui en partent. `None` : elle
/// n'y est pas.
fn removed(text: &str, alias: &str) -> Option<(String, Vec<String>)> {
    let mut lines: Vec<String> = text.lines().map(Into::into).collect();
    let mut gone = vec![];
    while let Some((at, end)) = block(&lines, alias) {
        let names: Vec<String> = words(&lines[at])[1..].iter().filter(|h| *h != alias).cloned().collect();
        if !names.is_empty() {
            // Les autres noms de la même ligne gardent leur bloc.
            let pad: String = lines[at].chars().take_while(|c| c.is_whitespace()).collect();
            gone.push(lines[at].clone());
            lines[at] = format!("{pad}Host {}", names.join(" "));
            continue;
        }
        // Un commentaire collé au-dessus part avec ; ceux d'en dessous parlent du suivant.
        let from = (0..at).rev().take_while(|&i| lines[i].trim_start().starts_with('#')).last().unwrap_or(at);
        let mut to = (at..end).rev().find(|&i| !key_of(&lines[i]).is_empty()).map_or(at + 1, |i| i + 1);
        gone.extend_from_slice(&lines[from..to]);
        while (from == 0 || lines[from - 1].trim().is_empty()) && lines.get(to).is_some_and(|l| l.trim().is_empty()) {
            to += 1;
        }
        lines.drain(from..to);
    }
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    let text = if lines.is_empty() { String::new() } else { lines.join("\n") + "\n" };
    (!gone.is_empty()).then_some((text, gone))
}

/// `RemoteCommand` interdit sftp ; ces lignes le lèvent pour sftp seulement.
fn unlocked(text: &str) -> bool {
    let mut on = false;
    text.lines().any(|l| {
        let k = key_of(l);
        if matches!(k.as_str(), "host" | "match") {
            on = k == "match" && value(l).eq_ignore_ascii_case("sessiontype subsystem");
        }
        on && k == "remotecommand" && value(l).eq_ignore_ascii_case("none")
    })
}

fn unlock(text: &str) -> String {
    // Des options avant tout « Host » valent pour tous : ne pas les happer.
    let loose = text.lines().map(key_of).find(|k| !k.is_empty()).is_some_and(|k| k != "host" && k != "match");
    format!("# Open folders (sftp) despite a RemoteCommand\nMatch sessiontype subsystem\n    RemoteCommand none\n\n{}{text}", if loose { "Match all\n" } else { "" })
}

/// Lève l'obstacle dans `~/.ssh/config`, s'il ne l'est pas déjà.
pub fn unlock_config(alias: &str) -> Result<(), String> {
    // Deux connexions à la fois : une seule écrit.
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let f = ssh::dir().join("config");
    let t = read(&f)?;
    if unlocked(&t) { Ok(()) } else { save(&f, &unlock(&t), alias) }
}

/// Remplace le fichier si `ssh` accepte le nouveau.
fn save(f: &Path, text: &str, alias: &str) -> Result<(), String> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
    let err = |e: std::io::Error| tr!("{}: {e}", crate::util::tilde(f));
    // Un lien (dotfiles) reste un lien.
    let f = &std::fs::canonicalize(f).unwrap_or_else(|_| f.into());
    let dir = f.parent().ok_or(tr!("invalid path"))?;
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir).map_err(err)?;
    let mode = std::fs::metadata(f).map_or(0o600, |m| m.permissions().mode() & 0o777);
    let tmp = dir.join(format!(".archcommander-{}", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let r = (|| {
        let mut o = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp).map_err(err)?;
        o.write_all(text.as_bytes()).and_then(|_| o.sync_all()).map_err(err)?;
        let o = std::process::Command::new("ssh").arg("-F").arg(&tmp).args(["-G", "--", alias]).env("LC_ALL", "C.UTF-8").stdin(std::process::Stdio::null()).output().map_err(|_| tr!("ssh not found (package openssh)"))?;
        if !o.status.success() {
            let e = String::from_utf8_lossy(&o.stderr).into_owned();
            return Err(tr!("ssh rejects this file, nothing is changed: {}", e.lines().next().unwrap_or("").rsplit(": ").next().unwrap_or("")));
        }
        std::fs::set_permissions(&tmp, PermissionsExt::from_mode(mode)).map_err(err)?;
        std::fs::rename(&tmp, f).map_err(err)
    })();
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

fn read(f: &Path) -> Result<String, String> {
    match std::fs::read_to_string(f) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        r => r.map_err(|e| tr!("{}: {e}", crate::util::tilde(f))),
    }
}

/// Mot de passe tapé : effacé de la mémoire dès qu'il ne sert plus.
#[derive(Default)]
struct Secret(String);

impl Drop for Secret {
    fn drop(&mut self) {
        wipe(&mut self.0);
    }
}

const PASS: &str = "ssh-passe";

/// Suppression à confirmer.
pub struct Gone {
    alias: String,
    file: PathBuf,
    share: Share,
    lines: Vec<String>,
    note: String,
}

enum Did {
    Nothing,
    Save,
    Cancel,
    Delete,
    Browse,
}

pub struct Form {
    /// Alias modifié ; aucun : nouvelle connexion.
    old: Option<String>,
    /// Alias cloné, dans le même fichier.
    from: Option<String>,
    /// Compte du trousseau dont le clone reprend le mot de passe.
    copy: Option<String>,
    file: PathBuf,
    v: Fields,
    /// Va au trousseau du bureau, jamais dans le fichier. Vide : rien ne change.
    pass: Secret,
    /// Autres noms du même bloc, changés avec lui.
    also: Vec<String>,
    /// Proposé si un `RemoteCommand` empêche d'ouvrir ses dossiers.
    unlock: Option<bool>,
    fresh: bool,
    note: String,
}

impl Form {
    pub fn set_key(&mut self, key: String) {
        self.v.key = key;
    }

    fn new(v: Fields) -> Form {
        Form { old: None, from: None, copy: None, file: ssh::dir().join("config"), v, pass: Secret::default(), also: vec![], unlock: None, fresh: true, note: String::new() }
    }

    fn edit(s: &Server) -> Result<Form, String> {
        let text = read(&s.file)?;
        let v = load(&text, &s.alias).ok_or_else(|| tr!("“{}” is no longer in {}", s.alias, crate::util::tilde(&s.file)))?;
        let also = text.lines().map(words).find(|w| w.len() > 1 && w[0].eq_ignore_ascii_case("host") && w[1..].contains(&s.alias)).map_or(vec![], |w| w[1..].iter().filter(|h| **h != s.alias).cloned().collect());
        let unlock = (s.command && !unlocked(&read(&ssh::dir().join("config"))?)).then_some(true);
        Ok(Form { old: Some(s.alias.clone()), file: s.file.clone(), also, unlock, ..Form::new(v) })
    }

    fn clone_of(s: &Server, all: &[Server]) -> Result<Form, String> {
        let mut f = Form::edit(s)?;
        // La même machine que l'original, même s'il la tire de son nom.
        f.v.host = if f.v.host.is_empty() { s.alias.clone() } else { f.v.host.replace("%h", &s.alias) };
        f.v.alias = free_name(&s.alias, all);
        f.from = f.old.take();
        f.also.clear();
        Ok(f)
    }

    fn apply(&self) -> Result<String, String> {
        let v = self.v.trimmed();
        v.check()?;
        let key = match v.key.strip_prefix("~/") {
            Some(r) => crate::util::home().join(r),
            None => PathBuf::from(&v.key),
        };
        // « %h » et autres : à `ssh` de voir.
        if !v.key.is_empty() && !v.key.contains(['%', '$']) && (!key.is_absolute() || !key.is_file()) {
            return Err(tr!("Key: this file does not exist (full path, or from “~/”)").into());
        }
        let main = ssh::dir().join("config");
        if self.old.as_ref() != Some(&v.alias) && ssh::configured(&ssh::dir()).iter().any(|s| s.alias == v.alias) {
            return Err(tr!("“{}” already exists", v.alias));
        }
        // Relu maintenant : il a pu changer depuis l'ouverture.
        let text = read(&self.file)?;
        let mut text = match &self.from {
            Some(from) => written(&cloned(&text, from, &v.alias)?, Some(&v.alias), &v)?,
            None => written(&text, self.old.as_deref(), &v)?,
        };
        let open = self.unlock == Some(true);
        if open && self.file == main && !unlocked(&text) {
            text = unlock(&text);
        }
        save(&self.file, &text, &v.alias)?;
        if open && self.file != main {
            unlock_config(&v.alias)?;
        }
        Ok(v.alias)
    }
}

impl App {
    pub fn ssh_new(&mut self) {
        self.dialog = Some(Dialog::Ssh(Box::new(Form::new(Fields::default()))));
    }

    /// Serveur sous le curseur, ou celui du dossier affiché.
    fn ssh_here(&self) -> Option<Share> {
        let t = self.tab();
        let share = match t.place() {
            Some(p) => if let crate::places::What::Share(s) = &p.what { Some(s.clone()) } else { None },
            None => crate::net::split(&t.dir).map(|x| x.0),
        };
        share.filter(|s| s.ssh)
    }

    /// Demande confirmation, lignes à l'appui.
    pub fn ssh_delete(&mut self) {
        let Some(share) = self.ssh_here() else { return self.warn(tr!("Move to an SSH server first")) };
        let all = ssh::configured(&ssh::dir());
        let Some(s) = all.iter().find(|x| x.share().same(&share)) else {
            return self.warn(tr!("This connection is not in ~/.ssh/config: it comes from a favorite, or from a typed address"));
        };
        match read(&s.file).map(|t| removed(&t, &s.alias)) {
            Ok(Some((_, lines))) => self.dialog = Some(Dialog::SshDelete(Box::new(Gone { alias: s.alias.clone(), file: s.file.clone(), share, lines, note: String::new() }))),
            Ok(None) => self.warn(tr!("“{}” is no longer in {}", s.alias, crate::util::tilde(&s.file))),
            Err(e) => self.warn(e),
        }
    }

    pub fn ssh_delete_ui(&mut self, ctx: &Context, th: &Theme, g: &mut Gone) -> bool {
        let (mut ok, mut no) = (false, false);
        let close = modal(ctx, th, 560.0, "#ssh-supprimer", |ui| (ok, no) = confirm(ui, th, g));
        if !ok {
            return !(no || close);
        }
        // Relu maintenant : il a pu changer depuis l'ouverture.
        let res = read(&g.file).and_then(|t| match removed(&t, &g.alias) {
            Some((_, l)) if l != g.lines => Err(tr!("The file has just changed: close, then start again").into()),
            Some((t, _)) => save(&g.file, &t, &g.alias),
            None => Ok(()),
        });
        if let Err(e) = res {
            g.note = e;
            ctx.request_repaint();
            return true;
        }
        let account = g.share.account();
        std::thread::spawn(move || net::forget(&account));
        if g.share.mounted().is_some() {
            self.leave_share(g.share.clone());
        }
        self.say(tr!("{}: connection deleted", g.alias));
        self.reload_places();
        false
    }

    /// Range le mot de passe au trousseau, ou y suit un changement de nom.
    /// Avec `keep`, `old` garde le sien : c'est une copie.
    fn ssh_secret(&self, old: Option<String>, keep: bool, alias: &str, pass: String) {
        let Some(new) = ssh::configured(&ssh::dir()).iter().find(|s| s.alias == alias).map(|s| s.share().account()) else { return };
        let old = old.filter(|o| *o != new);
        if pass.is_empty() && old.is_none() {
            return;
        }
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let l = if pass.is_empty() { old.as_deref().and_then(net::recall) } else { Some(Login { user: String::new(), pass }) };
            let Some(l) = l else { return };
            if net::store(&new, &l) {
                old.iter().filter(|_| !keep).for_each(|o| net::forget(o));
            } else {
                let _ = tx.send(Msg::Toast(tr!("The password could not be kept (keyring locked, or package libsecret missing)").into(), true));
                ctx.request_repaint();
            }
        });
    }

    /// Modifie le serveur sous le curseur, ou celui du dossier affiché.
    pub fn ssh_edit(&mut self) {
        self.ssh_form(false);
    }

    /// Nouvelle connexion, à partir de ce même serveur.
    pub fn ssh_clone(&mut self) {
        self.ssh_form(true);
    }

    fn ssh_form(&mut self, clone: bool) {
        let Some(s) = self.ssh_here() else { return self.warn(tr!("Move to an SSH server first")) };
        let all = ssh::configured(&ssh::dir());
        let f = match all.iter().find(|x| x.share().same(&s)) {
            Some(x) if clone => Form::clone_of(x, &all),
            Some(x) => Form::edit(x),
            // Ouvert par son adresse : de quoi lui donner un nom.
            None => Ok(Form::new(Fields { alias: s.server.clone(), host: s.server.clone(), user: s.user.clone().unwrap_or_default(), port: s.port.map_or(String::new(), |p| p.to_string()), key: String::new() })),
        };
        match f {
            Ok(mut f) => {
                f.copy = clone.then(|| s.account());
                self.dialog = Some(Dialog::Ssh(Box::new(f)));
            }
            Err(e) => self.warn(e),
        }
    }

    pub fn ssh_ui(&mut self, ctx: &Context, th: &Theme, f: &mut Form) -> bool {
        let mut did = Did::Nothing;
        let close = modal(ctx, th, 560.0, "#ssh", |ui| did = form(ui, th, f));
        let keep = match did {
            Did::Save => {
                let was = f.old.as_ref().and_then(|o| ssh::configured(&ssh::dir()).iter().find(|s| s.alias == *o).map(|s| s.share().account()));
                match f.apply() {
                    Ok(n) => {
                        self.ssh_secret(was.or(f.copy.take()), f.old.is_none(), &n, std::mem::take(&mut f.pass.0));
                        self.say(tr!("{n}: connection saved"));
                        self.reload_places();
                        false
                    }
                    Err(e) => {
                        f.note = e;
                        ctx.request_repaint();
                        true
                    }
                }
            }
            Did::Delete => {
                self.ssh_delete();
                false
            }
            Did::Browse => {
                let k = f.v.key.trim();
                let at = if k.is_empty() { ssh::dir() } else { crate::util::expand_tilde(k) };
                self.browse(crate::pick::Target::SshKey, crate::pick::What::File, at);
                true
            }
            Did::Cancel => false,
            Did::Nothing => !close,
        };
        if !keep {
            // Efface aussi ce que le champ garde pour annuler une frappe.
            ctx.data_mut(|d| d.remove::<egui::text_edit::TextEditState>(egui::Id::unique(PASS)));
        }
        keep
    }
}

fn confirm(ui: &mut Ui, th: &Theme, g: &Gone) -> (bool, bool) {
    flair::hero(ui, th, Icon::EmptyTrash, th.red, &tr!("Delete {}?", g.alias), &tr!("These lines leave {}", crate::util::tilde(&g.file)));
    egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
        ui.add(egui::Label::new(RichText::new(g.lines.join("\n")).monospace().color(th.text)).wrap());
    });
    ui.add_space(8.0);
    ui.label(RichText::new(tr!("Its password kept in the keyring is forgotten too. Nothing changes on the server, and the key files stay.")).color(th.dim).small());
    if !g.note.is_empty() {
        ui.label(RichText::new(&g.note).color(th.red));
    }
    ui.add_space(10.0);
    let mut r = (false, false);
    ui.allocate_ui_with_layout(vec2(ui.available_width(), 34.0), Layout::right_to_left(Align::Center), |ui| {
        r.0 = flair::primary(ui, th, tr!("Delete"), th.red, true).clicked() || ui.input(|i| i.key_pressed(Key::Enter));
        r.1 = flair::quiet(ui, th, tr!("Cancel")).clicked();
    });
    r
}

fn form(ui: &mut Ui, th: &Theme, f: &mut Form) -> Did {
    let title = match (&f.old, &f.from) {
        (Some(old), _) => old.clone(),
        (_, Some(from)) => tr!("Clone of {}", from),
        _ => tr!("New SSH connection").into(),
    };
    flair::hero(ui, th, Icon::Server, th.accent, &title, &tr!("In {}", crate::util::tilde(&f.file)));
    let w = ui.available_width();
    let fresh = std::mem::take(&mut f.fresh).then(|| (0, f.v.alias.chars().count()));
    ui.spacing_mut().item_spacing.y = 8.0;
    flair::input(ui, th, w, "ssh-nom", Icon::Server, tr!("NAME"), &mut f.v.alias, tr!("the one to type after “ssh”"), fresh, th.accent);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        flair::input(ui, th, w - 138.0, "ssh-adresse", Icon::Network, tr!("ADDRESS"), &mut f.v.host, tr!("example.com or 10.0.0.2"), None, th.accent);
        flair::input(ui, th, 130.0, "ssh-port", Icon::Network, tr!("PORT"), &mut f.v.port, "22", None, th.accent);
    });
    flair::input(ui, th, w, "ssh-utilisateur", Icon::Person, tr!("USER"), &mut f.v.user, tr!("same as here"), None, th.accent);
    let look = flair::path(ui, th, w, "ssh-cle", Icon::Lock, tr!("PRIVATE KEY"), &mut f.v.key, tr!("the usual keys in ~/.ssh"), None, th.accent);
    let hint = if f.copy.is_some() { tr!("empty: same as the original; otherwise, kept in the keyring") } else if f.old.is_some() { tr!("empty: unchanged; otherwise, kept in the desktop keyring") } else { tr!("empty: asked if one is needed; otherwise, kept in the keyring") };
    flair::secret(ui, th, w, PASS, Icon::Lock, tr!("PASSWORD, OR KEY PASSPHRASE"), &mut f.pass.0, hint, th.accent);
    if let Some(on) = &mut f.unlock {
        ui.add_space(4.0);
        flair::switch(ui, th, on, tr!("Allow opening its folders"), tr!("Its RemoteCommand prevents it. Lifts it for sftp only, on all servers"), th.accent);
    }
    if !f.also.is_empty() {
        ui.label(RichText::new(tr!("Also changes: {}", f.also.join(", "))).color(th.yellow).small());
    }
    if !f.note.is_empty() {
        ui.label(RichText::new(&f.note).color(th.red));
    }
    ui.add_space(6.0);
    let ready = !f.v.alias.trim().is_empty() && !f.v.host.trim().is_empty();
    let mut did = if look { Did::Browse } else { Did::Nothing };
    ui.allocate_ui_with_layout(vec2(ui.available_width(), 34.0), Layout::right_to_left(Align::Center), |ui| {
        if flair::primary(ui, th, tr!("Save"), th.accent, ready).clicked() || (ready && ui.input(|i| i.key_pressed(Key::Enter))) {
            did = Did::Save;
        }
        if flair::quiet(ui, th, tr!("Cancel")).clicked() {
            did = Did::Cancel;
        }
        if f.old.is_some() {
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                if flair::quiet(ui, th, tr!("Delete…")).clicked() {
                    did = Did::Delete;
                }
            });
        }
    });
    did
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(alias: &str, host: &str, user: &str, port: &str, key: &str) -> Fields {
        Fields { alias: alias.into(), host: host.into(), user: user.into(), port: port.into(), key: key.into() }
    }

    const T: &str = "Host *\n    ServerAliveInterval 300\n\n# prod\nHost web base\n  HostName=10.0.0.2\n  # garder\n  User bob\n  RemoteCommand cd /srv && exec $SHELL -l\n\nHost nas\n    HostName nas.lan\n";

    #[test]
    fn modifier() {
        let v = load(T, "web").unwrap();
        assert_eq!(v, f("web", "10.0.0.2", "bob", "", ""));
        assert_eq!(written(T, Some("web"), &v).unwrap(), T);
        let t = written(T, Some("web"), &f("www", "10.0.0.2", "", "2222", "~/ma clé")).unwrap();
        assert_eq!(t, T.replace("Host web base", "Host www base").replace("  User bob\n", "").replace("10.0.0.2\n", "10.0.0.2\n  Port 2222\n  IdentityFile \"~/ma clé\"\n"));
        assert_eq!(load(&t, "www").unwrap().key, "~/ma clé");
        assert!(written(T, Some("web"), &f("nas", "x", "", "", "")).is_err());
        assert!(written(T, Some("absent"), &f("absent", "x", "", "", "")).is_err());
    }

    #[test]
    fn supprimer() {
        let gone = |t: &str, a: &str| removed(t, a).unwrap();
        assert_eq!(gone(T, "nas"), (T.replace("\nHost nas\n    HostName nas.lan\n", ""), vec!["Host nas".to_string(), "    HostName nas.lan".into()]));
        // Un nom parmi d'autres : le bloc reste aux autres.
        let (t, l) = gone(T, "web");
        assert_eq!((t.as_str(), l), (T.replace("Host web base", "Host base").as_str(), vec!["Host web base".to_string()]));
        // Seul : tout le bloc, et le commentaire collé au-dessus.
        let (t, l) = gone(&t, "base");
        assert_eq!((t.as_str(), l.len()), ("Host *\n    ServerAliveInterval 300\n\nHost nas\n    HostName nas.lan\n", 6));
        // Celui du suivant reste, comme ce qui est écrit pour tous.
        assert_eq!(gone("Host a\n  Port 1\n\n# b\nHost b\n  Port 2\n", "a").0, "# b\nHost b\n  Port 2\n");
        assert_eq!(gone("Host a\n", "a").0, "");
        assert!(removed(T, "absent").is_none() && removed(T, "Host").is_none());
    }

    #[test]
    fn cloner() {
        let b = "\nHost web-2\n  HostName=10.0.0.2\n  # garder\n  User bob\n  RemoteCommand cd /srv && exec $SHELL -l\n";
        let t = cloned(T, "web", "web-2").unwrap();
        // L'original et ses autres noms ne bougent pas.
        assert_eq!(t, T.replace("\nHost nas", &format!("{b}\nHost nas")));
        let t = written(&t, Some("web-2"), &f("web-2", "10.0.0.3", "bob", "", "")).unwrap();
        assert_eq!((load(&t, "web").unwrap().host, load(&t, "web-2").unwrap().host), ("10.0.0.2".into(), "10.0.0.3".into()));
        // Le commentaire du suivant reste avec lui.
        assert_eq!(cloned("Host a\n  Port 1\n# b\nHost b\n", "a", "c").unwrap(), "Host a\n  Port 1\n\nHost c\n  Port 1\n\n# b\nHost b\n");
        assert_eq!(cloned("Host a\n", "a", "c").unwrap(), "Host a\n\nHost c\n");
        assert!(cloned(T, "web", "nas").is_err() && cloned(T, "absent", "x").is_err());
        let s = |a: &str| Server { alias: a.into(), ..Default::default() };
        assert_eq!((free_name("Web", &[s("Web")]), free_name("web", &[s("web"), s("web-2")])), ("web-2".into(), "web-3".into()));
    }

    #[test]
    fn ajouter() {
        let v = f("neuf", "n.fr", "eve", "", "");
        let b = "Host neuf\n    HostName n.fr\n    User eve\n";
        assert_eq!(written("", None, &v).unwrap(), b);
        assert_eq!(written(T, None, &v).unwrap(), format!("{T}\n{b}"));
        assert!(written(T, None, &f("base", "x", "", "", "")).is_err());
        // Devant le « Host * » qui imposerait son utilisateur.
        assert_eq!(written("Host a\n\n# tous\nHost *\n  User x\n", None, &v).unwrap(), format!("Host a\n\n{b}\n# tous\nHost *\n  User x\n"));
        assert!(f("a b", "x", "", "", "").check().is_err() && f("a", "x\ny", "", "", "").check().is_err() && f("a", "x", "", "0", "").check().is_err());
        assert!(v.check().is_ok());
    }

    #[test]
    fn relu_par_ssh() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("ac-sshui-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let c = d.join("config");
        std::fs::write(&c, T).unwrap();
        std::fs::set_permissions(&c, PermissionsExt::from_mode(0o640)).unwrap();
        std::os::unix::fs::symlink(&c, d.join("lien")).unwrap();
        assert!(!unlocked(T) && unlocked(&unlock(T)));
        save(&d.join("lien"), &unlock(&format!("User tous\n{T}")), "web").unwrap();
        assert!(d.join("lien").is_symlink());
        assert_eq!(std::fs::metadata(&c).unwrap().permissions().mode() & 0o777, 0o640);
        let o = std::process::Command::new("ssh").arg("-F").arg(&c).args(["-G", "nas"]).output().unwrap();
        assert!(String::from_utf8_lossy(&o.stdout).contains("\nuser tous\n") || o.stdout.starts_with(b"user tous\n"));
        // Un fichier que ssh refuse ne remplace rien.
        let was = std::fs::read(&c).unwrap();
        assert!(save(&c, "Host a\n  Port zut\n", "a").is_err());
        assert_eq!(std::fs::read(&c).unwrap(), was);
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 2);
        std::fs::remove_dir_all(d).unwrap();
    }
}
