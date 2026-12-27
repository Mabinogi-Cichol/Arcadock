pub struct PlatformSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub short_name: &'static str,
    pub family: &'static str,
    pub dir_aliases: &'static [&'static str],
    pub unique_extensions: &'static [&'static str],
}

static PLATFORMS: [PlatformSpec; 32] = [
    PlatformSpec {
        id: "pc",
        name: "PC (Windows / Linux)",
        short_name: "PC",
        family: "pc",
        dir_aliases: &["pc", "windows", "win", "linux"],
        unique_extensions: &[],
    },
    PlatformSpec {
        id: "dos",
        name: "MS-DOS",
        short_name: "DOS",
        family: "pc",
        dir_aliases: &["dos", "msdos"],
        unique_extensions: &[],
    },
    PlatformSpec {
        id: "switch",
        name: "Nintendo Switch",
        short_name: "Switch",
        family: "nintendo",
        dir_aliases: &["switch", "nsw", "nintendoswitch"],
        unique_extensions: &["nsp", "xci", "nsz", "xcz"],
    },
    PlatformSpec {
        id: "wiiu",
        name: "Nintendo Wii U",
        short_name: "Wii U",
        family: "nintendo",
        dir_aliases: &["wiiu", "nintendowiiu"],
        unique_extensions: &["wua", "wud", "wux"],
    },
    PlatformSpec {
        id: "wii",
        name: "Nintendo Wii",
        short_name: "Wii",
        family: "nintendo",
        dir_aliases: &["wii", "nintendowii"],
        unique_extensions: &["wbfs", "wad"],
    },
    PlatformSpec {
        id: "gc",
        name: "GameCube",
        short_name: "GC",
        family: "nintendo",
        dir_aliases: &["gc", "ngc", "gamecube", "nintendogamecube"],
        unique_extensions: &["gcz", "gcm"],
    },
    PlatformSpec {
        id: "3ds",
        name: "Nintendo 3DS",
        short_name: "3DS",
        family: "nintendo",
        dir_aliases: &["3ds", "n3ds", "nintendo3ds", "citra"],
        unique_extensions: &["3ds", "cia", "cci"],
    },
    PlatformSpec {
        id: "nds",
        name: "Nintendo DS",
        short_name: "NDS",
        family: "nintendo",
        dir_aliases: &["nds", "ds", "nintendods", "nintendodsi"],
        unique_extensions: &["nds", "dsi"],
    },
    PlatformSpec {
        id: "gba",
        name: "Game Boy Advance",
        short_name: "GBA",
        family: "nintendo",
        dir_aliases: &["gba", "gameboyadvance", "nintendogameboyadvance"],
        unique_extensions: &["gba"],
    },
    PlatformSpec {
        id: "gbc",
        name: "Game Boy Color",
        short_name: "GBC",
        family: "nintendo",
        dir_aliases: &["gbc", "gameboycolor", "nintendogameboycolor"],
        unique_extensions: &["gbc"],
    },
    PlatformSpec {
        id: "gb",
        name: "Game Boy",
        short_name: "GB",
        family: "nintendo",
        dir_aliases: &["gb", "gameboy", "nintendogameboy"],
        unique_extensions: &["gb"],
    },
    PlatformSpec {
        id: "n64",
        name: "Nintendo 64",
        short_name: "N64",
        family: "nintendo",
        dir_aliases: &["n64", "nintendo64"],
        unique_extensions: &["z64", "n64", "v64"],
    },
    PlatformSpec {
        id: "snes",
        name: "Super Nintendo",
        short_name: "SNES",
        family: "nintendo",
        dir_aliases: &["snes", "sfc", "superfamicom", "supernintendo"],
        unique_extensions: &["sfc", "smc"],
    },
    PlatformSpec {
        id: "nes",
        name: "NES / FC",
        short_name: "NES",
        family: "nintendo",
        dir_aliases: &["nes", "fc", "famicom", "fds", "nintendoentertainmentsystem"],
        unique_extensions: &["nes", "fds", "unf"],
    },
    PlatformSpec {
        id: "ps3",
        name: "PlayStation 3",
        short_name: "PS3",
        family: "sony",
        dir_aliases: &["ps3", "playstation3", "sonyplaystation3"],
        unique_extensions: &[],
    },
    PlatformSpec {
        id: "ps2",
        name: "PlayStation 2",
        short_name: "PS2",
        family: "sony",
        dir_aliases: &["ps2", "playstation2", "sonyplaystation2"],
        unique_extensions: &[],
    },
    PlatformSpec {
        id: "psx",
        name: "PlayStation",
        short_name: "PS1",
        family: "sony",
        dir_aliases: &["psx", "ps1", "playstation", "psone", "sonyplaystation"],
        unique_extensions: &[],
    },
    PlatformSpec {
        id: "psp",
        name: "PlayStation Portable",
        short_name: "PSP",
        family: "sony",
        dir_aliases: &["psp", "playstationportable", "sonyplaystationportable"],
        unique_extensions: &[],
    },
    PlatformSpec {
        id: "psvita",
        name: "PlayStation Vita",
        short_name: "PSV",
        family: "sony",
        dir_aliases: &["psvita", "psv", "vita", "playstationvita"],
        unique_extensions: &["vpk"],
    },
    PlatformSpec {
        id: "dreamcast",
        name: "Sega Dreamcast",
        short_name: "DC",
        family: "sega",
        dir_aliases: &["dreamcast", "dc", "segadreamcast"],
        unique_extensions: &["cdi"],
    },
    PlatformSpec {
        id: "saturn",
        name: "Sega Saturn",
        short_name: "Saturn",
        family: "sega",
        dir_aliases: &["saturn", "ss", "segasaturn"],
        unique_extensions: &[],
    },
    PlatformSpec {
        id: "megadrive",
        name: "Mega Drive / Genesis",
        short_name: "MD",
        family: "sega",
        dir_aliases: &[
            "megadrive",
            "md",
            "genesis",
            "smd",
            "32x",
            "segagenesis",
            "segamegadrive",
        ],
        unique_extensions: &["md", "gen", "smd", "32x"],
    },
    PlatformSpec {
        id: "mastersystem",
        name: "Master System",
        short_name: "SMS",
        family: "sega",
        dir_aliases: &["mastersystem", "sms", "segamastersystem"],
        unique_extensions: &["sms"],
    },
    PlatformSpec {
        id: "gamegear",
        name: "Game Gear",
        short_name: "GG",
        family: "sega",
        dir_aliases: &["gamegear", "gg", "segagamegear"],
        unique_extensions: &["gg"],
    },
    PlatformSpec {
        id: "arcade",
        name: "Arcade (MAME / FBNeo)",
        short_name: "Arcade",
        family: "arcade",
        dir_aliases: &["arcade", "mame", "fbneo", "fba", "cps1", "cps2", "cps3"],
        unique_extensions: &[],
    },
    PlatformSpec {
        id: "neogeo",
        name: "Neo Geo",
        short_name: "Neo Geo",
        family: "arcade",
        dir_aliases: &["neogeo", "neogeocd", "aes", "mvs", "snkneogeo"],
        unique_extensions: &[],
    },
    PlatformSpec {
        id: "pcengine",
        name: "PC Engine / TG-16",
        short_name: "PCE",
        family: "other",
        dir_aliases: &["pcengine", "pce", "tg16", "turbografx16", "pcenginecd"],
        unique_extensions: &["pce", "sgx"],
    },
    PlatformSpec {
        id: "ngp",
        name: "Neo Geo Pocket",
        short_name: "NGP",
        family: "other",
        dir_aliases: &["ngp", "ngpc", "neogeopocket", "neogeopocketcolor"],
        unique_extensions: &["ngp", "ngc"],
    },
    PlatformSpec {
        id: "wonderswan",
        name: "WonderSwan",
        short_name: "WS",
        family: "other",
        dir_aliases: &["wonderswan", "ws", "wsc", "wonderswancolor"],
        unique_extensions: &["ws", "wsc"],
    },
    PlatformSpec {
        id: "atari2600",
        name: "Atari 2600",
        short_name: "Atari 2600",
        family: "other",
        dir_aliases: &["atari2600", "a2600"],
        unique_extensions: &["a26"],
    },
    PlatformSpec {
        id: "xbox",
        name: "Xbox",
        short_name: "Xbox",
        family: "other",
        dir_aliases: &["xbox", "originalxbox"],
        unique_extensions: &[],
    },
    PlatformSpec {
        id: "xbox360",
        name: "Xbox 360",
        short_name: "X360",
        family: "other",
        dir_aliases: &["xbox360", "x360"],
        unique_extensions: &[],
    },
];

