use super::*;
use codex_protocol::shell_environment::session_tmp_path;
use pretty_assertions::assert_eq;
use test_case::test_case;

#[test_case(true, false; "audio")]
#[test_case(false, true; "video")]
#[test_case(false, false; "files_only")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn file_upload_routes_each_modality(audio: bool, video: bool) -> Result<()> {
    skip_if_no_network!(Ok(()));
    let server = start_mock_server().await;
    wiremock::Mock::given(wiremock::matchers::method("POST"))
        .and(wiremock::matchers::path_regex(r"/files$"))
        .and(wiremock::matchers::body_string_contains("user_data"))
        .and(wiremock::matchers::body_string_contains("video/quicktime"))
        .and(wiremock::matchers::body_string_contains("test-movie"))
        .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(json!({"id":"file-clip"})))
        .expect(u64::from(video))
        .mount(&server)
        .await;
    let mock = mount_sse_sequence(
        &server,
        vec![
            sse(vec![ev_completed("one")]),
            sse(vec![ev_completed("two")]),
        ],
    )
    .await;
    let test = test_codex()
        .with_model_info_override("gpt-5.5", move |model| {
            model.input_modalities = vec![InputModality::Text];
            if video {
                model.input_modalities.push(InputModality::Video);
            }
            if audio {
                model.input_modalities.push(InputModality::Audio);
            }
            model.use_responses_lite = false;
        })
        .build_with_auto_env(&server)
        .await?;
    let wav =
        "data:audio/wav;base64,UklGRiYAAABXQVZFZm10IBAAAAABAAEAwF0AAIC7AAACABAAZGF0YQIAAAAAAA==";
    test.codex
        .start_or_steer_turn(TurnInputRequest::user_input(vec![
            text("Inspect the attachments."),
            UserInput::File {
                name: "../../blob.bin".into(),
                url: "data:application/octet-stream;base64,AP8B".into(),
            },
            UserInput::File {
                name: "audio.wav".into(),
                url: wav.into(),
            },
            UserInput::File {
                name: "IMG_5928 copy.mov".into(),
                url: "data:video/quicktime;base64,dGVzdC1tb3ZpZQ==".into(),
            },
        ]))
        .await?;
    wait_for_event(&test.codex, |event| {
        matches!(event, EventMsg::TurnComplete(_))
    })
    .await;
    test.submit_text_turn("Check again.").await?;
    let requests = mock.requests();
    assert_eq!(requests.len(), 2);
    for request in requests {
        let body = request.body_json();
        let parts: Vec<_> = request
            .input()
            .into_iter()
            .flat_map(|item| item["content"].as_array().cloned().unwrap_or_default())
            .collect();
        assert_eq!(
            parts
                .iter()
                .find(|part| part["type"] == "input_audio")
                .cloned(),
            audio.then(|| json!({"type":"input_audio","audio_url":wav}))
        );
        assert_eq!(parts.iter().find(|part|part["type"]=="input_video_reference").cloned(),video.then(||json!({"type":"input_video_reference","execution":"server","file_id":"file-clip"})));
        assert_eq!(
            body["tools"]
                .as_array()
                .expect("request tools")
                .contains(&json!({"type":"video_read","execution":"server"})),
            video
        );
        let path = parts
            .iter()
            .filter_map(|part| part["text"].as_str())
            .find_map(|line| {
                line.strip_prefix("\n[Attached file: ")?
                    .strip_suffix(']')
                    .filter(|p| p.ends_with(".bin"))
            })
            .expect("attached bin path");
        assert_eq!(fs::read(path)?, vec![0, 255, 1]);
        assert!(!body.to_string().contains("dGVzdC1tb3ZpZQ=="));
    }
    Ok(())
}

#[test_case(CodexAuth::create_dummy_chatgpt_auth_for_testing(), false; "codex_path")]
#[test_case(CodexAuth::from_api_key("dummy"), true; "public_api")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn astra_lite_video_uses_the_receiving_provider(auth: CodexAuth, hosted: bool) -> Result<()> {
    skip_if_no_network!(Ok(()));
    let server = start_mock_server().await;
    wiremock::Mock::given(wiremock::matchers::method("POST"))
        .and(wiremock::matchers::path_regex(r"/files$"))
        .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(json!({"id":"file-clip"})))
        .expect(u64::from(hosted))
        .mount(&server)
        .await;
    let mock = mount_sse_sequence(
        &server,
        vec![
            sse(vec![ev_completed("one")]),
            sse(vec![ev_completed("two")]),
        ],
    )
    .await;
    let chatgpt_base_url = server.uri();
    let test = test_codex()
        .with_auth(auth)
        .with_config(move |config| {
            configure_scenario_catalog(config);
            config.chatgpt_base_url = chatgpt_base_url;
        })
        .with_model("gpt-6.3-astra")
        .build_with_auto_env(&server)
        .await?;
    test.codex
        .start_or_steer_turn(TurnInputRequest::user_input(vec![
            text("Inspect the video."),
            UserInput::File {
                name: "probe.mp4".into(),
                url: "data:video/mp4;base64,dGVzdC1tb3ZpZQ==".into(),
            },
        ]))
        .await?;
    wait_for_event(&test.codex, |event| {
        matches!(event, EventMsg::TurnComplete(_))
    })
    .await;
    test.submit_text_turn("Check again.").await?;
    let staged = fs::read_dir(session_tmp_path(test.session_configured.session_id))?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<std::io::Result<Vec<_>>>()?
        .into_iter()
        .find(|path| path.extension().is_some_and(|ext| ext == "mp4"))
        .expect("staged MP4");
    assert_eq!(fs::read(&staged)?, b"test-movie");
    let requests = mock.requests();
    assert_eq!(requests.len(), 2);
    for request in requests {
        let body = request.body_json();
        assert_eq!(body["model"], "gpt-6.3-astra");
        let input = request.input();
        assert_eq!(
            request
                .header("x-openai-internal-codex-responses-lite")
                .as_deref(),
            Some("true")
        );
        for item in input
            .iter()
            .filter(|item| item["type"] == "additional_tools")
        {
            assert!(!item["tools"].to_string().contains("video_read"));
        }
        assert_eq!(
            body.get("tools").cloned(),
            hosted.then(|| json!([{"type":"video_read","execution":"server"}]))
        );
        let parts: Vec<_> = input
            .iter()
            .filter_map(|item| item["content"].as_array())
            .flatten()
            .collect();
        let reference = parts
            .iter()
            .find(|part| part["type"] == "input_video_reference");
        assert_eq!(
            reference.copied().cloned(),
            hosted.then(|| json!({"type":"input_video_reference","execution":"server","file_id":"file-clip"}))
        );
        assert!(
            request
                .message_input_texts("user")
                .iter()
                .any(|text| text.contains(staged.to_string_lossy().as_ref()))
        );
    }
    Ok(())
}
