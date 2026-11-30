export function fmtMem(mb: number): string {
  return mb >= 1024 ? `${(mb / 1024).toFixed(2)} GB` : `${Math.round(mb)} MB`;
}

/** 只留最大的單位：5 天、3 時、12 分 */
export function fmtAgeShort(sec: number): string {
  if (sec >= 86400) return `${Math.floor(sec / 86400)} 天`;
  if (sec >= 3600) return `${Math.floor(sec / 3600)} 時`;
  return `${Math.floor(sec / 60)} 分`;
}

/** 24 小時制 HH:MM:SS */
export function fmtClock(ms: number): string {
  const d = new Date(ms);
  return [d.getHours(), d.getMinutes(), d.getSeconds()].map((n) => String(n).padStart(2, '0')).join(':');
}

export function basename(path: string): string {
  return path.split('/').pop() ?? path;
}

export function shortPath(path: string, home = process.env.HOME ?? ''): string {
  return home && path.startsWith(home) ? `~${path.slice(home.length)}` : path;
}

export function truncate(text: string, max: number): string {
  return text.length > max ? `${text.slice(0, max - 1)}…` : text;
}
