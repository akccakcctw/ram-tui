/** pid 底下所有子孫（不含自己） */
export function descendants(pid: number, children: Map<number, number[]>): number[] {
  const out: number[] = [];
  // 記走過的：top 有、ps 沒有的 pid 0 會被記成自己的子行程，不擋會繞不完。
  const seen = new Set([pid]);
  const stack = [...(children.get(pid) ?? [])];
  while (stack.length) {
    const p = stack.pop()!;
    if (seen.has(p)) continue;
    seen.add(p);
    out.push(p);
    stack.push(...(children.get(p) ?? []));
  }
  return out;
}
