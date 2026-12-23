//! The licence register (who may check in) and the uptime register (what they did).
//!
//! The licence file is written by hand by the State and holds no personal data: a licence id,
//! the node key and a public label. The uptime register is a JSON file the collector rewrites
//! atomically after each accepted check-in.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

/// `licences.toml`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LicenceFile {
    pub(crate) chain_id: u32,
    #[serde(default, rename = "licence")]
    pub(crate) licences: Vec<Licence>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Licence {
    pub(crate) id: String,
    /// 64 lowercase base16 digits, as `aletheia-signer keygen --kind node` prints it.
    pub(crate) node_key: String,
    /// Shown on the status page. Never a person's name or contact details.
    pub(crate) label: String,
}

impl LicenceFile {
    pub(crate) fn load(path: &Path) -> Result<LicenceFile, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        LicenceFile::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub(crate) fn parse(text: &str) -> Result<LicenceFile, String> {
        let file: LicenceFile = toml::from_str(text).map_err(|e| e.to_string())?;
        let mut keys = std::collections::BTreeSet::new();
        let mut ids = std::collections::BTreeSet::new();
        for licence in &file.licences {
            if aletheia_core::base16::decode_fixed::<32>(&licence.node_key).is_err() {
                return Err(format!(
                    "licence {}: node_key must be 64 lowercase base16 digits",
                    licence.id
                ));
            }
            if !keys.insert(licence.node_key.as_str()) {
                return Err(format!("node key {} is listed twice", licence.node_key));
            }
            if !ids.insert(licence.id.as_str()) {
                return Err(format!("licence {} is listed twice", licence.id));
            }
        }
        Ok(file)
    }

    pub(crate) fn by_node_key(&self, node_key: &str) -> Option<&Licence> {
        self.licences.iter().find(|l| l.node_key == node_key)
    }
}

/// One licensed node's record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NodeRecord {
    pub(crate) licence: String,
    pub(crate) first_slot: u64,
    pub(crate) last_slot: u64,
    /// Distinct check-in slots in which the node checked in, from `first_slot` on.
    pub(crate) slots_seen: u64,
    pub(crate) last_sent_at_ms: u64,
    pub(crate) last_received_at_ms: u64,
    pub(crate) last_height: u64,
    pub(crate) last_block_id: String,
}

/// The uptime register: node key to record, in key order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UptimeRegister {
    /// Length of one check-in slot; uptime is counted in whole slots.
    pub(crate) slot_ms: u64,
    pub(crate) nodes: BTreeMap<String, NodeRecord>,
}

impl UptimeRegister {
    pub(crate) fn new(slot_ms: u64) -> UptimeRegister {
        UptimeRegister {
            slot_ms,
            nodes: BTreeMap::new(),
        }
    }

    /// Opens the register, or starts an empty one if the file does not exist yet. A file
    /// written with another slot length is refused: its counts would mean something else.
    pub(crate) fn open(path: &Path, slot_ms: u64) -> Result<UptimeRegister, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => {
                let register: UptimeRegister =
                    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
                if register.slot_ms != slot_ms {
                    return Err(format!(
                        "{} counts slots of {} ms, not {slot_ms} ms; keep the interval or start a new register",
                        path.display(),
                        register.slot_ms
                    ));
                }
                Ok(register)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(UptimeRegister::new(slot_ms)),
            Err(e) => Err(format!("cannot read {}: {e}", path.display())),
        }
    }

    /// Writes the register to a temporary file, syncs it and renames it over the old one, so
    /// a crash leaves either the old register or the new one, never half of one.
    pub(crate) fn save(&self, path: &Path) -> Result<(), String> {
        use std::io::Write;
        let text = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        let tmp = path.with_extension("json.tmp");
        let mut file = std::fs::File::create(&tmp)
            .map_err(|e| format!("cannot create {}: {e}", tmp.display()))?;
        file.write_all(&text)
            .and_then(|()| file.sync_all())
            .map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, path).map_err(|e| format!("cannot replace {}: {e}", path.display()))
    }

    pub(crate) fn slot_of(&self, at_ms: u64) -> u64 {
        at_ms.checked_div(self.slot_ms).unwrap_or(0)
    }

    /// Records an accepted check-in received at `received_at_ms`.
    pub(crate) fn record(
        &mut self,
        node_key: &str,
        licence: &str,
        sent_at_ms: u64,
        received_at_ms: u64,
        height: u64,
        block_id: &str,
    ) {
        let slot = self.slot_of(received_at_ms);
        let record = self
            .nodes
            .entry(node_key.to_owned())
            .or_insert_with(|| NodeRecord {
                licence: licence.to_owned(),
                first_slot: slot,
                last_slot: slot,
                slots_seen: 0,
                last_sent_at_ms: 0,
                last_received_at_ms: 0,
                last_height: 0,
                last_block_id: String::new(),
            });
        if record.slots_seen == 0 || slot > record.last_slot {
            record.slots_seen = record.slots_seen.saturating_add(1);
        }
        record.licence = licence.to_owned();
        record.last_slot = record.last_slot.max(slot);
        record.last_sent_at_ms = sent_at_ms;
        record.last_received_at_ms = received_at_ms;
        record.last_height = height;
        record.last_block_id = block_id.to_owned();
    }
}

