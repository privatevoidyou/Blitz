/** 推理强度滑杆的纯数学逻辑，单独抽出来便于测试 */

export interface Rect {
  left: number;
  width: number;
}

/** 指针位置换算成 0..1 的比例，出了轨道就夹住 */
export function ratioFromClientX(clientX: number, rect: Rect): number {
  if (rect.width <= 0) return 0;
  const r = (clientX - rect.left) / rect.width;
  return Math.min(1, Math.max(0, r));
}

/** 比例换算成最近的档位下标 */
export function nearestIndex(ratio: number, n: number): number {
  if (n <= 1) return 0;
  return Math.min(n - 1, Math.max(0, Math.round(ratio * (n - 1))));
}

/** 第 i 档在轨道上的百分比位置 */
export function levelPosition(i: number, n: number): number {
  if (n <= 1) return 50;
  return (i / (n - 1)) * 100;
}
