use std::collections::HashSet;

use super::clean::{
    edge_block_end, normalize_title, prefix_boundary, starts_with_sequel_number, title_letters,
};
use super::match_score;
use crate::plugin::runtime::SearchCandidate;

pub(super) struct MatchScoringConfig {
    pub(super) threshold: f64,
    short_query_threshold: f64,
    short_query_max: usize,
    short_ascii_query_max: usize,
    min_ascii_prefix_length: usize,
    pub(super) min_prefix_letters: usize,
    min_extended_prefix_letters: usize,
    min_coverage: f64,
    min_extended_prefix_coverage: f64,
    min_parent_subtitle_coverage: f64,
    prefix_base_score: f64,
    prefix_coverage_weight: f64,
    cjk_char_weight: usize,
    other_char_weight: usize,
    subtitle_score: f64,
    min_cross_ascii_prefix_length: usize,
    min_cross_cjk_prefix_weight: usize,
    cross_base_score: f64,
    cross_coverage_weight: f64,
    tail_overlap_weight: f64,
    pub(super) ambiguity_min_margin: f64,
    creator_min_score: f64,
    creator_bonus: f64,
    min_creator_length: usize,
    min_creator_contains_ascii: usize,
    min_creator_contains_cjk: usize,
}

pub(super) const DEFAULT_MATCH_SCORING: MatchScoringConfig = MatchScoringConfig {
    threshold: 0.72,
    short_query_threshold: 0.92,
    short_query_max: 6,
    short_ascii_query_max: 8,
    min_ascii_prefix_length: 5,
    min_prefix_letters: 3,
    min_extended_prefix_letters: 6,
    min_coverage: 0.45,
    min_extended_prefix_coverage: 0.38,
    min_parent_subtitle_coverage: 0.50,
    prefix_base_score: 0.84,
    prefix_coverage_weight: 0.14,
    cjk_char_weight: 2,
    other_char_weight: 1,
    subtitle_score: 0.90,
    min_cross_ascii_prefix_length: 6,
    min_cross_cjk_prefix_weight: 8,
    cross_base_score: 0.76,
    cross_coverage_weight: 0.10,
    tail_overlap_weight: 0.08,
    ambiguity_min_margin: 0.05,
    creator_min_score: 0.65,
    creator_bonus: 0.25,
    min_creator_length: 2,
    min_creator_contains_ascii: 3,
    min_creator_contains_cjk: 2,
};

fn is_cjk_script(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3040..=0x309F
            | 0x30A0..=0x30FF
            | 0x31F0..=0x31FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xAC00..=0xD7AF
            | 0xF900..=0xFAFF
            | 0x20000..=0x2A6DF
    )
}

pub(in crate::plugin::matcher) fn prefix_weight(title: &str) -> usize {
    title
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .flat_map(char::to_lowercase)
        .map(|ch| {
            if is_cjk_script(ch) {
                DEFAULT_MATCH_SCORING.cjk_char_weight
            } else {
                DEFAULT_MATCH_SCORING.other_char_weight
            }
        })
        .sum()
}

fn eligible_prefix(title: &str) -> bool {
    if title.is_ascii() {
        title.bytes().filter(u8::is_ascii_alphanumeric).count()
            >= DEFAULT_MATCH_SCORING.min_ascii_prefix_length
    } else {
        title_letters(title) >= DEFAULT_MATCH_SCORING.min_prefix_letters
    }
}

