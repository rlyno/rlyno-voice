import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { ask, open, save } from "@tauri-apps/plugin-dialog";
import { WavePlayer, type Mark } from "./wavePlayer";
import { formatNumber, getLang, label, onLangChange, say, t } from "./i18n";
import "./voice.css";

interface InstallStatus {
  supported: boolean;
  installed: boolean;
  totalBytes: number;
  downloadedBytes: number;
}

interface Voice {
  id: string;
  name: string;
  kind: "prompt" | "sample";
  description: string;
  transcript: string;
  durationSecs: number;
}

interface Part {
  id: string;
  text: string;
  voiceId: string;
  take: number;
  status: "waiting" | "working" | "done" | "error";
  /** Audio lama tetap bisa dipakai kalau pengulangan gagal atau dibatalkan. */
  hasAudio: boolean;
  durationSecs: number;
  error: string;
}

interface VoiceTabHooks {
  onOpen: () => void;
  onEngineChange: () => void;
  closeModelsDialog: () => void;
}

interface Preset {
  name: string;
  gender: string;
  age: string;
  style: string;
  traits: string[];
  extra: string;
  lang: string;
}

const CANCELLED = "Dibatalkan";
/** Harus sama dengan GAP_SECS di src-tauri/src/tts/mod.rs. */
const GAP_SECS = 0.35;
const TEST_TEXT: Record<string, string> = {
  id: "Jujur ya, aku baru tahu caranya semudah ini. Coba kamu dengarkan sampai habis.",
  en: "Honestly, I had no idea it was this easy. Listen to this one until the end.",
};
const KEYS = {
  tab: "rv-tab",
  script: "rv-voice-script",
  tempo: "rv-voice-tempo",
  voice: "rv-voice-id",
  format: "rv-voice-format",
  presets: "rv-voice-presets",
};
const AUDIO_EXTENSIONS = ["wav", "mp3", "m4a", "mp4", "mov", "aac", "flac", "ogg", "opus", "aiff", "aif", "caf", "3gp", "m4v"];

const $ = <T extends HTMLElement>(id: string): T => document.getElementById(id) as T;

const sideNav = $("side-nav");
const tabClean = $<HTMLButtonElement>("tab-clean");
const tabVoice = $<HTMLButtonElement>("tab-voice");
const voiceList = $<HTMLUListElement>("voice-list");
const newPromptBtn = $<HTMLButtonElement>("new-prompt-voice-btn");
const newSampleBtn = $<HTMLButtonElement>("new-sample-voice-btn");
const formatSelect = $<HTMLSelectElement>("voice-format-select");
const setupCard = $("voice-setup");
const setupTitle = $("voice-setup-title");
const setupDetail = $("voice-setup-detail");
const installBtn = $<HTMLButtonElement>("voice-install-btn");
const installProgress = $<HTMLProgressElement>("voice-install-progress");
const scriptInput = $<HTMLTextAreaElement>("script-input");
const scriptCount = $("script-count");
const tempoSlider = $<HTMLInputElement>("tempo-slider");
const tempoOutput = $("tempo-output");
const generateBtn = $<HTMLButtonElement>("generate-btn");
const generateHint = $("generate-hint");
const cancelBtn = $<HTMLButtonElement>("voice-cancel-btn");
const partsList = $<HTMLUListElement>("parts-list");
const partsCount = $("parts-count");
const scriptVoice = $("script-voice");
const saveBtn = $<HTMLButtonElement>("voice-save-btn");
const statusBar = $("voice-status");

const promptDialog = $<HTMLDialogElement>("prompt-voice-dialog");
const descriptionInput = $<HTMLInputElement>("voice-description");
const designBtn = $<HTMLButtonElement>("design-btn");
const designHint = $("design-hint");
const promptDraftBox = $("prompt-draft");
const promptPreview = $("prompt-preview");
const presetList = $<HTMLUListElement>("preset-list");
const presetSaveBtn = $<HTMLButtonElement>("preset-save-btn");
const presetForm = $<HTMLFormElement>("preset-form");
const presetName = $<HTMLInputElement>("preset-name");
const promptName = $<HTMLInputElement>("prompt-voice-name");
const promptSaveBtn = $<HTMLButtonElement>("prompt-save-btn");
const promptError = $("prompt-error");

const sampleDialog = $<HTMLDialogElement>("sample-voice-dialog");
const sampleClean = $<HTMLInputElement>("sample-clean-check");
const pickSampleBtn = $<HTMLButtonElement>("pick-sample-btn");
const sampleHint = $("sample-hint");
const sampleDraftBox = $("sample-draft");
const sampleDuration = $("sample-duration");
const sampleName = $<HTMLInputElement>("sample-voice-name");
const sampleTranscript = $<HTMLTextAreaElement>("sample-transcript");
const sampleConsent = $<HTMLInputElement>("sample-consent");
const sampleSaveBtn = $<HTMLButtonElement>("sample-save-btn");
const sampleError = $("sample-error");

