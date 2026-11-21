use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
pub type Rows = Vec<Value>;

#[derive(Clone, Default, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Revision {
    pub counter: u64,
    pub device: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Envelope {
    pub schema_version: u32,
    pub items: Rows,
    pub item_meta: BTreeMap<String, Revision>,
    pub tombstones: BTreeMap<String, Revision>,
    pub conflicts: BTreeMap<String, Rows>,
}
impl Default for Envelope {
    fn default() -> Self {
        Self {
            schema_version: 2,
            items: vec![],
            item_meta: BTreeMap::new(),
            tombstones: BTreeMap::new(),
            conflicts: BTreeMap::new(),
        }
    }
}
pub fn id(row: &Value) -> Result<&str> {
    row["id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .context("条目缺少 id")
}
fn index(rows: &Rows) -> Result<BTreeMap<String, Value>> {
    let mut map = BTreeMap::new();
    for row in rows {
        ensure!(
            map.insert(id(row)?.to_owned(), row.clone()).is_none(),
            "重复 id"
        );
    }
    Ok(map)
}
impl Envelope {
    pub fn validate(&self) -> Result<()> {
        ensure!(self.schema_version == 2, "同步信封版本不兼容");
        index(&self.items)?;
        Ok(())
    }
    fn preserve(&mut self, row: &Value) -> Result<()> {
        let versions = self.conflicts.entry(id(row)?.to_owned()).or_default();
        if !versions.contains(row) {
            versions.push(row.clone());
        }
        Ok(())
    }
}
fn hits(row: &Value) -> u64 {
    row.get("hits")
        .or_else(|| row.get("hitCount"))
        .and_then(Value::as_u64)
        .unwrap_or(0)
}

pub fn merge(
    base: &Envelope,
    local: &Rows,
    remote: &Envelope,
    device: &str,
    dictionary: bool,
) -> Result<Envelope> {
    base.validate()?;
    remote.validate()?;
    let prior = index(&base.items)?;
    let here = index(local)?;
    let mut there = index(&remote.items)?;
    let mut next = remote.clone();
    for key in prior.keys().chain(here.keys()).collect::<BTreeSet<_>>() {
        let (b, l, r) = (prior.get(key), here.get(key), there.get(key).cloned());
        if l == b {
            continue;
        }
        let previous = base
            .item_meta
            .get(key)
            .max(base.tombstones.get(key))
            .cloned()
            .unwrap_or_default();
        let stamp = Revision {
            counter: previous
                .counter
                .checked_add(1)
                .context("revision overflow")?,
            device: device.to_owned(),
        };
        let other = remote.item_meta.get(key).cloned().unwrap_or_default();
        match l {
            None => {
                if let Some(row) = r.as_ref().filter(|row| Some(*row) != b) {
                    next.preserve(row)?;
                }
                there.remove(key);
                next.item_meta.remove(key);
                let t = next.tombstones.entry(key.clone()).or_default();
                *t = stamp.max(other).max(t.clone());
            }
            Some(row) if remote.tombstones.contains_key(key) => {
                next.preserve(row)?;
            }
            Some(row) => {
                let mut result = row.clone();
                if let Some(r) = r.as_ref().filter(|r| Some(*r) != b && *r != row) {
                    result = r.clone();
                    let left = row.as_object().context("invalid local row")?;
                    let right = r.as_object().context("invalid remote row")?;
                    let old = b.and_then(Value::as_object);
                    let fields = left
                        .keys()
                        .chain(right.keys())
                        .chain(old.into_iter().flat_map(|m| m.keys()))
                        .collect::<BTreeSet<_>>();
                    let target = result.as_object_mut().context("invalid merged row")?;
                    let mut conflict = false;
                    for field in fields {
                        let (v0, vl, vr) = (
                            old.and_then(|x| x.get(field)),
                            left.get(field),
                            right.get(field),
                        );
                        if vl == v0 || vl == vr {
                            continue;
                        }
                        if vr != v0 {
                            if matches!(field.as_str(), "hits" | "hitCount")
                                && let (Some(a), Some(b)) =
                                    (vl.and_then(Value::as_u64), vr.and_then(Value::as_u64))
                            {
                                target.insert(field.clone(), a.max(b).into());
                                continue;
                            }
                            conflict = true;
                            if stamp <= other {
                                continue;
                            }
                        }
                        if let Some(v) = vl {
                            target.insert(field.clone(), v.clone());
                        } else {
                            target.remove(field);
                        }
                    }
                    if conflict {
                        next.preserve(row)?;
                        next.preserve(r)?;
                    }
                }
                there.insert(key.clone(), result);
                next.item_meta.insert(key.clone(), stamp.max(other));
            }
        }
    }
    if dictionary {
        let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (id, row) in &there {
            if let Some(phrase) = row["phrase"]
                .as_str()
                .map(str::trim)
                .filter(|p| !p.is_empty())
            {
                groups
                    .entry(phrase.to_lowercase())
                    .or_default()
                    .push(id.clone());
            }
        }
        for ids in groups.values_mut().filter(|ids| ids.len() > 1) {
            ids.sort_by_key(|k| (std::cmp::Reverse(hits(&there[k])), k.clone()));
            for loser in ids.iter().skip(1) {
                if let Some(row) = there.remove(loser) {
                    next.preserve(&row)?;
                }
                next.tombstones.insert(
                    loser.clone(),
                    next.item_meta.remove(loser).unwrap_or_default(),
                );
            }
        }
    }
    let old_ids = remote
        .items
        .iter()
        .map(id)
        .collect::<Result<BTreeSet<_>>>()?;
    next.items = local
        .iter()
        .filter(|row| row["id"].as_str().is_some_and(|k| !old_ids.contains(k)))
        .chain(&remote.items)
        .filter_map(|r| there.remove(r["id"].as_str()?))
        .collect();
    Ok(next)
}
