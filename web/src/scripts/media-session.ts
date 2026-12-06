// Browsers only show Media Session controls while an HTMLAudioElement plays, so a looping silent WAV runs alongside WebAudio.
import type { Message } from '../lib/app/state.ts';

export interface NowPlaying {
  readonly title: string;
  readonly artist: string;
  readonly album: string;
  readonly playing: boolean;
  /** Seconds (0 while unknown). */
  readonly duration: number;
  readonly position: number;
}

const SEEK_STEP_SECONDS = 10;
// Chrome hides media controls for audio shorter than 5 s.
const KEEP_ALIVE_SECONDS = 6;
const KEEP_ALIVE_RATE = 8000;

// 8-bit unsigned PCM WAV encodes silence as 128.
function silentWav(seconds: number, rate: number): Blob {
  const frames = seconds * rate;
  const head = new Uint8Array(44);
  const view = new DataView(head.buffer);
  const writeFourCc = (at: number, tag: string): void => {
    for (let i = 0; i < 4; i++) head[at + i] = tag.charCodeAt(i);
  };
  writeFourCc(0, 'RIFF');
  view.setUint32(4, 36 + frames, true);
  writeFourCc(8, 'WAVE');
  writeFourCc(12, 'fmt ');
  view.setUint32(16, 16, true);
  view.setUint16(20, 1, true);
  view.setUint16(22, 1, true);
  view.setUint32(24, rate, true);
  view.setUint32(28, rate, true);
  view.setUint16(32, 1, true);
  view.setUint16(34, 8, true);
  writeFourCc(36, 'data');
  view.setUint32(40, frames, true);
  return new Blob([head, new Uint8Array(frames).fill(128)], { type: 'audio/wav' });
}

export class MediaSessionBridge {
  readonly #session: MediaSession | undefined;
  #keepAlive: HTMLAudioElement | undefined;
  #shown: { title: string; artist: string } | undefined;
  #playing = false;
  #lastPosition: { duration: number; position: number; at: number } | undefined;

  constructor(send: (message: Message) => void) {
    this.#session = 'mediaSession' in navigator ? navigator.mediaSession : undefined;
    const session = this.#session;
    if (session === undefined) return;
    const handle = (action: MediaSessionAction, handler: MediaSessionActionHandler): void => {
      try {
        session.setActionHandler(action, handler);
      } catch (error) {
        // Browsers throw on unsupported MediaSessionAction names.
        if (!(error instanceof DOMException) && !(error instanceof TypeError)) throw error;
      }
    };
    handle('play', () => { send({ kind: 'playRequested' }); });
    handle('pause', () => { send({ kind: 'pauseRequested' }); });
    handle('stop', () => { send({ kind: 'stopRequested' }); });
    handle('previoustrack', () => { send({ kind: 'previousRequested' }); });
    handle('nexttrack', () => { send({ kind: 'nextRequested' }); });
    handle('seekto', (details) => { if (details.seekTime !== undefined) send({ kind: 'seekRequested', seconds: details.seekTime }); });
    handle('seekbackward', (details) => { send({ kind: 'seekedBy', seconds: -(details.seekOffset ?? SEEK_STEP_SECONDS) }); });
    handle('seekforward', (details) => { send({ kind: 'seekedBy', seconds: details.seekOffset ?? SEEK_STEP_SECONDS }); });
  }

  /** Must be called inside a user gesture; also sets Safari `audioSession.type = 'playback'` to bypass the mute switch. */
  arm(): void {
    if (this.#keepAlive === undefined) {
      const element = new Audio(URL.createObjectURL(silentWav(KEEP_ALIVE_SECONDS, KEEP_ALIVE_RATE)));
      element.loop = true;
      this.#keepAlive = element;
    }
    const audioSession = (navigator as Navigator & { audioSession?: { type: string } }).audioSession;
    if (audioSession !== undefined) audioSession.type = 'playback';
    this.#follow();
  }

  render(now: NowPlaying | undefined): void {
    const session = this.#session;
    this.#playing = now?.playing === true;
    this.#follow();
    if (session === undefined) return;
    if (now === undefined) {
      if (this.#shown !== undefined) session.metadata = null;
      this.#shown = undefined;
      this.#lastPosition = undefined;
      session.playbackState = 'none';
      return;
    }
    if (this.#shown?.title !== now.title || this.#shown.artist !== now.artist) {
      session.metadata = new MediaMetadata({ title: now.title, artist: now.artist, album: now.album });
      this.#shown = { title: now.title, artist: now.artist };
    }
    const playback = now.playing ? 'playing' : 'paused';
    if (session.playbackState !== playback) session.playbackState = playback;
    this.#position(session, now);
  }

  // Only update position state on drift >=1 s; OS extrapolates during playback.
  #position(session: MediaSession, now: NowPlaying): void {
    if (now.duration <= 0) return;
    const position = Math.min(Math.max(now.position, 0), now.duration);
    const last = this.#lastPosition;
    const expected = last === undefined ? undefined : last.position + (this.#playing ? (performance.now() - last.at) / 1000 : 0);
    if (last?.duration === now.duration && expected !== undefined && Math.abs(expected - position) < 1) return;
    session.setPositionState({ duration: now.duration, position, playbackRate: 1 });
    this.#lastPosition = { duration: now.duration, position, at: performance.now() };
  }

  #follow(): void {
    const element = this.#keepAlive;
    if (element === undefined) return;
    if (this.#playing && element.paused) {
      // Autoplay rejection before a user gesture; next arm() retries.
      element.play().catch((error: unknown) => {
        if (!(error instanceof DOMException)) throw error;
      });
    } else if (!this.#playing && !element.paused) {
      element.pause();
    }
  }
}
