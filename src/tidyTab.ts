import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { ask, open, save } from "@tauri-apps/plugin-dialog";
import { resolveColor } from "./color";
import { formatNumber, getLang, label, onLangChange, say, t } from "./i18n";
import { showPlaying } from "./playButton";
import { currentTab, onTabChange, savedTab, selectTab } from "./tabs";
import { WavePlayer } from "./wavePlayer";
import "./tidy.css";

interface ModelStatus {
  installed: boolean;
  totalBytes: number;
  downloadedBytes: number;
}

interface Word {
  text: string;
  start: number;
  end: number;
}

type Kind = "silence" | "filler" | "sound" | "repeat" | "retake" | "manual";

interface Cut {
  start: number;
  end: number;
  kind: Kind;
  sure: boolean;
  on: boolean;
  /** Sudah diputuskan pengguna, jadi tidak ditimpa saat pengaturan berubah. */
  touched?: boolean;
}

interface Analysis {
  fileName: string;
  durationSecs: number;
  hasVideo: boolean;
  waveform: number[];
  words: Word[];
  cuts: Cut[];
}

interface TidyHooks {
  onOpen: () => void;
  onEngineChange: () => void;
  closeModelsDialog: () => void;
}

const CANCELLED = "Dibatalkan";
const KIND_NAMES: Record<Kind, string> = {
  silence: "Jeda",
  filler: "Kata pengisi",
  sound: "Bunyi tanpa kata",
  repeat: "Kata berulang",
  retake: "Kalimat diulang",
  manual: "Potongan Anda",
};
const EXTENSIONS = ["wav", "mp3", "m4a", "mp4", "mov", "aac", "flac", "ogg", "opus", "aiff", "aif", "caf", "3gp", "m4v"];
const KEYS = { pause: "rv-tidy-pause", lang: "rv-tidy-lang", format: "rv-tidy-format" };

const $ = <T extends HTMLElement>(id: string): T => document.getElementById(id) as T;
const statusBar = $("tidy-status");
const setupCard = $("tidy-setup");
const setupTitle = $("tidy-setup-title");
const setupDetail = $("tidy-setup-detail");
const installBtn = $<HTMLButtonElement>("tidy-install-btn");
const installBar = $<HTMLProgressElement>("tidy-install-progress");
const dropTile = $("tidy-drop");
const dropTitle = $("tidy-drop-title");
const pickBtn = $<HTMLButtonElement>("tidy-pick-btn");
const cancelBtn = $<HTMLButtonElement>("tidy-cancel-btn");
const progressBar = $<HTMLProgressElement>("tidy-progress");
const result = $("tidy-result");
const fileTitle = $("tidy-file");
const summary = $("tidy-summary");
const playBtn = $<HTMLButtonElement>("tidy-play");
const canvas = $<HTMLCanvasElement>("tidy-wave");
const seek = $<HTMLInputElement>("tidy-seek");
const clockText = $("tidy-clock");
const skipCheck = $<HTMLInputElement>("tidy-skip");
const transcript = $("tidy-transcript");
const reviewText = $("tidy-review-text");
const hearBtn = $<HTMLButtonElement>("tidy-hear");
const toggleBtn = $<HTMLButtonElement>("tidy-toggle");
const nextBtn = $<HTMLButtonElement>("tidy-next");
const cutSelectionBtn = $<HTMLButtonElement>("tidy-cut-selection");
const pauseSlider = $<HTMLInputElement>("tidy-pause");
const pauseOutput = $("tidy-pause-output");
const silenceCheck = $<HTMLInputElement>("tidy-silence");
const fillerCheck = $<HTMLInputElement>("tidy-fillers");
const repeatCheck = $<HTMLInputElement>("tidy-repeats");
const formatSelect = $<HTMLSelectElement>("tidy-format");
const formatHelp = $("tidy-format-help");
const saveBtn = $<HTMLButtonElement>("tidy-save");
const langInputs = Array.from(document.querySelectorAll<HTMLInputElement>('input[name="tidy-lang"]'));

let hooks: TidyHooks;
let engine: ModelStatus | null = null;
let busy: "" | "install" | "analyze" | "save" = "";
let installError = "";
let analysis: Analysis | null = null;
let sourcePath = "";
let cuts: Cut[] = [];
let selected: Cut | null = null;

