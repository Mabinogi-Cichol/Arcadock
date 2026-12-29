use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use super::classification::{directory_name, extension, is_payload, same_game_name};
use super::platform::{infer_platform_from_dir, infer_platform_from_ext};

pub(super) struct RomGroup {
    pub(super) name: String,
    pub(super) files: Vec<(PathBuf, &'static str)>,
    pub(super) reason: &'static str,
}

impl RomGroup {
    pub(super) fn platform(&self) -> Option<&'static str> {
        let mut platforms = self.files.iter().filter_map(|(path, kind)| {
            (*kind != "track")
                .then(|| path.extension()?.to_str().and_then(infer_platform_from_ext))
                .flatten()
        });
        let first = platforms.next()?;
        platforms.all(|platform| platform == first).then_some(first)
    }

    fn append(&mut self, other: Self, seen: &mut BTreeSet<PathBuf>) {
        self.files.extend(
            other
                .files
                .into_iter()
                .filter(|(path, _)| seen.insert(path.clone())),
        );
    }
}

pub(super) fn directory_platform(category: &[String], source: &Path) -> Option<&'static str> {
    category
        .iter()
        .rev()
        .find_map(|name| infer_platform_from_dir(name))
        .or_else(|| infer_platform_from_dir(source.file_name()?.to_str()?))
}

fn is_rom(ext: &str) -> bool {
    const EXTENSIONS: &[&str] = &[
        "nsp", "xci", "nsz", "xcz", "wua", "wud", "wux", "rvz", "wbfs", "wad", "gcz", "gcm",
        "ciso", "wia", "3ds", "cia", "cci", "nds", "dsi", "z64", "n64", "v64", "ndd", "sfc", "smc",
        "nes", "fds", "unf", "gb", "gbc", "gba", "chd", "iso", "cso", "zso", "pbp", "ecm", "pkg",
        "vpk", "md", "gen", "smd", "sms", "gg", "32x", "cdi", "gdi", "pce", "sgx", "ngp", "ngc",
        "ws", "wsc", "a26", "a52", "a78", "lnx", "jag", "cue", "mds", "ccd", "m3u", "bin", "zip",
        "7z",
    ];
    EXTENSIONS.contains(&ext)
}

fn descriptor(ext: &str) -> bool {
    matches!(ext, "cue" | "gdi" | "mds" | "ccd")
}

fn stem(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(stem, _)| stem)
}

fn small_text(path: &Path) -> Option<String> {
    const LIMIT: usize = 64 * 1024;
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > LIMIT as u64 {
        return None;
    }
    let mut bytes = Vec::new();
    File::open(path)
        .ok()?
        .take(LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > LIMIT {
        return None;
    }
    String::from_utf8(bytes).ok()
}

fn pure_name(name: &str) -> bool {
    !name.contains(['/', '\\', ':']) && !name.contains("..") && !name.is_empty()
}

fn reference<'a>(line: &'a str, ext: &str) -> Option<&'a str> {
    let mut rest = line.trim_start_matches('\u{feff}').trim_start();
    let mut field = || {
        let at = rest.find(char::is_whitespace)?;
        let value = &rest[..at];
        rest = rest[at..].trim_start();
        Some(value)
    };
    if ext == "cue" {
        let command = field()?;
        if !command.eq_ignore_ascii_case("file") {
            return None;
        }
    } else {
        for _ in 0..4 {
            field()?.parse::<u64>().ok()?;
        }
    }
    if let Some(quoted) = rest.strip_prefix('"') {
        return quoted.split_once('"').map(|(name, _)| name);
    }
    rest.rsplit_once(char::is_whitespace)
        .map(|(name, _)| name.trim_end())
}

fn track_marker(stem: &str) -> bool {
    stem.match_indices("track").any(|(at, token)| {
        !stem[..at].ends_with(char::is_alphanumeric)
            && stem[at + token.len()..]
                .trim_start()
                .starts_with(|ch: char| ch.is_ascii_digit())
    })
}

