//! Read-only local Mihomo MRS v1 sets. The controller supplies identity and
//! freshness, never a path. Keep the reversed domain trie in its compact form.
use crate::discovery::DiscoveryReport;
use crate::endpoint::listen_address_matches;
use crate::mihomo_api::MihomoClient;
use crate::routing::RuntimeRoutingSnapshot;
use ruzstd::decoding::StreamingDecoder;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::Read;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;
use time::{format_description::well_known::Rfc3339, OffsetDateTime};

const MAX_FILE: u64 = 4 * 1024 * 1024;
const MAX_RAW: u64 = 8 * 1024 * 1024;
const MAX_SETS: usize = 8;

pub(in crate::gui) struct Directory {
    path: PathBuf,
    configured: Option<BTreeSet<String>>,
}

// Only a configured owner, or WMSXWD's own local controller, may
// identify a rule directory. Never use a path from a controller response.
pub(in crate::gui) fn directory(
    report: &DiscoveryReport,
    client: &MihomoClient,
) -> Option<Directory> {
    let ep = client.controller();
    let mut listeners = report
        .listeners
        .iter()
        .filter(|l| l.port == ep.port && listen_address_matches(&l.address, ep));
    let owner = listeners.next()?;
    if owner.pid <= 4 || !listeners.all(|l| l.pid == owner.pid) {
        return None;
    }
    let (path, configured) = if owner.executable.as_ref().is_some_and(|s| {
        s.to_ascii_lowercase()
            .ends_with(r"\com.wmsxwd.app\engines\mihomo.exe")
    }) {
        (
            PathBuf::from(std::env::var_os("APPDATA")?)
                .join("com.wmsxwd.app")
                .join("mihomo"),
            None,
        )
    } else if report.configured_controller.as_ref() == Some(ep)
        && !report.config_routing.local_mrs.is_empty()
    {
        (
            report.config_path.as_ref()?.parent()?.to_owned(),
            Some(report.config_routing.local_mrs.clone()),
        )
    } else {
        return None;
    };
    (path.is_absolute() && path.to_str()?.as_bytes().get(1) == Some(&b':'))
        .then_some(Directory { path, configured })
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Set {
    Domain(Domains),
    // DNS is intentionally left to the VPN. Never infer a negative IP match.
    Ip,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct Domains {
    leaves: Vec<u64>,
    edges: Vec<u64>,
    labels: Vec<u8>,
    // Offset of every 32nd node, rather than an allocation per domain.
    starts: Vec<u32>,
}

fn number(data: &mut &[u8]) -> Option<usize> {
    usize::try_from(u64::from_be_bytes(data.split_off(..8)?.try_into().ok()?)).ok()
}

fn words(data: &mut &[u8]) -> Option<Vec<u64>> {
    let size = number(data)?.checked_mul(8)?;
    Some(
        data.split_off(..size)?
            .as_chunks::<8>()
            .0
            .iter()
            .copied()
            .map(u64::from_be_bytes)
            .collect(),
    )
}

fn bit(map: &[u64], i: usize) -> bool {
    map[i / 64] & (1 << (i % 64)) != 0
}

impl Domains {
    fn read(mut data: &[u8]) -> Option<Self> {
        let leaves = words(&mut data)?;
        let edges = words(&mut data)?;
        let n = number(&mut data)?;
        if data.len() != n
            || n == 0
            || leaves.len() != (n + 1).div_ceil(64)
            || edges.len() != (2 * n + 1).div_ceil(64)
            || bit(&leaves, 0)
        {
            return None;
        }
        // Each child edge is a zero, each node ends in a one. Validate all
        // indices once, including the final leaf, before accepting the file.
        let mut starts = Vec::with_capacity(n / 32 + 1);
        let mut child = 0;
        for node in 0..=n {
            if node > child {
                return None;
            }
            if node % 32 == 0 {
                starts.push((node + child) as u32);
            }
            let start = child;
            while !bit(&edges, node + child) {
                let label = *data.get(child)?;
                if label == 0 || (child > start && data[child - 1] >= label) {
                    return None;
                }
                child += 1;
            }
            if start == child && !bit(&leaves, node) {
                return None;
            }
        }
        (child == n).then(|| Self {
            leaves,
            edges,
            labels: data.to_vec(),
            starts,
        })
    }

    pub(super) fn matches(&self, host: &str) -> Option<bool> {
        let mut node = 0;
        for c in host.bytes().rev() {
            let mut pos = self.starts[node / 32] as usize;
            for _ in 0..node % 32 {
                while !bit(&self.edges, pos) {
                    pos += 1;
                }
                pos += 1;
            }
            loop {
                if bit(&self.edges, pos) {
                    return Some(false);
                }
                let index = pos - node;
                match self.labels[index] {
                    b'+' => return Some(true),
                    // A single-label wildcard requires backtracking. Never
                    // guess a miss on a branch we cannot fully evaluate.
                    b'*' => return None,
                    edge if edge == c => {
                        node = index + 1;
                        break;
                    }
                    _ => pos += 1,
                }
            }
        }
        Some(bit(&self.leaves, node))
    }
}

fn parse(mut data: &[u8], kind: u8, count: usize) -> Option<Set> {
    if data.split_off(..4)? != b"MRS\x01"
        || *data.split_off_first()? != kind
        || count == 0
        || number(&mut data)? != count
        || number(&mut data)? != 0
        || *data.split_off_first()? != 1
    {
        return None;
    }
    match kind {
        0 => Some(Set::Domain(Domains::read(data)?)),
        1 => {
            let n = number(&mut data)?;
            (n != 0
                && n <= count
                && n.checked_mul(32)? == data.len()
                && data.as_chunks::<32>().0.iter().all(|r| {
                    // A blanket DIRECT range has the same priority as a literal /0.
                    use std::net::{IpAddr, Ipv6Addr};
                    let [from, to] = r.as_chunks::<16>().0 else {
                        return false;
                    };
                    match (
                        Ipv6Addr::from(*from).to_canonical(),
                        Ipv6Addr::from(*to).to_canonical(),
                    ) {
                        (IpAddr::V4(a), IpAddr::V4(b)) => {
                            a <= b && !(a.is_unspecified() && b.is_broadcast())
                        }
                        (IpAddr::V6(a), IpAddr::V6(b)) => {
                            a <= b && !(a.is_unspecified() && b.to_bits() == u128::MAX)
                        }
                        _ => false,
                    }
                }))
            .then_some(Set::Ip)
        }
        _ => None,
    }
}

fn decode(input: &[u8], kind: u8, count: usize) -> Option<Set> {
    let mut reader = StreamingDecoder::new_with_max_window_size(input, MAX_RAW).ok()?;
    let mut data = Vec::new();
    reader
        .by_ref()
        .take(MAX_RAW + 1)
        .read_to_end(&mut data)
        .ok()?;
    let frame = &reader.decoder;
    if data.len() as u64 > MAX_RAW
        || !frame.is_finished()
        || !reader.get_ref().is_empty()
        || (frame.content_size() != 0 && frame.content_size() != data.len() as u64)
        || frame
            .get_checksum_from_data()
            .is_some_and(|v| Some(v) != frame.get_calculated_checksum())
    {
        return None;
    }
    parse(&data, kind, count)
}

#[derive(PartialEq, Eq)]
struct Stamp {
    modified: SystemTime,
    len: u64,
    kind: u8,
    count: usize,
}

#[derive(Default)]
pub(in crate::gui) struct Cache(BTreeMap<PathBuf, (Stamp, Arc<Set>)>);

impl Cache {
    pub(in crate::gui) fn refresh(
        &mut self,
        client: &MihomoClient,
        rt: &mut RuntimeRoutingSnapshot,
        directory: Option<&Directory>,
    ) {
        rt.rules.sets.clear();
        let Some(directory) = directory else {
            return;
        };
        let root = &directory.path;
        if !client.controller().is_local()
            || rt.controller.as_ref() != Some(client.controller())
            || !rt.mode.eq_ignore_ascii_case("rule")
            || !rt.rules.available
            || rt.rules.invalid_entries != 0
            || !rt
                .rules
                .active
                .iter()
                .any(|(_, r)| r.kind.eq_ignore_ascii_case("RuleSet"))
            || !root.is_absolute()
            || !root.is_dir()
        {
            return;
        }
        let Ok(info) = client.get("/providers/rules") else {
            return;
        };
        let mut next = BTreeMap::new();
        for (_, rule) in rt
            .rules
            .active
            .iter()
            .filter(|(_, rule)| rule.kind.eq_ignore_ascii_case("RuleSet"))
            .take(MAX_SETS)
        {
            let name = rule.payload.as_str();
            if rt.rules.sets.contains_key(name)
                || directory
                    .configured
                    .as_ref()
                    .is_some_and(|names| !names.contains(name))
            {
                continue;
            }
            if let Some((path, stamp, set)) = self.file(root, name, &info["providers"][name]) {
                rt.rules.sets.insert(name.to_owned(), set.clone());
                next.insert(path, (stamp, set));
            }
        }
        self.0 = next;
    }

    fn file(&self, root: &Path, name: &str, info: &Value) -> Option<(PathBuf, Stamp, Arc<Set>)> {
        if name.is_empty()
            || name.len() > 96
            || matches!(
                name.to_ascii_uppercase().as_bytes(),
                b"CON"
                    | b"NUL"
                    | b"AUX"
                    | b"PRN"
                    | [b'C', b'O', b'M', b'0'..=b'9']
                    | [b'L', b'P', b'T', b'0'..=b'9']
            )
            || !name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
            || info["name"] != name
            || info["vehicleType"] != "File"
            || info["format"] != "MrsRule"
        {
            return None;
        }
        let kind = match info["behavior"].as_str()? {
            "Domain" => 0,
            "IPCIDR" => 1,
            _ => return None,
        };
        let count = usize::try_from(info["ruleCount"].as_u64()?).ok()?;
        let time = OffsetDateTime::parse(info["updatedAt"].as_str()?, &Rfc3339).ok()?;
        let path = root.join(format!("{name}.mrs"));
        // No redirected directories or file links under the fixed app-data root.
        for p in [root.parent()?, root, &path] {
            if p.symlink_metadata().ok()?.file_attributes() & 0x400 != 0 {
                return None;
            }
        }
        // FILE_FLAG_OPEN_REPARSE_POINT prevents following a swapped file link.
        let file = File::options()
            .read(true)
            .custom_flags(0x00200000)
            .open(&path)
            .ok()?;
        let meta = file.metadata().ok()?;
        let stamp = Stamp {
            modified: meta.modified().ok()?,
            len: meta.len(),
            kind,
            count,
        };
        if !meta.is_file()
            || meta.file_attributes() & 0x400 != 0
            || stamp.len > MAX_FILE
            || time != stamp.modified
        {
            return None;
        }
        if let Some((_, set)) = self.0.get(&path).filter(|(s, _)| s == &stamp) {
            return Some((path, stamp, set.clone()));
        }
        let mut bytes = Vec::new();
        (&file).take(MAX_FILE + 1).read_to_end(&mut bytes).ok()?;
        if bytes.len() as u64 != stamp.len
            || file.metadata().ok()?.modified().ok()? != stamp.modified
        {
            return None;
        }
        let set = decode(&bytes, kind, count)?;
        Some((path, stamp, Arc::new(set)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruzstd::encoding::{compress_to_vec, CompressionLevel};
    use serde_json::json;
    use std::time::{Duration, UNIX_EPOCH};

    // One path in breadth-first order, with a terminal at the apex and/or wildcard.
    fn domain(host: &str, suffix: bool, apex: bool) -> Vec<u8> {
        let mut labels: Vec<_> = host.bytes().rev().collect();
        if suffix {
            labels.extend_from_slice(b".+");
        }
        let n = labels.len();
        let mut raw = b"MRS\x01\0".to_vec();
        raw.extend(1u64.to_be_bytes());
        raw.extend(0u64.to_be_bytes());
        raw.push(1);
        let mut leaves = vec![0u64; (n + 1).div_ceil(64)];
        let mut edges = vec![0u64; (2 * n + 1).div_ceil(64)];
        leaves[n / 64] |= 1 << (n % 64);
        if apex {
            leaves[host.len() / 64] |= 1 << (host.len() % 64);
        }
        for i in (1..2 * n).step_by(2).chain([2 * n]) {
            edges[i / 64] |= 1 << (i % 64);
        }
        for words in [leaves, edges] {
            raw.extend((words.len() as u64).to_be_bytes());
            raw.extend(words.into_iter().flat_map(u64::to_be_bytes));
        }
        raw.extend((n as u64).to_be_bytes());
        raw.extend(labels);
        raw
    }

    #[test]
    fn only_bound_file_providers_and_controller_owners_can_supply_sets() {
        use crate::{endpoint::Endpoint, listeners::Listener, routing::config_snapshot};
        let config = serde_yaml::from_str(
            r#"
rule-providers:
  allowed: { type: file, path: ./allowed.mrs }
  wrong: { type: file, path: ../wrong.mrs }
  remote: { type: http, path: remote.mrs }
  off: { type: file, path: off.mrs, disabled: true }
"#,
        )
        .unwrap();
        let controller = Endpoint::local(9911);
        let client = MihomoClient::new(controller.clone(), None);
        let mut report = DiscoveryReport {
            config_path: Some(r"C:\fixture\config.yaml".into()),
            configured_controller: Some(controller),
            config_routing: config_snapshot(&config),
            listeners: vec![Listener {
                address: "127.0.0.1".into(),
                port: 9911,
                pid: 123,
                process: None,
                executable: None,
                proxy_process: true,
            }],
            ..Default::default()
        };
        let allowed = directory(&report, &client).unwrap().configured.unwrap();
        assert_eq!(allowed, BTreeSet::from(["allowed".to_owned()]));
        assert!(directory(&report, &MihomoClient::new(Endpoint::local(9912), None)).is_none());
        report.listeners.push(Listener {
            pid: 456,
            ..report.listeners[0].clone()
        });
        assert!(directory(&report, &client).is_none());
    }

    #[test]
    fn domain_set_blocks_before_proxy_even_after_an_ip_rule() {
        use super::super::policy::Policy;
        use crate::routing::{
            definitions_from_proxies, RoutingRulesSnapshot, RuleDisposition as Action,
        };
        for (target, expected) in [("DIRECT", Action::Direct), ("REJECT", Action::Reject)] {
            let mut rt = RuntimeRoutingSnapshot {
                mode: "rule".into(),
                definitions: definitions_from_proxies(
                    &json!({"proxies":{"Exit":{"type":"Socks5"}}}),
                ),
                rules: RoutingRulesSnapshot::from_api(&json!({"rules":[
                    {"type":"GeoIP","payload":"CN","proxy":"DIRECT"},
                    {"type":"RuleSet","payload":"list","proxy":target},
                    {"type":"Match","proxy":"Exit"}
                ]})),
                ..Default::default()
            };
            rt.rules.sets.insert(
                "list".into(),
                Arc::new(parse(&domain("openai.com", true, true), 0, 1).unwrap()),
            );
            let policy = Policy::compile(&DiscoveryReport::default(), &rt, 7890);
            assert_eq!(policy.enhanced("api.openai.com"), Some(expected));
            assert_eq!(policy.enhanced("openai.com"), Some(expected));
            assert_eq!(policy.enhanced("grok.com"), Some(Action::Proxy));
            assert_eq!(policy.lookup("grok.com", 443), None);
        }
    }

    #[test]
    fn trie_distinguishes_apex_suffix_and_unknown_wildcards() {
        for (suffix, apex) in [(false, true), (true, true), (true, false)] {
            let Set::Domain(set) = parse(&domain("abc.test", suffix, apex), 0, 1).unwrap() else {
                panic!()
            };
            assert_eq!(set.matches("abc.test"), Some(apex));
            assert_eq!(set.matches("a.b.abc.test"), Some(suffix));
            assert_eq!(set.matches("notabc.test"), Some(false));
            assert_eq!(set.matches("abc.test.org"), Some(false));
        }
        let name = format!("{}.{}.org", "a".repeat(40), "b".repeat(31));
        let mut bytes = domain(&name, true, true);
        *bytes.last_mut().unwrap() = b'*';
        let Set::Domain(set) = parse(&bytes, 0, 1).unwrap() else {
            panic!()
        };
        assert_eq!(set.matches(&name), Some(true));
        assert_eq!(set.matches(&format!("a.{name}")), None);
    }

    #[test]
    fn reject_truncation_extra_data_bad_bitmap_and_misidentified_sets() {
        let raw = domain("abc.test", true, true);
        for n in 0..raw.len() {
            assert!(parse(&raw[..n], 0, 1).is_none());
        }
        for i in [0, 3, 4, 20, 21, 29, 45] {
            let mut damaged = raw.clone();
            damaged[i] ^= 1;
            assert!(parse(&damaged, 0, 1).is_none(), "byte {i}");
        }
        assert!(parse(&raw, 0, 2).is_none());
        assert!(parse(&raw, 1, 1).is_none());
        let mut ip = raw[..22].to_vec();
        ip[4] = 1;
        ip.extend(1u64.to_be_bytes());
        ip.extend([0; 32]);
        assert_eq!(parse(&ip, 1, 1), Some(Set::Ip));
        ip[30] = 1;
        assert!(parse(&ip, 1, 1).is_none());
        ip[30..46].fill(0);
        ip[46..].fill(255);
        assert!(parse(&ip, 1, 1).is_none());
        ip[40..42].fill(255);
        ip[46..56].fill(0);
        assert!(parse(&ip, 1, 1).is_none());
        let mut frame = compress_to_vec(&raw[..], CompressionLevel::Uncompressed);
        assert!(decode(&frame[..frame.len() - 1], 0, 1).is_none());
        frame.push(0);
        assert!(decode(&frame, 0, 1).is_none());
    }

    #[test]
    fn only_local_matching_files_can_reuse_the_cache() {
        let root = std::env::temp_dir().join(format!("dock-mrs-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let path = root.join("demo.mrs");
        let mut file = File::create_new(&path).unwrap();
        let data = compress_to_vec(
            &domain("abc.test", true, true)[..],
            CompressionLevel::Uncompressed,
        );
        std::io::Write::write_all(&mut file, &data).unwrap();
        file.set_modified(UNIX_EPOCH + Duration::from_secs(1704067200))
            .unwrap();
        drop(file);
        let info = json!({"name":"demo","vehicleType":"File","format":"MrsRule","behavior":"Domain","ruleCount":1,"updatedAt":"2024-01-01T00:00:00Z"});
        let mut cache = Cache::default();
        let (key, stamp, set) = cache.file(&root, "demo", &info).unwrap();
        cache.0.insert(key, (stamp, set.clone()));
        assert!(Arc::ptr_eq(
            &set,
            &cache.file(&root, "demo", &info).unwrap().2
        ));
        for (key, value) in [
            ("vehicleType", json!("HTTP")),
            ("behavior", json!("IPCIDR")),
            ("updatedAt", json!("2024-01-01T00:00:01Z")),
            ("ruleCount", json!(2)),
            ("format", json!("Text")),
        ] {
            let mut bad = info.clone();
            bad[key] = value;
            assert!(cache.file(&root, "demo", &bad).is_none());
        }
        assert!(cache.file(&root, "../demo", &info).is_none());
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
}
