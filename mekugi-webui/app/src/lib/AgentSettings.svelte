<script lang="ts">
  import CircleCheck from "@lucide/svelte/icons/circle-check";
  import TriangleAlert from "@lucide/svelte/icons/triangle-alert";
  import Plus from "@lucide/svelte/icons/plus";
  import AgyMark from "./AgyMark.svelte";
  import Alert from "./ui/Alert.svelte";
  import Button from "./ui/Button.svelte";
  import { hub, type Machine } from "./hub.svelte";
  import type { GeminiAccount } from "./protocol";
  import { geminiQuota } from "./usage";
  import { input } from "./ui/styles";

  const rows = $derived(hub.machines.filter((m) => m.connection === "open" && m.gemini));

  let drafts = $state<Record<string, string>>({});
  let expanded = $state<Record<string, boolean>>({});
  let busy = $state<Record<string, boolean>>({});
  let errors = $state<Record<string, string | undefined>>({});
  let notices = $state<Record<string, string | undefined>>({});
  async function importCookies(event: SubmitEvent, row: Machine) {
    event.preventDefault();
    const raw = (drafts[row.id] ?? "").trim();
    if (!raw) {
      errors[row.id] = "Paste Google session cookies first.";
      return;
    }
    busy[row.id] = true;
    errors[row.id] = undefined;
    notices[row.id] = undefined;
    try {
      await row.syncGemini({
        cookies: raw,
        discoverAllAccounts: true,
      });
      drafts[row.id] = "";
      expanded[row.id] = false;
      notices[row.id] = "Gemini cookies imported and verified.";
    } catch (err) {
      errors[row.id] = err instanceof Error ? err.message : "Could not import cookies.";
    } finally {
      busy[row.id] = false;
    }
  }

  async function clearCookies(row: Machine, account?: Pick<GeminiAccount, "id" | "email">) {
    busy[row.id] = true;
    errors[row.id] = undefined;
    notices[row.id] = undefined;
    try {
      await row.syncGemini({ clear: true, accountId: account?.id });
      if (!account) {
        notices[row.id] = "All saved Gemini accounts signed out.";
      } else {
        notices[row.id] = `Removed ${account.email || account.id}.`;
      }
    } catch (err) {
      errors[row.id] = err instanceof Error ? err.message : "Could not remove account.";
    } finally {
      busy[row.id] = false;
    }
  }
</script>

<div class="grid grid-cols-1 gap-4">
  <div>
    <h3 class="text-[0.9375rem] leading-[1.5] font-[530]">External agents</h3>
    <p class="mt-0.5 text-small text-muted">
      Connect one or more Gemini accounts with Mekugi Devbox MCP enabled. New threads default to the
      account with the most 5-hour quota left, using weekly quota to break ties.
    </p>
  </div>

  {#if !rows.length}
    <div class="rounded-card bg-(--mk-well) p-4 text-small text-muted">
      Connect a machine with Gemini Web enabled in <strong class="font-medium text-ink"
        >Machines</strong
      >.
    </div>
  {:else}
    <ul class="grid grid-cols-1 gap-3">
      {#each rows as row (row.id)}
        {@const accounts = row.gemini?.saved ?? []}
        {@const live = row.gemini?.catalog?.gemini}
        {@const isBusy = Boolean(busy[row.id])}
        {@const showForm = !accounts.length || Boolean(expanded[row.id])}
        <li class="grid grid-cols-1 gap-3 rounded-card bg-(--mk-well) p-3.5">
          <div class="flex flex-wrap items-center justify-between gap-2">
            <div class="flex min-w-0 items-center gap-2">
              <AgyMark kind="gemini" size={16} />
              <div class="min-w-0">
                <div class="truncate font-[530]">Gemini</div>
                <div class="truncate text-small text-muted">{row.label}</div>
              </div>
            </div>
            <span
              class={[
                "flex items-center gap-1 text-[0.79rem]",
                live?.selectedId ? "text-(--mk-positive)" : "text-negative",
              ]}
            >
              {#if live?.selectedId}
                <CircleCheck aria-hidden="true" size={13} strokeWidth={1.65} />
                {live.accounts.length > 1 ? `${live.accounts.length} accounts` : "Connected"}
              {:else}
                <TriangleAlert aria-hidden="true" size={13} strokeWidth={1.65} />Sign in required
              {/if}
            </span>
          </div>

          {#if accounts.length > 0}
            <ul class="grid grid-cols-1 gap-2">
              {#each accounts as acc (acc.id)}
                {@const usage = live?.accounts.find((a) => a.id === acc.id)}
                {@const isDefault = live?.selectedId === acc.id && accounts.length > 1}
                <li class="grid gap-2 rounded-control bg-raised p-2.5">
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
                      {#if usage}
                        <div class="text-small text-muted">{geminiQuota(usage)}</div>
                      {:else if live}
                        <div class="text-small text-negative">Sync this account again.</div>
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
                </li>
              {/each}
            </ul>
          {/if}

          {#if row.gemini?.error && !errors[row.id]}
            <Alert>{row.gemini.error}</Alert>
          {/if}
          {#if errors[row.id]}
            <Alert>{errors[row.id]}</Alert>
          {/if}
          {#if notices[row.id]}
            <p role="status" class="text-small text-(--mk-positive)">{notices[row.id]}</p>
          {/if}

          {#if accounts.length}
            <div class="flex flex-wrap items-center gap-2">
              <Button
                variant="quiet"
                size="sm"
                disabled={isBusy}
                onclick={() => (expanded[row.id] = !expanded[row.id])}
              >
                <Plus aria-hidden="true" size={13} strokeWidth={1.7} />
                {expanded[row.id] ? "Cancel" : "Add / replace account"}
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
                  bind:value={drafts[row.id]}
                  disabled={isBusy}></textarea>
              </label>
              <div class="flex items-center justify-end gap-2">
                <Button
                  type="submit"
                  variant="primary"
                  size="sm"
                  disabled={isBusy || !(drafts[row.id] ?? "").trim()}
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
