<script lang="ts">
  import CircleCheck from "@lucide/svelte/icons/circle-check";
  import TriangleAlert from "@lucide/svelte/icons/triangle-alert";
  import Clock from "@lucide/svelte/icons/clock";
  import Plus from "@lucide/svelte/icons/plus";
  import AgyMark from "./AgyMark.svelte";
  import Alert from "./ui/Alert.svelte";
  import Button from "./ui/Button.svelte";
  import { hub } from "./hub.svelte";
  import { acp, selectBestGeminiAccount, type AcpGeminiAccountInfo } from "./acp.svelte";
  import type { AcpAgentInfo } from "./acp-transport";
  import { input } from "./ui/styles";

  interface AgentRow {
    key: string;
    machineId: string;
    machineLabel: string;
    agent: AcpAgentInfo;
  }

  const rows = $derived.by(() => {
    const out: AgentRow[] = [];
    for (const machine of hub.machines) {
      const state = acp.forMachine(machine.id);
      if (!state || state.connection !== "open") continue;
      for (const agent of state.agents) {
        if (agent.kind === "gemini") {
          out.push({
            key: `${machine.id}:${agent.id}`,
            machineId: machine.id,
            machineLabel: machine.label,
            agent,
          });
        }
      }
    }
    return out;
  });

  let drafts = $state<Record<string, string>>({});
  let expanded = $state<Record<string, boolean>>({});
  let busy = $state<Record<string, boolean>>({});
  let errors = $state<Record<string, string | undefined>>({});
  let notices = $state<Record<string, string | undefined>>({});
  const probed = new Set<string>();

  $effect(() => {
    for (const row of rows) {
      if (row.agent.ready && !probed.has(row.key)) {
        probed.add(row.key);
        void acp.forMachine(row.machineId)?.refreshAgentAuthStatus(row.agent.id);
      }
    }
  });

  async function importCookies(event: SubmitEvent, row: AgentRow) {
    event.preventDefault();
    const state = acp.forMachine(row.machineId);
    const raw = (drafts[row.key] ?? "").trim();
    if (!state || !raw) {
      errors[row.key] = "Paste Google session cookies first.";
      return;
    }
    busy[row.key] = true;
    errors[row.key] = undefined;
    notices[row.key] = undefined;
    try {
      const res = await state.authenticateAgent(row.agent.id, {
        cookies: raw,
        discoverAllAccounts: true,
      });
      drafts[row.key] = "";
      expanded[row.key] = false;
      const connectedEmails = Array.isArray(res.connectedEmails)
        ? res.connectedEmails.filter((e): e is string => typeof e === "string" && e.length > 0)
        : [];
      const email = typeof res.email === "string" && res.email ? res.email : undefined;
      const mcp =
        res.devboxMcp && typeof res.devboxMcp === "object"
          ? (res.devboxMcp as { name?: string })
          : undefined;
      if (connectedEmails.length > 1) {
        notices[row.key] =
          `Connected ${connectedEmails.length} accounts (${connectedEmails.join(", ")}).`;
      } else if (email) {
        notices[row.key] = `Connected as ${email}${mcp?.name ? ` with ${mcp.name}` : ""}.`;
      } else {
        notices[row.key] = "Gemini cookies imported and verified.";
      }
    } catch (err) {
      errors[row.key] = err instanceof Error ? err.message : "Could not import cookies.";
    } finally {
      busy[row.key] = false;
    }
  }

  async function clearCookies(row: AgentRow, account?: AcpGeminiAccountInfo) {
    const state = acp.forMachine(row.machineId);
    if (!state) return;
    busy[row.key] = true;
    errors[row.key] = undefined;
    notices[row.key] = undefined;
    try {
      await state.clearAgentAuth(row.agent.id, account?.id);
      if (!account) {
        probed.delete(row.key);
        notices[row.key] = "All saved Gemini accounts signed out.";
      } else {
        notices[row.key] = `Removed ${account.email || account.id}.`;
      }
    } catch (err) {
      errors[row.key] = err instanceof Error ? err.message : "Could not remove account.";
    } finally {
      busy[row.key] = false;
    }
  }
</script>