const audio = new Audio();
let audioUrl = "";
/** Selama mendengarkan satu potongan, isinya ikut diputar sampai detik ini. */
let hearUntil = 0;

export const isTidyBusy = (): boolean => busy !== "";

function stored(key: string): string {
  try {
    return localStorage.getItem(key) ?? "";
  } catch {
    return "";
  }
}

function store(key: string, value: string): void {
  try {
    localStorage.setItem(key, value);
  } catch {
    /* penyimpanan tidak tersedia */
  }
}

const announce = (message: string): void => say(statusBar, message);
const mb = (bytes: number): string => `${formatNumber(bytes / 1e6)} MB`;
const clock = (secs: number): string => {
  const s = Math.max(0, Math.floor(secs));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
};
const seconds = (secs: number): string => `${formatNumber(secs, 1)} ${getLang() === "id" ? "dtk" : "s"}`;
const speechLang = (): string => langInputs.find((i) => i.checked)?.value ?? "id";
const options = (): Record<string, unknown> => ({
  minPause: Number(pauseSlider.value),
  silence: silenceCheck.checked,
  fillers: fillerCheck.checked,
  repeats: repeatCheck.checked,
});

/* ---------------- Mesin transkrip ---------------- */
function renderEngine(): void {
  if (!engine) return;
  const installing = busy === "install";
  const started = engine.downloadedBytes > 0;
  setupCard.hidden = engine.installed;
  installBar.hidden = !installing && !started;
  installBar.value = (engine.downloadedBytes / engine.totalBytes) * 100;
  say(setupTitle, installing ? "Mengunduh mesin transkrip…" : "Pasang mesin transkrip dulu");
  say(installBtn, installing ? "Jeda" : started ? "Lanjutkan unduhan" : "Unduh & pasang");
  installBtn.className = installing ? "ghost-btn" : "primary-btn";
  setupDetail.classList.toggle("voice-error-text", Boolean(installError));
  say(setupDetail, installError ||
    (installing || started
      ? `${mb(engine.downloadedBytes)} dari ${mb(engine.totalBytes)}`
      : `Unduhan ${mb(engine.totalBytes)}, cukup sekali. Setelah itu rekaman ditranskrip di komputer Anda tanpa internet.`));
  syncControls();
}

async function installEngine(): Promise<void> {
  if (busy === "install") {
    await invoke("tidy_cancel");
    return;
  }
  if (busy) return;
  busy = "install";
  installError = "";
  renderEngine();
  hooks.onEngineChange();
  try {
    engine = await invoke<ModelStatus>("tidy_install");
    announce("Mesin transkrip siap. Pilih rekaman untuk dirapikan.");
  } catch (err) {
    engine = await invoke<ModelStatus>("tidy_status");
    if (String(err) !== CANCELLED) installError = String(err);
  }
  busy = "";
  renderEngine();
  hooks.onEngineChange();
}

async function removeEngine(): Promise<void> {
  const yes = await ask(t("Mesin transkrip akan dihapus dari komputer ini. Anda bisa mengunduhnya lagi kapan saja."), {
    title: t("Hapus mesin transkrip?"),
    kind: "warning",
    okLabel: t("Hapus"),
    cancelLabel: t("Batal"),
  });
  if (!yes) return;
  try {
    engine = await invoke<ModelStatus>("tidy_uninstall");
  } catch (err) {
    announce(String(err));
  }
  renderEngine();
  hooks.onEngineChange();
}

/** Baris "Rapikan" di dialog Unduhan. */
export function tidyEngineRow(): HTMLElement | null {
  if (!engine) return null;
  const row = document.createElement("div");
  row.className = "model-row";
  const info = document.createElement("div");
  info.className = "model-row-info";
  const title = document.createElement("strong");
  say(title, `Rapikan (${mb(engine.totalBytes)})`);
  const detail = document.createElement("p");
  say(detail, "Transkrip untuk memotong jeda, kata pengisi, dan kalimat yang diulang.");
  info.append(title, detail);
  const action = document.createElement("button");
  action.type = "button";
  action.disabled = busy !== "";
  if (engine.installed) {
    action.className = "ghost-btn small-btn";
    say(action, "Hapus");
    label(action, "Hapus mesin transkrip");
    action.addEventListener("click", () => void removeEngine());
  } else {
    action.className = "primary-btn small-btn";
    say(action, busy === "install" ? "Sedang diunduh" : "Pasang");
    action.addEventListener("click", () => {
      hooks.closeModelsDialog();
      selectTab("tidy");
      void installEngine();
    });
  }
  row.append(info, action);
  return row;
}

