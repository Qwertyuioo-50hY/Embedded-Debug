<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref } from "vue";
import * as echarts from "echarts/core";
import { LineChart } from "echarts/charts";
import {
  GridComponent,
  TooltipComponent,
  DataZoomInsideComponent,
} from "echarts/components";
import { CanvasRenderer } from "echarts/renderers";
import { getCurrentWindow, LogicalSize } from "@tauri-apps/api/window";
import {
  computeFftPoints,
  computeRawPoints,
  normalizePayload,
  type WaveChannel,
} from "./dsp";

echarts.use([
  LineChart,
  GridComponent,
  TooltipComponent,
  DataZoomInsideComponent,
  CanvasRenderer,
]);

// 多缓冲区波形配色
const PALETTE = ["#38bdf8", "#ff8fa3", "#7ee787", "#ffc857"];

const panelsEl = ref<HTMLDivElement | null>(null);
const channels = ref<WaveChannel[]>([]);
const algo = ref<"fft" | "raw">("fft");

const paletteOpen = ref(false);
const cmdInput = ref("");
const cmdError = ref(false);
const cmdEl = ref<HTMLInputElement | null>(null);
const history: string[] = [];
let histPos = 0;
let errTimer: number | null = null;

// 智能补全状态
const cycleBase = ref<string | null>(null);
const cycleIdx = ref(0);

const charts: echarts.ECharts[] = [];
let ws: WebSocket | null = null;
let reconnectTimer: number | null = null;
let resizeObs: ResizeObserver | null = null;

const colorOf = (i: number) => PALETTE[i % PALETTE.length];

const candidates = computed(() => {
  const nextAlgo = algo.value === "fft" ? "algo raw" : "algo fft";
  const curAlgo = algo.value === "fft" ? "algo fft" : "algo raw";
  return [
    "clear",
    "exit",
    "zoom in",
    "zoom out",
    "zoom reset",
    nextAlgo,
    curAlgo,
    "max",
    "min",
    "restore",
    "top on",
    "top off",
    "size 960 540",
  ];
});

function matchedList(prefix: string): string[] {
  const lower = prefix.toLowerCase();
  if (!lower) return [];
  return candidates.value.filter((c) => c.startsWith(lower));
}

const ghostSuffix = computed(() => {
  const val = cmdInput.value;
  if (!val) return "";
  const list = matchedList(val);
  if (list.length === 0) return "";
  const pick = list[0];
  return pick.length > val.length ? pick.slice(val.length) : "";
});

function formatFreq(hz: number): string {
  if (Math.abs(hz) >= 1_000_000) return `${(hz / 1_000_000).toFixed(2)}M`;
  if (Math.abs(hz) >= 1_000) return `${+(hz / 1_000).toFixed(1)}k`;
  return `${Math.round(hz)}`;
}

function hexToRgba(hex: string, a: number): string {
  const n = parseInt(hex.slice(1), 16);
  return `rgba(${(n >> 16) & 255}, ${(n >> 8) & 255}, ${n & 255}, ${a})`;
}

