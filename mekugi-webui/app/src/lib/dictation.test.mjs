import assert from "node:assert/strict";
import { test } from "node:test";
import { mountEffectRoot, stateBox } from "../../test/reactivity.svelte.ts";

class FakeSocket extends EventTarget {
  static CONNECTING = 0;
  static OPEN = 1;
  static CLOSING = 2;
  static CLOSED = 3;

  readyState = FakeSocket.OPEN;
  bufferedAmount = 0;
  sent = [];
  closed = false;

  send(data) {
    this.sent.push(JSON.parse(data));
  }

  close() {
    if (this.closed) return;
    this.closed = true;
    this.readyState = FakeSocket.CLOSED;
    this.dispatchEvent(new Event("close"));
  }

  receive(payload) {
    this.dispatchEvent(new MessageEvent("message", { data: JSON.stringify(payload) }));
  }
}

class FakeAudioEnvironment {
  sockets = [];
  sources = [];
  tracks = [];
  recorders = [];

  install() {
    const prev = {
      window: globalThis.window,
      navigator: globalThis.navigator,
      WebSocket: globalThis.WebSocket,
      AudioContext: globalThis.AudioContext,
      AudioWorkletNode: globalThis.AudioWorkletNode,
    };
    const env = this;
    globalThis.window = { isSecureContext: true };
    globalThis.WebSocket = FakeSocket;
    globalThis.navigator = {
      mediaDevices: {
        async getUserMedia() {
          const track = Object.assign(new EventTarget(), {
            stopped: false,
            stop() {
              this.stopped = true;
            },
          });
          env.tracks.push(track);
          return {
            getTracks: () => [track],
            getAudioTracks: () => [track],
          };
        },
      },
    };
    globalThis.AudioContext = class {
      state = "running";
      closed = false;
      audioWorklet = {
        async addModule() {},
      };
      async resume() {
        this.state = "running";
      }
      createMediaStreamSource() {
        const source = {
          connected: false,
          disconnected: false,
          connect() {
            this.connected = true;
          },
          disconnect() {
            this.disconnected = true;
          },
        };
        env.sources.push(source);
        return source;
      }
      async close() {
        this.closed = true;
      }
    };
    globalThis.AudioWorkletNode = class extends EventTarget {
      disconnected = false;
      port = Object.assign(new EventTarget(), {
        started: false,
        start() {
          this.started = true;
        },
        postMessage: (msg) => {
          if (msg === "stop") {
            this.port.dispatchEvent(new MessageEvent("message", { data: null }));
          }
        },
      });
      constructor() {
        super();
        env.recorders.push(this);
      }
      disconnect() {
        this.disconnected = true;
      }
    };
    return () => {
      globalThis.window = prev.window;
      globalThis.navigator = prev.navigator;
      globalThis.WebSocket = prev.WebSocket;
      globalThis.AudioContext = prev.AudioContext;
      globalThis.AudioWorkletNode = prev.AudioWorkletNode;
    };
  }

  machine(id = "m1") {
    return {
      id,
      dictate: (req) => {
        const socket = new FakeSocket();
        socket.request = req;
        this.sockets.push(socket);
        return socket;
      },
    };
  }
}

const { Dictation } = await import("./dictation.svelte.ts");

