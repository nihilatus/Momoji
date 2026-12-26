use crate::sim::harness::{ScenarioResult, SimAssets, SimRenderOptions};
use crate::sim::replay::run_replay_scenario;
use std::path::Path;

pub struct ScenarioDef {
    pub id: &'static str,
    pub description: &'static str,
    pub run: fn(&SimAssets, Option<&Path>, SimRenderOptions) -> ScenarioResult,
}

pub fn all_scenarios() -> &'static [ScenarioDef] {
    &[
        ScenarioDef {
            id: "01_vertical_novel_typesetting",
            description: "縦書き小説輸入・標點捷徑・行頭禁則・刪除殘影 Phantom Gap 與 450ms 重排・Ctrl+S 存檔",
            run: run_01,
        },
        ScenarioDef {
            id: "02_ime_two_stage_and_homophones",
            description: "兩段式連文節轉換・同音異義語短註與雙區塊 Dirty-Rect・31s 學習詞頻持久化・用戶辭典短註",
            run: run_02,
        },
        ScenarioDef {
            id: "03_horizontal_and_typography",
            description: "横書き日英混排與長字不斷字換行・中英切換・US/JIS 配列・ゴシック/教科書体與集中打稿鎖定",
            run: run_03,
        },
        ScenarioDef {
            id: "04_five_tab_menu_and_four_orientations",
            description: "五分頁設定選單格點 Hit-Test 巡覽・前光同步・模擬藍牙裝置・0°/90°/180°/270° 四向觸控往返",
            run: run_04,
        },
        ScenarioDef {
            id: "05_modals_recovery_and_pairing",
            description: "啟動 .tmp 原稿復原對話框・Bluetooth SSP ConfirmPasskey 與 PIN 輸入彈窗生命週期",
            run: run_05,
        },
        ScenarioDef {
            id: "06_sleep_and_exit_screens",
            description: "直橫排休眠畫面經 DisplayBackend 輸出・兩段確認退出 Kobo・重啟／低電量關機狀態頁",
            run: run_06,
        },
        ScenarioDef {
            id: "07_workspace_outline_split_diff",
            description: "大綱模式・分割螢幕雙原稿・Ctrl+B .bak 差分比較與 Alt+PageDown 跳差異",
            run: run_07,
        },
        ScenarioDef {
            id: "08_ruby_and_lexicon",
            description: "縦横ルビ組版・非ルビ記号・Ctrl+J ルビ編集と候補バー・Ctrl+T 辞書・ルビ差分と読取専用 .bak 辞書",
            run: run_08,
        },
    ]
}

fn run_01(assets: &SimAssets, out_dir: Option<&Path>, options: SimRenderOptions) -> ScenarioResult {
    run_replay_scenario(
        "01_vertical_novel_typesetting",
        "縦書き小説輸入・標點捷徑・行頭禁則・刪除殘影 Phantom Gap 與 450ms 重排・Ctrl+S 存檔",
        "01_vertical_novel_typesetting.jsonl",
        assets,
        out_dir,
        options,
    )
}

fn run_02(assets: &SimAssets, out_dir: Option<&Path>, options: SimRenderOptions) -> ScenarioResult {
    run_replay_scenario(
        "02_ime_two_stage_and_homophones",
        "兩段式連文節轉換・同音異義語短註與雙區塊 Dirty-Rect・31s 學習詞頻持久化・用戶辭典短註",
        "02_ime_two_stage_and_homophones.jsonl",
        assets,
        out_dir,
        options,
    )
}

fn run_03(assets: &SimAssets, out_dir: Option<&Path>, options: SimRenderOptions) -> ScenarioResult {
    run_replay_scenario(
        "03_horizontal_and_typography",
        "横書き日英混排與長字不斷字換行・中英切換・US/JIS 配列・ゴシック/教科書体與集中打稿鎖定",
        "03_horizontal_and_typography.jsonl",
        assets,
        out_dir,
        options,
    )
}

fn run_04(assets: &SimAssets, out_dir: Option<&Path>, options: SimRenderOptions) -> ScenarioResult {
    run_replay_scenario(
        "04_five_tab_menu_and_four_orientations",
        "五分頁設定選單格點 Hit-Test 巡覽・前光同步・模擬藍牙裝置・0°/90°/180°/270° 四向觸控往返",
        "04_five_tab_menu_and_four_orientations.jsonl",
        assets,
        out_dir,
        options,
    )
}

fn run_05(assets: &SimAssets, out_dir: Option<&Path>, options: SimRenderOptions) -> ScenarioResult {
    run_replay_scenario(
        "05_modals_recovery_and_pairing",
        "啟動 .tmp 原稿復原對話框・Bluetooth SSP ConfirmPasskey 與 PIN 輸入彈窗生命週期",
        "05_modals_recovery_and_pairing.jsonl",
        assets,
        out_dir,
        options,
    )
}

