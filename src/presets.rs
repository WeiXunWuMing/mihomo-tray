//! Curated, GUI-independent metadata for selecting common AI services.
//!
//! Entries are hand-maintained static metadata as of [`PRESET_VERSION`]. They
//! drive both the service selector and the local HTTPS relay. They are not
//! a security blocklist or a guarantee of complete or current coverage.
//! Nothing in this module performs I/O, DNS resolution, or endpoint probing.

#![forbid(unsafe_code)]

/// A group of related domains presented as one selectable AI service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PresetService {
    /// Stable machine-readable identifier suitable for persisted selections.
    pub id: &'static str,
    /// Human-readable service name.
    pub label: &'static str,
    /// Domain suffixes owned by this service, in canonical lowercase form.
    pub domains: &'static [&'static str],
    /// Short Chinese description for display next to the service.
    pub note: &'static str,
}

/// Date-based catalog revision in `YYYY-MM-DD.N` form.
///
/// Increment `N` when the curated metadata changes on the same date.
pub const PRESET_VERSION: &str = "2026-12-19.1";

/// Dedicated file, model and installer hosts keep the VPN's original route.
/// shortcut: CONNECT hides URL paths, revisit for clients with URL-level routing.
pub const DOWNLOADS: &[&str] = &[
    "download.openai.com",
    "downloads.openai.com",
    "desktop-release.openai.com",
    "download.chatgpt.com",
    "downloads.chatgpt.com",
    "downloads.claude.ai",
    "downloads.claude.com",
    "download.claude.ai",
    "download.cursor.com",
    "downloads.cursor.com",
    "download.cursor.sh",
    "downloads.cursor.sh",
    "download.windsurf.com",
    "downloads.windsurf.com",
    "cdn-lfs.huggingface.co",
    "cdn-lfs.hf.co",
    "cdn-lfs-us-1.hf.co",
    "cdn-lfs-eu-1.hf.co",
    "xethub.hf.co",
];

pub fn is_download(domain: &str) -> bool {
    normalized_domain(domain).is_some_and(|name| {
        DOWNLOADS
            .iter()
            .any(|suffix| matches_domain_suffix(name, suffix))
    })
}

