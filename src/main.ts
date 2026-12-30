import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { getVersion } from "@tauri-apps/api/app";
import { check, type Update } from "@tauri-apps/plugin-updater";
import { relaunch } from "@tauri-apps/plugin-process";
import { ask, open, save } from "@tauri-apps/plugin-dialog";
import { DualWetDryPlayer } from "./audioPlayer";
import { resolveColor } from "./color";
import { hint, initLang, label, onLangChange, say, t } from "./i18n";
import { showPlaying } from "./playButton";
import { initShell, isSettingsOpen } from "./shell";
import { currentTab, initTabs } from "./tabs";
import { handleTidyDrop, initTidyTab, isTidyBusy, tidyEngineRow } from "./tidyTab";
import { handleVoiceDrop, initVoiceTab, isVoiceBusy, voiceEngineRow } from "./voiceTab";

type EngineMode = "fast" | "studio";
type OutputFormat = "wav" | "flac" | "mp4";

interface ModelStatusInfo {
  mode: EngineMode;
  name: string;
  description: string;
  installed: boolean;
  sizeBytes: number;
  localPath: string | null;
}

interface SystemSummary {
  os: string;
  arch: string;
  hardwareLabel: string;
  models: ModelStatusInfo[];
}

interface ProcessedJobSummary {
  jobId: string;
  modeUsed: EngineMode;
  filePath: string;
  fileName: string;
  origSampleRate: number;
  channels: number;
  durationSecs: number;
  dualMonoOptimized: boolean;
  inputLufs: number;
  noiseReductionDb: number;
  processingMs: number;
  rtf: number;
  acceleratorUsed: string;
  waveformDry: number[];
  waveformClean: number[];
}

interface ExportJobResponse {
  outputPath: string;
  sampleRate: number;
}

interface QueueJob {
  id: string;
  filePath: string;
  fileName: string;
  targetMode: EngineMode;
  activeMode: EngineMode;
  status: "queued" | "processing" | "done" | "error";
  stage: string;
  percent: number | null;
  summary?: ProcessedJobSummary;
  summaries: Partial<Record<EngineMode, ProcessedJobSummary>>;
  exportedPath?: string;
  error?: string;
}

const isTauriRuntime = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

const player = new DualWetDryPlayer();
const jobs: QueueJob[] = [];
let selectedJobId: string | null = null;
let isBatchRunning = false;
let modelsCache: ModelStatusInfo[] = [];
let activeWaveformDry: number[] = [];
let activeWaveformClean: number[] = [];
let animFrameId = 0;
let resumeAfterSwitch: { sec: number; playing: boolean } | null = null;

// DOM Elements
const badgeFast = document.querySelector<HTMLElement>("#badge-fast")!;
const badgeStudio = document.querySelector<HTMLElement>("#badge-studio")!;
const openModelsBtn = document.querySelector<HTMLButtonElement>("#open-models-btn")!;
const modelsDialog = document.querySelector<HTMLDialogElement>("#models-dialog")!;
const modelManagerList = document.querySelector<HTMLElement>("#model-manager-list")!;
const downloadBox = document.querySelector<HTMLElement>("#dialog-download-box")!;
const downloadLabel = document.querySelector<HTMLElement>("#download-label")!;
const downloadPct = document.querySelector<HTMLElement>("#download-pct")!;
const downloadProgress = document.querySelector<HTMLProgressElement>("#download-progress")!;

const formatSelect = document.querySelector<HTMLSelectElement>("#format-select")!;
const autoExportCheck = document.querySelector<HTMLInputElement>("#auto-export-check")!;
const forceMonoCheck = document.querySelector<HTMLInputElement>("#force-mono-check")!;

const dropzone = document.querySelector<HTMLElement>("#dropzone")!;
const pickFilesBtn = document.querySelector<HTMLButtonElement>("#pick-files-btn")!;
const demoSignalBtn = document.querySelector<HTMLButtonElement>("#demo-signal-btn")!;

const previewTitle = document.querySelector<HTMLElement>("#preview-title")!;
const previewSubmeta = document.querySelector<HTMLElement>("#preview-submeta")!;
const telemetryStrip = document.querySelector<HTMLElement>("#telemetry-strip")!;
const metricMode = document.querySelector<HTMLElement>("#metric-mode")!;

const waveformCanvas = document.querySelector<HTMLCanvasElement>("#waveform-canvas")!;
const seekSlider = document.querySelector<HTMLInputElement>("#seek-slider")!;
const playBtn = document.querySelector<HTMLButtonElement>("#play-btn")!;
const abBtn = document.querySelector<HTMLButtonElement>("#ab-btn")!;
const timeReadout = document.querySelector<HTMLElement>("#time-readout")!;
const strengthSlider = document.querySelector<HTMLInputElement>("#strength-slider")!;
const strengthOutput = document.querySelector<HTMLElement>("#strength-output")!;
const exportCurrentBtn = document.querySelector<HTMLButtonElement>("#export-current-btn")!;

const queueCount = document.querySelector<HTMLElement>("#queue-count")!;
const queueList = document.querySelector<HTMLUListElement>("#queue-list")!;
const cancelBatchBtn = document.querySelector<HTMLButtonElement>("#cancel-batch-btn")!;
const clearQueueBtn = document.querySelector<HTMLButtonElement>("#clear-queue-btn")!;
const liveStatus = document.querySelector<HTMLElement>("#live-status")!;

/* ==========================================================================
   Slider CSS Custom Property Sync (modern-web-guidance: slider)
   ========================================================================== */
function syncSliderProps(slider: HTMLInputElement): void {
  slider.style.setProperty("--attr-min", slider.min || "0");
  slider.style.setProperty("--attr-max", slider.max || "100");
  slider.style.setProperty("--control-value", slider.value);
}

for (const s of [strengthSlider, seekSlider]) {
  syncSliderProps(s);
}

/* ==========================================================================
   Dialog Fallbacks & ReturnValue Reset (modern-web-guidance: dialog)
   ========================================================================== */
