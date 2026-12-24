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

#[derive(Debug, Default)]
pub struct DrainSamples(Vec<f64>);

impl DrainSamples {
    pub fn add(&mut self, rate: f64) {
        if (0.1..=30.0).contains(&rate) {
            if self.0.len() >= 12 {
                self.0.remove(0);
            }
            self.0.push(rate);
        }
    }
    pub fn rate(&self) -> Option<f64> {
        consistent_median(self.0.iter().copied())
    }
    pub fn values(&self) -> &[f64] {
        &self.0
    }
}
