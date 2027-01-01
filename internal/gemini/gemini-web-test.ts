import assert from "node:assert/strict";
import { mkdtemp, readdir, rm, stat, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  GoogleCookieJar,
  MultiAccountCookieStore,
  parseGoogleCookies,
} from "./gemini-cookies";
import {
  AUTO_CONTINUE_MARKER,
  cleanGeminiMarkdown,
  isAutoContinueTailPrefix,
  stripAutoContinueMarker,
  computeSapisidHash,
  encodeJSPB,
  encodeProcessSessionTurn,
  GeminiAuthError,
  GeminiWebClient,
  parseBootstrapHtml,
  parseCustomMcpPermissions,
  parseCustomMcpServers,
  parseProtoFields,
  parseUsageLimitsPayload,
} from "./gemini-web";

// 1. Cookie parsing across formats
{
  const fromHeader = parseGoogleCookies(
    "Cookie: SAPISID=s1; __Secure-1PSID=p1; __Secure-1PSIDTS=t1; OSID=o1",
  );
  assert.equal(fromHeader.length, 4);
  assert.equal(fromHeader.find((c) => c.name === "OSID")?.domain, "gemini.google.com");
  assert.equal(fromHeader.find((c) => c.name === "SAPISID")?.domain, ".google.com");

  const fromCurl = parseGoogleCookies("curl -H 'cookie: SAPISID=s2; __Secure-1PSID=p2' /app");
  assert.equal(fromCurl.find((c) => c.name === "SAPISID")?.value, "s2");

  const fromStorage = parseGoogleCookies(
    JSON.stringify({
      cookies: [
        { name: "SAPISID", value: "s3", domain: ".google.com", path: "/" },
        { name: "__Secure-1PSID", value: "p3", domain: ".google.com", path: "/" },
        { name: "ignored", value: "x", domain: ".example.com", path: "/" },
      ],
    }),
  );
  assert.equal(fromStorage.length, 2);

  const fromNetscape = parseGoogleCookies(
    "# Netscape HTTP Cookie File\n" +
      ".google.com\tTRUE\t/\tTRUE\t1999999999\tSAPISID\ts4\n" +
      "#HttpOnly_.google.com\tTRUE\t/\tTRUE\t1999999999\t__Secure-1PSID\tp4\n",
  );
  assert.equal(fromNetscape.length, 2);
  assert.equal(fromNetscape[1]!.httpOnly, true);

  assert.throws(() => parseGoogleCookies("FOO=bar"), /Missing required Google cookie/);
}

// 2. JSPB + SAPISIDHASH + Bootstrap HTML
{
  const encoded = encodeJSPB([1, "abc", [4, 5]]);
  assert.deepEqual(
    [...encoded],
    [0x08, 0x01, 0x12, 0x03, 0x61, 0x62, 0x63, 0x1a, 0x02, 0x04, 0x05],
  );

  const jar = new GoogleCookieJar({
    authUser: 0,
    cookies: [
      { name: "SAPISID", value: "a", domain: ".google.com", path: "/" },
      { name: "__Secure-1PAPISID", value: "b", domain: ".google.com", path: "/" },
      { name: "__Secure-3PAPISID", value: "c", domain: ".google.com", path: "/" },
    ],
  });
  const auth = computeSapisidHash(jar, "https://gemini.google.com", 1700000000);
  assert.match(
    auth,
    /^SAPISIDHASH 1700000000_[0-9a-f]{40} SAPISID1PHASH 1700000000_[0-9a-f]{40} SAPISID3PHASH 1700000000_[0-9a-f]{40}$/,
  );

  assert.throws(
    () => parseBootstrapHtml('{"cfb2h":"bl1","FdrFJe":"1","d2zJAe":"k","PI9WOb":"t"}'),
    /not signed in/i,
  );
}

// 3. Account bootstrap, cookie rotation, mentions and connector discovery
let lastRotateBody = "";
let savedCookieUpdates = 0;
let mentionAuthExpired = false;
let permissionWriteBodies: Array<{ xsrf: string | null; body: unknown }> = [];
let mcpPermissionStates: Record<string, string> = {
  exec: "STATE_ALWAYS_ASK",
  wait: "STATE_ALWAYS_ALLOW",
  schedule_wakeup: "STATE_ALWAYS_ASK",
};

