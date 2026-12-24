//! Per-profile charging model. A validated model can bridge a frozen USB reading.
//! Time forecasts require multiple comparable, confirmed full charges.
use crate::history::{consistent_median, median, push_recent, uncertainty, Forecast, HistoryPoint};
use std::fmt::Write;

const SETTLE_SECONDS: u64 = 120;
const MAX_SETTLE: u64 = 600;

// A conservative shape for the USB rise limiter while learning. Each point
// above 80 costs 1.5 units, above 90 costs 2. The scale comes from this mouse.
fn units(pct: i32) -> f64 {
    pct as f64 + 0.5 * ((pct - 80).max(0) + (pct - 90).max(0)) as f64
}

#[derive(Debug, Clone, Copy)]
struct Run {
    base: i32,
    end: i32,
    seconds: u64,
    full: bool,
}
impl Run {
    fn spans(self) -> (f64, f64) {
        (
            (self.end.min(90) - self.base).max(0) as f64,
            (self.end - self.base.max(90)).max(0) as f64,
        )
    }
    fn valid(self) -> bool {
        if !(0..=100).contains(&self.base) || !(0..=100).contains(&self.end) {
            return false;
        }
        let gain = self.end - self.base;
        gain >= 10
            && self.seconds >= 300
            && self.full == (self.end == 100)
            && (12..=240).contains(&(self.seconds / gain as u64))
    }
}

#[derive(Clone, Copy, Debug)]
struct Curve {
    fast: f64,
    slow: f64,
}
impl Curve {
    fn seconds(self, base: i32, end: i32) -> f64 {
        (end.min(90) - base).max(0) as f64 * self.fast
            + (end - base.max(90)).max(0) as f64 * self.slow
    }
    fn level(self, base: i32, elapsed: u64) -> i32 {
        (base.min(99)..=99)
            .rev()
            .find(|&p| self.seconds(base, p) <= elapsed as f64)
            .unwrap_or(base.min(99))
    }
}

#[derive(Default, Debug, Clone)]
pub struct Charging {
    session: Option<Session>,
    runs: Vec<Run>,
    pub eta_errors: Vec<(i32, f64)>,
    pub pct_errors: Vec<(i32, f64)>,
}

#[derive(Default, Debug, Clone, Copy)]
struct Session {
    start: u64,
    base: i32,
    full_since: Option<u64>,
    unplug: Option<u64>,
    stable_since: u64,
    stable_level: i32,
    stable_count: u8,
    settled: bool,
    last_move: u64,
    pred_secs: u64,
    uncertain_base: bool,
    unplug_prediction: Option<i32>,
    base_mv: i32,
    voltage_rise: bool,
    last_raw: i32,
    unchanged_since: u64,
}

impl Charging {
    fn learn(&mut self, run: Run) {
        if !run.valid() {
            return;
        }
        // Partial sessions must not crowd out the full-charge observations.
        if self.runs.iter().filter(|r| r.full == run.full).count() >= 12 {
            if let Some(i) = self.runs.iter().position(|r| r.full == run.full) {
                self.runs.remove(i);
            }
        }
        self.runs.push(run);
    }

