//! USB can raise reported voltage and battery percentage long before the
//! battery has charged. Bound that rise using this mouse's own recent history.
use crate::history::HistoryPoint;

const INITIAL_SECONDS_PER_POINT: u64 = 47; // previous 0.78 min/% time-to-full prior
const MIN_SECONDS_PER_POINT: u64 = 12;
const MAX_SECONDS_PER_POINT: u64 = 180;
const SETTLE_SECONDS: u64 = 120;

#[derive(Default, Debug, Clone, Copy)]
pub struct Charging {
    seconds_per_point: Option<u64>,
    session: Option<Session>,
}

#[derive(Debug, Clone, Copy)]
struct Session {
    start: u64,
    base: i32,
    full_since: Option<u64>,
    unplug: Option<u64>,
}

impl Charging {
    pub fn seconds_per_point(&self) -> u64 {
        self.seconds_per_point.unwrap_or(INITIAL_SECONDS_PER_POINT)
    }

    pub fn merge_rate(&mut self, source: Self) {
        self.seconds_per_point = self.seconds_per_point.or(source.seconds_per_point);
    }

    pub fn anchored(&self) -> bool {
        self.session.is_some_and(|s| s.unplug.is_none())
    }

    pub fn settling(&self) -> bool {
        self.session.is_some_and(|s| s.unplug.is_some())
    }

    // The graph saves unchanged values every ten minutes, while live polls
    // arrive at most three minutes apart during normal activity.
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
                full_since: None,
                unplug: None,
            });
        }
        let rate = self.seconds_per_point();
        let Some(mut session) = self.session else {
            return raw;
        };
        let base = session.base;
        let elapsed = now.saturating_sub(session.start);
        if !charging {
            let unplug = *session.unplug.get_or_insert(now);
            self.session = Some(session);
            // A high first wireless sample can still reflect the USB voltage.
            if now.saturating_sub(unplug) < SETTLE_SECONDS {
                return raw.min(prev.pct);
            }
            self.session = None;
            if now - unplug <= 600 {
                self.learn(base, raw, unplug.saturating_sub(session.start));
            }
            return raw;
        }

        // A confirmed hardware full indication is allowed to finish earlier
        // than the model. Reject instantaneous jumps to 100 on plug-in.
        if raw == 100 {
            if prev.pct == 100 {
                self.session = None;
                return 100;
            }
            let since = *session.full_since.get_or_insert(now);
            if now.saturating_sub(since) >= 30
                && elapsed >= (100 - base) as u64 * MIN_SECONDS_PER_POINT
            {
                self.learn(base, 100, since.saturating_sub(session.start));
                self.session = None;
                return 100;
            }
        } else {
            session.full_since = None;
        }
        self.session = Some(session);
        // Time limits a reported gain. It cannot charge a stationary gauge
        // past what the firmware actually reports, or invent a full charge.
        let ceiling = (base + (elapsed / rate).min(100) as i32).min(99);
        raw.min(ceiling)
    }

    fn learn(&mut self, base: i32, end: i32, duration: u64) {
        let gain = end - base;
        if gain < 10 || duration < 300 {
            return;
        }
        let measured = duration / gain as u64;
        if (MIN_SECONDS_PER_POINT..=MAX_SECONDS_PER_POINT).contains(&measured) {
            self.seconds_per_point = Some(match self.seconds_per_point {
                Some(old) => (old * 2 + measured) / 3,
                None => measured,
            });
        }
    }

    pub fn encode(&self) -> String {
        let rate = self.seconds_per_point.unwrap_or_default();
        if let Some(s) = self.session {
            format!(
                "{rate},{},{},{},{}",
                s.start,
                s.base,
                s.full_since.unwrap_or(0),
                s.unplug.unwrap_or(0)
            )
        } else {
            rate.to_string()
        }
    }

    pub fn decode(value: &str, now: u64) -> Self {
        let mut fields = value.split(',');
        let mut number = || fields.next()?.parse::<u64>().ok();
        let seconds_per_point =
            number().filter(|v| (MIN_SECONDS_PER_POINT..=MAX_SECONDS_PER_POINT).contains(v));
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
            })
        })();
        Self {
            seconds_per_point,
            session,
        }
    }
}
