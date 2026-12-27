//! Créer ou modifier une connexion SSH, dans `~/.ssh/config`.
//!
//! Seules les lignes changées sont réécrites : commentaires, ordre et options
//! inconnues restent en place. `ssh` relit le résultat avant qu'il ne remplace
//! le fichier.

use crate::app::App;
use crate::dialogs::{modal, Dialog};
use crate::flair;
use crate::icons::Icon;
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
            return Err("Nom : des lettres sans accent, des chiffres, et « . », « - » ou « _ »".into());
        }
        if self.host.is_empty() || !plain(&self.host) {
            return Err("Adresse : un nom de machine ou une adresse IP, sans espace".into());
        }
        if !plain(&self.user) {
            return Err("Utilisateur : sans espace ni guillemet".into());
        }
        if !self.port.is_empty() && !self.port.parse::<u16>().is_ok_and(|p| p > 0) {
            return Err("Port : un nombre de 1 à 65535".into());
        }
        if self.key.chars().any(|c| c == '"' || c.is_control()) {
            return Err("Clé : un chemin sans guillemet".into());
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
        return Err(format!("« {} » existe déjà", f.alias));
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
    let (at, mut end) = block(&lines, old).ok_or_else(|| format!("« {old} » n'est plus dans ce fichier"))?;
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
    format!("# Ouvrir les dossiers (sftp) malgré un RemoteCommand\nMatch sessiontype subsystem\n    RemoteCommand none\n\n{}{text}", if loose { "Match all\n" } else { "" })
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
    let err = |e: std::io::Error| format!("{} : {e}", crate::util::tilde(f));
    // Un lien (dotfiles) reste un lien.
    let f = &std::fs::canonicalize(f).unwrap_or_else(|_| f.into());
    let dir = f.parent().ok_or("chemin invalide")?;
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir).map_err(err)?;
    let mode = std::fs::metadata(f).map_or(0o600, |m| m.permissions().mode() & 0o777);
    let tmp = dir.join(format!(".archcommander-{}", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let r = (|| {
        let mut o = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp).map_err(err)?;
        o.write_all(text.as_bytes()).and_then(|_| o.sync_all()).map_err(err)?;
        let o = std::process::Command::new("ssh").arg("-F").arg(&tmp).args(["-G", "--", alias]).env("LC_ALL", "C.UTF-8").stdin(std::process::Stdio::null()).output().map_err(|_| "ssh est introuvable (paquet openssh)")?;
        if !o.status.success() {
            let e = String::from_utf8_lossy(&o.stderr).into_owned();
            return Err(format!("ssh refuse ce fichier, rien n'est changé : {}", e.lines().next().unwrap_or("").rsplit(": ").next().unwrap_or("")));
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
        r => r.map_err(|e| format!("{} : {e}", crate::util::tilde(f))),
    }
}

pub struct Form {
    /// Alias modifié ; aucun : nouvelle connexion.
    old: Option<String>,
    file: PathBuf,
    v: Fields,
    /// Autres noms du même bloc, changés avec lui.
    also: Vec<String>,
    /// Proposé si un `RemoteCommand` empêche d'ouvrir ses dossiers.
    unlock: Option<bool>,
    fresh: bool,
    note: String,
}

impl Form {
    fn new(v: Fields) -> Form {
        Form { old: None, file: ssh::dir().join("config"), v, also: vec![], unlock: None, fresh: true, note: String::new() }
    }

    fn edit(s: &Server) -> Result<Form, String> {
        let text = read(&s.file)?;
        let v = load(&text, &s.alias).ok_or_else(|| format!("« {} » n'est plus dans {}", s.alias, crate::util::tilde(&s.file)))?;
        let also = text.lines().map(words).find(|w| w.len() > 1 && w[0].eq_ignore_ascii_case("host") && w[1..].contains(&s.alias)).map_or(vec![], |w| w[1..].iter().filter(|h| **h != s.alias).cloned().collect());
        let unlock = (s.command && !unlocked(&read(&ssh::dir().join("config"))?)).then_some(true);
        Ok(Form { old: Some(s.alias.clone()), file: s.file.clone(), also, unlock, ..Form::new(v) })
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
            return Err("Clé : ce fichier n'existe pas (chemin complet, ou depuis « ~/ »)".into());
        }
        let main = ssh::dir().join("config");
        if self.old.as_ref() != Some(&v.alias) && ssh::configured(&ssh::dir()).iter().any(|s| s.alias == v.alias) {
            return Err(format!("« {} » existe déjà", v.alias));
        }
        // Relu maintenant : il a pu changer depuis l'ouverture.
        let mut text = written(&read(&self.file)?, self.old.as_deref(), &v)?;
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

    /// Modifie le serveur sous le curseur, ou celui du dossier affiché.
    pub fn ssh_edit(&mut self) {
        let t = self.tab();
        let share = match t.place() {
            Some(p) => if let crate::places::What::Share(s) = &p.what { Some(s.clone()) } else { None },
            None => crate::net::split(&t.dir).map(|x| x.0),
        };
        let Some(s) = share.filter(|s| s.ssh) else { return self.warn("Se placer d'abord sur un serveur SSH") };
        let f = match ssh::configured(&ssh::dir()).iter().find(|x| x.share().same(&s)) {
            Some(x) => Form::edit(x),
            // Ouvert par son adresse : de quoi lui donner un nom.
            None => Ok(Form::new(Fields { alias: s.server.clone(), host: s.server.clone(), user: s.user.clone().unwrap_or_default(), port: s.port.map_or(String::new(), |p| p.to_string()), key: String::new() })),
        };
        match f {
            Ok(f) => self.dialog = Some(Dialog::Ssh(Box::new(f))),
            Err(e) => self.warn(e),
        }
    }

    pub fn ssh_ui(&mut self, ctx: &Context, th: &Theme, f: &mut Form) -> bool {
        let (mut ok, mut no) = (false, false);
        let close = modal(ctx, th, 560.0, "#ssh", |ui| (ok, no) = form(ui, th, f));
        if ok {
            match f.apply() {
                Ok(n) => {
                    self.say(format!("{n} : connexion enregistrée"));
                    self.reload_places();
                    return false;
                }
                Err(e) => f.note = e,
            }
            ctx.request_repaint();
            return true;
        }
        !(no || close)
    }
}

fn form(ui: &mut Ui, th: &Theme, f: &mut Form) -> (bool, bool) {
    let title = f.old.as_deref().unwrap_or("Nouvelle connexion SSH");
    flair::hero(ui, th, Icon::Server, th.accent, title, &format!("Dans {}", crate::util::tilde(&f.file)));
    let w = ui.available_width();
    let fresh = std::mem::take(&mut f.fresh).then(|| (0, f.v.alias.chars().count()));
    ui.spacing_mut().item_spacing.y = 8.0;
    flair::input(ui, th, w, "ssh-nom", Icon::Server, "NOM", &mut f.v.alias, "celui à taper après « ssh »", fresh, th.accent);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        flair::input(ui, th, w - 138.0, "ssh-adresse", Icon::Network, "ADRESSE", &mut f.v.host, "exemple.fr ou 10.0.0.2", None, th.accent);
        flair::input(ui, th, 130.0, "ssh-port", Icon::Network, "PORT", &mut f.v.port, "22", None, th.accent);
    });
    flair::input(ui, th, w, "ssh-utilisateur", Icon::Person, "UTILISATEUR", &mut f.v.user, "le même qu'ici", None, th.accent);
    flair::input(ui, th, w, "ssh-cle", Icon::Lock, "CLÉ PRIVÉE", &mut f.v.key, "les clés habituelles de ~/.ssh", None, th.accent);
    if let Some(on) = &mut f.unlock {
        ui.add_space(4.0);
        flair::switch(ui, th, on, "Permettre d'ouvrir ses dossiers", "Son RemoteCommand l'empêche. Le lève pour sftp seulement, sur tous les serveurs", th.accent);
    }
    if !f.also.is_empty() {
        ui.label(RichText::new(format!("Change aussi : {}", f.also.join(", "))).color(th.yellow).small());
    }
    if !f.note.is_empty() {
        ui.label(RichText::new(&f.note).color(th.red));
    }
    ui.add_space(6.0);
    let ready = !f.v.alias.trim().is_empty() && !f.v.host.trim().is_empty();
    let mut r = (false, false);
    ui.allocate_ui_with_layout(vec2(ui.available_width(), 34.0), Layout::right_to_left(Align::Center), |ui| {
        r.0 = flair::primary(ui, th, "Enregistrer", th.accent, ready).clicked() || (ready && ui.input(|i| i.key_pressed(Key::Enter)));
        r.1 = flair::quiet(ui, th, "Annuler").clicked();
    });
    r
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