fn sequel_markers(title: &str) -> impl Iterator<Item = (&str, &str)> {
    title
        .match_indices(|ch: char| ch.is_ascii_alphanumeric())
        .filter(|(start, _)| *start == 0 || !title.as_bytes()[start - 1].is_ascii_alphanumeric())
        .filter_map(|(start, _)| {
            let rest = &title[start..];
            let token = rest.split(|ch: char| !ch.is_ascii_alphanumeric()).next()?;
            let tail = rest[token.len()..].trim_start();
            let marker_start = if matches!(token, "2D" | "2d" | "3D" | "3d") {
                0
            } else if token.ends_with(|ch: char| ch.is_ascii_digit()) {
                let stem = token.trim_end_matches(|ch: char| ch.is_ascii_digit());
                if stem.len() == 1 {
                    0
                } else {
                    stem.len()
                }
            } else if starts_with_sequel_number(token)
                || (token.len() == 1
                    && (token.starts_with(|ch: char| ch.is_ascii_uppercase())
                        || tail.trim_end_matches(prefix_boundary).is_empty()
                        || tail.starts_with(subtitle_delimiter)))
            {
                0
            } else {
                return None;
            };
            let prefix = title[..start + marker_start].trim_end_matches(prefix_boundary);
            prefix
                .chars()
                .any(char::is_alphabetic)
                .then_some((prefix, &token[marker_start..]))
        })
}

fn sequel_number(marker: &str) -> Option<u32> {
    if let Ok(number) = marker.parse() {
        return Some(number);
    }
    if !starts_with_sequel_number(marker) && marker != "I" {
        return None;
    }
    let (mut total, mut previous) = (0_i32, 0);
    for digit in marker.chars().rev() {
        let value = match digit {
            'I' => 1,
            'V' => 5,
            'X' => 10,
            'L' => 50,
            'C' => 100,
            'D' => 500,
            'M' => 1000,
            _ => return None,
        };
        total += if value < previous { -value } else { value };
        previous = value;
    }
    u32::try_from(total).ok()
}

fn sequel_conflict(query: &str, candidate: &str) -> bool {
    fn core(title: &str) -> impl Iterator<Item = char> + '_ {
        title
            .chars()
            .filter(|ch| ch.is_alphanumeric())
            .flat_map(char::to_lowercase)
    }

    sequel_markers(query).any(|(query_core, query_marker)| {
        sequel_markers(candidate).any(|(candidate_core, candidate_marker)| {
            core(query_core).eq(core(candidate_core))
                && !query_marker.eq_ignore_ascii_case(candidate_marker)
                && !sequel_number(query_marker)
                    .is_some_and(|number| Some(number) == sequel_number(candidate_marker))
        })
    })
}

fn subtitle_delimiter(ch: char) -> bool {
    matches!(
        ch,
        '-' | ':' | '~' | '～' | '—' | '–' | '(' | '[' | '【' | '「'
    )
}

fn cjk_subtitle(core: &str, tail: &str) -> bool {
    tail.starts_with(char::is_whitespace)
        && core.chars().any(is_cjk_script)
        && tail.chars().any(is_cjk_script)
}

