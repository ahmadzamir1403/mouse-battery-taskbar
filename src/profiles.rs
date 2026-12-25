//! Physical mouse profiles. Each connection represents one HID endpoint.
use crate::{
    charging::Charging,
    hid_mouse::{BatteryReading, DetectedDevice, DpiFormat},
    history::{push_recent, BatteryHistory, DrainSamples, DrainTracker, HistoryPoint},
    logger::log_line,
    settings::AppSettings,
};
use std::{collections::BTreeMap, fmt::Write, fs, path::Path};

#[derive(Default, Debug)]
pub struct MouseProfile {
    pub name: String,
    pub connections: Vec<String>,
    pub history: BatteryHistory,
    pub charge: Charging,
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
    pub rates: BTreeMap<u32, DrainSamples>,
    pending: Option<i32>,
    tracker: DrainTracker,
    estimated: bool,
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
            estimated: self.estimated,
            voltage_mv: self.mv,
            charging: false,
            polling_hz: self.hz,
            dpi: self.dpi,
            dpi_format: DpiFormat::Unknown,
            dpi_stages: vec![],
            dpi_stage_idx: 0,
            awake: false,
            updated_epoch: p.epoch,
        })
    }

    pub fn pause(&mut self) {
        self.pending = None;
        self.tracker.pause();
    }

    // Keep the firmware's scale. Require a second reading for reversals and large
    // discontinuities, but never delay a critical warning or carry over stale data.
    pub fn observe(&mut self, r: &mut BatteryReading) {
        let now = r.updated_epoch;
        let raw = r.raw_percent;
        let tracking = self.charge.settling() || self.charge.anchored();
        let mut pct = self.charge.observe(
            self.last,
            HistoryPoint {
                epoch: now,
                pct: raw,
                charging: r.charging,
            },
            r.voltage_mv,
            false,
        );
        let prior = self
            .last
            .filter(|p| now >= p.epoch && now - p.epoch <= 360 && p.charging == r.charging);
        if tracking || self.charge.anchored() {
            self.pause();
        } else if let Some(p) = prior {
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
            self.pending = None;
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
        if tracking
            || self.charge.settling()
            || r.charging
            || r.polling_hz == 0
            || self.pending.is_some()
        {
            self.tracker = DrainTracker::default();
        } else if let Some(prev) = self.last {
            self.tracker
                .observe(&mut self.rates, self.hz, prev, now, pct);
        }
        self.estimated = pct != raw;
        r.estimated = self.estimated;
        r.percent = pct;
        r.product_name = self.name.clone();
        self.last = Some(HistoryPoint {
            epoch: now,
            pct,
            charging: r.charging,
        });
        self.history.record(now, pct, r.charging);
    }

    // v2.2.0 stored USB percentages directly. Replay only this profile's
    // samples, including any in-progress session, once before the first poll.
    fn upgrade_charge_history(&mut self) {
        let mut prev = None;
        for point in &mut self.history.points {
            point.pct = self.charge.compensate(prev, *point, true);
            prev = Some(*point);
        }
        if let Some(last) = self.last.as_mut() {
            if let Some(v) = prev.filter(|p| p.epoch == last.epoch && p.charging == last.charging) {
                last.pct = v.pct;
            } else {
                last.pct = self.charge.compensate(prev, *last, true);
            }
        }
    }
}

