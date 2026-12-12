// 推理强度滑杆数学逻辑自测：node --experimental-strip-types scripts/test-effort.ts
import { levelPosition, nearestIndex, ratioFromClientX } from '../src/lib/effort.ts';

let fail = 0;
function eq(name: string, got: number, want: number) {
  const ok = Math.abs(got - want) < 1e-9;
  if (!ok) fail++;
  console.log(`${ok ? 'ok  ' : 'FAIL'} ${name}: got ${got}, want ${want}`);
}

// 比例换算：轨道左边缘 100px、宽 200px
eq('左端', ratioFromClientX(100, { left: 100, width: 200 }), 0);
eq('中点', ratioFromClientX(200, { left: 100, width: 200 }), 0.5);
eq('右端', ratioFromClientX(300, { left: 100, width: 200 }), 1);
eq('越界左', ratioFromClientX(-50, { left: 100, width: 200 }), 0);
eq('越界右', ratioFromClientX(999, { left: 100, width: 200 }), 1);
eq('零宽度', ratioFromClientX(150, { left: 100, width: 0 }), 0);

// 6 档（low/medium/high/xhigh/max/ultra）
eq('6档 0%', nearestIndex(0, 6), 0);
eq('6档 8%', nearestIndex(0.08, 6), 0);
eq('6档 12%', nearestIndex(0.12, 6), 1);
eq('6档 50%', nearestIndex(0.5, 6), 3);
eq('6档 100%', nearestIndex(1, 6), 5);
eq('6档 越界', nearestIndex(1.4, 6), 5);

// 5 档
eq('5档 50%', nearestIndex(0.5, 5), 2);
eq('5档 100%', nearestIndex(1, 5), 4);

// 单档与零档不能崩
eq('1档', nearestIndex(0.7, 1), 0);
eq('0档', nearestIndex(0.7, 0), 0);

// 档位位置必须与吸附下标对应
eq('位置 0/6', levelPosition(0, 6), 0);
eq('位置 5/6', levelPosition(5, 6), 100);
eq('位置 2/6', levelPosition(2, 6), 40);
eq('位置 0/5', levelPosition(0, 5), 0);
eq('位置 4/5', levelPosition(4, 5), 100);
eq('位置 单档', levelPosition(0, 1), 50);

// 一致性：对任意档数，吸附到的档位位置与指针比例的偏差不超过该档数下的半档
let bad = 0;
for (let n = 2; n <= 8; n++) {
  const halfStep = 0.5 / (n - 1);
  for (let r = 0; r <= 1.0001; r += 0.01) {
    const i = nearestIndex(r, n);
    const p = levelPosition(i, n) / 100;
    if (Math.abs(p - r) > halfStep + 1e-9) {
      bad++;
      if (bad <= 3) console.log(`FAIL n=${n} r=${r.toFixed(2)} -> 档位 ${i} 位置 ${p.toFixed(3)}`);
    }
  }
}
if (bad > 0) {
  fail++;
  console.log(`FAIL 吸附偏差超过半档，共 ${bad} 处`);
} else {
  console.log('ok   吸附偏差始终在该档数的半档以内（2~8 档全扫）');
}

console.log(fail === 0 ? '\n全部通过' : `\n${fail} 项失败`);
process.exit(fail === 0 ? 0 : 1);