    // Fit seconds per point on either side of 90%. Full runs determine
    // the total duration. Partial runs constrain the faster first phase.
    fn fit(&self, base: i32, full_only: bool) -> Option<(Curve, Vec<f64>)> {
        let similar = |r: &&Run| (r.base - base).abs() <= 25;
        let full: Vec<_> = self
            .runs
            .iter()
            .filter(similar)
            .filter(|r| r.full)
            .collect();
        let partial: Vec<_> = self
            .runs
            .iter()
            .filter(similar)
            .filter(|r| !r.full)
            .collect();
        let scale = |r: &&Run| {
            let (a, b) = r.spans();
            r.seconds as f64 / (a + 3.0 * b)
        };
        let samples: Vec<_> = full.iter().map(scale).collect();
        let Some(mut fast) = consistent_median(samples.iter().copied()) else {
            if full_only {
                return None;
            }
            let fast = consistent_median(partial.iter().map(scale))?;
            return Some((
                Curve {
                    fast,
                    slow: fast * 3.0,
                },
                vec![],
            ));
        };
        let mut slow = 3.0 * fast;
        let mut fractions: Vec<_> = partial
            .iter()
            .filter_map(|r| {
                let (a, b) = r.spans();
                (a >= 10.0).then(|| r.seconds as f64 / (a + 3.0 * b))
            })
            .collect();
        for _ in 0..2 {
            let Some(mid) = median(fractions.clone()) else {
                break;
            };
            if fractions
                .iter()
                .filter(|&&v| (v - mid).abs() <= mid * 0.3)
                .count()
                < 2
            {
                break;
            }
            fast = mid.clamp(12.0, 240.0);
            let residual = median(
                full.iter()
                    .map(|r| {
                        let (a, b) = r.spans();
                        (r.seconds as f64 - fast * a) / b
                    })
                    .collect(),
            )?;
            slow = residual.clamp(fast, 6.0 * fast);
            fractions = partial
                .iter()
                .filter_map(|r| {
                    let (a, b) = r.spans();
                    let x = (r.seconds as f64 - slow * b) / a;
                    (a >= 10.0 && (12.0..=240.0).contains(&x)).then_some(x)
                })
                .collect();
        }
        // Anchor the total to the median full run even when the ratio hits a bound.
        let ratio = slow / fast;
        let normalized: Vec<_> = full
            .iter()
            .map(|r| {
                let (a, b) = r.spans();
                r.seconds as f64 / (a + ratio * b)
            })
            .collect();
        let fast = consistent_median(normalized.iter().copied())?;
        Some((
            Curve {
                fast,
                slow: fast * ratio,
            },
            normalized,
        ))
    }

    fn comparable(errors: &[(i32, f64)], base: i32) -> Vec<f64> {
        errors
            .iter()
            .filter_map(|&(b, e)| ((b - base).abs() <= 25).then_some(e))
            .collect()
    }

    pub fn forecast(&self, now: u64) -> Forecast {
        let Some(s) = self.session else {
            return Forecast::Learning;
        };
        if s.uncertain_base || s.unplug.is_some() || now < s.start {
            return Forecast::Learning;
        }
        let Some((curve, samples)) = self.fit(s.base, true) else {
            return Forecast::Learning;
        };
        let total = if s.pred_secs > 0 {
            s.pred_secs as f64
        } else {
            curve.seconds(s.base, 100).round()
        };
        let elapsed = (now - s.start) as f64;
        if elapsed > total * 1.35 {
            return Forecast::Learning;
        }
        if elapsed >= total || s.full_since.is_some() {
            return Forecast::Finishing;
        }
        let errors = Self::comparable(&self.eta_errors, s.base);
        let left = (total - elapsed) / 60.0;
        match uncertainty(&errors, samples, 1.0) {
            None => Forecast::High(left),
            Some(w) => Forecast::Range(
                ((total * (1.0 - w) - elapsed) / 60.0).max(0.0),
                (total * (1.0 + w) - elapsed) / 60.0,
            ),
        }
    }

    #[cfg(test)]
    pub fn seconds_left(&self, now: u64) -> Option<u64> {
        let s = self.session?;
        if s.unplug.is_some() || s.full_since.is_some() || now < s.start {
            return None;
        }
        let total = self.fit(s.base, true)?.0.seconds(s.base, 100).round() as u64;
        total.checked_sub(now - s.start).filter(|&n| n > 0)
    }

    pub fn seed(&mut self, other: &Self) {
        if other.runs.len() >= self.runs.len() {
            self.runs.clone_from(&other.runs);
        }
        self.eta_errors.clone_from(&other.eta_errors);
        self.pct_errors.clone_from(&other.pct_errors);
    }

