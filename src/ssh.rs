//! Serveurs SSH déjà connus : ceux de `~/.ssh/config`, puis de `known_hosts`.
//!
//! Lecture seule (`ssh_ui` écrit). La connexion passe par gvfs, qui lance `ssh` lui-même : clés,
//! agent, rebonds et ports de la configuration s'appliquent donc tels quels.

use crate::net::Share;
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Server {
    pub alias: String,
    pub host: String,
    pub user: String,
    pub port: Option<u16>,
    /// Fichier où il est décrit ; vide s'il vient de `known_hosts`.
    pub file: std::path::PathBuf,
    /// Un `RemoteCommand` lui est imposé : sftp est alors refusé.
    pub command: bool,
    /// Dossier où ce `RemoteCommand` mène d'abord : « cd /srv && … ».
    pub start: Option<String>,
}

impl Server {
    /// « bob@10.0.0.2:2222 », sans répéter l'alias.
    pub fn detail(&self) -> String {
        let host = if self.host.is_empty() { &self.alias } else { &self.host };
        let user = if self.user.is_empty() { String::new() } else { format!("{}@", self.user) };
        let port = self.port.filter(|p| *p != 22).map_or(String::new(), |p| format!(":{p}"));
        if user.is_empty() && port.is_empty() && *host == self.alias { String::new() } else { format!("{user}{host}{port}") }
    }

    pub fn share(&self) -> Share {
        // gvfs met les noms en minuscules, et `ssh` ne retrouverait plus l'alias.
        if self.alias.chars().any(char::is_uppercase) && !self.host.is_empty() {
            return Share::ssh(&self.host, self.port, Some(self.user.clone()).filter(|u| !u.is_empty()));
        }
        Share::ssh(&self.alias, None, None)
    }
}

/// Hébergeurs de code : ils parlent SSH, mais n'ont pas de dossiers à montrer.
fn forge(h: &str) -> bool {
    ["github.com", "gitlab.com", "bitbucket.org", "codeberg.org", "aur.archlinux.org", "ssh.dev.azure.com", "git.sr.ht"].iter().any(|f| h == *f || h.strip_suffix(f).is_some_and(|r| r.ends_with('.')))
}

pub fn safe(h: &str) -> bool {
    !h.is_empty() && !h.starts_with('-') && h.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))
}

pub fn words(l: &str) -> Vec<String> {
    let (mut v, mut w, mut quoted) = (vec![], String::new(), false);
    for c in l.chars() {
        match c {
            '"' => quoted = !quoted,
            '#' if !quoted && w.is_empty() => break,
            c if !quoted && (c.is_whitespace() || (c == '=' && v.len() + usize::from(!w.is_empty()) <= 1)) => {
                if !w.is_empty() {
                    v.push(std::mem::take(&mut w));
                }
            }
            c => w.push(c),
        }
    }
    if !w.is_empty() {
        v.push(w);
    }
    v
}

fn include(dir: &Path, pat: &str) -> Vec<std::path::PathBuf> {
    let p = match pat.strip_prefix("~/") {
        Some(r) => crate::util::home().join(r),
        None => dir.join(pat),
    };
    let (Some(d), Some(n)) = (p.parent(), p.file_name().and_then(|n| n.to_str())) else { return vec![] };
    if !n.contains(['*', '?']) {
        return vec![p];
    }
    let m = crate::listing::Mask::new(n);
    let mut v: Vec<_> = std::fs::read_dir(d).into_iter().flatten().flatten().filter(|e| e.file_name().to_str().is_some_and(|n| m.matches(n))).map(|e| e.path()).collect();
    v.sort();
    v
}

/// Dossier d'un « cd … » en tête de commande : absolu, ou sous « ~/ ».
fn start(cmd: &str) -> Option<String> {
    let d = cmd.strip_prefix("cd ")?.split(['&', ';', '|']).next()?.trim().trim_matches('\'');
    ((d.starts_with('/') || d.starts_with("~/")) && !d.contains(['$', '`', '*', '\\'])).then(|| d.into())
}