if (!("commandForElement" in HTMLButtonElement.prototype)) {
  openModelsBtn.addEventListener("click", () => {
    if (!modelsDialog.open) {
      modelsDialog.showModal();
    }
  });
}

if (!("closedBy" in HTMLDialogElement.prototype)) {
  const outside = (e: PointerEvent, dialog: HTMLDialogElement) => {
    const r = dialog.getBoundingClientRect();
    return e.clientX < r.left || e.clientX > r.right || e.clientY < r.top || e.clientY > r.bottom;
  };
  for (const dialog of document.querySelectorAll<HTMLDialogElement>('dialog[closedby="any"]')) {
    let pressedOutside = false;
    dialog.addEventListener("pointerdown", (e) => {
      pressedOutside = outside(e, dialog);
    });
    dialog.addEventListener("pointerup", (e) => {
      if (pressedOutside && outside(e, dialog)) {
        dialog.close();
      }
    });
  }
}

modelsDialog.addEventListener("close", () => {
  modelsDialog.returnValue = "";
});

/* ==========================================================================
   Helpers & Filename Truncation Preserving Extension (single-line-overflow)
   ========================================================================== */
function safeNum(val: unknown, fallback = 0): number {
  return typeof val === "number" && Number.isFinite(val) ? val : fallback;
}

function formatBytes(bytes: number): string {
  return `${(safeNum(bytes) / (1024 * 1024)).toFixed(0)} MB`;
}

function formatTime(sec: number): string {
  const s = Math.max(0, Math.floor(sec));
  const m = Math.floor(s / 60);
  const rem = s % 60;
  return `${m}:${rem.toString().padStart(2, "0")}`;
}

function modeSimpleName(mode: EngineMode): string {
  return mode === "studio" ? "Jernih Studio" : "Jernih Cepat";
}

function cacheKey(jobId: string, mode: EngineMode): string {
  return `${jobId}:${mode}`;
}

function getSelectedMode(): EngineMode {
  const checked = document.querySelector<HTMLInputElement>('input[name="engine-mode"]:checked');
  return (checked?.value as EngineMode) || "fast";
}

function announcePolite(message: string): void {
  say(liveStatus, message);
}

function createFilenameElement(fullName: string): HTMLSpanElement {
  const outer = document.createElement("span");
  outer.className = "filename";
  const dotIdx = fullName.lastIndexOf(".");
  if (dotIdx > 0 && dotIdx < fullName.length - 1) {
    const stem = document.createElement("span");
    stem.textContent = fullName.slice(0, dotIdx);
    outer.appendChild(stem);
    outer.appendChild(document.createTextNode(fullName.slice(dotIdx)));
  } else {
    const stem = document.createElement("span");
    stem.textContent = fullName;
    outer.appendChild(stem);
  }
  return outer;
}

/* ==========================================================================
   Waveform Canvas Renderer (with live system dark-mode listener)
   ========================================================================== */
function drawWaveform(): void {
  const dpr = window.devicePixelRatio || 1;
  const rect = waveformCanvas.getBoundingClientRect();
  const w = Math.max(300, Math.floor(rect.width * dpr));
  const h = Math.max(80, Math.floor(rect.height * dpr));
  if (waveformCanvas.width !== w || waveformCanvas.height !== h) {
    waveformCanvas.width = w;
    waveformCanvas.height = h;
  }

  const ctx = waveformCanvas.getContext("2d");
  if (!ctx) return;
  ctx.clearRect(0, 0, w, h);

  const brandColor = resolveColor("--md-primary", "#006a60");
  const dryColor = resolveColor("--md-outline", "#6f7977");
  const borderColor = resolveColor("--md-outline", "#6f7977");

  const midY = h / 2;

  if (activeWaveformDry.length === 0) {
    ctx.strokeStyle = borderColor;
    ctx.lineWidth = Math.max(1, dpr);
    ctx.setLineDash([4 * dpr, 4 * dpr]);
    ctx.beginPath();
    ctx.moveTo(16 * dpr, midY);
    ctx.lineTo(w - 16 * dpr, midY);
    ctx.stroke();
    ctx.setLineDash([]);
    return;
  }

  const n = activeWaveformDry.length;
  const barGap = 2 * dpr;
  const step = w / n;
  const barW = Math.max(1.5 * dpr, step - barGap);
  const wet = abBtn.getAttribute("aria-pressed") === "true" ? 0 : Number(strengthSlider.value) / 100;

  ctx.fillStyle = dryColor;
  ctx.globalAlpha = 0.36;
  for (let i = 0; i < n; i++) {
    const amp = Math.max(0.02, activeWaveformDry[i]) * (h * 0.44);
    const x = i * step + barGap * 0.5;
    ctx.fillRect(x, midY - amp, barW, amp * 2);
  }

  ctx.fillStyle = brandColor;
  ctx.globalAlpha = 0.92;
  for (let i = 0; i < n; i++) {
    const cleanVal = activeWaveformClean[i] ?? activeWaveformDry[i];
    const blended = activeWaveformDry[i] * (1 - wet) + cleanVal * wet;
    const amp = Math.max(0.015, blended) * (h * 0.44);
    const x = i * step + barGap * 0.5;
    ctx.fillRect(x, midY - amp, barW, amp * 2);
  }
  ctx.globalAlpha = 1;

  const dur = player.getDuration();
  if (dur > 0) {
    const progress = Math.min(1, Math.max(0, player.getCurrentTime() / dur));
    const px = progress * w;
    ctx.fillStyle = resolveColor("--md-on-surface", "#dde4e1");
    ctx.fillRect(px - 1 * dpr, 0, 2 * dpr, h);
  }
}

function updatePlaybackLoop(): void {
  if (player.isPlaying()) {
    const cur = player.getCurrentTime();
    const dur = player.getDuration();
    if (dur > 0) {
      seekSlider.value = String(Math.round((cur / dur) * 1000));
      syncSliderProps(seekSlider);
      timeReadout.textContent = `${formatTime(cur)} / ${formatTime(dur)}`;
    }
    drawWaveform();
    animFrameId = requestAnimationFrame(updatePlaybackLoop);
  }
}