const narration = new WavePlayer($("narration-player"), "narasi");
const promptPlayer = new WavePlayer($("prompt-player"), "contoh suara");
const samplePlayer = new WavePlayer($("sample-player"), "sampel suara");

let hooks: VoiceTabHooks;
let active = false;
let engine: InstallStatus | null = null;
let installing = false;
let installError = "";
let voices: Voice[] = [];
let selectedVoiceId = "";
let parts: Part[] = [];
let partCounter = 0;
/** Naskah atau pengulangan sedang dibuat. */
let generating = false;
let cancelRequested = false;
/** Contoh suara (prompt atau sampel) sedang disiapkan. */
let drafting = false;
let promptDraft: Voice | null = null;
let sampleDraft: Voice | null = null;
let designTake = 0;
let lastDescription = "";

export const isVoiceTabActive = (): boolean => active;
export const isVoiceBusy = (): boolean => generating || drafting || installing;

/* ---------------- Bantuan kecil ---------------- */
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

function announce(message: string): void {
  say(statusBar, message);
}

function button(className: string, text: string, onClick: () => void, ariaLabel?: string): HTMLButtonElement {
  const btn = document.createElement("button");
  btn.type = "button";
  btn.className = className;
  say(btn, text);
  if (ariaLabel) label(btn, ariaLabel);
  btn.addEventListener("click", onClick);
  return btn;
}

function textEl<K extends keyof HTMLElementTagNameMap>(tag: K, className: string, text: string): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  node.className = className;
  say(node, text);
  return node;
}

/** Tulisan pengguna (nama suara, naskah) tidak pernah diterjemahkan. */
function userText<K extends keyof HTMLElementTagNameMap>(tag: K, className: string, text: string): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  node.className = className;
  node.textContent = text;
  return node;
}

