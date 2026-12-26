//! La fenêtre du réseau : les disques et partages d'abord, puis les autres
//! appareils. Entrée ouvre ; un mot de passe n'est demandé que s'il en faut un.

use crate::app::{App, Msg};
use crate::dialogs::{modal, wipe};
use crate::flair;
use crate::icons::Icon;
use crate::net::{self, Fail, Files, Host, Login, Scan, Share, What};
use crate::panel::elide;
use crate::theme::{mix, Theme};
use egui::{pos2, vec2, Align, Color32, Context, FontId, Key, Layout, Rect, RichText, Sense, Stroke, TextEdit, Ui};
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;

/// Ce qu'on ouvre une fois connecté.
#[derive(Clone)]
enum Goal {
    /// La liste des partages d'un serveur.
    List(Ipv4Addr, String),
    Share(usize, Share, PathBuf),
}

impl Goal {
    fn server(&self) -> &str {
        match self {
            Goal::List(_, s) => s,
            Goal::Share(_, s, _) => &s.server,
        }
    }
}

struct Ask {
    goal: Goal,
    refused: bool,
    fresh: bool,
}

pub struct Net {
    scan: Scan,
    cur: String,
    ask: Option<Ask>,
    user: String,
    pass: String,
    keep: bool,
    addr: String,
    busy: Option<String>,
    note: Option<(String, bool)>,
}

impl Drop for Net {
    fn drop(&mut self) {
        wipe(&mut self.pass);
    }
}

impl Net {
    pub fn open(ctx: &Context) -> Net {
        Net { scan: Scan::start(ctx.clone()), cur: String::new(), ask: None, user: String::new(), pass: String::new(), keep: true, addr: String::new(), busy: None, note: None }
    }

    fn ask(&mut self, goal: Goal, refused: bool) {
        self.busy = None;
        self.note = None;
        self.ask = Some(Ask { goal, refused, fresh: true });
    }
}

/// Résultat d'une connexion.
pub struct Opened {
    slot: usize,
    share: Share,
    rest: PathBuf,
    res: Result<PathBuf, Fail>,
}