/// Deterministically ordered, curated static AI-service metadata.
///
/// Domain entries are deliberately narrow. Shared infrastructure domains and
/// broad Google/Microsoft domains are omitted unless a specific subdomain is
/// clearly required for the named service. Domains do not overlap across
/// entries, so lookup order cannot make selection ambiguous.
pub const AI_PRESETS: &[PresetService] = &[
    PresetService {
        id: "openai",
        label: "OpenAI / ChatGPT",
        domains: &[
            "openai.com",
            "chatgpt.com",
            "oaiusercontent.com",
            "oaistatic.com",
            "oaistatsig.com",
            "sora.com",
            "chat.com",
            "searchgpt.com",
            "cdn.openaimerge.com",
            "chatgpt.livekit.cloud",
            "openai.com.cdn.cloudflare.net",
        ],
        note: "ChatGPT 与 OpenAI API",
    },
    PresetService {
        id: "anthropic",
        label: "Anthropic / Claude",
        domains: &[
            "anthropic.com",
            "claude.ai",
            "claude.com",
            "claudeusercontent.com",
            "claudeassets.com",
            "claude.app",
            "claude.dev",
            "claude.site",
            "claude.new",
            "claudemcpcontent.com",
            "claudemcpclient.com",
        ],
        note: "Claude 与 Anthropic API",
    },
    PresetService {
        id: "google-gemini",
        label: "Google Gemini / AI Studio",
        domains: &[
            "gemini.google.com",
            "aistudio.google.com",
            "generativelanguage.googleapis.com",
            "ai.google.dev",
            "gemini.google",
            "gemini.gstatic.com",
            "geminiweb-pa.clients6.google.com",
            "geminiweb-pa.clients.google.com",
            "alkalicore-pa.clients.google.com",
            "alkalicore-pa.clients6.google.com",
            "alkalimakersuite-pa.clients.google.com",
            "alkalimakersuite-pa.clients6.google.com",
            "webchannel-alkalimakersuite-pa.clients.google.com",
            "webchannel-alkalimakersuite-pa.clients6.google.com",
            "appsgenaiserver-pa.clients.google.com",
            "appsgenaiserver-pa.clients6.google.com",
            "appsgenaiserver-pa.googleapis.com",
            "generativeai.google",
            "makersuite.google.com",
            "ai.studio",
            "cloudaicompanion.googleapis.com",
            "cloudcode-pa.googleapis.com",
            "daily-cloudcode-pa.googleapis.com",
            "notebooklm.google.com",
            "notebooklm.google",
            "notebooklm.googleapis.com",
            "notebooklm-pa.googleapis.com",
            "labstailwind.pa.googleapis.com",
            "antigravity.google",
            "antigravity.google.com",
            "antigravity.static.usercontent.goog",
            "antigravity-pa.googleapis.com",
            "antigravity.googleapis.com",
            "aisandbox-pa.googleapis.com",
            "labs.google",
            "labs.google.com",
            "flow.google",
            "flow.google.com",
            "deepmind.google",
            "deepmind.com",
            "aicode.googleapis.com",
            "jules.google.com",
            "jules.google",
        ],
        note: "Gemini、AI Studio、NotebookLM 与 Antigravity",
    },
    PresetService {
        id: "microsoft-copilot",
        label: "Microsoft Copilot",
        domains: &["copilot.microsoft.com", "copilot.cloud.microsoft"],
        note: "微软 Copilot 网页与对话",
    },
    PresetService {
        id: "perplexity",
        label: "Perplexity",
        domains: &["perplexity.ai", "perplexity.com", "pplx.ai"],
        note: "AI 搜索与问答",
    },
    PresetService {
        id: "xai-grok",
        label: "xAI / Grok",
        domains: &["x.ai", "grok.com", "grok.x.com"],
        note: "Grok 与 xAI API",
    },
    PresetService {
        id: "mistral",
        label: "Mistral / Le Chat",
        domains: &["mistral.ai"],
        note: "Le Chat 与 Mistral API",
    },
    PresetService {
        id: "huggingface",
        label: "Hugging Face",
        domains: &["huggingface.co", "hf.co"],
        note: "模型仓库与推理空间",
    },
    PresetService {
        id: "midjourney",
        label: "Midjourney",
        domains: &["midjourney.com"],
        note: "图像生成与创作",
    },
    PresetService {
        id: "github-copilot",
        label: "GitHub Copilot",
        domains: &[
            "githubcopilot.com",
            "copilot-proxy.githubusercontent.com",
            "copilot-api.github.com",
            "copilot-workspace.githubnext.com",
            "production-copilot-host-westus.webpubsub.azure.com",
        ],
        note: "GitHub 编程助手",
    },
    PresetService {
        id: "cursor",
        label: "Cursor",
        domains: &[
            "cursor.com",
            "cursor.sh",
            "cursorapi.com",
            "cursorvm.com",
            "cursor-cdn.com",
        ],
        note: "AI 代码编辑器",
    },
    PresetService {
        id: "poe",
        label: "Poe",
        domains: &["poe.com"],
        note: "多模型对话平台",
    },
    PresetService {
        id: "character-ai",
        label: "Character.AI",
        domains: &["character.ai"],
        note: "角色对话与陪伴",
    },
    PresetService {
        id: "you",
        label: "You.com",
        domains: &["you.com"],
        note: "AI 搜索与助手",
    },
    PresetService {
        id: "ideogram",
        label: "Ideogram",
        domains: &["ideogram.ai"],
        note: "图像生成与设计",
    },
    PresetService {
        id: "elevenlabs",
        label: "ElevenLabs",
        domains: &[
            "elevenlabs.io",
            "elevenlabs.com",
            "elevenlabsusercontent.com",
        ],
        note: "语音合成与音频",
    },
    PresetService {
        id: "suno",
        label: "Suno",
        domains: &["suno.com", "suno.ai"],
        note: "音乐生成与创作",
    },
    PresetService {
        id: "runway",
        label: "Runway",
        domains: &["runwayml.com"],
        note: "视频生成与编辑",
    },
    PresetService {
        id: "groq",
        label: "Groq",
        domains: &["groq.com"],
        note: "Groq API 与控制台",
    },
    PresetService {
        id: "windsurf",
        label: "Windsurf",
        domains: &["windsurf.com", "codeium.com"],
        note: "Windsurf 与 Codeium，构建及下载站点沿用原线路",
    },
    PresetService {
        id: "jetbrains-ai",
        label: "JetBrains AI",
        domains: &["jetbrains.ai", "grazie.ai", "grazie.aws.intellij.net"],
        note: "JetBrains AI Assistant 与 Grazie",
    },
];

