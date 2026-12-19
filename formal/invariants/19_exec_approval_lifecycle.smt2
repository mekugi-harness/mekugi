; Invariant 19. Search for one bad prefix or settled state (expected unsat).
; Bounded projections of one ordinary exec (turn, call), one pending
; approval, one collection iteration and one queued write. Paths below
; are relative to codex-rs/. PM = core/src/unified_exec/process_manager.rs,
; W = core/src/unified_exec/async_watcher.rs. Each emitter runs at most
; once per invocation. Assume no panics. Progress and transport liveness
; are outside these safety checks.

(define-fun count-if ((b Bool)) Int (ite b 1 0))

; One cancellation cut. Stages after a branch returns have no effect.
; A malformed reply and a client error both take the implicit denial path.
(declare-datatypes () ((Reply Allow Decline ApprovalError Abort)
    (Cut BeforeClaim DuringRejection BeforeDispatch InFlight AfterSend
         DuringGrace BuildingResult BeforeAccept AfterAccept Uninterrupted)
    (Stop Continue Deadline Individual Bulk Shutdown)))
(declare-const reply Reply)
(declare-const cut Cut)
(declare-const stop Stop)

; app-server/src/bespoke_event_handling.rs (native_rejection) and PM
; open_session_with_approval. Cancel can close a pending app-server item
; without any core command result. Ordinary denial belongs to core.
(declare-const pending-item Bool)
(define-fun denied () Bool (or (= reply Decline) (= reply ApprovalError)))
(define-fun provisional () Bool
  (and pending-item (distinct reply Allow) (not denied)))
(define-fun decided () Bool (distinct cut BeforeClaim))
(define-fun allowed () Bool (and decided (= reply Allow)))
(define-fun rejected () Bool (and decided denied))

; exec-server/src/client.rs (process_start_task, cleanup_process_start)
; and core/src/unified_exec/process.rs (Drop). Project a successful RPC
; onto send, receipt, startup grace and mark_managed. The rejected branch
; instead enters with_launch_failure_events before management. DuringGrace
; models dropping a still-live remote start. DuringRejection interrupts
; inline denial before send or drops an admitted launch failure's waiter.
(declare-const launch-error Bool)
(define-fun dispatched () Bool (and allowed (distinct cut BeforeDispatch)))
(define-fun started () Bool (and dispatched (not launch-error)))
(define-fun sent () Bool (and started (distinct cut InFlight)))
(define-fun receipt () Bool (and sent (distinct cut AfterSend)))
(define-fun managed () Bool (and receipt (distinct cut DuringGrace)))
(define-fun lost () Bool (and started (or (not sent) (not receipt))))
(define-fun abandon () Bool (and receipt (= cut DuringGrace)))
(define-fun recoverable () Bool (and started (not lost) (not abandon)))
; Before receipt, the pending-start guard removes the entry on drop.
; During startup grace, abandon_start takes over.
(define-fun client-entry () Bool (and dispatched receipt (not abandon)))

; PM exec_command_inner, oneshot.rs. Both release the production ID on
; startup failure or cancellation. Cleanup is sampled after workers run.
(define-fun released-id () Bool
  (or (not started) (not receipt) (= cut DuringGrace)))
(define-fun interrupted-start () Bool
  (or (= cut BeforeClaim) (= cut BeforeDispatch) (= cut InFlight)
      (= cut AfterSend) (= cut DuringGrace)))
(define-fun bad-start () Bool
  (or (and (= cut BeforeDispatch) dispatched)
      (and interrupted-start (or managed client-entry recoverable (not released-id)))
      (and (not managed) (or recoverable (not released-id)))
      (and managed (or released-id (not recoverable) (not client-entry)))))

; PM store_process and InitialExecCommandGuard. An early exit can still
; need a watcher for open remote output. Registration can lose to shutdown.
; This handoff slice is for resumable commands. A stored process returning
; without an ID has already exited and is removed by refresh_process_state.
(declare-const background Bool)
(declare-const early-exit Bool)
(declare-const remote Bool)
(declare-const open-at-store Bool)
(declare-const registration-closed Bool)
(declare-const exit-during-collection Bool)
(declare-const open-at-refresh Bool)
(declare-const busy-or-pending Bool)
(assert (=> open-at-refresh open-at-store))
(define-fun stored () Bool
  (and managed (or background (not early-exit) (and remote open-at-store))))
