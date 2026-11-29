/**
 * Dual-Buffer Phase-Locked WebAudio Preview Player.
 * Plays Dry (Original) and Clean (Enhanced) 48 kHz buffers in sample-accurate sync
 * so scrubbing the Wet/Dry Strength slider (`0..1`) or toggling A/B Compare (`0%` vs `strength%`)
 * responds with 0.0 ms latency and zero re-inference.
 */
export class DualWetDryPlayer {
  private ctx: AudioContext | null = null;
  private dryBuffer: AudioBuffer | null = null;
  private cleanBuffer: AudioBuffer | null = null;

  private drySource: AudioBufferSourceNode | null = null;
  private cleanSource: AudioBufferSourceNode | null = null;
  private dryGain: GainNode | null = null;
  private cleanGain: GainNode | null = null;

  private playing = false;
  private startCtxTime = 0;
  private offsetSec = 0;
  private strength = 0.92;
  private bypassOriginal = false;

  public onEnded: (() => void) | null = null;

  private ensureContext(): AudioContext {
    if (!this.ctx) {
      this.ctx = new AudioContext({ sampleRate: 48000 });
    }
    return this.ctx;
  }

  public async loadWavPair(dryWav: ArrayBuffer, cleanWav: ArrayBuffer): Promise<void> {
    this.stop();
    const ctx = this.ensureContext();
    const [dry, clean] = await Promise.all([
      ctx.decodeAudioData(dryWav.slice(0)),
      ctx.decodeAudioData(cleanWav.slice(0)),
    ]);
    this.dryBuffer = dry;
    this.cleanBuffer = clean;
    this.offsetSec = 0;
  }

  /**
   * Generates a synthetic noisy + reverberant speech-harmonic test pair (for instant UI testing).
   */
  public loadSyntheticDemo(): {
    duration: number;
    peaksDry: number[];
    peaksClean: number[];
  } {
    this.stop();
    const ctx = this.ensureContext();
    const sr = 48000;
    const duration = 4.2;
    const len = Math.floor(sr * duration);

    const dryBuf = ctx.createBuffer(1, len, sr);
    const cleanBuf = ctx.createBuffer(1, len, sr);
    const dry = dryBuf.getChannelData(0);
    const clean = cleanBuf.getChannelData(0);

    // Syllabic voiced harmonic bursts + room reverb tail + steady AC hiss
    let lfsr = 1234567;
    for (let i = 0; i < len; i++) {
      const t = i / sr;
      const syllable =
        Math.exp(-Math.pow((t - 0.7) / 0.28, 2)) +
        0.9 * Math.exp(-Math.pow((t - 1.75) / 0.32, 2)) +
        0.95 * Math.exp(-Math.pow((t - 2.95) / 0.35, 2));
      const f0 = 135 + 18 * Math.sin(2 * Math.PI * 1.4 * t);
      const voice =
        syllable *
        (0.45 * Math.sin(2 * Math.PI * f0 * t) +
          0.24 * Math.sin(2 * Math.PI * f0 * 2 * t) +
          0.12 * Math.sin(2 * Math.PI * f0 * 3 * t) +
          0.06 * Math.sin(2 * Math.PI * f0 * 5 * t));
      clean[i] = voice;
    }

    // Add simulated room reflections + broadband floor noise to dry
    for (let i = 0; i < len; i++) {
      lfsr = (lfsr * 1664525 + 1013904223) >>> 0;
      const white = (lfsr / 0xffffffff) * 2 - 1;
      const echo1 = i >= 1680 ? clean[i - 1680] * 0.34 : 0;
      const echo2 = i >= 4200 ? clean[i - 4200] * 0.21 : 0;
      const echo3 = i >= 8400 ? clean[i - 8400] * 0.12 : 0;
      dry[i] = Math.max(-1, Math.min(1, clean[i] + echo1 + echo2 + echo3 + white * 0.055));
    }

    this.dryBuffer = dryBuf;
    this.cleanBuffer = cleanBuf;
    this.offsetSec = 0;

    return {
      duration,
      peaksDry: DualWetDryPlayer.computePeaks(dry, 220),
      peaksClean: DualWetDryPlayer.computePeaks(clean, 220),
    };
  }

