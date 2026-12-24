//! Physical mouse profiles. Each connection represents one HID endpoint.
use crate::{
    hid_mouse::{BatteryReading, DetectedDevice},
    history::{BatteryHistory, HistoryPoint},
    logger::log_line,
    settings::AppSettings,
};
use std::{collections::BTreeMap, fmt::Write, fs, path::Path};

#[derive(Default, Debug)]
pub struct MouseProfile {
    pub name: String,
    pub connections: Vec<String>,
    pub history: BatteryHistory,
    pub alerts: bool,
    pub threshold: i32,
    pub warned_low: bool,
    pub warned_crit_10: bool,
    pub notified_full_100: bool,
    pub last_full: u64,
    pub dpi: u32,
    pub hz: u32,
    pub mv: i32,
    pub last: Option<HistoryPoint>,
    pub rates: BTreeMap<u32, f32>,
    pending: Option<i32>,
    baseline: Option<(u64, i32, u32)>,
}

impl MouseProfile {
    fn new(name: &str, defaults: &AppSettings) -> Self {
        Self {
            name: name.to_string(),
            alerts: defaults.low_battery_alerts,
            threshold: defaults.low_alert_threshold,
            ..Self::default()
        }
    }

    pub fn cached(&self) -> Option<BatteryReading> {
        let p = self.last?;
        Some(BatteryReading {
            device_key: String::new(),
            product_name: self.name.clone(),
            percent: p.pct,
            raw_percent: p.pct,
            voltage_mv: self.mv,
            charging: false,
            polling_hz: self.hz,
            dpi: self.dpi,
            dpi_stages: vec![],
            dpi_stage_idx: 0,
            awake: false,
            updated_epoch: p.epoch,
        })
    }

    pub fn pause(&mut self) {
        self.pending = None;
        self.baseline = None;
    }

    // Keep the firmware's scale. Require a second reading for reversals and large
    // discontinuities, but never delay a critical warning or carry over stale data.
    pub fn observe(&mut self, r: &mut BatteryReading) {
        let now = r.updated_epoch;
        let raw = r.raw_percent;
        let mut pct = raw;
        let prior = self
            .last
            .filter(|p| now >= p.epoch && now - p.epoch <= 360 && p.charging == r.charging);
        if let Some(p) = prior {
            let delta = raw - p.pct;
            let unusual = delta.abs() > 5 || (if r.charging { delta < 0 } else { delta > 0 });
            if unusual && p.pct != 100 && (r.charging || raw > self.threshold) {
                let confirmed = self.pending.is_some_and(|v| {
                    (v - p.pct).signum() == delta.signum() && (v - raw).abs() <= 5
                });
                if !confirmed {
                    pct = p.pct;
                    self.pending = Some(raw);
                } else {
                    self.pending = None;
                }
            } else {
                self.pending = None;
            }
        } else {
            self.pause();
        }
        if pct == 100 && raw == 100 && self.last.is_none_or(|p| p.pct != 100) {
            self.last_full = now;
        }
        if r.polling_hz > 0 {
            self.hz = r.polling_hz;
        }
        if r.dpi > 0 {
            self.dpi = r.dpi;
        }
        self.mv = r.voltage_mv;
        if r.charging || r.polling_hz == 0 {
            self.baseline = None;
        } else if self.pending.is_none() {
            let (start, base, hz) = *self.baseline.get_or_insert((now, pct, self.hz));
            let elapsed = now.saturating_sub(start);
            if hz != self.hz || pct > base {
                self.baseline = Some((now, pct, self.hz));
            } else if base - pct >= 5 && elapsed >= 900 {
                let rate = (base - pct) as f32 * 3600.0 / elapsed as f32;
                if (0.1..=25.0).contains(&rate) {
                    self.rates
                        .entry(hz)
                        .and_modify(|v| *v = *v * 0.7 + rate * 0.3)
                        .or_insert(rate);
                }
                self.baseline = Some((now, pct, self.hz));
            }
        }
        r.percent = pct;
        r.product_name = self.name.clone();
        self.last = Some(HistoryPoint {
            epoch: now,
            pct,
            charging: r.charging,
        });
        self.history.record(now, pct, r.charging);
    }
}

