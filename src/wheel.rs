//! Molette et trackpad. egui étale chaque cran sur une centaine de
//! millisecondes ; ici le déplacement est immédiat, et accéléré quand les
//! crans s'enchaînent. Au trackpad, la liste garde son élan une fois les
//! doigts levés.

use egui::{Context, Event, Id, MouseWheelUnit, TouchPhase, Vec2};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Constante de temps de l'élan, en secondes.
const GLIDE: f32 = 0.325;
/// Beaucoup de bureaux freinent le trackpad (0,4 sous Omarchy) : on compense.
const PAD: f32 = 3.0;

#[derive(Default)]
pub struct Wheel {
    trail: VecDeque<(Instant, f32)>,
    /// Élan en cours, en points par seconde.
    speed: f32,
    last: Option<Instant>,
    notch: Option<Instant>,
    streak: f32,
}

fn key() -> Id {
    Id::unique("molette")
}

/// Défilement à appliquer à la zone survolée ; le premier qui le lit le prend.
pub fn take(ctx: &Context) -> Vec2 {
    ctx.data_mut(|d| d.remove_temp::<Vec2>(key())).unwrap_or_default()
}

/// Facteur de zoom demandé dans cette image : Ctrl+molette, ou pincement.
pub fn zoom(ctx: &Context) -> f32 {
    ctx.input(|i| {
        i.events.iter().fold(1.0, |k, e| match e {
            Event::Zoom(f) => k * f,
            Event::MouseWheel { unit, delta, modifiers, .. } if modifiers.ctrl => {
                k * if *unit == MouseWheelUnit::Point { (delta.y * 0.012).exp() } else { 1.2f32.powf(delta.y.clamp(-3.0, 3.0)) }
            }
            _ => k,
        })
    })
}

/// Butée atteinte : inutile de continuer sur l'élan.
pub fn stop(ctx: &Context) {
    ctx.data_mut(|d| d.insert_temp(key().with("stop"), true));
}

impl Wheel {
    /// Retire les crans de `events` et prépare le défilement de cette image.
    pub fn feed(&mut self, ctx: &Context, events: &mut Vec<Event>, row: f32, gain: f32, now: Instant) {
        let mut d = Vec2::ZERO;
        let mut lifted = false;
        if ctx.data_mut(|d| d.remove_temp::<bool>(key().with("stop"))).is_some() {
            self.speed = 0.0;
        }
        events.retain(|e| match e {
            Event::MouseWheel { unit, delta, phase, modifiers, .. } if !modifiers.ctrl => {
                self.speed = 0.0;
                if *unit == MouseWheelUnit::Point {
                    d += *delta * PAD * gain;
                    self.trail.push_back((now, delta.y * PAD * gain));
                    lifted |= matches!(phase, TouchPhase::End | TouchPhase::Cancel);
                } else {
                    let quick = self.notch.is_some_and(|t| now - t < Duration::from_millis(70));
                    self.streak = if quick { (self.streak * 1.25).min(5.0) } else { 1.0 };
                    self.notch = Some(now);
                    let rows = if *unit == MouseWheelUnit::Page { 20.0 } else { 4.0 * self.streak };
                    d += *delta * rows * row * gain;
                }
                false
            }
            Event::Key { pressed: true, .. } | Event::PointerButton { pressed: true, .. } => {
                self.speed = 0.0;
                self.trail.clear();
                true
            }
            _ => true,
        });
        const SPAN: Duration = Duration::from_millis(80);
        while self.trail.front().is_some_and(|x| now - x.0 > SPAN) {
            self.trail.pop_front();
        }
        if lifted {
            let t = self.trail.front().map_or(0.0, |x| (now - x.0).as_secs_f32()).max(0.016);
            let v = self.trail.iter().map(|x| x.1).sum::<f32>() / t;
            self.speed = if self.trail.len() > 2 && v.abs() > 150.0 { v.clamp(-20000.0, 20000.0) } else { 0.0 };
            self.trail.clear();
        } else if self.speed != 0.0 {
            let dt = self.last.map_or(0.008, |l| (now - l).as_secs_f32()).min(0.05);
            let k = (-dt / GLIDE).exp();
            d.y += self.speed * GLIDE * (1.0 - k);
            self.speed *= k;
            if self.speed.abs() < 25.0 {
                self.speed = 0.0;
            }
        }
        self.last = Some(now);
        if self.speed != 0.0 {
            ctx.request_repaint();
        }
        ctx.data_mut(|x| {
            x.remove::<Vec2>(key());
            if d != Vec2::ZERO {
                x.insert_temp(key(), d);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(unit: MouseWheelUnit, y: f32, phase: TouchPhase) -> Event {
        Event::MouseWheel { unit, delta: egui::vec2(0.0, y), phase, source: egui::MouseWheelSource::Unknown, modifiers: Default::default() }
    }

    #[test]
    fn molette_immediate_puis_acceleree() {
        let (c, mut w, t) = (Context::default(), Wheel::default(), Instant::now());
        w.feed(&c, &mut vec![ev(MouseWheelUnit::Line, -1.0, TouchPhase::Move)], 28.0, 1.0, t);
        assert_eq!(take(&c).y, -112.0);
        assert_eq!(take(&c).y, 0.0);
        w.feed(&c, &mut vec![ev(MouseWheelUnit::Line, -1.0, TouchPhase::Move)], 28.0, 1.0, t + Duration::from_millis(30));
        assert_eq!(take(&c).y, -140.0);
        w.feed(&c, &mut vec![], 28.0, 1.0, t + Duration::from_millis(38));
        assert_eq!(take(&c).y, 0.0);
    }

    #[test]
    fn elan_du_trackpad() {
        let (c, mut w, t) = (Context::default(), Wheel::default(), Instant::now());
        let at = |i: u64| t + Duration::from_millis(8 * i);
        for i in 0..6 {
            w.feed(&c, &mut vec![ev(MouseWheelUnit::Point, -4.0, TouchPhase::Move)], 28.0, 1.0, at(i));
            assert_eq!(take(&c).y, -12.0);
        }
        w.feed(&c, &mut vec![ev(MouseWheelUnit::Point, 0.0, TouchPhase::End)], 28.0, 1.0, at(6));
        take(&c);
        let mut total = 0.0;
        for i in 7..400 {
            w.feed(&c, &mut vec![], 28.0, 1.0, at(i));
            total += take(&c).y;
        }
        assert!((-600.0..-300.0).contains(&total), "{total}");
        assert_eq!(w.speed, 0.0);
    }
}