(define-fun refused () Bool (and stored (= stop Shutdown) registration-closed))
(define-fun registered () Bool (and stored (not refused)))
(define-fun finished () Bool (or early-exit exit-during-collection))
; Normal UntilCollected refresh, before a termination request.
(define-fun keep-output () Bool (and remote (or open-at-refresh busy-or-pending)))
(define-fun offer () Bool
  (and registered (or background (not finished) keep-output)))
(define-fun received () Bool (and offer (distinct cut BuildingResult)))
(define-fun accepted () Bool (and received (distinct cut BeforeAccept)))
(define-fun cancel-foreground () Bool (and offer (not accepted)))

; PM terminate_all_processes, W spawn_exit_watcher. Watcher rechecks
; exit under the terminate gate. A later wait interruption leaves the
; accepted job alone. Sample ownership again after successful cleanup.
(declare-const exit-won Bool)
(define-fun exited () Bool (or finished exit-won))
(define-fun remove-all () Bool (or (= stop Bulk) (= stop Shutdown)))
(define-fun graceful () Bool (and registered (= stop Bulk) accepted))
(define-fun terminate () Bool
  (and stored (not exited) (or cancel-foreground (distinct stop Continue))))
(define-fun retained () Bool
  (and registered offer (not remove-all) (not cancel-foreground)))
(define-fun unclaimed () Bool
  (and offer (or (= cut BuildingResult) (= cut BeforeAccept))))
(define-fun bad-handoff () Bool
  (or (and managed (not stored)
           (or background (not early-exit) (and remote open-at-store)))
      (and registered (not offer)
           (or background (not finished) (and remote (or open-at-refresh busy-or-pending))))
      (and stored (distinct stop Continue) (not exited) (not terminate))
      (and unclaimed (or retained accepted (not (or exited terminate))))
      (and offer (not unclaimed) (not accepted))
      (and accepted (= stop Continue) (or terminate (not retained)))
      (and graceful (or (not accepted) (distinct stop Bulk)))
      (and accepted (= stop Bulk) (not graceful))
      (and exited terminate)))

; W start_streaming_output flushes the receiver on observed closure,
; then notifies the terminal writer. Trailing grace can expire with pipes
; still open. No guarantee about later bytes or lagged broadcast messages.
(declare-const stop-completed Bool)
(declare-const exit-signal Bool)
(declare-const stream-closed Bool)
(declare-const grace-expired Bool)
(declare-const queued Bool)
(define-fun terminal () Bool (or exited (and terminate stop-completed)))
(assert (=> exit-signal terminal))
(define-fun stream-end () Bool (or stream-closed (and exit-signal grace-expired)))
(define-fun flushed () Bool (and stream-end stream-closed))
(define-fun drained () Bool stream-end)

; process.rs terminate_gracefully, successful stop RPC. Times in ms
; relative to this prefix (0). Either notification may already be latched
; when the reply arrives. The async block awaits exit, then closure.
(declare-const ack-at Int)
(declare-const signal-at Int)
(declare-const closure-at Int)
(assert (= exit-signal (<= signal-at 0)))
(assert (= stream-closed (<= closure-at 0)))
(define-fun after-exit () Int (ite (< signal-at ack-at) ack-at signal-at))
(define-fun after-close () Int
  (ite (< closure-at after-exit) after-exit closure-at))
(define-fun bound-at () Int (+ ack-at 5000))
(define-fun grace-done () Bool
  (and graceful (<= (ite (< bound-at after-close) bound-at after-close) 0)))

; Before acknowledgement even two early signals cannot finish the RPC.
; Once acknowledged, the collector has a separate five-second budget.
(define-fun acknowledged () Bool (<= ack-at 0))
(define-fun drain-expired () Bool (>= (- ack-at) 5000))
(define-fun bad-grace () Bool
  (or (and grace-done (not acknowledged))
      (and grace-done (not drain-expired) (or (not exit-signal) (not stream-closed)))
      (and graceful acknowledged (not grace-done)
           (or drain-expired (and exit-signal stream-closed)))))