fn read(f: &Path, dir: &Path, depth: u8, out: &mut Vec<Server>) {
    let Ok(t) = std::fs::read_to_string(f) else { return };
    // Serveurs du bloc en cours : la première valeur donnée l'emporte.
    let mut at = out.len()..out.len();
    for l in t.lines() {
        let w = words(l);
        let [k, rest @ ..] = &w[..] else { continue };
        let Some(v) = rest.first() else { continue };
        match k.to_ascii_lowercase().as_str() {
            "host" => {
                let from = out.len();
                out.extend(rest.iter().filter(|h| safe(h)).map(|h| Server { alias: h.clone(), file: f.into(), ..Default::default() }));
                at = from..out.len();
            }
            "match" => at = out.len()..out.len(),
            "include" if depth < 8 => {
                rest.iter().flat_map(|p| include(dir, p)).for_each(|f| read(&f, dir, depth + 1, out));
                at = out.len()..out.len();
            }
            k => {
                for s in &mut out[at.clone()] {
                    match k {
                        "hostname" if s.host.is_empty() => s.host = v.replace("%h", &s.alias),
                        "user" if s.user.is_empty() => s.user = v.clone(),
                        "remotecommand" if !s.command => {
                            s.command = !v.eq_ignore_ascii_case("none");
                            s.start = start(&rest.join(" "));
                        }
                        "port" if s.port.is_none() => s.port = v.parse().ok(),
                        _ => {}
                    }
                }
            }
        }
    }
}

/// Serveurs nommés dans la configuration, dans son ordre.
pub fn configured(dir: &Path) -> Vec<Server> {
    let mut all = vec![];
    read(&dir.join("config"), dir, 0, &mut all);
    let mut v: Vec<Server> = vec![];
    for s in all {
        let code = matches!(s.user.as_str(), "git" | "aur") || forge(&s.alias) || forge(&s.host);
        if !code && !v.iter().any(|x| x.alias == s.alias) {
            v.push(s);
        }
    }
    v
}

/// Serveurs déjà visités mais absents de `known`. Les noms brouillés
/// (`HashKnownHosts`) ne peuvent pas être lus.
pub fn visited(dir: &Path, known: &[Server]) -> Vec<Server> {
    let t = std::fs::read_to_string(dir.join("known_hosts")).unwrap_or_default();
    let mut v: Vec<Server> = vec![];
    for l in t.lines().filter(|l| !l.starts_with(['#', '@', '|'])) {
        // Nom et adresse d'un même serveur sont sur la même ligne : le nom suffit.
        let Some(n) = l.split_whitespace().next().and_then(|n| n.split(',').next()) else { continue };
        let (host, port) = match n.strip_prefix('[').and_then(|r| r.split_once("]:")) {
            Some((h, p)) => (h, p.parse().ok()),
            None => (n, None),
        };
        let same = |s: &Server| s.alias == host || s.host == host;
        if safe(host) && !forge(host) && !known.iter().any(same) && !v.iter().any(|s| same(s) && s.port == port) {
            v.push(Server { alias: host.into(), port, ..Default::default() });
        }
    }
    v
}

pub fn dir() -> std::path::PathBuf {
    crate::util::home().join(".ssh")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dossier_de_depart() {
        assert_eq!(start("cd /var/www/crm/ && exec $SHELL -l").as_deref(), Some("/var/www/crm/"));
        assert_eq!(start("cd '~/a b'; bash").as_deref(), Some("~/a b"));
        assert_eq!((start("cd $X && sh"), start("cd .. && sh"), start("tmux a"), start("none")), (None, None, None, None));
    }

    #[test]
    fn serveurs_connus() {
        let d = std::env::temp_dir().join(format!("ac-ssh-{}", std::process::id()));
        std::fs::create_dir_all(d.join("plus")).unwrap();
        std::fs::write(d.join("config"), "# x\nInclude plus/*.conf\nHost web \"base\" *.lan !non\n  HostName = 10.0.0.2\n  User bob # moi\n  Port 2222\n  User eve\nHost github.com\n  User git\nhost Haut\n  hostname haut.example.org\nHost *\n  User tous\n").unwrap();
        std::fs::write(d.join("plus/a.conf"), "Host nas\n  HostName %h.lan\n").unwrap();
        std::fs::write(d.join("known_hosts"), "10.0.0.2 ssh-rsa A\n|1|x|y ssh-rsa A\n[vps.fr]:2200 ssh-ed25519 A\nautre,1.2.3.4 ssh-rsa A\nautre ssh-ed25519 A\ngithub.com ssh-rsa A\n").unwrap();
        let v = configured(&d);
        assert_eq!(v.iter().map(|s| (s.alias.as_str(), s.detail())).collect::<Vec<_>>(), [("nas", "nas.lan".into()), ("web", "bob@10.0.0.2:2222".to_string()), ("base", "bob@10.0.0.2:2222".into()), ("Haut", "haut.example.org".into())]);
        assert_eq!(crate::net::shown(&v[1].share().dir()).unwrap(), "sftp://web");
        assert_eq!(crate::net::shown(&v[3].share().dir()).unwrap(), "sftp://haut.example.org");
        let k = visited(&d, &v);
        assert_eq!(k.iter().map(|s| (s.alias.as_str(), s.port)).collect::<Vec<_>>(), [("vps.fr", Some(2200)), ("autre", None)]);
        std::fs::remove_dir_all(d).unwrap();
    }
}