/* ---------------- Analisis ---------------- */
async function pickFile(): Promise<void> {
  const path = await open({ multiple: false, filters: [{ name: "Audio / Video", extensions: EXTENSIONS }] });
  if (typeof path === "string") await analyze(path);
}

export function handleTidyDrop(paths: string[]): void {
  if (paths.length > 0) void analyze(paths[0]);
}

async function analyze(path: string): Promise<void> {
  if (busy) return;
  if (!engine?.installed) {
    announce("Pasang mesin transkrip dulu, lalu pilih rekamannya lagi.");
    return;
  }
  if (cuts.some((c) => c.touched)) {
    const yes = await ask(t("Potongan yang sudah Anda ubah di rekaman ini akan hilang."), {
      title: t("Buka rekaman lain?"),
      kind: "warning",
      okLabel: t("Buka"),
      cancelLabel: t("Batal"),
    });
    if (!yes) return;
  }
  busy = "analyze";
  audio.pause();
  progressBar.value = 0;
  syncControls();
  try {
    const next = await invoke<Analysis>("tidy_analyze", { path, lang: speechLang(), options: options() });
    const bytes = await invoke<ArrayBuffer>("tidy_audio");
    if (audioUrl) URL.revokeObjectURL(audioUrl);
    audioUrl = URL.createObjectURL(new Blob([bytes], { type: "audio/wav" }));
    audio.src = audioUrl;
    analysis = next;
    sourcePath = path;
    cuts = next.cuts;
    selected = null;
    hearUntil = 0;
    seek.max = String(next.durationSecs);
    fileTitle.textContent = next.fileName;
    renderResult();
    syncPlayer();
    const doubtful = cuts.filter((c) => !c.sure).length;
    announce(
      doubtful > 0
        ? `Selesai. ${doubtful} potongan perlu Anda periksa.`
        : "Selesai. Dengarkan hasilnya, lalu simpan.",
    );
  } catch (err) {
    announce(String(err) === CANCELLED ? "Dibatalkan" : String(err));
  }
  busy = "";
  syncControls();
}

async function redetect(): Promise<void> {
  if (!analysis || busy) return;
  try {
    const fresh = await invoke<Cut[]>("tidy_detect", { options: options() });
    const kept = cuts.filter((c) => c.touched);
    const same = (a: Cut, b: Cut): boolean =>
      a.kind === b.kind && Math.min(a.end, b.end) - Math.max(a.start, b.start) > 0.5 * (b.end - b.start);
    cuts = [...kept, ...fresh.filter((c) => !kept.some((k) => same(c, k)))].sort((a, b) => a.start - b.start);
    if (selected && !cuts.includes(selected)) selected = null;
    renderResult();
  } catch (err) {
    announce(String(err));
  }
}

/* ---------------- Potongan ---------------- */
/** Potongan aktif yang sudah digabung, untuk pemutar dan hitungan durasi. */
function activeRanges(): [number, number][] {
  const out: [number, number][] = [];
  for (const c of cuts.filter((c) => c.on).sort((a, b) => a.start - b.start)) {
    const last = out[out.length - 1];
    if (last && c.start <= last[1] + 0.04) last[1] = Math.max(last[1], c.end);
    else out.push([c.start, c.end]);
  }
  return out;
}

function setCut(cut: Cut, on: boolean): void {
  cut.on = on;
  cut.touched = true;
  // Potongan buatan sendiri yang dibatalkan tidak perlu tinggal sebagai saran.
  if (!on && cut.kind === "manual") {
    cuts = cuts.filter((c) => c !== cut);
    selected = null;
  }
  renderResult();
}