/// Uptime of `record` up to `now_ms`, in basis points (10,000 = every slot), counting the
/// current slot only once it has been checked in or has ended.
pub(crate) fn uptime_bps(record: &NodeRecord, now_slot: u64) -> u64 {
    // Slots that have ended since the first check-in, plus the current one if it is covered.
    let ended = now_slot.saturating_sub(record.first_slot);
    let counted = if record.last_slot >= now_slot {
        ended.saturating_add(1)
    } else {
        ended
    };
    if counted == 0 {
        return 0;
    }
    record
        .slots_seen
        .min(counted)
        .saturating_mul(10_000)
        .checked_div(counted)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "1111111111111111111111111111111111111111111111111111111111111111";

    #[test]
    fn licence_file_parses_and_refuses_duplicates_and_bad_keys() {
        let ok = format!(
            "chain_id = 7771\n[[licence]]\nid = \"T-1\"\nnode_key = \"{KEY}\"\nlabel = \"Test 1\"\n"
        );
        let file = LicenceFile::parse(&ok).unwrap();
        assert_eq!(file.chain_id, 7771);
        assert!(file.by_node_key(KEY).is_some());
        let twice = format!("{ok}[[licence]]\nid = \"T-2\"\nnode_key = \"{KEY}\"\nlabel = \"x\"\n");
        assert!(
            LicenceFile::parse(&twice)
                .unwrap_err()
                .contains("listed twice")
        );
        let bad = "chain_id = 1\n[[licence]]\nid = \"T\"\nnode_key = \"ab\"\nlabel = \"x\"\n";
        assert!(
            LicenceFile::parse(bad)
                .unwrap_err()
                .contains("64 lowercase")
        );
        let unknown = "chain_id = 1\nemail = \"x\"\n";
        assert!(LicenceFile::parse(unknown).is_err());
    }

    #[test]
    fn one_slot_counts_once() {
        let mut r = UptimeRegister::new(300_000);
        r.record(KEY, "T-1", 10, 10, 5, "alt:B1");
        r.record(KEY, "T-1", 20, 20, 6, "alt:B2");
        let rec = &r.nodes[KEY];
        assert_eq!(rec.slots_seen, 1);
        assert_eq!(rec.last_height, 6);
        assert_eq!(uptime_bps(rec, 0), 10_000);
    }

    #[test]
    fn missed_slots_lower_uptime() {
        let mut r = UptimeRegister::new(100);
        // Slots 0, 1, 3 seen; 2 missed. At slot 3: 4 slots counted, 3 seen.
        for at in [0, 150, 350] {
            r.record(KEY, "T-1", at, at, 1, "alt:B1");
        }
        let rec = &r.nodes[KEY];
        assert_eq!(rec.slots_seen, 3);
        assert_eq!(uptime_bps(rec, 3), 7_500);
        // Slot 4 is running and not yet covered: still 3 of 4 ended slots.
        assert_eq!(uptime_bps(rec, 4), 7_500);
        // At slot 5, slot 4 has ended unseen: 3 of 5.
        assert_eq!(uptime_bps(rec, 5), 6_000);
    }

    #[test]
    fn register_survives_save_and_refuses_another_slot_length() {
        let dir = std::env::temp_dir().join(format!("checkin-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("uptime.json");
        let _ = std::fs::remove_file(&path);
        assert_eq!(
            UptimeRegister::open(&path, 100).unwrap(),
            UptimeRegister::new(100)
        );
        let mut r = UptimeRegister::new(100);
        r.record(KEY, "T-1", 5, 5, 9, "alt:B9");
        r.save(&path).unwrap();
        assert_eq!(UptimeRegister::open(&path, 100).unwrap(), r);
        assert!(
            UptimeRegister::open(&path, 200)
                .unwrap_err()
                .contains("not 200 ms")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
