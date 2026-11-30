//! Lightweight 24-hour battery history persistence for the flyout sparkline graph.
//! Stored as compact CSV lines (`epoch,pct,charging`) in `%LocalAppData%\MouseBatteryTaskbar\history.csv`.

use std::fs;
use std::path::PathBuf;

use crate::settings::AppSettings;

#[derive(Copy, Clone, Debug)]
pub struct HistoryPoint {
    pub epoch: u64,
    pub pct: i32,
    pub charging: bool,
}

pub struct BatteryHistory {
    pub points: Vec<HistoryPoint>,
}

impl BatteryHistory {
    fn file_path() -> PathBuf {
        AppSettings::dir_path().join("history.csv")
    }

    pub fn load(now_epoch: u64) -> Self {
        let mut points = Vec::new();
        let cutoff = now_epoch.saturating_sub(48 * 3600);
        if let Ok(text) = fs::read_to_string(Self::file_path()) {
            for line in text.lines() {
                let mut parts = line.split(',');
                let (Some(ep), Some(pc), Some(ch)) = (parts.next(), parts.next(), parts.next())
                else {
                    continue;
                };
                if let (Ok(epoch), Ok(pct), Ok(chg)) =
                    (ep.trim().parse::<u64>(), pc.trim().parse::<i32>(), ch.trim().parse::<u8>())
                {
                    if epoch >= cutoff && (0..=100).contains(&pct) {
                        points.push(HistoryPoint {
                            epoch,
                            pct,
                            charging: chg != 0,
                        });
                    }
                }
            }
        }
        Self { points }
    }

    pub fn record(&mut self, epoch: u64, pct: i32, charging: bool) {
        if !(0..=100).contains(&pct) {
            return;
        }
        let should_append = match self.points.last() {
            None => true,
            Some(last) => {
                last.pct != pct
                    || last.charging != charging
                    || epoch.saturating_sub(last.epoch) >= 600
            }
        };
        if !should_append {
            return;
        }
        self.points.push(HistoryPoint {
            epoch,
            pct,
            charging,
        });
        let cutoff = epoch.saturating_sub(48 * 3600);
        self.points.retain(|p| p.epoch >= cutoff);
        if self.points.len() > 400 {
            let drain_n = self.points.len() - 400;
            self.points.drain(0..drain_n);
        }
        self.save();
    }

    pub fn save(&self) {
        let _ = fs::create_dir_all(AppSettings::dir_path());
        let mut out = String::with_capacity(self.points.len() * 20);
        for p in &self.points {
            out.push_str(&format!(
                "{},{},{}\n",
                p.epoch,
                p.pct,
                if p.charging { 1 } else { 0 }
            ));
        }
        let _ = fs::write(Self::file_path(), out);
    }

    pub fn last_24h(&self, now_epoch: u64) -> Vec<HistoryPoint> {
        let cutoff = now_epoch.saturating_sub(24 * 3600);
        self.points
            .iter()
            .copied()
            .filter(|p| p.epoch >= cutoff)
            .collect()
    }
}
