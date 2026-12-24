//! Per-profile charging model. Raw firmware limits the displayed level.
//! Time forecasts require multiple comparable, confirmed full charges.
use crate::history::{consistent_median, HistoryPoint};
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
    fn scale(self) -> f64 {
        self.seconds as f64 / (units(self.end) - units(self.base))
    }
}

#[derive(Default, Debug, Clone)]
pub struct Charging {
    session: Option<Session>,
    runs: Vec<Run>,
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
}

impl Charging {
    fn learn(&mut self, run: Run) {
        if !(0..=100).contains(&run.base) || !(0..=100).contains(&run.end) {
            return;
        }
        let gain = run.end - run.base;
        if gain < 10
            || run.seconds < 300
            || (run.full && run.end != 100)
            || !(12..=240).contains(&(run.seconds / gain as u64))
        {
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

    fn scale(&self, base: i32, full_only: bool) -> Option<f64> {
        let mut samples: Vec<_> = self
            .runs
            .iter()
            .rev()
            .filter(|r| (!full_only || r.full) && (r.base - base).abs() <= 20)
            .collect();
        samples.sort_by_key(|r| (r.base - base).abs());
        consistent_median(samples.into_iter().take(7).map(|r| r.scale()))
    }

    pub fn seconds_left(&self, now: u64) -> Option<u64> {
        let s = self.session?;
        if s.unplug.is_some() || s.full_since.is_some() || now < s.start {
            return None;
        }
        let total = ((units(100) - units(s.base)) * self.scale(s.base, true)?).round() as u64;
        // Countdown is anchored to elapsed time, independent of USB plateaus.
        // Retire a missed prediction instead of repeatedly claiming one minute.
        total.checked_sub(now - s.start).filter(|&n| n > 0)
    }

    pub fn merge_rate(&mut self, source: &Self) {
        if self.runs.is_empty() {
            self.runs.clone_from(&source.runs);
        }
    }
    pub fn anchored(&self) -> bool {
        self.session.is_some_and(|s| s.unplug.is_none())
    }
    pub fn settling(&self) -> bool {
        self.session.is_some_and(|s| s.unplug.is_some())
    }

    fn wireless(
        &mut self,
        mut s: Session,
        prev: HistoryPoint,
        now: u64,
        raw: i32,
        replay: bool,
    ) -> i32 {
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
                if !replay {
                    self.learn(Run {
                        base: s.base,
                        end: raw,
                        seconds: unplug.saturating_sub(s.start),
                        full: false,
                    });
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
            let step = (now.saturating_sub(s.last_move) / 15).min(2) as i32;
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
            self.session = Some(Session {
                start: now,
                base: prev.pct,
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
        if raw == 100 {
            if prev.pct == 100 {
                self.session = None;
                return 100;
            }
            let since = *s.full_since.get_or_insert(now);
            if now.saturating_sub(since) >= 30 && elapsed >= (100 - s.base) as u64 * 12 {
                if !replay {
                    self.learn(Run {
                        base: s.base,
                        end: 100,
                        seconds: since.saturating_sub(s.start),
                        full: true,
                    });
                }
                self.session = None;
                return 100;
            }
        } else {
            s.full_since = None;
        }
        self.session = Some(s);
        // With sparse data the old 47 s/point prior only limits visible jumps.
        // Never use that fallback to produce an ETA.
        let scale = self.scale(s.base, false).unwrap_or(47.0);
        let budget = units(s.base) + elapsed as f64 / scale;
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
            })
        })();
        let mut result = Self {
            session,
            runs: Vec::new(),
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
}
