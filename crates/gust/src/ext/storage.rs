//! `storage.local`, `storage.sync`, `storage.session` and `storage.managed`.
//!
//! Pure logic over a [`KvStore`] trait: quotas, atomic writes, change records for
//! `storage.onChanged`, write-rate limits and access levels. Values are held as
//! serialised JSON text, so quota arithmetic matches what `JSON.stringify` would
//! measure and a disk or sync backend only ever has to persist strings.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;

use super::json::{self, Json, Limits};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Area {
    Local,
    Sync,
    Session,
    Managed,
}

impl Area {
    pub fn as_str(self) -> &'static str {
        match self {
            Area::Local => "local",
            Area::Sync => "sync",
            Area::Session => "session",
            Area::Managed => "managed",
        }
    }

    pub fn parse(name: &str) -> Option<Area> {
        match name {
            "local" => Some(Area::Local),
            "sync" => Some(Area::Sync),
            "session" => Some(Area::Session),
            "managed" => Some(Area::Managed),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AreaLimits {
    pub quota_bytes: usize,
    pub quota_bytes_per_item: Option<usize>,
    pub max_items: Option<usize>,
    pub max_write_ops_per_hour: Option<usize>,
    pub max_write_ops_per_minute: Option<usize>,
    pub writable: bool,
}

impl AreaLimits {
    /// Chrome's published limits.
    pub fn chrome(area: Area) -> AreaLimits {
        match area {
            Area::Local => AreaLimits {
                quota_bytes: 10 * 1024 * 1024,
                quota_bytes_per_item: None,
                max_items: None,
                max_write_ops_per_hour: None,
                max_write_ops_per_minute: None,
                writable: true,
            },
            Area::Sync => AreaLimits {
                quota_bytes: 102_400,
                quota_bytes_per_item: Some(8_192),
                max_items: Some(512),
                max_write_ops_per_hour: Some(1_800),
                max_write_ops_per_minute: Some(120),
                writable: true,
            },
            Area::Session => AreaLimits {
                quota_bytes: 10 * 1024 * 1024,
                quota_bytes_per_item: None,
                max_items: None,
                max_write_ops_per_hour: None,
                max_write_ops_per_minute: None,
                writable: true,
            },
            Area::Managed => AreaLimits {
                quota_bytes: 5 * 1024 * 1024,
                quota_bytes_per_item: None,
                max_items: None,
                max_write_ops_per_hour: None,
                max_write_ops_per_minute: None,
                writable: false,
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StorageError {
    QuotaBytes(Area),
    QuotaBytesPerItem(String),
    MaxItems,
    WriteRatePerMinute,
    WriteRatePerHour,
    ReadOnly(Area),
    AccessDenied(String),
    InvalidArgument(String),
    Backend(String),
}

impl fmt::Display for StorageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StorageError::QuotaBytes(Area::Session) => {
                write!(
                    f,
                    "Session storage quota bytes exceeded. Values were not stored."
                )
            }
            StorageError::QuotaBytes(_) => write!(f, "QUOTA_BYTES quota exceeded"),
            StorageError::QuotaBytesPerItem(key) => {
                write!(f, "QUOTA_BYTES_PER_ITEM quota exceeded (item \"{key}\")")
            }
            StorageError::MaxItems => write!(f, "MAX_ITEMS quota exceeded"),
            StorageError::WriteRatePerMinute => {
                write!(f, "MAX_WRITE_OPERATIONS_PER_MINUTE quota exceeded")
            }
            StorageError::WriteRatePerHour => {
                write!(f, "MAX_WRITE_OPERATIONS_PER_HOUR quota exceeded")
            }
            StorageError::ReadOnly(area) => write!(f, "storage.{} is read-only", area.as_str()),
            StorageError::AccessDenied(m)
            | StorageError::InvalidArgument(m)
            | StorageError::Backend(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for StorageError {}

// ---------------------------------------------------------------------------
// Backend trait
// ---------------------------------------------------------------------------

/// Persistence for storage values. Keys are scoped by extension id and area; values
/// are serialised JSON. Implementations decide durability: the session area must
/// not survive [`KvStore::clear_area`], and `Local`/`Sync` normally persist to disk.
pub trait KvStore {
    fn get(&self, ext: &str, area: Area, key: &str) -> Option<String>;
    fn set(&mut self, ext: &str, area: Area, key: &str, value: String);
    fn remove(&mut self, ext: &str, area: Area, key: &str) -> bool;
    fn keys(&self, ext: &str, area: Area) -> Vec<String>;
    fn clear(&mut self, ext: &str, area: Area);
    /// Drop one area for every extension (browser-session end for `session`).
    fn clear_area(&mut self, area: Area);
    /// Drop everything belonging to an uninstalled extension.
    fn clear_extension(&mut self, ext: &str);
}

#[derive(Debug, Default)]
pub struct MemoryStore {
    data: BTreeMap<(String, Area), BTreeMap<String, String>>,
}

impl MemoryStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl KvStore for MemoryStore {
    fn get(&self, ext: &str, area: Area, key: &str) -> Option<String> {
        self.data.get(&(ext.to_string(), area))?.get(key).cloned()
    }
    fn set(&mut self, ext: &str, area: Area, key: &str, value: String) {
        self.data
            .entry((ext.to_string(), area))
            .or_default()
            .insert(key.to_string(), value);
    }
    fn remove(&mut self, ext: &str, area: Area, key: &str) -> bool {
        self.data
            .get_mut(&(ext.to_string(), area))
            .is_some_and(|m| m.remove(key).is_some())
    }
    fn keys(&self, ext: &str, area: Area) -> Vec<String> {
        self.data
            .get(&(ext.to_string(), area))
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default()
    }
    fn clear(&mut self, ext: &str, area: Area) {
        self.data.remove(&(ext.to_string(), area));
    }
    fn clear_area(&mut self, area: Area) {
        self.data.retain(|(_, a), _| *a != area);
    }
    fn clear_extension(&mut self, ext: &str) {
        self.data.retain(|(e, _), _| e != ext);
    }
}

// ---------------------------------------------------------------------------
// Queries and changes
// ---------------------------------------------------------------------------

/// The `keys` argument of `storage.*.get`.
#[derive(Clone, Debug, PartialEq)]
pub enum GetQuery {
    All,
    Keys(Vec<String>),
    /// Object form: the values are defaults for missing keys.
    Defaults(BTreeMap<String, Json>),
}

impl GetQuery {
    /// Interpret the JS argument: `null`/missing, string, array of strings or object.
    pub fn from_json(value: Option<&Json>) -> Result<GetQuery, StorageError> {
        match value {
            None | Some(Json::Null) => Ok(GetQuery::All),
            Some(Json::Str(s)) => Ok(GetQuery::Keys(vec![s.clone()])),
            Some(Json::Arr(items)) => items
                .iter()
                .map(|i| {
                    i.as_str()
                        .map(str::to_string)
                        .ok_or_else(|| StorageError::InvalidArgument("keys must be strings".into()))
                })
                .collect::<Result<Vec<_>, _>>()
                .map(GetQuery::Keys),
            Some(Json::Obj(map)) => Ok(GetQuery::Defaults(map.clone())),
            Some(other) => Err(StorageError::InvalidArgument(format!(
                "Invalid keys argument: expected string, array, object or null, found {}",
                other.type_name()
            ))),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct StorageChange {
    pub key: String,
    pub old_value: Option<Json>,
    pub new_value: Option<Json>,
}

/// The `changes` object delivered to `storage.onChanged` listeners.
pub fn changes_to_json(changes: &[StorageChange]) -> Json {
    let mut map = BTreeMap::new();
    for change in changes {
        let mut entry = BTreeMap::new();
        if let Some(old) = &change.old_value {
            entry.insert("oldValue".to_string(), old.clone());
        }
        if let Some(new) = &change.new_value {
            entry.insert("newValue".to_string(), new.clone());
        }
        map.insert(change.key.clone(), Json::Obj(entry));
    }
    Json::Obj(map)
}

// ---------------------------------------------------------------------------
// Access control
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallerContext {
    /// Background, popup, options and other extension pages.
    Trusted,
    ContentScript,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SessionAccess {
    #[default]
    TrustedContexts,
    TrustedAndUntrustedContexts,
}

// ---------------------------------------------------------------------------
// Manager
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
pub struct StorageConfig {
    pub local: AreaLimits,
    pub sync: AreaLimits,
    pub session: AreaLimits,
    pub managed: AreaLimits,
}

impl Default for StorageConfig {
    fn default() -> Self {
        StorageConfig {
            local: AreaLimits::chrome(Area::Local),
            sync: AreaLimits::chrome(Area::Sync),
            session: AreaLimits::chrome(Area::Session),
            managed: AreaLimits::chrome(Area::Managed),
        }
    }
}

impl StorageConfig {
    fn limits(&self, area: Area) -> AreaLimits {
        match area {
            Area::Local => self.local,
            Area::Sync => self.sync,
            Area::Session => self.session,
            Area::Managed => self.managed,
        }
    }
}

pub struct StorageManager<S: KvStore> {
    store: S,
    config: StorageConfig,
    unlimited: BTreeSet<String>,
    session_access: BTreeMap<String, SessionAccess>,
    write_log: BTreeMap<(String, Area), VecDeque<u64>>,
}

const MINUTE_MS: u64 = 60_000;
const HOUR_MS: u64 = 3_600_000;

fn item_size(key: &str, value_json: &str) -> usize {
    key.len() + value_json.len()
}

impl<S: KvStore> StorageManager<S> {
    pub fn new(store: S) -> Self {
        Self::with_config(store, StorageConfig::default())
    }

    pub fn with_config(store: S, config: StorageConfig) -> Self {
        StorageManager {
            store,
            config,
            unlimited: BTreeSet::new(),
            session_access: BTreeMap::new(),
            write_log: BTreeMap::new(),
        }
    }

    pub fn store(&self) -> &S {
        &self.store
    }

    pub fn store_mut(&mut self) -> &mut S {
        &mut self.store
    }

    /// Mirror of the `unlimitedStorage` permission: lifts the byte quota of `local`.
    pub fn set_unlimited(&mut self, ext: &str, unlimited: bool) {
        if unlimited {
            self.unlimited.insert(ext.to_string());
        } else {
            self.unlimited.remove(ext);
        }
    }

    /// `storage.session.setAccessLevel`.
    pub fn set_session_access(&mut self, ext: &str, level: SessionAccess) {
        self.session_access.insert(ext.to_string(), level);
    }

    /// Check that `caller` may touch `area`; `write` selects the read-only rule for `managed`.
    pub fn authorize(
        &self,
        ext: &str,
        area: Area,
        caller: CallerContext,
        write: bool,
    ) -> Result<(), StorageError> {
        if write && !self.config.limits(area).writable {
            return Err(StorageError::ReadOnly(area));
        }
        if area == Area::Session && caller == CallerContext::ContentScript {
            let level = self.session_access.get(ext).copied().unwrap_or_default();
            if level != SessionAccess::TrustedAndUntrustedContexts {
                return Err(StorageError::AccessDenied(
                    "Access to storage is not allowed from this context.".into(),
                ));
            }
        }
        Ok(())
    }

    fn read_value(&self, ext: &str, area: Area, key: &str) -> Result<Option<Json>, StorageError> {
        match self.store.get(ext, area, key) {
            None => Ok(None),
            Some(text) => json::parse(&text, Limits::DEFAULT).map(Some).map_err(|e| {
                StorageError::Backend(format!("corrupt stored value for \"{key}\": {e}"))
            }),
        }
    }

    pub fn get(
        &self,
        ext: &str,
        area: Area,
        query: &GetQuery,
    ) -> Result<BTreeMap<String, Json>, StorageError> {
        let mut out = BTreeMap::new();
        match query {
            GetQuery::All => {
                for key in self.store.keys(ext, area) {
                    if let Some(v) = self.read_value(ext, area, &key)? {
                        out.insert(key, v);
                    }
                }
            }
            GetQuery::Keys(keys) => {
                for key in keys {
                    if let Some(v) = self.read_value(ext, area, key)? {
                        out.insert(key.clone(), v);
                    }
                }
            }
            GetQuery::Defaults(defaults) => {
                for (key, default) in defaults {
                    let value = self
                        .read_value(ext, area, key)?
                        .unwrap_or_else(|| default.clone());
                    out.insert(key.clone(), value);
                }
            }
        }
        Ok(out)
    }

    pub fn usage(&self, ext: &str, area: Area) -> usize {
        self.store
            .keys(ext, area)
            .iter()
            .filter_map(|k| self.store.get(ext, area, k).map(|v| item_size(k, &v)))
            .sum()
    }

    /// `getBytesInUse`: `None` means the whole area.
    pub fn bytes_in_use(&self, ext: &str, area: Area, keys: Option<&[String]>) -> usize {
        match keys {
            None => self.usage(ext, area),
            Some(keys) => keys
                .iter()
                .filter_map(|k| self.store.get(ext, area, k).map(|v| item_size(k, &v)))
                .sum(),
        }
    }

    fn check_rate(&mut self, ext: &str, area: Area, now_ms: u64) -> Result<(), StorageError> {
        let limits = self.config.limits(area);
        if limits.max_write_ops_per_minute.is_none() && limits.max_write_ops_per_hour.is_none() {
            return Ok(());
        }
        let log = self.write_log.entry((ext.to_string(), area)).or_default();
        while log
            .front()
            .is_some_and(|t| now_ms.saturating_sub(*t) >= HOUR_MS)
        {
            log.pop_front();
        }
        if let Some(max) = limits.max_write_ops_per_hour {
            if log.len() >= max {
                return Err(StorageError::WriteRatePerHour);
            }
        }
        if let Some(max) = limits.max_write_ops_per_minute {
            let recent = log
                .iter()
                .filter(|t| now_ms.saturating_sub(**t) < MINUTE_MS)
                .count();
            if recent >= max {
                return Err(StorageError::WriteRatePerMinute);
            }
        }
        log.push_back(now_ms);
        Ok(())
    }

    /// `storage.*.set`. All-or-nothing; returns the effective changes.
    pub fn set(
        &mut self,
        ext: &str,
        area: Area,
        items: &BTreeMap<String, Json>,
        now_ms: u64,
    ) -> Result<Vec<StorageChange>, StorageError> {
        let limits = self.config.limits(area);
        if !limits.writable {
            return Err(StorageError::ReadOnly(area));
        }
        self.check_rate(ext, area, now_ms)?;

        let mut current_usage = self.usage(ext, area) as isize;
        let mut count = self.store.keys(ext, area).len();
        let mut staged: Vec<(String, String, Option<Json>)> = Vec::new();
        for (key, value) in items {
            let text = value.to_json_string();
            let size = item_size(key, &text);
            if let Some(max) = limits.quota_bytes_per_item {
                if size > max {
                    return Err(StorageError::QuotaBytesPerItem(key.clone()));
                }
            }
            let old = self.store.get(ext, area, key);
            match &old {
                Some(old_text) => current_usage -= item_size(key, old_text) as isize,
                None => count += 1,
            }
            current_usage += size as isize;
            let old_value = match old {
                Some(t) => Some(
                    json::parse(&t, Limits::DEFAULT)
                        .map_err(|e| StorageError::Backend(e.to_string()))?,
                ),
                None => None,
            };
            staged.push((key.clone(), text, old_value));
        }
        let exempt = area == Area::Local && self.unlimited.contains(ext);
        if !exempt && current_usage > limits.quota_bytes as isize {
            return Err(StorageError::QuotaBytes(area));
        }
        if let Some(max) = limits.max_items {
            if count > max {
                return Err(StorageError::MaxItems);
            }
        }

        let mut changes = Vec::new();
        for (key, text, old_value) in staged {
            let new_value = items[&key].clone();
            self.store.set(ext, area, &key, text);
            if old_value.as_ref() != Some(&new_value) {
                changes.push(StorageChange {
                    key,
                    old_value,
                    new_value: Some(new_value),
                });
            }
        }
        Ok(changes)
    }

    pub fn remove(
        &mut self,
        ext: &str,
        area: Area,
        keys: &[String],
        now_ms: u64,
    ) -> Result<Vec<StorageChange>, StorageError> {
        if !self.config.limits(area).writable {
            return Err(StorageError::ReadOnly(area));
        }
        self.check_rate(ext, area, now_ms)?;
        let mut changes = Vec::new();
        for key in keys {
            let old = self.read_value(ext, area, key)?;
            if self.store.remove(ext, area, key) {
                changes.push(StorageChange {
                    key: key.clone(),
                    old_value: old,
                    new_value: None,
                });
            }
        }
        Ok(changes)
    }

    pub fn clear(
        &mut self,
        ext: &str,
        area: Area,
        now_ms: u64,
    ) -> Result<Vec<StorageChange>, StorageError> {
        if !self.config.limits(area).writable {
            return Err(StorageError::ReadOnly(area));
        }
        self.check_rate(ext, area, now_ms)?;
        let mut changes = Vec::new();
        for key in self.store.keys(ext, area) {
            let old = self.read_value(ext, area, &key)?;
            changes.push(StorageChange {
                key,
                old_value: old,
                new_value: None,
            });
        }
        self.store.clear(ext, area);
        Ok(changes)
    }

    /// Browser session ended: `storage.session` is gone, everything else survives.
    pub fn end_session(&mut self) {
        self.store.clear_area(Area::Session);
        self.write_log.retain(|(_, a), _| *a != Area::Session);
        self.session_access.clear();
    }

    pub fn uninstall(&mut self, ext: &str) {
        self.store.clear_extension(ext);
        self.unlimited.remove(ext);
        self.session_access.remove(ext);
        self.write_log.retain(|(e, _), _| e != ext);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mgr() -> StorageManager<MemoryStore> {
        StorageManager::new(MemoryStore::new())
    }

    fn obj(pairs: &[(&str, Json)]) -> BTreeMap<String, Json> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect()
    }

    fn n(v: f64) -> Json {
        Json::Num(v)
    }

    const E: &str = "ext-a";

    #[test]
    fn set_then_get_variants() {
        let mut m = mgr();
        m.set(
            E,
            Area::Local,
            &obj(&[
                ("a", n(1.0)),
                ("b", Json::str("two")),
                ("c", Json::Arr(vec![n(3.0)])),
            ]),
            0,
        )
        .unwrap();
        assert_eq!(m.get(E, Area::Local, &GetQuery::All).unwrap().len(), 3);
        assert_eq!(
            m.get(
                E,
                Area::Local,
                &GetQuery::Keys(vec!["a".into(), "zzz".into()])
            )
            .unwrap(),
            obj(&[("a", n(1.0))])
        );
        let defaults = GetQuery::Defaults(obj(&[("a", n(99.0)), ("missing", Json::str("dflt"))]));
        assert_eq!(
            m.get(E, Area::Local, &defaults).unwrap(),
            obj(&[("a", n(1.0)), ("missing", Json::str("dflt"))])
        );
        assert!(m
            .get(E, Area::Local, &GetQuery::Keys(vec![]))
            .unwrap()
            .is_empty());
        assert!(m.get(E, Area::Sync, &GetQuery::All).unwrap().is_empty());
    }

    #[test]
    fn query_parsing() {
        assert_eq!(GetQuery::from_json(None).unwrap(), GetQuery::All);
        assert_eq!(
            GetQuery::from_json(Some(&Json::Null)).unwrap(),
            GetQuery::All
        );
        assert_eq!(
            GetQuery::from_json(Some(&Json::str("k"))).unwrap(),
            GetQuery::Keys(vec!["k".into()])
        );
        assert_eq!(
            GetQuery::from_json(Some(&Json::Arr(vec![Json::str("a"), Json::str("b")]))).unwrap(),
            GetQuery::Keys(vec!["a".into(), "b".into()])
        );
        assert!(GetQuery::from_json(Some(&Json::Arr(vec![n(1.0)]))).is_err());
        assert!(GetQuery::from_json(Some(&n(1.0))).is_err());
        assert!(matches!(
            GetQuery::from_json(Some(&Json::Obj(BTreeMap::new()))).unwrap(),
            GetQuery::Defaults(_)
        ));
    }

    #[test]
    fn areas_and_extensions_are_isolated() {
        let mut m = mgr();
        m.set("a", Area::Local, &obj(&[("k", n(1.0))]), 0).unwrap();
        m.set("b", Area::Local, &obj(&[("k", n(2.0))]), 0).unwrap();
        m.set("a", Area::Session, &obj(&[("k", n(3.0))]), 0)
            .unwrap();
        assert_eq!(
            m.get("a", Area::Local, &GetQuery::All).unwrap()["k"],
            n(1.0)
        );
        assert_eq!(
            m.get("b", Area::Local, &GetQuery::All).unwrap()["k"],
            n(2.0)
        );
        assert_eq!(
            m.get("a", Area::Session, &GetQuery::All).unwrap()["k"],
            n(3.0)
        );
        assert!(m.get("a", Area::Sync, &GetQuery::All).unwrap().is_empty());
    }

    #[test]
    fn change_records() {
        let mut m = mgr();
        let c = m.set(E, Area::Local, &obj(&[("a", n(1.0))]), 0).unwrap();
        assert_eq!(
            c,
            vec![StorageChange {
                key: "a".into(),
                old_value: None,
                new_value: Some(n(1.0))
            }]
        );
        let c = m
            .set(E, Area::Local, &obj(&[("a", n(2.0)), ("b", n(5.0))]), 0)
            .unwrap();
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].old_value, Some(n(1.0)));
        // Writing an identical value produces no change record.
        assert!(m
            .set(E, Area::Local, &obj(&[("a", n(2.0))]), 0)
            .unwrap()
            .is_empty());
        let json = changes_to_json(&c);
        assert_eq!(json.get("a").unwrap().get("oldValue"), Some(&n(1.0)));
        assert_eq!(json.get("a").unwrap().get("newValue"), Some(&n(2.0)));
        assert!(json.get("b").unwrap().get("oldValue").is_none());
    }

    #[test]
    fn remove_and_clear() {
        let mut m = mgr();
        m.set(
            E,
            Area::Local,
            &obj(&[("a", n(1.0)), ("b", n(2.0)), ("c", n(3.0))]),
            0,
        )
        .unwrap();
        let c = m
            .remove(E, Area::Local, &["a".into(), "nope".into()], 0)
            .unwrap();
        assert_eq!(
            c,
            vec![StorageChange {
                key: "a".into(),
                old_value: Some(n(1.0)),
                new_value: None
            }]
        );
        let c = m.clear(E, Area::Local, 0).unwrap();
        assert_eq!(c.len(), 2);
        assert!(m.get(E, Area::Local, &GetQuery::All).unwrap().is_empty());
        assert!(m.clear(E, Area::Local, 0).unwrap().is_empty());
        assert_eq!(m.usage(E, Area::Local), 0);
    }

    #[test]
    fn bytes_in_use_counts_key_plus_json_value() {
        let mut m = mgr();
        m.set(
            E,
            Area::Local,
            &obj(&[("ab", Json::str("xyz")), ("n", n(12.0))]),
            0,
        )
        .unwrap();
        // "ab" + "\"xyz\"" = 2 + 5, "n" + "12" = 1 + 2
        assert_eq!(m.usage(E, Area::Local), 10);
        assert_eq!(m.bytes_in_use(E, Area::Local, Some(&["ab".to_string()])), 7);
        assert_eq!(
            m.bytes_in_use(E, Area::Local, Some(&["missing".to_string()])),
            0
        );
        assert_eq!(m.bytes_in_use(E, Area::Local, None), 10);
        // Multi-byte text is measured in UTF-8 bytes.
        m.set(E, Area::Session, &obj(&[("k", Json::str("é"))]), 0)
            .unwrap();
        assert_eq!(m.usage(E, Area::Session), 1 + 4);
    }

    fn tiny(area: AreaLimits) -> StorageManager<MemoryStore> {
        StorageManager::with_config(
            MemoryStore::new(),
            StorageConfig {
                local: area,
                sync: area,
                session: area,
                managed: AreaLimits::chrome(Area::Managed),
            },
        )
    }

    #[test]
    fn byte_quota_is_enforced_atomically() {
        let mut m = tiny(AreaLimits {
            quota_bytes: 20,
            ..AreaLimits::chrome(Area::Local)
        });
        m.set(E, Area::Local, &obj(&[("a", Json::str("1234567890"))]), 0)
            .unwrap(); // 1 + 12 = 13
        let e = m
            .set(
                E,
                Area::Local,
                &obj(&[("b", Json::str("12")), ("c", Json::str("1234"))]),
                0,
            )
            .unwrap_err();
        assert_eq!(e, StorageError::QuotaBytes(Area::Local));
        assert_eq!(e.to_string(), "QUOTA_BYTES quota exceeded");
        // Nothing from the failed batch was applied.
        assert_eq!(m.get(E, Area::Local, &GetQuery::All).unwrap().len(), 1);
        // Replacing an item frees its old size first.
        m.set(E, Area::Local, &obj(&[("a", Json::str("123456789012"))]), 0)
            .unwrap();
        assert!(m
            .set(
                E,
                Area::Local,
                &obj(&[("a", Json::str("1234567890123456789"))]),
                0
            )
            .is_err());
    }

    #[test]
    fn exact_quota_boundary() {
        let mut m = tiny(AreaLimits {
            quota_bytes: 10,
            ..AreaLimits::chrome(Area::Local)
        });
        m.set(E, Area::Local, &obj(&[("k", Json::str("1234567"))]), 0)
            .unwrap(); // 1 + 9 = 10
        assert_eq!(m.usage(E, Area::Local), 10);
        assert!(m
            .set(E, Area::Local, &obj(&[("k", Json::str("12345678"))]), 0)
            .is_err());
    }

    #[test]
    fn session_quota_message() {
        let mut m = tiny(AreaLimits {
            quota_bytes: 4,
            ..AreaLimits::chrome(Area::Session)
        });
        let e = m
            .set(E, Area::Session, &obj(&[("key", Json::str("value"))]), 0)
            .unwrap_err();
        assert!(e
            .to_string()
            .starts_with("Session storage quota bytes exceeded"));
    }

    #[test]
    fn per_item_and_item_count_quotas_on_sync() {
        let mut m = mgr();
        let big = Json::Str("x".repeat(8192));
        let e = m.set(E, Area::Sync, &obj(&[("big", big)]), 0).unwrap_err();
        assert_eq!(e, StorageError::QuotaBytesPerItem("big".into()));
        assert!(e.to_string().contains("QUOTA_BYTES_PER_ITEM"));
        m.set(
            E,
            Area::Sync,
            &obj(&[("ok", Json::Str("x".repeat(8000)))]),
            0,
        )
        .unwrap();

        let mut m = mgr();
        for i in 0..512 {
            m.set(E, Area::Sync, &obj(&[(&format!("k{i}"), n(1.0))]), i * 1000)
                .unwrap();
        }
        let e = m
            .set(E, Area::Sync, &obj(&[("one-more", n(1.0))]), 600_000)
            .unwrap_err();
        assert_eq!(e, StorageError::MaxItems);
        // Updating an existing key does not count as a new item.
        m.set(E, Area::Sync, &obj(&[("k0", n(2.0))]), 600_001)
            .unwrap();
    }

    #[test]
    fn sync_total_quota() {
        let mut m = mgr();
        for i in 0..12 {
            m.set(
                E,
                Area::Sync,
                &obj(&[(&format!("k{i:02}"), Json::Str("x".repeat(8000)))]),
                i * 10_000,
            )
            .unwrap();
        }
        assert!(m.usage(E, Area::Sync) > 96_000);
        let e = m
            .set(
                E,
                Area::Sync,
                &obj(&[("k12", Json::Str("x".repeat(8000)))]),
                200_000,
            )
            .unwrap_err();
        assert_eq!(e, StorageError::QuotaBytes(Area::Sync));
    }

    #[test]
    fn write_rate_limits_with_sliding_windows() {
        let mut m = mgr();
        for i in 0..120 {
            m.set(E, Area::Sync, &obj(&[("k", n(i as f64))]), 1_000 + i)
                .unwrap();
        }
        assert_eq!(
            m.set(E, Area::Sync, &obj(&[("k", n(0.0))]), 2_000)
                .unwrap_err(),
            StorageError::WriteRatePerMinute
        );
        // The minute window slides.
        m.set(E, Area::Sync, &obj(&[("k", n(1.0))]), 62_000)
            .unwrap();
        // Removes and clears count as writes too.
        let mut m = mgr();
        for _ in 0..120 {
            m.remove(E, Area::Sync, &["x".into()], 5).unwrap();
        }
        assert!(m.clear(E, Area::Sync, 6).is_err());
        // Local has no rate limit.
        let mut m = mgr();
        for i in 0..500 {
            m.set(E, Area::Local, &obj(&[("k", n(i as f64))]), 7)
                .unwrap();
        }
    }

    #[test]
    fn hourly_write_limit() {
        let mut m = mgr();
        let mut t = 0u64;
        // 1800 writes spread out so the per-minute limit never trips: 30 per minute for 60 minutes.
        for minute in 0..60u64 {
            for j in 0..30u64 {
                t = minute * 60_000 + j * 100;
                m.set(E, Area::Sync, &obj(&[("k", n(t as f64))]), t)
                    .unwrap();
            }
        }
        assert_eq!(
            m.set(E, Area::Sync, &obj(&[("k", n(0.0))]), t + 1)
                .unwrap_err(),
            StorageError::WriteRatePerHour
        );
        // After the first writes age out of the hour window the limit lifts.
        m.set(E, Area::Sync, &obj(&[("k", n(1.0))]), 3_600_000 + 1_000)
            .unwrap();
    }

    #[test]
    fn failed_quota_write_still_consumed_a_rate_slot_but_changed_nothing() {
        let mut m = mgr();
        let big = Json::Str("x".repeat(9000));
        for _ in 0..3 {
            assert!(m
                .set(E, Area::Sync, &obj(&[("big", big.clone())]), 0)
                .is_err());
        }
        assert_eq!(m.usage(E, Area::Sync), 0);
    }

    #[test]
    fn unlimited_storage_lifts_local_quota_only() {
        let mut m = tiny(AreaLimits {
            quota_bytes: 10,
            ..AreaLimits::chrome(Area::Local)
        });
        assert!(m
            .set(
                E,
                Area::Local,
                &obj(&[("k", Json::Str("x".repeat(100)))]),
                0
            )
            .is_err());
        m.set_unlimited(E, true);
        m.set(
            E,
            Area::Local,
            &obj(&[("k", Json::Str("x".repeat(100)))]),
            0,
        )
        .unwrap();
        assert!(m
            .set(
                E,
                Area::Session,
                &obj(&[("k", Json::Str("x".repeat(100)))]),
                0
            )
            .is_err());
        assert!(m
            .set(
                "other",
                Area::Local,
                &obj(&[("k", Json::Str("x".repeat(100)))]),
                0
            )
            .is_err());
        m.set_unlimited(E, false);
        assert!(m
            .set(
                E,
                Area::Local,
                &obj(&[("z", Json::Str("x".repeat(100)))]),
                0
            )
            .is_err());
    }

    #[test]
    fn managed_is_read_only() {
        let mut m = mgr();
        assert_eq!(
            m.set(E, Area::Managed, &obj(&[("a", n(1.0))]), 0)
                .unwrap_err(),
            StorageError::ReadOnly(Area::Managed)
        );
        assert!(m.remove(E, Area::Managed, &["a".into()], 0).is_err());
        assert!(m.clear(E, Area::Managed, 0).is_err());
        // Policy data can be seeded through the backend and read normally.
        m.store_mut().set(E, Area::Managed, "policy", "true".into());
        assert_eq!(
            m.get(E, Area::Managed, &GetQuery::All).unwrap()["policy"],
            Json::Bool(true)
        );
    }

    #[test]
    fn session_access_levels() {
        let mut m = mgr();
        assert!(m
            .authorize(E, Area::Local, CallerContext::ContentScript, true)
            .is_ok());
        assert!(m
            .authorize(E, Area::Sync, CallerContext::ContentScript, true)
            .is_ok());
        assert!(m
            .authorize(E, Area::Session, CallerContext::Trusted, true)
            .is_ok());
        assert!(m
            .authorize(E, Area::Session, CallerContext::ContentScript, false)
            .is_err());
        m.set_session_access(E, SessionAccess::TrustedAndUntrustedContexts);
        assert!(m
            .authorize(E, Area::Session, CallerContext::ContentScript, true)
            .is_ok());
        assert!(m
            .authorize("other", Area::Session, CallerContext::ContentScript, true)
            .is_err());
        assert_eq!(
            m.authorize(E, Area::Managed, CallerContext::Trusted, true)
                .unwrap_err(),
            StorageError::ReadOnly(Area::Managed)
        );
        assert!(m
            .authorize(E, Area::Managed, CallerContext::ContentScript, false)
            .is_ok());
    }

    #[test]
    fn end_session_clears_only_session() {
        let mut m = mgr();
        m.set(E, Area::Local, &obj(&[("l", n(1.0))]), 0).unwrap();
        m.set(E, Area::Session, &obj(&[("s", n(1.0))]), 0).unwrap();
        m.set_session_access(E, SessionAccess::TrustedAndUntrustedContexts);
        m.end_session();
        assert!(m.get(E, Area::Session, &GetQuery::All).unwrap().is_empty());
        assert_eq!(m.get(E, Area::Local, &GetQuery::All).unwrap().len(), 1);
        assert!(m
            .authorize(E, Area::Session, CallerContext::ContentScript, false)
            .is_err());
    }

    #[test]
    fn uninstall_removes_everything() {
        let mut m = mgr();
        m.set(E, Area::Local, &obj(&[("l", n(1.0))]), 0).unwrap();
        m.set(E, Area::Sync, &obj(&[("s", n(1.0))]), 0).unwrap();
        m.set("keep", Area::Local, &obj(&[("l", n(1.0))]), 0)
            .unwrap();
        m.uninstall(E);
        assert_eq!(m.usage(E, Area::Local), 0);
        assert_eq!(m.usage(E, Area::Sync), 0);
        assert_eq!(m.usage("keep", Area::Local), 2);
    }

    #[test]
    fn nested_values_roundtrip() {
        let mut m = mgr();
        let value =
            crate::ext::json::parse(r#"{"list":[1,{"x":null}],"s":"é\n"}"#, Limits::DEFAULT)
                .unwrap();
        m.set(E, Area::Local, &obj(&[("deep", value.clone())]), 0)
            .unwrap();
        assert_eq!(
            m.get(E, Area::Local, &GetQuery::Keys(vec!["deep".into()]))
                .unwrap()["deep"],
            value
        );
    }

    #[test]
    fn corrupt_backend_value_is_reported_not_panicked() {
        let mut m = mgr();
        m.store_mut().set(E, Area::Local, "bad", "{not json".into());
        assert!(matches!(
            m.get(E, Area::Local, &GetQuery::All),
            Err(StorageError::Backend(_))
        ));
    }

    #[test]
    fn area_names() {
        for a in [Area::Local, Area::Sync, Area::Session, Area::Managed] {
            assert_eq!(Area::parse(a.as_str()), Some(a));
        }
        assert_eq!(Area::parse("cloud"), None);
    }
}