// A bare VID:PID is a one-time migration hint. Bind it to a concrete endpoint
// only when there is a single candidate. Exact Windows paths take precedence.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Routes {
    pub preferred: Option<usize>,
    pub connections: Vec<Vec<String>>,
}

fn model(key: &str) -> &str {
    key.split(['#', '@']).next().unwrap_or(key)
}
fn signature(d: &DetectedDevice) -> String {
    match &d.serial {
        Some(s) => format!("{}@{}", d.key, s),
        None => d.key.clone(),
    }
}

impl Routes {
    fn find(&self, d: &DetectedDevice, devices: &[DetectedDevice]) -> Option<(usize, usize)> {
        let locate = |matches: &dyn Fn(&str) -> bool| {
            self.connections
                .iter()
                .enumerate()
                .find_map(|(i, list)| list.iter().position(|k| matches(k)).map(|j| (i, j)))
        };
        if let Some(hit) = locate(&|k| {
            let (path, serial) = k.split_once('@').unwrap_or((k, ""));
            path == d.key && (serial.is_empty() || d.serial.as_ref().is_none_or(|s| s == serial))
        }) {
            return Some(hit);
        }
        if let Some(serial) = &d.serial {
            let unique = devices
                .iter()
                .filter(|other| other.serial.as_ref() == Some(serial))
                .count()
                == 1;
            let matches = |k: &str| k.split_once('@').is_some_and(|(_, s)| s == serial);
            if unique
                && self
                    .connections
                    .iter()
                    .flatten()
                    .filter(|k| matches(k))
                    .count()
                    == 1
            {
                if let Some(hit) = locate(&matches) {
                    return Some(hit);
                }
            }
        }
        let id = model(&d.key);
        if devices
            .iter()
            .filter(|other| model(&other.key) == id)
            .count()
            == 1
        {
            return locate(&|k| k == id);
        }
        None
    }

    pub fn owner(&self, d: &DetectedDevice, devices: &[DetectedDevice]) -> Option<usize> {
        self.find(d, devices).map(|(i, _)| i)
    }
}

#[derive(Default)]
pub struct ProfileStore {
    pub mice: Vec<MouseProfile>,
    pub active: usize,
    pub preferred: Option<usize>,
}

impl ProfileStore {
    pub fn current(&self) -> &MouseProfile {
        &self.mice[self.active]
    }
    pub fn current_mut(&mut self) -> &mut MouseProfile {
        &mut self.mice[self.active]
    }
    pub fn routes(&self) -> Routes {
        Routes {
            preferred: self.preferred,
            connections: self.mice.iter().map(|p| p.connections.clone()).collect(),
        }
    }
    pub fn select(&mut self, idx: usize) {
        if idx != self.active {
            self.current_mut().pause();
            self.active = idx;
            self.current_mut().pause();
        }
    }

    fn add(&mut self, name: &str, key: String, defaults: &AppSettings) -> usize {
        if self.mice.len() == 1 && self.mice[0].connections.is_empty() {
            self.mice.clear();
        }
        let mut label = name.to_string();
        let mut n = 1;
        while self.mice.iter().any(|p| p.name == label) {
            n += 1;
            label = format!("{} {}", name, n);
        }
        let mut p = MouseProfile::new(&label, defaults);
        p.connections.push(key);
        self.mice.push(p);
        self.mice.len() - 1
    }

    pub fn resolve(
        &mut self,
        d: &DetectedDevice,
        devices: &[DetectedDevice],
        defaults: &AppSettings,
    ) -> usize {
        if let Some((i, j)) = self.routes().find(d, devices) {
            let old = &mut self.mice[i].connections[j];
            if d.serial.is_some() || !old.contains('#') {
                *old = signature(d);
            }
            return i;
        }
        self.add(&d.product_name, signature(d), defaults)
    }

