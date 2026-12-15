use super::*;
use crate::context::ContextualUserFragment;
use crate::context::UserInstructions;
use crate::exec_env::session_tmp_path;
use codex_protocol::ThreadId;
use codex_protocol::user_input::ByteRange;
use pretty_assertions::assert_eq;
use std::path::Path;
use std::path::PathBuf;

struct SessionTmpCleanup(SessionId);

impl Drop for SessionTmpCleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(session_tmp_path(self.0));
    }
}

#[test]
fn spills_only_above_256_bytes_including_multibyte_utf8() -> std::io::Result<()> {
    let codex_home = tempfile::tempdir()?;
    let session_id = SessionId::from(ThreadId::new());
    let _cleanup = SessionTmpCleanup(session_id);

    // Exactly 256 bytes stays inline and does not create $SESSION_TMP/user_messages.
    let exact = "a".repeat(LARGE_MESSAGE_THRESHOLD);
    assert_eq!(
        maybe_spill_user_message(
            session_id,
            codex_home.path(),
            &[ResolvedUserInput::text(exact)],
        ),
        None
    );
    assert!(!session_tmp_path(session_id).exists());

    // 257 bytes spills under $SESSION_TMP/user_messages/msg-<hex> with 0600 permissions.
    let large = "b".repeat(LARGE_MESSAGE_THRESHOLD + 1);
    let spilled = maybe_spill_user_message(
        session_id,
        codex_home.path(),
        &[ResolvedUserInput::text(large.clone())],
    )
    .expect("257-byte user message should spill");
    assert_eq!(
        spilled.parent(),
        Some(
            session_tmp_path(session_id)
                .join(USER_MESSAGES_SUBDIR)
                .as_path()
        )
    );
    let file_name = spilled
        .file_name()
        .and_then(|name| name.to_str())
        .expect("utf8 filename");
    assert!(
        file_name.starts_with("msg-")
            && file_name.len() == "msg-".len() + 8
            && file_name["msg-".len()..]
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit()),
        "unexpected spill file name: {file_name}"
    );
    assert_eq!(std::fs::read_to_string(&spilled)?, large);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&spilled)?.permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            std::fs::metadata(spilled.parent().expect("parent"))?
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
    }

    // 86 CJK characters = 258 UTF-8 bytes > 256 bytes.
    let cjk = "漢".repeat(86);
    assert_eq!(cjk.len(), 258);
    let spilled_cjk = maybe_spill_user_message(
        session_id,
        codex_home.path(),
        &[ResolvedUserInput::text(cjk.clone())],
    )
    .expect("258-byte multi-byte UTF-8 input should spill");
    assert_eq!(std::fs::read_to_string(spilled_cjk)?, cjk);

    Ok(())
}

#[test]
fn folds_selection_appendix_only_when_user_text_exceeds_threshold() -> std::io::Result<()> {
    let codex_home = tempfile::tempdir()?;
    let session_id = SessionId::from(ThreadId::new());
    let _cleanup = SessionTmpCleanup(session_id);

    let selection = format!("{SELECTION_APPENDIX}- diff: {}", "y".repeat(400));
    assert_eq!(
        maybe_spill_user_message(
            session_id,
            codex_home.path(),
            &[
                ResolvedUserInput::text("fix [Selected diff]".to_owned()),
                ResolvedUserInput::text(selection.clone()),
            ],
        ),
        None
    );

    let body = format!(
        "Inspect this change: {}",
        "x".repeat(LARGE_MESSAGE_THRESHOLD)
    );
    let extra_line = "Keep exact spacing.";
    let spilled = maybe_spill_user_message(
        session_id,
        codex_home.path(),
        &[
            ResolvedUserInput::text(body.clone()),
            ResolvedUserInput::text(extra_line.to_owned()),
            ResolvedUserInput::text(selection.clone()),
        ],
    )
    .expect("large user message should spill with folded selection");
    assert_eq!(
        std::fs::read_to_string(spilled)?,
        format!("{body}\n{extra_line}{selection}")
    );

    Ok(())
}