pub(in crate::plugin::matcher) fn shared_core_prefix_score(
    primary_query: &str,
    candidate_name: &str,
) -> Option<f64> {
    fn lowercase_chars(title: &str) -> impl Iterator<Item = (usize, char)> + '_ {
        title
            .char_indices()
            .filter(|(_, ch)| !ch.is_whitespace())
            .flat_map(|(offset, ch)| {
                let end = offset + ch.len_utf8();
                ch.to_lowercase().map(move |lower| (end, lower))
            })
    }

    let primary = normalize_title(primary_query);
    let candidate = normalize_title(candidate_name);
    let mut q_chars = lowercase_chars(&primary).peekable();
    let mut c_chars = lowercase_chars(&candidate).peekable();
    let mut cut = None;
    while let (Some((q_pos, q_ch)), Some((c_pos, c_ch))) = (q_chars.next(), c_chars.next()) {
        if q_ch != c_ch {
            break;
        }
        // Keep each lowercase expansion intact before slicing the normalized title.
        if q_chars.peek().is_some_and(|&(end, _)| end == q_pos)
            || c_chars.peek().is_some_and(|&(end, _)| end == c_pos)
        {
            continue;
        }

        let tail_q = &primary[q_pos..];
        let tail_c = &candidate[c_pos..];
        let aligned = match (tail_q.is_empty(), tail_c.is_empty()) {
            (true, true) => return None,
            (true, false) => tail_c.starts_with(prefix_boundary),
            (false, true) => tail_q.starts_with(prefix_boundary),
            // Leave shared opening punctuation in both tails.
            (false, false) => {
                tail_q.starts_with(prefix_boundary)
                    && tail_c.starts_with(prefix_boundary)
                    && !primary[..q_pos].ends_with(prefix_boundary)
                    && !candidate[..c_pos].ends_with(prefix_boundary)
            }
        };
        if aligned {
            cut = Some((q_pos, c_pos));
        }
    }

    let (q_pos, c_pos) = cut?;
    let (matched_q, tail_q) = primary.split_at(q_pos);
    let tail_c = &candidate[c_pos..];
    if !eligible_prefix(matched_q) {
        return None;
    }

    let config = &DEFAULT_MATCH_SCORING;
    let matched_weight = prefix_weight(matched_q);
    if !tail_q.is_empty() && !tail_c.is_empty() {
        let eligible = if matched_q.is_ascii() {
            matched_q.bytes().filter(u8::is_ascii_alphanumeric).count()
                >= config.min_cross_ascii_prefix_length
        } else {
            matched_weight >= config.min_cross_cjk_prefix_weight
        };
        if !eligible {
            return None;
        }
    }
    if starts_with_sequel_number(tail_q) || starts_with_sequel_number(tail_c) {
        return None;
    }
    if !tail_c.is_empty() {
        let subtitle = tail_c.trim_start();
        if !(subtitle.starts_with(subtitle_delimiter)
            || (tail_q.is_empty() && cjk_subtitle(matched_q, tail_c)))
            || tail_c.trim_start_matches(prefix_boundary).is_empty()
        {
            return None;
        }
    }
    if tail_q.is_empty() {
        return Some(config.subtitle_score);
    }

    let ratio_q = matched_weight as f64 / (matched_weight + prefix_weight(tail_q)) as f64;
    if tail_c.is_empty()
        && ratio_q < config.min_parent_subtitle_coverage
        && (tail_q.trim_start().starts_with(subtitle_delimiter)
            || (cjk_subtitle(matched_q, tail_q) && !matched_q.contains(subtitle_delimiter)))
    {
        // Reject a series base even when a later search uses the shortened query.
        return Some(0.0);
    }
    let min_coverage = if title_letters(matched_q) >= config.min_extended_prefix_letters
        && matched_q
            .chars()
            .any(|ch| !ch.is_ascii() && ch.is_alphabetic() && !ch.is_numeric())
    {
        config.min_extended_prefix_coverage
    } else {
        config.min_coverage
    };
    if ratio_q < min_coverage {
        return None;
    }
    if tail_c.is_empty() {
        return Some(config.prefix_base_score + config.prefix_coverage_weight * ratio_q);
    }
    Some(
        config.cross_base_score
            + config.cross_coverage_weight * ratio_q
            + config.tail_overlap_weight * tail_overlap(tail_q, tail_c),
    )
}

pub(in crate::plugin::matcher) fn tail_overlap(tail_q: &str, tail_c: &str) -> f64 {
    fn tokens(tail: &str) -> HashSet<String> {
        let normalized = normalize_title(tail).to_lowercase();
        let mut tokens = HashSet::new();
        for mut word in normalized.split(|ch: char| !ch.is_alphanumeric()) {
            while let Some(first) = word.chars().next() {
                let ascii = first.is_ascii();
                let end = word
                    .find(|ch: char| ch.is_ascii() != ascii)
                    .unwrap_or(word.len());
                let (run, rest) = word.split_at(end);
                if ascii {
                    if run.len() >= 2 {
                        tokens.insert(run.to_owned());
                    }
                } else if run.len() == first.len_utf8() {
                    tokens.insert(run.to_owned());
                } else {
                    for (left, right) in run.chars().zip(run.chars().skip(1)) {
                        tokens.insert(String::from_iter([left, right]));
                    }
                }
                word = rest;
            }
        }
        tokens
    }

    let q = tokens(tail_q);
    let c = tokens(tail_c);
    if q.is_empty() || c.is_empty() {
        return 0.0;
    }
    2.0 * q.intersection(&c).count() as f64 / (q.len() + c.len()) as f64
}

