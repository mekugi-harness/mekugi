import {
  type GeminiWebClient, channelZX, nestedMessage, parseProtoFields, pbBytesField,
  pbFirstString, pbFirstVarint, pbStringField, pbVarintField, repeatedMessages,
} from "./gemini-web";

// Gemini Web S3 uses a different WebChannel and API key from processSession.
// The recorder already supplies little-endian mono PCM16, not WAV or Opus.
function setup(language: string) {
  const locale = language === "zh-HK" ? "yue-Hant-HK" : language === "zh-TW" ? "cmn-Hant-TW" : language;
  const rate = Buffer.alloc(4);
  rate.writeFloatLE(16000);
  return [
    ...pbStringField(1, "beyond-a2a-recognizer"),
    ...pbVarintField(2, 0), // logging disabled
    ...pbBytesField(293000, pbBytesField(2, pbStringField(1, locale))),
    ...pbBytesField(293100, [
      (2 << 3) | 5, ...rate, ...pbVarintField(3, 0), ...pbVarintField(4, 1),
    ]),
    ...pbBytesField(294000, [...pbStringField(2, "bard-web-frontend"), ...pbStringField(8, "Web")]),
    ...pbBytesField(294500, [
      ...pbBytesField(1, pbStringField(10, locale)),
      ...[5, 40, 41, 52].flatMap((tag) => pbVarintField(tag, 1)),
    ]),
  ];
}

async function* packets(response: Response) {
  if (!response.ok || !response.body) throw new Error("Gemini speech stream unavailable.");
  const reader = response.body.getReader();
  const decoder = new TextDecoder();
  let buffer = "";
  try {
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      buffer += decoder.decode(value, { stream: true });
      // Each batch is <length> LF <JSON>; adjacent batches have no separator.
      for (;;) {
        const match = /^(\d+)\n/.exec(buffer);
        if (!match) break;
        const end = match[0].length + Number(match[1]);
        if (buffer.length < end) break;
        const batch: [number, [string]][] = JSON.parse(buffer.slice(match[0].length, end));
        buffer = buffer.slice(end);
        for (const [seq, [payload]] of batch) yield { seq, payload };
      }
      if (buffer.length > 1 << 20) throw new Error("Oversized Gemini speech packet.");
    }
    if (buffer) throw new Error("Incomplete Gemini speech packet.");
  } finally {
    await reader.cancel().catch(() => {});
  }
}

export class GeminiSpeech {
  private readonly controller = new AbortController();
  private readonly channel;
  private rid = Math.floor(Math.random() * 100000);
  private aid = 0;
  private offset = 0;
  private session = "";
  private complete = false;
  readonly events = this.listen();

  constructor(client: GeminiWebClient) {
    this.channel = client.speechChannel();
  }

  private query(rid: string | number) {
    return `VER=8&RID=${rid}&AID=${this.aid}&zx=${channelZX()}&t=1` + this.session;
  }

  async open() {
    const response = await this.channel.request(
      this.query(this.rid++) + "&CVER=22&X-HTTP-Session-Id=gsessionid",
      this.controller.signal, "count=0",
    );
    const gsid = response.headers.get("x-http-session-id");
    const sid = (await response.text()).match(/\["c","([^"]+)"/)?.[1];
    if (!response.ok || !gsid || !sid) throw new Error("Gemini speech rejected connection.");
    this.session = "&gsessionid=" + encodeURIComponent(gsid) + "&SID=" + encodeURIComponent(sid);
    await this.post([setup(this.channel.language)]);
  }

  private async post(messages: number[][]) {
    const body = new URLSearchParams({ count: String(messages.length), ofs: String(this.offset) });
    for (const [index, message] of messages.entries()) {
      body.set("req" + index + "___data__", Buffer.from(message).toString("base64"));
    }
    this.offset += messages.length;
    const response = await this.channel.request(this.query(this.rid++), this.controller.signal, body.toString());
    await response.text();
    if (!response.ok) throw new Error("Gemini speech rejected audio.");
  }

  send(audio: string[], stop: boolean) {
    const frames = audio.map((data) => pbBytesField(293101, pbBytesField(1, Buffer.from(data, "base64"))));
    if (stop) frames.push(pbVarintField(3, 1));
    return this.post(frames);
  }

  close() {
    if (this.controller.signal.aborted) return;
    this.controller.abort();
    if (!this.session || this.complete) return;
    void this.channel.request(this.query(this.rid++) + "&TYPE=terminate", AbortSignal.timeout(2000), "")
      .then((response) => response.body?.cancel()).catch(() => {});
  }

  private async *listen() {
    let committed = "";
    for (;;) {
      const response = await this.channel.request(
        this.query("rpc") + "&CI=0&TYPE=xmlhttp", this.controller.signal,
      );
      for await (const { seq, payload } of packets(response)) {
        this.aid = seq;
        if (payload === "noop") continue;
        const fields = parseProtoFields(Buffer.from(payload, "base64"));
        const status = pbFirstVarint(fields, 1);
        if (payload === "close" || payload === "stop" || status === 2) {
          throw new Error("Gemini speech ended unexpectedly.");
        }
        const result = nestedMessage(fields, 1253625, 1);
        if (result && !pbFirstVarint(result, 2)) {
          const final = nestedMessage(result, 3, 3);
          const interim = nestedMessage(result, 4);
          if (final) {
            committed += pbFirstString(final, 1);
            yield { text: committed };
          } else if (interim) {
            const best = nestedMessage(interim, 14);
            const text = best ? pbFirstString(best, 1)
              : Array.from(repeatedMessages(interim, 1), (item) => pbFirstString(item, 1)).join("");
            yield { text: committed + text };
          }
        }
        if (status === 1) {
          this.complete = true;
          return { text: committed, done: true };
        }
      }
    }
  }
}