fn tracks(path: &Path, name: &str, ext: &str, files: &BTreeMap<String, PathBuf>) -> Vec<PathBuf> {
    let mut tracks: Vec<PathBuf> = Vec::new();
    if matches!(ext, "cue" | "gdi") {
        if let Some(text) = small_text(path) {
            for target in text.lines().filter_map(|line| reference(line, ext)) {
                if pure_name(target) {
                    let target = target.to_lowercase();
                    if matches!(extension(&target), "bin" | "raw" | "img" | "wav" | "iso") {
                        if let Some(path) = files.get(&target).filter(|path| !tracks.contains(path))
                        {
                            tracks.push(path.clone());
                        }
                    }
                }
            }
        }
        if ext == "gdi" || !tracks.is_empty() {
            return tracks;
        }
    }

    let base = stem(name);
    let extensions: &[_] = match ext {
        "mds" => &["mdf"],
        "ccd" => &["img", "sub"],
        _ => &["bin", "img"],
    };
    for ext in extensions {
        tracks.extend(files.get(&format!("{base}.{ext}")).cloned());
    }
    if ext == "cue" {
        let prefix = format!("{base} (track ");
        for (name, path) in files.range(prefix.clone()..) {
            let Some(suffix) = name.strip_prefix(&prefix) else {
                break;
            };
            if suffix
                .strip_suffix(").bin")
                .is_some_and(|n| n.parse::<u64>().is_ok())
            {
                tracks.push(path.clone());
            }
        }
    }
    tracks
}

fn disc_marker(name: &str) -> Option<(&str, u64)> {
    for (at, open) in name.match_indices(['(', '[']) {
        let tail = &name[at + 1..];
        let Some((tag, _)) = tail.split_once(if open == "(" { ')' } else { ']' }) else {
            continue;
        };
        let lower = tag.trim().to_ascii_lowercase();
        let number = ["disc", "disk", "cd"]
            .into_iter()
            .find_map(|prefix| {
                lower
                    .strip_prefix(prefix)?
                    .split_whitespace()
                    .next()?
                    .parse::<u64>()
                    .ok()
            })
            .or_else(|| {
                let side = lower.strip_prefix("side ")?.trim();
                let [letter] = side.as_bytes() else {
                    return None;
                };
                letter
                    .is_ascii_lowercase()
                    .then(|| u64::from(letter - b'a') + 1)
            });
        if let Some(number) = number {
            let prefix = name[..at].trim_end();
            if !prefix.is_empty() {
                return Some((prefix, number));
            }
        }
    }
    None
}

pub(super) fn group_files(
    paths: Vec<PathBuf>,
    cancelled: &AtomicBool,
) -> Option<(Vec<RomGroup>, bool)> {
    // Preserve exact filesystem names and resolve case-insensitive references deterministically.
    let mut files = BTreeMap::new();
    for path in &paths {
        if cancelled.load(Ordering::Relaxed) {
            return None;
        }
        files
            .entry(directory_name(path).to_lowercase())
            .or_insert_with(|| path.clone());
    }
    let mut units = BTreeMap::new();
    let mut absorbed = BTreeSet::new();
    for path in &paths {
        if cancelled.load(Ordering::Relaxed) {
            return None;
        }
        let name = directory_name(path).to_lowercase();
        let ext = extension(&name);
        if descriptor(ext) {
            let mut group = single(path.clone(), "cue", "rom_disc_set");
            for track in tracks(path, &name, ext, &files) {
                absorbed.insert(track.clone());
                group.files.push((track, "track"));
            }
            units.insert(path.clone(), group);
        }
    }
    let mut playlists = Vec::new();
    let mut other_payload = false;
    for path in paths {
        if cancelled.load(Ordering::Relaxed) {
            return None;
        }
        let name = directory_name(&path).to_lowercase();
        let ext = extension(&name);
        if absorbed.contains(&path)
            || units.contains_key(&path)
            || (ext == "bin" && track_marker(stem(&name)))
        {
            continue;
        }
        // .md is also Markdown. Only binary data in this format is a ROM.
        if ext == "md"
            && small_text(&path).is_some_and(|text| {
                text.chars()
                    .all(|ch| !ch.is_control() || matches!(ch, '\n' | '\r' | '\t'))
            })
        {
            continue;
        }
        if ext == "m3u" {
            playlists.push(path);
        } else if is_rom(ext) {
            units.insert(path.clone(), single(path, "disc", "rom_file"));
        } else {
            other_payload |= is_payload(&name);
        }
    }
    let mut groups = Vec::new();
    let mut lookup = BTreeMap::new();
    for path in units.keys() {
        lookup
            .entry(directory_name(path).to_lowercase())
            .or_insert_with(|| path.clone());
    }
    for path in playlists {
        if cancelled.load(Ordering::Relaxed) {
            return None;
        }
        let mut group = single(path, "playlist", "rom_multidisc");
        let mut seen = BTreeSet::new();
        if let Some(text) = small_text(&group.files[0].0) {
            for target in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
                if !pure_name(target) || target.starts_with('#') {
                    continue;
                }
                let target = target.to_lowercase();
                let ext = extension(&target);
                if !descriptor(ext)
                    && !matches!(
                        ext,
                        "chd"
                            | "iso"
                            | "rvz"
                            | "pbp"
                            | "cso"
                            | "zso"
                            | "cdi"
                            | "ecm"
                            | "gcz"
                            | "gcm"
                            | "ciso"
                            | "wia"
                            | "wud"
                            | "wux"
                            | "wbfs"
                    )
                {
                    continue;
                }
                if let Some(disc) = lookup.get(&target).and_then(|p| units.remove(p)) {
                    group.append(disc, &mut seen);
                }
            }
        }
        groups.push(group);
    }

    let mut sets = BTreeMap::<_, Vec<_>>::new();
    for (path, group) in units {
        if cancelled.load(Ordering::Relaxed) {
            return None;
        }
        if let Some((prefix, number)) = disc_marker(&group.name) {
            let key = prefix
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .to_lowercase();
            let display = prefix.to_owned();
            sets.entry(key)
                .or_default()
                .push((number, path, display, group));
        } else {
            groups.push(group);
        }
    }
    for mut discs in sets.into_values() {
        discs.sort_unstable_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
        let mut discs = discs.into_iter();
        let (_, _, name, mut group) = discs.next().expect("disc set has a member");
        if discs.len() != 0 {
            group.name = name;
            group.reason = "rom_multidisc";
            let mut seen = group.files.iter().map(|(path, _)| path.clone()).collect();
            for (_, _, _, disc) in discs {
                group.append(disc, &mut seen);
            }
        }
        groups.push(group);
    }
    groups.sort_unstable_by(|a, b| a.files[0].0.cmp(&b.files[0].0));
    Some((groups, other_payload))
}

