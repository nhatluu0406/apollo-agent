//! Section authorship units (documents contract 6.5, policy P4) and link extraction (6.9).
//!
//! A section is the preamble before the first ATX heading (`_preamble`, always present, possibly
//! empty) or one ATX heading of level 1 to 6 with its body up to the next heading of the same or a
//! higher level. Headings inside fenced code blocks do not start sections.

use std::collections::{HashMap, HashSet};

use uuid::Uuid;

use super::fsops::sha256_hex;

pub const PREAMBLE: &str = "_preamble";
const MAX_SLUG: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SectionSpan {
    pub anchor: String,
    pub sha256: String,
}

struct Heading {
    level: usize,
    text: String,
    start: usize,
}

/// Splits `bytes` into lines, keeping line endings, with their byte offsets.
fn lines(bytes: &[u8]) -> Vec<(usize, &[u8])> {
    let mut out = Vec::new();
    let mut start = 0;
    for (i, b) in bytes.iter().enumerate() {
        if *b == b'\n' {
            out.push((start, &bytes[start..=i]));
            start = i + 1;
        }
    }
    if start < bytes.len() {
        out.push((start, &bytes[start..]));
    }
    out
}

fn fence_marker(line: &str) -> Option<(char, usize)> {
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 {
        return None;
    }
    let ch = trimmed.chars().next()?;
    if ch != '`' && ch != '~' {
        return None;
    }
    let count = trimmed.chars().take_while(|c| *c == ch).count();
    (count >= 3).then_some((ch, count))
}

fn atx_heading(line: &str) -> Option<(usize, String)> {
    let body = line.trim_end_matches(['\n', '\r']);
    let trimmed = body.trim_start_matches(' ');
    if body.len() - trimmed.len() > 3 {
        return None;
    }
    let level = trimmed.chars().take_while(|c| *c == '#').count();
    if !(1..=6).contains(&level) {
        return None;
    }
    let rest = &trimmed[level..];
    if !rest.is_empty() && !rest.starts_with(' ') && !rest.starts_with('\t') {
        return None;
    }
    let mut text = rest.trim();
    // Optional closing sequence: spaces followed by #s.
    let without_hashes = text.trim_end_matches('#');
    if without_hashes.len() != text.len()
        && (without_hashes.is_empty()
            || without_hashes.ends_with(' ')
            || without_hashes.ends_with('\t'))
    {
        text = without_hashes.trim_end();
    }
    Some((level, text.to_string()))
}

fn headings(bytes: &[u8]) -> Vec<Heading> {
    let mut out = Vec::new();
    let mut fence: Option<(char, usize)> = None;
    for (start, raw) in lines(bytes) {
        let line = String::from_utf8_lossy(raw);
        if let Some((ch, count)) = fence {
            if let Some((c2, n2)) = fence_marker(&line) {
                let rest = line.trim().trim_start_matches(c2);
                if c2 == ch && n2 >= count && rest.trim().is_empty() {
                    fence = None;
                }
            }
            continue;
        }
        if let Some(marker) = fence_marker(&line) {
            fence = Some(marker);
            continue;
        }
        if let Some((level, text)) = atx_heading(&line) {
            out.push(Heading { level, text, start });
        }
    }
    out
}

/// Lowercase ASCII slug: alphanumerics kept, every other run becomes one `-`.
pub fn slugify(text: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            if dash && !out.is_empty() {
                out.push('-');
            }
            dash = false;
            out.push(ch.to_ascii_lowercase());
        } else {
            dash = true;
        }
        if out.len() >= MAX_SLUG - 8 {
            break;
        }
    }
    out.trim_matches('-').to_string()
}

pub fn is_slug(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= MAX_SLUG
        && text.split('-').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}

