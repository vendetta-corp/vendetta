//! A list of the media index, oldest first, whose rows are found by name without reading the others:
//! one page of a chat asks for hundreds of replies' files, among many thousands.
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::{BTreeMap, HashMap};

/// What a row is found by.
pub(super) trait Named {
    fn name(&self) -> &str;
}

/// Written as the plain list of its rows.
pub(super) struct Rows<T> {
    rows: BTreeMap<u64, T>,
    /// The places of each name's rows, oldest first.
    places: HashMap<String, Vec<u64>>,
}

impl<T> Default for Rows<T> {
    fn default() -> Self {
        Self {
            rows: BTreeMap::new(),
            places: HashMap::new(),
        }
    }
}

impl<T: Named> Rows<T> {
    pub(super) fn push(&mut self, row: T) {
        let place = self.rows.last_key_value().map_or(0, |(last, _)| last + 1);
        let places = self.places.entry(row.name().to_owned()).or_default();
        places.push(place);
        self.rows.insert(place, row);
    }

    pub(super) fn iter(&self) -> impl DoubleEndedIterator<Item = &T> {
        self.rows.values()
    }

    pub(super) fn named(&self, name: &str) -> impl DoubleEndedIterator<Item = &T> {
        let places = self.places.get(name).into_iter().flatten();
        places.map(|place| &self.rows[place])
    }

    /// The newest row of that name that `is` it.
    pub(super) fn newest_mut(&mut self, name: &str, is: impl Fn(&T) -> bool) -> Option<&mut T> {
        let places = self.places.get(name)?.iter().rev();
        let place = places.into_iter().find(|place| is(&self.rows[*place]))?;
        self.rows.get_mut(place)
    }

    pub(super) fn remove(&mut self, name: &str) {
        for place in self.places.remove(name).unwrap_or_default() {
            self.rows.remove(&place);
        }
    }

    /// Of the rows `such`, leaves the newest `most`.
    pub(super) fn keep_newest(&mut self, most: usize, such: impl Fn(&T) -> bool) {
        if self.rows.len() <= most {
            return;
        }
        let found = self.rows.iter().rev().filter(|(_, row)| such(row));
        let old: Vec<u64> = found.skip(most).map(|(place, _)| *place).collect();
        for place in old {
            let Some(row) = self.rows.remove(&place) else {
                continue;
            };
            if let Some(places) = self.places.get_mut(row.name()) {
                places.retain(|known| *known != place);
                if places.is_empty() {
                    self.places.remove(row.name());
                }
            }
        }
    }
}

impl<T: Serialize> Serialize for Rows<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.rows.values())
    }
}

impl<'de, T: Named + Deserialize<'de>> Deserialize<'de> for Rows<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut rows = Self::default();
        for row in Vec::deserialize(deserializer)? {
            rows.push(row);
        }
        Ok(rows)
    }
}