function duration(secs: number): string {
  const s = Math.max(1, Math.round(secs));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

const gb = (bytes: number): string => `${formatNumber(bytes / 1e9, 2)} GB`;
const tempo = (): number => Number(tempoSlider.value);

function showError(node: HTMLElement, message: string): void {
  say(node, message);
  node.hidden = !message;
  if (message) node.scrollIntoView({ block: "nearest" });
}

/* ---------------- Pemutar ---------------- */
const audio = new Audio();
let audioUrl = "";
let playingKey = "";
let playToken = 0;
WavePlayer.onPlay = () => {
  if (playingKey) stopAudio();
};

function stopAudio(): void {
  playToken++;
  audio.pause();
  if (audioUrl) URL.revokeObjectURL(audioUrl);
  audioUrl = "";
  playingKey = "";
  syncPlayButtons();
}

/** Memutar `key`, atau berhenti kalau `key` itu sedang diputar. */
async function togglePlay(key: string, load: () => Promise<ArrayBuffer>): Promise<void> {
  const wasPlaying = playingKey === key;
  stopAudio();
  if (wasPlaying) return;
  WavePlayer.pauseAll();
  const token = playToken;
  playingKey = key;
  syncPlayButtons();
  try {
    const bytes = await load();
    if (token !== playToken) return;
    audioUrl = URL.createObjectURL(new Blob([bytes], { type: "audio/wav" }));
    audio.src = audioUrl;
    await audio.play();
  } catch (err) {
    if (token !== playToken) return;
    stopAudio();
    announce(`Tidak bisa diputar: ${String(err)}`);
  }
}

audio.addEventListener("ended", stopAudio);

const playVoice = (id: string): Promise<void> =>
  togglePlay(`voice:${id}`, () => invoke<ArrayBuffer>("tts_voice_audio", { id }));

function syncPlayButtons(): void {
  for (const btn of document.querySelectorAll<HTMLButtonElement>("[data-play]")) {
    const on = btn.dataset.play === playingKey;
    say(btn, on ? "Berhenti" : (btn.dataset.idle ?? "Putar"));
  }
}

function markPlay(btn: HTMLButtonElement, key: string, idle: string): HTMLButtonElement {
  btn.dataset.play = key;
  btn.dataset.idle = idle;
  say(btn, playingKey === key ? "Berhenti" : idle);
  return btn;
}

/* ---------------- Mesin suara ---------------- */
function renderSetup(): void {
  if (!engine) return;
  setupCard.hidden = engine.installed;
  if (!engine.installed) {
    const started = engine.downloadedBytes > 0;
    const percent = (engine.downloadedBytes / engine.totalBytes) * 100;
    installProgress.hidden = !installing && !started;
    installProgress.value = percent;
    say(installBtn, installing ? "Jeda" : started ? "Lanjutkan unduhan" : "Unduh & pasang");
    installBtn.className = installing ? "ghost-btn" : "primary-btn";
    say(setupTitle, installing ? "Mengunduh mesin suara…" : "Pasang mesin suara dulu");
    setupDetail.classList.toggle("voice-error-text", Boolean(installError));
    say(setupDetail, installError ||
      (installing || started
        ? `${gb(engine.downloadedBytes)} dari ${gb(engine.totalBytes)} (${Math.floor(percent)}%)`
        : `Unduhan sekitar ${gb(engine.totalBytes)}, cukup sekali. Setelah itu suara dibuat di komputer Anda tanpa internet. Disarankan memori 16 GB.`));
  }
  updateControls();
}

async function installEngine(): Promise<void> {
  if (installing) {
    installBtn.disabled = true;
    await invoke("tts_cancel_install");
    return;
  }
  installing = true;
  installError = "";
  renderSetup();
  hooks.onEngineChange();
  try {
    engine = await invoke<InstallStatus>("tts_install");
    announce("Mesin suara siap. Buat suara pertama Anda lewat tombol di kiri.");
  } catch (err) {
    engine = await invoke<InstallStatus>("tts_status");
    if (String(err) !== CANCELLED) installError = String(err);
  } finally {
    installing = false;
    installBtn.disabled = false;
    renderSetup();
    hooks.onEngineChange();
  }
}

async function removeEngine(): Promise<void> {
  const yes = await ask(t("Mesin suara (sekitar 3 GB) akan dihapus. Suara yang Anda simpan tidak ikut terhapus."), {
    title: t("Hapus mesin suara?"),
    kind: "warning",
    okLabel: t("Hapus"),
    cancelLabel: t("Batal"),
  });
  if (!yes) return;
  try {
    engine = await invoke<InstallStatus>("tts_uninstall");
  } catch (err) {
    announce(String(err));
  }
  renderSetup();
  hooks.onEngineChange();
}

/** Baris "Buat Suara" di dialog Unduhan. */
export function voiceEngineRow(): HTMLElement | null {
  if (!engine?.supported) return null;
  const row = document.createElement("div");
  row.className = "model-row";
  const info = document.createElement("div");
  info.className = "model-row-info";
  info.append(
    textEl("strong", "", `Buat Suara (${gb(engine.totalBytes)})`),
    textEl("p", "", "Membuat narasi dari naskah, dengan suara dari prompt atau sampel rekaman."),
  );
  const action = engine.installed
    ? button("ghost-btn small-btn", "Hapus", () => void removeEngine(), "Hapus mesin Buat Suara")
    : button("primary-btn small-btn", installing ? "Sedang diunduh" : "Pasang", () => {
        hooks.closeModelsDialog();
        selectTab(true);
        void installEngine();
      });
  action.disabled = installing || generating || drafting;
  row.append(info, action);
  return row;
}

/* ---------------- Daftar suara ---------------- */
function renderVoices(): void {
  voiceList.replaceChildren();
  if (voices.length === 0) {
    voiceList.append(textEl("li", "voice-empty", "Belum ada suara. Buat dari prompt, atau dari sampel rekaman."));
  }
  for (const voice of voices) {
    const li = document.createElement("li");
    li.className = `mode-card voice-card${voice.id === selectedVoiceId ? " selected" : ""}`;
    const label = document.createElement("label");
    label.className = "voice-pick";
    const radio = document.createElement("input");
    radio.type = "radio";
    radio.name = "voice";
    radio.checked = voice.id === selectedVoiceId;
    radio.addEventListener("change", () => {
      selectedVoiceId = voice.id;
      store(KEYS.voice, voice.id);
      for (const card of voiceList.children) card.classList.toggle("selected", card === li);
      updateControls();
    });
    const body = document.createElement("span");
    body.className = "mode-card-body";
    body.append(userText("span", "mode-title voice-name", voice.name),
      voice.kind === "sample"
        ? textEl("span", "mode-desc voice-desc", "Dari sampel rekaman")
        : userText("span", "mode-desc voice-desc", voice.description));
    label.append(radio, body);

    const actions = document.createElement("div");
    actions.className = "voice-card-actions";
    const play = button("ghost-btn small-btn", "Putar", () => void playVoice(voice.id), `Putar suara ${voice.name}`);
    const remove = button("ghost-btn small-btn", "Hapus", () => void deleteVoice(voice), `Hapus suara ${voice.name}`);
    remove.disabled = generating;
    actions.append(markPlay(play, `voice:${voice.id}`, "Putar"), remove);
    li.append(label, actions);
    voiceList.append(li);
  }
}

async function deleteVoice(voice: Voice): Promise<void> {
  const yes = await ask(t(`Suara "${voice.name}" akan dihapus dan tidak bisa dikembalikan.`), {
    title: t("Hapus suara?"),
    kind: "warning",
    okLabel: t("Hapus"),
    cancelLabel: t("Batal"),
  });
  if (!yes) return;
  if (playingKey === `voice:${voice.id}`) stopAudio();
  try {
    await invoke("tts_delete_voice", { id: voice.id });
    announce(`Suara "${voice.name}" dihapus.`);
  } catch (err) {
    announce(String(err));
  }
  await loadVoices();
}

async function loadVoices(select?: string): Promise<void> {
  voices = await invoke<Voice[]>("tts_voices");
  if (select) selectedVoiceId = select;
  if (!voices.some((v) => v.id === selectedVoiceId)) selectedVoiceId = voices[0]?.id ?? "";
  store(KEYS.voice, selectedVoiceId);
  renderVoices();
  updateControls();
}

/* ---------------- Naskah dan hasil ---------------- */
function updateControls(): void {
  const text = scriptInput.value.trim();
  const ready = Boolean(engine?.installed);
  const busy = generating || drafting;
  scriptCount.textContent = text ? t(`${formatNumber(text.length)} huruf`) : "";
  const hint = !ready
    ? "Pasang mesin suara dulu"
    : !selectedVoiceId
      ? "Buat atau pilih suara dulu"
      : !text
        ? "Tulis naskah dulu"
        : "";
  say(generateHint, busy ? "" : hint);
  generateBtn.hidden = generating;
  generateBtn.disabled = busy || Boolean(hint);
  cancelBtn.hidden = !generating;
  newPromptBtn.disabled = !ready || busy;
  newSampleBtn.disabled = busy;
  saveBtn.disabled = generating || parts.length === 0 || !parts.every((p) => p.hasAudio);
  const voice = voices.find((v) => v.id === selectedVoiceId);
  say(scriptVoice, voice ? `Suara: ${voice.name}${text ? " · " : ""}` : "");
}

function partStatus(part: Part): string {
  if (part.status === "working") return "Sedang dibuat…";
  if (part.status === "waiting") return generating ? "Menunggu giliran" : "Belum dibuat";
  if (part.status === "error") return part.hasAudio ? `${part.error} Hasil sebelumnya masih dipakai.` : part.error;
  return duration(part.durationSecs / tempo());
}

function renderParts(): void {
  partsList.replaceChildren();
  say(partsCount, parts.length ? `${parts.length} bagian` : "");
  if (parts.length === 0) {
    partsList.append(textEl("li", "queue-empty", "Belum ada hasil. Tulis naskah, pilih suara, lalu tekan Buat Suara."));
  }
  parts.forEach((part, index) => {
    const li = document.createElement("li");
    li.className = `queue-item voice-part${part.status === "working" ? " active-item" : ""}`;
    li.dataset.part = part.id;
    const main = document.createElement("div");
    main.className = "queue-item-main";
    main.append(
      userText("p", "voice-part-text", part.text),
      textEl("div", `queue-sub${part.status === "error" ? " error-text" : ""}`, partStatus(part)),
    );
    const actions = document.createElement("div");
    actions.className = "queue-row-actions";
    const n = index + 1;
    const play = button("ghost-btn small-btn", "Putar", () => playPart(part.id), `Putar bagian ${n}`);
    play.dataset.partPlay = String(n);
    play.disabled = !part.hasAudio || part.status === "working";
    const redo = button("ghost-btn small-btn", part.hasAudio ? "Ulangi" : "Buat", () => void redoPart(part), `${part.hasAudio ? "Ulangi" : "Buat"} bagian ${n}`);
    redo.disabled = generating || drafting || !engine?.installed;
    actions.append(play, redo);
    li.append(userText("span", "voice-part-number", String(n)), main, actions);
    partsList.append(li);
  });
  updateControls();
  syncParts();
}

/** Menyorot bagian yang sedang diputar, tanpa menyusun ulang daftarnya. */
function syncParts(): void {
  const current = narration.playing ? narration.activeMark?.id : undefined;
  for (const li of partsList.querySelectorAll<HTMLElement>("[data-part]")) {
    const on = li.dataset.part === current;
    if (li.classList.contains("playing") === on) continue;
    li.classList.toggle("playing", on);
    const btn = li.querySelector<HTMLButtonElement>("[data-part-play]")!;
    say(btn, on ? "Jeda" : "Putar");
    label(btn, `${on ? "Jeda" : "Putar"} bagian ${btn.dataset.partPlay}`);
    if (on) li.scrollIntoView({ block: "nearest" });
  }
}

function playPart(id: string): void {
  if (narration.playing && narration.activeMark?.id === id) narration.pause();
  else narration.playMark(id);
}

let timelineToken = 0;
/** Memuat ulang timeline dari semua bagian yang sudah punya suara. */
async function refreshTimeline(): Promise<void> {
  const token = ++timelineToken;
  const ready = parts.filter((p) => p.hasAudio);
  if (ready.length === 0) {
    narration.clear();
    return;
  }
  const speed = tempo();
  let at = 0;
  const marks: Mark[] = ready.map((p) => {
    const start = at;
    at += p.durationSecs / speed + GAP_SECS;
    return { id: p.id, label: String(parts.indexOf(p) + 1), start, end: at - GAP_SECS };
  });
  try {
    const wav = await invoke<ArrayBuffer>("tts_render", { partIds: ready.map((p) => p.id), tempo: speed });
    if (token === timelineToken) await narration.load(wav, marks);
  } catch (err) {
    if (token === timelineToken) announce(`Timeline tidak bisa dimuat: ${String(err)}`);
  }
}

/** Membuat bagian-bagian ini satu per satu; berhenti di pembatalan. */
async function runParts(queue: Part[]): Promise<void> {
  if (generating || queue.length === 0) return;
  generating = true;
  cancelRequested = false;
  stopAudio();
  narration.pause();
  renderVoices();
  let failed = 0;
  for (const [i, part] of queue.entries()) {
    if (cancelRequested) break;
    part.status = "working";
    renderParts();
    announce(queue.length > 1 ? `Membuat bagian ${i + 1} dari ${queue.length}…` : "Membuat suara…");
    try {
      part.durationSecs = await invoke<number>("tts_generate", {
        partId: part.id,
        voiceId: part.voiceId,
        text: part.text,
        take: part.take,
      });
      part.status = "done";
      part.hasAudio = true;
      part.error = "";
      // Hasil bisa didengar sambil menunggu; jangan memotong kalau sedang diputar.
      if (!narration.playing) void refreshTimeline();
    } catch (err) {
      if (String(err) === CANCELLED) {
        part.status = part.hasAudio ? "done" : "waiting";
        break;
      }
      failed++;
      part.status = "error";
      part.error = String(err);
    }
  }
  generating = false;
  renderVoices();
  renderParts();
  void refreshTimeline();
  announce(
    cancelRequested
      ? "Dibatalkan. Bagian yang sudah jadi tetap ada."
      : failed
        ? `${failed} bagian gagal dibuat. Tekan Buat atau Ulangi di bagian itu.`
        : "Suara selesai dibuat.",
  );
}

async function generate(): Promise<void> {
  if (generating || !selectedVoiceId) return;
  const texts = await invoke<string[]>("tts_split", { text: scriptInput.value });
  if (texts.length === 0) {
    announce("Naskah belum berisi kata yang bisa dibacakan.");
    return;
  }
  // Bagian yang teks dan suaranya tidak berubah dipakai lagi, jadi mengedit satu paragraf itu cepat.
  const old = [...parts];
  parts = texts.map((text) => {
    const i = old.findIndex((p) => p.text === text && p.voiceId === selectedVoiceId);
    if (i >= 0) return old.splice(i, 1)[0];
    return {
      id: `p${++partCounter}`,
      text,
      voiceId: selectedVoiceId,
      take: 0,
      status: "waiting",
      hasAudio: false,
      durationSecs: 0,
      error: "",
    };
  });
  void invoke("tts_drop_parts", { partIds: old.map((p) => p.id) });
  await refreshTimeline();
  const queue = parts.filter((p) => !p.hasAudio);
  if (queue.length === 0) {
    renderParts();
    announce("Semua bagian sudah jadi. Tekan Ulangi di bagian yang ingin diganti.");
    return;
  }
  await runParts(queue);
}

async function redoPart(part: Part): Promise<void> {
  if (!voices.some((v) => v.id === part.voiceId)) {
    announce("Suara untuk bagian ini sudah dihapus. Pilih suara lain, lalu tekan Buat Suara.");
    return;
  }
  if (part.hasAudio) part.take++;
  await runParts([part]);
}

async function saveNarration(): Promise<void> {
  const format = formatSelect.value;
  const ext = format === "mp4" ? "m4a" : "wav";
  const partIds = parts.map((p) => p.id);
  const chosenTempo = tempo();
  const path = await save({ defaultPath: `${t("narasi")}.${ext}`, filters: [{ name: ext.toUpperCase(), extensions: [ext] }] });
  if (!path) return;
  announce("Menyimpan…");
  try {
    await invoke("tts_export", { partIds, tempo: chosenTempo, path, format });
    announce(`Berhasil disimpan ke: ${path}`);
  } catch (err) {
    announce(`Gagal menyimpan: ${String(err)}`);
  }
}

/* ---------------- Suara baru dari prompt ---------------- */
const picked = (name: string): string =>
  promptDialog.querySelector<HTMLInputElement>(`input[name="${name}"]:checked`)?.value ?? "";

function readPrompt(): Omit<Preset, "name"> {
  return {
    gender: picked("vp-gender"),
    age: picked("vp-age"),
    style: picked("vp-style"),
    traits: [...promptDialog.querySelectorAll<HTMLInputElement>('input[name="vp-trait"]:checked')].map((i) => i.value),
    extra: descriptionInput.value.trim(),
    lang: picked("voice-lang") || "id",
  };
}

/** Prompt ditulis dalam bahasa antarmuka; modelnya memahami keduanya. */
function promptText(p: Omit<Preset, "name">): string {
  const traits = p.traits.map(t);
  const last = traits.pop();
  const joined = traits.length ? `${traits.join(", ")} ${t("dan")} ${last}` : last;
  return [t(`${p.gender} ${p.age}`), joined && t(`suara ${joined}`), t(p.style), p.extra].filter(Boolean).join(", ");
}

function syncPrompt(): void {
  promptPreview.textContent = promptText(readPrompt());
}

function loadPresets(): Preset[] {
  try {
    const list: unknown = JSON.parse(stored(KEYS.presets) || "[]");
    return Array.isArray(list) ? list.filter((p) => typeof p?.name === "string" && Array.isArray(p.traits)) : [];
  } catch {
    return [];
  }
}

function applyPreset(preset: Preset): void {
  const choice: Record<string, string[]> = {
    "vp-gender": [preset.gender],
    "vp-age": [preset.age],
    "vp-style": [preset.style],
    "vp-trait": preset.traits,
    "voice-lang": [preset.lang],
  };
  for (const input of promptDialog.querySelectorAll<HTMLInputElement>("input[name]")) {
    if (choice[input.name]) input.checked = choice[input.name].includes(input.value);
  }
  descriptionInput.value = preset.extra;
  syncPrompt();
}

function renderPresets(): void {
  const presets = loadPresets();
  presetList.replaceChildren();
  if (presets.length === 0) {
    presetList.append(textEl("li", "voice-hint", "Belum ada. Atur pilihan di bawah, lalu simpan sebagai preset."));
  }
  for (const preset of presets) {
    const li = document.createElement("li");
    li.className = "preset-chip";
    const use = button("preset-use", "", () => applyPreset(preset), `Pakai preset ${preset.name}`);
    use.removeAttribute("data-t");
    use.textContent = preset.name;
    use.title = promptText(preset);
    const remove = button("preset-remove", "×", () => {
      store(KEYS.presets, JSON.stringify(loadPresets().filter((p) => p.name !== preset.name)));
      renderPresets();
    }, `Hapus preset ${preset.name}`);
    li.append(use, remove);
    presetList.append(li);
  }
}

function savePreset(): void {
  const name = presetName.value.trim();
  if (!name) {
    presetName.focus();
    return;
  }
  // Nama yang sama berarti memperbarui preset itu.
  store(KEYS.presets, JSON.stringify([...loadPresets().filter((p) => p.name !== name), { name, ...readPrompt() }]));
  presetForm.hidden = true;
  presetName.value = "";
  say(designHint, `Preset "${name}" tersimpan.`);
  renderPresets();
}

async function designVoice(): Promise<void> {
  if (drafting) return;
  const prompt = readPrompt();
  const description = promptText(prompt);
  const key = `${prompt.lang}|${description}`;
  designTake = key === lastDescription ? designTake + 1 : 0;
  lastDescription = key;
  drafting = true;
  stopAudio();
  promptPlayer.clear();
  showError(promptError, "");
  promptDraftBox.hidden = true;
  designBtn.disabled = true;
  say(designHint, "Membuat contoh… bisa sampai setengah menit.");
  updateControls();
  try {
    const draft = await invoke<Voice>("tts_design", { description, lang: prompt.lang, take: designTake });
    const wav = await invoke<ArrayBuffer>("tts_voice_audio", { id: draft.id });
    if (promptDialog.open) {
      promptDraft = draft;
      promptTester.reset(prompt.lang);
      promptDraftBox.hidden = false;
      await promptPlayer.load(wav);
      promptPlayer.play();
      promptDraftBox.scrollIntoView({ block: "nearest" });
    }
  } catch (err) {
    if (String(err) !== CANCELLED) showError(promptError, String(err));
  } finally {
    drafting = false;
    designBtn.disabled = false;
    say(designBtn, promptDraft ? "Buat contoh lain" : "Buat contoh");
    say(designHint, "");
    updateControls();
    renderParts();
  }
}

/** Kolom "Coba dengan teks lain": membacakan teks bebas dengan suara yang belum disimpan. */
function makeTester(
  prefix: "prompt" | "sample",
  player: WavePlayer,
  dialog: HTMLDialogElement,
  errorNode: HTMLElement,
  draft: () => Voice | null,
  extra: () => { transcript: string | null; consent: boolean },
): { reset: (lang: string) => void } {
  const input = $<HTMLTextAreaElement>(`${prefix}-test-text`);
  const btn = $<HTMLButtonElement>(`${prefix}-test-btn`);
  const hint = $(`${prefix}-test-hint`);
  let take = 0;
  let last = "";
  btn.addEventListener("click", async () => {
    const voice = draft();
    const text = input.value.trim();
    if (!voice || drafting) return;
    if (!engine?.installed) {
      showError(errorNode, "Pasang mesin suara dulu untuk mencoba teks. Suara ini tetap bisa disimpan.");
      return;
    }
    if (!text) {
      input.focus();
      return;
    }
    take = text === last ? take + 1 : 0;
    last = text;
    drafting = true;
    btn.disabled = true;
    say(hint, "Membuat suara…");
    showError(errorNode, "");
    updateControls();
    try {
      const wav = await invoke<ArrayBuffer>("tts_try_voice", { id: voice.id, text, take, ...extra() });
      if (dialog.open && draft()?.id === voice.id) {
        await player.load(wav);
        player.play();
      }
    } catch (err) {
      if (String(err) !== CANCELLED) showError(errorNode, String(err));
    } finally {
      drafting = false;
      btn.disabled = false;
      say(hint, "");
      updateControls();
      renderParts();
    }
  });
  return {
    reset: (lang) => {
      take = 0;
      last = "";
      // Teks yang sudah ditulis sendiri dipertahankan saat membuat contoh lain.
      if (!input.value.trim() || Object.values(TEST_TEXT).includes(input.value)) input.value = TEST_TEXT[lang];
    },
  };
}

const sampleExtra = (): { transcript: string | null; consent: boolean } => ({
  transcript: sampleTranscript.value,
  consent: sampleConsent.checked,
});
const promptTester = makeTester("prompt", promptPlayer, promptDialog, promptError, () => promptDraft, () => ({
  transcript: null,
  consent: false,
}));
const sampleTester = makeTester("sample", samplePlayer, sampleDialog, sampleError, () => sampleDraft, sampleExtra);

/* ---------------- Suara baru dari sampel ---------------- */
async function prepareSample(path: string): Promise<void> {
  if (drafting) return;
  drafting = true;
  stopAudio();
  showError(sampleError, "");
  samplePlayer.clear();
  sampleDraftBox.hidden = true;
  pickSampleBtn.disabled = true;
  say(sampleHint, sampleClean.checked ? "Menjernihkan rekaman…" : "Membaca rekaman…");
  updateControls();
  try {
    const draft = await invoke<Voice>("tts_prepare_sample", { path, clean: sampleClean.checked });
    const wav = await invoke<ArrayBuffer>("tts_voice_audio", { id: draft.id });
    if (sampleDialog.open) {
      sampleDraft = draft;
      say(sampleDuration, `${Math.round(draft.durationSecs)} detik dipakai`);
      sampleTranscript.value = "";
      sampleConsent.checked = false;
      sampleTester.reset("id");
      sampleDraftBox.hidden = false;
      await samplePlayer.load(wav);
    }
  } catch (err) {
    showError(sampleError, String(err));
  } finally {
    drafting = false;
    pickSampleBtn.disabled = false;
    say(pickSampleBtn, sampleDraft ? "Ganti rekaman…" : "Pilih rekaman…");
    say(sampleHint, "Atau tarik file ke jendela ini.");
    updateControls();
    renderParts();
  }
}

async function saveVoice(
  draft: Voice | null,
  dialog: HTMLDialogElement,
  nameInput: HTMLInputElement,
  errorNode: HTMLElement,
  extra: { transcript: string | null; consent: boolean },
): Promise<void> {
  if (!draft) return;
  try {
    const voice = await invoke<Voice>("tts_save_voice", { id: draft.id, name: nameInput.value, ...extra });
    dialog.close();
    await loadVoices(voice.id);
    announce(`Suara "${voice.name}" tersimpan dan siap dipakai.`);
  } catch (err) {
    showError(errorNode, String(err));
    if (!nameInput.value.trim()) nameInput.focus();
  }
}

/** File yang ditarik ke jendela saat tab Buat Suara terbuka menjadi sampel suara. */
export function handleVoiceDrop(paths: string[]): void {
  if (paths.length === 0 || generating || drafting || promptDialog.open) return;
  if (!sampleDialog.open) openSampleDialog();
  void prepareSample(paths[0]);
}

function openSampleDialog(): void {
  sampleDraft = null;
  sampleDraftBox.hidden = true;
  sampleName.value = "";
  say(pickSampleBtn, "Pilih rekaman…");
  showError(sampleError, "");
  sampleDialog.showModal();
}

function openPromptDialog(): void {
  if (!promptDraft && !lastDescription) {
    promptDialog.querySelector<HTMLInputElement>(`input[name="voice-lang"][value="${getLang()}"]`)!.checked = true;
  }
  promptDraft = null;
  promptDraftBox.hidden = true;
  promptName.value = "";
  say(designBtn, "Buat contoh");
  presetForm.hidden = true;
  say(designHint, "");
  renderPresets();
  syncPrompt();
  showError(promptError, "");
  promptDialog.showModal();
}

/* ---------------- Pindah tab ---------------- */
function selectTab(voice: boolean): void {
  active = voice;
  store(KEYS.tab, voice ? "voice" : "clean");
  for (const node of document.querySelectorAll<HTMLElement>("[data-tab]")) {
    node.hidden = node.dataset.tab !== (voice ? "voice" : "clean");
  }
  for (const [tab, on] of [
    [tabClean, !voice],
    [tabVoice, voice],
  ] as const) {
    tab.setAttribute("aria-selected", String(on));
    tab.tabIndex = on ? 0 : -1;
  }
  // Banner pembaruan ikut ke tab yang sedang terlihat.
  $(voice ? "panel-voice" : "panel-clean").prepend($("update-banner"));
  if (voice) hooks.onOpen();
  else {
    stopAudio();
    WavePlayer.pauseAll();
  }
  // Gelombang suara digambar menurut ukuran kanvas, yang nol selama tabnya tersembunyi.
  window.dispatchEvent(new Event("resize"));
}

function syncTempo(): void {
  tempoSlider.style.setProperty("--attr-min", tempoSlider.min);
  tempoSlider.style.setProperty("--attr-max", tempoSlider.max);
  tempoSlider.style.setProperty("--control-value", tempoSlider.value);
  tempoOutput.textContent = `${formatNumber(tempo(), 2)}×`;
}

export async function initVoiceTab(options: VoiceTabHooks): Promise<void> {
  hooks = options;
  engine = await invoke<InstallStatus>("tts_status");
  if (!engine.supported) return;
  tabVoice.hidden = false;

  tabClean.addEventListener("click", () => selectTab(false));
  tabVoice.addEventListener("click", () => selectTab(true));
  sideNav.addEventListener("keydown", (ev) => {
    if (ev.key !== "ArrowUp" && ev.key !== "ArrowDown") return;
    ev.preventDefault();
    selectTab(!active);
    (active ? tabVoice : tabClean).focus();
  });

  scriptInput.value = stored(KEYS.script);
  scriptInput.addEventListener("input", () => {
    store(KEYS.script, scriptInput.value);
    updateControls();
  });
  const savedTempo = stored(KEYS.tempo);
  if (savedTempo) tempoSlider.value = savedTempo;
  syncTempo();
  tempoSlider.addEventListener("input", () => {
    store(KEYS.tempo, tempoSlider.value);
    syncTempo();
    renderParts();
  });
  tempoSlider.addEventListener("change", () => void refreshTimeline());
  const savedFormat = stored(KEYS.format);
  if (savedFormat === "wav" || savedFormat === "mp4") formatSelect.value = savedFormat;
  formatSelect.addEventListener("change", () => store(KEYS.format, formatSelect.value));

  installBtn.addEventListener("click", () => void installEngine());
  generateBtn.addEventListener("click", () => void generate());
  cancelBtn.addEventListener("click", () => {
    cancelRequested = true;
    announce("Membatalkan…");
    void invoke("tts_cancel");
  });
  narration.onState = syncParts;
  onLangChange(() => {
    renderSetup();
    renderVoices();
    renderParts();
    syncTempo();
    renderPresets();
    syncPrompt();
  });
  // Spasi memutar atau menjeda narasi, seperti di editor audio.
  window.addEventListener("keydown", (ev) => {
    const target = ev.target as HTMLElement;
    if (!active || ev.code !== "Space" || document.querySelector("dialog[open]")) return;
    if (target.matches("input:not([type=range]), textarea, select, button")) return;
    ev.preventDefault();
    narration.toggle();
  });
  saveBtn.addEventListener("click", () => void saveNarration());

  newPromptBtn.addEventListener("click", openPromptDialog);
  designBtn.addEventListener("click", () => void designVoice());
  promptDialog.addEventListener("input", syncPrompt);
  presetSaveBtn.addEventListener("click", () => {
    presetForm.hidden = !presetForm.hidden;
    if (!presetForm.hidden) presetName.focus();
  });
  presetForm.addEventListener("submit", (ev) => {
    ev.preventDefault();
    savePreset();
  });
  promptSaveBtn.addEventListener("click", () =>
    void saveVoice(promptDraft, promptDialog, promptName, promptError, { transcript: null, consent: false }),
  );
  promptDialog.addEventListener("close", () => {
    promptPlayer.clear();
    if (drafting) void invoke("tts_cancel");
  });

  newSampleBtn.addEventListener("click", openSampleDialog);
  pickSampleBtn.addEventListener("click", async () => {
    const picked = await open({ multiple: false, filters: [{ name: t("Rekaman suara"), extensions: AUDIO_EXTENSIONS }] });
    if (typeof picked === "string") void prepareSample(picked);
  });
  sampleSaveBtn.addEventListener("click", () =>
    void saveVoice(sampleDraft, sampleDialog, sampleName, sampleError, sampleExtra()),
  );
  sampleDialog.addEventListener("close", () => {
    samplePlayer.clear();
    if (drafting) void invoke("tts_cancel");
  });

  await listen<{ downloadedBytes: number; totalBytes: number }>("tts-install-progress", (ev) => {
    if (!installing || !engine) return;
    engine = { ...engine, downloadedBytes: ev.payload.downloadedBytes };
    renderSetup();
  });

  selectedVoiceId = stored(KEYS.voice);
  renderSetup();
  renderParts();
  announce("Suara dibuat di komputer Anda. Naskah tidak dikirim ke mana pun.");
  await loadVoices();
  hooks.onEngineChange();
  if (stored(KEYS.tab) === "voice") selectTab(true);
}
