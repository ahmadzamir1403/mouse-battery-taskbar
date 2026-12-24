//! Rolling history owned and persisted by a single mouse profile.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct HistoryPoint {
    pub epoch: u64,
    pub pct: i32,
    pub charging: bool,
}

impl HistoryPoint {
    pub fn parse(row: &str, now: u64) -> Option<Self> {
        Self::parse_cached(row, now).filter(|p| p.epoch >= now.saturating_sub(48 * 3600))
    }
    pub fn parse_cached(row: &str, now: u64) -> Option<Self> {
        let mut parts = row.split(',');
        let epoch = parts.next()?.parse().ok()?;
        let pct = parts.next()?.parse().ok()?;
        let charging = match parts.next()? {
            "1" => true,
            "0" => false,
            _ => return None,
        };
        (epoch <= now && (0..=100).contains(&pct)).then_some(Self {
            epoch,
            pct,
            charging,
        })
    }
}

#[derive(Default, Debug)]
pub struct BatteryHistory {
    pub points: Vec<HistoryPoint>,
}

impl BatteryHistory {
    pub fn record(&mut self, epoch: u64, pct: i32, charging: bool) {
        if !(0..=100).contains(&pct) {
            return;
        }
        if self.points.last().is_some_and(|last| {
            last.pct == pct && last.charging == charging && epoch.saturating_sub(last.epoch) < 600
        }) {
            return;
        }
        self.points.push(HistoryPoint {
            epoch,
            pct,
            charging,
        });
        self.trim(epoch);
    }

    pub fn trim(&mut self, now: u64) {
        self.points
            .retain(|p| p.epoch >= now.saturating_sub(48 * 3600) && p.epoch <= now);
        self.points.drain(..self.points.len().saturating_sub(400));
    }

    pub fn last_24h(&self, now: u64) -> Vec<HistoryPoint> {
        self.points
            .iter()
            .copied()
            .filter(|p| (now.saturating_sub(24 * 3600)..=now).contains(&p.epoch))
            .collect()
    }
}

/// Require at least three observations and a majority near their median.
/// A single unusually fast session must not dominate a forecast.
pub fn consistent_median(samples: impl Iterator<Item = f64>) -> Option<f64> {
    let mut values: Vec<_> = samples.filter(|v| v.is_finite() && *v > 0.0).collect();
    if values.len() < 3 {
        return None;
    }
    values.sort_by(f64::total_cmp);
    let n = values.len();
    let median = (values[(n - 1) / 2] + values[n / 2]) / 2.0;
    let nearby = values
        .iter()
        .filter(|&&v| (v - median).abs() <= median * 0.30)
        .count();
    (nearby >= 3 && nearby > n / 2).then_some(median)
}

pub fn push_recent<T>(items: &mut Vec<T>, value: T, limit: usize) {
    if items.len() >= limit {
        items.remove(0);
    }
    items.push(value);
}

pub fn median(mut v: Vec<f64>) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    v.sort_by(f64::total_cmp);
    Some((v[v.len() / 2] + v[(v.len() - 1) / 2]) * 0.5)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Forecast {
    Learning,
    Finishing,
    Range(f64, f64), // minutes
    High(f64),
}

pub fn uncertainty(errors: &[f64], mut samples: Vec<f64>, coverage: f64) -> Option<f64> {
    let mean = errors.iter().sum::<f64>() / errors.len().max(1) as f64;
    if errors.len() >= 5 && mean <= 0.10 && coverage >= 0.50 {
        return None;
    }
    samples.sort_by(f64::total_cmp);
    let n = samples.len();
    let spread = if errors.len() >= 3 {
        mean
    } else if n >= 3 {
        (samples[3 * n / 4] - samples[n / 4]) / samples[n / 2]
    } else {
        0.35
    };
    Some((spread + 0.15 * (1.0 - coverage)).clamp(0.12, 0.35))
}

#[derive(Debug, Default)]
pub struct DrainSamples {
    pub global: Vec<f64>, // active minutes per point
    pub bands: [Vec<f64>; 10],
    pub errors: Vec<f64>,
}

fn band(pct: i32) -> usize {
    ((pct - 1) / 10) as usize
}

impl DrainSamples {
    pub fn add(&mut self, rate: f64) {
        if (0.1..=30.0).contains(&rate) {
            push_recent(&mut self.global, 60.0 / rate, 20);
        }
    }
    fn step(&mut self, upper: i32, lower: i32, mpp: f64) {
        push_recent(&mut self.global, mpp, 20);
        for samples in &mut self.bands[band(lower + 1)..=band(upper)] {
            push_recent(samples, mpp, 8);
        }
    }
    pub fn rate(&self) -> Option<f64> {
        consistent_median(self.global.iter().copied()).map(|m| 60.0 / m)
    }
    fn span(&self, upper: i32, lower: i32) -> Option<(f64, f64)> {
        if lower >= upper || lower < 0 || upper > 100 {
            return None;
        }
        let global = 60.0 / self.rate()?;
        let (mut mins, mut covered) = (0.0, 0);
        for (i, v) in self.bands.iter().enumerate() {
            let start = i as i32 * 10;
            let points = upper.min(start + 10) - lower.max(start);
            if points <= 0 {
                continue;
            }
            let n = v.len() as f64;
            let local = median(v.clone()).unwrap_or(global);
            mins += points as f64 * (n * local + 1.5 * global) / (n + 1.5);
            if n >= 2.0 {
                covered += points;
            }
        }
        Some((mins, covered as f64 / (upper - lower) as f64))
    }
    pub fn forecast(&self, pct: i32) -> Forecast {
        let Some((mins, coverage)) = self.span(pct, 0) else {
            return Forecast::Learning;
        };
        match uncertainty(&self.errors, self.global.clone(), coverage) {
            None => Forecast::High(mins),
            Some(w) => Forecast::Range(mins * (1.0 - w), mins * (1.0 + w)),
        }
    }
}

