//! Le panneau survolé prend la main, comme les fenêtres sous Hyprland : dès que
//! la souris s'y pose, ou à la première touche. Le traverser sans s'arrêter, ou
//! la laisser immobile après un Tab, ne change rien.

use egui::{Pos2, Rect};
use std::time::{Duration, Instant};

/// Un frôlement de la table n'est pas un geste.
const NUDGE: f32 = 12.0;
const REST: Duration = Duration::from_millis(80);

#[derive(Default)]
pub struct Hover {
    /// Le corps de chaque panneau, sans sa rangée d'onglets.
    pub zones: Option<[Rect; 2]>,
    at: Option<Pos2>,
    /// Panneau visé, chemin parcouru dedans, dernier mouvement.
    to: Option<(usize, f32, Instant)>,
}

impl Hover {
    pub fn moved(&mut self, q: Pos2, focus: usize, now: Instant) {
        let step = self.at.replace(q).map_or(0.0, |p| p.distance(q));
        let over = self.zones.and_then(|z| z.iter().position(|r| r.contains(q))).filter(|s| *s != focus);
        self.to = over.map(|s| match self.to {
            Some((t, d, _)) if t == s => (s, d + step, now),
            _ => (s, step, now),
        });
    }

    /// Souris prise par autre chose : ce qu'elle a parcouru ne compte pas.
    pub fn forget(&mut self) {
        self.to = None;
    }

    /// Une touche arrive : le panneau à qui elle revient, s'il change.
    pub fn typed(&mut self) -> Option<usize> {
        self.to.take_if(|t| t.1 >= NUDGE).map(|t| t.0)
    }

    pub fn aimed(&self) -> bool {
        self.to.is_some_and(|t| t.1 >= NUDGE)
    }

    /// Souris posée : le panneau qui prend la main, ou le temps à attendre.
    pub fn rested(&mut self, now: Instant) -> Result<usize, Option<Duration>> {
        let Some((s, _, t)) = self.to.filter(|_| self.aimed()) else { return Err(None) };
        match REST.checked_sub(now.saturating_duration_since(t)).filter(|d| !d.is_zero()) {
            Some(left) => Err(Some(left)),
            None => {
                self.to = None;
                Ok(s)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::pos2;

    #[test]
    fn panneau_survole() {
        let z = |x: f32| Rect::from_min_max(pos2(x, 30.0), pos2(x + 100.0, 200.0));
        let mut h = Hover { zones: Some([z(0.0), z(110.0)]), ..Default::default() };
        let t = Instant::now();
        let ms = Duration::from_millis;
        // Entrer et se poser.
        h.moved(pos2(90.0, 100.0), 0, t);
        h.moved(pos2(130.0, 100.0), 0, t);
        assert_eq!(h.rested(t + ms(20)), Err(Some(ms(60))));
        assert_eq!(h.rested(t + ms(90)), Ok(1));
        assert_eq!(h.rested(t + ms(200)), Err(None));
        // Tab revient à gauche ; la souris, immobile ou à peine bougée, laisse faire.
        assert_eq!(h.typed(), None);
        h.moved(pos2(133.0, 100.0), 0, t);
        assert_eq!((h.typed(), h.rested(t + ms(500))), (None, Err(None)));
        // Un vrai geste reprend la main, à la première touche.
        h.moved(pos2(150.0, 100.0), 0, t);
        assert_eq!((h.typed(), h.typed()), (Some(1), None));
        // Traverser vers les onglets ou revenir chez soi : rien.
        h.moved(pos2(150.0, 60.0), 0, t);
        h.moved(pos2(150.0, 10.0), 0, t);
        assert_eq!((h.typed(), h.rested(t + ms(500))), (None, Err(None)));
        h.moved(pos2(50.0, 60.0), 0, t);
        assert_eq!(h.typed(), None);
    }
}
