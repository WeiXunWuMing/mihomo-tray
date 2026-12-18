//! Read only the local category records used by this config. No downloads.
//! Wire layout: mihomo/component/geodata/router/config.proto (GeoSiteList).
use crate::discovery::DiscoveryReport;
use crate::presets::matches_domain_suffix;
use std::collections::BTreeMap;
use std::io::Read;
use std::sync::Arc;

#[derive(Debug, Default, Eq, PartialEq)]
pub(crate) struct GeoSite {
    pub count: usize,
    domains: Vec<(u8, String)>,
    partial: bool,
}

impl GeoSite {
    pub fn matches(&self, host: &str) -> Option<bool> {
        for (kind, value) in &self.domains {
            let hit = match kind {
                0 => host.contains(value),
                2 => matches_domain_suffix(host, value),
                3 => host == value,
                _ => false,
            };
            if hit {
                return Some(true);
            }
        }
        // shortcut: don't approximate regex or future domain types with a negative match.
        (!self.partial).then_some(false)
    }
}

// Only nonnegative 32-bit lengths and enum values occur in the fields we consume.
fn number(bytes: &mut &[u8]) -> Option<usize> {
    let mut value = 0usize;
    for shift in [0, 7, 14, 21, 28] {
        let (&byte, tail) = bytes.split_first()?;
        *bytes = tail;
        if shift == 28 && byte > 15 {
            return None;
        }
        value |= usize::from(byte & 127) << shift;
        if byte < 128 {
            return Some(value);
        }
    }
    None
}

fn field<'a>(bytes: &mut &'a [u8], tag: u8) -> Option<&'a [u8]> {
    let (&actual, tail) = bytes.split_first()?;
    if tag != actual {
        return None;
    }
    *bytes = tail;
    let n = number(bytes)?;
    let (value, tail) = bytes.split_at_checked(n)?;
    *bytes = tail;
    Some(value)
}

fn parse(
    mut bytes: &[u8],
    names: &BTreeMap<usize, String>,
) -> Option<BTreeMap<String, Arc<GeoSite>>> {
    let mut result = BTreeMap::new();
    let mut budget = 16_384usize;
    while !bytes.is_empty() {
        let mut entry = field(&mut bytes, 10)?;
        let code = std::str::from_utf8(field(&mut entry, 10)?)
            .ok()?
            .to_ascii_lowercase();
        if !names.values().any(|name| name == &code) {
            continue;
        }
        let mut site = GeoSite::default();
        while !entry.is_empty() {
            let mut domain = field(&mut entry, 18)?;
            let kind = if domain.first() == Some(&8) {
                domain = &domain[1..];
                u8::try_from(number(&mut domain)?).ok()?
            } else {
                0
            };
            let value = std::str::from_utf8(field(&mut domain, 18)?).ok()?;
            if value.is_empty() {
                return None;
            }
            site.count += 1;
            if !matches!(kind, 0 | 2 | 3) || value.len() > 253 || budget == 0 {
                site.partial = true;
            } else {
                site.domains.push((kind, value.to_ascii_lowercase()));
                budget -= 1;
            }
        }
        if result.insert(code, Arc::new(site)).is_some() {
            return None;
        }
    }
    Some(result)
}

pub fn load(report: &mut DiscoveryReport) {
    const MAX: u64 = 16 * 1024 * 1024;
    let cfg = &mut report.config_routing;
    if cfg.site_names.is_empty() || cfg.site_names.len() > 128 || report.config_error.is_some() {
        return;
    }
    let Some(parent) = report.config_path.as_deref().and_then(|p| p.parent()) else {
        return;
    };
    let path = parent.join("geosite.dat");
    if !path.is_file() || path.is_symlink() {
        return;
    }
    let Ok(file) = std::fs::File::open(path) else {
        return;
    };
    let mut data = Vec::new();
    if file.take(MAX + 1).read_to_end(&mut data).is_ok() && data.len() as u64 <= MAX {
        cfg.sites = parse(&data, &cfg.site_names).unwrap_or_default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_and_suffix_match_but_regex_is_opaque_and_truncation_is_rejected() {
        fn wrap(tag: u8, bytes: &[u8]) -> Vec<u8> {
            [&[tag, bytes.len() as u8][..], bytes].concat()
        }
        let mut entry = wrap(10, b"AI");
        for (kind, value) in [(3, "api.example"), (2, "other.example"), (1, ".*")] {
            entry.extend(wrap(
                18,
                &[vec![8, kind], wrap(18, value.as_bytes())].concat(),
            ));
        }
        let names = [(0, "ai".to_owned())].into();
        let data = wrap(10, &entry);
        let sites = parse(&data, &names).unwrap();
        let s = &sites["ai"];
        assert_eq!(s.count, 3);
        assert_eq!(s.matches("api.example"), Some(true));
        assert_eq!(s.matches("sub.api.example"), None);
        assert_eq!(s.matches("sub.other.example"), Some(true));
        assert_eq!(s.matches("notother.example"), None);
        assert!(parse(&data[..data.len() - 1], &names).is_none());
        assert!(parse(&[10, 255, 255, 255, 255, 255], &names).is_none());
    }
}