impl App {
    /// Monte le partage à côté, puis y va.
    pub fn join(&mut self, slot: usize, share: Share, rest: PathBuf, login: Option<Login>, keep: bool) {
        self.say(format!("Connexion à {}…", share.label()));
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let res = net::connect(&share, login, keep);
            let _ = tx.send(Msg::Net(Box::new(Opened { slot, share, rest, res })));
            ctx.request_repaint();
        });
    }

    pub fn joined(&mut self, o: Opened) {
        use crate::dialogs::Dialog;
        let shown = matches!(self.dialog, Some(Dialog::Network(_)));
        match o.res {
            Ok(d) => {
                self.toast = None;
                if shown {
                    self.dialog = None;
                }
                self.go(o.slot, if o.rest.as_os_str().is_empty() { d } else { d.join(o.rest) }, None);
            }
            Err(Fail::Auth(refused)) if shown || self.dialog.is_none() => {
                self.toast = None;
                if !shown {
                    self.dialog = Some(Dialog::Network(Box::new(Net::open(&self.ctx))));
                }
                if let Some(Dialog::Network(n)) = &mut self.dialog {
                    n.ask(Goal::Share(o.slot, o.share, o.rest), refused);
                }
            }
            Err(e) => {
                let s = match e {
                    Fail::Auth(_) => "mot de passe demandé".into(),
                    Fail::Other(s) => s,
                };
                let s = format!("{} : {s}", o.share.label());
                if let Some(Dialog::Network(n)) = &mut self.dialog {
                    (n.busy, n.note) = (None, Some((s, true)));
                } else {
                    self.warn(s);
                }
            }
        }
    }

    /// Quitte le partage dans les deux panneaux, puis le démonte.
    pub fn leave_share(&mut self, share: Share) {
        for s in 0..2 {
            if net::split(&self.panels[s].tab().dir).is_some_and(|x| x.0 == share) {
                self.go(s, crate::util::home(), None);
            }
        }
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let m = match net::unmount(&share) {
                Ok(()) => Msg::Toast(format!("{} : déconnecté", share.label()), false),
                Err(e) => Msg::Toast(format!("{} : {e}", share.label()), true),
            };
            let _ = tx.send(m);
            ctx.request_repaint();
        });
    }

    pub fn net_ui(&mut self, ctx: &Context, th: &Theme, st: &mut Net) -> bool {
        let (mut ok, mut no, mut done) = (false, false, false);
        let mut act = None;
        let close = modal(ctx, th, 760.0, "#reseau", |ui| {
            if st.ask.is_some() {
                (ok, no) = login(ui, th, st);
            } else {
                (act, done) = list(ui, th, st);
            }
        });
        if st.ask.is_some() && (no || close) {
            // Échap ne ferme que la question.
            st.ask = None;
            forget(ctx, &mut st.pass);
            ctx.request_repaint();
            return true;
        }
        if ok && let Some(a) = st.ask.take() {
            let l = Login { user: st.user.trim().into(), pass: std::mem::take(&mut st.pass) };
            forget(ctx, &mut st.pass);
            match a.goal {
                Goal::Share(slot, s, rest) => {
                    st.busy = Some(s.label());
                    self.join(slot, s, rest, Some(l), st.keep);
                }
                Goal::List(ip, _) => st.scan.list(ip, Some(l), st.keep, ctx),
            }
            ctx.request_repaint();
        }
        let slot = self.focus;
        match act {
            Some(Act::Open(s)) if st.busy.is_none() => {
                st.note = None;
                st.busy = Some(s.label());
                self.join(slot, s, PathBuf::new(), None, false);
            }
            Some(Act::Leave(s)) => self.leave_share(s),
            Some(Act::Ask(ip, s)) => {
                st.ask(Goal::List(ip, s), false);
                ctx.request_repaint();
            }
            Some(Act::Web(u)) => {
                if std::process::Command::new("xdg-open").arg(&u).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().map(|mut c| std::thread::spawn(move || c.wait())).is_err() {
                    st.note = Some(("xdg-open est introuvable (paquet xdg-utils)".into(), true));
                }
            }
            Some(Act::Copy(s)) => {
                ctx.copy_text(s.clone());
                st.note = Some((format!("{s} : adresse copiée"), false));
            }
            Some(Act::Go(a)) => {
                let a = a.trim();
                let full = if a.contains("//") || a.starts_with(r"\\") { a.to_string() } else { format!("smb://{a}") };
                if let Some((s, rest)) = net::from_address(&full).as_deref().and_then(net::split) {
                    st.busy = Some(s.label());
                    self.join(slot, s, rest, None, false);
                } else if let Some((h, p)) = net::server_only(&full) {
                    st.note = None;
                    st.scan.add(&h, p, ctx);
                    st.addr.clear();
                } else {
                    st.note = Some(("Écrire « serveur » ou « smb://serveur/partage »".into(), true));
                }
            }
            Some(Act::Again) => {
                st.scan = Scan::start(ctx.clone());
                st.note = None;
            }
            Some(Act::Open(_)) | None => {}
        }
        !(done || close)
    }

    /// Fenêtre ouverte sur un serveur donné à la main.
    pub fn network(&mut self, server: Option<(String, Option<u16>)>) {
        let n = Net::open(&self.ctx);
        if let Some((h, p)) = server {
            n.scan.add(&h, p, &self.ctx);
        }
        self.dialog = Some(crate::dialogs::Dialog::Network(Box::new(n)));
    }
}

const SECRET: &str = "mot de passe réseau";

/// Efface aussi ce que le champ garde pour annuler une frappe.
fn forget(ctx: &Context, s: &mut String) {
    wipe(s);
    ctx.data_mut(|d| d.remove::<egui::text_edit::TextEditState>(egui::Id::unique(SECRET)));
}

fn pressed(ui: &Ui) -> bool {
    ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key { key: Key::Enter, pressed: true, repeat: false, .. })))
}

