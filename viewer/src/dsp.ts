export interface WaveChannel {
  name: string;
  fs: number;
  data: number[];
}

export interface WavePayload {
  algo: "fft" | "raw" | string;
  channels: WaveChannel[];
}

/** 兼容旧格式 {algo, fs, data}，统一为多通道。 */
// eslint-disable-next-line @typescript-eslint/no-explicit-any
export function normalizePayload(raw: any): WavePayload {
  const algo = String(raw?.algo ?? "fft").toLowerCase();
  if (Array.isArray(raw?.channels)) {
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    return { algo, channels: raw.channels.filter((c: any) => Array.isArray(c?.data)) };
  }
  if (Array.isArray(raw?.data)) {
    return { algo, channels: [{ name: "buf", fs: raw.fs ?? 2_000_000, data: raw.data }] };
  }
  return { algo, channels: [] };
}

function nextPow2(n: number): number {
  let p = 1;
  while (p < n) p <<= 1;
  return p;
}

/**
 * 去直流 + Hann 窗 + 原位 Radix-2 FFT → 单边幅度谱 [freqHz, amplitude][]
 */
export function computeFftPoints(samples: number[], fs: number): [number, number][] {
  const len = samples.length;
  if (len < 2) return [];

  let mean = 0;
  for (let i = 0; i < len; i++) mean += samples[i];
  mean /= len;

  const N = nextPow2(len);
  const re = new Float64Array(N);
  const im = new Float64Array(N);

  let winSum = 0;
  for (let i = 0; i < len; i++) {
    const w = 0.5 - 0.5 * Math.cos((2 * Math.PI * i) / len);
    winSum += w;
    re[i] = (samples[i] - mean) * w;
  }

  // 位逆序置换
  let j = 0;
  for (let i = 1; i < N; i++) {
    let bit = N >> 1;
    while (j & bit) {
      j ^= bit;
      bit >>= 1;
    }
    j ^= bit;
    if (i < j) {
      const tr = re[i];
      re[i] = re[j];
      re[j] = tr;
    }
  }

  // Cooley-Tukey 蝶形运算
  for (let size = 2; size <= N; size <<= 1) {
    const half = size >> 1;
    const ang = (-2 * Math.PI) / size;
    const wStepRe = Math.cos(ang);
    const wStepIm = Math.sin(ang);

    for (let start = 0; start < N; start += size) {
      let wr = 1;
      let wi = 0;
      for (let k = 0; k < half; k++) {
        const evenIdx = start + k;
        const oddIdx = evenIdx + half;
        const tr = wr * re[oddIdx] - wi * im[oddIdx];
        const ti = wr * im[oddIdx] + wi * re[oddIdx];

        re[oddIdx] = re[evenIdx] - tr;
        im[oddIdx] = im[evenIdx] - ti;
        re[evenIdx] += tr;
        im[evenIdx] += ti;

        const nextWr = wr * wStepRe - wi * wStepIm;
        wi = wr * wStepIm + wi * wStepRe;
        wr = nextWr;
      }
    }
  }

  const scale = winSum > 0 ? 2.0 / winSum : 2.0 / N;
  const halfN = N >> 1;
  const df = fs / N;
  const out: [number, number][] = new Array(halfN);
  for (let k = 0; k < halfN; k++) {
    const mag = Math.hypot(re[k], im[k]) * (k === 0 ? scale * 0.5 : scale);
    out[k] = [k * df, mag];
  }
  return out;
}

export function computeRawPoints(samples: number[]): [number, number][] {
  const out: [number, number][] = new Array(samples.length);
  for (let i = 0; i < samples.length; i++) {
    out[i] = [i, samples[i]];
  }
  return out;
}