player.onEnded = () => {
  cancelAnimationFrame(animFrameId);
  showPlaying(playBtn, false, "");
  seekSlider.value = "0";
  syncSliderProps(seekSlider);
  timeReadout.textContent = `0:00 / ${formatTime(player.getDuration())}`;
  drawWaveform();
};

window.matchMedia("(prefers-color-scheme: dark)").addEventListener("change", () => drawWaveform());
window.addEventListener("resize", () => drawWaveform());

/* ==========================================================================
   Model Management UI
   ========================================================================== */
const CHECK_ICON =
  '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="m8 12.300 2.700 2.700L16 9.500"/></svg>';
const DOWNLOAD_ICON =
  '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 4v11m-4.500-4.500L12 15l4.500-4.500M5 20h14"/></svg>';

/** Penanda di kartu mode: centang bila siap dipakai, ikon unduh dan ukurannya bila belum. */
function showModelState(node: HTMLElement, model: ModelStatusInfo): void {
  const text = model.installed ? "Siap dipakai" : `Belum terpasang, unduhan ${formatBytes(model.sizeBytes)}`;
  node.innerHTML = model.installed ? CHECK_ICON : DOWNLOAD_ICON;
  if (!model.installed) node.append(formatBytes(model.sizeBytes));
  node.classList.toggle("ready", model.installed);
  label(node, text);
  hint(node, text);
}

/** Tanda "Terpasang" di dialog Unduhan. */
function installedNote(): HTMLElement {
  const note = document.createElement("span");
  note.className = "installed-note";
  note.innerHTML = CHECK_ICON;
  const text = document.createElement("span");
  say(text, "Terpasang");
  note.append(text);
  return note;
}

function updateModelBadges(): void {
  const fast = modelsCache.find((m) => m.mode === "fast");
  const studio = modelsCache.find((m) => m.mode === "studio");
  if (fast) showModelState(badgeFast, fast);
  if (studio) showModelState(badgeStudio, studio);
  renderModelDialogRows();
}

function renderModelDialogRows(): void {
  modelManagerList.replaceChildren();
  for (const m of modelsCache) {
    const row = document.createElement("div");
    row.className = "model-row";

    const info = document.createElement("div");
    info.className = "model-row-info";
    const title = document.createElement("strong");
    say(title, `${modeSimpleName(m.mode)} (${formatBytes(m.sizeBytes)})`);
    const desc = document.createElement("p");
    say(desc, m.description);
    info.append(title, desc);

    if (m.installed) {
      row.append(info, installedNote());
    } else {
      const actionBtn = document.createElement("button");
      actionBtn.type = "button";
      actionBtn.className = "primary-btn small-btn";
      say(actionBtn, "Pasang");
      actionBtn.addEventListener("click", () => void triggerModelDownload(m.mode));
      row.append(info, actionBtn);
    }
    modelManagerList.appendChild(row);
  }
  for (const row of [tidyEngineRow(), voiceEngineRow()]) if (row) modelManagerList.appendChild(row);
}

async function triggerModelDownload(mode: EngineMode): Promise<void> {
  if (!isTauriRuntime) return;
  downloadBox.hidden = false;
  say(downloadLabel, `Menyiapkan ${modeSimpleName(mode)}…`);
  downloadPct.textContent = "0%";
  downloadProgress.removeAttribute("value");

  try {
    await invoke<ModelStatusInfo>("download_model", { mode });
    modelsCache = await invoke<ModelStatusInfo[]>("list_models");
    updateModelBadges();
    announcePolite(`Mesin ${modeSimpleName(mode)} sudah siap digunakan tanpa internet.`);
  } catch (err) {
    announcePolite(`Gagal mengunduh: ${String(err)}`);
  } finally {
    downloadBox.hidden = true;
  }
}

/* ==========================================================================
   Batch Queue & Processing
   ========================================================================== */
function renderQueue(): void {
  say(queueCount, `${jobs.length} file`);
  clearQueueBtn.disabled = !jobs.some((j) => j.status === "done" || j.status === "error");
  cancelBatchBtn.hidden = !isBatchRunning;

  queueList.replaceChildren();
  if (jobs.length === 0) {
    const empty = document.createElement("li");
    empty.className = "queue-empty";
    say(empty, "Belum ada rekaman. Anda bisa memasukkan satu atau banyak file sekaligus.");
    queueList.appendChild(empty);
    return;
  }

  for (const job of jobs) {
    const li = document.createElement("li");
    li.className = `queue-item${job.id === selectedJobId ? " active-item" : ""}`;
    li.tabIndex = 0;

    const mainCol = document.createElement("div");
    mainCol.className = "queue-item-main";
    mainCol.appendChild(createFilenameElement(job.fileName));

    const sub = document.createElement("div");
    sub.className = `queue-sub${job.status === "error" ? " error-text" : ""}`;
    if (job.status === "done" && job.summary) {
      const savedNote = job.exportedPath ? " • Sudah disimpan" : "";
      const dur = formatTime(safeNum(job.summary.durationSecs));
      say(sub, `${modeSimpleName(job.activeMode)} • Durasi ${dur}${savedNote}`);
    } else if (job.status === "error") {
      say(sub, job.error || "Gagal memproses rekaman");
    } else {
      say(sub, "Sedang disiapkan…");
    }
    mainCol.appendChild(sub);

    mainCol.addEventListener("click", () => {
      if (job.status === "done") void selectJobForPreview(job.id);
    });
    li.addEventListener("keydown", (ev) => {
      if ((ev.key === "Enter" || ev.key === " ") && job.status === "done") {
        ev.preventDefault();
        void selectJobForPreview(job.id);
      }
    });

    const progCol = document.createElement("div");
    progCol.className = "queue-progress-col";
    const stageLbl = document.createElement("span");
    stageLbl.className = "queue-stage-label";
    say(stageLbl, job.stage);

    const prog = document.createElement("progress");
    prog.max = 100;
    label(prog, `Kemajuan ${job.fileName}`);
    if (job.percent === null) {
      prog.removeAttribute("value");
    } else {
      prog.value = job.percent;
    }
    progCol.append(stageLbl, prog);

    const actions = document.createElement("div");
    actions.className = "queue-row-actions";

    if (job.status === "done") {
      const previewBtn = document.createElement("button");
      previewBtn.type = "button";
      previewBtn.className = "ghost-btn small-btn";
      say(previewBtn, "Putar");
      previewBtn.addEventListener("click", () => void selectJobForPreview(job.id));

      const saveBtn = document.createElement("button");
      saveBtn.type = "button";
      saveBtn.className = "secondary-btn small-btn";
      say(saveBtn, "Simpan…");
      saveBtn.addEventListener("click", () => void exportJobAs(job.id));

      actions.append(previewBtn, saveBtn);
    }

    const delBtn = document.createElement("button");
    delBtn.type = "button";
    delBtn.className = "ghost-btn small-btn";
    say(delBtn, "×");
    label(delBtn, `Hapus ${job.fileName}`);
    delBtn.disabled = job.status === "processing";
    delBtn.addEventListener("click", () => removeJob(job.id));
    actions.appendChild(delBtn);

    li.append(mainCol, progCol, actions);
    queueList.appendChild(li);
  }
}