const server = Bun.serve({
  hostname: "127.0.0.1",
  port: 0,
  async fetch(req) {
    const url = new URL(req.url);
    if (url.pathname === "/app") {
      return new Response(
        '<html><script>{"SNlM0e":"xsrf123","cfb2h":"boq_bl_1","FdrFJe":"999","TuX5cc":"en","oPEP7c":"user@example.com","d2zJAe":"apiKey1","PI9WOb":"srvTok1"}</script></html>',
        { headers: { "content-type": "text/html" } },
      );
    }
    if (url.pathname === "/_/BardChatUi/data/batchexecute") {
      const rpcId = url.searchParams.get("rpcids");
      if (rpcId === "SFvMZb") {
        const payload = [[["mcp-1", "https://assets.invalid/mcp", "Mekugi Devbox", "Devbox", null, null, [1]]]];
        const frame = mentionAuthExpired
          ? JSON.stringify([["wrb.fr", rpcId, null, null, null, [7], "generic"]])
          : JSON.stringify([["wrb.fr", rpcId, JSON.stringify(payload)]]);
        return new Response(")]}'\n\n" + frame + "\n");
      }
      const row: unknown[] = Array.from({ length: 18 }, () => null);
      row[0] = "hash_hydrogen";
      row[11] = "4 Hydrogen";
      row[17] = 1;
      const cat: unknown[] = Array.from({ length: 18 }, () => null);
      cat[0] = 1;
      cat[15] = [row];
      cat[16] = [8];
      cat[17] = [19];
      const frame = JSON.stringify([["wrb.fr", "otAQ7b", JSON.stringify(cat)]]);
      return new Response(")]}'\n\n" + frame + "\n");
    }
    if (url.pathname === "/_/BardChatUi/graphql/schemas/GEMINI_WEB_GRAPHQL/executeQuery") {
      if (req.method === "GET") {
        assert.equal(url.searchParams.get("query_signature"), "2/53cVIMkyGYM8hiccnWyzGRQM3wTlOqB7ovrKWGSB/Rg=");
        const vars = JSON.parse(url.searchParams.get("variables") ?? "{}");
        assert.equal(vars.serverId, "mcp-1");
        assert.equal(vars.includePermissions, true);
        return Response.json([{
          data: {
            viewer: {
              rpcs: {
                getCustomMcpServer: {
                  clientPermissions: [
                    {
                      state: mcpPermissionStates.exec,
                      permissionId: {
                        functionCallId: { agent: "custom_mcp__mcp-1", functionName: "exec" },
                        attributes: [{ key: "operation_schema_hash", value: "hash-exec" }],
                      },
                    },
                    {
                      state: mcpPermissionStates.wait,
                      permissionId: {
                        functionCallId: { agent: "custom_mcp__mcp-1", functionName: "wait" },
                        attributes: [{ key: "operation_schema_hash", value: "hash-wait" }],
                      },
                    },
                    {
                      state: mcpPermissionStates.schedule_wakeup,
                      permissionId: {
                        functionCallId: { agent: "custom_mcp__mcp-1", functionName: "schedule_wakeup" },
                        attributes: [{ key: "operation_schema_hash", value: "hash-wakeup" }],
                      },
                    },
                  ],
                },
              },
            },
          },
        }]);
      }
      if (req.method === "POST") {
        const body = await req.json() as {
          querySignature?: string;
          variables?: { request?: { writes?: Array<{ permissionId?: { functionCallId?: { functionName?: string } }; newState?: string }> } };
        };
        permissionWriteBodies.push({ xsrf: req.headers.get("x-framework-xsrf-token"), body });
        for (const write of body.variables?.request?.writes ?? []) {
          const fn = write.permissionId?.functionCallId?.functionName;
          if (fn && write.newState) mcpPermissionStates[fn] = write.newState;
        }
        return Response.json([{ data: { batchWriteToolPermissions: { permissions: [] } } }]);
      }
    }
    if (url.pathname === "/RotateCookiesPage") {
      return new Response("<script>init('12345', 658, 0, 0, 600)</script>");
    }
    if (url.pathname === "/RotateCookies") {
      lastRotateBody = await req.text();
      return new Response(')]}\'\n\n[["identity.hfcr",600],["di",5]]', {
        headers: {
          "Set-Cookie":
            "__Secure-1PSIDTS=rotated_val; Domain=.google.com; Path=/; Secure; HttpOnly",
        },
      });
    }
    return new Response("not found", { status: 404 });
  },
});