/// Every section of `bytes`, in document order, with unique anchors.
pub fn sections(bytes: &[u8]) -> Vec<SectionSpan> {
    let heads = headings(bytes);
    let mut out = Vec::with_capacity(heads.len() + 1);
    let preamble_end = heads.first().map_or(bytes.len(), |h| h.start);
    out.push(SectionSpan {
        anchor: PREAMBLE.into(),
        sha256: sha256_hex(&bytes[..preamble_end]),
    });
    let mut used: HashSet<String> = HashSet::new();
    used.insert(PREAMBLE.into());
    for (i, h) in heads.iter().enumerate() {
        let end = heads[i + 1..]
            .iter()
            .find(|n| n.level <= h.level)
            .map_or(bytes.len(), |n| n.start);
        let base = {
            let s = slugify(&h.text);
            if s.is_empty() {
                "section".to_string()
            } else {
                s
            }
        };
        let mut anchor = base.clone();
        let mut n = 2;
        while used.contains(&anchor) {
            anchor = format!("{base}-{n}");
            n += 1;
        }
        used.insert(anchor.clone());
        out.push(SectionSpan {
            anchor,
            sha256: sha256_hex(&bytes[h.start..end]),
        });
    }
    out
}

/// The section anchor that contains byte `offset`: the innermost heading section, or the
/// preamble.
fn anchor_at(bytes: &[u8], offset: usize) -> String {
    let heads = headings(bytes);
    let spans = sections(bytes);
    let mut best: Option<(usize, usize)> = None; // (level, index)
    for (i, h) in heads.iter().enumerate() {
        let end = heads[i + 1..]
            .iter()
            .find(|n| n.level <= h.level)
            .map_or(bytes.len(), |n| n.start);
        if offset >= h.start && offset < end && !matches!(best, Some((lvl, _)) if h.level < lvl) {
            best = Some((h.level, i));
        }
    }
    match best {
        Some((_, i)) => spans[i + 1].anchor.clone(),
        None => PREAMBLE.into(),
    }
}