fn login(ui: &mut Ui, th: &Theme, st: &mut Net) -> (bool, bool) {
    let Some(a) = &mut st.ask else { return (false, false) };
    let title = match &a.goal {
        Goal::List(_, s) => s.trim_end_matches(".local").to_string(),
        Goal::Share(_, s, _) => s.label(),
    };
    flair::hero(ui, th, Icon::Lock, th.accent, &title, "Ce partage demande un nom et un mot de passe");
    let ids = [egui::Id::unique("nom réseau"), egui::Id::unique(SECRET)];
    let field = |ui: &mut Ui, s: &mut String, k: usize| ui.add(TextEdit::singleline(s).id(ids[k]).return_key(None).password(k == 1).hint_text(["Utilisateur", "Mot de passe"][k]).desired_width(f32::INFINITY).margin(vec2(10.0, 8.0)));
    let u = field(ui, &mut st.user, 0);
    ui.add_space(6.0);
    let p = field(ui, &mut st.pass, 1);
    if std::mem::take(&mut a.fresh) {
        if st.user.is_empty() { u.request_focus() } else { p.request_focus() }
    }
    let hint = if a.refused {
        "Nom ou mot de passe refusé"
    } else if a.goal.server().to_lowercase().contains("freebox") {
        "Ceux du partage Windows, réglés dans Freebox OS : pas ceux de l'espace abonné"
    } else {
        ""
    };
    if !hint.is_empty() {
        ui.add_space(4.0);
        ui.label(RichText::new(hint).color(if a.refused { th.red } else { th.dim }).small());
    }
    ui.add_space(10.0);
    flair::switch(ui, th, &mut st.keep, "Se souvenir", "Dans le trousseau du bureau : la prochaine fois, le partage s'ouvre seul", th.accent);
    ui.add_space(12.0);
    let ready = !st.user.trim().is_empty() && !st.pass.is_empty();
    let enter = pressed(ui);
    if enter && !ready && !st.user.trim().is_empty() {
        p.request_focus();
    }
    let mut r = (false, false);
    ui.allocate_ui_with_layout(vec2(ui.available_width(), 34.0), Layout::right_to_left(Align::Center), |ui| {
        r.0 = flair::primary(ui, th, "Se connecter", th.accent, ready).clicked() || (ready && enter);
        r.1 = flair::quiet(ui, th, "Annuler").clicked();
    });
    r
}

enum Act {
    Open(Share),
    Leave(Share),
    Ask(Ipv4Addr, String),
    Web(String),
    Copy(String),
    Go(String),
    Again,
}