    pub fn merge_rate(&mut self, source: &Self) {
        if self.runs.is_empty() {
            self.seed(source);
        }
    }
    pub fn anchored(&self) -> bool {
        self.session.is_some_and(|s| s.unplug.is_none())
    }
    pub fn settling(&self) -> bool {
        self.session.is_some_and(|s| s.unplug.is_some())
    }

    pub fn settle_deadline(&self) -> Option<u64> {
        self.session?.unplug.map(|t| t.saturating_add(MAX_SETTLE))
    }
    fn wireless(
        &mut self,
        mut s: Session,
        prev: HistoryPoint,
        now: u64,
        raw: i32,
        replay: bool,
    ) -> i32 {
        if s.unplug.is_none() && !replay {
            s.unplug_prediction = self
                .fit(s.base, false)
                .map(|(curve, _)| curve.level(s.base, now.saturating_sub(s.start)));
        }
        let unplug = *s.unplug.get_or_insert(now);
        let elapsed = now.saturating_sub(unplug);
        if !s.settled && elapsed >= SETTLE_SECONDS {
            if s.stable_count == 0 || (s.stable_level - raw).abs() > 1 {
                s.stable_since = now;
                s.stable_level = raw;
                s.stable_count = 1;
            } else if now > prev.epoch {
                s.stable_count = s.stable_count.saturating_add(1);
            }
            // Three readings spanning at least a minute after the initial
            // settling period. A timeout permits correction but never training.
            if elapsed <= MAX_SETTLE
                && s.stable_count >= 3
                && now.saturating_sub(s.stable_since) >= 60
            {
                if !replay && !s.uncertain_base {
                    let run = Run {
                        base: s.base,
                        end: raw,
                        seconds: unplug.saturating_sub(s.start),
                        full: false,
                    };
                    // A first 100% only after unplug gives no exact finish time.
                    if raw < 100 && run.seconds >= 300 {
                        if let Some(pred) = s.unplug_prediction {
                            push_recent(
                                &mut self.pct_errors,
                                (s.base, (pred - raw).abs() as f64),
                                20,
                            );
                        }
                    }
                    self.learn(run);
                }
                s.settled = true;
            } else if elapsed >= MAX_SETTLE {
                s.settled = true;
            }
        }

        let delta = raw - prev.pct;
        // Don't withhold a low-battery warning. Ignore repeated refreshes at
        // the same timestamp, and bound movement in either direction.
        // Track actual movement, so frequent Refresh clicks cannot freeze it.
        if s.last_move == 0 {
            s.last_move = prev.epoch;
        }
        let pct = if raw <= 30 && delta < 0 {
            raw
        } else if !s.settled && delta > 0 {
            prev.pct
        } else {
            let cap = if s.settled && now.saturating_sub(prev.epoch) > 60 {
                10
            } else {
                2
            };
            let step = (now.saturating_sub(s.last_move) / 15).min(cap) as i32;
            prev.pct + delta.clamp(-step, step)
        };
        if pct != prev.pct {
            s.last_move = now;
        }
        self.session = if s.settled && pct == raw {
            None
        } else {
            Some(s)
        };
        pct
    }

    pub fn compensate(
        &mut self,
        prev: Option<HistoryPoint>,
        point: HistoryPoint,
        replay: bool,
    ) -> i32 {
        self.observe(prev, point, 0, replay)
    }

