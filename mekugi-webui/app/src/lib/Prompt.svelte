<script lang="ts">
  import Alert from "./ui/Alert.svelte";
  import Attachments from "./Attachments.svelte";
  import Code from "./Code.svelte";
  import FigureView from "./FigureView.svelte";
  import AssistantMarkdown from "./AssistantMarkdown.svelte";
  import Markdown from "./Markdown.svelte";
  import { isMarkdownPreview } from "./markdown";
  import { getContext, onDestroy, setContext, tick, untrack } from "svelte";
  import { uiHostActions, type UiHostAction, type UiHostActionHandler } from "./figures/ui/actions";
  import type { Approval, QuestionCall } from "./protocol";
  import { streams } from "./stream.svelte";
  import { semantic, questionDraft, questionAnswers, type QuestionAnswer } from "./semantic.svelte";
  import Tag from "./ui/Tag.svelte";
  import Field from "./ui/Field.svelte";
  import Button from "./ui/Button.svelte";
  import { input, type Variant } from "./ui/styles";

  let {
    item,
    count = 1,
    position = 0,
    questionIndex = 0,
    onquestion,
    total = 0,
    onprevious,
    onnext,
    onanswer,
    unavailable = false,
  }: {
    item: Approval | QuestionCall;
    count?: number;
    position?: number;
    questionIndex?: number;
    onquestion?: (index: number) => void;
    total?: number;
    onprevious?: () => void;
    onnext?: () => void;
    onanswer?: (
      call: QuestionCall,
      answers: QuestionAnswer[],
      signal: AbortSignal,
    ) => Promise<string | undefined>;
    unavailable?: boolean;
  } = $props();

  const call = $derived("questions" in item ? item : undefined);
  const approval = $derived("choices" in item ? item : undefined);
  // Keyed prompts retain their originating control view's input and outcomes.
  const promptState = untrack(() => semantic.prompt(item.id));
  const parentHostAction = getContext<UiHostActionHandler | undefined>(uiHostActions);
  setContext(uiHostActions, (action: UiHostAction) => {
    if (action.kind !== "submit_choice") {
      parentHostAction?.(action);
      return;
    }
    if (!call || disabled) return;
    const targetQ =
      (action.questionId
        ? call.questions.find((q) => q.id === action.questionId)
        : call.questions[questionIndex]) ?? call.questions[0];
    if (!targetQ) return;
    const draft = promptState.drafts[targetQ.id] ?? questionDraft(targetQ);
    promptState.drafts[targetQ.id] = draft;
    const optionIndex = targetQ.options?.findIndex(
      (opt) => opt.label === action.value || opt.description === action.value,
    );
    if (optionIndex !== undefined && optionIndex >= 0) {
      draft.choice = optionIndex;
    } else {
      draft.choice = targetQ.options?.length ?? 0;
      draft.text = action.value;
    }
    void submitAnswers(targetQ.id);
  });
  $effect.pre(() => {
    const questions = call?.questions ?? [];
    untrack(() => {
      for (const q of questions) promptState.drafts[q.id] ??= questionDraft(q);
    });
  });
  let card: HTMLElement;
  let tray = $state<ReturnType<typeof Attachments>>();
  let imageRead: AbortController | undefined;
  let submittedWithFocus = false;
  let hovered = $state<Record<string, number | undefined>>({});
  let focused = $state<Record<string, number | undefined>>({});
  // A preview can resize this bottom-anchored picker under a stationary pointer.
  // Only actual pointer movement should switch the preview.
  function previewOption(event: PointerEvent, question: string, index: number) {
    if (event.pointerType !== "touch") hovered[question] = index;
  }
  function pasteAnswerImages(event: ClipboardEvent) {
    if (!tray) return;
    const files = Array.from(event.clipboardData?.files ?? []).filter(
      (file) => !file.type || file.type.startsWith("image/"),
    );
    if (!files.length) return;
    if (!event.clipboardData?.types.includes("text/plain")) event.preventDefault();
    tray.add(files);
  }
  const activeDraft = $derived(
    call?.questions[questionIndex]
      ? promptState.drafts[call.questions[questionIndex].id]
      : undefined,
  );
  const disabled = $derived(
    unavailable ||
      !!call?.secretBlocked ||
      promptState.sending ||
      (!!call?.blocking && promptState.accepted),
  );

  onDestroy(() => {
    imageRead?.abort();
    const active = document.activeElement;
    if (!card?.contains(active) && !(submittedWithFocus && active === document.body)) return;
    tick().then(() =>
      document
        .querySelector<HTMLElement>(
          "[data-prompt] input:not(:disabled), [data-prompt] button:not(:disabled), #composer-text",
        )
        ?.focus({ preventScroll: true }),
    );
  });

  async function submitAnswers(id?: string) {
    if (!call || disabled) return;
    const target = call;
    const pending = promptState;
    let answers;
    try {
      answers = questionAnswers(target, pending.drafts, id);
    } catch (failure) {
      pending.error = failure instanceof Error ? failure.message : "Could not prepare answers.";
      if (failure instanceof Error)
        onquestion?.(target.questions.findIndex((q) => q.id === failure.cause));
      tick().then(() => card.querySelector<HTMLElement>("[role=alert]")?.focus());
      return;
    }
    const drafts = answers.map((answer) => pending.drafts[answer.question]);
    if (drafts.some((draft) => draft.sending || draft.accepted)) return;
    submittedWithFocus = card.contains(document.activeElement);
    pending.sending = true;
    for (const draft of drafts) {
      draft.sending = true;
      draft.accepted = false;
    }
    pending.error = undefined;
    pending.accepted = false;
    const controller = new AbortController();
    imageRead = controller;
    try {
      const error = await (onanswer
        ? onanswer(target, answers, controller.signal)
        : semantic.answerQuestions(target, answers, controller.signal));
      pending.error = error;
      if (target.blocking) pending.accepted = !error;
      for (const draft of drafts) draft.accepted = !error;
    } catch (failure) {
      if (!controller.signal.aborted) {
        pending.error = failure instanceof Error ? failure.message : "Could not send answers.";
        tick().then(() => card.querySelector<HTMLElement>("[role=alert]")?.focus());
      }
    } finally {
      if (imageRead === controller) imageRead = undefined;
      pending.sending = false;
      for (const draft of drafts) draft.sending = false;
    }
  }

  // Keep the value in this keyed input only, never in a retained prompt draft.
  let secretInput = $state<HTMLInputElement>();
  function authenticate(provide: boolean) {
    if (approval?.method !== "shellGuard/requestSecret" || disabled) return;
    submittedWithFocus = card.contains(document.activeElement);
    const secret = provide ? secretInput?.value : null;
    if (secret === undefined) return;
    promptState.error = semantic.answerSecret(approval, secret);
    if (secretInput) secretInput.value = "";
  }

  async function decide(choice: number) {
    if (!approval || disabled) return;
    submittedWithFocus = card.contains(document.activeElement);
    const pending = promptState;
    pending.sending = true;
    pending.error = await semantic.decideApproval(
      approval,
      choice,
      choice === pending.deny ? pending.reason : "",
    );
    pending.accepted = !pending.error;
    pending.sending = false;
    if (pending.error) {
      await tick();
      card?.querySelector<HTMLElement>("[role=alert]")?.focus();
    }
  }

  const text = "my-2 whitespace-pre-wrap";
  const note = "my-2 text-small text-muted";
  const option =
    "flex min-h-11 cursor-pointer items-start gap-2.5 rounded-control px-2 py-2 hover:bg-active has-checked:bg-active has-focus-visible:bg-active has-focus-visible:text-accent-ink";
  const radio = "mt-1 size-4 flex-none accent-accent";
  const written = "my-2 mb-3 grid gap-2";
  const answerBox = `${input} resize-y`;
  const approvalVariants = {
    accept: "warning",
    acceptForSession: "danger",
    decline: "safe",
  } satisfies Record<Approval["choices"][number]["decision"], Variant>;
