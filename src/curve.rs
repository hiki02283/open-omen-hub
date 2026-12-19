//! Fan curve evaluation. Pure logic, no hardware access.

use crate::config::{Config, Point, Program};

/// Fan levels for a temperature, with the curve's points sorted by temperature.
pub fn levels(points: &[Point], temp: u8, cfg: &Config) -> [u8; 2] {
    let Some(first) = points.first() else {
        return [cfg.fan_max; 2]; // No curve: cool rather than cook.
    };
    let next = points.partition_point(|p| p.temp <= temp);
    let raw = if next == 0 {
        [first.cpu, first.gpu]
    } else {
        let a = points[next - 1];
        match points.get(next) {
            Some(b) if cfg.smooth => {
                let t = (temp - a.temp) as f32 / (b.temp - a.temp) as f32;
                let mix = |x: u8, y: u8| {
                    // A stopped fan cannot run between zero and its minimum.
                    let v = (x as f32 + (y as f32 - x as f32) * t).round() as u8;
                    if v >= cfg.fan_min {
                        v
                    } else if x == 0 {
                        0
                    } else {
                        cfg.fan_min.min(x.max(y))
                    }
                };
                [mix(a.cpu, b.cpu), mix(a.gpu, b.gpu)]
            }
            _ => [a.cpu, a.gpu],
        }
    };
    // 0xFF would mean "automatic", so never let a level get near it.
    raw.map(|v| v.min(70))
}

/// Follows rises at once, but lags `hysteresis` degrees behind when cooling,
/// so the fans do not hunt around a curve point.
#[derive(Debug, Default, Clone, Copy)]
pub struct Lag(Option<u8>);
impl Lag {
    pub fn update(&mut self, temp: u8, hysteresis: u8) -> u8 {
        let held = self.0.unwrap_or(temp);
        let v = held.clamp(temp, temp.saturating_add(hysteresis));
        self.0 = Some(v);
        v
    }
}

/// Moves a point while keeping the curve sorted and its levels non-decreasing.
pub fn drag(p: &mut Program, i: usize, fan: usize, temp: u8, level: u8, cfg: &Config) {
    let n = p.points.len();
    if i >= n {
        return;
    }
    // The first point anchors the curve at 0 °C.
    if i > 0 {
        let lo = p.points[i - 1].temp + 1;
        let hi = if i + 1 < n {
            p.points[i + 1].temp - 1
        } else {
            100
        };
        if lo <= hi {
            p.points[i].temp = temp.clamp(lo, hi);
        }
    }
    let level = if level < cfg.fan_min / 2 {
        0
    } else {
        level.clamp(cfg.fan_min, cfg.fan_max + 2)
    };
    for (j, pt) in p.points.iter_mut().enumerate() {
        let v = if fan == 0 { &mut pt.cpu } else { &mut pt.gpu };
        if j == i || (j < i && *v > level) || (j > i && *v < level) {
            *v = level;
        }
    }
}

/// Adds a point on the curve at `temp`; returns its index.
pub fn insert(p: &mut Program, temp: u8, cfg: &Config) -> Option<usize> {
    if p.points.len() >= 24 || temp > 100 || p.points.iter().any(|q| q.temp == temp) {
        return None;
    }
    let [cpu, gpu] = levels(&p.points, temp, cfg);
    let i = p.points.partition_point(|q| q.temp < temp);
    p.points.insert(i, Point { temp, cpu, gpu });
    Some(i)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> Config {
        Config::default()
    }
    fn pt(temp: u8, cpu: u8, gpu: u8) -> Point {
        Point { temp, cpu, gpu }
    }

    #[test]
    fn steps_like_omenmon() {
        let c = Config {
            smooth: false,
            ..cfg()
        };
        let p = [pt(0, 21, 0), pt(50, 25, 0), pt(55, 25, 25)];
        assert_eq!(levels(&p, 49, &c), [21, 0]);
        assert_eq!(levels(&p, 50, &c), [25, 0]);
        assert_eq!(levels(&p, 99, &c), [25, 25]);
    }
    #[test]
    fn interpolates_without_stalling() {
        let p = [pt(40, 0, 20), pt(60, 40, 40)];
        assert_eq!(levels(&p, 45, &cfg()), [0, 25]); // 10 is below the minimum
        assert_eq!(levels(&p, 50, &cfg()), [20, 30]);
        assert_eq!(levels(&p, 60, &cfg()), [40, 40]);
        assert_eq!(levels(&p, 10, &cfg()), [0, 20]);
    }
    #[test]
    fn never_decreases_with_temperature() {
        for p in &cfg().programs {
            let mut last = [0, 0];
            for t in 0..=110 {
                let l = levels(&p.points, t, &cfg());
                assert!(l[0] >= last[0] && l[1] >= last[1], "{} at {t}", p.name);
                last = l;
            }
        }
    }
    #[test]
    fn empty_curve_is_full_speed() {
        assert_eq!(levels(&[], 50, &cfg()), [55, 55]);
    }
    #[test]
    fn lag() {
        let mut l = Lag::default();
        assert_eq!(l.update(60, 3), 60);
        assert_eq!(l.update(58, 3), 60);
        assert_eq!(l.update(55, 3), 58);
        assert_eq!(l.update(70, 3), 70);
    }
    #[test]
    fn dragging_keeps_order() {
        let c = cfg();
        let mut p = c.programs[1].clone();
        drag(&mut p, 3, 0, 99, 55, &c);
        assert!(
            p.points
                .windows(2)
                .all(|w| w[0].temp < w[1].temp && w[0].cpu <= w[1].cpu)
        );
        drag(&mut p, 5, 1, 0, 0, &c);
        assert!(
            p.points
                .windows(2)
                .all(|w| w[0].temp < w[1].temp && w[0].gpu <= w[1].gpu)
        );
        assert_eq!(p.points[0].temp, 0);
    }
    #[test]
    fn insert_is_on_curve() {
        let c = cfg();
        let mut p = c.programs[0].clone();
        let i = insert(&mut p, 72, &c).unwrap();
        assert_eq!(p.points[i], pt(72, 42, 42));
        assert!(insert(&mut p, 72, &c).is_none());
    }
}