function enqueueFiles(paths: string[]): void {
  const mode = getSelectedMode();
  let added = 0;
  for (const filePath of paths) {
    if (!filePath) continue;
    const parts = filePath.split(/[/\\]/);
    const fileName = parts[parts.length - 1] || filePath;
    jobs.push({
      id: `job-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`,
      filePath,
      fileName,
      targetMode: mode,
      activeMode: mode,
      status: "queued",
      stage: "Menunggu giliran…",
      percent: 0,
      summaries: {},
    });
    added++;
  }
  if (added > 0) {
    renderQueue();
    void processNextQueuedJobs();
  }
}

async function processNextQueuedJobs(): Promise<void> {
  if (isBatchRunning || !isTauriRuntime) return;
  isBatchRunning = true;
  renderQueue();

  try {
    while (true) {
      const next = jobs.find((j) => j.status === "queued");
      if (!next) break;

      const runMode = next.targetMode;
      const runCacheKey = cacheKey(next.id, runMode);
      next.status = "processing";
      next.stage = `Menjernihkan (${modeSimpleName(runMode)})…`;
      next.percent = null;
      renderQueue();

      try {
        const summary = await invoke<ProcessedJobSummary>("process_audio_file", {
          request: {
            jobId: runCacheKey,
            filePath: next.filePath,
            mode: runMode,
            forceMono: forceMonoCheck.checked,
            preferHwAccel: true,
          },
        });

        next.status = "done";
        next.percent = 100;
        next.activeMode = runMode;
        next.summaries[runMode] = summary;
        next.summary = summary;
        next.stage = "Selesai";

        if (autoExportCheck.checked) {
          const exp = await invoke<ExportJobResponse>("export_enhanced_file", {
            request: {
              jobId: runCacheKey,
              outputPath: null,
              filePrefix: "rlyno-",
              fileSuffix: "",
              strength: Number(strengthSlider.value) / 100,
              format: formatSelect.value as OutputFormat,
              bitDepth: "24",
              sampleRate: 0,
            },
          });
          next.exportedPath = exp.outputPath;
          next.stage = "Selesai & disimpan";
        }

        modelsCache = await invoke<ModelStatusInfo[]>("list_models");
        updateModelBadges();

        renderQueue();
        await selectJobForPreview(next.id, runMode);
        announcePolite(
          `Selesai menjernihkan "${next.fileName}". Klik Putar untuk mendengar, atau klik Simpan Hasil.`
        );
      } catch (err) {
        next.status = "error";
        next.percent = 0;
        next.stage = "Gagal";
        next.error = String(err);
        renderQueue();
        announcePolite(`Gagal memproses ${next.fileName}: ${String(err)}`);
      }
    }
  } finally {
    isBatchRunning = false;
    renderQueue();
  }
}

async function selectJobForPreview(jobId: string, modeOverride?: EngineMode): Promise<void> {
  const job = jobs.find((j) => j.id === jobId);
  if (!job || !isTauriRuntime) return;

  const mode = modeOverride ?? job.activeMode;
  const s = job.summaries[mode] ?? job.summary;
  if (!s) return;

  job.activeMode = mode;
  job.summary = s;
  selectedJobId = jobId;
  renderQueue();

  const radio = document.querySelector<HTMLInputElement>(`input[name="engine-mode"][value="${mode}"]`);
  if (radio && !radio.checked) {
    radio.checked = true;
    document.querySelectorAll<HTMLElement>("[data-mode-card]").forEach((card) => {
      card.classList.toggle("selected", card.dataset.modeCard === mode);
    });
  }

  // Nama file milik pengguna tidak ikut diterjemahkan.
  delete previewTitle.dataset.t;
  previewTitle.textContent = s.fileName;
  say(previewSubmeta, `Durasi ${formatTime(safeNum(s.durationSecs))} • Geser Tingkat Kejernihan atau klik Suara Asli untuk membandingkan.`);

  telemetryStrip.hidden = false;
  say(metricMode, `Mode: ${modeSimpleName(mode)}`);

  activeWaveformDry = s.waveformDry;
  activeWaveformClean = s.waveformClean;

  const key = cacheKey(jobId, mode);
  const [dryBuf, cleanBuf] = await Promise.all([
    invoke<ArrayBuffer>("get_preview_wav", { jobId: key, variant: "dry" }),
    invoke<ArrayBuffer>("get_preview_wav", { jobId: key, variant: "clean" }),
  ]);

  await player.loadWavPair(dryBuf, cleanBuf);
  player.setStrength(Number(strengthSlider.value) / 100);
  enablePlayerControls(player.getDuration());

  if (resumeAfterSwitch) {
    const { sec, playing } = resumeAfterSwitch;
    resumeAfterSwitch = null;
    player.seek(sec);
    const dur = player.getDuration();
    if (dur > 0) {
      seekSlider.value = String(Math.round((sec / dur) * 1000));
      syncSliderProps(seekSlider);
      timeReadout.textContent = `${formatTime(sec)} / ${formatTime(dur)}`;
    }
    if (playing) {
      await player.play();
      showPlaying(playBtn, true, "");
      animFrameId = requestAnimationFrame(updatePlaybackLoop);
    }
  }

  drawWaveform();
}