    pub fn observe(
        &mut self,
        prev: Option<HistoryPoint>,
        point: HistoryPoint,
        mv: i32,
        replay: bool,
    ) -> i32 {
        let HistoryPoint {
            epoch: now,
            pct: raw,
            charging,
        } = point;
        let max_gap = if replay { 780 } else { 360 };
        let Some(prev) = prev.filter(|p| now >= p.epoch && now - p.epoch <= max_gap) else {
            self.session = None;
            return raw;
        };
        if charging && !prev.charging {
            // A rapid replug during settling lacks a trustworthy wireless baseline.
            let usable = !self.settling() && !replay;
            self.session = Some(Session {
                start: now,
                base: prev.pct,
                uncertain_base: !usable,
                pred_secs: self
                    .fit(prev.pct, true)
                    .map_or(0, |(curve, _)| curve.seconds(prev.pct, 100).round() as u64),
                base_mv: mv,
                unchanged_since: now,
                last_raw: raw,
                ..Session::default()
            });
        }
        let Some(mut s) = self.session else {
            return raw;
        };
        if !charging {
            return self.wireless(s, prev, now, raw, replay);
        }
        let elapsed = now.saturating_sub(s.start);
        if s.base_mv == 0 && mv > 0 {
            s.base_mv = mv;
        }
        if s.base_mv > 0 && mv > s.base_mv + 20 {
            s.voltage_rise = true;
        }
        if raw != s.last_raw {
            s.last_raw = raw;
            s.unchanged_since = now;
        }
        if raw == 100 {
            if prev.pct == 100 {
                self.session = None;
                return 100;
            }
            let since = *s.full_since.get_or_insert(now);
            if now.saturating_sub(since) >= 30 && elapsed >= (100 - s.base) as u64 * 12 {
                if !replay && !s.uncertain_base {
                    let run = Run {
                        base: s.base,
                        end: 100,
                        seconds: since.saturating_sub(s.start),
                        full: true,
                    };
                    if run.valid() && s.pred_secs > 0 {
                        push_recent(
                            &mut self.eta_errors,
                            (
                                s.base,
                                (s.pred_secs as f64 / run.seconds as f64 - 1.0).abs(),
                            ),
                            20,
                        );
                    }
                    self.learn(run);
                }
                self.session = None;
                return 100;
            }
        } else {
            s.full_since = None;
        }
        self.session = Some(s);
        if let Some((curve, _)) = self.fit(s.base, false) {
            let ceiling = curve.level(s.base, elapsed);
            if !replay
                && !s.uncertain_base
                && raw >= s.base
                && raw < ceiling
                && (s.base_mv == 0 || s.voltage_rise)
                && now.saturating_sub(s.unchanged_since) >= 120
            {
                let errors = Self::comparable(&self.pct_errors, s.base);
                if errors.len() >= 5 && errors.iter().sum::<f64>() <= 3.0 * errors.len() as f64 {
                    return ceiling;
                }
            }
            return raw.min(ceiling.max(prev.pct.min(99)));
        }
        // Cold start jump limiter only. Never derive a forecast from it.
        let budget = units(s.base) + elapsed as f64 / 47.0;
        let ceiling = (0..=99).rev().find(|&p| units(p) <= budget).unwrap_or(0);
        raw.min(ceiling.max(prev.pct.min(99)))
    }

    pub fn encode(&self) -> String {
        // Keep the v2.2.1 session prefix, discarding its single rate.
        let mut out = "0".to_string();
        if let Some(s) = self.session {
            let _ = write!(
                out,
                ",{},{},{},{},{},{},{},{},{}",
                s.start,
                s.base,
                s.full_since.unwrap_or(0),
                s.unplug.unwrap_or(0),
                s.stable_since,
                s.stable_level,
                s.stable_count,
                s.settled as u8,
                s.last_move
            );
            let _ = write!(
                out,
                ",{},{},{},{},{},{},{}",
                s.pred_secs,
                s.unplug_prediction.unwrap_or(101),
                s.base_mv,
                s.voltage_rise as u8,
                s.last_raw,
                s.unchanged_since,
                s.uncertain_base as u8
            );
        }
        for r in &self.runs {
            let _ = write!(out, ";{},{},{},{}", r.base, r.end, r.seconds, r.full as u8);
        }
        out
    }

