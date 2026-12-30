//! - **Layer**: Layer 1（純宣告式資產 Manifest）
//! - **唯一職責**: 集中定義 `AssetId`、檔名、相對路徑、必填／選填標記與二進位魔數（`KDMD`／`KDCN`／`MMLX`）。
//! - **禁止事項**: 禁止呼叫任何上層領域引擎、禁止直接執行檔案載入或驗證、禁止可變全域狀態。
//! - **擴充接縫**: 新增字型或離線辭典（如選填字典）先加入 `AssetId`，編譯器會強制於 `runtime/preflight.rs` 補齊驗證分支。

use crate::kernel::WriterFontFamily;
use std::path::{Path, PathBuf};

pub const ASSETS_SUBDIR: &str = "assets";
pub const FONTS_SUBDIR: &str = "fonts";
pub const IME_SUBDIR: &str = "ime";
pub const LEXICON_SUBDIR: &str = "lexicon";

pub const MOZC_DICT_MAGIC: &[u8; 4] = b"KDMD";
pub const MOZC_DICT_VERSION: u32 = 1;
pub const MOZC_CONN_MAGIC: &[u8; 4] = b"KDCN";
pub const LEXICON_MAGIC: &[u8; 4] = b"MMLX";
pub const LEXICON_VERSION: u32 = 2;
pub const ZHUYIN_MAGIC: &[u8; 4] = b"MMZY";
pub const ZHUYIN_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AssetSpec {
    pub file_name: &'static str,
    pub asset_relative_path: &'static str,
    pub base_relative_path: &'static str,
    pub required: bool,
    pub magic: Option<&'static [u8]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AssetId {
    FontMincho,
    FontGothic,
    FontKyokasho,
    MozcDict,
    MozcConn,
    LexiconDict,
    ZhuyinIndex,
}

impl AssetId {
    /// Required entries stay first and in the exact order used by
    /// `xtask/src/sim/golden.rs::asset_fingerprint` so the committed
    /// `golden-manifest.txt` SHA-256 fingerprint stays identical.
    pub const ALL: [Self; 7] = [
        Self::FontMincho,
        Self::FontGothic,
        Self::FontKyokasho,
        Self::MozcDict,
        Self::MozcConn,
        Self::LexiconDict,
        Self::ZhuyinIndex,
    ];

    #[deny(clippy::wildcard_enum_match_arm)]
    pub const fn from_font_family(family: WriterFontFamily) -> Self {
        match family {
            WriterFontFamily::Mincho => Self::FontMincho,
            WriterFontFamily::Gothic => Self::FontGothic,
            WriterFontFamily::Kyokasho => Self::FontKyokasho,
        }
    }

    #[deny(clippy::wildcard_enum_match_arm)]
    pub const fn spec(self) -> AssetSpec {
        match self {
            Self::FontMincho => AssetSpec {
                file_name: "NotoSerifJP-VF.ttf",
                asset_relative_path: "fonts/NotoSerifJP-VF.ttf",
                base_relative_path: "assets/fonts/NotoSerifJP-VF.ttf",
                required: true,
                magic: None,
            },
            Self::FontGothic => AssetSpec {
                file_name: "NotoSansJP-VF.ttf",
                asset_relative_path: "fonts/NotoSansJP-VF.ttf",
                base_relative_path: "assets/fonts/NotoSansJP-VF.ttf",
                required: true,
                magic: None,
            },
            Self::FontKyokasho => AssetSpec {
                file_name: "KleeOne-Regular.ttf",
                asset_relative_path: "fonts/KleeOne-Regular.ttf",
                base_relative_path: "assets/fonts/KleeOne-Regular.ttf",
                required: true,
                magic: None,
            },
            Self::MozcDict => AssetSpec {
                file_name: "momoji_mozc.bin",
                asset_relative_path: "ime/momoji_mozc.bin",
                base_relative_path: "assets/ime/momoji_mozc.bin",
                required: true,
                magic: Some(MOZC_DICT_MAGIC),
            },
            Self::MozcConn => AssetSpec {
                file_name: "momoji_conn.bin",
                asset_relative_path: "ime/momoji_conn.bin",
                base_relative_path: "assets/ime/momoji_conn.bin",
                required: true,
                magic: Some(MOZC_CONN_MAGIC),
            },
            Self::LexiconDict => AssetSpec {
                file_name: "momoji_lexicon.bin",
                asset_relative_path: "lexicon/momoji_lexicon.bin",
                base_relative_path: "assets/lexicon/momoji_lexicon.bin",
                required: false,
                magic: Some(LEXICON_MAGIC),
            },
            Self::ZhuyinIndex => AssetSpec {
                file_name: "momoji_zhuyin.bin",
                asset_relative_path: "lexicon/momoji_zhuyin.bin",
                base_relative_path: "assets/lexicon/momoji_zhuyin.bin",
                required: false,
                magic: Some(ZHUYIN_MAGIC),
            },
        }
    }