fn single(path: PathBuf, kind: &'static str, reason: &'static str) -> RomGroup {
    RomGroup {
        name: stem(&directory_name(&path)).to_owned(),
        files: vec![(path, kind)],
        reason,
    }
}

fn version(tag: &str) -> bool {
    tag.strip_prefix('v')
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

fn title_id(tag: &str) -> Option<&str> {
    (tag.len() == 16 && tag.starts_with("0100") && tag.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| &tag[..12])
}

fn package_role(token: &str) -> Option<&'static str> {
    match token {
        "base" => Some("base"),
        "update" | "upd" | "patch" => Some("update"),
        "dlc" => Some("dlc"),
        _ => None,
    }
}

pub(super) fn package_group(name: &str, groups: &mut Vec<RomGroup>) -> Option<RomGroup> {
    if groups.len() < 2
        || groups.iter().any(|group| {
            group.reason != "rom_file"
                || !matches!(
                    extension(&directory_name(&group.files[0].0).to_lowercase()),
                    "nsp" | "nsz" | "xci" | "xcz" | "cia" | "pkg"
                )
        })
    {
        return None;
    }

    let names: Vec<_> = groups
        .iter()
        .map(|group| group.name.to_lowercase())
        .collect();
    let mut families = Vec::new();
    let mut roles = Vec::new();
    let mut matching_names = true;
    for package in &names {
        let tags: Vec<_> = package
            .split('[')
            .skip(1)
            .filter_map(|part| part.split_once(']'))
            .map(|(tag, _)| tag.trim())
            .collect();
        families.push(tags.iter().find_map(|tag| title_id(tag)));
        let tokens = || {
            package
                .split(|ch: char| !ch.is_alphanumeric())
                .filter(|word| !word.is_empty())
        };
        let role = tokens()
            .filter_map(package_role)
            .min_by_key(|role| match *role {
                "dlc" => 0,
                "update" => 1,
                _ => 2,
            });
        roles.push(match role {
            None if tags.iter().any(|tag| version(tag) && *tag != "v0") => "update",
            None if tags.contains(&"v0") => "base",
            Some(role) => role,
            None => "rom_part",
        });
        let cleaned = tokens()
            .take_while(|word| {
                package_role(word).is_none() && !version(word) && title_id(word).is_none()
            })
            .collect::<String>();
        matching_names &= same_game_name(&name.to_lowercase(), &cleaned);
    }

    let main_count = roles
        .iter()
        .filter(|role| matches!(**role, "base" | "rom_part"))
        .count();
    let shared_family = families[0].is_some() && families.iter().all(|id| *id == families[0]);
    if !shared_family && !matching_names && main_count != 1 {
        return None;
    }
    if !roles.contains(&"base") {
        if let Some(role) = roles.iter_mut().find(|role| **role == "rom_part") {
            *role = "base";
        }
    }
    let mut files: Vec<_> = groups
        .drain(..)
        .zip(roles)
        .map(|(mut group, role)| (group.files.pop().expect("package file").0, role))
        .collect();
    files.sort_by_key(|(_, role)| match *role {
        "base" => 0,
        "update" => 1,
        "dlc" => 2,
        _ => 3,
    });
    Some(RomGroup {
        name: name.into(),
        files,
        reason: "rom_package_group",
    })
}