<div class="grid grid-cols-1 gap-4">
  <div>
    <h3 class="text-[0.9375rem] leading-[1.5] font-[530]">External agents</h3>
    <p class="mt-0.5 text-small text-muted">
      Connect one or more Gemini accounts with Mekugi Devbox MCP enabled. New threads default to the
      account with the most combined 5-hour and weekly usage remaining.
    </p>
  </div>

  {#if !rows.length}
    <div class="rounded-card border border-rule bg-(--mk-well) p-4 text-small text-muted">
      No connected machines currently expose a Gemini agent. Connect a machine in
      <strong class="font-medium text-ink">Machines</strong> first.
    </div>
  {:else}
    <ul class="grid grid-cols-1 gap-3">
      {#each rows as row (row.key)}
        {@const state = acp.forMachine(row.machineId)}
        {@const details = state?.agentAuthDetails.get(row.agent.id)}
        {@const accounts =
          details?.accounts ??
          (details?.email
            ? [
                {
                  id: details.email,
                  email: details.email,
                  connected: true,
                  devboxMcp: details.devboxMcp,
                  usage: null,
                },
              ]
            : [])}
        {@const bestAccount = selectBestGeminiAccount(accounts)}
        {@const isBusy = Boolean(busy[row.key])}
        {@const showForm = !row.agent.ready || Boolean(expanded[row.key])}
        <li class="grid grid-cols-1 gap-3 rounded-card border border-rule bg-(--mk-well) p-3.5">
          <div class="flex flex-wrap items-center justify-between gap-2">
            <div class="flex min-w-0 items-center gap-2">
              <AgyMark kind="gemini" size={16} />
              <div class="min-w-0">
                <div class="truncate font-[530]">{row.agent.label || "Gemini"}</div>
                <div class="truncate text-small text-muted">{row.machineLabel}</div>
              </div>
            </div>
            <span
              class={[
                "flex items-center gap-1 text-[0.79rem]",
                row.agent.ready
                  ? "text-(--mk-positive)"
                  : row.agent.error
                    ? "text-negative"
                    : "text-muted",
              ]}
            >
              {#if row.agent.ready}
                <CircleCheck aria-hidden="true" size={13} strokeWidth={1.65} />
                {accounts.length > 1
                  ? `${accounts.filter((a) => a.connected).length} accounts`
                  : "Connected"}
              {:else if row.agent.error}
                <TriangleAlert aria-hidden="true" size={13} strokeWidth={1.65} />Sign in required
              {:else}
                <Clock aria-hidden="true" size={13} strokeWidth={1.65} />Not connected
              {/if}
            </span>
          </div>

          {#if accounts.length > 0}
            <ul class="grid grid-cols-1 gap-2">
              {#each accounts as acc (acc.id)}
                {@const isDefault = bestAccount?.id === acc.id && accounts.length > 1}
                <li class="grid gap-2 rounded-control border border-rule bg-raised p-2.5">
                  <div class="flex flex-wrap items-center justify-between gap-2">
                    <div class="min-w-0">
                      <div
                        class="flex flex-wrap items-center gap-1.5 text-small font-medium text-ink"
                      >
                        <span class="truncate">{acc.email || acc.id}</span>
                        {#if isDefault}
                          <span
                            class="rounded-full border border-rule px-1.5 py-0.5 text-[0.68rem] font-normal text-muted"
                          >
                            Default
                          </span>
                        {/if}
                      </div>
                      {#if acc.devboxMcp?.name}
                        <div class="text-[0.75rem] text-muted">Connector: {acc.devboxMcp.name}</div>
                      {/if}
                    </div>
                    <Button
                      variant="quiet"
                      size="sm"
                      disabled={isBusy}
                      onclick={() => void clearCookies(row, acc)}
                    >
                      Remove
                    </Button>
                  </div>

                  {#if acc.error}
                    <div class="text-small text-negative">{acc.error}</div>
                  {/if}
                </li>
              {/each}
            </ul>
          {/if}

          {#if !row.agent.ready && row.agent.error && !errors[row.key]}
            <Alert>{row.agent.error}</Alert>
          {/if}
          {#if errors[row.key]}
            <Alert>{errors[row.key]}</Alert>
          {/if}
          {#if notices[row.key]}
            <p role="status" class="text-small text-(--mk-positive)">{notices[row.key]}</p>
          {/if}

          {#if row.agent.ready}
            <div class="flex flex-wrap items-center gap-2">
              <Button
                variant="quiet"
                size="sm"
                disabled={isBusy}
                onclick={() => (expanded[row.key] = !expanded[row.key])}
              >
                <Plus aria-hidden="true" size={13} strokeWidth={1.7} />
                {expanded[row.key] ? "Cancel" : "Add / replace account"}
              </Button>
              <Button
                variant="quiet"
                size="sm"
                disabled={isBusy}
                onclick={() => void clearCookies(row)}
              >
                Sign out all
              </Button>
            </div>
          {/if}

          {#if showForm}
            <form class="grid gap-2.5" onsubmit={(e) => void importCookies(e, row)}>
              <label class="grid gap-1.5">
                <span class="text-small font-medium">Google session cookies</span>
                <span class="text-small text-muted">
                  Use the Mekugi Gemini Sync Chrome extension for one-click multi-account sync, or
                  paste a Cookie-Editor JSON array, Copy as cURL, or Cookie: header from
                  gemini.google.com. All signed-in accounts with Mekugi Devbox MCP are discovered
                  automatically.
                </span>
                <textarea
                  rows="4"
                  class="{input} min-h-[5.5rem] resize-y font-mono text-small"
                  placeholder="__Secure-1PSID=...; __Secure-1PSIDTS=...; SAPISID=..."
                  bind:value={drafts[row.key]}
                  disabled={isBusy}></textarea>
              </label>
              <div class="flex items-center justify-end gap-2">
                <Button
                  type="submit"
                  variant="primary"
                  size="sm"
                  disabled={isBusy || !(drafts[row.key] ?? "").trim()}
                >
                  {isBusy ? "Verifying…" : "Import cookies"}
                </Button>
              </div>
            </form>
          {/if}
        </li>
      {/each}
    </ul>
  {/if}
</div>