function select(cut: Cut | null, focus = false): void {
  selected = cut;
  for (const node of transcript.querySelectorAll<HTMLElement>("[data-cut]")) {
    const on = cut !== null && cuts[Number(node.dataset.cut)] === cut;
    node.classList.toggle("selected", on);
    if (on && focus) {
      node.scrollIntoView({ block: "center" });
      node.focus({ preventScroll: true });
    }
  }
  renderReview();
  draw();
}

function nextDoubtful(): void {
  const from = selected?.start ?? -1;
  const open = cuts.filter((c) => !c.sure && !c.touched);
  const next = open.find((c) => c.start > from && c !== selected) ?? open[0];
  if (!next) return;
  select(next, true);
  hear();
}

function hear(): void {
  if (!selected) return;
  hearUntil = selected.end + 1;
  audio.currentTime = Math.max(0, selected.start - 1.5);
  play();
}

/* ---------------- Tampilan ---------------- */
function syncControls(): void {
  const ready = Boolean(engine?.installed);
  const analyzing = busy === "analyze";
  pickBtn.disabled = !ready || busy !== "";
  cancelBtn.hidden = !analyzing;
  progressBar.hidden = !analyzing;
  dropTile.classList.toggle("compact", analysis !== null);
  say(dropTitle, analysis ? "Rapikan rekaman lain" : "Tarik & lepas rekaman mentah ke sini");
  result.hidden = !analysis;
  saveBtn.disabled = !analysis || busy !== "";
  for (const input of [pauseSlider, silenceCheck, fillerCheck, repeatCheck, ...langInputs]) input.disabled = analyzing;
  pauseSlider.disabled ||= !silenceCheck.checked;
}

function renderResult(): void {
  if (!analysis) return;
  const removed = activeRanges().reduce((sum, [a, b]) => sum + b - a, 0);
  const count = cuts.filter((c) => c.on).length;
  say(summary, `${clock(analysis.durationSecs)} menjadi ${clock(analysis.durationSecs - removed)}, ${count} potongan`);
  renderTranscript();
  renderReview();
  syncControls();
  draw();
}

function cutNode(cut: Cut, index: number, words: Word[]): HTMLButtonElement {
  const node = document.createElement("button");
  node.type = "button";
  node.className = `cut${cut.on ? " on" : ""}${cut.sure || cut.touched ? "" : " doubt"}${cut === selected ? " selected" : ""}`;
  node.dataset.cut = String(index);
  node.setAttribute("aria-pressed", String(cut.on));
  const length = seconds(cut.end - cut.start);
  if (words.length > 0) node.textContent = words.map((w) => w.text).join(" ");
  else node.textContent = cut.kind === "sound" ? `♪ ${length}` : length;
  if (words.length === 0) node.classList.add("bare");
  const said = words.map((w) => w.text).join(" ");
  node.setAttribute("aria-label", `${t(KIND_NAMES[cut.kind])}: ${said || length}`);
  node.title = `${t(KIND_NAMES[cut.kind])}, ${length}`;
  return node;
}

function renderTranscript(): void {
  if (!analysis) return;
  const focused = (document.activeElement as HTMLElement | null)?.dataset?.cut;
  // Setiap kata masuk ke potongan pertama yang memuat titik tengahnya; potongan aktif didahulukan.
  const order = cuts.map((_, i) => i).sort((a, b) => Number(cuts[b].on) - Number(cuts[a].on));
  const inside = new Map<number, Word[]>();
  const items: { at: number; node: () => Node; ends?: boolean }[] = [];
  analysis.words.forEach((word, i) => {
    const middle = (word.start + word.end) / 2;
    const owner = order.find((c) => middle >= cuts[c].start && middle < cuts[c].end);
    if (owner !== undefined) {
      inside.set(owner, [...(inside.get(owner) ?? []), word]);
      return;
    }
    items.push({
      at: word.start,
      ends: /[.?!…]$/.test(word.text),
      node: () => {
        const span = document.createElement("span");
        span.className = "word";
        span.dataset.word = String(i);
        span.textContent = word.text;
        return span;
      },
    });
  });
  const active = activeRanges();
  cuts.forEach((cut, i) => {
    const words = inside.get(i) ?? [];
    // Saran atau jeda yang tertelan potongan lain tidak perlu ditampilkan dua kali.
    const swallowed = words.length === 0 && active.some(([a, b]) => cut.start >= a && cut.end <= b && b - a > cut.end - cut.start + 0.05)
      && cuts.some((c) => c !== cut && c.on && c.start <= cut.start && c.end >= cut.end);
    if (!swallowed) items.push({ at: cut.start, node: () => cutNode(cut, i, words) });
  });
  items.sort((a, b) => a.at - b.at);

  const paragraphs: HTMLElement[] = [];
  let paragraph = document.createElement("p");
  let sentences = 0;
  for (const item of items) {
    paragraph.append(item.node(), " ");
    if (item.ends && ++sentences >= 4) {
      paragraphs.push(paragraph);
      paragraph = document.createElement("p");
      sentences = 0;
    }
  }
  paragraphs.push(paragraph);
  transcript.replaceChildren(...paragraphs);
  if (focused !== undefined) transcript.querySelector<HTMLElement>(`[data-cut="${focused}"]`)?.focus({ preventScroll: true });
}