fn run_06(assets: &SimAssets, out_dir: Option<&Path>, options: SimRenderOptions) -> ScenarioResult {
    run_replay_scenario(
        "06_sleep_and_exit_screens",
        "直橫排休眠畫面經 DisplayBackend 輸出・兩段確認退出 Kobo・重啟／低電量關機狀態頁",
        "06_sleep_and_exit_screens.jsonl",
        assets,
        out_dir,
        options,
    )
}

fn run_07(assets: &SimAssets, out_dir: Option<&Path>, options: SimRenderOptions) -> ScenarioResult {
    run_replay_scenario(
        "07_workspace_outline_split_diff",
        "大綱模式・分割螢幕雙原稿・Ctrl+B .bak 差分比較與 Alt+PageDown 跳差異",
        "07_workspace_outline_split_diff.jsonl",
        assets,
        out_dir,
        options,
    )
}

fn run_08(assets: &SimAssets, out_dir: Option<&Path>, options: SimRenderOptions) -> ScenarioResult {
    run_replay_scenario(
        "08_ruby_and_lexicon",
        "縦横ルビ組版・非ルビ記号・Ctrl+J ルビ編集と候補バー・Ctrl+T 辞書・ルビ差分と読取専用 .bak 辞書",
        "08_ruby_and_lexicon.jsonl",
        assets,
        out_dir,
        options,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::image::{unproject_native_to_logical, write_grayscale_png, write_rgb_png};
    use momoji::kernel::ScreenOrientation;
    use momoji::render::GrayCanvas;
    use momoji_test_support::TestSandbox;
    use std::fs;

    #[test]
    fn all_headless_scenarios_pass_without_external_assets() {
        let opts = SimRenderOptions {
            write_pngs: false,
            dirty_overlay: false,
            native_orientation: false,
            golden: None,
        };
        let mut total_frames = 0usize;
        for def in all_scenarios() {
            let res = (def.run)(&SimAssets::Empty, None, opts.clone());
            assert!(
                res.error.is_none(),
                "scenario {} failed: {:?}",
                def.id,
                res.error
            );
            assert!(
                !res.frames.is_empty(),
                "scenario {} produced zero frames",
                def.id
            );
            total_frames += res.frames.len();
        }
        assert_eq!(total_frames, 43, "expected 43 runtime checkpoints");
    }

    #[test]
    fn unproject_native_to_logical_inverts_project_to_native_for_all_orientations() {
        let nw = 64;
        let nh = 96;
        for orient in ScreenOrientation::ALL {
            let (lw, lh) = orient.logical_size(nw, nh);
            let mut canvas = GrayCanvas::new(lw, lh);
            for y in 0..lh {
                for x in 0..lw {
                    let val = ((x * 7 + y * 13) & 0xFF) as u8;
                    canvas.pixels[y * lw + x] = val;
                }
            }
            let mut native = vec![0xFFu8; nw * nh];
            canvas.project_to_native(orient, nw, nh, &mut native);
            let (uw, uh, unproj) = unproject_native_to_logical(&native, nw, nh, orient);
            assert_eq!((uw, uh), (lw, lh));
            assert_eq!(unproj, canvas.pixels, "mismatch on {:?}", orient);
        }
    }

    #[test]
    fn png_encoders_produce_valid_grayscale_and_rgb_files() {
        let sandbox = TestSandbox::new("sim_png_test");
        let gray_path = sandbox.path("gray.png");
        let rgb_path = sandbox.path("rgb.png");

        let gray = vec![0x80u8; 8 * 6];
        write_grayscale_png(&gray_path, 8, 6, &gray).unwrap();
        let gray_bytes = fs::read(&gray_path).unwrap();
        assert_eq!(&gray_bytes[..8], b"\x89PNG\r\n\x1a\n");

        let decoder = png::Decoder::new(fs::File::open(&gray_path).unwrap());
        let mut reader = decoder.read_info().unwrap();
        let mut out = vec![0u8; reader.output_buffer_size()];
        let info = reader.next_frame(&mut out).unwrap();
        assert_eq!((info.width, info.height), (8, 6));
        assert_eq!(&out[..info.buffer_size()], &gray[..]);

        let rgb = vec![0x2Au8; 4 * 5 * 3];
        write_rgb_png(&rgb_path, 4, 5, &rgb).unwrap();
        let decoder_rgb = png::Decoder::new(fs::File::open(&rgb_path).unwrap());
        let mut reader_rgb = decoder_rgb.read_info().unwrap();
        let mut out_rgb = vec![0u8; reader_rgb.output_buffer_size()];
        let info_rgb = reader_rgb.next_frame(&mut out_rgb).unwrap();
        assert_eq!((info_rgb.width, info_rgb.height), (4, 5));
        assert_eq!(&out_rgb[..info_rgb.buffer_size()], &rgb[..]);
    }
}
