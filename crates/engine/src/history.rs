//! Fixed-capacity history for chart series.
//!
//! [`Ring`] is a small ring buffer with no allocation churn after creation.
//! [`SnapshotHistory`] keeps one ring per device and knows how to extract the
//! temperature, fan RPM, and battery series the UI charts.

use std::collections::{BTreeMap, VecDeque};

/// Default samples kept per device. At one sample per second this is the last
/// ten minutes.
pub const DEFAULT_CAPACITY: usize = 600;

/// A fixed-capacity ring buffer. Pushing into a full ring drops the oldest
/// item. A ring with capacity zero stores nothing and never panics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ring<T> {
    capacity: usize,
    items: VecDeque<T>,
}

impl<T> Ring<T> {
    /// Create a ring holding at most `capacity` items.
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            items: VecDeque::with_capacity(capacity),
        }
    }

    /// The configured capacity.
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Number of stored items.
    #[must_use]
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Whether the ring is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Drop every stored item, keeping the capacity.
    pub fn clear(&mut self) {
        self.items.clear();
    }

    /// Append an item, dropping the oldest when full.
    pub fn push(&mut self, item: T) {
        if self.capacity == 0 {
            return;
        }
        if self.items.len() == self.capacity {
            self.items.pop_front();
        }
        self.items.push_back(item);
    }

    /// Oldest to newest.
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.items.iter()
    }

    /// The most recently pushed item.
    #[must_use]
    pub fn latest(&self) -> Option<&T> {
        self.items.back()
    }

    /// Project every stored item through `f`, oldest to newest.
    pub fn series<F>(&self, f: F) -> Vec<f64>
    where
        F: Fn(&T) -> f64,
    {
        self.items.iter().map(f).collect()
    }
}

/// One history sample for a device. Missing values are skipped in that
/// device's series rather than recorded as zero.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sample {
    /// Temperature in degrees Celsius.
    pub temp_c: Option<f64>,
    /// Fan speed in RPM.
    pub rpm: Option<f64>,
    /// Battery charge in percent.
    pub battery: Option<f64>,
}

impl Sample {
    /// An empty sample.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// A sample carrying only a temperature.
    #[must_use]
    pub fn temp(temp_c: f64) -> Self {
        Self {
            temp_c: Some(temp_c),
            ..Self::default()
        }
    }
}

/// Per-device sample history.
#[derive(Clone, Debug)]
pub struct SnapshotHistory {
    capacity: usize,
    devices: BTreeMap<String, Ring<Sample>>,
}

impl Default for SnapshotHistory {
    fn default() -> Self {
        Self::new(DEFAULT_CAPACITY)
    }
}

impl SnapshotHistory {
    /// Create a history keeping `capacity` samples per device.
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            devices: BTreeMap::new(),
        }
    }

    /// The per-device capacity.
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Append a sample for `device`, creating its ring on first use.
    pub fn push(&mut self, device: impl Into<String>, sample: Sample) {
        let capacity = self.capacity;
        self.devices
            .entry(device.into())
            .or_insert_with(|| Ring::new(capacity))
            .push(sample);
    }

    /// Number of stored samples for `device`.
    #[must_use]
    pub fn len(&self, device: &str) -> usize {
        self.devices.get(device).map_or(0, Ring::len)
    }

    /// Whether no device has any samples.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.devices.values().all(Ring::is_empty)
    }

    /// The newest sample for `device`.
    #[must_use]
    pub fn latest(&self, device: &str) -> Option<&Sample> {
        self.devices.get(device).and_then(Ring::latest)
    }

    /// Device keys with stored history, in sorted order.
    pub fn devices(&self) -> impl Iterator<Item = &str> {
        self.devices.keys().map(String::as_str)
    }

    /// Temperature series, oldest to newest, skipping missing values.
    #[must_use]
    pub fn temps(&self, device: &str) -> Vec<f64> {
        self.samples(device)
            .filter_map(|sample| sample.temp_c)
            .collect()
    }

    /// Fan RPM series, oldest to newest, skipping missing values.
    #[must_use]
    pub fn rpm(&self, device: &str) -> Vec<f64> {
        self.samples(device)
            .filter_map(|sample| sample.rpm)
            .collect()
    }

    /// Battery series, oldest to newest, skipping missing values.
    #[must_use]
    pub fn battery(&self, device: &str) -> Vec<f64> {
        self.samples(device)
            .filter_map(|sample| sample.battery)
            .collect()
    }

    fn samples<'a>(&'a self, device: &str) -> impl Iterator<Item = &'a Sample> {
        self.devices.get(device).into_iter().flat_map(Ring::iter)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrap_keeps_last_n_in_order() {
        let mut ring = Ring::new(3);
        for value in 1..=5 {
            ring.push(value);
        }
        assert_eq!(ring.len(), 3);
        assert_eq!(ring.iter().copied().collect::<Vec<_>>(), vec![3, 4, 5]);
        assert_eq!(ring.latest(), Some(&5));
        assert_eq!(ring.series(|value| f64::from(*value)), vec![3.0, 4.0, 5.0]);
    }

    #[test]
    fn zero_capacity_does_not_panic() {
        let mut ring: Ring<i32> = Ring::new(0);
        ring.push(1);
        assert_eq!(ring.len(), 0);
        assert!(ring.is_empty());
        assert_eq!(ring.latest(), None);
        assert!(ring.series(|value| f64::from(*value)).is_empty());
    }

    #[test]
    fn series_length_matches_stored_length() {
        let mut history = SnapshotHistory::default();
        for value in 1..=5 {
            history.push(
                "logitech-hidpp:MOCK-MS",
                Sample {
                    temp_c: Some(f64::from(value)),
                    rpm: Some(f64::from(value) * 100.0),
                    battery: Some(f64::from(value * 10)),
                },
            );
        }
        assert_eq!(history.len("logitech-hidpp:MOCK-MS"), 5);
        assert_eq!(history.temps("logitech-hidpp:MOCK-MS").len(), 5);
        assert_eq!(history.rpm("logitech-hidpp:MOCK-MS").len(), 5);
        assert_eq!(history.battery("logitech-hidpp:MOCK-MS").len(), 5);
        assert_eq!(
            history.battery("logitech-hidpp:MOCK-MS"),
            vec![10.0, 20.0, 30.0, 40.0, 50.0]
        );
    }

    #[test]
    fn history_trims_to_capacity_per_device() {
        let mut history = SnapshotHistory::new(2);
        for value in 1..=4 {
            history.push("blade", Sample::temp(f64::from(value)));
        }
        assert_eq!(history.temps("blade"), vec![3.0, 4.0]);
        assert_eq!(history.latest("blade"), Some(&Sample::temp(4.0)));
    }

    #[test]
    fn missing_values_are_skipped() {
        let mut history = SnapshotHistory::new(4);
        history.push("blade", Sample::temp(50.0));
        history.push("blade", Sample::default());
        assert_eq!(history.temps("blade"), vec![50.0]);
        assert!(history.rpm("blade").is_empty());
        assert_eq!(history.len("blade"), 2);
        assert!(!history.is_empty());
        assert_eq!(history.devices().collect::<Vec<_>>(), vec!["blade"]);
    }
}