function renderReview(): void {
  const open = cuts.filter((c) => !c.sure && !c.touched).length;
  nextBtn.disabled = open === 0;
  say(nextBtn, open > 0 ? `Periksa berikutnya (${open})` : "Semua sudah diperiksa");
  hearBtn.hidden = toggleBtn.hidden = !selected;
  if (!selected) {
    say(reviewText, "Klik potongan untuk memeriksanya. Blok teks untuk memotong bagian lain.");
    return;
  }
  say(reviewText, `${KIND_NAMES[selected.kind]}, ${seconds(selected.end - selected.start)}`);
  say(toggleBtn, selected.on ? "Kembalikan" : "Potong");
}

function draw(): void {
  const dpr = window.devicePixelRatio || 1;
  const w = Math.round(canvas.clientWidth * dpr);
  const h = Math.round(canvas.clientHeight * dpr);
  const ctx = canvas.getContext("2d");
  if (!ctx || !w || !h || !analysis) return;
  canvas.width = w;
  canvas.height = h;
  const total = analysis.durationSecs;
  const x = (secs: number): number => (secs / total) * w;
  const colors = {
    wave: resolveColor("--md-primary", "#006a60"),
    sure: resolveColor("--md-error", "#ba1a1a"),
    doubt: resolveColor("--md-tertiary", "#456179"),
    text: resolveColor("--md-on-surface", "#888888"),
  };
  for (const cut of cuts) {
    if (!cut.on && cut !== selected) continue;
    ctx.fillStyle = cut.sure || cut.touched ? colors.sure : colors.doubt;
    ctx.globalAlpha = cut === selected ? 0.55 : 0.25;
    ctx.fillRect(x(cut.start), 0, Math.max(dpr, x(cut.end) - x(cut.start)), h);
  }
  ctx.globalAlpha = 1;
  const bars = Math.min(analysis.waveform.length, Math.floor(w / (3 * dpr)));
  const loudest = Math.max(0.05, ...analysis.waveform);
  const ranges = activeRanges();
  for (let i = 0; i < bars; i++) {
    const from = Math.floor((i * analysis.waveform.length) / bars);
    const to = Math.max(from + 1, Math.floor(((i + 1) * analysis.waveform.length) / bars));
    const amp = Math.max(0.03, Math.max(...analysis.waveform.slice(from, to)) / loudest) * h * 0.45;
    const secs = ((i + 0.5) / bars) * total;
    ctx.globalAlpha = ranges.some(([a, b]) => secs >= a && secs < b) ? 0.3 : 1;
    ctx.fillStyle = colors.wave;
    ctx.fillRect((i * w) / bars, h / 2 - amp, Math.max(dpr, w / bars - dpr), amp * 2);
  }
  ctx.globalAlpha = 1;
  ctx.fillStyle = colors.text;
  ctx.fillRect(Math.min(w - 2 * dpr, x(audio.currentTime || 0)), 0, 2 * dpr, h);
}

/* ---------------- Pemutar ---------------- */
let shownWord: HTMLElement | null = null;

