use std::collections::HashSet;

use unicode_normalization::UnicodeNormalization;

use crate::catalog;

use super::runtime::{PluginContext, PluginRuntime, SearchCandidate};
use super::{PluginManifest, ScoredCandidate};

struct MatchScoringConfig {
    threshold: f64,
    short_query_threshold: f64,
    short_query_max: usize,
    short_ascii_query_max: usize,
    min_ascii_prefix_length: usize,
    min_prefix_letters: usize,
    min_extended_prefix_letters: usize,
    min_coverage: f64,
    min_extended_prefix_coverage: f64,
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
    ambiguity_min_margin: f64,
    creator_min_score: f64,
    creator_bonus: f64,
    min_creator_length: usize,
    min_creator_contains_ascii: usize,
    min_creator_contains_cjk: usize,
}

const DEFAULT_MATCH_SCORING: MatchScoringConfig = MatchScoringConfig {
    threshold: 0.72,
    short_query_threshold: 0.92,
    short_query_max: 6,
    short_ascii_query_max: 8,
    min_ascii_prefix_length: 5,
    min_prefix_letters: 3,
    min_extended_prefix_letters: 6,
    min_coverage: 0.45,
    min_extended_prefix_coverage: 0.38,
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

fn clean_search_query(folder_name: &str) -> (String, bool) {
    let mut spaced = String::with_capacity(folder_name.len());
    let mut chars = folder_name.char_indices().peekable();
    let mut previous: Option<char> = None;
    while let Some((offset, ch)) = chars.next() {
        spaced.push(match (ch, previous, chars.peek()) {
            ('.', Some(left), Some(&(next, right)))
                if left.is_ascii_alphanumeric() && right.is_ascii_alphanumeric() =>
            {
                let decimal = left.is_ascii_digit() && right.is_ascii_digit();
                let initialism = left.is_ascii_alphabetic()
                    && right.is_ascii_alphabetic()
                    && !folder_name[..offset - 1].ends_with(|ch: char| ch.is_ascii_alphanumeric())
                    && !folder_name[next + 1..].starts_with(|ch: char| ch.is_ascii_alphanumeric());
                if decimal || initialism {
                    '.'
                } else {
                    ' '
                }
            }
            _ => ch,
        });
        previous = Some(ch);
    }
    let normalized = spaced
        .split(|ch: char| ch.is_whitespace() || ch == '_')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let mut title = normalized.as_str();
    let mut numeric_title = false;
    loop {
        let leading = edge_block_end(title.char_indices(), false)
            .map(|offset| (title[offset..].trim_start(), &title[..offset]));
        let trailing = edge_block_end(title.char_indices().rev(), true)
            .map(|offset| (title[..offset].trim_end(), &title[offset..]));
        if let Some((core, numeric)) =
            leading.into_iter().chain(trailing).find_map(|(core, tag)| {
                let letters = title_letters(core);
                if letters >= 2 {
                    return Some((core, false));
                }
                let mut content = tag.chars();
                content.next();
                content.next_back();
                let rom_tag = is_rom_tag(content.as_str());
                let numeric = rom_tag && digits(core);
                (rom_tag && (letters == 1 || numeric)).then_some((core, numeric))
            })
        {
            title = core;
            numeric_title = numeric;
        } else if let Some(core) = without_format_suffix(title) {
            title = core;
        } else {
            return (title.to_owned(), numeric_title);
        }
    }
}

fn title_letters(title: &str) -> usize {
    title
        .chars()
        .filter(|ch| ch.is_alphabetic() && !ch.is_numeric())
        .count()
}

fn edge_block_end(mut chars: impl Iterator<Item = (usize, char)>, reverse: bool) -> Option<usize> {
    let brackets = |ch| match ch {
        '(' | ')' => Some(('(', ')')),
        '[' | ']' => Some(('[', ']')),
        '{' | '}' => Some(('{', '}')),
        '（' | '）' => Some(('（', '）')),
        '【' | '】' => Some(('【', '】')),
        _ => None,
    };
    let pair = |(open, close)| {
        if reverse {
            (close, open)
        } else {
            (open, close)
        }
    };
    let first = chars.next()?.1;
    let (open, close) = pair(brackets(first)?);
    if first != open {
        return None;
    }
    let mut expected = vec![close];
    for (offset, ch) in chars {
        if let Some((open, close)) = brackets(ch).map(pair) {
            if ch == open {
                expected.push(close);
            } else if expected.pop() != Some(ch) {
                return None;
            } else if expected.is_empty() {
                return Some(if reverse {
                    offset
                } else {
                    offset + ch.len_utf8()
                });
            }
        }
    }
    None
}

fn digits(part: &str) -> bool {
    !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit())
}

fn version(part: &str) -> bool {
    part.split('.').all(digits)
}

fn is_rom_region(part: &str) -> bool {
    [
        "usa",
        "japan",
        "europe",
        "world",
        "asia",
        "australia",
        "brazil",
        "canada",
        "china",
        "france",
        "germany",
        "hong kong",
        "italy",
        "korea",
        "netherlands",
        "russia",
        "spain",
        "sweden",
        "taiwan",
        "uk",
        "jpn",
        "eur",
        "pal",
    ]
    .contains(&part)
}

fn is_console_serial(word: &str) -> bool {
    let label_end = word.bytes().take_while(u8::is_ascii_alphabetic).count();
    let (label, number) = word.split_at(label_end);
    let label = label.to_ascii_uppercase();
    let number = match label.as_str() {
        "CUSA" | "PPSA" => number,
        _ if label.len() == 4
            && matches!(&label[..2], "SC" | "SL" | "UC" | "UL" | "BC" | "BL" | "NP") =>
        {
            let Some(number) = number.strip_prefix('-') else {
                return false;
            };
            number
        }
        _ => return false,
    };
    number.len() == 5 && digits(number)
}

