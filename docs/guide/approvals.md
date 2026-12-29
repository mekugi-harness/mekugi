# Approvals and guards

OS-level sandboxing has been removed from Mekugi. Auto-review (guardian),
human approvals, and the shell guard for remote writes and `sudo` commands
are the active guardrails.

## Approvals

Codex approvals open over an empty composer. Press `Ctrl-B`, then `q` to
open them manually. Use the arrows to choose, Enter to confirm and Esc to
hide without answering. Typing or pasting in Mekugi-mode command approvals
selects denial with an optional reason. Feedback reaches the current turn.
Your draft and attachments return afterward.

In the terminal, command, shell guard, file and permission approvals show
**Deny** in green, **Allow** in amber and **Allow for session** in red
when available. **Allow** covers one request, or the current turn for
permissions. The pointer and bold text mark the selected choice.

The browser offers **Allow for session** on eligible command and file approvals.
It reuses the native session decision, not a saved rule. Prompts for a one-time
human decision, network access, or additional permissions are not remembered
in the browser.

If an MCP tool always writes to a service you or your organization own,
you can identify its fixed destination as internal for auto-review.
Add the setting under the tool's original MCP name in the same
`$CODEX_HOME/config.toml` or user profile as the server:

```toml
[mcp_servers.notes]
command = "notes-bridge"

[mcp_servers.notes.tools.save_note]
internal_destination = true
```

Check the bridge's actual destination first. Do not use this for tools
that can forward data to arbitrary URLs, recipients or workspaces.
Mekugi verifies the active registration against the full declaration
in one user file, not the remote service. Project or session overrides
of that server invalidate the evidence. Both review paths still assess
the payload and side effects. Other tools get no such declaration.

At interactive startup or session replacement, Mekugi asks about untrusted hooks
and hooks whose hash has changed, before accepting work. Review the command,
source and event in the terminal or browser approval dock. **Continue without
trusting**, the initial terminal choice, leaves trust unchanged. **Trust this
hook** saves the reviewed hash and applies the decision to loaded sessions.
A failed save leaves the prompt open for retry or decline. Trust does not enable
disabled hooks. Bypass mode does not prompt. Headless runs and prepared child
runtimes do not grant trust automatically.

The shell guard asks before supported Git, GitHub CLI, Mercurial, SVN, and
Jujutsu remote writes in interactive sessions, including with `--yolo`.
Headless runs do not prompt. Your `PreToolUse` hooks still run first.
In the terminal or browser, approve once, allow the exact command arguments,
executable, and working directory for this attachment, or deny. Denial, a
five-minute timeout (paused while [Away](terminal-ui.md#answering-questions)
is active), or an unreachable approval channel fails that command with status 1.
Subsequent commands follow normal shell control flow. Remembered
approvals are scoped to the thread and expire on detach or disconnect.

In the browser, open **Model settings** and use **Remote write guard**
beside the permission profile. In the terminal, use `/permission`.
Turning it off skips new remote-write prompts for this live thread only.
It does not answer pending prompts or change sudo, GPG, hooks, or the
approval policy. Reconnecting to the same live thread keeps the setting.
A new thread or a reload from disk starts guarded again. The switch is
unavailable when the shell guard is disabled in configuration.

Commands run on the host. With on-request approval, an ordinary command
such as `make build` does not prompt just because a filesystem profile
was selected. Explicit escalation, dangerous commands, and matching
approval rules still go through the approval policy. Strict auto-review
also reviews commands the policy would otherwise allow without a prompt.

The shell guard is an additional interactive check, not an OS sandbox:
commands that construct executable paths at runtime or invoke tools
outside the guarded search path may not be recognized.

Interactive sudo commands ask for approval even with cached credentials or
passwordless sudo. If authentication is needed, a separate secret dialog keeps
the password out of model input and retained history. Mekugi asks at most
once per sudo command. If authentication fails, run the command again
and approve the new attempt. Parallel commands each need their own answer.
Explicitly noninteractive sudo (`-n` or `--non-interactive`) does not prompt
or retry. Sudo returns its own output and exit status.

In the WebUI, **Allow once** approves the command. If prompted, enter
the sudo password or GPG passphrase in the masked field and choose
**Authenticate**. **Cancel** declines authentication. Use HTTPS or loopback
for both the WebUI and the connector. Otherwise, answer in the terminal.
Reloading clears the field without answering.

To disable remote-write approvals, sudo approvals, and GPG passphrase entry,
set `shell_guard = false` under `[features]` in Codex's `config.toml` or pass
`-c features.shell_guard=false` to Codex. Neither setting bypasses Codex's
configured approval policy or auto-review.

GPG signing and decryption, including Git signing, request passphrases through the
same secret editor. GPG keeps ownership of authentication and cached keys; a wrong
answer fails the command without retrying or falling back to an unsigned result.
Skipping denies authentication. Cancellation discards the pending secret draft.
No global GPG configuration is changed. Explicit caller-owned authentication/input
modes stay native; non-passphrase inquiries require caller-owned `--command-fd`.