function syncPlayer(): void {
  const now = audio.currentTime || 0;
  showPlaying(playBtn, !audio.paused, "rekaman");
  seek.value = String(now);
  const total = analysis?.durationSecs ?? 0;
  clockText.textContent = `${clock(now)} / ${clock(total)}`;
  seek.setAttribute("aria-valuetext", clockText.textContent);
  const at = analysis ? analysis.words.findIndex((w) => now >= w.start && now < w.end) : -1;
  const node = at < 0 ? null : transcript.querySelector<HTMLElement>(`[data-word="${at}"]`);
  if (node !== shownWord) {
    shownWord?.classList.remove("now");
    node?.classList.add("now");
    shownWord = node;
  }
  draw();
}

function step(): void {
  const now = audio.currentTime;
  if (hearUntil > 0) {
    if (now >= hearUntil) {
      hearUntil = 0;
      audio.pause();
    }
  } else if (skipCheck.checked && !audio.paused) {
    const range = activeRanges().find(([a, b]) => now >= a - 0.01 && now < b - 0.01);
    if (range) {
      if (analysis && range[1] >= analysis.durationSecs - 0.05) audio.pause();
      else audio.currentTime = range[1];
    }
  }
  syncPlayer();
}

function tick(): void {
  step();
  if (!audio.paused) requestAnimationFrame(tick);
}

function play(): void {
  if (!audioUrl) return;
  WavePlayer.pauseAll();
  audio.play().then(tick, syncPlayer);
}

function togglePlay(): void {
  hearUntil = 0;
  if (audio.paused) play();
  else audio.pause();
}

function seekTo(secs: number): void {
  hearUntil = 0;
  audio.currentTime = Math.min(analysis?.durationSecs ?? 0, Math.max(0, secs));
  syncPlayer();
}

/* ---------------- Potong pilihan teks ---------------- */
function selectedWords(): Word[] {
  const selection = window.getSelection();
  if (!analysis || !selection || selection.isCollapsed || selection.rangeCount === 0) return [];
  const range = selection.getRangeAt(0);
  if (!transcript.contains(range.commonAncestorContainer)) return [];
  return Array.from(transcript.querySelectorAll<HTMLElement>("[data-word]"))
    .filter((node) => range.intersectsNode(node))
    .map((node) => analysis!.words[Number(node.dataset.word)]);
}

function cutSelection(): void {
  const words = selectedWords();
  if (words.length === 0) return;
  const cut: Cut = {
    start: words[0].start,
    end: words[words.length - 1].end,
    kind: "manual",
    sure: true,
    on: true,
    touched: true,
  };
  cuts = [...cuts, cut].sort((a, b) => a.start - b.start);
  selected = cut;
  window.getSelection()?.removeAllRanges();
  renderResult();
}

/* ---------------- Simpan ---------------- */
function syncFormat(): void {
  formatHelp.hidden = formatSelect.value !== "xml";
}

async function saveResult(): Promise<void> {
  if (!analysis || busy) return;
  const format = formatSelect.value;
  const extension = format === "mp4" ? "m4a" : format;
  const base = sourcePath.replace(/\.[^./\\]+$/, "");
  const path = await save({ defaultPath: `${base}-rapi.${extension}`, filters: [{ name: extension.toUpperCase(), extensions: [extension] }] });
  if (!path) return;
  busy = "save";
  syncControls();
  announce("Menyimpan…");
  try {
    await invoke("tidy_export", { path, format, cuts: activeRanges() });
    announce(`Tersimpan: ${path}`);
  } catch (err) {
    announce(String(err));
  }
  busy = "";
  syncControls();
}

function syncPause(): void {
  pauseSlider.style.setProperty("--attr-min", pauseSlider.min);
  pauseSlider.style.setProperty("--attr-max", pauseSlider.max);
  pauseSlider.style.setProperty("--control-value", pauseSlider.value);
  pauseOutput.textContent = seconds(Number(pauseSlider.value));
  pauseSlider.setAttribute("aria-valuetext", pauseOutput.textContent);
}