try {
  const origin = server.url.origin;
  const client = new GeminiWebClient(
    {
      authUser: 0,
      cookies: parseGoogleCookies(
        "SAPISID=s1; __Secure-1PSID=p1; __Secure-1PAPISID=p1a; __Secure-3PAPISID=p3a",
      ),
    },
    {
      endpoints: {
        geminiOrigin: origin,
        rotatePageUrl: origin + "/RotateCookiesPage",
        rotateCookiesUrl: origin + "/RotateCookies",
      },
      onSave: async () => {
        savedCookieUpdates++;
      },
    },
  );

  const boot = await client.init();
  assert.equal(boot.email, "user@example.com");
  assert.equal(boot.defaultModel.displayName, "4 Hydrogen");

  const nextRotateMs = await client.rotateCookies();
  assert.equal(savedCookieUpdates, 1);
  assert.equal(lastRotateBody, '[658,"12345"]');
  assert.equal(nextRotateMs, 600_000);

  const imgOrigin = ["https:", "", "assets.invalid"].join("/");
  const mcps = parseCustomMcpServers([
    [
      [
        "mcp-1",
        imgOrigin + "/mcp",
        "Mekugi Devbox",
        "Remote devbox",
        imgOrigin + "/m.png",
        null,
        [1],
      ],
      ["mcp-2", imgOrigin + "/off", "Disabled MCP", "", null, null, [2]],
    ],
    null,
  ]);
  assert.equal(mcps.length, 1);
  assert.equal(mcps[0]?.name, "Mekugi Devbox");
  assert.equal(mcps[0]?.category, "Connectors");

  const servers = await client.listMcpServers();
  assert.deepEqual(servers.map((server) => server.name), ["Mekugi Devbox"]);

  assert.deepEqual(parseCustomMcpPermissions(null), []);
  const perms = await client.getCustomMcpPermissions("custom_mcp__mcp-1");
  assert.equal(perms.length, 3);
  assert.deepEqual(perms.map((p) => [p.permissionId.functionCallId.functionName, p.state]), [
    ["exec", "STATE_ALWAYS_ASK"],
    ["wait", "STATE_ALWAYS_ALLOW"],
    ["schedule_wakeup", "STATE_ALWAYS_ASK"],
  ]);

  const updatedCount = await client.allowCustomMcpPermissions("custom_mcp__mcp-1");
  assert.equal(updatedCount, 2);
  assert.equal(permissionWriteBodies.length, 1);
  assert.equal(permissionWriteBodies[0]?.xsrf, "xsrf123");
  assert.deepEqual(permissionWriteBodies[0]?.body, {
    querySignature: "2/RLmbDwSNpUVydSvXzn30koh4GvSGTDhL4AqcgKZw74w=",
    variables: {
      request: {
        writes: [
          {
            permissionId: {
              functionCallId: { agent: "custom_mcp__mcp-1", functionName: "exec" },
              attributes: [{ key: "operation_schema_hash", value: "hash-exec" }],
            },
            newState: "STATE_ALWAYS_ALLOW",
          },
          {
            permissionId: {
              functionCallId: { agent: "custom_mcp__mcp-1", functionName: "schedule_wakeup" },
              attributes: [{ key: "operation_schema_hash", value: "hash-wakeup" }],
            },
            newState: "STATE_ALWAYS_ALLOW",
          },
        ],
      },
    },
  });
  // Idempotent when already STATE_ALWAYS_ALLOW (no extra POST)
  assert.equal(await client.allowCustomMcpPermissions("custom_mcp__mcp-1"), 0);
  assert.equal(permissionWriteBodies.length, 1);

  mentionAuthExpired = true;
  await assert.rejects(() => client.listMcpServers(), GeminiAuthError);
  assert.equal(client.info.connected, false);

  // 4. MultiAccountCookieStore: atomic 0600 persistence, serialization, empty/corrupt handling, clear
  const tempRoot = await mkdtemp(join(tmpdir(), "mekugi-cookie-store-"));
  try {
    const storeDir = join(tempRoot, "state");
    const storePath = join(storeDir, "cookies.json");
    const diskStore = new MultiAccountCookieStore(storePath);

    assert.deepEqual(await diskStore.loadAll(), []);

    const sampleState = {
      authUser: 1,
      cookies: [
        { name: "SAPISID", value: "s1", domain: ".google.com", path: "/" },
        { name: "__Secure-1PSID", value: "p1", domain: ".google.com", path: "/" },
      ],
    };
    const account = { id: "test", email: "test@example.com", state: sampleState, updatedAt: 1 };
    await diskStore.upsertAccounts(account);
    const dirInfo = await stat(storeDir);
    const fileInfo = await stat(storePath);
    assert.equal(dirInfo.mode & 0o777, 0o700);
    assert.equal(fileInfo.mode & 0o777, 0o600);
    assert.deepEqual(await readdir(storeDir), ["cookies.json"]);

    const reloaded = await new MultiAccountCookieStore(storePath).loadAll();
    assert.deepEqual(reloaded, [account]);

    // Concurrent saves serialize cleanly without corrupting JSON or leaving temp files.
    await Promise.all(
      Array.from({ length: 8 }, (_, idx) =>
        diskStore.upsertAccounts({ ...account, state: { ...sampleState, authUser: idx } }),
      ),
    );
    assert.deepEqual(await readdir(storeDir), ["cookies.json"]);
    const afterConcurrent = await diskStore.loadAll();
    assert.equal(afterConcurrent[0]?.state.authUser, 7);

    // Whitespace-only file loads as empty; corrupt JSON throws.
    await writeFile(storePath, "   \n", { mode: 0o600 });
    assert.deepEqual(await diskStore.loadAll(), []);
    await writeFile(storePath, "{corrupt", { mode: 0o600 });
    await assert.rejects(() => diskStore.loadAll());

    // Clear removes the file.
    await diskStore.clear();
    assert.deepEqual(await diskStore.loadAll(), []);

    // In-memory store isolates callers from internal state mutation.
    const memStore = new MultiAccountCookieStore();
    await memStore.upsertAccounts(account);
    sampleState.cookies[0]!.value = "mutated";
    const memLoaded = await memStore.loadAll();
    assert.equal(memLoaded[0]?.state.cookies[0]?.value, "s1");
    await memStore.clear();
    assert.deepEqual(await memStore.loadAll(), []);
  } finally {
    await rm(tempRoot, { recursive: true, force: true });
  }

  // Auto-continue marker stripping, tail prefix matching
  assert.deepEqual(stripAutoContinueMarker(AUTO_CONTINUE_MARKER), { text: "", continued: true });
  assert.deepEqual(stripAutoContinueMarker(`  ${AUTO_CONTINUE_MARKER}\n`), { text: "", continued: true });
  assert.deepEqual(stripAutoContinueMarker(`Checked 3 files.\n\n  ${AUTO_CONTINUE_MARKER}  \n`), {
    text: "Checked 3 files.",
    continued: true,
  });
  assert.deepEqual(stripAutoContinueMarker(`Use ${AUTO_CONTINUE_MARKER} on the last line.`), {
    text: `Use ${AUTO_CONTINUE_MARKER} on the last line.`,
    continued: false,
  });
  assert.deepEqual(stripAutoContinueMarker(`A\n${AUTO_CONTINUE_MARKER}\nB`), {
    text: `A\n${AUTO_CONTINUE_MARKER}\nB`,
    continued: false,
  });
  assert.equal(isAutoContinueTailPrefix("\n[mek"), true);
  assert.equal(isAutoContinueTailPrefix(`\n  ${AUTO_CONTINUE_MARKER}\n`), true);
  assert.equal(isAutoContinueTailPrefix("\n[mekugi:other"), false);
  // Clean lmdx_content placeholders without eating adjacent prose
  assert.equal(
    cleanGeminiMarkdown(
      "http://googleusercontent.com/lmdx_content/abc123Because I cannot\n\nhttp://googleusercontent.com/lmdx_content/def456\nDone.",
    ),
    "Because I cannot\n\nDone.",
  );

  // Usage limits parser (GXU_FIVE_HOURLY + GXU_WEEKLY)
  const parsedUsage = parseUsageLimitsPayload(
    {
      data: {
        viewer: {
          checkStatus: {
            if_can_see_usage_limits: {
              rpcs: {
                getUsageInfo: {
                  useOverageAiCredits: false,
                  pools: [
                    {
                      poolType: "GXU_FIVE_HOURLY",
                      percentageUsed: 1,
                      gxu: { windowRefreshesAt: "2026-12-24T22:00:00Z" },
                    },
                    {
                      poolType: "GXU_WEEKLY",
                      percentageUsed: 0.4506693,
                      gxu: { windowRefreshesAt: "2026-12-30T00:00:00Z" },
                    },
                  ],
                },
              },
            },
          },
        },
      },
    },
    12345,
  );
  assert.deepEqual(parsedUsage, {
    fiveHour: {
      usedPercent: 100,
      remainingPercent: 0,
      resetsAt: "2026-12-24T22:00:00Z",
    },
    weekly: {
      usedPercent: 45,
      remainingPercent: 55,
      resetsAt: "2026-12-30T00:00:00Z",
    },
    useOverageAiCredits: false,
    fetchedAt: 12345,
  });

  // MultiAccountCookieStore: v1 migration + multi-account upsert/update/remove
  const multiRoot = await mkdtemp(join(tmpdir(), "mekugi-multi-cookie-"));
  try {
    const multiPath = join(multiRoot, "cookies.json");
    const legacy = {
      authUser: 0,
      cookies: [
        { name: "SAPISID", value: "s_old", domain: ".google.com", path: "/" },
        { name: "__Secure-1PSID", value: "p_old", domain: ".google.com", path: "/" },
      ],
    };
    await writeFile(multiPath, JSON.stringify(legacy), { mode: 0o600 });
    const multi = new MultiAccountCookieStore(multiPath);
    const migrated = await multi.loadAll();
    assert.equal(migrated.length, 1);
    assert.equal(migrated[0]?.id, "legacy");

    await multi.upsertAccounts({
      id: "a@example.com",
      email: "a@example.com",
      state: migrated[0]!.state,
      updatedAt: 1,
    });
    await multi.upsertAccounts({
      id: "b@example.com",
      email: "b@example.com",
      state: {
        authUser: 0,
        cookies: [
          { name: "SAPISID", value: "s_b", domain: ".google.com", path: "/" },
          { name: "__Secure-1PSID", value: "p_b", domain: ".google.com", path: "/" },
        ],
      },
      updatedAt: 2,
    });
    const both = await new MultiAccountCookieStore(multiPath).loadAll();
    assert.deepEqual(
      both.map((a) => a.id),
      ["a@example.com", "b@example.com"],
    );
    await multi.upsertAccounts({
      ...both[1]!,
      state: {
        authUser: 0,
        cookies: [
          { name: "SAPISID", value: "s_b_rotated", domain: ".google.com", path: "/" },
          { name: "__Secure-1PSID", value: "p_b", domain: ".google.com", path: "/" },
        ],
      },
    });
    const afterRot = await new MultiAccountCookieStore(multiPath).loadAll();
    assert.equal(
      afterRot.find((a) => a.id === "b@example.com")?.state.cookies[0]?.value,
      "s_b_rotated",
    );
    await multi.removeAccount("a@example.com");
    const afterRm = await new MultiAccountCookieStore(multiPath).loadAll();
    assert.deepEqual(
      afterRm.map((a) => a.id),
      ["b@example.com"],
    );
  } finally {
    await rm(multiRoot, { recursive: true, force: true });
  }

  // 9. Chat mode vs Work mode protobuf encoding (thinking levels Low/Medium/High/Auto)
  {
    const extractInner1 = (setup: Uint8Array) => {
      const top = parseProtoFields(setup);
      const f1 = parseProtoFields(top.get(1)![0] as Uint8Array);
      const f8 = parseProtoFields(f1.get(8)![0] as Uint8Array);
      const f5 = parseProtoFields(f8.get(5)![0] as Uint8Array);
      return parseProtoFields(f5.get(1)![0] as Uint8Array);
    };
    const base = {
      promptText: "hi",
      model: { hash: "h", mode: 3 },
      language: "en",
      requestID: "req-1",
    };
    const workNew = extractInner1(encodeProcessSessionTurn(base).setup);
    assert.equal(workNew.get(50)?.[0], 40);
    assert.equal(workNew.get(81)?.[0], 1);
    assert.equal(workNew.get(84)?.[0], 1);
    assert.equal(workNew.get(97)?.[0], 1);
    assert.equal(workNew.get(18), undefined);

    for (const [level, code] of [
      ["low", 1],
      ["medium", 4],
      ["high", 2],
    ] as const) {
      const chatNew = extractInner1(
        encodeProcessSessionTurn({ ...base, conversationMode: "chat", thinkingLevel: level }).setup,
      );
      assert.equal(chatNew.get(50)?.[0], 0);
      assert.equal(chatNew.get(81)?.[0], code);
      assert.equal(chatNew.get(84), undefined);
      assert.equal(chatNew.get(97)?.[0], 0);
      assert.ok(chatNew.get(18)?.[0] instanceof Uint8Array);
    }

    const chatCont = extractInner1(
      encodeProcessSessionTurn({
        ...base,
        conversationMode: "chat",
        thinkingLevel: "high",
        continuation: { cid: "c_123", token: "tok" },
      }).setup,
    );
    assert.equal(chatCont.get(97)?.[0], 1);

    const chatAuto = extractInner1(
      encodeProcessSessionTurn({
        ...base,
        model: { hash: "h", mode: 6 },
        conversationMode: "chat",
        thinkingLevel: "high",
      }).setup,
    );
    assert.equal(chatAuto.get(50)?.[0], 0);
    assert.equal(chatAuto.get(81), undefined);
    assert.equal(chatAuto.get(84), undefined);
  }

  console.log(
    "PASS: cookie formats, MultiAccountCookieStore, JSPB, SAPISIDHASH, bootstrap, connector discovery, rotation, usage limits, lmdx sanitization, and Chat thinking levels",
  );
} finally {
  server.stop(true);
}
