//! What each supervised plugin was started with: its `[plugins.NAME]` table as the
//! supervisor loaded it, whatever the config file says by now.

use std::sync::{Arc, Mutex, Weak};

/// A plugin's table, none without one. Known for as long as it is held.
pub type Started = Option<toml::Value>;

vendetta_instance::instance_local! {
    static TABLES: Mutex<Vec<(String, Weak<Started>)>> = Mutex::new(Vec::new());
}

/// Plugin `name` starts, and runs, with `table` while the answer is held.
pub fn with(name: &str, table: Started) -> Arc<Started> {
    let table = Arc::new(table);
    let mut tables = TABLES.lock().unwrap();
    tables.retain(|(_, table)| table.strong_count() > 0);
    tables.push((name.to_owned(), Arc::downgrade(&table)));
    table
}

/// Each table plugin `name` runs with now or starts with next: two while a changed one
/// restarts, none for a plugin no supervisor here runs.
pub fn tables(name: &str) -> Vec<Arc<Started>> {
    let tables = TABLES.lock().unwrap();
    let named = tables.iter().filter(|(of, _)| of == name);
    named.filter_map(|(_, table)| table.upgrade()).collect()
}