/// Validates a domain and borrows it without allocating or changing its case.
///
/// Surrounding whitespace and at most one trailing DNS root dot are removed.
/// The result must be an ASCII hostname of at most 253 bytes with non-empty
/// labels of at most 63 bytes; labels may contain only ASCII letters, digits,
/// and interior hyphens. Letter case is preserved in the returned slice, and
/// all preset comparisons use ASCII case-insensitive matching.
///
/// Returns `None` for malformed input such as URLs, ports, wildcards, empty
/// labels, non-ASCII names, or more than one trailing root dot.
pub fn normalized_domain(domain: &str) -> Option<&str> {
    let trimmed = domain.trim();
    let without_root_dot = trimmed.strip_suffix('.').unwrap_or(trimmed);

    if without_root_dot.is_empty() || without_root_dot.len() > 253 || !without_root_dot.is_ascii() {
        return None;
    }

    for label in without_root_dot.split('.') {
        if label.is_empty()
            || label.len() > 63
            || label.starts_with('-')
            || label.ends_with('-')
            || !label
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        {
            return None;
        }
    }

    Some(without_root_dot)
}

/// Finds the curated service for an exact domain or a dot-delimited subdomain.
///
/// Matching is ASCII case-insensitive and ignores surrounding whitespace and a
/// single trailing root dot. A suffix is accepted only at a label boundary, so
/// `notopenai.com` does not match `openai.com`. Malformed input returns `None`.
/// The returned reference points to static catalog metadata.
pub fn find_service(domain: &str) -> Option<&'static PresetService> {
    let domain = normalized_domain(domain)?;

    AI_PRESETS.iter().find(|service| {
        service
            .domains
            .iter()
            .any(|suffix| matches_domain_suffix(domain, suffix))
    })
}