// Only complete intervals between firmware transitions count. A sleep gap
// at an unchanged level preserves the measured part of the current interval.
#[derive(Default, Debug)]
pub struct DrainTracker {
    hz: u32,
    upper: i32,
    active: u64,
    paused: bool,
    target: i32,
    predicted: f64,
    stretch: u64,
}

impl DrainTracker {
    pub fn pause(&mut self) {
        self.paused = true;
    }
    pub fn observe(
        &mut self,
        rates: &mut std::collections::BTreeMap<u32, DrainSamples>,
        hz: u32,
        prev: HistoryPoint,
        now: u64,
        pct: i32,
    ) {
        let dt = now.saturating_sub(prev.epoch);
        let drop = prev.pct - pct;
        if prev.charging || now < prev.epoch || hz != self.hz || !(0..=10).contains(&drop) {
            *self = Self {
                hz,
                ..Self::default()
            };
            return;
        }
        if self.paused || dt > 360 {
            self.paused = false;
            if drop != 0 {
                *self = Self {
                    hz,
                    ..Self::default()
                };
            }
            return;
        }
        if self.upper > 0 {
            self.active += dt;
            self.stretch += dt;
        }
        if drop == 0 {
            return;
        }
        if self.upper > 0 {
            let points = self.upper - pct;
            if points < 5 {
                return;
            }
            let mpp = self.active as f64 / 60.0 / points as f64;
            if self.active >= 300 && points <= 10 && (2.0..=600.0).contains(&mpp) {
                let data = rates.entry(hz).or_default();
                if self.predicted > 0.0 && pct <= self.target {
                    // Don't score a 15-point forecast against a longer interval.
                    if pct == self.target {
                        let err = (self.predicted * 60.0 / self.stretch as f64 - 1.0).abs();
                        push_recent(&mut data.errors, err, 20);
                    }
                    self.predicted = 0.0;
                }
                data.step(self.upper, pct, mpp);
            } else {
                self.predicted = 0.0;
            }
        }
        self.upper = pct;
        self.active = 0;
        if self.predicted == 0.0 {
            self.target = pct - 15;
            self.stretch = 0;
            self.predicted = rates
                .get(&hz)
                .and_then(|s| s.span(pct, self.target))
                .map_or(0.0, |p| p.0);
        }
    }
    pub fn encode(&self) -> Option<String> {
        (self.upper > 0).then(|| {
            format!(
                "{},{},{},{},{},{}",
                self.hz, self.upper, self.active, self.target, self.predicted, self.stretch
            )
        })
    }
    pub fn decode(value: &str) -> Option<Self> {
        let mut f = value.split(',');
        let s = Self {
            hz: f.next()?.parse().ok()?,
            upper: f.next()?.parse().ok()?,
            active: f.next()?.parse().ok()?,
            target: f.next()?.parse().ok()?,
            predicted: f.next()?.parse().ok()?,
            stretch: f.next()?.parse().ok()?,
            paused: true,
        };
        ((1..=100).contains(&s.upper)
            && s.hz > 0
            && s.active <= s.stretch
            && s.stretch <= 864000
            && (-15..=85).contains(&s.target)
            && (0.0..=9000.0).contains(&s.predicted))
        .then_some(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn forecasts_are_monotone_and_require_coverage() {
        let mut d = DrainSamples::default();
        assert_eq!(d.forecast(80), Forecast::Learning);
        for _ in 0..5 {
            d.step(90, 85, 5.0);
        }
        d.errors = vec![0.02; 5];
        assert!(matches!(d.forecast(90), Forecast::Range(..)));
        for i in 1..=10 {
            for _ in 0..2 {
                d.step(i * 10, i * 10 - 5, if i == 5 { 8.0 } else { 5.0 });
            }
        }
        assert!(matches!(d.forecast(90), Forecast::High(_)));
        for p in 2..=100 {
            assert!(d.span(p, 0).unwrap().0 > d.span(p - 1, 0).unwrap().0);
        }
        assert!(d.span(50, 40).unwrap().0 > d.span(70, 60).unwrap().0);
        assert_eq!(d.global.len(), 20);
    }

    #[test]
    fn stretch_is_scored_before_learning_and_only_once() {
        let mut d = DrainSamples::default();
        for _ in 0..3 {
            d.add(10.0);
        }
        let mut rates = std::collections::BTreeMap::from([(2000, d)]);
        let mut tracker = DrainTracker::default();
        let mut prev = HistoryPoint {
            epoch: 1,
            pct: 100,
            charging: false,
        };
        for epoch in (301..=5101).step_by(300) {
            let pct = if epoch < 601 {
                100
            } else {
                95 - 5 * ((epoch - 601) / 1500) as i32
            };
            tracker.observe(&mut rates, 2000, prev, epoch, pct);
            prev = HistoryPoint {
                epoch,
                pct,
                charging: false,
            };
        }
        // 15 points at 6 minutes per point predicted, actual 75 min.
        let errors = &rates[&2000].errors;
        assert_eq!(errors.len(), 1);
        assert!((errors[0] - 0.2).abs() < 1e-6);
    }
}
