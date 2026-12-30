use unicode_normalization::UnicodeNormalization;

use crate::catalog;

use super::runtime::{PluginContext, PluginRuntime};
use super::ScoredCandidate;
use clean::{
    clean_search_query, clean_search_query_with_aliases, digits, mixed_language_queries,
    restore_article, starts_with_sequel_number, title_letters, without_middle_alias,
    without_rom_list_number,
};
use score::{match_rejection, DEFAULT_MATCH_SCORING};

mod clean;
mod score;

pub(super) use clean::{provider_queries, unique_embedded_id};
pub(super) use score::effective_score;

pub(super) fn build_search_queries(folder_name: &str) -> Vec<String> {
    let raw_title = folder_name.trim();
    let (list_title, preserve_prefix) =
        without_rom_list_number(raw_title).unwrap_or((raw_title, false));
    let mut aliases = Vec::new();
    let (title, numeric_title) = clean_search_query_with_aliases(list_title, &mut aliases);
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
    for alias in aliases {
        push_query(&alias);
    }
    if let Some(without_alias) = without_middle_alias(title) {
        push_query(&without_alias);
    }
    if let Some((chinese, english)) = mixed_language_queries(title) {
        push_query(chinese);
        push_query(english);
    }
    queries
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
mod tests;