pub(super) fn match_rejection(query: &str, score: f64) -> Option<&'static str> {
    let query = normalize_title(query);
    let config = &DEFAULT_MATCH_SCORING;
    if prefix_weight(&query) <= config.short_query_max
        || (query.is_ascii()
            && query.chars().filter(|ch| ch.is_alphanumeric()).count()
                <= config.short_ascii_query_max)
    {
        (score < config.short_query_threshold).then_some("short_query")
    } else {
        (score < config.threshold).then_some("low_confidence")
    }
}

pub(in crate::plugin::matcher) fn creator_context_matches(
    category_path: &[String],
    candidate: &SearchCandidate,
) -> bool {
    fn normalize(name: &str) -> String {
        let name = normalize_title(name).to_lowercase();
        let mut inner = name.as_str();
        while let Some(end) = edge_block_end(inner.char_indices(), false) {
            if end != inner.len() {
                break;
            }
            let open = inner.chars().next().unwrap();
            let close = inner.chars().next_back().unwrap();
            inner = inner[open.len_utf8()..end - close.len_utf8()].trim();
        }
        inner.to_owned()
    }

    let creators: Vec<_> = candidate
        .developers
        .iter()
        .chain(&candidate.publishers)
        .map(|name| normalize(name))
        .collect();
    let creator_tokens: Vec<Vec<_>> = creators
        .iter()
        .map(|creator| {
            creator
                .split(|ch: char| !ch.is_alphanumeric())
                .filter(|token| !token.is_empty())
                .collect()
        })
        .collect();
    let config = &DEFAULT_MATCH_SCORING;
    category_path.iter().any(|layer| {
        let layer = normalize(layer);
        if layer.chars().filter(|ch| !ch.is_whitespace()).count() >= config.min_creator_length
            && creators.contains(&layer)
        {
            return true;
        }

        let permits_contains = if layer.is_ascii() {
            layer.chars().any(|ch| ch.is_ascii_alphabetic())
                && layer
                    .chars()
                    .filter(|ch| ch.is_ascii_alphanumeric())
                    .count()
                    >= config.min_creator_contains_ascii
        } else {
            title_letters(&layer) >= config.min_creator_contains_cjk
        };
        if !permits_contains {
            return false;
        }

        let layer_tokens: Vec<_> = layer.split_whitespace().collect();
        creator_tokens.iter().any(|tokens| {
            tokens
                .windows(layer_tokens.len())
                .any(|window| window == layer_tokens)
        })
    })
}

pub(in crate::plugin) fn effective_score(
    query: &str,
    primary_query: &str,
    category_path: &[String],
    platform: Option<&str>,
    candidate: &SearchCandidate,
) -> (f64, bool) {
    let normalized_query = normalize_title(query);
    let normalized_primary = normalize_title(primary_query);
    let title_score = std::iter::once(&candidate.title)
        .chain(&candidate.aliases)
        .map(|name| {
            let normalized_name = normalize_title(name);
            if sequel_conflict(&normalized_query, &normalized_name)
                || (normalized_primary != normalized_query
                    && sequel_conflict(&normalized_primary, &normalized_name))
            {
                return 0.0;
            }
            let prefix_score = shared_core_prefix_score(primary_query, name);
            if prefix_score == Some(0.0) {
                return 0.0;
            }
            match_score(query, name).max(prefix_score.unwrap_or(0.0))
        })
        .fold(0.0, f64::max);
    let creator_match = title_score >= DEFAULT_MATCH_SCORING.creator_min_score
        && creator_context_matches(category_path, candidate);
    let score = title_score
        + if creator_match {
            DEFAULT_MATCH_SCORING.creator_bonus
        } else {
            0.0
        };
    if platform.is_some_and(|platform| {
        !candidate.platforms.is_empty()
            && !candidate
                .platforms
                .iter()
                .any(|id| id.eq_ignore_ascii_case(platform))
    }) {
        // Outweigh the creator bonus and the ambiguity margin for same-title candidates.
        ((score - 0.32).max(0.0), false)
    } else {
        (score, creator_match)
    }
}