export async function initTidyTab(given: TidyHooks): Promise<void> {
  hooks = given;
  if (stored(KEYS.pause)) pauseSlider.value = stored(KEYS.pause);
  if (stored(KEYS.format)) formatSelect.value = stored(KEYS.format);
  if (!formatSelect.value) formatSelect.value = "wav";
  const lang = stored(KEYS.lang);
  for (const input of langInputs) {
    if (lang) input.checked = input.value === lang;
    input.addEventListener("change", () => store(KEYS.lang, speechLang()));
  }
  syncPause();
  syncFormat();

  installBtn.addEventListener("click", () => void installEngine());
  pickBtn.addEventListener("click", () => void pickFile());
  cancelBtn.addEventListener("click", () => {
    announce("Membatalkan…");
    void invoke("tidy_cancel");
  });
  pauseSlider.addEventListener("input", syncPause);
  pauseSlider.addEventListener("change", () => {
    store(KEYS.pause, pauseSlider.value);
    void redetect();
  });
  for (const check of [silenceCheck, fillerCheck, repeatCheck]) {
    check.addEventListener("change", () => {
      syncControls();
      void redetect();
    });
  }
  formatSelect.addEventListener("change", () => {
    store(KEYS.format, formatSelect.value);
    syncFormat();
  });
  saveBtn.addEventListener("click", () => void saveResult());

  playBtn.addEventListener("click", togglePlay);
  seek.addEventListener("input", () => seekTo(Number(seek.value)));
  seek.addEventListener("keydown", (ev) => {
    const move = { ArrowLeft: -1, ArrowDown: -1, ArrowRight: 1, ArrowUp: 1 }[ev.key];
    if (!move) return;
    ev.preventDefault();
    seekTo(audio.currentTime + move);
  });
  audio.addEventListener("pause", syncPlayer);
  // Animasi berhenti saat jendela tertutup; potongan tetap harus dilompati.
  audio.addEventListener("timeupdate", () => {
    if (!audio.paused) step();
  });

  transcript.addEventListener("click", (ev) => {
    const node = ev.target as HTMLElement;
    if (!window.getSelection()?.isCollapsed) return;
    const cut = node.closest<HTMLElement>("[data-cut]");
    if (cut) select(cuts[Number(cut.dataset.cut)]);
    else if (node.dataset.word && analysis) seekTo(analysis.words[Number(node.dataset.word)].start);
  });
  document.addEventListener("selectionchange", () => {
    if (currentTab() === "tidy") cutSelectionBtn.disabled = selectedWords().length === 0;
  });
  // Menekan tombol tidak boleh menghapus blok teks yang akan dipotong.
  cutSelectionBtn.addEventListener("mousedown", (ev) => ev.preventDefault());
  cutSelectionBtn.addEventListener("click", cutSelection);
  hearBtn.addEventListener("click", hear);
  toggleBtn.addEventListener("click", () => selected && setCut(selected, !selected.on));
  nextBtn.addEventListener("click", nextDoubtful);

  window.addEventListener("keydown", (ev) => {
    const target = ev.target as HTMLElement;
    if (currentTab() !== "tidy" || ev.code !== "Space" || document.querySelector("dialog[open]")) return;
    if (target.matches("input:not([type=range]), select, button")) return;
    ev.preventDefault();
    togglePlay();
  });
  window.addEventListener("resize", draw);
  new MutationObserver(draw).observe(document.documentElement, { attributeFilter: ["data-theme"] });
  window.matchMedia("(prefers-color-scheme: dark)").addEventListener("change", draw);
  onLangChange(() => {
    renderEngine();
    syncPause();
    renderResult();
  });
  onTabChange((tab) => {
    if (tab === "tidy") hooks.onOpen();
    else audio.pause();
  });

  await listen<{ stage: string; percent: number }>("tidy-progress", (ev) => {
    if (busy === "install" && engine) {
      engine.downloadedBytes = (ev.payload.percent / 100) * engine.totalBytes;
      renderEngine();
    } else {
      progressBar.value = ev.payload.percent;
      announce(ev.payload.stage);
    }
  });
  engine = await invoke<ModelStatus>("tidy_status");
  announce("Rekaman diproses di komputer Anda. Berkas asli tidak pernah diubah.");
  renderEngine();
  renderReview();
  hooks.onEngineChange();
  if (savedTab() === "tidy") selectTab("tidy");
}