test("Dictation ignores background target refreshes, transient canStart flips, and initial scope hydration", async () => {
  const env = new FakeAudioEnvironment();
  const restore = env.install();
  try {
    const owner = stateBox(env.machine("m1"));
    const profiles = stateBox([{ id: null, providerId: "openai" }]);
    const canStart = stateBox(true);
    const scope = stateBox("");
    const inserted = [];

    const mounted = await mountEffectRoot(
      () =>
        new Dictation(
          () => owner.value,
          () =>
            profiles.value.find((p) => (p.id ?? "") === "")?.providerId === "openai"
              ? { profile: undefined }
              : undefined,
          (text, submit) => inserted.push({ text, submit }),
          {
            canStart: () => canStart.value,
            scope: () => scope.value,
          },
        ),
    );

    const speech = mounted.value;
    speech.start();
    await mounted.flush();
    assert.equal(speech.phase, "recording");
    assert.equal(env.sockets.length, 1);
    assert.equal(env.sources.length, 1);
    assert.equal(env.sources[0].connected, true);
    assert.equal(env.sources[0].disconnected, false);

    env.sockets[0].receive({ ready: true });
    env.sockets[0].receive({ text: "Hello world" });
    assert.equal(speech.text, "Hello world");

    // Background profiles array refresh with same provider must not cancel dictation.
    profiles.value = [{ id: null, providerId: "openai" }];
    await mounted.flush();
    assert.equal(speech.phase, "recording");
    assert.equal(env.sockets[0].closed, false);

    // Transient asking / control-socket reconnect flips canStart=false without cancelling.
    canStart.value = false;
    await mounted.flush();
    assert.equal(speech.available, false);
    assert.equal(speech.phase, "recording");
    assert.equal(env.sockets[0].closed, false);

    // Initial empty-to-nonempty workspace hydration must not cancel dictation.
    scope.value = "/repo/a";
    await mounted.flush();
    assert.equal(speech.phase, "recording");
    assert.equal(env.sockets[0].closed, false);

    // Stop and deliver final transcript even if the socket enters CLOSING before message dispatch.
    speech.stop();
    await mounted.flush();
    assert.equal(env.sources[0].disconnected, true);
    assert.equal(env.tracks[0].stopped, true);
    env.sockets[0].readyState = FakeSocket.CLOSING;
    env.sockets[0].receive({ text: "Hello world!", done: true });

    assert.equal(speech.phase, undefined);
    assert.equal(speech.error, "");
    assert.deepEqual(inserted, [{ text: "Hello world!", submit: false }]);

    mounted.dispose();
  } finally {
    restore();
  }
});

test("Dictation retires active recordings on machine, target, or non-empty scope changes and drops idle warm sockets when unavailable", async () => {
  const env = new FakeAudioEnvironment();
  const restore = env.install();
  try {
    const owner = stateBox(env.machine("m1"));
    const agentKind = stateBox("agy");
    const agents = stateBox([{ id: "agy", kind: "agy" }]);
    const canStart = stateBox(true);
    const scope = stateBox("session-1");

    const mounted = await mountEffectRoot(
      () =>
        new Dictation(
          () => owner.value,
          () => {
            const found = agents.value.find((a) => a.id === "agy");
            return found?.kind === agentKind.value ? { agentId: found.id } : undefined;
          },
          () => {},
          {
            canStart: () => canStart.value,
            scope: () => scope.value,
          },
        ),
    );
    const speech = mounted.value;

    // Replacing ACP agents array with equal kind does not cancel active recording.
    speech.start();
    await mounted.flush();
    assert.equal(speech.phase, "recording");
    agents.value = [{ id: "agy", kind: "agy" }];
    await mounted.flush();
    assert.equal(speech.phase, "recording");

    // Switching to another session on the same AGY provider retires dictation.
    scope.value = "session-2";
    await mounted.flush();
    assert.equal(speech.phase, undefined);
    assert.equal(env.sockets[0].closed, true);
    assert.equal(env.sources[0].disconnected, true);

    // Switching machines retires dictation.
    speech.start();
    await mounted.flush();
    assert.equal(speech.phase, "recording");
    owner.value = env.machine("m2");
    await mounted.flush();
    assert.equal(speech.phase, undefined);
    assert.equal(env.sockets[1].closed, true);

    mounted.dispose();
  } finally {
    restore();
  }
});

test("Dictation closes idle prewarm socket when canStart turns false", async () => {
  const env = new FakeAudioEnvironment();
  const restore = env.install();
  try {
    const owner = stateBox(env.machine("m1"));
    const canStart = stateBox(true);
    const mounted = await mountEffectRoot(
      () =>
        new Dictation(
          () => owner.value,
          () => ({ thread: "t1" }),
          () => {},
          { canStart: () => canStart.value },
        ),
    );
    const speech = mounted.value;
    speech.prewarm();
    assert.equal(env.sockets.length, 1);
    assert.equal(env.sockets[0].closed, false);

    canStart.value = false;
    await mounted.flush();
    assert.equal(env.sockets[0].closed, true);

    mounted.dispose();
  } finally {
    restore();
  }
});