async function switchActiveJobToMode(newMode: EngineMode): Promise<void> {
  if (!selectedJobId || !isTauriRuntime) return;
  const job = jobs.find((j) => j.id === selectedJobId);
  if (!job || job.status === "processing") return;

  resumeAfterSwitch = {
    sec: player.getCurrentTime(),
    playing: player.isPlaying(),
  };
  if (resumeAfterSwitch.playing) {
    player.pause();
    cancelAnimationFrame(animFrameId);
    showPlaying(playBtn, false, "");
  }

  if (job.summaries[newMode]) {
    await selectJobForPreview(job.id, newMode);
    announcePolite(`Beralih ke mode ${modeSimpleName(newMode)}.`);
    return;
  }

  job.targetMode = newMode;
  job.status = "queued";
  job.stage = `Menjernihkan (${modeSimpleName(newMode)})…`;
  job.percent = 0;
  renderQueue();
  await processNextQueuedJobs();
}

function enablePlayerControls(duration: number): void {
  playBtn.disabled = false;
  showPlaying(playBtn, false, "");
  abBtn.disabled = false;
  seekSlider.disabled = false;
  seekSlider.value = "0";
  syncSliderProps(seekSlider);
  exportCurrentBtn.disabled = !selectedJobId;
  timeReadout.textContent = `0:00 / ${formatTime(duration)}`;
}

async function exportJobAs(jobId: string): Promise<void> {
  const job = jobs.find((j) => j.id === jobId);
  if (!job || !isTauriRuntime) return;

  const fmt = formatSelect.value as OutputFormat;
  const stem = job.fileName.replace(/\.[^.]+$/, "");
  const defaultName = `rlyno-${stem}.${fmt}`;

  const chosen = await save({
    defaultPath: defaultName,
    filters: [{ name: fmt.toUpperCase(), extensions: [fmt] }],
  });
  if (!chosen) return;

  try {
    const res = await invoke<ExportJobResponse>("export_enhanced_file", {
      request: {
        jobId: cacheKey(jobId, job.activeMode),
        outputPath: chosen,
        filePrefix: "rlyno-",
        fileSuffix: "",
        strength: Number(strengthSlider.value) / 100,
        format: fmt,
        bitDepth: "24",
        sampleRate: 0,
      },
    });
    job.exportedPath = res.outputPath;
    job.stage = "Selesai & disimpan";
    renderQueue();
    announcePolite(`Berhasil disimpan ke: ${res.outputPath}`);
  } catch (err) {
    announcePolite(`Gagal menyimpan file: ${String(err)}`);
  }
}

function removeJob(jobId: string): void {
  const idx = jobs.findIndex((j) => j.id === jobId);
  if (idx === -1) return;
  jobs.splice(idx, 1);
  if (isTauriRuntime) {
    void invoke("remove_cached_job", { jobId });
  }
  if (selectedJobId === jobId) {
    selectedJobId = null;
    player.stop();
    activeWaveformDry = [];
    activeWaveformClean = [];
    say(previewTitle, "Belum ada rekaman dipilih");
    say(previewSubmeta, "Pilih file rekaman di atas untuk mendengarkan perbedaan sebelum dan sesudah dijernihkan.");
    telemetryStrip.hidden = true;
    playBtn.disabled = true;
    abBtn.disabled = true;
    seekSlider.disabled = true;
    exportCurrentBtn.disabled = true;
    drawWaveform();
  }
  renderQueue();
}

/* ==========================================================================
   Event Listeners & Shortcuts
   ========================================================================== */
document.querySelectorAll<HTMLInputElement>('input[name="engine-mode"]').forEach((radio) => {
  radio.addEventListener("change", () => {
    const chosenMode = getSelectedMode();
    document.querySelectorAll<HTMLElement>("[data-mode-card]").forEach((card) => {
      card.classList.toggle("selected", card.dataset.modeCard === chosenMode);
    });
    void switchActiveJobToMode(chosenMode);
  });
});

strengthSlider.addEventListener("input", () => {
  syncSliderProps(strengthSlider);
  const pct = Number(strengthSlider.value);
  strengthOutput.textContent = `${pct}%`;
  strengthSlider.setAttribute("aria-valuetext", t(`${pct} persen kejernihan`));
  player.setStrength(pct / 100);
  drawWaveform();
});

seekSlider.addEventListener("input", () => {
  syncSliderProps(seekSlider);
  const dur = player.getDuration();
  if (dur > 0) {
    const target = (Number(seekSlider.value) / 1000) * dur;
    player.seek(target);
    timeReadout.textContent = `${formatTime(target)} / ${formatTime(dur)}`;
    drawWaveform();
  }
});

waveformCanvas.addEventListener("click", (ev) => {
  if (!player.hasAudio()) return;
  const rect = waveformCanvas.getBoundingClientRect();
  const frac = Math.max(0, Math.min(1, (ev.clientX - rect.left) / rect.width));
  const target = frac * player.getDuration();
  player.seek(target);
  seekSlider.value = String(Math.round(frac * 1000));
  syncSliderProps(seekSlider);
  timeReadout.textContent = `${formatTime(target)} / ${formatTime(player.getDuration())}`;
  drawWaveform();
});

playBtn.addEventListener("click", () => {
  if (!player.hasAudio()) return;
  if (player.isPlaying()) {
    player.pause();
    cancelAnimationFrame(animFrameId);
    showPlaying(playBtn, false, "");
  } else {
    void player.play().then(() => {
      showPlaying(playBtn, true, "");
      animFrameId = requestAnimationFrame(updatePlaybackLoop);
    });
  }
});