/// Matches `suffix` against `domain` only when it is the whole domain or starts
/// immediately after a dot. Both arguments must be normalized ASCII domains.
pub(crate) fn matches_domain_suffix(domain: &str, suffix: &str) -> bool {
    if domain.len() < suffix.len() {
        return false;
    }

    let suffix_start = domain.len() - suffix.len();
    domain[suffix_start..].eq_ignore_ascii_case(suffix)
        && (suffix_start == 0 || domain.as_bytes()[suffix_start - 1] == b'.')
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn normalized_domain_trims_whitespace_and_one_root_dot() {
        assert_eq!(
            normalized_domain(" \tAPI.OpenAI.COM.\r\n"),
            Some("API.OpenAI.COM")
        );
        assert_eq!(normalized_domain("openai.com"), Some("openai.com"));
        assert_eq!(normalized_domain(" openai.com. "), Some("openai.com"));
    }

    #[test]
    fn normalized_domain_rejects_malformed_input() {
        let long_label = format!("{}.com", "a".repeat(64));
        let max_domain = format!(
            "{}.{}.{}.{}",
            "a".repeat(63),
            "a".repeat(63),
            "a".repeat(63),
            "a".repeat(61)
        );
        let too_long_domain = format!("{max_domain}a");
        let cases = [
            "",
            " ",
            ".",
            "..",
            "openai..com",
            ".openai.com",
            "openai.com..",
            "-openai.com",
            "openai-.com",
            "open_ai.com",
            "https://openai.com",
            "openai.com:443",
            "*.openai.com",
            "openai.com/path",
            "user@openai.com",
            "openai.com evil",
            "opénaï.com",
            long_label.as_str(),
            too_long_domain.as_str(),
        ];

        for input in cases {
            assert_eq!(normalized_domain(input), None, "input: {input:?}");
        }

        assert_eq!(normalized_domain(&max_domain), Some(max_domain.as_str()));
    }

    #[test]
    fn find_service_matches_exact_domains_and_subdomains_case_insensitively() {
        let cases = [
            ("openai.com", "openai"),
            ("API.OPENAI.COM", "openai"),
            (" \tapi.openai.com.\r\n", "openai"),
            ("chatgpt.com", "openai"),
            ("files.oaiusercontent.com", "openai"),
            ("console.anthropic.com", "anthropic"),
            ("claude.ai", "anthropic"),
            ("gemini.google.com", "google-gemini"),
            ("aistudio.google.com", "google-gemini"),
            ("generativelanguage.googleapis.com", "google-gemini"),
            ("copilot.microsoft.com", "microsoft-copilot"),
            ("www.perplexity.ai", "perplexity"),
            ("api.x.ai", "xai-grok"),
            ("grok.com", "xai-grok"),
            ("grok.x.com", "xai-grok"),
            ("chat.mistral.ai", "mistral"),
            ("huggingface.co", "huggingface"),
            ("hf.co", "huggingface"),
            ("githubcopilot.com", "github-copilot"),
            ("cursor.sh", "cursor"),
            ("poe.com", "poe"),
            ("character.ai", "character-ai"),
            ("you.com", "you"),
            ("ideogram.ai", "ideogram"),
            ("elevenlabs.io", "elevenlabs"),
            ("suno.com", "suno"),
            ("runwayml.com", "runway"),
            ("api.groq.com", "groq"),
            ("server.codeium.com", "windsurf"),
            ("grazie.aws.intellij.net", "jetbrains-ai"),
            ("chat.openai.com.cdn.cloudflare.net", "openai"),
        ];

        for (domain, expected_id) in cases {
            let service =
                find_service(domain).unwrap_or_else(|| panic!("no service for {domain:?}"));
            assert_eq!(service.id, expected_id, "domain: {domain:?}");
        }
    }

    #[test]
    fn find_service_does_not_match_lookalikes_or_malformed_input() {
        let cases = [
            "notopenai.com",
            "evilopenai.com",
            "openai.com.evil.test",
            "notchatgpt.com",
            "chatgpt.com.evil.test",
            "notanthropic.com",
            "claude.ai.evil.test",
            "notperplexity.ai",
            "perplexity.ai.evil.test",
            "copilot.microsoft.com.evil.test",
            "githubcopilot.com.evil.test",
            "notgrok.com",
            "grok.com.evil.test",
            "notcursor.com",
            "cursor.com.evil.test",
            "notpoe.com",
            "poe.com.evil.test",
            "notcharacter.ai",
            "character.ai.evil.test",
            "notyou.com",
            "you.com.evil.test",
            "notideogram.ai",
            "ideogram.ai.evil.test",
            "notelevenlabs.io",
            "elevenlabs.io.evil.test",
            "notsuno.com",
            "suno.com.evil.test",
            "notrunwayml.com",
            "runwayml.com.evil.test",
            "grok.com.evil.org",
            "notgroq.com",
            "codeiumdata.com",
            "windsurf.build",
            "jetbrains.com",
            "unrelated.cdn.cloudflare.net",
            "auth0.com",
            "stripe.com",
            "browser-intake-datadoghq.com",
            "https://openai.com",
            "openai.com:443",
            "*.openai.com",
            "openai.com/path",
            "user@openai.com",
            "openai..com",
            "openai.com..",
            "",
        ];

        for input in cases {
            assert_eq!(find_service(input), None, "input: {input:?}");
        }
    }

    #[test]
    fn catalog_ids_are_unique_and_metadata_is_nonempty() {
        let mut ids = BTreeSet::new();

        assert!(!PRESET_VERSION.is_empty());
        for service in AI_PRESETS {
            assert!(!service.id.is_empty());
            assert!(ids.insert(service.id), "duplicate id: {}", service.id);
            assert!(!service.label.is_empty());
            assert!(!service.note.is_empty());
            assert!(!service.domains.is_empty());
        }
    }

    #[test]
    fn catalog_domains_are_valid_canonical_suffixes() {
        for service in AI_PRESETS {
            for domain in service.domains {
                assert_eq!(
                    normalized_domain(domain),
                    Some(*domain),
                    "invalid domain {domain:?} in {}",
                    service.id
                );
                assert!(
                    domain.contains('.'),
                    "domain suffix needs a dot: {domain:?}"
                );
                assert!(
                    domain.bytes().all(|byte| byte.is_ascii_lowercase()
                        || byte.is_ascii_digit()
                        || byte == b'-'
                        || byte == b'.'),
                    "domain is not canonical lowercase: {domain:?}"
                );
            }
        }
    }

    #[test]
    fn catalog_domains_do_not_overlap() {
        for (index, service) in AI_PRESETS.iter().enumerate() {
            for (other_index, other) in AI_PRESETS.iter().enumerate() {
                if other_index == index {
                    continue;
                }
                for domain in service.domains {
                    for other_domain in other.domains {
                        assert!(
                            !matches_domain_suffix(domain, other_domain)
                                && !matches_domain_suffix(other_domain, domain),
                            "overlapping domains {domain:?} and {other_domain:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn every_catalog_domain_resolves_to_its_service() {
        for service in AI_PRESETS {
            for domain in service.domains {
                assert_eq!(find_service(domain), Some(service), "domain: {domain:?}");

                let subdomain = format!("sub.{domain}");
                assert_eq!(
                    find_service(&subdomain),
                    Some(service),
                    "subdomain: {subdomain:?}"
                );
            }
        }
    }
}
