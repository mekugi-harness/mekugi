import type { Machine } from "./hub.svelte";
import type { DictationTarget } from "./transport";
import worklet from "./pcm-worklet.js?url&no-inline";

export type Phase = "connecting" | "recording" | "finishing";

export const waveformBars = 160;
const disconnected = "Dictation disconnected. Try again.";
const unavailable = "Could not record. Check microphone access and try again.";

export class Dictation {
  phase = $state<Phase>();
  text = $state("");
  error = $state("");
  levels = $state.raw<number[]>([]);
  seconds = $state(0);
  #samples = 0;
  #submit = false;
  #socket?: WebSocket;
  #audio?: AudioContext;
  #recorder?: AudioWorkletNode;
  #stream?: MediaStream;
  #timer?: ReturnType<typeof setTimeout>;

  constructor(
    private owner: () => Machine,
    private target: () => DictationTarget | undefined,
    private insert: (text: string, submit: boolean) => void,
  ) {
    // Retire even when a new session uses the same provider.
    $effect(() => {
      owner();
      target();
      return () => this.cancel();
    });
  }

  get available() {
    return !!this.target();
  }

  #release() {
    this.#stream?.getTracks().forEach((track) => track.stop());
    this.#stream = undefined;
    this.#recorder?.disconnect();
    this.#recorder = undefined;
    void this.#audio?.close();
    this.#audio = undefined;
  }

  cancel(error = "") {
    clearTimeout(this.#timer);
    this.#release();
    this.#socket?.close();
    this.#socket = undefined;
    this.phase = undefined;
    this.#submit = false;
    this.#samples = 0;
    this.levels = [];
    this.seconds = 0;
    this.text = "";
    this.error = error;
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
    this.phase = "finishing";
    clearTimeout(this.#timer);
    this.#timer = setTimeout(() => this.cancel(disconnected), 20000);
    this.#recorder?.port.postMessage("stop", []);
  }

  start() {
    const target = this.target();
    if (!target || this.phase) return;
    if (!window.isSecureContext || !navigator.mediaDevices?.getUserMedia) {
      this.error = "Microphone access requires HTTPS or localhost.";
      return;
    }
    this.error = "";
    this.phase = "connecting";
    try {
      // Resume under the user's activation, but don't open the mic until admitted.
      const audio = (this.#audio = new AudioContext({ sampleRate: 16000 }));
      const socket = (this.#socket = this.owner().dictate(target));
      void audio.resume().catch(() => {
        if (socket === this.#socket) this.cancel(unavailable);
      });
      this.#timer = setTimeout(() => this.cancel("Dictation timed out."), 40000);
      socket.addEventListener("close", () => {
        if (socket === this.#socket) this.cancel(disconnected);
      });
      socket.addEventListener("message", ({ data }) => {
        if (socket !== this.#socket || socket.readyState !== WebSocket.OPEN) return;
        try {
          const event = JSON.parse(data);
          if (typeof event.failure === "string") return this.cancel(event.failure);
          if (event.ready && this.phase === "connecting") {
            void this.#capture(socket, audio);
          } else if (event.done) {
            if (this.phase !== "finishing") return this.cancel(disconnected);
            const final = event.text?.trim();
            if (!final) return this.cancel("No speech detected. Try again.");
            const submit = this.#submit;
            this.cancel();
            this.insert(final, submit);
          } else if (typeof event.text === "string") {
            this.text = event.text;
          }
        } catch {
          this.cancel(disconnected);
        }
      });
    } catch {
      this.cancel(unavailable);
    }
  }

  async #capture(socket: WebSocket, audio: AudioContext) {
    try {
      await audio.audioWorklet.addModule(worklet);
      if (this.#socket !== socket) return;
      const stream = await navigator.mediaDevices.getUserMedia({ audio: { channelCount: 1 } });
      if (this.#socket !== socket) {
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
        if (this.#socket === socket) this.cancel(unavailable);
      });
      recorder.port.addEventListener("message", ({ data }: MessageEvent<ArrayBuffer | null>) => {
        if (this.#socket !== socket) return;
        if (socket.readyState !== WebSocket.OPEN || socket.bufferedAmount > 128 * 1024) {
          return this.cancel(disconnected);
        }
        if (!data) {
          this.#release();
          socket.send(JSON.stringify({ stop: true }));
        } else {
          this.#meter(data);
          socket.send(
            JSON.stringify({ audio: btoa(String.fromCharCode(...new Uint8Array(data))) }),
          );
        }
      });
      recorder.port.start();
      audio.createMediaStreamSource(stream).connect(recorder);
      this.phase = "recording";
      clearTimeout(this.#timer);
      this.#timer = setTimeout(() => this.stop(), 200000);
    } catch {
      if (this.#socket === socket) this.cancel(unavailable);
    }
  }
}

export type VoiceControls = Pick<
  Dictation,
  "available" | "phase" | "text" | "error" | "seconds" | "levels" | "start" | "cancel" | "stop"
>;
