<script lang="ts">
  import { shortcuts } from "./lib/shortcuts.svelte";
  import KeyboardFocus from "./lib/ui/KeyboardFocus.svelte";
  import { tick } from "svelte";
  import { acp } from "./lib/acp.svelte";
  import type { InitialInput } from "./lib/attachments";
  import { hub, type Machine } from "./lib/hub.svelte";
  import MachineForm from "./lib/MachineForm.svelte";
  import MachineList from "./lib/MachineList.svelte";
  import MachineTarget from "./lib/MachineTarget.svelte";
  import Workbench from "./lib/Workbench.svelte";
  import Mark from "./lib/Mark.svelte";
  import { provideSettings, type SettingsPage } from "./lib/settings-context";
  import NewThread from "./lib/NewThread.svelte";
  import Notifications from "./lib/Notifications.svelte";
  import { undo } from "./lib/undo.svelte";
  import {
    acpAttention,
    BrowserNotifications,
    nativeAttention,
  } from "./lib/notifications.svelte.ts";
  import Sidebar from "./lib/Sidebar.svelte";
  import ThreadView from "./lib/ThreadView.svelte";
  import Button from "./lib/ui/Button.svelte";
  import Notice from "./lib/ui/Notice.svelte";
  import PaneResizer from "./lib/ui/PaneResizer.svelte";
  import {
    SIDEBAR_DEFAULT,
    SIDEBAR_MIN,
    clampSidebarWidth,
    maxSidebarWidth,
    paneLayout,
  } from "./lib/pane-layout.svelte";
  import * as Tooltip from "./lib/ui/tooltip";
  import { compose, composeAcp, select, selectDefaultMachine, view } from "./lib/view.svelte";
  import type QuickSwitcherComponent from "./lib/QuickSwitcher.svelte";
  import type SettingsComponent from "./lib/Settings.svelte";

  let SettingsModal = $state.raw<typeof SettingsComponent>();
  let QuickSwitcherModal = $state.raw<typeof QuickSwitcherComponent>();

  // The sidebar sits beside the main area where it fits and is a drawer over
  // it otherwise.
  const media = matchMedia("(min-width: 900px)");
  let wide = $state(media.matches);
  let sidebar = $state(media.matches);
  let viewportWidth = $state(typeof window !== "undefined" ? window.innerWidth : 0);
  const sidebarMax = $derived(maxSidebarWidth(viewportWidth));
  const sidebarWidth = $derived(
    paneLayout.sidebarWidth != null
      ? clampSidebarWidth(paneLayout.sidebarWidth, viewportWidth)
      : SIDEBAR_DEFAULT,
  );
  $effect(() => {
    const change = () => (wide = sidebar = media.matches);
    media.addEventListener("change", change);
    return () => media.removeEventListener("change", change);
  });

  // Catch threads created or updated outside this daemon (such as headless runs)
  // when returning to the tab or periodically while visible.
  let hidden = $state(false);
  function syncVisibleThreads() {
    hidden = document.hidden;
    if (!hidden) {
      void hub.syncThreads(5_000);
      void acp.syncSessions();
    }
  }
  $effect(() => {
    acp.syncMachines(hub.machines);
  });
  $effect(() => {
    hidden = document.hidden;
    document.addEventListener("visibilitychange", syncVisibleThreads);
    window.addEventListener("focus", syncVisibleThreads);
    const timer = setInterval(() => {
      if (document.visibilityState === "visible") {
        void hub.syncThreads(15_000);
        void acp.syncSessions();
      }
    }, 15_000);
    return () => {
      document.removeEventListener("visibilitychange", syncVisibleThreads);
      window.removeEventListener("focus", syncVisibleThreads);
      clearInterval(timer);
    };
  });

  const nativeItems = $derived(nativeAttention());
  const acpItems = $derived(acpAttention());
  const items = $derived([...nativeItems, ...acpItems]);
  const browser = new BrowserNotifications();
  $effect(() =>
    browser.sync(items, (href) => {
      hide();
      settings = undefined;
      switcher = false;
      location.hash = href;
    }),
  );

  let settings = $state<{ page?: SettingsPage; focus?: Machine }>();
  let settingsTrigger: HTMLElement | null;
  let switcher = $state(false);
  let switcherTrigger: HTMLElement | null;
  let firstInput = $state.raw<{ machine: string; input: InitialInput }>();

  const machine = $derived(hub.selected);
  $effect(() => {
    if (machine) hub.rememberMachine(machine.id);
  });
  const thread = $derived(view.session);
  $effect(() => {
    if (!wide && hub.loaded && !view.machine && !location.hash && hub.machines.length === 1)
      selectDefaultMachine(hub.machines[0].id);
  });
  let sessionTitle = $state<string>();
  const inThread = $derived(!!(machine && ((view.acpAgent && view.acpSession) || thread)));
  $effect(() => {
    if (!inThread) sessionTitle = undefined;
  });
  const mobileHome = $derived(
    !wide &&
      (machine || hub.allMachines) &&
      !inThread &&
      !view.newThread &&
      !view.newAcp &&
      !view.workbench,
  );
  const pageTitle = $derived(
    sessionTitle ? `${sessionTitle} · Mekugi` : machine ? `${machine.label} · Mekugi` : "Mekugi",
  );
  function manage(trigger: HTMLElement, focus?: Machine) {
    openSettings("Machines", focus, trigger);
  }
  function openSettings(page?: SettingsPage, focus?: Machine, trigger?: HTMLElement) {
    settingsTrigger =
      trigger ??
      (switcher
        ? switcherTrigger
        : document.activeElement instanceof HTMLElement
          ? document.activeElement
          : null);
    hide();
    if (!SettingsModal) {
      void import("./lib/Settings.svelte").then((mod) => {
        SettingsModal = mod.default;
      });
    }
    settings = { page, focus };
  }
  provideSettings(openSettings);
  function restoreFocus(trigger: HTMLElement | null) {
    if (trigger?.isConnected && trigger !== document.body) trigger.focus();
    else
      document
        .querySelector<HTMLElement>(
          '[aria-current="location"], button[aria-label="Show sidebar"], button[aria-label="Settings"]',
        )
        ?.focus();
  }
  function closeSettings() {
    settings = undefined;
    void tick().then(() => restoreFocus(settingsTrigger));
  }
  const hide = () => {
    if (!wide) sidebar = false;
  };
  function openSwitcher(trigger?: HTMLElement) {
    switcherTrigger =
      trigger ?? (document.activeElement instanceof HTMLElement ? document.activeElement : null);
    hide();
    if (!QuickSwitcherModal) {
      void import("./lib/QuickSwitcher.svelte").then((mod) => {
        QuickSwitcherModal = mod.default;
      });
    }
    switcher = true;
  }
  function closeSwitcher() {
    switcher = false;
    void tick().then(() => {
      if (settings || document.activeElement !== document.body) return;
      restoreFocus(switcherTrigger);
    });
  }
  // Below the breakpoint the sidebar is a modal drawer: it takes focus, the
  // sheet behind it is inert, and Escape or the scrim closes it, returning
  // focus to the button that opened it.
  const modal = $derived(sidebar && !wide && !mobileHome);
  let drawer = $state<HTMLElement>();
  $effect(() => {
    if (modal && drawer)
      (
        drawer.querySelector<HTMLElement>("[aria-current=location]") ??
        drawer.querySelector<HTMLElement>("button")
      )?.focus({ preventScroll: true });
  });
  function openSidebar() {
    sidebar = true;
    if (wide)
      void tick().then(() =>
        drawer?.querySelector<HTMLElement>('button[aria-label="Hide sidebar"]')?.focus(),
      );
  }
  function closeSidebar() {
    sidebar = false;
    void tick().then(() =>
      document.querySelector<HTMLElement>('button[aria-label="Show sidebar"]')?.focus(),
    );
  }
  function onkeydown(event: KeyboardEvent) {
    if (modal && !switcher && !settings && event.key === "Escape" && !event.defaultPrevented) {
      event.preventDefault();
      closeSidebar();
      return;
    }
    if (!event.defaultPrevented && !settings) {
      const action = shortcuts.match(event);
      if (action === "Search") {
        event.preventDefault();
        if (switcher) closeSwitcher();
        else openSwitcher();
        return;
      }
      if (action === "Sidebar" && !switcher && !mobileHome) {
        event.preventDefault();
        if (sidebar && (modal || drawer?.contains(document.activeElement))) closeSidebar();
        else sidebar = !sidebar;
      }
    }
  }