struct Row {
    key: String,
    /// Partage d'un serveur : en retrait.
    inner: bool,
    icon: Option<Icon>,
    color: Color32,
    name: String,
    sub: String,
    right: String,
    tip: String,
    /// Boutons, de droite à gauche ; Entrée fait le premier.
    acts: Vec<(&'static str, Act)>,
    /// Ce que fait Entrée ou un clic sans bouton.
    hit: Option<Act>,
}

fn color(w: What, th: &Theme) -> Color32 {
    match w {
        What::Gateway | What::Server => th.accent,
        What::Me | What::Computer => th.cyan,
        What::Printer => th.orange,
        What::Tv | What::Console => th.magenta,
        What::Audio => th.yellow,
        What::Phone => th.green,
        What::House => th.ansi[14],
        What::Other => mix(th.bg, th.text, 0.4),
    }
}

fn join(v: &[&str]) -> String {
    v.iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(", ")
}

fn rows(hosts: &[Host], th: &Theme) -> (Vec<Row>, Vec<Row>) {
    let up = net::mounts();
    let (mut a, mut b) = (vec![], vec![]);
    for h in hosts {
        let ip = if h.ip.is_unspecified() { String::new() } else { h.ip.to_string() };
        let tip = join(&[&h.mac, "clic : copier l'adresse"]);
        let web = h.web.map(|s| ("Page web", Act::Web(format!("{s}://{}", h.ip))));
        let maker = if h.title().contains(&h.maker) { "" } else { &h.maker };
        let files = h.files != Files::None;
        let state = match &h.files {
            Files::Reading => "lecture des partages…",
            Files::Error(e) => e,
            Files::Shares(v) if v.is_empty() => "aucun partage",
            _ => "",
        };
        let row = Row { key: ip.clone(), inner: false, icon: files.then_some(Icon::Disk), color: color(h.what, th), name: h.title(), sub: join(&[h.what.name(), maker, state]), right: ip.clone(), tip, acts: web.into_iter().collect(), hit: (!ip.is_empty()).then(|| Act::Copy(ip.clone())) };
        if !files {
            b.push(row);
            continue;
        }
        a.push(row);
        let child = |k: &str, name: &str, sub: String, right: &str, acts| Row { key: format!("{ip}/{k}"), inner: true, icon: None, color: th.accent, name: name.into(), sub, right: right.into(), tip: String::new(), acts, hit: None };
        match &h.files {
            Files::Shares(v) => {
                for (n, c) in v {
                    let s = Share::new(&h.server, h.port, n);
                    // Monté sous un autre nom du même serveur, il l'est aussi.
                    let on = up.iter().map(|m| &m.0).find(|m| m.name.eq_ignore_ascii_case(n) && [h.server.to_lowercase(), ip.clone()].contains(&m.server.to_lowercase()));
                    let mut acts = vec![("Ouvrir", Act::Open(on.cloned().unwrap_or_else(|| s.clone())))];
                    if let Some(m) = on {
                        acts.push(("Déconnecter", Act::Leave(m.clone())));
                    }
                    // La Freebox commente en technicien : « AutoShare of fbxhdiskd… ».
                    let c = if c.starts_with("AutoShare") { "" } else { c };
                    a.push(child(n, n, c.into(), if on.is_some() { "connecté" } else { "" }, acts));
                }
            }
            Files::Locked => a.push(child("?", "Partages protégés", String::new(), "", vec![("Se connecter", Act::Ask(h.ip, h.server.clone()))])),
            _ => {}
        }
    }
    (a, b)
}

fn line(ui: &mut Ui, th: &Theme, l: &Row, sel: bool, jump: bool) -> (bool, Option<usize>) {
    let (r, re) = ui.allocate_exact_size(vec2(ui.available_width(), if l.inner { 32.0 } else { 40.0 }), Sense::click());
    if jump && sel {
        re.scroll_to_me(None);
    }
    if !ui.is_rect_visible(r) {
        return (false, None);
    }
    let p = ui.painter().clone();
    if sel || ui.rect_contains_pointer(r) {
        p.rect_filled(r, 7.0, if sel { th.sel } else { mix(th.bg, th.text, 0.06) });
    }
    let y = r.center().y;
    let (mut x, mut go) = (r.right() - 6.0, None);
    for (i, (t, _)) in l.acts.iter().enumerate() {
        let w = if t.len() > 9 { 104.0 } else { 84.0 };
        let b = Rect::from_center_size(pos2(x - w / 2.0, y), vec2(w, 24.0));
        if crate::ram_ui::pill(ui, b, ui.scope_id().with(("réseau", &l.key, i)), th, t, if i == 0 { th.accent } else { th.dim }) {
            go = Some(i);
        }
        x -= w + 8.0;
    }
    // Les adresses restent alignées, qu'il y ait un bouton ou non.
    let edge = if l.inner { x - 4.0 } else { r.right() - 102.0 };
    let f = FontId::proportional(12.5);
    let g = elide(&p, &l.right, f.clone(), if l.inner { th.green } else { th.text }, 130.0);
    let left = edge - g.size().x;
    p.galley(pos2(left, y - g.size().y / 2.0), g, th.text);
    let at = r.left() + if l.inner { 46.0 } else { 40.0 };
    match l.icon {
        Some(i) => flair::symbol(&p, pos2(r.left() + 20.0, y), i, 20.0, l.color),
        None if !l.inner => drop(p.circle_filled(pos2(r.left() + 20.0, y), 4.5, l.color)),
        None => drop(p.line_segment([pos2(r.left() + 32.0, y), pos2(r.left() + 39.0, y)], Stroke::new(1.2, mix(th.bg, th.text, 0.3)))),
    }
    let room = left - 12.0 - at;
    let g = elide(&p, &l.name, if l.inner { FontId::proportional(13.5) } else { flair::semi(13.5) }, th.bright, room * 0.62);
    let w = g.size().x;
    p.galley(pos2(at, y - g.size().y / 2.0), g, th.bright);
    let g = elide(&p, &l.sub, FontId::proportional(11.5), th.dim, room - w - 12.0);
    p.galley(pos2(at + w + 12.0, y - g.size().y / 2.0), g, th.dim);
    let c = re.clicked();
    if !l.tip.is_empty() {
        re.on_hover_text(&l.tip);
    }
    (c, go)
}

fn list(ui: &mut Ui, th: &Theme, st: &mut Net) -> (Option<Act>, bool) {
    let mut hosts = st.scan.0.hosts.lock().unwrap().clone();
    // Un voisin muet n'apparaît qu'une fois identifié comme présent.
    hosts.sort_by_key(|h| (h.what == What::Other && h.name.is_empty(), h.what, h.ip));
    let done = st.scan.0.done.load(Relaxed);
    let n = hosts.len();
    let sub = format!("{n} appareil{}{}", if n > 1 { "s" } else { "" }, if done { "" } else { ", recherche en cours…" });
    flair::hero(ui, th, Icon::Network, th.accent, "Réseau", &sub);
    if !done {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
    }
    let (files, rest) = rows(&hosts, th);
    let cut = files.len();
    let mut all: Vec<Row> = files.into_iter().chain(rest).collect();
    // Au départ, le premier partage : Entrée suffit.
    let field = egui::Id::unique("adresse réseau");
    let typing = ui.memory(|m| m.has_focus(field));
    let mut at = all.iter().position(|l| l.key == st.cur).or_else(|| all.iter().position(|l| l.inner)).unwrap_or(0);
    let old = at;
    if !typing && !all.is_empty() {
        let (d, u) = ui.input(|i| (i.key_pressed(Key::ArrowDown), i.key_pressed(Key::ArrowUp)));
        at = (at + usize::from(d)).min(all.len() - 1).saturating_sub(usize::from(u));
        if at != old {
            st.cur.clone_from(&all[at].key);
        }
    }
    let mut hit: Option<(usize, Option<usize>)> = (!typing && pressed(ui) && !all.is_empty()).then_some((at, Some(0)));
    let h = (ui.ctx().content_rect().height() - 330.0).clamp(140.0, 520.0);
    egui::ScrollArea::vertical().max_height(h).min_scrolled_height(h).auto_shrink([false, false]).show(ui, |ui| {
        ui.set_width(ui.available_width() - 12.0);
        ui.spacing_mut().item_spacing.y = 2.0;
        for (i, l) in all.iter().enumerate() {
            if i == 0 || i == cut {
                ui.add_space(if i == 0 { 0.0 } else { 14.0 });
                flair::section(ui, th, if i < cut { "Disques et partages" } else { "Autres appareils" });
            }
            let (click, go) = line(ui, th, l, i == at, at != old);
            if click || go.is_some() {
                st.cur.clone_from(&l.key);
                hit = Some((i, go));
            }
        }
        if done && cut == 0 {
            ui.add_space(8.0);
            ui.label(RichText::new("Aucun partage trouvé. Son adresse peut être donnée ci-dessous.").color(th.dim));
        }
    });
    let mut act = hit.and_then(|(i, b)| {
        let l = &mut all[i];
        match b {
            Some(b) if b < l.acts.len() => Some(l.acts.swap_remove(b).1),
            // Un clic sur un partage le choisit, sans l'ouvrir ; un second l'ouvre.
            None if l.inner => ui.input(|i| i.pointer.button_double_clicked(egui::PointerButton::Primary)).then(|| l.acts.swap_remove(0).1),
            _ => l.hit.take(),
        }
    });
    ui.add_space(8.0);
    let r = ui.add(TextEdit::singleline(&mut st.addr).id(field).return_key(None).hint_text("Autre adresse : nas, 192.168.1.20 ou smb://serveur/partage").desired_width(f32::INFINITY).margin(vec2(10.0, 7.0)));
    if r.has_focus() && pressed(ui) && !st.addr.trim().is_empty() {
        act = Some(Act::Go(st.addr.clone()));
    }
    ui.add_space(8.0);
    let mut close = false;
    ui.allocate_ui_with_layout(vec2(ui.available_width(), 32.0), Layout::right_to_left(Align::Center), |ui| {
        close = flair::quiet(ui, th, "Fermer").clicked();
        if flair::quiet(ui, th, "Actualiser").clicked() {
            act = Some(Act::Again);
        }
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            let (t, c) = match (&st.busy, &st.note) {
                (Some(n), _) => (format!("Connexion à {n}…"), th.text),
                (_, Some((s, bad))) => (s.clone(), if *bad { th.red } else { th.green }),
                _ => ("Entrée : ouvrir. Rien ne tourne quand cette fenêtre est fermée.".into(), th.dim),
            };
            ui.add(egui::Label::new(RichText::new(t).color(c).size(12.5)).truncate());
        });
    });
    (act, close)
}