// A bare VID:PID is a one-time migration hint. Bind it to a concrete endpoint
// only when there is a single candidate. Exact Windows paths take precedence.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Routes {
    pub preferred: Option<usize>,
    pub settling: Vec<(usize, u64)>,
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

    pub fn dpi_format(&self, d: &DetectedDevice, devices: &[DetectedDevice]) -> DpiFormat {
        // The 8K dongle identifies the receiver, not its paired sensor.
        // Only use the wired model of the profile that owns this endpoint.
        match model(&d.key) {
            "373B:120A" => DpiFormat::Paw3950Ultra,
            "373B:1016" => DpiFormat::Standard,
            id => {
                let connections = self
                    .owner(d, devices)
                    .and_then(|idx| self.connections.get(idx))
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                let paired = |pid| connections.iter().any(|key| model(key) == pid);
                match (paired("373B:120A"), paired("373B:1016")) {
                    (true, false) => DpiFormat::Paw3950Ultra,
                    (true, true) => DpiFormat::Unknown,
                    (false, false) if id == "373B:11D9" => DpiFormat::Unknown,
                    _ => DpiFormat::Standard,
                }
            }
        }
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
            settling: self
                .mice
                .iter()
                .enumerate()
                .filter_map(|(i, p)| p.charge.settle_deadline().map(|end| (i, end)))
                .collect(),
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
            let mut old = self.mice.remove(src);
            if src < dest {
                dest -= 1;
            }
            let p = &mut self.mice[dest];
            // A first-time cable can initially appear as a standalone device.
            // When explicitly linked, use the destination's recent wireless
            // reading to correct that session, without replaying old estimates.
            if let (Some(before), Some(after)) = (p.last, old.last) {
                if !before.charging
                    && after.charging
                    && !old.charge.anchored()
                    && after.epoch > before.epoch
                {
                    let mut prev = before;
                    old.charge.merge_rate(&p.charge);
                    for point in old
                        .history
                        .points
                        .iter_mut()
                        .filter(|v| v.epoch > before.epoch)
                    {
                        point.pct = old.charge.compensate(Some(prev), *point, false);
                        prev = *point;
                    }
                    let pct = if after.epoch == prev.epoch {
                        prev.pct
                    } else {
                        old.charge.compensate(Some(prev), after, false)
                    };
                    old.last = Some(HistoryPoint { pct, ..after });
                }
            }
            p.history.points.extend(old.history.points);
            p.history.points.sort_by_key(|x| x.epoch);
            p.history.points.dedup();
            p.history.trim(crate::hid_mouse::now_epoch_secs());
            p.last_full = p.last_full.max(old.last_full);
            if old.last.map(|x| x.epoch) > p.last.map(|x| x.epoch) {
                p.last = old.last;
                p.estimated = old.estimated;
                p.tracker = DrainTracker::default();
                old.charge.merge_rate(&p.charge);
                p.charge = old.charge;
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
        let mut seed = true;
        let mut legacy_dpi = true;
        if let Ok(data) = fs::read_to_string(dir.join("profiles.cfg")) {
            seed = !data.lines().any(|line| line == "Forecast=3");
            legacy_dpi = !data.lines().any(|line| line == "DpiEncoding=2");
            store.decode(&data, defaults, now);
            if !data.lines().any(|line| line.starts_with("Charge=")) {
                for p in &mut store.mice {
                    p.upgrade_charge_history();
                }
            }
        } else {
            // Optional local pairings for receivers without a shared serial number.
            if let Ok(data) = fs::read_to_string(dir.join("pairings.cfg")) {
                store.decode(&data, defaults, now);
            }
            store.migrate(dir, defaults, now);
            for p in &mut store.mice {
                p.upgrade_charge_history();
            }
        }
        if seed && !store.mice.is_empty() {
            store.seed_forecasts(dir, now);
        }
        if legacy_dpi {
            // The old cache lost the range bits. Wait for a fresh read instead
            // of dividing all values by five (wrong for high-DPI presets).
            for p in &mut store.mice {
                if p.connections
                    .iter()
                    .any(|c| matches!(model(c), "373B:120A" | "373B:11D9"))
                {
                    p.dpi = 0;
                }
            }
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

    // Reconstruct independent observations from the local poll logs once.
    // Only import the learned samples, never change graph points or live state.
    fn seed_forecasts(&mut self, dir: &Path, now: u64) {
        let mut training: Vec<_> = self.mice.iter().map(|_| MouseProfile::default()).collect();
        for file in ["app.prev.log", "app.log"] {
            let Ok(log) = fs::read_to_string(dir.join(file)) else {
                continue;
            };
            for line in log.lines() {
                let Some(((time, _, charging), poll)) = parse_poll(line) else {
                    continue;
                };
                let Some(epoch) = crate::logger::log_epoch(&time) else {
                    continue;
                };
                if epoch > now || now - epoch > 30 * 86400 {
                    continue;
                }
                let mut matches = self.mice.iter().enumerate().filter(|(_, p)| {
                    p.connections.iter().any(|key| {
                        if poll.id.contains('#') {
                            key.split('@').next() == Some(poll.id.as_str())
                        } else {
                            model(key) == poll.id
                        }
                    })
                });
                let Some((i, _)) = matches.next() else {
                    continue;
                };
                if matches.next().is_some() {
                    continue;
                }
                let p = &mut training[i];
                if p.last.is_some_and(|last| last.epoch >= epoch) {
                    continue;
                }
                p.observe(&mut BatteryReading {
                    device_key: poll.id,
                    product_name: poll.name,
                    percent: poll.raw,
                    raw_percent: poll.raw,
                    estimated: false,
                    charging,
                    voltage_mv: poll.mv,
                    polling_hz: poll.hz,
                    dpi: poll.dpi,
                    dpi_format: DpiFormat::Unknown,
                    dpi_stages: vec![],
                    dpi_stage_idx: 0,
                    awake: true,
                    updated_epoch: epoch,
                });
            }
        }
        for (p, trained) in self.mice.iter_mut().zip(training) {
            p.charge.seed(&trained.charge);
            for (hz, data) in trained.rates {
                if data.global.len() >= 3 || !p.rates.contains_key(&hz) {
                    p.rates.insert(hz, data);
                }
            }
        }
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
                        "Charge" => p.charge = Charging::decode(value, now),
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
                        "Estimated" => p.estimated = value == "true",
                        "Tracking" => p.tracker = DrainTracker::decode(value).unwrap_or_default(),
                        "EtaError" | "PctError" => {
                            let errors = if key == "EtaError" {
                                &mut p.charge.eta_errors
                            } else {
                                &mut p.charge.pct_errors
                            };
                            for item in value.split(',') {
                                if let Some((base, error)) = item.split_once(':') {
                                    if let (Ok(b), Ok(e)) =
                                        (base.parse::<i32>(), error.parse::<f64>())
                                    {
                                        if (0..=100).contains(&b) && (0.0..=100.0).contains(&e) {
                                            push_recent(errors, (b, e), 20);
                                        }
                                    }
                                }
                            }
                        }
                        "DrainBand" | "DrainError" => {
                            let mut cols = value.split(',');
                            let Some(hz) = cols.next().and_then(|v| v.parse::<u32>().ok()) else {
                                continue;
                            };
                            let d = p.rates.entry(hz).or_default();
                            let (vec, limit, range) = if key == "DrainError" {
                                (&mut d.errors, 20, 0.0..=100.0)
                            } else {
                                let Some(i) = cols
                                    .next()
                                    .and_then(|v| v.parse::<usize>().ok())
                                    .filter(|&i| i < 10)
                                else {
                                    continue;
                                };
                                (&mut d.bands[i], 8, 2.0..=600.0)
                            };
                            for v in cols
                                .filter_map(|v| v.parse::<f64>().ok())
                                .filter(|v| range.contains(v))
                            {
                                push_recent(vec, v, limit);
                            }
                        }
                        "Drain" => {
                            if let Some((hz, values)) = value.split_once(',') {
                                if let Ok(hz) = hz.parse::<u32>() {
                                    for rate in values.split(',').filter_map(|v| v.parse().ok()) {
                                        p.rates.entry(hz).or_default().add(rate);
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
        let mut data = format!("Forecast=3\nDpiEncoding=2\nActive={}\n", self.active);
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
            let _ = writeln!(data, "Charge={}", p.charge.encode());
            let _ = writeln!(data, "Estimated={}", p.estimated);
            if let Some(state) = p.tracker.encode() {
                let _ = writeln!(data, "Tracking={state}");
            }
            for (key, errors) in [
                ("EtaError", &p.charge.eta_errors),
                ("PctError", &p.charge.pct_errors),
            ] {
                if !errors.is_empty() {
                    let _ = writeln!(
                        data,
                        "{key}={}",
                        errors
                            .iter()
                            .map(|(b, e)| format!("{b}:{e}"))
                            .collect::<Vec<_>>()
                            .join(",")
                    );
                }
            }
            for (hz, samples) in &p.rates {
                let _ = write!(data, "Drain={hz}");
                for mpp in &samples.global {
                    let _ = write!(data, ",{}", 60.0 / mpp);
                }
                data.push('\n');
                for (i, values) in samples.bands.iter().enumerate() {
                    if values.is_empty() {
                        continue;
                    }
                    let _ = write!(data, "DrainBand={hz},{i}");
                    for v in values {
                        let _ = write!(data, ",{v}");
                    }
                    data.push('\n');
                }
                if !samples.errors.is_empty() {
                    let _ = write!(data, "DrainError={hz}");
                    for v in &samples.errors {
                        let _ = write!(data, ",{v}");
                    }
                    data.push('\n');
                }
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
    if !(0..=100).contains(&raw) || model(id).len() != 9 {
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
            estimated: false,
            charging,
            device_key: "test".into(),
            product_name: "Mouse".into(),
            dpi: 1600,
            dpi_format: DpiFormat::Standard,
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
        for (t, key, pct, chg, expected) in [
            (100, "0001:0001#a", 95, false, 95),
            (101, "0001:0002#b", 95, false, 95),
            (102, "0001:0003#c", 100, true, 95),
            (162, "0001:0003#c", 100, true, 100),
            (163, "0001:0004#d", 75, true, 75),
        ] {
            let d = device(key);
            let id = db.resolve(&d, std::slice::from_ref(&d), &cfg);
            assert_eq!(id, usize::from(t == 163));
            db.select(id);
            let mut r = sample(t, pct, chg);
            db.current_mut().observe(&mut r);
            assert_eq!(r.percent, expected);
        }
        assert_eq!(db.mice[0].last_full, 162);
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
            (7, 55, true, 10),
            (8, 95, true, 10),
            (9, 95, true, 10),
            (10, 100, true, 10),
            (11, 100, true, 10),
            (12, 80, false, 10),
            (600, 95, false, 95),
        ] {
            let mut r = sample(t, raw, chg);
            p.observe(&mut r);
            assert_eq!(r.percent, expected, "sample {t}");
        }
        assert_eq!(p.last_full, 0);
    }

    #[test]
    fn usb_ramp_survives_restart_and_profile_switch() {
        let cfg = AppSettings::default();
        let mut db = ProfileStore::default();
        db.add("Mouse A", "0001:0001#a".into(), &cfg);
        db.add("Mouse B", "0001:0001#b".into(), &cfg);
        for (time, raw, mv, expected) in [
            (100, 75, 4163, 75),
            (132, 85, 4222, 75),
            (138, 90, 4253, 75),
            (169, 95, 4263, 75),
            (199, 95, 4285, 76),
            (230, 95, 4285, 77),
        ] {
            let mut r = sample(time, raw, time > 100);
            r.voltage_mv = mv;
            db.current_mut().observe(&mut r);
            assert_eq!((r.raw_percent, r.percent), (raw, expected));
            assert_eq!(db.current().history.points.last().unwrap().pct, expected);
            let mut restored = ProfileStore::default();
            restored.decode(&db.encode(), &cfg, time);
            db = restored;
            db.select(1);
            db.current_mut().observe(&mut sample(time, 30, false));
            db.select(0);
        }
        assert_eq!(db.current().cached().unwrap().percent, 77);
        assert_eq!(db.mice[1].last.unwrap().pct, 30);
    }

    #[test]
    fn learns_from_settled_unplug_and_does_not_share_rates() {
        let cfg = AppSettings::default();
        let mut p = MouseProfile::new("Fast", &cfg);
        for (time, raw, charging, expected) in [
            (1, 50, false, 50),
            (10, 80, true, 50),
            (310, 95, true, 56),
            (609, 95, true, 62),
            (610, 90, false, 62),
            (730, 75, false, 62),
            (767, 70, false, 62),
            (797, 70, false, 62),
            (827, 70, false, 64),
            (857, 70, false, 66),
            (887, 70, false, 68),
            (917, 70, false, 70),
            (920, 95, true, 70),
            (980, 95, true, 71),
        ] {
            let mut r = sample(time, raw, charging);
            r.voltage_mv = 0;
            p.observe(&mut r);
            assert_eq!(r.percent, expected, "time {time}");
        }
        assert!(p.charge.encode().contains(";50,70,600,0"));
        assert_eq!(p.charge.seconds_left(980), None);
        assert_eq!(MouseProfile::new("Other", &cfg).charge.encode(), "0");
        assert_eq!(
            Charging::decode(&p.charge.encode(), 981).encode(),
            p.charge.encode()
        );
    }

    #[test]
    fn stale_baseline_and_firmware_plateau() {
        let mut p = MouseProfile::new("Mouse", &AppSettings::default());
        p.observe(&mut sample(1, 10, false));
        p.observe(&mut sample(5000, 70, true));
        assert_eq!(p.last.unwrap().pct, 70);
        assert!(!p.charge.anchored());
        p.observe(&mut sample(5020, 60, false));
        for i in 0..12 {
            let mut r = sample(5100 + i * 300, 65, true);
            p.observe(&mut r);
            assert!(r.percent <= 65);
        }
        assert_eq!(p.last.unwrap().pct, 65);
        assert_eq!(p.last_full, 0);
    }

    #[test]
    fn upgrade_mid_charge_repairs_graph_once() {
        let mut db = ProfileStore::default();
        let cfg = AppSettings::default();
        db.decode("Mouse=Mouse\nConnection=0001:0001\nLast=710,95,1\nPoint=100,75,0\nPoint=670,85,1\nPoint=676,90,1\nPoint=707,95,1\n",&cfg,710);
        db.current_mut().upgrade_charge_history();
        assert!(db.current().history.points.iter().all(|p| p.pct == 75));
        assert_eq!(db.current().last.unwrap().pct, 75);
        db.current_mut().observe(&mut sample(720, 95, true));
        assert_eq!(db.current().last.unwrap().pct, 76);
    }

    #[test]
    fn confirm_full_only_once_and_ignore_transient_full() {
        let mut p = MouseProfile::new("Mouse", &AppSettings::default());
        for (t, raw, expected) in [
            (1, 80, 80),
            (5, 100, 80),
            (35, 95, 80),
            (335, 95, 84),
            (635, 100, 88),
            (666, 100, 100),
            (697, 100, 100),
        ] {
            let mut r = sample(t, raw, t > 1);
            p.observe(&mut r);
            assert_eq!(r.percent, expected);
        }
        assert_eq!(p.last_full, 666);
        assert_eq!(p.charge.encode(), "0;80,100,630,1");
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
        for t in (0..=7200).step_by(180) {
            p.observe(&mut sample(t, 95 - 5 * (t / 1800) as i32, false));
            if t == 5400 {
                assert_eq!(p.rates[&2000].rate(), None);
            }
        }
        assert_eq!(p.rates[&2000].rate(), Some(10.0));
        let mut fast = sample(7380, 70, false);
        fast.polling_hz = 8000;
        p.observe(&mut fast);
        assert!(!p.rates.contains_key(&8000));
        db.select(1);
        db.preferred = Some(1);
        let mut other = ProfileStore::default();
        other.decode(&db.encode(), &cfg, 7500);
        assert_eq!(db.routes(), other.routes());
        assert_eq!(other.current().threshold, 20);
        assert!(other.current().alerts);
        assert!(other.current().rates.is_empty());
        assert!(!other.mice[0].alerts);
        assert_eq!(other.mice[0].threshold, 30);
        assert_eq!(other.mice[0].rates[&2000].rate(), Some(10.0));
        assert_eq!(db.mice[0].history.points, other.mice[0].history.points);
        assert!(other.mice[0].history.last_24h(100000).is_empty());
    }

    #[test]
    fn first_cable_link_reuses_recent_wireless_baseline() {
        let cfg = AppSettings::default();
        let mut db = ProfileStore::default();
        let wireless = device("0001:0001#a");
        let wired = device("0001:0002#b");
        let devices = [wireless.clone(), wired.clone()];
        let now = crate::hid_mouse::now_epoch_secs();
        db.resolve(&wireless, &devices, &cfg);
        db.current_mut().observe(&mut sample(now - 40, 75, false));
        db.resolve(&wired, &devices, &cfg);
        db.select(1);
        db.current_mut().observe(&mut sample(now, 95, true));
        db.move_connection(&wired, Some(0), &cfg);
        assert!(db.current().charge.anchored());
        assert_eq!(db.current().cached().unwrap().percent, 75);
        assert_eq!(db.current().history.points.last().unwrap().pct, 75);
    }

    #[test]
    fn dpi_format_follows_the_linked_mouse_even_when_inactive() {
        let cfg = AppSettings::default();
        let mut db = ProfileStore::default();
        db.decode(
            "Mouse=X1\nConnection=373B:1016\nConnection=373B:101B\nMouse=Air\nConnection=373B:120A\nConnection=373B:11D9#paired\n",
            &cfg, 1000,
        );
        let devices = [
            device("373B:101B#x1"),
            device("373B:120A#usb"),
            device("373B:11D9#paired"),
            device("373B:11D9#other"),
        ];
        let routes = db.routes();
        assert_eq!(
            routes.dpi_format(&devices[0], &devices),
            DpiFormat::Standard
        );
        assert_eq!(
            routes.dpi_format(&devices[1], &devices),
            DpiFormat::Paw3950Ultra
        );
        assert_eq!(
            routes.dpi_format(&devices[2], &devices),
            DpiFormat::Paw3950Ultra
        );
        assert_eq!(routes.dpi_format(&devices[3], &devices), DpiFormat::Unknown);
    }

    #[test]
    fn stale_air_dpi_is_invalidated_once_without_changing_x1() {
        let dir = std::env::temp_dir().join(format!("mbt-dpi-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("profiles.cfg");
        fs::write(&file, "Forecast=3\nMouse=X1\nConnection=373B:1016\nDpi=1600\nMouse=Air\nConnection=373B:120A\nDpi=16000\n").unwrap();
        let cfg = AppSettings::default();
        let mut db = ProfileStore::load(&dir, &cfg, 1000);
        assert_eq!(db.mice[0].dpi, 1600);
        assert_eq!(db.mice[1].dpi, 0);
        db.mice[1].dpi = 3200;
        fs::write(&file, db.encode()).unwrap();
        let restored = ProfileStore::load(&dir, &cfg, 1001);
        assert_eq!(restored.mice[1].dpi, 3200);
        fs::remove_file(file).unwrap();
        fs::remove_dir(dir).unwrap();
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
    fn upgrade_seeds_only_matching_runs_and_never_duplicates_them() {
        let dir = std::env::temp_dir().join(format!("mbt-forecast-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let config="Mouse=One\nConnection=0001:0001#abc\nCharge=22\nMouse=Two\nConnection=0001:0002#def\nCharge=30\n";
        fs::write(dir.join("profiles.cfg"), config).unwrap();
        let mut log = String::new();
        for t in [1700000000, 1700002000, 1700004000] {
            for (dt, raw, charging) in [
                (0, 70, false),
                (30, 75, true),
                (330, 90, true),
                (630, 95, true),
                (930, 100, true),
                (961, 100, true),
            ] {
                let stamp = crate::logger::local_timestamp(t + dt).unwrap();
                let _=writeln!(log,"[{stamp}] [POLL] Test (0001:0001#abc) raw={raw}% disp={raw}% 4000mV chg={charging} 2000Hz 1600DPI");
            }
        }
        fs::write(dir.join("app.log"), log).unwrap();
        let defaults = AppSettings::default();
        let db = ProfileStore::load(&dir, &defaults, 1700005000);
        let trained = db.mice[0].charge.encode();
        assert_eq!(trained.matches(";70,100,900,1").count(), 3);
        assert_eq!(db.mice[1].charge.encode(), "0");
        assert!(db.mice[0].history.points.is_empty());
        fs::write(dir.join("profiles.cfg"), db.encode()).unwrap();
        let restored = ProfileStore::load(&dir, &defaults, 1700005000);
        assert_eq!(restored.mice[0].charge.encode(), trained);
        fs::remove_file(dir.join("app.log")).unwrap();
        fs::remove_file(dir.join("profiles.cfg")).unwrap();
        fs::remove_dir(dir).unwrap();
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

    #[test]
    fn plateau_requires_voltage_and_similar_good_predictions() {
        for (n, err, b, mv, expected) in [
            (4, 1., 85, 4421, 85),
            (5, 4., 85, 4421, 85),
            (5, 1., 45, 4421, 85),
            (5, 3., 85, 4333, 85),
            (5, 3., 85, 4421, 91),
        ] {
            let mut db = ProfileStore::default();
            let cfg = AppSettings::default();
            db.add("Example", "0001:0001#test".into(), &cfg);
            let p = db.current_mut();
            p.charge = Charging::decode("0;85,100,700,1;85,100,700,1;85,100,700,1", 0);
            p.charge.pct_errors = vec![(b, err); n];
            p.observe(&mut sample(1, 85, false));
            let mut usb = sample(2, 85, true);
            usb.voltage_mv = 4313;
            p.observe(&mut usb);
            let mut restored = ProfileStore::default();
            restored.decode(&db.encode(), &cfg, 100);
            let p = restored.current_mut();
            usb.updated_epoch = 162;
            usb.voltage_mv = mv;
            p.observe(&mut usb);
            assert_eq!((usb.percent, usb.estimated), (expected, expected != 85));
            assert_eq!(p.history.points.last().unwrap().pct, expected);
            for t in [462, 762, 1062] {
                usb.updated_epoch = t;
                p.observe(&mut usb);
                assert!(usb.percent < 100);
            }
        }
    }

    #[test]
    fn background_settling_preserves_foreground() {
        let cfg = AppSettings::default();
        let mut db = ProfileStore::default();
        db.add("A", "0001:0001#test".into(), &cfg);
        db.add("B", "0001:0002#test".into(), &cfg);
        for (time, pct, chg) in [
            (1, 85, false),
            (2, 85, true),
            (302, 85, true),
            (303, 100, false),
        ] {
            db.mice[0].observe(&mut sample(time, pct, chg));
        }
        db.select(1);
        db.current_mut().observe(&mut sample(310, 45, false));
        assert_eq!(db.routes().settling, vec![(0, 903)]);
        for time in (423..=723).step_by(30) {
            db.mice[0].observe(&mut sample(time, 100, false));
        }
        assert!(db.routes().settling.is_empty());
        assert_eq!(db.mice[0].last.unwrap().pct, 100);
        assert_eq!(db.active, 1);
        assert_eq!(db.current().last.unwrap().pct, 45);
    }

    #[test]
    fn active_time_survives_sleep_and_restart() {
        let cfg = AppSettings::default();
        let mut db = ProfileStore::default();
        db.add("A", "0001:0001#test".into(), &cfg);
        for (t, pct) in [(1, 100), (5, 100), (10, 95), (310, 95), (610, 95)] {
            db.current_mut().observe(&mut sample(t, pct, false));
        }
        let mut copy = ProfileStore::default();
        copy.decode(&db.encode(), &cfg, 700);
        let p = copy.current_mut();
        for (t, pct) in [(2000, 95), (2300, 90), (2600, 90), (3000, 85), (3300, 80)] {
            p.observe(&mut sample(t, pct, false));
        }
        assert_eq!(p.rates[&2000].bands[9], vec![3.0]);
        assert_eq!(p.rates[&2000].global.len(), 1);
    }

    #[test]
    fn migrate_v2_without_changing_history_or_retraining() {
        let dir = std::env::temp_dir().join(format!("mbt-v3-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let cfg = AppSettings::default();
        let path = dir.join("profiles.cfg");
        fs::write(&path,"Forecast=2\nMouse=Test\nConnection=0001:0001\nLast=900,85,0\nPoint=900,85,0\nThreshold=25\nCharge=0;35,100,2066,0;50,100,1893,1\nDrain=2000,10,10,10\n").unwrap();
        let mut db = ProfileStore::load(&dir, &cfg, 1000);
        let p = db.current_mut();
        assert_eq!(p.charge.encode(), "0;50,100,1893,1");
        assert_eq!(p.threshold, 25);
        assert_eq!(p.history.points, vec![p.last.unwrap()]);
        assert_eq!(p.rates[&2000].rate(), Some(10.0));
        p.rates.get_mut(&2000).unwrap().errors.push(0.08);
        p.charge.eta_errors.push((50, 0.04));
        fs::write(&path, db.encode()).unwrap();
        assert_eq!(db.encode(), ProfileStore::load(&dir, &cfg, 1000).encode());
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
