import { untrack } from "svelte";
import type { Machine } from "./hub.svelte";
import type { DictationTarget } from "./transport";
import worklet from "./pcm-worklet.js?url&no-inline";

export type Phase = "connecting" | "recording" | "editing" | "finishing";

export interface DictationOptions {
  canStart?: () => boolean;
  scope?: () => string;
}

export const waveformBars = 160;
const disconnected = "Dictation disconnected. Try again.";
const unavailable = "Could not record. Check microphone access and try again.";

function targetKey(target: DictationTarget | undefined): string {
  if (!target) return "";
  if ("thread" in target) return `thread:${target.thread}`;
  if ("geminiAccountId" in target) return `gemini-account:${target.geminiAccountId}`;
  if ("agentId" in target) return `agy:${target.agentId}`;
  return `profile:${target.profile ?? ""}`;
}

export class Dictation {
  phase = $state<Phase>();
  agyStarting = $state(false);
  text = $state("");
  error = $state("");
  levels = $state.raw<number[]>([]);
  seconds = $state(0);
  #samples = 0;
  #submit = false;
  #sentStop = false;
  editor?: HTMLTextAreaElement;
  composing = false;
  #final?: string;
  #warm?: WebSocket;
  #expiry?: ReturnType<typeof setTimeout>;
  #socket?: WebSocket;
  #audio?: AudioContext;
  #source?: MediaStreamAudioSourceNode;
  #recorder?: AudioWorkletNode;
  #stream?: MediaStream;
  #pending: (ArrayBuffer | null)[] = [];
  #ready = false;
  #startup?: ReturnType<typeof setTimeout>;
  #retry?: ReturnType<typeof setTimeout>;
  #timer?: ReturnType<typeof setTimeout>;

  constructor(
    private owner: () => Machine,
    private target: () => DictationTarget | undefined,
    private insert: (text: string, submit: boolean, caret?: number) => void,
    private options?: DictationOptions,
  ) {
    // Retire when switching machine or draft target, even if the provider
    // matches. Compare by primitive key so background reactive refreshes
    // (models, profiles, ACP agents) never cancel an active recording.
    const key = $derived(targetKey(this.target()));
    const scope = $derived(this.options?.scope?.() ?? "");
    let prevOwner: Machine | undefined;
    let prevKey: string | undefined;
    let prevScope: string | undefined;
    $effect(() => {
      const currentOwner = this.owner();
      const currentKey = key;
      const currentScope = scope;
      if (prevOwner !== undefined) {
        const ownerChanged = currentOwner !== prevOwner;
        const targetChanged = currentKey !== prevKey;
        // Hydrating an initially empty scope (such as a new thread's default
        // workspace) is not a target switch.
        const scopeChanged = Boolean(prevScope) && currentScope !== prevScope;
        if (ownerChanged || targetChanged || scopeChanged) {
          untrack(() => this.cancel());
        }
      }
      prevOwner = currentOwner;
      prevKey = currentKey;
      prevScope = currentScope;
    });
    $effect(() => {
      if (!this.available && !untrack(() => this.phase)) {
        this.#takeWarm()?.close();
      }
    });
    $effect(() => () => this.cancel());
  }

  get available() {
    return !!this.target() && (this.options?.canStart ? this.options.canStart() : true);
  }