abBtn.addEventListener("click", () => {
  const nextBypass = abBtn.getAttribute("aria-pressed") !== "true";
  abBtn.setAttribute("aria-pressed", String(nextBypass));
  say(abBtn, nextBypass ? "Sedang: Asli" : "Suara Asli");
  player.setBypassOriginal(nextBypass);
  drawWaveform();
});

exportCurrentBtn.addEventListener("click", () => {
  if (selectedJobId) {
    void exportJobAs(selectedJobId);
  }
});

pickFilesBtn.addEventListener("click", async () => {
  if (!isTauriRuntime) {
    demoSignalBtn.click();
    return;
  }
  const picked = await open({
    multiple: true,
    filters: [
      {
        name: t("Rekaman Suara & Video HP"),
        extensions: [
          "mp4",
          "m4a",
          "mov",
          "m4v",
          "3gp",
          "wav",
          "mp3",
          "flac",
          "aac",
          "ogg",
          "opus",
          "webm",
          "mkv",
          "aiff",
          "aif",
          "caf",
        ],
      },
    ],
  });
  if (!picked) return;
  enqueueFiles(Array.isArray(picked) ? picked : [picked]);
});

demoSignalBtn.addEventListener("click", async () => {
  if (isTauriRuntime) {
    try {
      const samplePath = await invoke<string>("get_sample_audio_path");
      const existing = jobs.find((j) => j.filePath === samplePath);
      if (existing) {
        selectedJobId = existing.id;
        await switchActiveJobToMode(getSelectedMode());
      } else {
        enqueueFiles([samplePath]);
      }
      return;
    } catch {
      // Fallback outside Tauri
    }
  }

  selectedJobId = null;
  const demo = player.loadSyntheticDemo();
  player.setStrength(Number(strengthSlider.value) / 100);
  activeWaveformDry = demo.peaksDry;
  activeWaveformClean = demo.peaksClean;
  say(previewTitle, "Contoh Rekaman Suara Bising");
  say(previewSubmeta, "Tekan Putar dan geser Tingkat Kejernihan untuk merasakan perbedaannya.");
  telemetryStrip.hidden = false;
  say(metricMode, `Mode: ${modeSimpleName(getSelectedMode())}`);
  enablePlayerControls(demo.duration);
  exportCurrentBtn.disabled = true;
  drawWaveform();
});

cancelBatchBtn.addEventListener("click", () => {
  if (isTauriRuntime) void invoke("cancel_processing");
  for (const j of jobs) {
    if (j.status === "queued") {
      j.status = "error";
      j.stage = "Dibatalkan";
      j.error = "Dibatalkan";
    }
  }
  renderQueue();
});

clearQueueBtn.addEventListener("click", () => {
  for (let i = jobs.length - 1; i >= 0; i--) {
    if (jobs[i].status === "done" || jobs[i].status === "error") {
      if (isTauriRuntime) void invoke("remove_cached_job", { jobId: jobs[i].id });
      if (jobs[i].id === selectedJobId) selectedJobId = null;
      jobs.splice(i, 1);
    }
  }
  renderQueue();
});

window.addEventListener("keydown", (ev) => {
  if (currentTab() !== "clean" || isSettingsOpen()) return;
  const tag = (ev.target as HTMLElement | null)?.tagName;
  if (tag === "INPUT" || tag === "SELECT" || tag === "TEXTAREA" || modelsDialog.open) return;
  if (ev.code === "Space" && !playBtn.disabled) {
    ev.preventDefault();
    playBtn.click();
  } else if (ev.key.toLowerCase() === "b" && !abBtn.disabled) {
    ev.preventDefault();
    abBtn.click();
  }
});

dropzone.addEventListener("dragover", (e) => {
  e.preventDefault();
  dropzone.classList.add("drag-active");
});
dropzone.addEventListener("dragleave", () => dropzone.classList.remove("drag-active"));
dropzone.addEventListener("drop", (e) => {
  e.preventDefault();
  dropzone.classList.remove("drag-active");
});

/* ==========================================================================
   Bootstrap Desktop Bridge
   ========================================================================== */
async function bootstrap(): Promise<void> {
  drawWaveform();

  if (!isTauriRuntime) {
    modelsCache = [
      {
        mode: "fast",
        name: "Jernih Cepat",
        description: "Bersihkan suara berisik sekitar secara instan.",
        installed: true,
        sizeBytes: 10_602_000,
        localPath: null,
      },
      {
        mode: "studio",
        name: "Jernih Studio",
        description: "Hapus suara berisik sekaligus pantulan gema ruangan.",
        installed: true,
        sizeBytes: 94_268_636,
        localPath: null,
      },
    ];
    updateModelBadges();
    return;
  }

  const sys = await invoke<SystemSummary>("get_system_info");
  modelsCache = sys.models;
  updateModelBadges();

  await listen<{ jobId: string; stage: string; percent: number }>("enhance-progress", (ev) => {
    const baseId = ev.payload.jobId.split(":")[0];
    const job = jobs.find((j) => j.id === baseId || j.id === ev.payload.jobId);
    if (job) {
      job.percent = Math.round(ev.payload.percent);
      renderQueue();
    }
  });

  await listen<{
    mode: EngineMode;
    downloadedBytes: number;
    totalBytes: number;
    percent: number;
  }>("model-download-progress", (ev) => {
    downloadBox.hidden = false;
    const pct = Math.round(ev.payload.percent);
    downloadPct.textContent = `${pct}% (${formatBytes(ev.payload.downloadedBytes)} / ${formatBytes(ev.payload.totalBytes)})`;
    downloadProgress.value = pct;
  });

  await getCurrentWebview().onDragDropEvent((event) => {
    if (currentTab() !== "clean") {
      if (event.payload.type === "drop") (currentTab() === "tidy" ? handleTidyDrop : handleVoiceDrop)(event.payload.paths);
      return;
    }
    if (event.payload.type === "enter" || event.payload.type === "over") {
      dropzone.classList.add("drag-active");
    } else if (event.payload.type === "leave") {
      dropzone.classList.remove("drag-active");
    } else if (event.payload.type === "drop") {
      dropzone.classList.remove("drag-active");
      enqueueFiles(event.payload.paths);
    }
  });
}