function buildOption(ch: WaveChannel, color: string) {
  const isFft = algo.value === "fft";
  const points = isFft ? computeFftPoints(ch.data, ch.fs || 2_000_000) : computeRawPoints(ch.data);
  const axisText = {
    color: "rgba(203, 213, 225, 0.65)",
    fontSize: 12,
    fontFamily: "Consolas, 'JetBrains Mono', monospace",
  };
  return {
    animation: false,
    grid: { left: 58, right: 20, top: 32, bottom: 28 },
    tooltip: {
      trigger: "axis",
      backgroundColor: "rgba(15, 23, 42, 0.88)",
      borderColor: "rgba(148, 163, 184, 0.22)",
      borderWidth: 1,
      padding: [6, 12],
      textStyle: {
        color: "#e2e8f0",
        fontFamily: "Consolas, 'JetBrains Mono', monospace",
        fontSize: 13,
      },
      formatter: (params: unknown) => {
        const arr = Array.isArray(params) ? params : [params];
        const p = arr[0] as { data?: [number, number] } | undefined;
        if (!p?.data) return "";
        const [x, y] = p.data;
        return isFft
          ? `${formatFreq(x)}Hz  |  ${y.toFixed(2)}`
          : `#${Math.round(x)}  |  ${y.toFixed(2)}`;
      },
      axisPointer: {
        type: "line",
        lineStyle: { color: hexToRgba(color, 0.45), width: 1, type: "dashed" },
      },
    },
    dataZoom: [
      {
        type: "inside",
        xAxisIndex: 0,
        filterMode: "none",
        zoomOnMouseWheel: true,
        moveOnMouseMove: true,
      },
    ],
    xAxis: {
      type: "value",
      min: "dataMin",
      max: "dataMax",
      axisLine: { lineStyle: { color: "rgba(148, 163, 184, 0.18)" } },
      axisTick: { show: false },
      splitLine: { lineStyle: { color: "rgba(148, 163, 184, 0.06)" } },
      axisLabel: {
        ...axisText,
        formatter: (v: number) => (isFft ? formatFreq(v) : `${Math.round(v)}`),
      },
    },
    yAxis: {
      type: "value",
      scale: !isFft,
      axisLine: { show: false },
      axisTick: { show: false },
      splitLine: { lineStyle: { color: "rgba(148, 163, 184, 0.06)" } },
      axisLabel: axisText,
    },
    series: [
      {
        type: "line",
        data: points,
        showSymbol: false,
        sampling: "lttb",
        lineStyle: { width: 1.7, color },
        areaStyle: {
          color: {
            type: "linear",
            x: 0,
            y: 0,
            x2: 0,
            y2: 1,
            colorStops: [
              { offset: 0, color: hexToRgba(color, 0.25) },
              { offset: 1, color: hexToRgba(color, 0) },
            ],
          },
        },
      },
    ],
  };
}

async function renderAll() {
  await nextTick();
  const nodes = panelsEl.value?.querySelectorAll<HTMLDivElement>(".chart-box") ?? [];
  while (charts.length > nodes.length) charts.pop()?.dispose();
  nodes.forEach((node, i) => {
    let c = charts[i];
    if (!c || c.getDom() !== node) {
      c?.dispose();
      c = echarts.init(node, undefined, { renderer: "canvas" });
      c.group = "wave";
      node.ondblclick = resetZoom;
      charts[i] = c;
    }
    c.resize();
    c.setOption(buildOption(channels.value[i], colorOf(i)), true);
  });
  echarts.connect("wave");
}

function connectWs() {
  if (ws) {
    try {
      ws.close();
    } catch {
      /* ignore */
    }
  }
  ws = new WebSocket("ws://127.0.0.1:9527");
  ws.onmessage = (ev) => {
    try {
      const payload = normalizePayload(JSON.parse(ev.data));
      if (payload.channels.length === 0) return;
      if (payload.algo === "fft" || payload.algo === "raw") algo.value = payload.algo;
      channels.value = payload.channels;
      renderAll();
    } catch {
      /* ignore malformed frame */
    }
  };
  ws.onclose = () => {
    reconnectTimer = window.setTimeout(connectWs, 800);
  };
  ws.onerror = () => ws?.close();
}

// ---------- 缩放 ----------
function zoomRange(): [number, number] {
  const dz = (charts[0]?.getOption() as { dataZoom?: { start: number; end: number }[] } | undefined)
    ?.dataZoom?.[0];
  return [dz?.start ?? 0, dz?.end ?? 100];
}

function applyZoom(start: number, end: number) {
  start = Math.max(0, start);
  end = Math.min(100, end);
  charts.forEach((c) => c.dispatchAction({ type: "dataZoom", start, end }));
}

function resetZoom() {
  applyZoom(0, 100);
}

function zoomBy(factor: number) {
  const [s, e] = zoomRange();
  const mid = (s + e) / 2;
  let half = ((e - s) / 2) * factor;
  half = Math.min(50, Math.max(0.05, half));
  applyZoom(mid - half, mid + half);
}

// ---------- 指令对话栏 ----------
function flashError() {
  cmdError.value = false;
  if (errTimer !== null) clearTimeout(errTimer);
  nextTick(() => {
    cmdError.value = true;
    errTimer = window.setTimeout(() => {
      cmdError.value = false;
    }, 360);
  });
}

function openPalette() {
  paletteOpen.value = true;
  cmdInput.value = "";
  cmdError.value = false;
  cycleBase.value = null;
  cycleIdx.value = 0;
  histPos = history.length;
  nextTick(() => cmdEl.value?.focus());
}

function closePalette() {
  paletteOpen.value = false;
  cycleBase.value = null;
}

