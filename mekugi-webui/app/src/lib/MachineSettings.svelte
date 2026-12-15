<script lang="ts">
  import Alert from "./ui/Alert.svelte";
  import { tick, untrack } from "svelte";
  import { hub, type Machine } from "./hub.svelte";
  import MachineForm from "./MachineForm.svelte";
  import Notice from "./ui/Notice.svelte";
  import Button from "./ui/Button.svelte";
  import Monitor from "@lucide/svelte/icons/monitor";
  import CircleCheck from "@lucide/svelte/icons/circle-check";
  import TriangleAlert from "@lucide/svelte/icons/triangle-alert";
  import Clock from "@lucide/svelte/icons/clock";
  import Field from "./ui/Field.svelte";
  import { input } from "./ui/styles";

  // Every machine this page is connected to: add one, replace a refused
  // token, or remove one. Removing leaves the machine's threads running.
  let { focus, onclose }: { focus?: Machine; onclose: () => void } = $props();
  type Editing = { kind: "add" } | { kind: "replace" | "remove"; id: string } | undefined;
  // Opening for a machine starts on its token; an empty page starts on adding one.
  let editing = $state<Editing>(
    untrack(() =>
      focus ? { kind: "replace", id: focus.id } : hub.machines.length ? undefined : { kind: "add" },
    ),
  );
  let panel: HTMLDivElement;
  let token = $state("");
  let error = $state<string>();
  function edit(next: Editing) {
    const previous = editing;
    editing = next;
    token = "";
    error = undefined;
    void tick().then(() => {
      const target =
        next?.kind === "add"
          ? panel.querySelector("input")
          : next
            ? panel.querySelector<HTMLElement>("[data-first]")
            : previous && previous.kind !== "add"
              ? panel.querySelector<HTMLElement>(
                  `[data-action="${previous.kind}"][data-machine="${CSS.escape(previous.id)}"]`,
                )
              : undefined;
      (target ?? panel.querySelector<HTMLElement>("[data-add]"))?.focus();
    });
  }
  function reconnect(event: SubmitEvent, machine: Machine) {
    event.preventDefault();
    error = hub.authorize(machine.id, token);
    if (!error) edit(undefined);
  }
  // What sits under a machine's row, in line with its name.
  const inset = "ml-[1.35rem] max-[22rem]:ml-0";
  const well = `${inset} grid min-w-0 gap-2 rounded-card bg-(--mk-well) p-3`;
</script>

<div bind:this={panel}>
  {#if hub.storageError}<Notice role="alert" class="mb-3">{hub.storageError}</Notice>{/if}
  {#if hub.machines.length}
    <h3 class="mb-1 text-[0.9375rem] leading-[1.5] font-[530]">Saved machines</h3>
    <ul class="mb-5 grid grid-cols-1">
      {#each hub.machines as machine (machine.id)}
        {@const state = machine.state}
        {@const Status =
          state.tone === "open" ? CircleCheck : state.tone === "alert" ? TriangleAlert : Clock}
        <li class="grid grid-cols-1 gap-1.5 border-t border-rule px-1 py-2.5">
          <div class="flex flex-wrap items-center gap-1.5">
            <Monitor aria-hidden="true" size={15} strokeWidth={1.65} class="text-muted" />
            <strong class="min-w-0 flex-1 basis-24 font-[530] wrap-anywhere">{machine.label}</strong
            >
            <span
              class={[
                "flex items-center gap-1 text-[0.79rem]",
                state.tone === "alert"
                  ? "text-negative"
                  : state.tone === "open"
                    ? "text-(--mk-positive)"
                    : "text-muted",
              ]}><Status aria-hidden="true" size={13} strokeWidth={1.65} />{state.text}</span
            >
          </div>
          <span class="{inset} font-mono text-small wrap-anywhere text-muted"
            >{machine.endpoint}</span
          >
          {#if machine.error && state.tone !== "open"}<p class="{inset} text-small text-negative">
              {machine.error}
            </p>{/if}
          {#if editing?.kind === "replace" && editing.id === machine.id}
            <form class={well} onsubmit={(event) => reconnect(event, machine)}>
              <Field label="Access token"
                ><input
                  class="{input} font-mono"
                  placeholder="Paste access token"
                  data-first
                  required
                  type="password"
                  bind:value={token}
                  autocomplete="off"
                  spellcheck="false"
                /></Field
              >
              {#if error}<Alert>{error}</Alert>{/if}
              <div class="flex flex-wrap justify-end gap-2">
                <Button variant="quiet" onclick={() => edit(undefined)}>Cancel</Button>
                <Button type="submit" variant="primary">Reconnect</Button>
              </div>
            </form>
          {:else if editing?.kind === "remove" && editing.id === machine.id}
            <div class={well} role="group" aria-label="Remove {machine.label}">
              <p>
                Remove {machine.label} and its saved token from this browser? Its threads keep running
                on the machine, and you can add it again with its token.
              </p>
              <div class="flex flex-wrap justify-end gap-2">
                <Button variant="quiet" data-first onclick={() => edit(undefined)}>Keep</Button>
                <Button
                  variant="danger"
                  onclick={() => {
                    hub.remove(machine.id);
                    edit(undefined);
                  }}>Remove</Button
                >
              </div>
            </div>
          {:else}
            <div class="{inset} flex flex-wrap gap-2">
              <Button
                variant="quiet"
                data-action="replace"
                data-machine={machine.id}
                aria-label="Replace token for {machine.label}"
                onclick={() => edit({ kind: "replace", id: machine.id })}>Replace token</Button
              >
              <Button
                variant="quiet-danger"
                data-action="remove"
                data-machine={machine.id}
                aria-label="Remove {machine.label}"
                onclick={() => edit({ kind: "remove", id: machine.id })}>Remove</Button
              >
            </div>
          {/if}
        </li>
      {/each}
    </ul>
  {/if}
  {#if editing?.kind === "add"}
    <section class="pt-1" aria-label="Add machine">
      {#if hub.machines.length}<h3 class="mb-3 font-semibold">Add machine</h3>{/if}
      <MachineForm
        onadded={onclose}
        oncancel={hub.machines.length ? () => edit(undefined) : undefined}
      />
    </section>
  {:else}
    <Button variant="quiet" data-add icon="plus" onclick={() => edit({ kind: "add" })}
      >Add machine</Button
    >
  {/if}
</div>