; Count ItemCompleted(CommandExecution) emissions, never waits or JS
; results. core/src/tools/runtimes/unified_exec{,/launch}.rs register a
; detached writer and set reported_launch_failure. PM rejection is inline
; and can be interrupted before send. core/src/session/handlers.rs drains
; both trackers on shutdown. A watcher starts even if registration failed.
(declare-const launch-writes-open Bool)
(define-fun failed-launch () Bool
  (and dispatched launch-error (distinct cut InFlight)))
(define-fun admitted () Bool (and failed-launch launch-writes-open))
(define-fun reported () Bool failed-launch)
(define-fun fallback () Bool
  (and (or rejected failed-launch) (not reported)
       (distinct cut DuringRejection)))
(define-fun inline-end () Bool (and managed (not stored) drained))
(define-fun watcher-end () Bool (and stored exit-signal drained))

; Independent scheduling of the writers permits observing any prefix.
; At settlement, enabled writers have had time to run, including after
; cancellation. Obligations come from admissions and terminal events.
(declare-const ran-initial Bool)
(declare-const ran-launch Bool)
(declare-const ran-watcher Bool)
(define-fun results () Int
  (+ (count-if (and fallback ran-initial)) (count-if (and admitted ran-launch))
     (count-if (and inline-end ran-initial)) (count-if (and watcher-end ran-watcher))))
(define-fun due () Bool
  (or (and (or (= reply Decline) (= reply ApprovalError))
           (distinct cut BeforeClaim) (distinct cut DuringRejection))
      (and failed-launch launch-writes-open) managed))
(define-fun settled () Bool
  (and ran-initial ran-launch ran-watcher
       (or (not managed)
           (and terminal (or (not stored) exit-signal)
                (or stream-closed (and exit-signal grace-expired))))))
(define-fun bad-result () Bool
  (or (> (+ results (count-if provisional)) 1)
      (and provisional (distinct reply Abort))
      (and settled (distinct results (count-if due)))
      (and managed (> results 0)
           (or (not terminal) (and stored (not exit-signal))
               (and (not stream-closed) (not (and exit-signal grace-expired)))
               (and stream-closed queued (not flushed))))))

; utils/pty/src/{process,pipe,pty}.rs. Local OnceLock installation at
; code-at, followed by notification. Raw output closure can precede or follow
; either. Excludes code-less remote termination and timeout overrides.
(declare-datatypes () ((Status Running (Done (value Int)))))
(declare-const code Int)
(declare-const code-at Int)
(define-fun exit-at () Int (+ code-at 1))
(declare-const sample Int)
(declare-const later Int)
(assert (<= sample later))
(define-fun status ((t Int)) Status (ite (< t code-at) Running (Done code)))
(define-fun has-exited ((t Int)) Bool (distinct (status t) Running))
(define-fun signalled ((t Int)) Bool (>= t exit-at))
(define-fun bad-status () Bool
  (or (and (signalled sample) (not (has-exited sample)))
      (and (has-exited sample)
           (or (distinct (status sample) (Done code))
               (distinct (status later) (status sample))))))

; PM collect_output_until_deadline. Arbitrary (re)subscription at 0,
; sticky close sample, first drain at 1, exit check at 2, final drain
; at 3 on stop. Integers order events within this iteration only.
; At most one representative last chunk. No producer append after EOF.
(declare-const chunk Bool)
(declare-const append-at Int)
(declare-const close-at Int)
(declare-const deadline Bool)
(declare-const notified Bool)
(assert (=> chunk (<= append-at close-at)))
(define-fun subscribed-at () Int 0)
(define-fun closed () Bool (< close-at 0))
(define-fun first () Bool (and chunk (< append-at 1)))
(define-fun exit-seen () Bool (< exit-at 2))
(define-fun early-stop () Bool (and (not first) closed exit-seen))
(define-fun stopping () Bool (or early-stop deadline))
(define-fun waiting () Bool (and (not first) (not stopping)))
(define-fun wake () Bool
  (or (and notified chunk (<= subscribed-at append-at) (< append-at 3))
      (ite exit-seen (< close-at 3) (< exit-at 3))))
