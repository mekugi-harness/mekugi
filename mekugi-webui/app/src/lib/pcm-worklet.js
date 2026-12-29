// Web Audio resamples the mono source to 16 kHz. Flush 100 ms at a time.
class PCMRecorder extends AudioWorkletProcessor {
  frame = new DataView(new ArrayBuffer(3200));
  offset = 0;
  stopped = false;

  constructor() {
    super();
    this.port.addEventListener("message", () => {
      this.stopped = true;
      if (this.offset) this.flush();
      this.port.postMessage(null, []);
    });
    this.port.start();
  }

  flush() {
    const data = this.frame.buffer.slice(0, this.offset);
    this.port.postMessage(data, [data]);
    this.offset = 0;
  }

  process([input]) {
    if (this.stopped) return false;
    if (!input?.[0]) return true;
    for (const sample of input[0]) {
      this.frame.setInt16(this.offset, Math.max(-32768, Math.min(32767, sample * 32768)), true);
      this.offset += 2;
      if (this.offset === this.frame.byteLength) this.flush();
    }
    return true;
  }
}

registerProcessor("pcm-recorder", PCMRecorder);