/* ---------------- Ukuran Teks ---------------- */
const TEXT_SCALES = [1, 1.15, 1.3] as const;
const TEXT_SCALE_KEY = "rv-text-scale";
const textSizeInputs = Array.from(document.querySelectorAll<HTMLInputElement>('input[name="text-size"]'));
const isMacPlatform = /Mac/i.test(navigator.platform || navigator.userAgent);

function currentTextScale(): number {
  const v = parseFloat(getComputedStyle(document.documentElement).getPropertyValue("--text-scale"));
  return TEXT_SCALES.includes(v as (typeof TEXT_SCALES)[number]) ? v : 1;
}

function applyTextScale(scale: number): void {
  document.documentElement.style.setProperty("--text-scale", String(scale));
  for (const input of textSizeInputs) input.checked = parseFloat(input.value) === scale;
  try {
    localStorage.setItem(TEXT_SCALE_KEY, String(scale));
  } catch {
    /* penyimpanan tidak tersedia: pilihan tetap berlaku untuk sesi ini */
  }
  // Ukuran canvas bergantung pada ukuran huruf; gambar ulang gelombangnya.
  requestAnimationFrame(() => drawWaveform());
}

function stepTextScale(direction: 1 | -1): void {
  const i = TEXT_SCALES.indexOf(currentTextScale() as (typeof TEXT_SCALES)[number]);
  const next = TEXT_SCALES[Math.min(TEXT_SCALES.length - 1, Math.max(0, i + direction))];
  applyTextScale(next);
}

for (const input of textSizeInputs) {
  input.addEventListener("change", () => applyTextScale(parseFloat(input.value)));
}

window.addEventListener("keydown", (ev) => {
  const mod = isMacPlatform ? ev.metaKey : ev.ctrlKey;
  if (!mod || ev.altKey) return;
  if (ev.key === "=" || ev.key === "+") {
    ev.preventDefault();
    stepTextScale(1);
  } else if (ev.key === "-" || ev.key === "_") {
    ev.preventDefault();
    stepTextScale(-1);
  } else if (ev.key === "0") {
    ev.preventDefault();
    applyTextScale(1);
  }
});

const textSizeHint = document.getElementById("text-size-hint");
if (textSizeHint) {
  say(textSizeHint, isMacPlatform
    ? "Pintasan keyboard: ⌘ +  dan  ⌘ −"
    : "Pintasan keyboard: Ctrl +  dan  Ctrl −");
}
for (const input of textSizeInputs) input.checked = parseFloat(input.value) === currentTextScale();

/* ---------------- Kaca bawaan sistem ---------------- */
// macOS: title bar menyatu (Overlay), jadi beri ruang untuk tombol jendela.
if (isTauriRuntime && /Mac/i.test(navigator.platform || navigator.userAgent)) {
  document.documentElement.classList.add("platform-mac");
}
// Bila jendela mendapat vibrancy (macOS) / Mica (Windows 11), latar web dibuat tembus pandang.
if (isTauriRuntime) {
  void invoke<boolean>("native_glass_supported")
    .then((ok) => {
      if (ok) document.documentElement.classList.add("native-glass");
    })
    .catch(() => {});
}

/* ---------------- Pembaruan dalam aplikasi ---------------- */
const updateBanner = document.getElementById("update-banner") as HTMLElement;
const updateTitle = document.getElementById("update-title") as HTMLElement;
const updateDetail = document.getElementById("update-detail") as HTMLElement;
const updateProgress = document.getElementById("update-progress") as HTMLProgressElement;
const updateNowBtn = document.getElementById("update-now-btn") as HTMLButtonElement;
const updateLaterBtn = document.getElementById("update-later-btn") as HTMLButtonElement;
const checkUpdateBtn = document.getElementById("check-update-btn") as HTMLButtonElement;
const appVersionLabel = document.getElementById("app-version") as HTMLElement;
let pendingUpdate: Update | null = null;
let installingUpdate = false;

function formatMb(bytes: number): string {
  return `${(bytes / 1_048_576).toFixed(1)} MB`;
}

function showUpdateBanner(update: Update): void {
  pendingUpdate = update;
  say(updateTitle, `Versi baru tersedia: ${update.version}`);
  say(updateDetail, "Klik Perbarui sekarang untuk mengunduh. Anda akan ditanya dulu sebelum aplikasi dimulai ulang.");
  updateProgress.hidden = true;
  say(updateNowBtn, "Perbarui sekarang");
  updateNowBtn.disabled = false;
  updateLaterBtn.hidden = false;
  updateBanner.hidden = false;
}

async function checkForUpdate(manual: boolean): Promise<void> {
  if (!isTauriRuntime || installingUpdate || updateDownloaded) return;
  if (manual) {
    checkUpdateBtn.disabled = true;
    say(checkUpdateBtn, "Memeriksa…");
  }
  try {
    const update = await check();
    if (update) {
      showUpdateBanner(update);
    } else if (manual) {
      say(checkUpdateBtn, "Sudah versi terbaru");
      setTimeout(() => say(checkUpdateBtn, "Periksa pembaruan"), 3000);
    }
  } catch (err) {
    console.warn("[RLYNO-Voice] Cek pembaruan gagal:", err);
    if (manual) {
      say(checkUpdateBtn, "Gagal memeriksa — coba lagi");
      setTimeout(() => say(checkUpdateBtn, "Periksa pembaruan"), 4000);
    }
  } finally {
    if (manual) checkUpdateBtn.disabled = false;
  }
}

let updateDownloaded = false;