    pub fn path_under_base(self, base_dir: &Path) -> PathBuf {
        base_dir.join(self.spec().base_relative_path)
    }

    pub fn path_under_assets(self, assets_dir: &Path) -> PathBuf {
        assets_dir.join(self.spec().asset_relative_path)
    }
}

pub const fn font_asset_spec(family: WriterFontFamily) -> AssetSpec {
    AssetId::from_font_family(family).spec()
}

pub const fn font_file_name(family: WriterFontFamily) -> &'static str {
    font_asset_spec(family).file_name
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn manifest_entries_have_unique_paths_and_expected_metadata() {
        let mut names = HashSet::new();
        let mut asset_paths = HashSet::new();
        let mut base_paths = HashSet::new();
        for id in AssetId::ALL {
            let spec = id.spec();
            assert!(names.insert(spec.file_name));
            assert!(asset_paths.insert(spec.asset_relative_path));
            assert!(base_paths.insert(spec.base_relative_path));
            assert!(spec.asset_relative_path.ends_with(spec.file_name));
            assert_eq!(
                spec.base_relative_path,
                format!("{ASSETS_SUBDIR}/{}", spec.asset_relative_path)
            );
        }
        let required_paths: Vec<&str> = AssetId::ALL
            .into_iter()
            .filter(|id| id.spec().required)
            .map(|id| id.spec().asset_relative_path)
            .collect();
        assert_eq!(
            required_paths,
            vec![
                "fonts/NotoSerifJP-VF.ttf",
                "fonts/NotoSansJP-VF.ttf",
                "fonts/KleeOne-Regular.ttf",
                "ime/momoji_mozc.bin",
                "ime/momoji_conn.bin",
            ]
        );
        let lexicon = AssetId::LexiconDict.spec();
        assert!(!lexicon.required);
        assert_eq!(lexicon.asset_relative_path, "lexicon/momoji_lexicon.bin");
        assert_eq!(lexicon.magic, Some(b"MMLX".as_slice()));
        assert_eq!(LEXICON_VERSION, 2);
        assert_eq!(LEXICON_SUBDIR, "lexicon");
        let zhuyin = AssetId::ZhuyinIndex.spec();
        assert!(!zhuyin.required);
        assert_eq!(zhuyin.asset_relative_path, "lexicon/momoji_zhuyin.bin");
        assert_eq!(zhuyin.magic, Some(b"MMZY".as_slice()));
        assert_eq!(ZHUYIN_VERSION, 1);
    }

    #[test]
    fn font_family_mapping_magic_constants_and_path_helpers_match() {
        assert_eq!(
            font_file_name(WriterFontFamily::Mincho),
            "NotoSerifJP-VF.ttf"
        );
        assert_eq!(
            font_file_name(WriterFontFamily::Gothic),
            "NotoSansJP-VF.ttf"
        );
        assert_eq!(
            font_file_name(WriterFontFamily::Kyokasho),
            "KleeOne-Regular.ttf"
        );
        assert_eq!(AssetId::MozcDict.spec().magic, Some(b"KDMD".as_slice()));
        assert_eq!(AssetId::MozcConn.spec().magic, Some(b"KDCN".as_slice()));
        assert_eq!(AssetId::FontMincho.spec().magic, None);
        assert_eq!(MOZC_DICT_VERSION, 1);

        let base = Path::new("/tmp/momoji");
        assert_eq!(
            AssetId::MozcDict.path_under_base(base),
            base.join("assets/ime/momoji_mozc.bin")
        );
        assert_eq!(
            AssetId::MozcConn.path_under_assets(&base.join("assets")),
            base.join("assets/ime/momoji_conn.bin")
        );
    }
}