  #release() {
    this.#stream?.getTracks().forEach((track) => track.stop());
    this.#stream = undefined;
    this.#source?.disconnect();
    this.#source = undefined;
    this.#recorder?.disconnect();
    this.#recorder = undefined;
    void this.#audio?.close();
    this.#audio = undefined;
  }

  cancel(error = "") {
    // Preserve a partial on any Gemini failure, including a Stop timeout.
    // Explicit cancel and target changes still discard the recording.
    const target = error && this.text ? this.target() : undefined;
    const partial =
      target && "geminiAccountId" in target ? (this.editor?.value ?? this.text) : undefined;
    const caret = this.editor?.selectionStart;
    if (error && partial === undefined && this.editor && this.editor.value !== this.text) {
      error += " Your edits: " + this.editor.value;
    }
    this.#takeWarm()?.close();
    clearTimeout(this.#startup);
    clearTimeout(this.#retry);
    this.#retry = undefined;
    this.#ready = false;
    this.agyStarting = false;
    this.#pending = [];
    clearTimeout(this.#timer);
    this.#release();
    this.#socket?.close();
    this.#socket = undefined;
    this.phase = undefined;
    this.#submit = false;
    this.#sentStop = false;
    this.#final = undefined;
    this.editor = undefined;
    this.composing = false;
    this.#samples = 0;
    this.levels = [];
    this.seconds = 0;
    this.text = "";
    this.error = error;
    if (partial) this.insert(partial, false, caret);
  }

  // Meter the same 16 kHz PCM that goes to the provider, in 50 ms bars.
  #meter(data: ArrayBuffer) {
    const pcm = new DataView(data);
    const levels = [...this.levels];
    for (let start = 0; start < data.byteLength; start += 1600) {
      const end = Math.min(start + 1600, data.byteLength);
      let energy = 0;
      for (let i = start; i < end; i += 2) {
        const sample = pcm.getInt16(i, true) / 32768;
        energy += sample * sample;
      }
      const rms = Math.sqrt((2 * energy) / (end - start));
      levels.push(Math.min(1, Math.sqrt(rms * 4)));
    }
    this.levels = levels.slice(-waveformBars);
    this.#samples += data.byteLength / 2;
    this.seconds = Math.floor(this.#samples / 16000);
  }

  stop(submit = false) {
    if (this.phase !== "recording") return;
    this.#submit = submit;
    this.phase = !submit && this.text ? "editing" : "finishing";
    clearTimeout(this.#timer);
    this.#timer = setTimeout(() => this.cancel(disconnected), 40000);
    this.#recorder?.port.postMessage("stop", []);
  }

  prewarm() {
    if (!this.available) return;
    const target = this.target();
    if (
      this.phase ||
      this.#warm ||
      !target ||
      "agentId" in target ||
      "geminiAccountId" in target ||
      !window.isSecureContext ||
      !navigator.mediaDevices?.getUserMedia
    )
      return;
    try {
      const socket = (this.#warm = this.owner().dictate({ prewarm: target }));
      const discard = () => {
        if (socket === this.#warm) this.#takeWarm()?.close();
      };
      // There are no transcript events until Start. Older servers reject
      // prewarming, so discard their response without disturbing the draft.
      socket.addEventListener("message", discard, { once: true });
      socket.addEventListener("close", discard, { once: true });
      this.#expiry = setTimeout(discard, 10000);
    } catch {
      // Focus is speculative. Dictate still opens a normal connection.
    }
  }

  #takeWarm() {
    clearTimeout(this.#expiry);
    const socket = this.#warm;
    this.#warm = undefined;
    return socket;
  }

  start() {
    if (!this.available || this.phase) return;
    const target = this.target();
    if (!target) return;
    if (!window.isSecureContext || !navigator.mediaDevices?.getUserMedia) {
      this.error = "Microphone access requires HTTPS or localhost.";
      return;
    }
    this.error = "";
    this.phase = "connecting";
    try {
      // Capture locally during admission. Only ready authorizes transmission.
      const audio = (this.#audio = new AudioContext({ sampleRate: 16000 }));
      const warm = this.#takeWarm();
      this.#connect(target, warm && warm.readyState <= WebSocket.OPEN ? warm : undefined);
      void audio.resume().catch(() => {
        if (audio === this.#audio) this.cancel(unavailable);
      });
      this.#startup = setTimeout(() => this.cancel("Dictation timed out."), 40000);
      void this.#capture(audio);
    } catch {
      this.cancel(unavailable);
    }
  }

  #connect(target: DictationTarget, warm?: WebSocket) {
    const socket = (this.#socket = warm ?? this.owner().dictate(target));
    if (warm) {
      const activate = () => {
        if (socket === this.#socket && socket.readyState === WebSocket.OPEN)
          socket.send(JSON.stringify({ start: true }));
      };
      if (warm.readyState === WebSocket.OPEN) activate();
      else warm.addEventListener("open", activate, { once: true });
    }
    const fail = (message: string) => {
      if (socket !== this.#socket) return;
      // A stale handshake can fail as it is claimed. Before ready nothing
      // has left the audio queue, so it is safe to try once from cold.
      if (!warm || this.#ready) return this.cancel(message);
      socket.close();
      try {
        this.#connect(target);
      } catch {
        this.cancel(disconnected);
      }
    };
    socket.addEventListener("close", () => fail(disconnected));
    socket.addEventListener("message", ({ data }) => {
      if (socket !== this.#socket) return;
      try {
        const event = JSON.parse(data);
        if (typeof event.failure === "string") return fail(event.failure);
        if (event.agyStarting && !this.#ready) {
          this.agyStarting = true;
        } else if (event.ready && !this.#ready) {
          this.agyStarting = false;
          this.#ready = true;
          if (this.phase !== "connecting") clearTimeout(this.#startup);
          this.#flush(socket);
        } else if (event.done) {
          if (!this.#sentStop) return this.cancel(disconnected);
          this.#final = event.text?.trim();
          if (!this.#final) return this.cancel("No speech detected. Try again.");
          clearTimeout(this.#timer);
          this.#socket = undefined;
          socket.close();
          this.finish();
        } else if (typeof event.text === "string" && this.phase !== "editing") {
          this.text = event.text;
          if (this.phase === "finishing" && !this.#submit && this.text) this.phase = "editing";
        }
      } catch {
        this.cancel(disconnected);
      }
    });
  }

  // Keep the original draft untouched until done. A late final must not
  // replace typing or tear down an active input method composition.
  finish() {
    const final = this.#final;
    if (!final || this.composing) return;
    const submit = this.#submit;
    const editor = this.editor;
    const base = this.text;
    const edited = editor?.value ?? base;
    let caret = editor?.selectionStart;
    let result = final;
    let notice = "";
    if (edited !== base && edited !== final) {
      if (edited.startsWith(base)) {
        result = final + edited.slice(base.length);
        if (caret !== undefined && caret >= base.length) caret += final.length - base.length;
      } else if (final.startsWith(base)) {
        result = edited + final.slice(base.length);
      } else {
        result = edited;
        notice = "Kept your edits. Final transcript: " + final;
      }
    } else if (caret === base.length) {
      caret = final.length;
    }
    this.cancel();
    this.error = notice;
    if (result) this.insert(result, submit, caret);
  }

  #flush(socket: WebSocket) {
    if (!this.#ready || this.#retry !== undefined) return;
    while (this.#pending.length) {
      if (socket.readyState !== WebSocket.OPEN) return this.cancel(disconnected);
      // A few seconds of queued audio exceed the live socket's high-water mark.
      if (socket.bufferedAmount > 128 * 1024) {
        this.#retry = setTimeout(() => {
          this.#retry = undefined;
          this.#flush(socket);
        }, 25);
        return;
      }
      const data = this.#pending.shift();
      if (!data) {
        this.#sentStop = true;
        socket.send(JSON.stringify({ stop: true }));
        clearTimeout(this.#timer);
        this.#timer = setTimeout(() => this.cancel(disconnected), 20000);
        return;
      }
      socket.send(JSON.stringify({ audio: btoa(String.fromCharCode(...new Uint8Array(data))) }));
    }
  }

  async #capture(audio: AudioContext) {
    try {
      await audio.audioWorklet.addModule(worklet);
      if (this.#audio !== audio) return;
      const stream = await navigator.mediaDevices.getUserMedia({ audio: { channelCount: 1 } });
      if (this.#audio !== audio) {
        stream.getTracks().forEach((track) => track.stop());
        return;
      }
      this.#stream = stream;
      stream.getAudioTracks()[0].addEventListener("ended", () => {
        if (this.#stream === stream) this.cancel(unavailable);
      });
      const recorder = (this.#recorder = new AudioWorkletNode(audio, "pcm-recorder", {
        channelCount: 1,
        channelCountMode: "explicit",
        numberOfOutputs: 0,
      }));
      recorder.addEventListener("processorerror", () => {
        if (this.#audio === audio) this.cancel(unavailable);
      });
      recorder.port.addEventListener("message", ({ data }: MessageEvent<ArrayBuffer | null>) => {
        if (this.#audio !== audio) return;
        // Worklet frames are 100 ms, followed by a short tail and a stop marker.
        if (this.#pending.length >= 402) return this.cancel(disconnected);
        if (data) this.#meter(data);
        else this.#release();
        this.#pending.push(data);
        if (this.#socket) this.#flush(this.#socket);
      });
      recorder.port.start();
      const source = (this.#source = audio.createMediaStreamSource(stream));
      source.connect(recorder);
      if (audio.state === "suspended") {
        void audio.resume().catch(() => {
          if (audio === this.#audio) this.cancel(unavailable);
        });
      }
      this.phase = "recording";
      if (this.#ready) clearTimeout(this.#startup);
      this.#timer = setTimeout(() => this.stop(), 200000);
    } catch {
      if (this.#audio === audio) this.cancel(unavailable);
    }
  }
}

export type VoiceControls = Pick<
  Dictation,
  | "editor"
  | "composing"
  | "finish"
  | "available"
  | "phase"
  | "agyStarting"
  | "text"
  | "error"
  | "seconds"
  | "levels"
  | "prewarm"
  | "start"
  | "cancel"
  | "stop"
>;