(define-fun final-drain () Bool
  (and stopping chunk (not first) (< append-at 3)))
(define-fun bad-drain () Bool
  (or (and early-stop (or (not exit-seen) (>= close-at 0) first))
      (and (not first) exit-seen (< close-at 0) (not early-stop))
      (and waiting (not wake)
           (or (and chunk notified (< append-at 3))
               (and (< exit-at 3) (< close-at 3))))
      (and stopping chunk (< append-at 3)
           (distinct (+ (count-if first) (count-if final-drain)) 1))))

; PM write_stdin_inner, nonempty PTY input with successful review.
; Original terminal resolved at 0, lock acquired at 1, approval returns
; at 2. Sample eligibility at revalidation before in-flight effects.
; Events later than 2 are outside this operation's admission checks.
(declare-const replace-at Int)
(declare-const cancel-call-at Int)
(declare-const cancel-turn-at Int)
(assert (>= replace-at 1))
(define-fun same-process ((step Int)) Bool (< step replace-at))
(define-fun requested () Bool (same-process 1))
(define-fun prepared () Bool (and requested (same-process 2)))
(define-fun valid () Bool
  (and prepared (< 2 cancel-call-at) (< 2 cancel-turn-at)))
(declare-const remote-exited Bool)
(declare-const pending-bytes Bool)
(define-fun write () Bool (and valid (not remote-exited)))
(define-fun consume () Bool (and valid pending-bytes))

; Check the effects against actual events through the approval wait.
(define-fun replaced () Bool (<= replace-at 2))
(define-fun call-cancelled () Bool (<= cancel-call-at 2))
(define-fun turn-cancelled () Bool (<= cancel-turn-at 2))
(define-fun bad-input () Bool
  (or (and (= replace-at 1) requested)
      (ite (or replaced call-cancelled turn-cancelled)
           (or write consume)
           (or (distinct write (not remote-exited)) (distinct consume pending-bytes)))))

; core/src/{state/turn,session/mod,session/handlers,elicitation}.rs.
; One pending entry plus arbitrary other runtime holds. A claim drops
; the entry guard before response delivery. Network and stdin callbacks
; hold their guard for the whole request. Dropping a cancelled prompt
; checks for a live replacement under the same key.
(declare-const other-holds Int)
(assert (>= other-holds 0))
(declare-const callback Bool)
(declare-const matching-turn Bool)
(declare-const cancelled-prompt Bool)
(declare-const replacement Bool)
(assert (=> replacement (and cancelled-prompt (not callback))))
(declare-const delivered Bool)
(define-fun taken () Bool (and (not cancelled-prompt) matching-turn))
(define-fun removed () Bool
  (or taken (and cancelled-prompt (not replacement))))
(define-fun delivery-held () Bool
  (not (or cancelled-prompt (and taken delivered))))
(define-fun runtime-holds () Int
  (- (+ other-holds 1) (count-if (ite callback (not delivery-held) removed))))

; PM collect_one_shot_output runs a separate deadline for an already
; running one-shot. It preserves an observed exit during delayed delivery.
(declare-const limit-reached Bool)
(declare-const prior-exit Bool)
(define-fun timed-out () Bool
  (and (= runtime-holds 0) limit-reached (not prior-exit)))
(define-fun bad-claim () Bool
  (or (and matching-turn (not cancelled-prompt) (not taken))
      (and taken (or (not callback) delivered) (distinct runtime-holds other-holds))
      (and taken (not delivered) (not delivery-held))
      (and cancelled-prompt (or delivery-held
           (distinct runtime-holds (+ other-holds (count-if replacement)))))
      (and (or (and callback delivery-held)
               (and (not matching-turn) (not cancelled-prompt)))
           (distinct runtime-holds (+ 1 other-holds)))
      (and taken (not callback) (= other-holds 0) limit-reached
           (distinct timed-out (not prior-exit)))
      (and timed-out (or prior-exit (> other-holds 0)))))

(assert (or bad-start bad-handoff bad-grace bad-result
            bad-status bad-drain bad-input bad-claim))
(check-sat)
