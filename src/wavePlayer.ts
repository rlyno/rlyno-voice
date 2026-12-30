import { resolveColor } from "./color";
import { label as setLabel } from "./i18n";
import { showPlaying } from "./playButton";

export interface Mark {
  id: string;
  /** Nomor bagian di daftar; tidak selalu urut kalau ada bagian yang belum jadi. */
  label: string;
  start: number;
  end: number;
}

const BARS = 220;

const clock = (secs: number): string => {
  const s = Math.max(0, Math.floor(secs));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
};

/**
 * Pemutar dengan bentuk gelombang: klik atau geser untuk pindah posisi, panah untuk mundur/maju.
 * Hanya satu pemutar yang berbunyi pada satu waktu.
 */
export class WavePlayer {
  private static current: WavePlayer | null = null;
  static onPlay: () => void = () => {};
  static pauseAll(): void {
    WavePlayer.current?.pause();
  }

  onState: () => void = () => {};
  private audio = new Audio();
  private url = "";
  private peaks: number[] = [];
  private marks: Mark[] = [];
  private duration = 0;
  private stopAt = Infinity;
  private token = 0;
  private button = document.createElement("button");
  private canvas = document.createElement("canvas");
  private seek = document.createElement("input");
  private time = document.createElement("span");

  constructor(
    private host: HTMLElement,
    private label: string,
  ) {
    this.button.type = "button";
    this.button.className = "play-btn";
    const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    svg.setAttribute("viewBox", "0 0 24 24");
    svg.setAttribute("aria-hidden", "true");
    svg.append(document.createElementNS("http://www.w3.org/2000/svg", "path"));
    this.button.append(svg);
    this.button.addEventListener("click", () => this.toggle());

    this.seek.type = "range";
    this.seek.min = "0";
    this.seek.step = "0.01";
    this.seek.className = "wave-seek";
    setLabel(this.seek, `Posisi ${label}`);
    this.seek.addEventListener("input", () => {
      this.stopAt = Infinity;
      this.audio.currentTime = Number(this.seek.value);
      this.sync();
    });
    // Langkah panah bawaan 0,01 detik terlalu kecil untuk dipakai.
    this.seek.addEventListener("keydown", (ev) => {
      const step = { ArrowLeft: -1, ArrowDown: -1, ArrowRight: 1, ArrowUp: 1 }[ev.key];
      if (!step) return;
      ev.preventDefault();
      this.seekTo(this.audio.currentTime + step);
    });

    const track = document.createElement("div");
    track.className = "wave-track";
    this.canvas.setAttribute("aria-hidden", "true");
    track.append(this.canvas, this.seek);
    this.time.className = "wave-time";
    host.append(this.button, track, this.time);
    host.hidden = true;

    this.audio.addEventListener("ended", () => this.pause(true));
    // Animasi berhenti saat jendela tertutup; ujung bagian tetap harus dipatuhi.
    this.audio.addEventListener("timeupdate", () => {
      if (this.playing) this.advance();
    });
    new ResizeObserver(() => this.draw()).observe(track);
    new MutationObserver(() => this.draw()).observe(document.documentElement, { attributeFilter: ["data-theme"] });
    window.matchMedia("(prefers-color-scheme: dark)").addEventListener("change", () => this.draw());
  }

  get playing(): boolean {
    return !this.audio.paused;
  }

  /** Bagian yang sedang berada di bawah garis putar. */
  get activeMark(): Mark | undefined {
    const t = this.audio.currentTime;
    return this.marks.find((m) => t >= m.start && t < m.end);
  }

  async load(bytes: ArrayBuffer, marks: Mark[] = []): Promise<void> {
    const token = ++this.token;
    const decoded = await new OfflineAudioContext(1, 1, 48000).decodeAudioData(bytes.slice(0));
    if (token !== this.token) return;
    this.pause();
    const samples = decoded.getChannelData(0);
    const size = Math.max(1, Math.floor(samples.length / BARS));
    this.peaks = Array.from({ length: BARS }, (_, i) => {
      let peak = 0;
      const end = Math.min(samples.length, (i + 1) * size);
      for (let j = i * size; j < end; j += 4) peak = Math.max(peak, Math.abs(samples[j]));
      return peak;
    });
    this.duration = decoded.duration;
    this.marks = marks;
    if (this.url) URL.revokeObjectURL(this.url);
    this.url = URL.createObjectURL(new Blob([bytes], { type: "audio/wav" }));
    this.audio.src = this.url;
    this.seek.max = String(this.duration);
    this.host.hidden = false;
    this.sync();
  }