async function runCommand(raw: string) {
  const line = raw.trim();
  if (!line) return closePalette();
  history.push(line);
  const [cmd, ...args] = line.split(/\s+/);
  const win = getCurrentWindow();
  try {
    switch (cmd.toLowerCase()) {
      case "exit":
      case "quit":
      case "q":
        await win.close();
        return;
      case "clear":
      case "cls":
        while (charts.length) charts.pop()?.dispose();
        channels.value = [];
        break;
      case "zoom": {
        const a = (args[0] ?? "reset").toLowerCase();
        if (a === "reset" || a === "fit") resetZoom();
        else if (a === "in") zoomBy(0.5);
        else if (a === "out") zoomBy(2);
        else if (Number(a) > 0) zoomBy(1 / Number(a));
        else throw new Error("bad zoom");
        break;
      }
      case "algo": {
        const a = (args[0] ?? "").toLowerCase();
        if (a !== "fft" && a !== "raw") throw new Error("bad algo");
        algo.value = a;
        await renderAll();
        break;
      }
      case "max":
        await win.maximize();
        break;
      case "min":
        await win.minimize();
        break;
      case "restore":
        await win.unmaximize();
        break;
      case "top":
        await win.setAlwaysOnTop((args[0] ?? "on").toLowerCase() !== "off");
        break;
      case "size": {
        const w = Number(args[0]);
        const h = Number(args[1]);
        if (!(w >= 300 && h >= 200)) throw new Error("bad size");
        await win.setSize(new LogicalSize(w, h));
        break;
      }
      default:
        throw new Error("unknown");
    }
    closePalette();
  } catch {
    flashError();
  }
}

function onInput() {
  cycleBase.value = null;
  cycleIdx.value = 0;
  cmdError.value = false;
}

function onCmdKey(e: KeyboardEvent) {
  if (e.key === "Enter") {
    runCommand(cmdInput.value);
    return;
  }
  if (e.key === "Tab") {
    e.preventDefault();
    const base = cycleBase.value ?? cmdInput.value;
    const list = base ? matchedList(base) : candidates.value;
    if (list.length === 0) return;
    if (cycleBase.value === null) {
      cycleBase.value = base;
      cycleIdx.value = 0;
    } else {
      cycleIdx.value = (cycleIdx.value + 1) % list.length;
    }
    cmdInput.value = list[cycleIdx.value];
    return;
  }
  if (e.key === "ArrowRight" && ghostSuffix.value) {
    const el = cmdEl.value;
    if (el && el.selectionStart === cmdInput.value.length && el.selectionEnd === cmdInput.value.length) {
      e.preventDefault();
      cmdInput.value += ghostSuffix.value;
      cycleBase.value = null;
      return;
    }
  }
  if (e.key === "ArrowUp" && history.length) {
    histPos = Math.max(0, histPos - 1);
    cmdInput.value = history[histPos] ?? "";
    cycleBase.value = null;
    e.preventDefault();
  } else if (e.key === "ArrowDown" && history.length) {
    histPos = Math.min(history.length, histPos + 1);
    cmdInput.value = history[histPos] ?? "";
    cycleBase.value = null;
    e.preventDefault();
  }
}

function onKeyDown(e: KeyboardEvent) {
  const k = e.key.toLowerCase();
  if ((e.ctrlKey && (k === "k" || k === "p")) || k === "f1") {
    e.preventDefault();
    paletteOpen.value ? closePalette() : openPalette();
  } else if (k === "escape" && paletteOpen.value) {
    closePalette();
  }
}

onMounted(() => {
  window.addEventListener("keydown", onKeyDown);
  resizeObs = new ResizeObserver(() => charts.forEach((c) => c.resize()));
  if (panelsEl.value) resizeObs.observe(panelsEl.value);
  connectWs();
});

onBeforeUnmount(() => {
  if (reconnectTimer !== null) clearTimeout(reconnectTimer);
  if (errTimer !== null) clearTimeout(errTimer);
  ws?.close();
  resizeObs?.disconnect();
  window.removeEventListener("keydown", onKeyDown);
  charts.forEach((c) => c.dispose());
});
</script>