/// Authorship for a new revision: a section whose anchor and digest match a section of the parent
/// keeps that author; every other section gets `author`.
pub fn authorship(
    new: &[SectionSpan],
    parent: &[(String, String, apollo_core::documents::Author)],
    author: apollo_core::documents::Author,
) -> Vec<apollo_core::documents::Section> {
    let prev: HashMap<(&str, &str), apollo_core::documents::Author> = parent
        .iter()
        .map(|(a, s, au)| ((a.as_str(), s.as_str()), *au))
        .collect();
    new.iter()
        .map(|s| apollo_core::documents::Section {
            anchor: s.anchor.clone(),
            author: prev
                .get(&(s.anchor.as_str(), s.sha256.as_str()))
                .copied()
                .unwrap_or(author),
            sha256: s.sha256.clone(),
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkTarget {
    /// `doc:<document_id>` (head) or `doc:<document_id>@<revision>` (exact).
    Document {
        document_id: Uuid,
        revision: Option<u64>,
    },
    /// `[[slug]]` or `[[slug|label]]`.
    Slug(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub target: LinkTarget,
    pub anchor: String,
}

fn parse_doc_ref(text: &str) -> Option<(Uuid, Option<u64>)> {
    let rest = text.strip_prefix("doc:")?;
    let (id, rev) = match rest.split_once('@') {
        Some((id, rev)) => (id, Some(rev.parse::<u64>().ok().filter(|r| *r >= 1)?)),
        None => (rest, None),
    };
    Some((Uuid::parse_str(id).ok()?, rev))
}

/// Link edges of a revision: inline links whose destination is a `doc:` reference and `[[slug]]`
/// wiki links, outside fenced code blocks. Duplicates collapse to one edge per target and anchor.
pub fn links(bytes: &[u8]) -> Vec<Link> {
    let text = String::from_utf8_lossy(bytes);
    let mut fenced = vec![false; bytes.len() + 1];
    {
        let mut fence: Option<(char, usize)> = None;
        for (start, raw) in lines(bytes) {
            let line = String::from_utf8_lossy(raw);
            let inside = fence.is_some();
            if let Some((ch, count)) = fence {
                if let Some((c2, n2)) = fence_marker(&line) {
                    let rest = line.trim().trim_start_matches(c2);
                    if c2 == ch && n2 >= count && rest.trim().is_empty() {
                        fence = None;
                    }
                }
            } else if let Some(marker) = fence_marker(&line) {
                fence = Some(marker);
            }
            if inside || fence.is_some() {
                for f in fenced.iter_mut().skip(start).take(raw.len()) {
                    *f = true;
                }
            }
        }
    }
    let mut out: Vec<Link> = Vec::new();
    let mut seen: HashSet<(String, String)> = HashSet::new();
    let mut push = |target: LinkTarget, offset: usize, out: &mut Vec<Link>| {
        let anchor = anchor_at(bytes, offset);
        let key = (format!("{target:?}"), anchor.clone());
        if seen.insert(key) {
            out.push(Link { target, anchor });
        }
    };
    let mut i = 0;
    while let Some(pos) = text[i..].find("](") {
        let start = i + pos + 2;
        if let Some(end_rel) = text[start..].find(')') {
            let dest = text[start..start + end_rel].trim();
            let dest = dest.split_whitespace().next().unwrap_or("");
            if !fenced[start] {
                if let Some((document_id, revision)) = parse_doc_ref(dest) {
                    push(
                        LinkTarget::Document {
                            document_id,
                            revision,
                        },
                        start,
                        &mut out,
                    );
                }
            }
            i = start + end_rel;
        } else {
            break;
        }
    }
    let mut i = 0;
    while let Some(pos) = text[i..].find("[[") {
        let start = i + pos + 2;
        if let Some(end_rel) = text[start..].find("]]") {
            let inner = &text[start..start + end_rel];
            let slug = inner.split('|').next().unwrap_or("").trim();
            if !fenced[start] && is_slug(slug) {
                push(LinkTarget::Slug(slug.to_string()), start, &mut out);
            }
            i = start + end_rel + 2;
        } else {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use apollo_core::documents::Author;

    #[test]
    fn sections_nest_and_dedupe_anchors() {
        let doc = b"intro\n# Title\nbody\n## Part\nx\n## Part\ny\n# Next\n";
        let s = sections(doc);
        let anchors: Vec<_> = s.iter().map(|s| s.anchor.as_str()).collect();
        assert_eq!(anchors, ["_preamble", "title", "part", "part-2", "next"]);
        assert_eq!(s[0].sha256, sha256_hex(b"intro\n"));
        assert_eq!(
            s[1].sha256,
            sha256_hex(b"# Title\nbody\n## Part\nx\n## Part\ny\n")
        );
        assert_eq!(s[2].sha256, sha256_hex(b"## Part\nx\n"));
    }

    #[test]
    fn fenced_headings_do_not_start_sections() {
        let doc = b"# A\n```\n# not\n```\n";
        assert_eq!(sections(doc).len(), 2);
    }

    #[test]
    fn unchanged_sections_keep_their_author() {
        let old = sections(b"# A\na\n# B\nb\n");
        let parent: Vec<_> = old
            .iter()
            .map(|s| (s.anchor.clone(), s.sha256.clone(), Author::Agent))
            .collect();
        let new = sections(b"# A\na\n# B\nchanged\n");
        let sec = authorship(&new, &parent, Author::User);
        assert_eq!(sec[1].author, Author::Agent);
        assert_eq!(sec[2].author, Author::User);
    }

    #[test]
    fn links_cover_doc_refs_and_slugs_outside_fences() {
        let id = Uuid::new_v4();
        let doc =
            format!("[a](doc:{id}@2) [[topic-one]]\n# S\n[[topic-one|x]]\n```\n[[hidden]]\n```\n");
        let l = links(doc.as_bytes());
        assert_eq!(l.len(), 3);
        assert_eq!(
            l[0].target,
            LinkTarget::Document {
                document_id: id,
                revision: Some(2)
            }
        );
        assert_eq!(l[0].anchor, "_preamble");
        assert_eq!(l[2].anchor, "s");
    }
}