    pub fn decode(value: &str, now: u64) -> Self {
        let mut records = value.split(';');
        let mut fields = records.next().unwrap_or_default().split(',').skip(1);
        let mut number = || fields.next()?.parse::<u64>().ok();
        let session = (|| {
            let start = number()?;
            let base = number()?;
            let full = number()?;
            let unplug = number()?;
            if start > now
                || base > 100
                || full > now
                || unplug > now
                || (full != 0 && full < start)
                || (unplug != 0 && unplug < start)
            {
                return None;
            }
            Some(Session {
                start,
                base: base as i32,
                full_since: (full != 0).then_some(full),
                unplug: (unplug != 0).then_some(unplug),
                stable_since: number().unwrap_or(0).min(now),
                stable_level: number().unwrap_or(0).min(100) as i32,
                stable_count: number().unwrap_or(0).min(3) as u8,
                settled: number() == Some(1),
                last_move: number().unwrap_or(0).min(now),
                pred_secs: number().unwrap_or(0).min(86400),
                unplug_prediction: number().filter(|&p| p <= 99).map(|v| v as i32),
                base_mv: number().unwrap_or(0).min(4600) as i32,
                voltage_rise: number() == Some(1),
                last_raw: number().unwrap_or(0).min(100) as i32,
                unchanged_since: number().unwrap_or(now).min(now),
                uncertain_base: number() == Some(1),
            })
        })();
        let mut result = Self {
            session,
            ..Self::default()
        };
        for row in records {
            let mut f = row.split(',');
            if let (Some(Ok(base)), Some(Ok(end)), Some(Ok(seconds)), Some(full)) = (
                f.next().map(str::parse),
                f.next().map(str::parse),
                f.next().map(str::parse),
                f.next(),
            ) {
                if matches!(full, "1" | "0") {
                    result.learn(Run {
                        base,
                        end,
                        seconds,
                        full: full == "1",
                    });
                }
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_countdown_requires_matching_cycles_and_expires() {
        let mut charge = Charging::decode("22,5000,50,0,0", 5000);
        assert_eq!(charge.seconds_left(5000), None);
        for duration in [1950, 2015] {
            charge.learn(Run {
                base: 50,
                end: 100,
                seconds: duration,
                full: true,
            });
        }
        charge.learn(Run {
            base: 50,
            end: 85,
            seconds: 1000,
            full: false,
        });
        assert_eq!(charge.seconds_left(5000), None);
        charge.learn(Run {
            base: 50,
            end: 100,
            seconds: 1885,
            full: true,
        });
        assert_eq!(charge.seconds_left(5000), Some(1950));
        assert_eq!(charge.seconds_left(5300), Some(1650));
        assert_eq!(charge.seconds_left(6950), None);
        let restored = Charging::decode(&charge.encode(), 5300);
        assert_eq!(restored.seconds_left(5300), Some(1650));
        charge.session.as_mut().unwrap().base = 85;
        assert_eq!(charge.seconds_left(5300), None);
    }

    #[test]
    fn repeated_refreshes_cannot_block_a_settled_correction() {
        let mut c = Charging::decode("0,100,60,0,700,820,80,3,1,880", 880);
        let mut prev = HistoryPoint {
            epoch: 880,
            pct: 70,
            charging: false,
        };
        for now in 881..=910 {
            let point = HistoryPoint {
                epoch: now,
                pct: 80,
                charging: false,
            };
            let pct = c.compensate(Some(prev), point, false);
            prev = HistoryPoint { pct, ..point };
        }
        assert_eq!(prev.pct, 72);
    }

    #[test]
    fn inconsistent_samples_hide_eta_and_an_outlier_does_not_drive_it() {
        let mut charge = Charging::decode("0,5000,50,0,0", 5000);
        for seconds in [750, 1950, 4000] {
            charge.learn(Run {
                base: 50,
                end: 100,
                seconds,
                full: true,
            });
        }
        assert_eq!(charge.seconds_left(5000), None);
        for seconds in [1900, 2000] {
            charge.learn(Run {
                base: 50,
                end: 100,
                seconds,
                full: true,
            });
        }
        assert_eq!(charge.seconds_left(5000), Some(1950));
        assert!(units(100) - units(90) > units(90) - units(80));
        assert!(units(90) - units(80) > units(80) - units(70));
    }

    #[test]
    fn settling_survives_restart_and_ignores_repeated_refreshes() {
        let mut c = Charging::decode("0,100,60,0,700", 700);
        let mut p = HistoryPoint {
            epoch: 700,
            pct: 70,
            charging: false,
        };
        for (epoch, raw, display) in [
            (849, 90, 70),
            (849, 90, 70),
            (886, 80, 70),
            (916, 80, 70),
            (946, 80, 72),
            (976, 80, 74),
        ] {
            let point = HistoryPoint {
                epoch,
                pct: raw,
                charging: false,
            };
            let pct = c.compensate(Some(p), point, false);
            assert_eq!(pct, display);
            c = Charging::decode(&c.encode(), epoch);
            p = HistoryPoint { pct, ..point };
        }
        assert_eq!(c.runs.len(), 1);
        assert_eq!(c.runs[0].end, 80);
        assert_eq!(c.runs[0].seconds, 600);
        let point = HistoryPoint {
            epoch: 980,
            pct: 10,
            charging: false,
        };
        assert_eq!(c.compensate(Some(p), point, false), 10);
    }

    const X1:&str="0;50,100,1893,1;35,100,2066,0;50,90,878,0;55,100,1789,1;55,100,1733,1;55,95,1151,0;45,100,2132,1";
    #[test]
    fn learn_both_slopes_and_exclude_unconfirmed_duration() {
        let c = Charging::decode(X1, 0);
        assert_eq!(c.runs.len(), 6);
        let curve = c.fit(50, true).unwrap().0;
        assert!(curve.slow / curve.fast > 4.0);
        assert!((curve.level(50, 878) - 90).abs() <= 3);
        assert!((curve.level(55, 1151) - 95).abs() <= 3);
        let prior = Charging::decode(X1.rsplit_once(';').unwrap().0, 0);
        let seconds = prior.fit(45, true).unwrap().0.seconds(45, 100);
        println!(
            "X1 fourth charge from earlier data: {:.0}s vs 2132s",
            seconds
        );
        assert!((seconds - 2132.0).abs() < 180.0);
    }

    #[test]
    fn frozen_prediction_survives_restart_and_scores_once() {
        let mut c = Charging::decode("0;50,100,1400,1;50,100,1400,1;50,100,1400,1", 0);
        let mut prev = HistoryPoint {
            epoch: 1,
            pct: 50,
            charging: false,
        };
        for t in [10, 310, 610, 910, 1210, 1510, 1540, 1570] {
            let p = HistoryPoint {
                epoch: t,
                pct: if t >= 1510 { 100 } else { 95 },
                charging: true,
            };
            let pct = c.compensate(Some(prev), p, false);
            prev = HistoryPoint { pct, ..p };
            if t == 610 {
                c = Charging::decode(&c.encode(), t);
                assert_eq!(c.session.unwrap().pred_secs, 1400);
                assert!(matches!(c.forecast(t), Forecast::Range(..)));
                assert_eq!(c.forecast(1410), Forecast::Finishing);
                assert_eq!(c.forecast(2000), Forecast::Learning);
                c.eta_errors = vec![(50, 0.05); 5];
                assert!(matches!(c.forecast(t), Forecast::High(_)));
                c.eta_errors.clear();
            }
        }
        assert_eq!(c.eta_errors.len(), 1);
        assert!((c.eta_errors[0].1 - 100.0 / 1500.0).abs() < 1e-6);
    }

    #[test]
    fn first_full_after_unplug_never_trains() {
        let mut c = Charging::decode("0,100,60,0,700", 700);
        c.session.as_mut().unwrap().unplug_prediction = Some(85);
        let mut prev = HistoryPoint {
            epoch: 700,
            pct: 90,
            charging: false,
        };
        for epoch in [820, 850, 880, 910, 940, 970, 1000] {
            let point = HistoryPoint {
                epoch,
                pct: 100,
                charging: false,
            };
            let pct = c.compensate(Some(prev), point, false);
            prev = HistoryPoint { pct, ..point };
        }
        assert!(c.runs.is_empty() && c.pct_errors.is_empty());
        assert_eq!(prev.pct, 100);
    }
}
