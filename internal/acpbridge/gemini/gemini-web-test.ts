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
  AUTO_CONTINUE_CONTEXT_TAG,
  AUTO_CONTINUE_MARKER,
  AUTO_CONTINUE_PROMPT,
  cleanGeminiMarkdown,
  isAutoContinueTailPrefix,
  isSyntheticAutoContinuePrompt,
  stripAutoContinueMarker,
  computeSapisidHash,
  encodeJSPB,
  GeminiAuthError,
  GeminiWebClient,
  parseBootstrapHtml,
  parseCustomMcpServers,
  parseManagedSkills,
  parseMentionableTools,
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

// 3. Account bootstrap, cookie rotation, mentions and conversation lists
let lastRotateBody = "";
let savedCookieUpdates = 0;
let mentionAuthExpired = false;
let failGraphqlList = false;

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
    if (url.pathname === "/_/BardChatUi/graphql/schemas/GEMINI_WEB_GRAPHQL/executeQuery") {
      if (failGraphqlList) return new Response("boom", { status: 500 });
      assert(url.searchParams.get("query_signature"));
      const body = {
        data: {
          viewer: {
            rpcs: {
              listConversations: {
                clientConversations: [
                  {
                    conversationId: "c_unpinned_alert",
                    title: "Needs Attention",
                    pinned: false,
                    hidden: false,
                    conversationState: "CLIENT_CONVERSATION_STATE_WAITING_FOR_USER",
                    timestamp: "2026-12-22T04:03:00.000Z",
                    unreadMetadata: { unreadTurnCount: 2 },
                  },
                  {
                    conversationId: "c_pinned_running",
                    title: "Pinned Agent",
                    pinned: true,
                    hidden: false,
                    conversationState: "CLIENT_CONVERSATION_STATE_RUNNING",
                    timestamp: "2026-12-22T04:02:00.000Z",
                    unreadMetadata: { unreadTurnCount: 0 },
                  },
                  {
                    conversationId: "c_hidden_skip",
                    title: "Hidden Thread",
                    pinned: false,
                    hidden: true,
                    conversationState: "CLIENT_CONVERSATION_STATE_COMPLETED",
                    timestamp: "2026-12-22T04:04:00.000Z",
                  },
                  {
                    conversationId: "c_failed",
                    title: "Failed Run",
                    pinned: false,
                    hidden: false,
                    conversationState: "CLIENT_CONVERSATION_STATE_FAILED",
                    timestamp: "2026-12-22T04:01:00.000Z",
                  },
                ],
              },
            },
          },
        },
      };
      return new Response(JSON.stringify(body), {
        headers: { "content-type": "application/json" },
      });
    }
    if (url.pathname === "/_/BardChatUi/data/batchexecute") {
      const rpcId = url.searchParams.get("rpcids");
      if (rpcId === "MaZiqc") {
        const formText = await req.text();
        const isPinnedQuery = decodeURIComponent(formText).includes("[1,null,1]");
        const rows = isPinnedQuery
          ? [["c_fallback_pin", "Fallback Pinned", true, null, null, [1700000100, 0]]]
          : [["c_fallback_recent", "Fallback Recent", null, null, null, [1700000200, 0]]];
        const frame = JSON.stringify([["wrb.fr", "MaZiqc", JSON.stringify([null, null, rows])]]);
        return new Response(")]}'\n\n" + frame + "\n");
      }
      if (rpcId === "cYRIkd") {
        const payload = mentionAuthExpired
          ? []
          : [[[["notebook_tool"], "Gemini Notebook", null, null, "Organize projects"]]];
        const frame = JSON.stringify([["wrb.fr", "cYRIkd", JSON.stringify(payload)]]);
        return new Response(")]}'\n\n" + frame + "\n");
      }
      if (rpcId === "SFvMZb" || rpcId === "cCSu7") {
        const frame = mentionAuthExpired
          ? JSON.stringify([["wrb.fr", rpcId, null, null, null, [7], "generic"]])
          : JSON.stringify([
              [
                "wrb.fr",
                rpcId,
                JSON.stringify(
                  rpcId === "SFvMZb"
                    ? [
                        [
                          [
                            "mcp-1",
                            "https://assets.invalid/mcp",
                            "Mekugi Devbox",
                            "Devbox",
                            null,
                            null,
                            [1],
                          ],
                        ],
                      ]
                    : [[]],
                ),
              ],
            ]);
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
  const tools = parseMentionableTools([
    [
      [["notebook_tool"], "Gemini Notebook", imgOrigin + "/nb.png", null, "Organize projects"],
      [["verify_ai"], "Verify AI", null, imgOrigin + "/v.png", "Check provenance"],
    ],
    [],
  ]);
  assert.equal(tools.length, 2);
  assert.equal(tools[0]?.name, "Gemini Notebook");
  assert.equal(tools[0]?.category, "Connectors");
  assert.equal(tools[0]?.iconUrl, imgOrigin + "/nb.png");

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

  const skills = parseManagedSkills([
    [
      ["sk-1", "Code Review", "Review PRs", null, true],
      ["sk-2", "Disabled Skill", "Off", null, false],
    ],
  ]);
  assert.equal(skills.length, 1);
  assert.equal(skills[0]?.name, "Code Review");
  assert.equal(skills[0]?.category, "Skills");

  const liveMentions = await client.listMentions();
  assert.equal(liveMentions.length, 2);
  assert(liveMentions.some((m) => m.name === "Gemini Notebook"));
  assert(liveMentions.some((m) => m.name === "Mekugi Devbox"));

  // GraphQL conversation listing (pinned first, states, unread, hidden filtered)
  const gqlList = await client.listConversations(50);
  assert.deepEqual(
    gqlList.map((c) => c.cid),
    ["c_pinned_running", "c_unpinned_alert", "c_failed"],
  );
  assert.equal(gqlList[0]?.pinned, true);
  assert.equal(gqlList[0]?.running, true);
  assert.equal(gqlList[0]?.alert, false);
  assert.equal(gqlList[0]?.unread, false);
  assert.equal(gqlList[1]?.pinned, false);
  assert.equal(gqlList[1]?.running, false);
  assert.equal(gqlList[1]?.alert, true);
  assert.equal(gqlList[1]?.unread, true);
  assert.equal(gqlList[2]?.alert, true);

  // Fallback to MaZiqc when GraphQL listing fails
  failGraphqlList = true;
  const fallbackList = await client.listConversations(50);
  assert.deepEqual(
    fallbackList.map((c) => c.cid),
    ["c_fallback_pin", "c_fallback_recent"],
  );
  assert.equal(fallbackList[0]?.pinned, true);
  assert.equal(fallbackList[1]?.pinned, false);
  failGraphqlList = false;

  mentionAuthExpired = true;
  await assert.rejects(() => client.listMentions(), GeminiAuthError);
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
    await diskStore.upsertAccount(account);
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
        diskStore.updateAccountState(account.id, { ...sampleState, authUser: idx }),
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
    await memStore.upsertAccount(account);
    sampleState.cookies[0]!.value = "mutated";
    const memLoaded = await memStore.loadAll();
    assert.equal(memLoaded[0]?.state.cookies[0]?.value, "s1");
    await memStore.clear();
    assert.deepEqual(await memStore.loadAll(), []);
  } finally {
    await rm(tempRoot, { recursive: true, force: true });
  }

  // Auto-continue marker stripping, tail prefix matching, and synthetic prompt detection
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
  const ctxStart = "\n\n<mekugi-session-context>\nStanding instructions already loaded for this session. Do not repeat them in your reply.\n\n";
  const ctxEnd = "\n</mekugi-session-context>";
  assert.equal(
    isSyntheticAutoContinuePrompt(
      `[Use Mekugi Devbox for shell, files, and figures]\n\n${AUTO_CONTINUE_PROMPT}${ctxStart}${AUTO_CONTINUE_CONTEXT_TAG}\nrest${ctxEnd}`,
    ),
    true,
  );
  assert.equal(
    isSyntheticAutoContinuePrompt(`${AUTO_CONTINUE_PROMPT}${ctxStart}regular context${ctxEnd}`),
    false,
  );
  assert.equal(isSyntheticAutoContinuePrompt(AUTO_CONTINUE_PROMPT), false);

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

    await multi.upsertAccount({
      id: "a@example.com",
      email: "a@example.com",
      state: migrated[0]!.state,
      updatedAt: 1,
    });
    await multi.upsertAccount({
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
    await multi.updateAccountState("b@example.com", {
      authUser: 0,
      cookies: [
        { name: "SAPISID", value: "s_b_rotated", domain: ".google.com", path: "/" },
        { name: "__Secure-1PSID", value: "p_b", domain: ".google.com", path: "/" },
      ],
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

  console.log(
    "PASS: cookie formats, MultiAccountCookieStore, JSPB, SAPISIDHASH, bootstrap, conversation lists, rotation, usage limits, and lmdx sanitization",
  );
} finally {
  server.stop(true);
}