  private static computePeaks(data: Float32Array, buckets: number): number[] {
    const out: number[] = [];
    for (let b = 0; b < buckets; b++) {
      const s = Math.floor((b * data.length) / buckets);
      const e = Math.max(s + 1, Math.floor(((b + 1) * data.length) / buckets));
      let max = 0;
      for (let i = s; i < e; i += 4) {
        const a = Math.abs(data[i]);
        if (a > max) max = a;
      }
      out.push(Math.min(1, max));
    }
    return out;
  }

  public hasAudio(): boolean {
    return this.dryBuffer !== null && this.cleanBuffer !== null;
  }

  public getDuration(): number {
    return this.cleanBuffer?.duration ?? 0;
  }

  public isPlaying(): boolean {
    return this.playing;
  }

  public getCurrentTime(): number {
    if (!this.playing || !this.ctx) {
      return this.offsetSec;
    }
    const dur = this.getDuration();
    return Math.min(dur, this.offsetSec + (this.ctx.currentTime - this.startCtxTime));
  }

  public setStrength(value01: number): void {
    this.strength = Math.max(0, Math.min(1, value01));
    this.applyGains();
  }

  public setBypassOriginal(bypass: boolean): void {
    this.bypassOriginal = bypass;
    this.applyGains();
  }

  private applyGains(): void {
    if (!this.ctx || !this.dryGain || !this.cleanGain) return;
    const effWet = this.bypassOriginal ? 0 : this.strength;
    const effDry = 1 - effWet;
    const now = this.ctx.currentTime;
    this.dryGain.gain.setTargetAtTime(effDry, now, 0.008);
    this.cleanGain.gain.setTargetAtTime(effWet, now, 0.008);
  }

  public async play(): Promise<void> {
    if (!this.dryBuffer || !this.cleanBuffer) return;
    const ctx = this.ensureContext();
    if (ctx.state === "suspended") {
      await ctx.resume();
    }
    this.stopSourcesOnly();

    if (this.offsetSec >= this.getDuration() - 0.02) {
      this.offsetSec = 0;
    }

    const dryGain = ctx.createGain();
    const cleanGain = ctx.createGain();
    const effWet = this.bypassOriginal ? 0 : this.strength;
    dryGain.gain.value = 1 - effWet;
    cleanGain.gain.value = effWet;

    dryGain.connect(ctx.destination);
    cleanGain.connect(ctx.destination);

    const drySrc = ctx.createBufferSource();
    drySrc.buffer = this.dryBuffer;
    drySrc.connect(dryGain);

    const cleanSrc = ctx.createBufferSource();
    cleanSrc.buffer = this.cleanBuffer;
    cleanSrc.connect(cleanGain);

    cleanSrc.onended = () => {
      if (this.playing && this.cleanSource === cleanSrc) {
        this.playing = false;
        this.offsetSec = 0;
        this.onEnded?.();
      }
    };

    const when = ctx.currentTime + 0.01;
    drySrc.start(when, this.offsetSec);
    cleanSrc.start(when, this.offsetSec);

    this.drySource = drySrc;
    this.cleanSource = cleanSrc;
    this.dryGain = dryGain;
    this.cleanGain = cleanGain;
    this.startCtxTime = when;
    this.playing = true;
  }

  public pause(): void {
    if (!this.playing) return;
    this.offsetSec = this.getCurrentTime();
    this.playing = false;
    this.stopSourcesOnly();
  }

  public stop(): void {
    this.playing = false;
    this.offsetSec = 0;
    this.stopSourcesOnly();
  }

  public seek(targetSec: number): void {
    const dur = this.getDuration();
    this.offsetSec = Math.max(0, Math.min(dur, targetSec));
    if (this.playing) {
      void this.play();
    }
  }

  private stopSourcesOnly(): void {
    try {
      this.drySource?.stop();
    } catch {
      /* ignore already stopped */
    }
    try {
      this.cleanSource?.stop();
    } catch {
      /* ignore already stopped */
    }
    this.drySource?.disconnect();
    this.cleanSource?.disconnect();
    this.dryGain?.disconnect();
    this.cleanGain?.disconnect();
    this.drySource = null;
    this.cleanSource = null;
    this.dryGain = null;
    this.cleanGain = null;
  }
}