/** Langkah 1: unduh pembaruan (belum dipasang). */
async function downloadPendingUpdate(): Promise<void> {
  if (!pendingUpdate || installingUpdate) return;
  installingUpdate = true;
  updateNowBtn.disabled = true;
  updateLaterBtn.hidden = true;
  say(updateTitle, `Mengunduh versi ${pendingUpdate.version}…`);
  updateProgress.hidden = false;
  updateProgress.removeAttribute("value");
  let total = 0;
  let received = 0;
  try {
    await pendingUpdate.download((event) => {
      if (event.event === "Started") {
        total = event.data.contentLength ?? 0;
        say(updateDetail, total ? `0 / ${formatMb(total)}` : "Mengunduh…");
      } else if (event.event === "Progress") {
        received += event.data.chunkLength;
        if (total) {
          updateProgress.value = Math.min(100, (received / total) * 100);
          say(updateDetail, `${formatMb(received)} / ${formatMb(total)}`);
        }
      }
    });
    updateDownloaded = true;
    installingUpdate = false;
    showRestartPrompt();
    await confirmRestartForUpdate();
  } catch (err) {
    console.error("[RLYNO-Voice] Unduh pembaruan gagal:", err);
    installingUpdate = false;
    say(updateTitle, "Pembaruan gagal diunduh");
    say(updateDetail, "Periksa koneksi internet lalu coba lagi.");
    updateProgress.hidden = true;
    updateNowBtn.disabled = false;
    updateLaterBtn.hidden = false;
  }
}

/** Banner setelah unduhan selesai: pembaruan menunggu aplikasi dimulai ulang. */
function showRestartPrompt(): void {
  if (!pendingUpdate) return;
  say(updateTitle, `Versi ${pendingUpdate.version} siap dipasang`);
  say(updateDetail, "Mulai ulang aplikasi untuk menyelesaikan pembaruan.");
  updateProgress.hidden = true;
  say(updateNowBtn, "Mulai ulang sekarang");
  updateNowBtn.disabled = false;
  updateLaterBtn.hidden = false;
  updateBanner.hidden = false;
  say(checkUpdateBtn, "Mulai ulang untuk memperbarui");
}

/** Langkah 2: minta konfirmasi, lalu pasang dan buka ulang. */
async function confirmRestartForUpdate(): Promise<void> {
  if (!pendingUpdate || !updateDownloaded || installingUpdate) return;
  if (isBatchRunning || isVoiceBusy() || isTidyBusy()) {
    await ask(t("Rekaman masih diproses. Tunggu sampai selesai, lalu mulai ulang untuk memperbarui."), {
      title: "RLYNO-Voice",
      kind: "info",
      okLabel: t("Oke"),
    });
    return;
  }
  const yes = await ask(
    t(`Versi ${pendingUpdate.version} sudah diunduh.\n\nRLYNO-Voice akan ditutup sebentar lalu terbuka lagi. Rekaman yang belum disimpan akan hilang.`),
    { title: t("Mulai ulang untuk memperbarui?"), kind: "info", okLabel: t("Mulai ulang"), cancelLabel: t("Nanti") },
  );
  if (!yes) return; // banner tetap ada; pengguna bisa memulai ulang kapan saja
  installingUpdate = true;
  updateNowBtn.disabled = true;
  updateLaterBtn.hidden = true;
  say(updateTitle, "Memasang pembaruan…");
  say(updateDetail, "Aplikasi akan terbuka kembali sebentar lagi.");
  try {
    await pendingUpdate.install();
    await relaunch();
  } catch (err) {
    console.error("[RLYNO-Voice] Pemasangan pembaruan gagal:", err);
    installingUpdate = false;
    say(updateTitle, "Pembaruan gagal dipasang");
    say(updateDetail, "Coba lagi, atau unduh versi terbaru dari situs RLYNO-Voice.");
    updateNowBtn.disabled = false;
    updateLaterBtn.hidden = false;
  }
}

updateNowBtn.addEventListener("click", () => {
  void (updateDownloaded ? confirmRestartForUpdate() : downloadPendingUpdate());
});
updateLaterBtn.addEventListener("click", () => {
  updateBanner.hidden = true;
});
checkUpdateBtn.addEventListener("click", () => {
  if (updateDownloaded) {
    showRestartPrompt();
    void confirmRestartForUpdate();
  } else {
    void checkForUpdate(true);
  }
});

if (isTauriRuntime) {
  void getVersion()
    .then((v) => (appVersionLabel.textContent = `RLYNO-Voice ${v}`))
    .catch(() => {});
  // Cek otomatis sebentar setelah aplikasi terbuka, supaya tidak memperlambat awal.
  setTimeout(() => void checkForUpdate(false), 4000);
} else {
  checkUpdateBtn.hidden = true;
}

/* ---------------- Tema ---------------- */
type ThemeChoice = "system" | "light" | "dark";
const THEME_KEY = "rv-theme";
const themeInputs = Array.from(document.querySelectorAll<HTMLInputElement>('input[name="theme"]'));

function applyTheme(choice: ThemeChoice, persist = true): void {
  const root = document.documentElement;
  if (choice === "system") delete root.dataset.theme;
  else root.dataset.theme = choice;
  for (const input of themeInputs) input.checked = input.value === choice;
  if (persist) {
    try {
      if (choice === "system") localStorage.removeItem(THEME_KEY);
      else localStorage.setItem(THEME_KEY, choice);
    } catch {
      /* penyimpanan tidak tersedia */
    }
  }
  // Samakan title bar jendela (macOS/Windows) dengan tema aplikasi.
  if (isTauriRuntime) {
    void getCurrentWindow()
      .setTheme(choice === "system" ? null : choice)
      .catch(() => {});
  }
  requestAnimationFrame(() => drawWaveform());
}

for (const input of themeInputs) {
  input.addEventListener("change", () => applyTheme(input.value as ThemeChoice));
}
{
  const saved = document.documentElement.dataset.theme;
  applyTheme(saved === "light" || saved === "dark" ? saved : "system", false);
}

initLang();
onLangChange(() => {
  updateModelBadges();
  renderQueue();
});
initShell();
initTabs();
if (isTauriRuntime) {
  const hooks = {
    onOpen: () => {
      if (player.isPlaying()) playBtn.click();
    },
    onEngineChange: renderModelDialogRows,
    closeModelsDialog: () => modelsDialog.close(),
  };
  void initVoiceTab(hooks);
  void initTidyTab(hooks);
}

void bootstrap();