    // Move the live receiver to a saved mouse, or split it into its own profile.
    pub fn move_connection(
        &mut self,
        d: &DetectedDevice,
        target: Option<usize>,
        defaults: &AppSettings,
    ) {
        let Some(j) = self
            .current()
            .connections
            .iter()
            .position(|k| k.split('@').next() == Some(&d.key))
        else {
            return;
        };
        let src = self.active;
        if target == Some(src) || target.is_some_and(|i| i >= self.mice.len()) {
            return;
        }
        if target.is_none() && self.current().connections.len() < 2 {
            return;
        }
        let key = self.current_mut().connections.remove(j);
        let mut dest = if let Some(i) = target {
            self.mice[i].connections.push(key);
            i
        } else {
            self.add(&d.product_name, key, defaults)
        };
        if self.mice[src].connections.is_empty() {
            let old = self.mice.remove(src);
            if src < dest {
                dest -= 1;
            }
            let p = &mut self.mice[dest];
            p.history.points.extend(old.history.points);
            p.history.points.sort_by_key(|x| x.epoch);
            p.history.points.dedup();
            p.history.trim(crate::hid_mouse::now_epoch_secs());
            p.last_full = p.last_full.max(old.last_full);
            if old.last.map(|x| x.epoch) > p.last.map(|x| x.epoch) {
                p.last = old.last;
                p.mv = old.mv;
                p.hz = old.hz;
                p.dpi = old.dpi;
            }
        } else {
            self.current_mut().pause();
        }
        self.active = dest;
        self.current_mut().pause();
        if self.preferred.is_some() {
            self.preferred = Some(dest);
        }
    }

    pub fn load(dir: &Path, defaults: &AppSettings, now: u64) -> Self {
        let mut store = Self::default();
        if let Ok(data) = fs::read_to_string(dir.join("profiles.cfg")) {
            store.decode(&data, defaults, now);
        } else {
            // Optional local pairings for receivers without a shared serial number.
            if let Ok(data) = fs::read_to_string(dir.join("pairings.cfg")) {
                store.decode(&data, defaults, now);
            }
            store.migrate(dir, defaults, now);
        }
        if store.mice.is_empty() {
            store
                .mice
                .push(MouseProfile::new("Wireless Mouse", defaults));
        }
        store.preferred = store.preferred.filter(|&i| i < store.mice.len());
        store.active = store
            .preferred
            .unwrap_or(store.active.min(store.mice.len() - 1));
        store
    }

