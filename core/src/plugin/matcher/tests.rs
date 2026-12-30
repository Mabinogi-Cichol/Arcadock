use super::clean::normalize_title;
use super::score::{
    creator_context_matches, prefix_weight, shared_core_prefix_score, tail_overlap,
};
use super::*;
use crate::plugin::manifest::PluginManifest;
use crate::plugin::runtime::SearchCandidate;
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
        ("洞窟物语 3D", vec!["洞窟物语 3D"]),
        ("幻想秘境 RPG", vec!["幻想秘境 RPG"]),
    ] {
        assert_eq!(build_search_queries(folder), expected, "{folder}");
    }
}

#[test]
fn chinese_rom_queries_include_aliases_and_split_bilingual_titles() {
    for case in [
        "前进！蘑菇队长(奇诺比奥队长)[汉化]|前进！蘑菇队长|奇诺比奥队长",
        "幻想秘境2（Fairune2）(Japan)(USA)(En,Ja)(v1.2)(某汉化组)(CIA)|幻想秘境2|Fairune2",
        "密特罗德(银河战士) 萨姆斯归来|密特罗德(银河战士) 萨姆斯归来|密特罗德 萨姆斯归来",
        "波若拉 Polara|波若拉 Polara|波若拉|Polara",
        "悚然惊恐 Creeping Terror|悚然惊恐 Creeping Terror|悚然惊恐|Creeping Terror",
    ] {
        let (folder, expected) = case.split_once('|').unwrap();
        assert_eq!(build_search_queries(folder).join("|"), expected, "{folder}");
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
        assert!(shared_core_prefix_score(&format!("Long Title {word}"), "Long Title").is_some());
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
fn sequel_and_version_conflicts_cannot_pass_via_fuzzy_scores_or_creator_bonus() {
    for (query, title) in [
        ("马里奥与路易RPG4", "马里奥与路易RPG3!!!"),
        ("洞窟物语2D", "洞窟物语3D"),
        ("绘图方块e2", "绘图方块 S2"),
        ("重装机兵4", "重装机兵R"),
        (
            "Castlevania II: Belmont's Revenge",
            "Castlevania Ⅲ: Belmont's Revenge",
        ),
        ("幻想物語 X", "幻想物語 Z 特別編"),
        ("Doom 2: Hell on Earth", "Doom 3: Hell on Earth"),
        ("零2", "零r!!!"),
    ] {
        let candidate = serde_json::from_value(json!({
            "id": "wrong", "title": title, "developers": ["Studio"]
        }))
        .unwrap();
        for search_query in [query, title] {
            let (score, creator_match) =
                effective_score(search_query, query, &["Studio".into()], None, &candidate);
            assert_eq!((score, creator_match), (0.0, false), "{query} / {title}");
            assert!(match_rejection(search_query, score).is_some());
        }
    }
}

#[test]
fn weighted_short_titles_accept_matching_subtitles() {
    for (query, title) in [
        ("勇者斗恶龙8", "勇者斗恶龙8 天空、碧海、大地与被诅咒的公主"),
        ("暗杀教室", "暗杀教室：杀老师大包围网"),
        ("马里奥医生", "马里奥医生 奇迹治愈"),
        ("乐高蝙蝠侠2", "乐高蝙蝠侠2 DC超级英雄"),
    ] {
        let candidate = serde_json::from_value(json!({"id": "main", "title": title})).unwrap();
        let (score, _) = effective_score(query, query, &[], None, &candidate);
        assert!(score >= 0.90, "{query}: {score}");
        assert_eq!(match_rejection(query, score), None, "{query}");
    }
    assert_eq!(match_rejection("UKIE", 0.90), Some("short_query"));
    assert_eq!(match_rejection("幻想録", 0.90), Some("short_query"));
    let candidate =
        serde_json::from_value(json!({"id": "main", "title": "Castlevania II"})).unwrap();
    let (score, _) = effective_score("Castlevania 2", "Castlevania 2", &[], None, &candidate);
    assert_eq!(match_rejection("Castlevania 2", score), None);
}

#[test]
fn low_coverage_derivative_subtitle_does_not_match_the_series_base() {
    let base = "幻想世界完整作品名";
    let candidate = serde_json::from_value(json!({
        "id": "base", "title": base, "developers": ["Studio"]
    }))
    .unwrap();
    for delimiter in ['：', ' '] {
        let primary = format!("{base}{delimiter}来自遥远王国的失落骑士与古老预言");
        for query in [&primary, base] {
            let (score, creator_match) =
                effective_score(query, &primary, &["Studio".into()], None, &candidate);
            assert!(match_rejection(query, score).is_some(), "{query}: {score}");
            assert!(!creator_match);
        }
    }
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
    let suffixes = "汉化版 简中版 繁中版 官中 中文版 汉化 联机修复版 联网版 汉化联网版 完整汉化版 V1.2汉化联网版 +最终汉化补丁";
    for suffix in suffixes.split_whitespace() {
        let folder = format!("幻想秘境2{suffix}");
        assert_eq!(clean_search_query(&folder).0, "幻想秘境2", "{folder}");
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
        shared_core_prefix_score("幻想物語 未公開資料の同梱版", "幻想物語").unwrap_or_default(),
        0.0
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
        PluginManifest::parse(include_str!("../../../../plugins/vndb/plugin.toml"), None).unwrap();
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
        PluginManifest::parse(include_str!("../../../../plugins/vndb/plugin.toml"), None).unwrap();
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
        for (i, (candidate, rejection)) in candidates.iter().zip(expected_rejections).enumerate() {
            assert_eq!(candidate.rejection, rejection, "{}", candidate.external_id);
            assert_eq!(candidate.accepted, matched == Some(i));
        }
    }
}

#[tokio::test]
async fn search_best_resolves_subtitle_competition_by_score() {
    let manifest =
        PluginManifest::parse(include_str!("../../../../plugins/vndb/plugin.toml"), None).unwrap();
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
    let unrelated = shared_core_prefix_score(primary, "陰陽騎士トワコ～蛇神の淫魔調教～").unwrap();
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