fn is_rom_tag(tag: &str) -> bool {
    let tag = tag.trim().to_ascii_lowercase();
    if matches!(
        tag.as_str(),
        "!" | "proto" | "beta" | "demo" | "sample" | "unl" | "base" | "upd" | "update" | "dlc"
    ) || tag.len() == 16
        && tag.starts_with("0100")
        && tag.bytes().all(|byte| byte.is_ascii_hexdigit())
        || is_console_serial(&tag)
        || tag.strip_prefix('v').is_some_and(version)
        || tag.strip_prefix("rev ").is_some_and(version)
        || ['b', 'o', 'h', 'f', 'p', 't']
            .iter()
            .any(|&mark| tag.strip_prefix(mark).is_some_and(digits))
        || tag
            .strip_prefix("t+")
            .or_else(|| tag.strip_prefix("t-"))
            .is_some_and(|lang| {
                (2..=3).contains(&lang.len()) && lang.bytes().all(|byte| byte.is_ascii_alphabetic())
            })
    {
        return true;
    }
    if let Some(disc) = tag
        .strip_prefix("disc ")
        .or_else(|| tag.strip_prefix("disk "))
    {
        return digits(disc) || disc.len() == 1 && disc.as_bytes()[0].is_ascii_alphabetic();
    }
    tag.split(',').all(|part| {
        let part = part.trim();
        is_rom_region(part)
            || [
                "en", "ja", "zh", "fr", "de", "es", "it", "nl", "pt", "ru", "ko", "sv", "no", "da",
                "fi", "pl", "cs", "hu",
            ]
            .contains(&part)
    })
}

fn without_format_suffix(title: &str) -> Option<&str> {
    let (prefix, word) = title.rsplit_once(' ')?;
    if is_console_serial(word) {
        return Some(prefix);
    }
    if let Some((platform, group)) = word.split_once('-') {
        let region = prefix.rsplit_once(' ').filter(|(_, region)| {
            region.bytes().all(|byte| byte.is_ascii_uppercase())
                && is_rom_region(&region.to_ascii_lowercase())
        });
        if ([
            "NSW", "SWITCH", "PSP", "PS1", "PS2", "PS3", "PS4", "PS5", "PSV", "NDS", "3DS", "GBA",
            "WII", "WIIU", "XBOX", "X360",
        ]
        .contains(&platform)
            || is_rom_region(&platform.to_ascii_lowercase())
                && platform.bytes().all(|byte| byte.is_ascii_uppercase()))
            && group.len() >= 2
            && group.as_bytes()[0].is_ascii_uppercase()
            && group.bytes().all(|byte| byte.is_ascii_alphanumeric())
            && (region.is_some() || group.bytes().all(|byte| !byte.is_ascii_lowercase()))
        {
            return Some(region.map_or(prefix, |(core, _)| core));
        }
    }
    let release_version = |part: &str| {
        let number = part
            .rsplit_once('-')
            .filter(|(_, group)| {
                group.len() >= 2
                    && group
                        .bytes()
                        .all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit())
                    && group.bytes().any(|ch| ch.is_ascii_uppercase())
            })
            .map_or(part, |(number, _)| number);
        version(number)
    };

    let label_end = word.bytes().take_while(u8::is_ascii_alphabetic).count();
    let (label, number) = word.split_at(label_end);
    if (label.len() == 2 && number.len() >= 5 && digits(number))
        || (["v", "ver", "version"]
            .iter()
            .any(|part| label.eq_ignore_ascii_case(part))
            && release_version(number))
    {
        return Some(prefix);
    }

    let (core, label) = prefix.rsplit_once(' ')?;
    ((label.eq_ignore_ascii_case("version") && release_version(word))
        || (label.eq_ignore_ascii_case("build") && digits(word)))
    .then_some(core)
}

pub(super) struct ExplicitMatch<'a> {
    pub(super) manifest: &'a PluginManifest,
    pub(super) query: String,
    id: String,
}

pub(super) fn unique_embedded_id<'a>(
    raw: &str,
    manifests: impl IntoIterator<Item = &'a PluginManifest>,
) -> Option<ExplicitMatch<'a>> {
    let mut found: Option<ExplicitMatch<'_>> = None;
    for manifest in manifests {
        for (query, id) in manifest.embedded_ids(raw) {
            if let Some(previous) = &found {
                if previous.manifest.external_id_key != manifest.external_id_key
                    || previous.id != id
                {
                    return None;
                }
            } else {
                found = Some(ExplicitMatch {
                    manifest,
                    query,
                    id,
                });
            }
        }
    }
    found
}

pub(super) fn provider_queries<'a>(
    provider: &str,
    explicit: Option<&'a ExplicitMatch<'_>>,
    titles: &'a [String],
) -> Vec<(&'a str, Option<&'a str>)> {
    explicit
        .filter(|matched| matched.manifest.id == provider)
        .map(|matched| (matched.query.as_str(), Some(matched.id.as_str())))
        .into_iter()
        .chain(titles.iter().map(|query| (query.as_str(), None)))
        .collect()
}

pub(super) fn build_search_queries(folder_name: &str) -> Vec<String> {
    let raw_title = folder_name.trim();
    let (list_title, preserve_prefix) =
        without_rom_list_number(raw_title).unwrap_or((raw_title, false));
    let (title, numeric_title) = clean_search_query(list_title);
    let valid = |query: &str| {
        (title_letters(query) > 0 || numeric_title && digits(query)) && !catalog::hash_name(query)
    };
    if !valid(&title) {
        return Vec::new();
    }

    let mut queries = Vec::<String>::new();
    let mut push_query = |query: &str| {
        if valid(query) && !queries.iter().any(|seen| seen.eq_ignore_ascii_case(query)) {
            queries.push(query.to_owned());
        }
    };
    if preserve_prefix {
        push_query(&clean_search_query(raw_title).0);
    }
    let restored = restore_article(&title);
    let title = if let Some((full, main)) = &restored {
        push_query(full);
        push_query(main);
        full
    } else {
        push_query(&title);
        &title
    };
    if let Some((main, _)) = title.split_once(" + ") {
        push_query(main);
    }
    if let Some((offset, separator)) = title
        .match_indices([':', '：'])
        .chain(title.match_indices(" - "))
        .min_by_key(|(offset, _)| *offset)
    {
        let main = title[..offset].trim_end();
        let subtitle = title[offset + separator.len()..].trim_start();
        if title_letters(main) >= DEFAULT_MATCH_SCORING.min_prefix_letters
            && title_letters(subtitle) > 0
            && !starts_with_sequel_number(&subtitle.nfkc().collect::<String>())
        {
            push_query(main);
        }
    }
    if let Some((offset, delimiter)) = title
        .char_indices()
        .find(|(_, ch)| matches!(ch, '～' | '~'))
    {
        let main = title[..offset].trim_end();
        let subtitle = &title[offset + delimiter.len_utf8()..];
        if title_letters(main) >= DEFAULT_MATCH_SCORING.min_prefix_letters
            && subtitle
                .match_indices(delimiter)
                .any(|(offset, _)| !subtitle[..offset].trim().is_empty())
        {
            push_query(main);
        }
    }

    let original = folder_name.trim();
    if original.contains('_')
        && original
            .split(|ch: char| ch.is_whitespace() || ch == '_')
            .filter(|part| !part.is_empty())
            .eq(title.split_whitespace())
    {
        push_query(original);
    }
    queries
}

