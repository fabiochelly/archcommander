//! L'éditeur de texte choisi dans le système : celui du type `text/plain`
//! (normes freedesktop `mimeapps.list` et `.desktop`), lu sans rien lancer.

use crate::openers::Opener;
use crate::util::home;
use std::path::PathBuf;

/// Dossiers d'une variable XDG, ou ses valeurs habituelles.
fn dirs(one: &str, own: &str, many: &str, rest: &str) -> Vec<PathBuf> {
    let set = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let mut v = vec![set(one).map_or_else(|| home().join(own), PathBuf::from)];
    v.extend(std::env::split_paths(&set(many).unwrap_or(rest.into())).filter(|p| p.is_absolute()));
    v
}

/// La valeur d'une clé, dans un groupe d'un fichier à la mode `.ini`.
fn value<'a>(text: &'a str, group: &str, key: &str) -> Option<&'a str> {
    let mut on = false;
    for l in text.lines().map(str::trim) {
        if let Some(g) = l.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            on = g == group;
        } else if let Some((k, v)) = l.split_once('=').filter(|_| on)
            && k.trim_end() == key
        {
            return Some(v.trim_start());
        }
    }
    None
}

/// La ligne `Exec` d'un `.desktop`, en commande d'ouverture (`%s` : les fichiers).
fn command(exec: &str) -> String {
    let (mut out, mut files) = (String::new(), false);
    let mut it = exec.chars();
    while let Some(c) = it.next() {
        match c {
            // Échappement du fichier lui-même, avant celui de la commande.
            '\\' => match it.next() {
                Some('s') => out.push(' '),
                Some('\\') | None => out.push('\\'),
                Some(c) => out.extend(['\\', c]),
            },
            '%' => match it.next() {
                Some('f' | 'F' | 'u' | 'U') if !std::mem::replace(&mut files, true) => out.push_str("%s"),
                Some('%') => out.push_str("%%"),
                _ => {}
            },
            c => out.push(c),
        }
    }
    // Flatpak : on donne des chemins, pas des adresses.
    let out = out.replace("@@u ", "@@ ");
    let out = out.trim();
    if files { out.into() } else { format!("{out} %s") }
}

fn opener(text: &str) -> Option<Opener> {
    let get = |k| value(text, "Desktop Entry", k);
    if get("Hidden") == Some("true") {
        return None;
    }
    let exec = get("Exec").filter(|e| !e.is_empty())?;
    Some(Opener { run: command(exec), desc: get("Name").unwrap_or(exec).into(), block: get("Terminal") == Some("true") })
}

/// L'éditeur de texte par défaut de macOS.
#[cfg(target_os = "macos")]
pub fn editor() -> Option<Opener> {
    Some(Opener { run: "open -t %s".into(), desc: "open -t".into(), block: false })
}

/// L'éditeur du système, avec son nom.
#[cfg(not(target_os = "macos"))]
pub fn editor() -> Option<Opener> {
    let data: Vec<_> = dirs("XDG_DATA_HOME", ".local/share", "XDG_DATA_DIRS", "/usr/local/share:/usr/share").into_iter().map(|d| d.join("applications")).collect();
    let config = dirs("XDG_CONFIG_HOME", ".config", "XDG_CONFIG_DIRS", "/etc/xdg");
    let desk = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().to_lowercase();
    let read = |p: PathBuf| std::fs::read_to_string(p).ok();
    let find = |ids: &str| {
        ids.split(';').map(str::trim).filter(|s| !s.is_empty()).find_map(|id| {
            // « kde-org.x.desktop » peut être rangé dans « kde/ ».
            let sub = id.replacen('-', "/", 1);
            data.iter().flat_map(|d| [d.join(id), d.join(&sub)]).find_map(read).and_then(|t| opener(&t))
        })
    };
    let lists = config.iter().chain(&data).flat_map(|d| desk.split(':').filter(|s| !s.is_empty()).map(|s| d.join(format!("{s}-mimeapps.list"))).chain([d.join("mimeapps.list")]).collect::<Vec<_>>());
    lists.filter_map(read).find_map(|t| value(&t, "Default Applications", "text/plain").and_then(find))
        // Aucun choix fait : le premier programme installé qui sait l'ouvrir.
        .or_else(|| data.iter().filter_map(|d| read(d.join("mimeinfo.cache"))).find_map(|t| value(&t, "MIME Cache", "text/plain").and_then(find)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editeur_du_systeme() {
        let t = "[Desktop Entry]\nName=Zed\nName[fr]=Zède\nExec=env A=1 zeditor %U --icon %i\n[Desktop Action new]\nExec=autre\nTerminal=true\n";
        assert_eq!(opener(t), Some(Opener { run: "env A=1 zeditor %s --icon".into(), desc: "Zed".into(), block: false }));
        assert!(opener("[Desktop Entry]\nExec=nvim %F\nTerminal=true").unwrap().block);
        assert!(opener("[Desktop Entry]\nExec=x\nHidden=true").is_none());
        assert_eq!(command("gedit"), "gedit %s");
        assert_eq!(command("a 100%% %f"), "a 100%% %s");
        assert_eq!(command("flatpak run x @@u %U @@"), "flatpak run x @@ %s @@");
        assert_eq!(command(r#""/opt/a\\$b" %f"#), r#""/opt/a\$b" %s"#);
        assert_eq!(value("[Added Associations]\ntext/plain=a\n[Default Applications]\ntext/plain = b;c", "Default Applications", "text/plain"), Some("b;c"));
    }
}