<template>
  <div class="shell">
    <div class="glass-card">
      <div class="drag-bar" data-tauri-drag-region>
        <div class="drag-pill" data-tauri-drag-region></div>
      </div>

      <div ref="panelsEl" class="panels">
        <div v-for="(ch, i) in channels" :key="ch.name + i" class="panel">
          <span class="tag" :style="{ color: colorOf(i), borderColor: colorOf(i) }">{{ ch.name }}</span>
          <div class="chart-box"></div>
        </div>
      </div>

      <div v-if="paletteOpen" class="palette-layer" @mousedown.self="closePalette">
        <div class="cmd-wrap" :class="{ error: cmdError }">
          <div class="cmd-ghost" aria-hidden="true">
            <span class="ghost-typed">{{ cmdInput }}</span><span class="ghost-rest">{{ ghostSuffix }}</span>
          </div>
          <input
            ref="cmdEl"
            v-model="cmdInput"
            class="cmd-input"
            spellcheck="false"
            autocomplete="off"
            @input="onInput"
            @keydown="onCmdKey"
          />
        </div>
      </div>
    </div>
  </div>
</template>

<style>
html,
body,
#app {
  width: 100%;
  height: 100%;
  margin: 0;
  padding: 0;
  background: transparent !important;
  overflow: hidden;
  user-select: none;
  font-family: "Segoe UI Variable", "Segoe UI", sans-serif;
}

.shell {
  box-sizing: border-box;
  width: 100%;
  height: 100%;
  padding: 10px;
}

.glass-card {
  position: relative;
  width: 100%;
  height: 100%;
  border-radius: 20px;
  background: radial-gradient(
    120% 120% at 15% 0%,
    rgba(56, 189, 248, 0.09) 0%,
    rgba(15, 23, 42, 0.84) 55%,
    rgba(9, 13, 22, 0.9) 100%
  );
  border: 1px solid rgba(255, 255, 255, 0.11);
  box-shadow:
    0 10px 30px rgba(0, 0, 0, 0.42),
    inset 0 1px 0 rgba(255, 255, 255, 0.08);
  display: flex;
  flex-direction: column;
  overflow: hidden;
}

.drag-bar {
  height: 22px;
  width: 100%;
  display: flex;
  align-items: center;
  justify-content: center;
  cursor: grab;
  flex-shrink: 0;
}

.drag-bar:active {
  cursor: grabbing;
}

.drag-pill {
  width: 38px;
  height: 4px;
  border-radius: 999px;
  background: rgba(226, 232, 240, 0.18);
  transition: background 0.2s ease;
}

.drag-bar:hover .drag-pill {
  background: rgba(226, 232, 240, 0.34);
}

.panels {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
}

.panel {
  position: relative;
  flex: 1;
  min-height: 0;
  border-top: 1px solid rgba(148, 163, 184, 0.1);
}

.panel:first-child {
  border-top: none;
}

.tag {
  position: absolute;
  left: 60px;
  top: 6px;
  z-index: 2;
  padding: 2px 10px;
  font: 13px Consolas, "JetBrains Mono", monospace;
  border: 1px solid;
  border-radius: 999px;
  background: rgba(9, 13, 22, 0.42);
  pointer-events: none;
}

.chart-box {
  width: 100%;
  height: 100%;
}

/* 无遮罩、单层圆角、无边框、与主窗口同色 */
.palette-layer {
  position: absolute;
  inset: 0;
  z-index: 10;
  display: flex;
  justify-content: center;
  align-items: flex-start;
  padding-top: 14%;
  background: transparent;
}

.cmd-wrap {
  position: relative;
  width: min(460px, 82%);
  border-radius: 14px;
  background: rgba(15, 23, 42, 0.92);
  box-shadow: 0 12px 32px rgba(0, 0, 0, 0.45);
  transition: background 0.18s ease;
}

.cmd-wrap.error {
  background: rgba(68, 24, 34, 0.92);
  animation: shake 0.26s ease;
}

@keyframes shake {
  0%, 100% { transform: translateX(0); }
  25% { transform: translateX(-5px); }
  75% { transform: translateX(5px); }
}

.cmd-ghost,
.cmd-input {
  box-sizing: border-box;
  width: 100%;
  padding: 12px 18px;
  font: 16px/1.35 Consolas, "JetBrains Mono", monospace;
  letter-spacing: 0;
  white-space: pre;
}

.cmd-ghost {
  position: absolute;
  inset: 0;
  pointer-events: none;
  overflow: hidden;
}

.ghost-typed {
  color: transparent;
}

.ghost-rest {
  color: rgba(203, 213, 225, 0.34);
}

.cmd-input {
  position: relative;
  display: block;
  color: #e2e8f0;
  background: transparent;
  border: none;
  border-radius: 14px;
  outline: none;
  user-select: text;
}
</style>