</script>

<article
  class="min-w-0 border-t border-rule pt-3 text-body wrap-anywhere"
  data-prompt
  bind:this={card}
>
  {#if item.agent}<p class="mb-2 text-small text-muted">{streams.current.label(item.agent)}</p>{/if}
  {#if approval}
    <div class="flex items-baseline gap-3">
      <h2 class="font-semibold">{approval.title}</h2>
      {#if count > 1}<span class="ml-auto whitespace-nowrap text-muted">1 of {count}</span>{/if}
    </div>
    {#if approval.subject}
      <pre
        class="shell-syntax my-3 max-h-[24dvh] overflow-auto overscroll-contain rounded-control bg-surface p-2.5 text-code whitespace-pre-wrap wrap-anywhere"><code
          >{#if approval.method === "item/fileChange/requestApproval"}{approval.subject}{:else}<Code
            code={approval.subject}
            lang={approval.method === "mcpServer/elicitation/request" ? "json" : "bash"}
          />{/if}</code
        ></pre>
    {/if}
    {#each approval.details as detail}<p class={text}>{detail}</p>{/each}
    {#if approval.method === "shellGuard/requestSecret"}
      <form
        method="post"
        onsubmit={(event) => {
          event.preventDefault();
          authenticate(true);
        }}
      >
        {#if approval.canProvide}
          {#if !unavailable}
            <Field
              label={approval.request.params.kind === "sudoPassword" ? "Password" : "Passphrase"}
            >
              <input
                class={input}
                type="password"
                autocomplete="off"
                bind:this={secretInput}
                required
                {disabled}
              />
            </Field>
          {/if}
        {:else}
          <Alert
            >Enter this secret in the terminal. Browser entry requires HTTPS or loopback for both
            the WebUI and connector.</Alert
          >
        {/if}
        <div class="mt-3 flex flex-wrap gap-2">
          {#if approval.canProvide}
            <Button type="submit" variant="warning" size="lg" {disabled}>Authenticate</Button>
          {/if}
          <Button size="lg" onclick={() => authenticate(false)} {disabled}>Cancel</Button>
        </div>
      </form>
    {:else if promptState.deny !== undefined}
      <form
        onsubmit={(event) => {
          event.preventDefault();
          if (promptState.deny !== undefined) decide(promptState.deny);
        }}
      >
        <label class={written}>
          Reason for denial (optional)
          <textarea
            class={answerBox}
            name="denial-reason"
            autocomplete="off"
            bind:value={promptState.reason}
            rows="2"
            {disabled}></textarea>
        </label>
        <div class="mt-3 flex flex-wrap gap-2">
          <Button type="submit" variant="safe" size="lg" {disabled}>Deny</Button>
          <Button size="lg" onclick={() => (promptState.deny = undefined)} {disabled}>
            Cancel
          </Button>
        </div>
      </form>
    {:else}
      <div class="mt-3 flex flex-wrap gap-2">
        {#each approval.choices as choice}
          <Button
            variant={approvalVariants[choice.decision]}
            size="lg"
            {disabled}
            onclick={() => {
              promptState.error = undefined;
              if (choice.deny) promptState.deny = choice.id;
              else decide(choice.id);
            }}
          >
            {choice.label}
          </Button>
        {/each}
      </div>
    {/if}
  {:else if call}
    {#if call.secretBlocked}
      <Alert>Secret prompts can only be answered locally on the execution machine.</Alert>
    {/if}
    {#snippet submitButton(inactive: boolean, label: string)}
      <div class="sticky bottom-0 flex w-full justify-end bg-ground pt-2">
        <Button type="submit" variant="primary" size="lg" disabled={inactive}>{label}</Button>
      </div>
    {/snippet}
    <form
      class="grid justify-items-end [&>fieldset]:w-full"
      onsubmit={(event) => {
        event.preventDefault();
        submitAnswers(call?.questions[questionIndex]?.id);
      }}
    >
      {#if (total || call.questions.length) > 1}
        <div class="mb-2 flex items-center justify-end gap-1">
          <Button
            variant="quiet"
            aria-label="Previous question"
            disabled={disabled || position === 0}
            onclick={onprevious}
          >
            Previous
          </Button>
          <span class="text-small text-muted" aria-live="polite">
            {position + 1} of {total || call.questions.length}
          </span>
          <Button
            variant="quiet"
            aria-label="Next question"
            disabled={disabled || position + 1 >= (total || call.questions.length)}
            onclick={onnext}
          >
            Next
          </Button>
        </div>
      {/if}
      {#each call.questions.slice(questionIndex, questionIndex + 1) as question (question.id)}
        {#if question.isSecret}
          <p class={text}>Answer this secret prompt in the terminal.</p>
        {:else if promptState.drafts[question.id]}
          {@const draft = promptState.drafts[question.id]}
          {@const questionDisabled = disabled || draft.sending || draft.accepted}
          {@const previewIndex = hovered[question.id] ?? focused[question.id] ?? draft.choice}
          {@const preview =
            typeof previewIndex === "number"
              ? question.options?.[previewIndex]?.preview
              : undefined}
          <fieldset class="min-w-0" disabled={questionDisabled}>
            <legend class="font-semibold">
              <Markdown text={question.header || "Question"} inline />
            </legend>
            {#if question.text || (question.question && question.question.trim() !== question.header?.trim())}
              <div class="my-2">
                {#if question.text}
                  <AssistantMarkdown text={question.text} breaks />
                {:else}
                  <Markdown text={question.question} breaks />
                {/if}
              </div>
            {/if}
            <div
              class="question-layout"
              role="group"
              onpointerleave={() => (hovered[question.id] = undefined)}
            >
              <div>
                {#each question.options ?? [] as option_, index}
                  <label
                    class={option}
                    onpointermove={(event) => previewOption(event, question.id, index)}
                  >
                    <input
                      class={radio}
                      type="radio"
                      name={question.id}
                      bind:group={promptState.drafts[question.id].choice}
                      value={index}
                      onfocus={() => {
                        focused[question.id] = index;
                        hovered[question.id] = undefined;
                      }}
                      onblur={() => (focused[question.id] = undefined)}
                    />
                    <span>
                      <span class="flex flex-wrap items-center gap-2 font-medium">
                        <Markdown text={option_.label} inline />{#if option_.recommended}
                          <Tag>Recommended</Tag>
                        {/if}
                      </span>{#if option_.description}
                        <small class="mt-0.5 block text-body text-muted">
                          <Markdown text={option_.description} inline />
                        </small>
                      {/if}
                    </span>
                  </label>
                {/each}
                <label
                  class={option}
                  onpointermove={(event) =>
                    previewOption(event, question.id, question.options?.length ?? 0)}
                >
                  <input
                    class={radio}
                    type="radio"
                    name={question.id}
                    bind:group={promptState.drafts[question.id].choice}
                    value={question.options?.length ?? 0}
                    onfocus={() => {
                      focused[question.id] = question.options?.length ?? 0;
                      hovered[question.id] = undefined;
                    }}
                    onblur={() => (focused[question.id] = undefined)}
                  />
                  <span>Other</span>
                </label>
              </div>
              {#if preview}
                <section class="question-preview min-w-0" aria-label="Option preview">
                  <h3 class="mb-2 text-small text-muted">Preview</h3>
                  {#if preview.kind === "figure"}
                    <!-- svelte-ignore a11y_no_noninteractive_tabindex (Keyboard scrolling.) -->
                    <div
                      tabindex="0"
                      role="region"
                      aria-label="Preview figure"
                      class="max-h-96 overflow-auto rounded-control bg-surface p-3 wrap-anywhere"
                    >
                      <FigureView raw={preview.figure} preview />
                    </div>
                  {:else if isMarkdownPreview(preview.text)}
                    <!-- svelte-ignore a11y_no_noninteractive_tabindex (Keyboard scrolling.) -->
                    <div
                      tabindex="0"
                      role="region"
                      aria-label="Preview text"
                      class="max-h-64 overflow-auto rounded-control bg-surface p-3 wrap-anywhere"
                    >
                      <Markdown text={preview.text} context={{ localOnly: true }} breaks />
                    </div>
                  {:else}
                    <!-- svelte-ignore a11y_no_noninteractive_tabindex (Keyboard scrolling.) -->
                    <pre
                      tabindex="0"
                      role="region"
                      aria-label="Preview text"
                      class="max-h-64 overflow-auto rounded-control bg-surface p-3 text-code whitespace-pre-wrap wrap-anywhere">{preview.text}</pre>
                  {/if}
                </section>
              {/if}
            </div>
            {#if typeof draft.choice === "number" && draft.choice < (question.options?.length ?? 0)}
              <label class={written}>
                Note (optional)<textarea
                  class={answerBox}
                  name={question.id + "-note"}
                  autocomplete="off"
                  bind:value={draft.note}
                  onpaste={pasteAnswerImages}
                  rows="2"></textarea>
              </label>
            {/if}
            {#if promptState.drafts[question.id].choice === (question.options?.length ?? 0)}
              <label class={written}>
                Your answer
                <textarea
                  class={answerBox}
                  name={question.id + "-answer"}
                  autocomplete="off"
                  bind:value={promptState.drafts[question.id].text}
                  onpaste={pasteAnswerImages}
                  rows="2"></textarea>
              </label>
            {/if}
            {#if typeof draft.choice === "number" && (!call.blocking || draft.choice === (question.options?.length ?? 0))}
              <Attachments
                bind:this={tray}
                bind:items={promptState.drafts[question.id].items}
                questionImages
                disabled={questionDisabled}
              />
            {/if}
            <label class={option}>
              <input
                class={radio}
                type="radio"
                name={question.id}
                bind:group={promptState.drafts[question.id].choice}
                value="skip"
                onfocus={() => {
                  focused[question.id] = question.options?.length ?? 0;
                  hovered[question.id] = undefined;
                }}
                onblur={() => (focused[question.id] = undefined)}
              />
              <span>Skip this question</span>
            </label>
          </fieldset>
          {#if !call.blocking}
            {@render submitButton(questionDisabled, "Submit answer")}
          {/if}
        {/if}
      {/each}
      {#if call.blocking && !call.questions.some((q) => q.isSecret)}
        {@render submitButton(disabled, "Submit answers")}
      {/if}
    </form>
  {/if}
  {#if promptState.error}
    <Alert class="my-2" tabindex={-1}>{promptState.error}</Alert>
  {:else if unavailable}
    <p class={note} role="status">Not connected to the thread.</p>
  {:else if promptState.sending || promptState.accepted || activeDraft?.sending || activeDraft?.accepted}
    <p class={note} role="status">
      {promptState.accepted || activeDraft?.accepted
        ? "Submitted. Waiting for the session…"
        : "Sending…"}
    </p>
  {/if}
</article>

<style>
  article {
    container-type: inline-size;
    container-name: question;
  }
  article :global(:focus-visible) {
    outline: none;
  }
  article :global(:focus-visible:not(input, textarea)) {
    background-color: var(--active);
  }
  .question-layout {
    display: grid;
    gap: 1rem;
  }
  @container question (min-width: 34rem) {
    .question-layout:has(.question-preview) {
      grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
    }
  }
</style>
