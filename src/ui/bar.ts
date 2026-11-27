// 用量長條。純函式：長度跟用量成正比，1/8 字元精度。

/** 長條一律用這個顏色：單一數列只要一個顏色；紅、黃已經是可釋放／提醒的狀態色。 */
export const BAR_COLOR = 'cyan';

const PARTIAL = ['', '▏', '▎', '▍', '▌', '▋', '▊', '▉'];

/** mem 佔 max 的比例畫成 width 個字元寬的長條；0 是空字串，大於 0 至少一格 ▏ */
export function barOf(mem: number, max: number, width: number): string {
  if (width <= 0 || mem <= 0 || max <= 0) return '';
  const eighths = Math.min(width * 8, Math.max(1, Math.round((mem / max) * width * 8)));
  return '█'.repeat(Math.floor(eighths / 8)) + PARTIAL[eighths % 8];
}

/** 百分比欄寬：「100%」4 格，加兩格間距 */
export const PCT_W = 6;

/** mem 佔 total 的百分比，取整數；大於 0 而四捨五入是 0 的寫 <1% */
export function pctOf(mem: number, total: number): string {
  if (total <= 0 || mem <= 0) return '0%';
  const p = Math.round((mem * 100) / total);
  return p === 0 ? '<1%' : `${p}%`;
}

/** 名稱、用量、變化量、百分比之外剩下的寬度，再留 24 欄給最後的說明 */
const FIXED = 1 + 44 + 11 + 12 + 2 + PCT_W;
const MIN_EXTRA = 24;

/** 長條欄寬：終端少於 80 欄不畫，其餘介於 10 到 30 */
export function barWidth(columns: number): number {
  if (columns < 80) return 0;
  return Math.max(10, Math.min(30, columns - FIXED - MIN_EXTRA));
}
