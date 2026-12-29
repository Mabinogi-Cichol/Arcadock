pub const DEFAULT_METADATA_LANGUAGE: &str = "zh-Hans";
pub const DEFAULT_METADATA_FALLBACK_LANGUAGE: &str = "en";

const METADATA_LANGUAGES: &[(&str, &[&str])] = &[
    ("zh-Hans", &["schinese", "zh-cn"]),
    ("zh-Hant", &["tchinese", "zh-tw", "zh-hk"]),
    ("en", &["english"]),
    ("ja", &["japanese"]),
    ("ko", &["koreana", "korean"]),
    ("de", &["german"]),
    ("fr", &["french"]),
    ("es", &["spanish"]),
    ("es-419", &["latam"]),
    ("ru", &["russian"]),
    ("pt-BR", &["brazilian"]),
    ("pt", &["portuguese"]),
    ("it", &["italian"]),
    ("pl", &["polish"]),
    ("tr", &["turkish"]),
    ("nl", &["dutch"]),
    ("uk", &["ukrainian"]),
    ("th", &["thai"]),
    ("vi", &["vietnamese"]),
    ("id", &["indonesian"]),
];

pub(crate) fn metadata_languages() -> impl Iterator<Item = &'static str> {
    METADATA_LANGUAGES.iter().map(|&(language, _)| language)
}

pub fn normalize_language(value: &str) -> Option<&'static str> {
    let value = value.trim();
    METADATA_LANGUAGES.iter().find_map(|&(language, aliases)| {
        (language.eq_ignore_ascii_case(value)
            || aliases
                .iter()
                .any(|alias| alias.eq_ignore_ascii_case(value)))
        .then_some(language)
    })
}

pub(crate) fn normalize_fallback_language(value: &str) -> Option<&'static str> {
    if value.is_empty() {
        Some("")
    } else {
        normalize_language(value)
    }
}
