# 2026-12-21 Manual Recording: Native Frontlight Brightness/Warmth Matrix

> Context: Maintainer's spreadsheet TSV export of native frontlight register values, archived 2026-12-21. Original measurement date not recorded.
> Device/FW: Original header states `Kobo Clara BW` (no suffix/firmware); default test device/FW documented in [README](README.md).
> Scope: LM3630A `led`/`leda`/`ledb` values across brightness `0/1/10/30/50/70/100%` × warmth step `0/1/3/5/7/10` (42 rows).
> Authority: [Hardware SSOT §4](../kobo-clara-bw.md#4-display-frontlight-power--suspend); this file preserves the raw recording and normalized view without redefining the formula.

## Machine-readable summary

```yaml
record_type: native_frontlight_brightness_warmth_matrix
archived_at: "2026-12-21"
measurement_date: unknown        # 原始檔未記載
device: "Kobo Clara BW"          # 原始檔未記載後綴／韌體，見上方「裝置／韌體」
source_file: "Kobo Clara BW 亮度數據紀錄表 - 工作表1.tsv"
source_format: tsv_spreadsheet_export
data_rows: 42                    # 非零亮度 36 列 + 0% 6 列
brightness_pct_values: [0, 1, 10, 30, 50, 70, 100]
warmth_step_sampled: [0, 1, 3, 5, 7, 10]   # 未採樣 2, 4, 6, 8, 9
```

## Column definitions

| Normalized | Original | Meaning | Range/Unit | Sysfs node |
| :--- | :--- | :--- | :--- | :--- |
| `brightness_pct` | `亮度(%)` | Native UI master brightness | `0..100` (%) | — (matches `led`) |
| `warmth_step` | `自然光(靠左白設為0 靠右黃設為10)` | Native UI warmth step (`0` coolest, `10` warmest; sampled `0, 1, 3, 5, 7, 10`) | `0..10` | — (dual-channel mix) |
| `led` | `led` | LM3630A master brightness / gate | `0..100` | `/sys/class/backlight/lm3630a_led/brightness` |
| `leda` | `leda` | Cool-white channel raw value | `0..255` (max observed `251`) | `/sys/class/backlight/lm3630a_leda/brightness` |
| `ledb` | `ledb` | Warm-amber channel raw value | `0..255` (max observed `254`) | `/sys/class/backlight/lm3630a_ledb/brightness` |
| `note` | col 6 | Original recorder note (mostly empty) | free text | — |

## Normalized data (canonical TSV)

Sorted by `brightness_pct`, `warmth_step` ascending; values and raw notes unchanged. Original row order is preserved in the [appendix](#appendix-raw-tsv-original-order-and-values).

```tsv
brightness_pct	warmth_step	led	leda	ledb	note
0	0	0	0	254	led 0 等於關背光 leda ledb 似乎殘留稍早的設定
0	1	0	0	0	
0	3	0	0	0	
0	5	0	0	0	
0	7	0	0	0	
0	10	0	0	0	
1	0	1	48	0	
1	1	1	44	1	
1	3	1	31	1	
1	5	1	12	19	
1	7	1	2	38	
1	10	1	0	54	
10	0	10	130	0	
10	1	10	126	47	
10	3	10	117	90	
10	5	10	106	108	
10	7	10	87	119	
10	10	10	0	131	
30	0	30	178	0	
30	1	30	175	106	
30	3	30	170	143	
30	5	30	159	160	
30	7	30	142	172	
30	10	30	0	180	
50	0	50	202	0	
50	1	50	198	128	
50	3	50	189	165	
50	5	50	177	179	
50	7	50	164	192	
50	10	50	0	205	
70	0	70	221	0	
70	1	70	218	146	
70	3	70	209	180	
70	5	70	196	198	
70	7	70	177	211	
70	10	70	0	224	
100	0	100	251	0	
100	1	100	247	173	
100	3	100	238	210	
100	5	100	226	228	
100	7	100	208	241	
100	10	100	0	254	
```

## Pivot matrix (non-zero brightness only)

Each cell is `leda / ledb` from the canonical TSV above; 0% rows are excluded (see note 1 below).

| `brightness_pct` \ `warmth_step` | `0` | `1` | `3` | `5` | `7` | `10` |
| :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| 1 | 48 / 0 | 44 / 1 | 31 / 1 | 12 / 19 | 2 / 38 | 0 / 54 |
| 10 | 130 / 0 | 126 / 47 | 117 / 90 | 106 / 108 | 87 / 119 | 0 / 131 |
| 30 | 178 / 0 | 175 / 106 | 170 / 143 | 159 / 160 | 142 / 172 | 0 / 180 |
| 50 | 202 / 0 | 198 / 128 | 189 / 165 | 177 / 179 | 164 / 192 | 0 / 205 |
| 70 | 221 / 0 | 218 / 146 | 209 / 180 | 196 / 198 | 177 / 211 | 0 / 224 |
| 100 | 251 / 0 | 247 / 173 | 238 / 210 | 226 / 228 | 208 / 241 | 0 / 254 |

## Method and original notes

- Header note (verbatim): `沒顯示數字 不直接拉bar細調 靠點左右圖案調整可點10次` — native UI shows no numbers; warmth is stepped `0..10` via left/right icons rather than fine bar dragging.
- First 0% row note (verbatim): `led 0 等於關背光 leda ledb 似乎殘留稍早的設定` — retained in canonical TSV row `0 / 0`.
- All other note cells were empty.

## Anomalies and caveats

1. **0% channel retention (original order):** The first 0% row (`warmth_step=0`) recorded `led=0, leda=0, ledb=254`, matching the preceding `100% / warmth_step=10` measurement and confirming `led=0` does not clear channel registers (see SSOT §4). The next five 0% rows recorded `0, 0, 0`; when/why they cleared is unknown. Do not derive mixing curves from 0% rows.
2. **Endpoint zeroes:** At non-zero brightness, `ledb=0` at `warmth_step=0` and `leda=0` at `warmth_step=10`.
3. **Small values preserved:** `ledb=1` at `1%` / steps `1` and `3` are kept verbatim.
4. **Unsampled combinations:** Steps `2, 4, 6, 8, 9` and other brightness values were not sampled; use the SSOT §4 formula for them.

## Cross-check (at archive time)

- All 36 non-zero rows match [native_matrix.tsv](../../../tests/fixtures/hardware/lm3630a/native_matrix.tsv) verbatim (the full matrix is no longer inline in SSOT §4).
- The extra `11% / warmth_step=0` row (`leda=134, ledb=0`) in `native_matrix.tsv` is a separate anchor not present in this recording (37 rows total in fixture).
- The 6 zero-percent rows exist only in this file, not in `native_matrix.tsv`.

## Appendix: Raw TSV (original order and values)

```tsv
	沒顯示數字 不直接拉bar細調 靠點左右圖案調整可點10次 				
亮度(%)	自然光(靠左白設為0 靠右黃設為10)	led	leda	ledb	
10	0	10	130	0	
10	1	10	126	47	
10	3	10	117	90	
10	5	10	106	108	
10	7	10	87	119	
10	10	10	0	131	
30	0	30	178	0	
30	1	30	175	106	
30	3	30	170	143	
30	5	30	159	160	
30	7	30	142	172	
30	10	30	0	180	
50	0	50	202	0	
50	1	50	198	128	
50	3	50	189	165	
50	5	50	177	179	
50	7	50	164	192	
50	10	50	0	205	
70	0	70	221	0	
70	1	70	218	146	
70	3	70	209	180	
70	5	70	196	198	
70	7	70	177	211	
70	10	70	0	224	
100	0	100	251	0	
100	1	100	247	173	
100	3	100	238	210	
100	5	100	226	228	
100	7	100	208	241	
100	10	100	0	254	
0	0	0	0	254	led 0 等於關背光 leda ledb 似乎殘留稍早的設定
0	1	0	0	0	
0	3	0	0	0	
0	5	0	0	0	
0	7	0	0	0	
0	10	0	0	0	
1	0	1	48	0	
1	1	1	44	1	
1	3	1	31	1	
1	5	1	12	19	
1	7	1	2	38	
1	10	1	0	54	
```