fn without_rom_list_number(title: &str) -> Option<(&str, bool)> {
    let number = title.strip_prefix('#').unwrap_or(title);
    let len = number.bytes().take_while(u8::is_ascii_digit).count();
    if len == 0 || !(title.starts_with('#') || number.starts_with('0') || len == 4) {
        return None;
    }
    let core = number[len..].trim_start().strip_prefix(['-', '.', '_'])?;
    if !core.starts_with(char::is_whitespace) || core.trim_start().is_empty() {
        return None;
    }
    let preserve = !title.starts_with('#')
        && len == 4
        && (number.starts_with("19") || number.starts_with("20"));
    Some((core.trim_start(), preserve))
}

fn restore_article(title: &str) -> Option<(String, String)> {
    let (name, tail) = title.split_once(',')?;
    if name.contains(['-', ':']) || name.trim().is_empty() {
        return None;
    }
    let tail = tail.trim_start();
    let (article, subtitle) = tail.find(['-', ':']).map_or((tail, ""), |offset| {
        (tail[..offset].trim_end(), tail[offset..].trim_end())
    });
    if !matches!(article, "The" | "A" | "An") || subtitle.len() == 1 {
        return None;
    }
    let main = format!("{article} {}", name.trim_end());
    let full = match subtitle.split_at_checked(1) {
        Some(("-", rest)) => format!("{main} - {}", rest.trim_start()),
        Some((":", rest)) => format!("{main}: {}", rest.trim_start()),
        _ => main.clone(),
    };
    Some((full, main))
}