</script>

<svelte:window
  bind:innerWidth={viewportWidth}
  {onkeydown}
  onstorage={(event) => browser.onStorage(event)}
/>
<svelte:head><title>{pageTitle}</title></svelte:head>

{#snippet navigation()}
  <Sidebar
    {mobileHome}
    onthreads={() => (view.workbench = !wide)}
    onhide={mobileHome ? undefined : closeSidebar}
    onmachines={manage}
    onswitcher={openSwitcher}
    notifications={browser.enabled}
    onnotifications={() => browser.toggle(!browser.enabled)}
    onnavigate={hide}
  />
{/snippet}

<KeyboardFocus />
<Tooltip.Provider delayDuration={300}>
  <div class="relative flex h-dvh bg-surface" inert={switcher}>
    {#if sidebar && !mobileHome}
      <div
        bind:this={drawer}
        style:width={wide ? `${sidebarWidth}px` : undefined}
        class={wide
          ? "min-h-0 flex-none bg-ground"
          : "fixed inset-y-0 left-0 z-30 w-[min(304px,86vw)] bg-ground"}
      >
        {@render navigation()}
      </div>
      {#if wide}
        <PaneResizer
          label="Resize sidebar"
          side="left"
          value={sidebarWidth}
          min={SIDEBAR_MIN}
          max={sidebarMax}
          onresize={(width) => paneLayout.setSidebarWidth(width)}
          onreset={() => paneLayout.resetSidebarWidth()}
        />
      {:else}
        <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions (the sidebar's own button also hides it) -->
        <div class="fixed inset-0 z-29 bg-scrim backdrop-blur-[2px]" onclick={closeSidebar}></div>
      {/if}
    {/if}

    <!-- Seamless edge-to-edge main canvas beside the sidebar. -->
    <div class="relative flex min-w-0 flex-1 flex-col overflow-hidden bg-surface" inert={modal}>
      {#if hub.storageError && !settings}<Notice role="alert" class="m-3 flex-none"
          >{hub.storageError}</Notice
        >{/if}
      {#if mobileHome}
        {@render navigation()}
      {:else if machine && view.acpAgent && view.acpSession}
        {#key `${machine.id}:${view.acpAgent}:${view.acpSession}`}
          <ThreadView
            {machine}
            id={view.acpSession}
            acpAgent={view.acpAgent}
            {sidebar}
            onsidebar={openSidebar}
            ontitle={(value) => (sessionTitle = value)}
            oninitial={() => {}}
          />
        {/key}
      {:else if machine && thread}
        {#key machine.id}
          <ThreadView
            {machine}
            id={thread}
            {sidebar}
            onsidebar={openSidebar}
            ontitle={(value) => (sessionTitle = value)}
            initial={firstInput?.machine === machine.id &&
            firstInput.input.started.thread.id === thread
              ? firstInput.input
              : undefined}
            oninitial={() => (firstInput = undefined)}
          />
        {/key}
      {:else if (machine || hub.allMachines) && !view.newThread && !view.newAcp}
        {#key machine}
          <Workbench {machine} {sidebar} onsidebar={openSidebar} onmachines={manage} />
        {/key}
      {:else}
        <header
          class="flex h-bar flex-none items-center gap-2 border-b border-rule px-4 pt-safe max-sm:px-1"
        >
          {#if !sidebar}<Button
              variant="quiet"
              icon="sidebar"
              label="Show sidebar"
              tooltip
              onclick={openSidebar}
            />{/if}
          {#if machine}
            <MachineTarget {machine} threadTitle="New thread" />
            {#if machine.connection !== "open"}
              <span class="truncate text-small text-muted">{machine.state.text}</span>
            {/if}
            <span class="text-muted max-sm:hidden" aria-hidden="true">/</span>
            <span class="shrink-0 text-[0.94rem] font-[540] max-sm:hidden">New thread</span>
          {/if}
        </header>
        {#if machine}
          {#key machine}
            <NewThread
              {machine}
              onopened={(machine, input) => {
                firstInput = { machine, input };
              }}
            />
          {/key}
        {:else if hub.machines.length}
          <main
            class="mx-auto grid min-h-0 w-full max-w-[31.25rem] gap-5 overflow-y-auto px-5 pt-[10dvh] pb-8"
            aria-labelledby="choose-heading"
          >
            <h1 id="choose-heading" class="text-heading font-semibold tracking-tight">
              Choose a machine
            </h1>
            {#if view.machine}<Notice role="alert"
                >This link’s machine isn’t configured on this server. {view.message
                  ? "Select a machine to continue with your message."
                  : "Select a machine to view its own threads."}</Notice
              >{/if}
            <MachineList
              details
              onselect={(id) => {
                if (view.newAcp && view.acpAgent) {
                  composeAcp(id, view.acpAgent, view.allMachines, view.message);
                } else if (view.newThread || view.message || view.fromThread) {
                  compose(id, view.allMachines, {
                    provider: view.provider,
                    message: view.message,
                    fromThread: view.fromThread,
                    model: view.model,
                    effort: view.effort,
                    profile: view.profile,
                    cwd: view.cwd,
                  });
                } else {
                  select(id);
                }
              }}
              onnavigate={hide}
            />
            <Button
              class="justify-self-start"
              icon="sliders"
              onclick={(event) => manage(event.currentTarget)}>Manage machines</Button
            >
          </main>
        {:else if !hub.loaded}
          <div class="flex flex-1 items-center justify-center text-small text-muted" role="status">
            Loading machines…
          </div>
        {:else}
          <section
            class="grid min-h-0 flex-1 items-start justify-items-center overflow-y-auto px-4 pt-[11dvh] pb-8"
            aria-labelledby="welcome-heading"
          >
            <div class="grid w-[min(100%,440px)] gap-6">
              <header class="grid gap-2.5">
                <div class="mb-1 flex items-center gap-2.5">
                  <Mark size={28} />
                  <span class="text-small font-medium tracking-wide text-muted uppercase"
                    >Mekugi</span
                  >
                </div>
                <h1 id="welcome-heading" class="text-heading font-semibold tracking-[-0.02em]">
                  Connect a machine
                </h1>
                <p class="leading-[22px] text-muted">
                  Threads run on your execution machines. Connect one through its connector to start
                  a thread or follow work already running there.
                </p>
              </header>
              {#if view.machine}<Notice role="alert"
                  >This link’s machine isn’t configured on this server.</Notice
                >{/if}
              <MachineForm />
            </div>
          </section>
        {/if}
      {/if}
    </div>
  </div>
  <svelte:boundary onerror={(error) => console.error("[mekugi-webui] Notifications error:", error)}>
    <Notifications
      {items}
      undos={undo.items}
      paused={hidden || !!settings || switcher || modal}
      undoPaused={hidden}
      error={undo.error ?? browser.error}
      onclear={() => {
        if (undo.error) undo.clearError();
        else browser.error = undefined;
      }}
      onundo={(id) => undo.cancel(id)}
      onundopause={(id) => undo.pause(id)}
      onundoresume={(id) => undo.resume(id)}
    />
    {#snippet failed()}{/snippet}
  </svelte:boundary>
</Tooltip.Provider>

{#if switcher && QuickSwitcherModal}
  <QuickSwitcherModal onclose={closeSwitcher} ontogglesidebar={() => (sidebar = !sidebar)} />
{/if}
{#if settings && SettingsModal}
  <SettingsModal initial={settings.page} focus={settings.focus} onclose={closeSettings} />
{/if}
