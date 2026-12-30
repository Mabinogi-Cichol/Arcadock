use unicode_normalization::UnicodeNormalization;

use crate::plugin::PluginManifest;

pub(super) fn clean_search_query(folder_name: &str) -> (String, bool) {
    clean_search_query_with_aliases(folder_name, &mut Vec::new())
}

pub(super) fn clean_search_query_with_aliases(
    folder_name: &str,
    aliases: &mut Vec<String>,
) -> (String, bool) {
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
            .map(|offset| (title[offset..].trim_start(), &title[..offset], false));
        let trailing = edge_block_end(title.char_indices().rev(), true)
            .map(|offset| (title[..offset].trim_end(), &title[offset..], true));
        if let Some((core, numeric)) =
            leading
                .into_iter()
                .chain(trailing)
                .find_map(|(core, tag, trailing)| {
                    let letters = title_letters(core);
                    let alias = trailing.then(|| parenthetical_alias(tag)).flatten();
                    if let Some(alias) = alias.filter(|_| letters >= 2 || is_chinese_title(core)) {
                        aliases.push(alias.to_owned());
                        return Some((core, false));
                    }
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
            if is_chinese_title(title) {
                aliases.reverse();
            } else {
                aliases.clear();
            }
            return (title.to_owned(), numeric_title);
        }
    }
}

fn is_han(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2A6DF
    )
}

fn is_chinese_title(title: &str) -> bool {
    title.chars().any(is_han)
        && !title.chars().any(|ch| {
            matches!(
                ch as u32,
                0x3040..=0x30FF | 0x31F0..=0x31FF | 0xAC00..=0xD7AF | 0xFF66..=0xFF9F
            )
        })
}

fn parenthetical_alias(block: &str) -> Option<&str> {
    let alias = match block.chars().next()? {
        '(' => block.strip_prefix('(')?.strip_suffix(')')?,
        '（' => block.strip_prefix('（')?.strip_suffix('）')?,
        _ => return None,
    }
    .trim();
    let format = alias.to_ascii_lowercase();
    let format = format.trim_start_matches('.');
    (title_letters(alias) >= 2
        && !is_rom_tag(alias)
        && !["汉化组", "漢化組", "字幕组", "字幕組"]
            .iter()
            .any(|suffix| alias.ends_with(suffix))
        && !matches!(
            format,
            "chs"
                | "cht"
                | "简体中文"
                | "繁体中文"
                | "繁體中文"
                | "日版"
                | "美版"
                | "欧版"
                | "港版"
        )
        && chinese_release_suffix(alias).is_none()
        && !format.split('+').all(|part| {
            matches!(
                part.trim(),
                "rom"
                    | "cia"
                    | "3ds"
                    | "cci"
                    | "cxi"
                    | "iso"
                    | "rr"
                    | "zip"
                    | "7z"
                    | "decrypted"
                    | "encrypted"
            )
        }))
    .then_some(alias)
}

pub(super) fn without_middle_alias(title: &str) -> Option<String> {
    let mut rest = title;
    while let Some(start) = rest.find(['(', '（']) {
        let before = &title[..title.len() - rest.len() + start];
        let block = &rest[start..];
        let end = edge_block_end(block.char_indices(), false)?;
        rest = &block[end..];
        if is_chinese_title(before)
            && is_chinese_title(rest)
            && parenthetical_alias(&block[..end]).is_some()
        {
            let before = if rest.starts_with(' ') {
                before.trim_end()
            } else {
                before
            };
            return Some(format!("{before}{rest}"));
        }
    }
    None
}

pub(super) fn mixed_language_queries(title: &str) -> Option<(&str, &str)> {
    let chinese = |part: &str| {
        part.chars().filter(|&ch| is_han(ch)).take(2).count() == 2
            && part.chars().all(|ch| {
                is_han(ch) || ch.is_ascii_digit() || matches!(ch, ' ' | '！' | '？' | '·')
            })
    };
    let english = |part: &str| {
        part.starts_with(|ch: char| ch.is_ascii_alphanumeric())
            && part.ends_with(|ch: char| ch.is_ascii_alphanumeric())
            && part
                .split(|ch: char| !ch.is_ascii_alphabetic())
                .any(|word| word.len() >= 4)
            && part
                .bytes()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b' ' | b'\'' | b'-' | b'&'))
    };
    title.match_indices(' ').find_map(|(offset, _)| {
        let (left, right) = (&title[..offset], &title[offset + 1..]);
        if chinese(left) && english(right) {
            Some((left, right))
        } else if english(left) && chinese(right) {
            Some((right, left))
        } else {
            None
        }
    })
}

pub(super) fn title_letters(title: &str) -> usize {
    title
        .chars()
        .filter(|ch| ch.is_alphabetic() && !ch.is_numeric())
        .count()
}

pub(super) fn edge_block_end(
    mut chars: impl Iterator<Item = (usize, char)>,
    reverse: bool,
) -> Option<usize> {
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

pub(super) fn digits(part: &str) -> bool {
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

fn chinese_release_suffix(title: &str) -> Option<&str> {
    if let Some((core, patch)) = title.rsplit_once(['+', '＋']) {
        if patch.trim_end().ends_with("汉化补丁") {
            return Some(core.trim_end());
        }
    }
    let core = [
        "完整汉化联网版",
        "汉化联网版",
        "完整汉化版",
        "联机修复版",
        "最终汉化补丁",
        "汉化补丁",
        "汉化版",
        "简中版",
        "繁中版",
        "中文版",
        "联网版",
        "官中",
        "汉化",
    ]
    .into_iter()
    .find_map(|suffix| title.strip_suffix(suffix))?
    .trim_end();
    let number = core.trim_end_matches(|ch: char| ch.is_ascii_digit() || ch == '.');
    if let Some(prefix) = number.strip_suffix(['v', 'V']) {
        if version(&core[number.len()..]) {
            return Some(prefix.trim_end());
        }
    }
    Some(core)
}

fn without_format_suffix(title: &str) -> Option<&str> {
    if let Some(core) = chinese_release_suffix(title) {
        if is_chinese_title(core) {
            return Some(core);
        }
    }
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

pub(in crate::plugin) struct ExplicitMatch<'a> {
    pub(in crate::plugin) manifest: &'a PluginManifest,
    pub(in crate::plugin) query: String,
    id: String,
}

pub(in crate::plugin) fn unique_embedded_id<'a>(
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

pub(in crate::plugin) fn provider_queries<'a>(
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

pub(super) fn without_rom_list_number(title: &str) -> Option<(&str, bool)> {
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

pub(super) fn restore_article(title: &str) -> Option<(String, String)> {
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

pub(super) fn normalize_title(title: &str) -> String {
    title
        .nfkc()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub(super) fn prefix_boundary(ch: char) -> bool {
    ch.is_whitespace()
        || ch.is_ascii_punctuation()
        || matches!(
            ch,
            '【' | '】' | '「' | '」' | '・' | '。' | '、' | '–' | '—' | '…'
        )
}

pub(super) fn starts_with_sequel_number(tail: &str) -> bool {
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