pub fn match_score(query: &str, candidate_title: &str) -> f64 {
    fn normalize(title: &str) -> Vec<char> {
        title
            .nfkc()
            .filter(|ch| ch.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    }
    let query = normalize(query);
    let title = normalize(candidate_title);
    let length = query.len().max(title.len());
    if length == 0 {
        return 0.0;
    }
    if query == title {
        return 1.0;
    }
    let mut distances: Vec<_> = (0..=title.len()).collect();
    for (i, query_char) in query.iter().enumerate() {
        let mut diagonal = distances[0];
        distances[0] = i + 1;
        for (j, title_char) in title.iter().enumerate() {
            let above = distances[j + 1];
            distances[j + 1] =
                (diagonal + usize::from(query_char != title_char)).min(above.min(distances[j]) + 1);
            diagonal = above;
        }
    }
    1.0 - distances[title.len()] as f64 / length as f64
}

fn normalize_title(title: &str) -> String {
    title
        .nfkc()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn prefix_boundary(ch: char) -> bool {
    ch.is_whitespace()
        || ch.is_ascii_punctuation()
        || matches!(
            ch,
            '【' | '】' | '「' | '」' | '・' | '。' | '、' | '–' | '—' | '…'
        )
}

fn starts_with_sequel_number(tail: &str) -> bool {
    let tail = tail.trim_start_matches(prefix_boundary);
    if tail.starts_with(char::is_numeric) {
        return true;
    }
    let numeral = tail.split(prefix_boundary).next().unwrap_or_default();
    // Preserve case to distinguish Roman numerals from words such as Mix.
    // A bare I is ambiguous with the English pronoun.
    if numeral.is_empty() || numeral == "I" {
        return false;
    }

    let mut rest = numeral.trim_start_matches('M');
    for (one, five, four, nine) in [
        ('C', 'D', "CD", "CM"),
        ('X', 'L', "XL", "XC"),
        ('I', 'V', "IV", "IX"),
    ] {
        if let Some(suffix) = rest.strip_prefix(nine).or_else(|| rest.strip_prefix(four)) {
            rest = suffix;
        } else {
            rest = rest.strip_prefix(five).unwrap_or(rest);
            for _ in 0..3 {
                if let Some(suffix) = rest.strip_prefix(one) {
                    rest = suffix;
                }
            }
        }
    }
    rest.is_empty()
}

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

fn prefix_weight(title: &str) -> usize {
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

fn shared_core_prefix_score(primary_query: &str, candidate_name: &str) -> Option<f64> {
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
    if !tail_c.is_empty()
        && (!tail_c
            .trim_start()
            .starts_with(['-', ':', '~', '～', '—', '–', '(', '[', '【', '「'])
            || tail_c.trim_start_matches(prefix_boundary).is_empty())
    {
        return None;
    }
    if tail_q.is_empty() {
        return Some(config.subtitle_score);
    }

    let ratio_q = matched_weight as f64 / (matched_weight + prefix_weight(tail_q)) as f64;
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

fn tail_overlap(tail_q: &str, tail_c: &str) -> f64 {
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

fn match_rejection(query: &str, score: f64) -> Option<&'static str> {
    let query = normalize_title(query);
    let length = query.chars().filter(|ch| ch.is_alphanumeric()).count();
    let config = &DEFAULT_MATCH_SCORING;
    if length <= config.short_query_max
        || (query.is_ascii() && length <= config.short_ascii_query_max)
    {
        (score < config.short_query_threshold).then_some("short_query")
    } else {
        (score < config.threshold).then_some("low_confidence")
    }
}

fn creator_context_matches(category_path: &[String], candidate: &SearchCandidate) -> bool {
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

pub(super) fn effective_score(
    query: &str,
    primary_query: &str,
    category_path: &[String],
    platform: Option<&str>,
    candidate: &SearchCandidate,
) -> (f64, bool) {
    let title_score = std::iter::once(&candidate.title)
        .chain(&candidate.aliases)
        .map(|name| {
            match_score(query, name)
                .max(shared_core_prefix_score(primary_query, name).unwrap_or(0.0))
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

pub(super) async fn search_best(
    provider: &str,
    runtime: &PluginRuntime,
    ctx: &PluginContext,
    queries: &[(&str, Option<&str>)],
    category_path: &[String],
    scored: &mut Vec<ScoredCandidate>,
) -> Result<Option<usize>, String> {
    let Some(&(primary_query, _)) = queries.first() else {
        return Ok(None);
    };
    for &(query, explicit_id) in queries {
        let start = scored.len();
        for candidate in runtime.call_search(ctx, query).await? {
            let (mut score, creator_match) = effective_score(
                query,
                primary_query,
                category_path,
                ctx.platform.as_deref(),
                &candidate,
            );
            let explicit = explicit_id.is_some_and(|id| id.eq_ignore_ascii_case(&candidate.id));
            let mut rejection = if explicit || creator_match {
                None
            } else {
                match_rejection(query, score)
            };
            if explicit {
                score = score.max(1.0);
            }
            if candidate.id.trim().is_empty() || candidate.title.trim().is_empty() {
                rejection = Some("invalid_candidate");
            }
            scored.push(ScoredCandidate {
                provider: provider.into(),
                query: query.to_owned(),
                external_id: candidate.id,
                title: candidate.title,
                score,
                accepted: false,
                rejection,
            });
        }
        let mut ranked: Vec<_> = (start..scored.len())
            .filter(|&index| scored[index].rejection.is_none())
            .collect();
        ranked.sort_by(|&a, &b| {
            scored[b]
                .score
                .total_cmp(&scored[a].score)
                .then_with(|| scored[a].external_id.cmp(&scored[b].external_id))
        });
        let Some((&best, rest)) = ranked.split_first() else {
            continue;
        };
        let best_score = scored[best].score;
        let margin = DEFAULT_MATCH_SCORING.ambiguity_min_margin;
        let explicit =
            explicit_id.is_some_and(|id| id.eq_ignore_ascii_case(&scored[best].external_id));
        let ambiguous = !explicit
            && rest
                .iter()
                .find(|&&index| scored[index].external_id != scored[best].external_id)
                .is_some_and(|&second| best_score - scored[second].score < margin);
        if ambiguous {
            for index in ranked {
                let candidate = &mut scored[index];
                candidate.rejection = Some(if best_score - candidate.score < margin {
                    "ambiguous_match"
                } else {
                    "lower_rank"
                });
            }
            return Ok(None);
        }

        scored[best].accepted = true;
        for &index in rest {
            scored[index].rejection = Some("lower_rank");
        }
        return Ok(Some(best));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugin::manifest::PluginManifest;
    use crate::plugin::settings::NetworkSettings;
    use serde_json::json;

    #[test]
    fn scene_dots_and_version_suffixes_keep_title_punctuation() {
        for (folder, title) in [
            ("Game.Name.v1.0-CODEX", "Game Name"),
            ("Game.Name.Version.1.2.3-GROUP", "Game Name"),
            ("Game Name v1.0", "Game Name"),
            ("Game.Name.2.5", "Game Name 2.5"),
            ("Game.2.5.Name", "Game 2.5 Name"),
            ("S.T.A.L.K.E.R. 2", "S.T.A.L.K.E.R. 2"),
            ("Game Name 2.5", "Game Name 2.5"),
        ] {
            assert_eq!(clean_search_query(folder).0, title, "{folder}");
        }
    }

    #[test]
    fn queries_fall_back_to_the_title_before_a_subtitle() {
        for title in [
            "Game Name : Subtitle",
            "Game Name:Subtitle",
            "Game Name - Subtitle",
        ] {
            assert_eq!(build_search_queries(title), [title, "Game Name"]);
        }
        for title in ["Game Name: II", "Game Name - 2", "Game Name -", "Game-Name"] {
            assert_eq!(build_search_queries(title), [title]);
        }
    }

    #[test]
    fn rom_queries_strip_numbers_and_metadata_and_restore_articles() {
        for (folder, expected) in [
            ("0045 - Castlevania", vec!["Castlevania"]),
            ("#123 - Metroid", vec!["Metroid"]),
            ("2345_ Pokemon", vec!["Pokemon"]),
            ("2345. Pokemon", vec!["Pokemon"]),
            (
                "1943 - The Battle of Midway",
                vec!["1943 - The Battle of Midway", "The Battle of Midway"],
            ),
            (
                "Legend of Zelda, The - The Minish Cap",
                vec![
                    "The Legend of Zelda - The Minish Cap",
                    "The Legend of Zelda",
                ],
            ),
            (
                "Adventure, An: Story",
                vec!["An Adventure: Story", "An Adventure"],
            ),
            ("零 (Japan)", vec!["零"]),
            ("D (USA)", vec!["D"]),
            ("D (USA) (Disc 1)", vec!["D"]),
            ("1942 (USA)", vec!["1942"]),
            ("1942 {En,Ja,Zh} (Disk A) (Rev 1) (Proto)", vec!["1942"]),
            ("D [0100F2C0115B6000][v0][BASE]", vec!["D"]),
            ("D [v65536][UPD]", vec!["D"]),
            ("D [!][b1][T+Chi][T-En]", vec!["D"]),
            ("D [SLPS-01234]", vec!["D"]),
            ("D (Unknown)", vec!["D (Unknown)"]),
            ("1942 (Unknown)", vec!["1942 (Unknown)"]),
            ("Game SCUS-97113", vec!["Game"]),
            ("Game ULJS-00001", vec!["Game"]),
            ("Game BLJM-60001", vec!["Game"]),
            ("Game CUSA00473", vec!["Game"]),
            ("Game NSW-VENOM", vec!["Game"]),
            ("Game JPN PSP-Caravan", vec!["Game"]),
            ("Game PSP-Caravan", vec!["Game PSP-Caravan"]),
        ] {
            assert_eq!(build_search_queries(folder), expected, "{folder}");
        }
    }

    #[test]
    fn platform_scoring_preserves_legacy_scores_without_platform_context() {
        let mut candidate: SearchCandidate = serde_json::from_value(json!({
            "id": "legacy",
            "title": "Game",
            "developers": ["Studio"],
        }))
        .unwrap();
        let category_path = ["Studio".into()];
        let score = |platform, candidate: &SearchCandidate| {
            effective_score("Game", "Game", &category_path, platform, candidate)
        };
        assert_eq!(score(Some("switch"), &candidate), (1.25, true));
        candidate.platforms = vec!["SWITCH".into()];
        assert_eq!(score(None, &candidate), (1.25, true));
        assert_eq!(score(Some("switch"), &candidate), (1.25, true));
        assert_eq!(score(Some("ps2"), &candidate), (1.25 - 0.32, false));
    }

    #[test]
    fn sequel_detection_distinguishes_roman_numerals_from_words() {
        for word in ["Mix", "Div", "Liv", "Civil", "I", "mix", "div", "liv"] {
            assert!(!starts_with_sequel_number(word), "{word}");
            assert!(
                shared_core_prefix_score(&format!("Long Title {word}"), "Long Title").is_some()
            );
            assert_eq!(
                shared_core_prefix_score("Long Title", &format!("Long Title: {word}")),
                Some(0.90)
            );
        }
        for number in ["II", "IV", "VI", "XII", "2", "3rd"] {
            assert!(starts_with_sequel_number(number), "{number}");
            assert_eq!(
                shared_core_prefix_score(&format!("Long Title {number}"), "Long Title"),
                None
            );
            assert_eq!(
                shared_core_prefix_score("Long Title", &format!("Long Title: {number}")),
                None
            );
        }
        assert_eq!(
            shared_core_prefix_score("Long Title: Ⅳ", "Long Title"),
            None
        );
    }

    #[test]
    fn nfkc_normalizes_compatibility_characters_and_composes_accents() {
        assert_eq!(
            normalize_title("ｶﾞｰﾃﾞﾝ　ﾊﾟｰｸ： Ｃａｆｅ\u{301} Ⅳ"),
            "ガーデン パーク: Café IV"
        );
        for (left, right) in [
            ("ｶﾞｰﾃﾞﾝ　ﾊﾟｰｸ", "ガーデン パーク"),
            ("ＨＡＤＥＳ：Ⅳ", "Hades: IV"),
            ("Cafe\u{301}", "Café"),
        ] {
            assert_eq!(match_score(left, right), 1.0, "{left}");
        }
        assert_eq!(
            shared_core_prefix_score("Café Noir", "Cafe\u{301} Noir：異聞"),
            Some(0.90)
        );
    }

    #[test]
    fn prefix_coverage_counts_cjk_characters_twice() {
        assert_eq!(prefix_weight("幻想録"), 6);
        assert_eq!(prefix_weight("Story"), 5);
        let score = shared_core_prefix_score("幻想録 Story", "幻想録").unwrap();
        assert_eq!(score, 0.84 + 0.14 * (6.0 / 11.0));
        assert_eq!(
            shared_core_prefix_score("Story 幻想録", "Story"),
            Some(0.84 + 0.14 * (5.0 / 11.0))
        );
        assert_eq!(shared_core_prefix_score("Story 幻想物語", "Story"), None);
    }

    #[test]
    fn cleans_structural_metadata_and_format_suffixes() {
        for (folder, query) in [
            (
                "(18禁ゲーム) [140926] [エレクトリップ] 标题 (iso+rr)",
                "标题",
            ),
            ("【(tag)】 Full__Title [(nested)]", "Full Title"),
            ("Maggot baits（マゴット ベイツ）", "Maggot baits"),
            ("Game v2.3.1 (2025-09-10)", "Game"),
            ("Game v1.0", "Game"),
            ("Game Ver1.0", "Game"),
            ("Game Version 1.0", "Game"),
            ("Game Build 1200", "Game"),
            ("Game ZZ12345", "Game"),
            ("Game Z12345", "Game Z12345"),
            ("Game 2", "Game 2"),
            ("[Title]", "[Title]"),
            ("【(Title)】", "【(Title)】"),
            ("[Tag] X", "[Tag] X"),
            ("X（注記）", "X（注記）"),
            ("Game [broken)", "Game [broken)"),
            ("Game (Part) Story", "Game (Part) Story"),
        ] {
            assert_eq!(clean_search_query(folder).0, query, "{folder}");
        }
        assert_eq!(match_score("Hades", "Hades"), 1.0);
        assert_eq!(match_score("HADES II", "Hades-II!"), 1.0);
        assert_eq!(match_score("空の軌跡", "空の軌跡！"), 1.0);
        assert_eq!(match_score("!!!", ""), 0.0);
        assert!(match_score("Ever 17", "Ever 18") >= DEFAULT_MATCH_SCORING.threshold);
        assert!(match_score("Hades II", "Ever17") < DEFAULT_MATCH_SCORING.threshold);
    }

    #[test]
    fn plans_queries_from_title_structure() {
        for (folder, expected) in [
            ("A + B", vec!["A + B", "A"]),
            (
                "主标题～副标题～ 任意未知后缀",
                vec!["主标题～副标题～ 任意未知后缀", "主标题"],
            ),
            (
                "対魔忍アサギ2～淫謀の東京キングダム～完全版",
                vec![
                    "対魔忍アサギ2～淫謀の東京キングダム～完全版",
                    "対魔忍アサギ2",
                ],
            ),
            (
                "Game ~A Story~ Extra + Add-on",
                vec![
                    "Game ~A Story~ Extra + Add-on",
                    "Game ~A Story~ Extra",
                    "Game",
                ],
            ),
            ("Game ~A Story~", vec!["Game ~A Story~", "Game"]),
            ("Game ~A Story", vec!["Game ~A Story"]),
            ("A～A Story～", vec!["A～A Story～"]),
            ("A12～A Story～", vec!["A12～A Story～"]),
            (
                "Game_Name ~A Story~",
                vec!["Game Name ~A Story~", "Game Name", "Game_Name ~A Story~"],
            ),
            (
                "Game ~Story~ + Extra",
                vec!["Game ~Story~ + Extra", "Game ~Story~", "Game"],
            ),
            ("Game__Name [tag]", vec!["Game Name"]),
            ("Maggot baits（マゴット ベイツ）", vec!["Maggot baits"]),
            ("[Title]", vec!["[Title]"]),
            ("v24653", vec!["v24653"]),
            ("patch", vec!["patch"]),
            ("安装介质", vec!["安装介质"]),
        ] {
            assert_eq!(build_search_queries(folder), expected, "{folder}");
        }
        for folder in [
            "",
            "011603",
            "１２３",
            "[140926] !!!",
            "Ⅻ",
            "7c71272b5171acf4c4d5342d1c73d8b9",
            &"ab".repeat(20),
            &"ab".repeat(32),
        ] {
            assert!(build_search_queries(folder).is_empty(), "{folder}");
        }
    }

    #[test]
    fn prefix_coverage_aligns_different_internal_spacing() {
        let primary = "裏教師～背徳の淫悦授業～ インモラルエディション";
        let score = shared_core_prefix_score(primary, "裏教師 ～背徳の淫悦授業～").unwrap();
        assert_eq!(
            Some(score),
            shared_core_prefix_score(primary, "裏教師～背徳の淫悦授業～")
        );
        assert_eq!(
            shared_core_prefix_score(
                "裏教師～背徳の淫悦授業～追加内容",
                "裏教師 ～背徳の淫悦授業～"
            ),
            None
        );

        let score = shared_core_prefix_score(
            "牝教師 ～淫辱の教室～ 追加収録と 未公開資料の同梱版",
            "牝教師～淫辱の教室～",
        )
        .unwrap();
        assert!((0.84 + 0.14 * 0.38..0.84 + 0.14 * 0.45).contains(&score));
        assert_eq!(
            shared_core_prefix_score("ABCDEF 未公開資料の同梱版", "ABCDEF"),
            None
        );
        assert_eq!(
            shared_core_prefix_score("幻想物語 未公開資料の同梱版", "幻想物語"),
            None
        );
    }

    #[test]
    fn prefix_coverage_requires_a_complete_title_and_rejects_sequel_numbers() {
        for (primary, title) in [
            ("Ｌｏｎｇ　 Ｔｉｔｌｅ： إصدار خاص", "long title"),
            ("ｶﾞｰﾃﾞﾝ　未知", "ガーデン"),
            ("幻想世界完整作品名 任意未知发行后缀", "幻想世界完整作品名"),
            (
                "Long Official Title: Невідомий додаток",
                "Long Official Title",
            ),
            ("Long Title: Civil", "Long Title"),
        ] {
            let score = shared_core_prefix_score(primary, title).unwrap();
            assert!((0.90..0.98).contains(&score), "{primary}: {score}");
        }
        for (primary, title) in [
            ("裏教師2", "裏教師"),
            ("裏教師 2", "裏教師"),
            ("裏教師 II", "裏教師"),
            ("裏 教師 2", "裏教師"),
            ("裏教師 II", "裏 教師"),
            ("裏教師 III～副題～", "裏教師"),
            ("裏教師　ＩＶ", "裏教師"),
            ("裏教師 V: 補足", "裏教師"),
            ("裏教師 VI", "裏教師"),
            ("裏教師 ２", "裏教師"),
            ("裏教師追加内容", "裏教師"),
            ("ABCD Unknown", "ABCD"),
            ("作品 未知", "作品"),
            ("Title a very long unrelated suffix", "Title"),
            ("UKIE", "Yukie"),
        ] {
            assert_eq!(shared_core_prefix_score(primary, title), None, "{primary}");
        }

        let primary = "牝教師2 ～淫従の螺旋～ 任意後綴";
        assert_eq!(shared_core_prefix_score(primary, "牝教師"), None);
        assert!(
            shared_core_prefix_score(primary, "牝教師2 ～淫従の螺旋～").unwrap()
                > shared_core_prefix_score(primary, "牝教師2 ～淫従の螺旋").unwrap_or_default()
        );
        let primary = "Long Official Title: Subtitle Unknown";
        assert!(
            shared_core_prefix_score(primary, "Long Official Title: Subtitle").unwrap()
                > shared_core_prefix_score(primary, "Long Official Title").unwrap()
        );

        let score = shared_core_prefix_score("堕ちる人妻 Animation", "堕ちる人妻").unwrap();
        assert!((score - (0.84 + 0.14 * (10.0 / 19.0))).abs() < 1e-12);
        assert_eq!(
            shared_core_prefix_score("堕ちる人妻 Complete Edition", "堕ちる人妻"),
            None
        );
        assert_eq!(
            shared_core_prefix_score("恋する A Very Long Unrelated English Suffix", "恋する"),
            None
        );
    }

    #[tokio::test]
    async fn rejects_short_fuzzy_matches_and_scores_fallback_with_primary_query() {
        assert_eq!(match_rejection("UKIE", 0.80), Some("short_query"));
        let manifest =
            PluginManifest::parse(include_str!("../../../plugins/vndb/plugin.toml"), None).unwrap();
        let runtime = PluginRuntime::new(
            &manifest,
            r#"return {search = function(_, query)
                if query == "UKIE" then
                    return {{id = "v1", title = "Yukie", confidence = 1, developers = {"Studio"}}}
                end
                if query == "妻蜜ねぶり" then
                    return {{id = "v2", title = "Localized title", aliases = {"妻蜜ねぶり～蒸れた柔肌に恋して…～"}}}
                end
                return {}
            end}"#
                .into(),
            &NetworkSettings::default(),
        )
        .unwrap();
        let mut candidates = Vec::new();
        let ctx = PluginContext::default();
        assert_eq!(
            search_best(
                "vndb",
                &runtime,
                &ctx,
                &[("UKIE", None)],
                &[],
                &mut candidates
            )
            .await
            .unwrap(),
            None
        );
        assert_eq!(candidates[0].score, 0.8);
        assert_eq!(candidates[0].rejection, Some("short_query"));
        let matched = search_best(
            "vndb",
            &runtime,
            &ctx,
            &[("UKIE", None)],
            &["Studio".into()],
            &mut candidates,
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(candidates[matched].score, 1.05);
        assert!(candidates[matched].accepted);
        let queries = build_search_queries("妻蜜ねぶり～蒸れた柔肌に恋して…～ 任意后缀");
        let queries: Vec<_> = queries.iter().map(|query| (query.as_str(), None)).collect();
        let matched = search_best("vndb", &runtime, &ctx, &queries, &[], &mut candidates)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(candidates[matched].query, "妻蜜ねぶり");
        let score = candidates[matched].score;
        assert!((0.92..0.98).contains(&score));
        assert!(candidates[matched].accepted);
    }

    #[tokio::test]
    async fn search_best_rejects_close_competitors_unless_the_winner_has_an_explicit_id() {
        let manifest =
            PluginManifest::parse(include_str!("../../../plugins/vndb/plugin.toml"), None).unwrap();
        let runtime = PluginRuntime::new(
            &manifest,
            r#"return {search = function(_, query)
                assert(query == "The Longest Adventure Story")
                return {
                    {id = "v2", title = query, developers = {"Adventure Studio"}},
                    {id = "v1", title = query},
                    {id = "v3", title = "The Longest Adventure Storz"},
                    {id = "v4", title = query .. ": Special Edition"},
                    {id = "v5", title = "Unrelated"}
                }
            end}"#
                .into(),
            &NetworkSettings::default(),
        )
        .unwrap();
        let query = "The Longest Adventure Story";
        let ctx = PluginContext::default();

        for (explicit_id, category_path, expected_id, expected_rejections) in [
            (
                None,
                vec![],
                None,
                [
                    Some("ambiguous_match"),
                    Some("ambiguous_match"),
                    Some("ambiguous_match"),
                    Some("lower_rank"),
                    Some("low_confidence"),
                ],
            ),
            (
                Some("V1"),
                vec![],
                Some("v1"),
                [
                    Some("lower_rank"),
                    None,
                    Some("lower_rank"),
                    Some("lower_rank"),
                    Some("low_confidence"),
                ],
            ),
            (
                None,
                vec!["Adventure".into()],
                Some("v2"),
                [
                    None,
                    Some("lower_rank"),
                    Some("lower_rank"),
                    Some("lower_rank"),
                    Some("low_confidence"),
                ],
            ),
        ] {
            let mut candidates = Vec::new();
            let matched = search_best(
                "vndb",
                &runtime,
                &ctx,
                &[(query, explicit_id), ("Fallback", None)],
                &category_path,
                &mut candidates,
            )
            .await
            .unwrap();
            assert_eq!(
                matched.map(|i| candidates[i].external_id.as_str()),
                expected_id
            );
            assert_eq!(candidates.len(), expected_rejections.len());
            for (i, (candidate, rejection)) in
                candidates.iter().zip(expected_rejections).enumerate()
            {
                assert_eq!(candidate.rejection, rejection, "{}", candidate.external_id);
                assert_eq!(candidate.accepted, matched == Some(i));
            }
        }
    }

    #[tokio::test]
    async fn search_best_resolves_subtitle_competition_by_score() {
        let manifest =
            PluginManifest::parse(include_str!("../../../plugins/vndb/plugin.toml"), None).unwrap();
        let runtime = PluginRuntime::new(
            &manifest,
            r#"return {search = function(_, query)
                if query == "DISCIPLINE" then
                    return {
                        {id = "v1793", title = "Discipline LS", developers = {"Empress"}},
                        {id = "v114", title = "Discipline -The Record of a Crusade-", developers = {"Empress"}},
                        {id = "v31935", title = "Discipline", developers = {"Other"}},
                    }
                end
                if query == "陰陽騎士トワコ FanDisc" then
                    return {
                        {id = "v13015", title = "陰陽騎士トワコ～蛇神の淫魔調教～"},
                        {id = "v2", title = "陰陽騎士トワコ～FanDisc～"},
                    }
                end
                assert(query == "陰陽騎士トワコ Animation")
                return {
                    {id = "v13015", title = "陰陽騎士トワコ～蛇神の淫魔調教～", developers = {"Black Lilith"}},
                    {id = "v99999", title = "陰陽騎士トワコ～外伝～", developers = {"Black Lilith"}},
                }
            end}"#
                .into(),
            &NetworkSettings::default(),
        )
        .unwrap();
        let ctx = PluginContext::default();
        let mut candidates = Vec::new();
        let matched = search_best(
            "vndb",
            &runtime,
            &ctx,
            &[("DISCIPLINE", None)],
            &["Empress".into()],
            &mut candidates,
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(candidates[matched].external_id, "v114");
        assert_eq!(candidates.len(), 3);
        for (candidate, expected) in candidates.iter().zip([1.0 - 2.0 / 12.0 + 0.25, 1.15, 1.0]) {
            assert!(
                (candidate.score - expected).abs() < 1e-12,
                "{}",
                candidate.external_id
            );
        }

        candidates.clear();
        let matched = search_best(
            "vndb",
            &runtime,
            &ctx,
            &[("陰陽騎士トワコ FanDisc", None)],
            &[],
            &mut candidates,
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(candidates[matched].external_id, "v2");

        candidates.clear();
        assert_eq!(
            search_best(
                "vndb",
                &runtime,
                &ctx,
                &[("陰陽騎士トワコ Animation", None)],
                &["GAL".into(), "Lilith".into()],
                &mut candidates,
            )
            .await
            .unwrap(),
            None
        );
        assert_eq!(candidates.len(), 2);
        for candidate in candidates {
            let expected = 0.76 + 0.10 * (14.0 / 23.0) + 0.25;
            assert!(
                (candidate.score - expected).abs() < 1e-12,
                "{}",
                candidate.external_id
            );
            assert_eq!(candidate.rejection, Some("ambiguous_match"));
            assert!(!candidate.accepted);
        }
    }

    #[test]
    fn subtitle_prefix_requires_a_delimiter_a_full_title_and_a_non_sequel() {
        for name in [
            "Discipline -The Record of a Crusade-",
            "ＤＩＳＣＩＰＬＩＮＥ：The Record of a Crusade",
            "Discipline【The Record of a Crusade】",
        ] {
            assert_eq!(shared_core_prefix_score("Discipline", name), Some(0.90));
        }
        for (query, name) in [
            ("Discipline", "Discipline LS"),
            ("Discipline", "Disciplines - A Story"),
            ("Long Game", "Long Game 2"),
            ("Long Game", "Long Game II"),
            ("Long Game", "Long Game - 2"),
            ("Long Game", "Long Game: (II)"),
            ("Long Title", "Long Title: II"),
            ("Game", "Game 2"),
            ("Game", "Game II"),
            ("Game", "Game: A Story"),
            ("物語", "物語：異聞"),
        ] {
            assert_eq!(shared_core_prefix_score(query, name), None, "{name}");
        }
        assert_eq!(
            shared_core_prefix_score("幻想録", "幻想録 ～異聞～"),
            Some(0.90)
        );
        assert_eq!(
            shared_core_prefix_score("幻想録", "幻想録「異聞」"),
            Some(0.90)
        );
    }

    #[test]
    fn shared_prefix_scores_cross_subtitles() {
        for (primary, candidate, expected) in [
            (
                "陰陽騎士トワコ Animation",
                "陰陽騎士トワコ～蛇神の淫魔調教～",
                0.76 + 0.10 * (14.0 / 23.0),
            ),
            ("Sekiro Repack", "Sekiro: Shadows Die Twice", 0.81),
            ("Control Ultimate", "Control: Ultimate Edition", 0.86),
        ] {
            let score = shared_core_prefix_score(primary, candidate).unwrap();
            assert!((score - expected).abs() < 1e-12, "{primary}: {score}");
            let result = serde_json::from_value(json!({
                "id": "v1", "title": "Localized title", "aliases": [candidate]
            }))
            .unwrap();
            assert_eq!(
                effective_score("Fallback", primary, &[], None, &result),
                (score, false)
            );
        }

        let query = "陰陽騎士トワコ Animation";
        let candidate = serde_json::from_value(json!({
            "id": "v13015",
            "title": "陰陽騎士トワコ～蛇神の淫魔調教～",
            "developers": ["Black Lilith"]
        }))
        .unwrap();
        let (score, creator_match) = effective_score(
            query,
            query,
            &["GAL".into(), "Lilith".into()],
            None,
            &candidate,
        );
        assert!((score - (0.76 + 0.10 * (14.0 / 23.0) + 0.25)).abs() < 1e-12);
        assert!(creator_match);
        assert_eq!(match_rejection(query, score - 0.25), None);
    }

    #[test]
    fn shared_prefix_preserves_opening_delimiters_and_scores_tail_overlap() {
        for delimiter in [":", " -", "～"] {
            let primary = format!("Control{delimiter} Trials");
            let candidate = format!("Control{delimiter} Shadows");
            assert_eq!(shared_core_prefix_score(&primary, &candidate), Some(0.81));
        }

        let primary = "陰陽騎士トワコ FanDisc";
        let score = shared_core_prefix_score(primary, "陰陽騎士トワコ～FanDisc～").unwrap();
        let unrelated =
            shared_core_prefix_score(primary, "陰陽騎士トワコ～蛇神の淫魔調教～").unwrap();
        let no_overlap = 0.76 + 0.10 * (14.0 / 21.0);
        assert!((unrelated - no_overlap).abs() < 1e-12);
        assert!((score - (no_overlap + 0.08)).abs() < 1e-12);
        assert!(score - unrelated >= DEFAULT_MATCH_SCORING.ambiguity_min_margin);
        assert_eq!(
            tail_overlap(
                "ＥＤＩＴＩＯＮ edition 22東京都 猫 A",
                "edition 東京犬 猫 B 22"
            ),
            0.8
        );
        assert_eq!(tail_overlap("A : -", "A : -"), 0.0);
    }

    #[test]
    fn shared_prefix_rejects_short_cross_titles_and_sequel_numbers_on_either_side() {
        for (primary, candidate) in [
            ("Story A", "Story: The Beginning"),
            ("幻想録 未知", "幻想録：異聞"),
            ("物語 未知", "物語：異聞"),
            ("裏教師 2", "裏教師 ～副題～"),
            ("Long Title Animation", "Long Title 2 ～副題～"),
            ("Long Title: 2 Extra", "Long Title: Subtitle"),
            ("Long Title: Extra", "Long Title: (Ⅳ) Subtitle"),
            ("Long Title II Extra", "Long Title: 3 Subtitle"),
            ("Long Title Extra", "Long Title Subtitle"),
            ("Long Title Extra", "Long Title: -"),
        ] {
            assert_eq!(
                shared_core_prefix_score(primary, candidate),
                None,
                "{primary} / {candidate}"
            );
        }
    }

    #[test]
    fn shared_prefix_aligns_full_lowercase_expansions() {
        assert_eq!(shared_core_prefix_score("ＳＥＫＩ ＲＯ", "Sekiro"), None);
        assert_eq!(match_score("ＳＥＫＩ ＲＯ", "Sekiro"), 1.0);
        assert!(shared_core_prefix_score("Long Titlİ Extra", "Long Titli\u{307}").is_some());
        assert_eq!(
            shared_core_prefix_score("Long Titlİ Extra", "Long Titli"),
            None
        );
        assert_eq!(
            shared_core_prefix_score("Long Titli", "Long Titlİ: Extra"),
            None
        );
    }

    #[test]
    fn creator_context_matches_full_names_and_contiguous_tokens() {
        let candidate: SearchCandidate = serde_json::from_value(json!({
            "id":"v1", "title":"Yukie",
            "developers":["Empress", "A", "B C"],
            "publishers":["【 Ｓｏｍｅ　　Ｐｕｂｌｉｓｈｅｒ 】", "（ｅｍｐｒｅｓｓ）"]
        }))
        .unwrap();
        for layer in ["Empress", "［（ｅｍｐｒｅｓｓ）］", "sOmE   pUbLiShEr"] {
            assert!(creator_context_matches(
                &["Other".into(), layer.into()],
                &candidate
            ));
        }
        for layer in ["A", "(Ａ)", "B", "B   ", "Empress Works", "(Empress]"] {
            assert!(!creator_context_matches(&[layer.into()], &candidate));
        }
        assert_eq!(
            effective_score("UKIE", "UKIE", &["Empress".into()], None, &candidate),
            (1.05, true)
        );
        assert_eq!(
            effective_score(
                "Unrelated",
                "Unrelated",
                &["Empress".into()],
                None,
                &candidate
            ),
            (match_score("Unrelated", "Yukie"), false)
        );

        for (creator, layer, expected) in [
            ("Black Lilith", "Lilith", true),
            ("Key (Visual Arts)", "Key", true),
            ("Key (Visual Arts)", "Visual   Arts", true),
            ("Key (Visual Arts)", "Key Arts", false),
            ("ブラック・リリス", "リリス", true),
            ("ブラック・リリス", "ス", false),
            ("Party Soft", "Art", false),
            ("PC Games", "PC", false),
            ("2024 Studio", "2024", false),
            ("B C", "B", false),
            ("PC", "PC", true),
        ] {
            let candidate = serde_json::from_value(json!({
                "id": "v1", "title": "Yukie", "developers": [creator]
            }))
            .unwrap();
            assert_eq!(
                creator_context_matches(&[layer.into()], &candidate),
                expected,
                "{layer} / {creator}"
            );
        }
    }
}