pub fn platforms() -> &'static [PlatformSpec] {
    &PLATFORMS
}

pub fn find_platform(id: &str) -> Option<&'static PlatformSpec> {
    platforms().iter().find(|platform| platform.id == id)
}

pub fn valid_platform_id(id: &str) -> bool {
    find_platform(id).is_some()
}

pub fn infer_platform_from_dir(segment: &str) -> Option<&'static str> {
    let normalized: String = segment
        .chars()
        .flat_map(char::to_lowercase)
        .filter(|character| character.is_alphanumeric())
        .collect();
    platforms()
        .iter()
        .find(|platform| platform.dir_aliases.contains(&normalized.as_str()))
        .map(|platform| platform.id)
}

pub fn infer_platform_from_ext(ext: &str) -> Option<&'static str> {
    let ext = ext.strip_prefix('.').unwrap_or(ext);
    platforms()
        .iter()
        .find(|platform| {
            platform
                .unique_extensions
                .iter()
                .any(|value| value.eq_ignore_ascii_case(ext))
        })
        .map(|platform| platform.id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directory_aliases_match_whole_normalized_segments() {
        assert_eq!(
            infer_platform_from_dir("Nintendo - Game Boy Advance"),
            Some("gba")
        );
        assert_eq!(infer_platform_from_dir("PlayStation_2"), Some("ps2"));
        for name in ["My Nintendo Switch Games", "Sega", "Kids", "gb-tools", ""] {
            assert_eq!(infer_platform_from_dir(name), None, "{name}");
        }
    }

    #[test]
    fn only_unique_extensions_infer_a_platform() {
        assert_eq!(infer_platform_from_ext(".NSP"), Some("switch"));
        assert_eq!(infer_platform_from_ext("cdi"), Some("dreamcast"));
        for ext in [
            "iso", "chd", "rvz", "cso", "pbp", "bin", "cue", "gdi", "mds", "ccd", "m3u", "zip",
            "7z", "rar",
        ] {
            assert_eq!(infer_platform_from_ext(ext), None, "{ext}");
        }
    }

    #[test]
    fn registry_covers_all_standard_ids_without_alias_or_extension_collisions() {
        let ids = [
            "pc",
            "dos",
            "switch",
            "wiiu",
            "wii",
            "gc",
            "3ds",
            "nds",
            "gba",
            "gbc",
            "gb",
            "n64",
            "snes",
            "nes",
            "ps3",
            "ps2",
            "psx",
            "psp",
            "psvita",
            "dreamcast",
            "saturn",
            "megadrive",
            "mastersystem",
            "gamegear",
            "arcade",
            "neogeo",
            "pcengine",
            "ngp",
            "wonderswan",
            "atari2600",
            "xbox",
            "xbox360",
        ];
        assert_eq!(platforms().len(), ids.len());
        for id in ids {
            let platform = find_platform(id).unwrap();
            assert!(!platform.name.is_empty());
            assert!(!platform.short_name.is_empty());
            assert!(platform.dir_aliases.contains(&id));
            for alias in platform.dir_aliases {
                assert_eq!(infer_platform_from_dir(alias), Some(id));
            }
            for extension in platform.unique_extensions {
                assert_eq!(infer_platform_from_ext(extension), Some(id));
            }
        }
    }
}