#[test]
fn skips_question_replies_attachments_fragments_and_standalone_refs() -> std::io::Result<()> {
    let codex_home = tempfile::tempdir()?;
    let session_id = SessionId::from(ThreadId::new());
    let _cleanup = SessionTmpCleanup(session_id);

    // Question replies never spill, even when wrapped in IDE context or accompanied by long text.
    let reply = format!(
        "<question_answers>[{{\"id\":\"q1\",\"other\":\"{}\"}}]</question_answers>",
        "z".repeat(300)
    );
    assert_eq!(
        maybe_spill_user_message(
            session_id,
            codex_home.path(),
            &[
                ResolvedUserInput::text(reply.clone()),
                ResolvedUserInput::text("a".repeat(300)),
            ],
        ),
        None
    );
    let ide_wrapped =
        format!("# Context from my IDE setup:\nfoo\n\n## My request for Codex:\n{reply}");
    assert_eq!(
        maybe_spill_user_message(
            session_id,
            codex_home.path(),
            &[ResolvedUserInput::text(ide_wrapped)],
        ),
        None
    );

    // Attachment envelopes, contextual user fragments, and standalone @path references are excluded.
    let upload = format!(
        "<mekugi-file-attachments-v2>\n{{\"id\":\"u1\",\"frames\":[\"Attached file a.txt (UTF-8 bytes 0:300 of 300):\\n{}\"]}}\n</mekugi-file-attachments-v2>",
        "u".repeat(300)
    );
    let contextual = ContextualUserFragment::into(UserInstructions {
        directory: Some("/workspace".to_owned()),
        text: "w".repeat(300),
    });
    let codex_protocol::models::ResponseItem::Message { content, .. } = contextual else {
        panic!("expected message");
    };
    let codex_protocol::models::ContentItem::InputText {
        text: contextual_text,
    } = content.into_iter().next().expect("input text")
    else {
        panic!("expected input text");
    };
    let standalone_ref = format!("@'/path/with spaces/{}.rs'#L1-L5", "f".repeat(280));
    assert_eq!(
        maybe_spill_user_message(
            session_id,
            codex_home.path(),
            &[
                ResolvedUserInput::text("short prompt".to_owned()),
                ResolvedUserInput::text(upload),
                ResolvedUserInput::text(contextual_text),
                ResolvedUserInput::text(standalone_ref),
            ],
        ),
        None
    );

    // Prose starting with `@` (with whitespace outside quotes or non-empty text_elements) counts.
    let prose_with_at = format!("@main.rs please inspect {}", "p".repeat(260));
    let spilled = maybe_spill_user_message(
        session_id,
        codex_home.path(),
        &[ResolvedUserInput::Text {
            text: prose_with_at.clone(),
            text_elements: vec![TextElement::new(
                ByteRange { start: 0, end: 8 },
                Some("@main.rs".to_owned()),
            )],
        }],
    )
    .expect("user prose starting with @ should spill");
    assert_eq!(std::fs::read_to_string(spilled)?, prose_with_at);

    Ok(())
}

#[cfg(unix)]
#[test]
fn rejects_symlinked_user_messages_directory() -> std::io::Result<()> {
    use std::os::unix::fs::symlink;

    let codex_home = tempfile::tempdir()?;
    let target = tempfile::tempdir()?;
    let session_id = SessionId::from(ThreadId::new());
    let _cleanup = SessionTmpCleanup(session_id);

    crate::exec_env::prepare_session_tmp(session_id, codex_home.path())?;
    let user_messages_dir = session_tmp_path(session_id).join(USER_MESSAGES_SUBDIR);
    symlink(target.path(), &user_messages_dir)?;

    assert_eq!(
        maybe_spill_user_message(
            session_id,
            codex_home.path(),
            &[ResolvedUserInput::text("x".repeat(300))],
        ),
        None
    );
    assert_eq!(std::fs::read_dir(target.path())?.count(), 0);
    Ok(())
}

#[test]
fn format_path_reference_quotes_special_paths() {
    assert_eq!(
        format_path_reference(Path::new(
            "/tmp/mekugi-session-1/user_messages/msg-a1b2c3d4"
        )),
        "@/tmp/mekugi-session-1/user_messages/msg-a1b2c3d4"
    );
    assert_eq!(
        format_path_reference(Path::new("/tmp/dir with spaces/msg-1")),
        "@'/tmp/dir with spaces/msg-1'"
    );
    assert_eq!(
        format_path_reference(Path::new("/tmp/hash#1/msg-1")),
        "@'/tmp/hash#1/msg-1'"
    );
    assert_eq!(
        format_path_reference(Path::new("/tmp/trailing.")),
        "@'/tmp/trailing.'"
    );
    assert_eq!(
        format_path_reference(Path::new("/tmp/a'b/msg-1")),
        "@\"/tmp/a'b/msg-1\""
    );
    assert_eq!(format_path_reference(Path::new("")), "@''");
    assert_eq!(
        format_path_reference(&PathBuf::from("/tmp/semi;colon")),
        "@'/tmp/semi;colon'"
    );
}