  clear(): void {
    this.token++;
    this.pause();
    this.audio.removeAttribute("src");
    if (this.url) URL.revokeObjectURL(this.url);
    this.url = "";
    this.peaks = [];
    this.marks = [];
    this.host.hidden = true;
  }

  play(): void {
    if (!this.url) return;
    if (WavePlayer.current !== this) WavePlayer.current?.pause();
    WavePlayer.onPlay();
    WavePlayer.current = this;
    if (this.audio.currentTime >= this.duration - 0.05) this.audio.currentTime = 0;
    // macOS bisa menolak putar otomatis; tombol putarnya tetap ada.
    this.audio.play().then(this.tick, () => this.sync());
  }

  /** Memutar satu bagian saja, lalu berhenti di ujungnya. */
  playMark(id: string): void {
    const mark = this.marks.find((m) => m.id === id);
    if (!mark) return;
    this.audio.currentTime = mark.start;
    this.stopAt = mark.end;
    this.play();
  }

  pause(rewind = false): void {
    this.audio.pause();
    this.stopAt = Infinity;
    if (rewind) this.audio.currentTime = 0;
    this.sync();
  }

  toggle(): void {
    if (this.playing) this.pause();
    else this.play();
  }

  private seekTo(secs: number): void {
    this.stopAt = Infinity;
    this.audio.currentTime = Math.min(this.duration, Math.max(0, secs));
    this.sync();
  }

  private tick = (): void => {
    this.advance();
    if (this.playing) requestAnimationFrame(this.tick);
  };

  private advance(): void {
    if (this.audio.currentTime >= this.stopAt) {
      const end = this.stopAt;
      this.pause();
      // Tepat sebelum ujung bagian, supaya bagian itu yang tetap tersorot.
      this.audio.currentTime = Math.max(0, end - 0.02);
    }
    this.sync();
  }

  private sync(): void {
    const t = this.audio.currentTime || 0;
    showPlaying(this.button, this.playing, this.label);
    this.seek.value = String(t);
    this.seek.setAttribute("aria-valuetext", `${clock(t)} / ${clock(this.duration)}`);
    this.time.textContent = `${clock(t)} / ${clock(this.duration)}`;
    this.draw();
    this.onState();
  }

  private draw(): void {
    const dpr = window.devicePixelRatio || 1;
    const w = Math.round(this.canvas.clientWidth * dpr);
    const h = Math.round(this.canvas.clientHeight * dpr);
    const ctx = this.canvas.getContext("2d");
    if (!ctx || !w || !h || !this.duration) return;
    this.canvas.width = w;
    this.canvas.height = h;
    const played = resolveColor("--md-primary", "#006a60");
    const rest = resolveColor("--md-outline", "#6f7977");
    const text = resolveColor("--md-on-surface", "#888888");
    const x = (secs: number): number => (secs / this.duration) * w;
    const head = x(this.audio.currentTime || 0);

    // Jumlah batang mengikuti lebar, supaya tetap terbaca di jendela sempit.
    const count = Math.min(BARS, Math.max(20, Math.floor(w / (3 * dpr))));
    const step = w / count;
    // Nomor bagian punya jalur sendiri di atas gelombang.
    const top = this.marks.length > 1 ? 14 * dpr : 0;
    const middle = top + (h - top) / 2;
    const loudest = Math.max(0.05, ...this.peaks);
    for (let i = 0; i < count; i++) {
      const from = Math.floor((i * BARS) / count);
      const to = Math.max(from + 1, Math.floor(((i + 1) * BARS) / count));
      const amp = Math.max(0.03, Math.max(...this.peaks.slice(from, to)) / loudest) * (h - top) * 0.45;
      ctx.fillStyle = i * step < head ? played : rest;
      ctx.fillRect(i * step, middle - amp, Math.max(dpr, step - dpr), amp * 2);
    }

    ctx.fillStyle = text;
    if (this.marks.length > 1) {
      ctx.font = `${10 * dpr}px system-ui`;
      this.marks.forEach((m, i) => {
        if (i > 0) {
          ctx.globalAlpha = 0.35;
          ctx.fillRect(Math.round(x(m.start)) - dpr, 0, dpr, h);
        }
        ctx.globalAlpha = 0.85;
        if (x(m.end) - x(m.start) > 16 * dpr) ctx.fillText(m.label, x(m.start) + 4 * dpr, 10 * dpr);
      });
      ctx.globalAlpha = 1;
    }
    ctx.fillRect(Math.min(w - 2 * dpr, head), 0, 2 * dpr, h);
  }
}