    fn decode(&mut self, data: &str, defaults: &AppSettings, now: u64) {
        for line in data.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            match key {
                "Active" => self.active = value.parse().unwrap_or(0),
                "Preferred" => self.preferred = value.parse().ok(),
                "Mouse" => self.mice.push(MouseProfile::new(value, defaults)),
                _ => {
                    let Some(p) = self.mice.last_mut() else {
                        continue;
                    };
                    match key {
                        "Connection" => p.connections.push(value.to_string()),
                        "Alerts" => p.alerts = value.parse().unwrap_or(p.alerts),
                        "Threshold" => {
                            p.threshold = value
                                .parse()
                                .ok()
                                .filter(|v| matches!(v, 15 | 20 | 25 | 30))
                                .unwrap_or(p.threshold)
                        }
                        "Dpi" => p.dpi = value.parse().unwrap_or(0),
                        "Hz" => p.hz = value.parse().unwrap_or(0),
                        "Mv" => p.mv = value.parse().unwrap_or(0),
                        "Full" => p.last_full = value.parse().unwrap_or(0),
                        "Notified" => p.notified_full_100 = value == "true",
                        "Low" => p.warned_low = value == "true",
                        "Critical" => p.warned_crit_10 = value == "true",
                        "Rate" => {
                            if let Some((hz, rate)) = value.split_once(',') {
                                if let (Ok(hz), Ok(rate)) = (hz.parse(), rate.parse::<f32>()) {
                                    if (0.1..=25.0).contains(&rate) {
                                        p.rates.insert(hz, rate);
                                    }
                                }
                            }
                        }
                        "Last" => p.last = HistoryPoint::parse_cached(value, now),
                        "Point" => {
                            if let Some(point) = HistoryPoint::parse(value, now) {
                                p.history.points.push(point);
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        for p in &mut self.mice {
            p.history.trim(now);
        }
    }

    fn encode(&self) -> String {
        let mut data = format!("Active={}\n", self.active);
        if let Some(i) = self.preferred {
            let _ = writeln!(data, "Preferred={i}");
        }
        for p in &self.mice {
            if p.connections.is_empty() {
                continue;
            }
            let _ = writeln!(data, "Mouse={}", p.name.replace(['\r', '\n'], " "));
            for c in &p.connections {
                let _ = writeln!(data, "Connection={c}");
            }
            let _=writeln!(data,"Alerts={}\nThreshold={}\nDpi={}\nHz={}\nMv={}\nFull={}\nNotified={}\nLow={}\nCritical={}",
                p.alerts,p.threshold,p.dpi,p.hz,p.mv,p.last_full,p.notified_full_100,p.warned_low,p.warned_crit_10);
            for (hz, rate) in &p.rates {
                let _ = writeln!(data, "Rate={hz},{rate}");
            }
            if let Some(v) = p.last {
                let _ = writeln!(data, "Last={},{},{}", v.epoch, v.pct, v.charging as u8);
            }
            for v in &p.history.points {
                let _ = writeln!(data, "Point={},{},{}", v.epoch, v.pct, v.charging as u8);
            }
        }
        data
    }

    pub fn save(&self) {
        let dir = AppSettings::dir_path();
        let tmp = dir.join("profiles.tmp");
        let result = fs::create_dir_all(&dir)
            .and_then(|_| fs::write(&tmp, self.encode()))
            .and_then(|_| fs::rename(&tmp, dir.join("profiles.cfg")));
        if let Err(e) = result {
            log_line("PROFILE", &format!("Cannot save profiles: {e}"));
        }
    }

    fn migrate(&mut self, dir: &Path, defaults: &AppSettings, now: u64) {
        let old = fs::read_to_string(dir.join("settings.cfg")).unwrap_or_default();
        let setting = |key: &str| {
            old.lines()
                .filter_map(|line| line.split_once('='))
                .find(|(k, _)| *k == key)
                .map(|(_, v)| v)
                .unwrap_or("")
        };
        let csv = fs::read_to_string(dir.join("history.csv")).unwrap_or_default();
        let mut polls = BTreeMap::new();
        for file in ["app.prev.log", "app.log"] {
            let Ok(log) = fs::read_to_string(dir.join(file)) else {
                continue;
            };
            for line in log.lines() {
                if let Some((key, poll)) = parse_poll(line) {
                    let slot = polls.entry(key).or_insert(Some(poll.clone()));
                    if slot.as_ref() != Some(&poll) {
                        *slot = None;
                    }
                }
            }
        }
        for point in csv
            .lines()
            .filter_map(|line| HistoryPoint::parse(line, now))
        {
            let Some(stamp) = crate::logger::local_timestamp(point.epoch) else {
                continue;
            };
            let Some(Some(poll)) = polls.get(&(stamp, point.pct, point.charging)) else {
                continue;
            };
            let i = self.legacy_index(&poll.id, &poll.name, defaults);
            let p = &mut self.mice[i];
            p.history.points.push(HistoryPoint {
                pct: poll.raw,
                ..point
            });
            if poll.raw == 100 && p.last.is_none_or(|v| v.pct != 100) {
                p.last_full = point.epoch;
            }
            p.last = Some(HistoryPoint {
                pct: poll.raw,
                ..point
            });
            p.mv = poll.mv;
            p.hz = poll.hz;
            p.dpi = poll.dpi;
        }
        for p in &mut self.mice {
            p.history.trim(now);
        }
        let last = setting("LastDeviceKey");
        if !last.is_empty() {
            let i = self.legacy_index(last, setting("LastProductName"), defaults);
            self.active = i;
            let p = &mut self.mice[i];
            if p.last.is_none() && setting("LastCharging") == "false" {
                p.last = HistoryPoint::parse_cached(
                    &format!(
                        "{},{},0",
                        setting("LastUpdatedEpoch"),
                        setting("LastPercent")
                    ),
                    now,
                );
            }
            p.hz = setting("LastPollingHz").parse().unwrap_or(p.hz);
            p.dpi = setting("LastDpi").parse().unwrap_or(p.dpi);
            p.mv = setting("LastVoltageMv").parse().unwrap_or(p.mv);
        }
        self.preferred = self.mice.iter().position(|p| {
            p.connections
                .iter()
                .any(|c| c == setting("PreferredDeviceKey"))
        });
    }

    fn legacy_index(&mut self, id: &str, name: &str, defaults: &AppSettings) -> usize {
        self.mice
            .iter()
            .position(|p| p.connections.iter().any(|c| c == id))
            .unwrap_or_else(|| self.add(name, id.to_owned(), defaults))
    }
}

#[derive(Clone, PartialEq)]
struct Poll {
    id: String,
    name: String,
    raw: i32,
    mv: i32,
    hz: u32,
    dpi: u32,
}

fn parse_poll(line: &str) -> Option<((String, i32, bool), Poll)> {
    let (time, entry) = line.strip_prefix('[')?.split_once("] [POLL] ")?;
    let (name, entry) = entry.rsplit_once(" (")?;
    let (id, entry) = entry.split_once(") raw=")?;
    let mut cols = entry.split_whitespace();
    let raw = cols.next()?.strip_suffix('%')?.parse().ok()?;
    if !(0..=100).contains(&raw) || id.len() != 9 {
        return None;
    }
    let disp = cols
        .next()?
        .strip_prefix("disp=")?
        .strip_suffix('%')?
        .parse()
        .ok()?;
    let mv = cols.next()?.strip_suffix("mV")?.parse().ok()?;
    let charging = cols.next()?.strip_prefix("chg=")?.parse().ok()?;
    let hz = cols.next()?.strip_suffix("Hz")?.parse().ok()?;
    let dpi = cols.next()?.strip_suffix("DPI")?.parse().ok()?;
    Some((
        (time.to_owned(), disp, charging),
        Poll {
            id: id.to_owned(),
            name: name.to_owned(),
            raw,
            mv,
            hz,
            dpi,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn device(key: &str) -> DetectedDevice {
        DetectedDevice {
            key: key.into(),
            product_name: "Mouse".into(),
            serial: None,
            path: vec![],
        }
    }
    fn sample(epoch: u64, pct: i32, charging: bool) -> BatteryReading {
        BatteryReading {
            updated_epoch: epoch,
            percent: pct,
            raw_percent: pct,
            charging,
            device_key: "test".into(),
            product_name: "Mouse".into(),
            dpi: 1600,
            polling_hz: 2000,
            voltage_mv: 4140,
            awake: true,
            dpi_stages: vec![800, 1600],
            dpi_stage_idx: 1,
        }
    }
    #[test]
    fn linked_receivers_and_wired_share_one_graph() {
        let cfg = AppSettings::default();
        let mut db = ProfileStore::default();
        db.decode("Mouse=First\nConnection=0001:0001\nConnection=0001:0002\nConnection=0001:0003\nMouse=Second\nConnection=0001:0004\n",&cfg,1000);
        for (i, (key, pct, chg)) in [
            ("0001:0001#a", 95, false),
            ("0001:0002#b", 95, false),
            ("0001:0003#c", 100, true),
            ("0001:0004#d", 75, true),
        ]
        .into_iter()
        .enumerate()
        {
            let d = device(key);
            let id = db.resolve(&d, std::slice::from_ref(&d), &cfg);
            assert_eq!(id, usize::from(i == 3));
            db.select(id);
            let mut r = sample(100 + i as u64, pct, chg);
            db.current_mut().observe(&mut r);
            assert_eq!(r.percent, pct);
        }
        assert_eq!(db.mice[0].last_full, 102);
        assert_eq!(db.current().last_full, 0);
        assert_eq!(db.current().history.points.len(), 1);
        assert_eq!(db.current().history.points[0].pct, 75);
        assert!(!db.current().cached().unwrap().awake);
    }

    #[test]
    fn duplicate_models_stay_distinct_and_serial_survives_port_change() {
        let cfg = AppSettings::default();
        let mut db = ProfileStore::default();
        let mut a = device("0001:0001#a");
        a.serial = Some("0001:0001@123abc".into());
        let mut b = device("0001:0001#b");
        b.serial = a.serial.clone();
        let both = [a.clone(), b.clone()];
        assert_eq!(db.resolve(&a, &both, &cfg), 0);
        let mut moved = a.clone();
        moved.key = "0001:0001#c".into();
        assert_eq!(db.resolve(&moved, std::slice::from_ref(&moved), &cfg), 0);
        assert_eq!(db.resolve(&a, std::slice::from_ref(&a), &cfg), 0);
        assert_eq!(db.resolve(&b, &both, &cfg), 1);
        assert_ne!(db.mice[0].name, db.mice[1].name);
        assert_eq!(db.routes().owner(&b, &both), Some(1));
        assert_eq!(db.routes().owner(&a, &both), Some(0));
    }

    #[test]
    fn filters_short_glitch_accepts_corrections_and_critical_levels() {
        let mut p = MouseProfile::new("A", &AppSettings::default());
        for (t, raw, chg, expected) in [
            (1, 75, false, 75),
            (2, 95, false, 75),
            (3, 75, false, 75),
            (4, 85, false, 75),
            (5, 85, false, 85),
            (6, 10, false, 10),
            (7, 55, true, 55),
            (8, 95, true, 55),
            (9, 95, true, 95),
            (10, 100, true, 100),
            (11, 100, true, 100),
            (12, 80, false, 80),
            (600, 95, false, 95),
        ] {
            let mut r = sample(t, raw, chg);
            p.observe(&mut r);
            assert_eq!(r.percent, expected, "sample {t}");
        }
        assert_eq!(p.last_full, 10);
    }

    #[test]
    fn roundtrip_alerts_history_rates_and_selection() {
        let cfg = AppSettings::default();
        let mut db = ProfileStore::default();
        db.add("First", "0001:0001#a".into(), &cfg);
        db.add("Second", "0001:0002#b".into(), &cfg);
        let p = db.current_mut();
        p.threshold = 30;
        p.alerts = false;
        for t in (0..=1800).step_by(180) {
            p.observe(&mut sample(t, if t < 1800 { 75 } else { 70 }, false));
        }
        assert_eq!(p.rates[&2000], 10.0);
        let mut fast = sample(1980, 65, false);
        fast.polling_hz = 8000;
        p.observe(&mut fast);
        assert!(!p.rates.contains_key(&8000));
        db.select(1);
        db.preferred = Some(1);
        let mut other = ProfileStore::default();
        other.decode(&db.encode(), &cfg, 2000);
        assert_eq!(db.routes(), other.routes());
        assert_eq!(other.current().threshold, 20);
        assert!(other.current().alerts);
        assert!(other.current().rates.is_empty());
        assert!(!other.mice[0].alerts);
        assert_eq!(other.mice[0].threshold, 30);
        assert_eq!(other.mice[0].rates[&2000], 10.0);
        assert_eq!(db.mice[0].history.points, other.mice[0].history.points);
        assert!(other.mice[0].history.last_24h(100000).is_empty());
    }

    #[test]
    fn manual_link_and_split() {
        let cfg = AppSettings::default();
        let mut db = ProfileStore::default();
        let a = device("0001:0001#a");
        let b = device("0001:0002#b");
        let both = [a.clone(), b.clone()];
        db.resolve(&a, &both, &cfg);
        db.resolve(&b, &both, &cfg);
        db.move_connection(&a, Some(1), &cfg);
        assert_eq!(db.mice.len(), 1);
        assert_eq!(db.routes().owner(&a, &both), Some(0));
        db.move_connection(&a, None, &cfg);
        assert_eq!(db.routes().owner(&a, &both), Some(1));
        assert_eq!(db.routes().owner(&b, &both), Some(0));
    }

    #[test]
    fn migration_uses_raw_and_skips_unmatched_points() {
        let dir = std::env::temp_dir().join(format!("mbt-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("history.csv"), "1000000,99,1\n1000060,70,0\n").unwrap();
        let stamp = crate::logger::local_timestamp(1000000).unwrap();
        fs::write(dir.join("app.log"),format!("[{stamp}] [POLL] Example (0001:0001) raw=75% disp=99% 4140mV chg=true 4000Hz 8000DPI\n")).unwrap();
        let db = ProfileStore::load(&dir, &AppSettings::default(), 1000200);
        assert_eq!(db.current().history.points.len(), 1);
        assert_eq!(db.current().cached().unwrap().percent, 75);
        fs::remove_file(dir.join("app.log")).unwrap();
        fs::remove_file(dir.join("history.csv")).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
