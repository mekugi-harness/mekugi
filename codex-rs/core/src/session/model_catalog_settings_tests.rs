//! The catalog correction policy preserves valid choices and avoids guessing special modes.

use super::normalize;
use crate::session::tests::make_session_configuration_for_tests;
use codex_models_manager::bundled_models_response;
use codex_protocol::openai_models::ReasoningEffort;
use codex_protocol::openai_models::ReasoningEffortPreset;
use pretty_assertions::assert_eq;
use std::sync::Arc;

#[test_case::test_case("lower")]
#[test_case::test_case("valid")]
#[test_case::test_case("missing-model")]
#[test_case::test_case("no-efforts")]
#[test_case::test_case("only-higher")]
#[test_case::test_case("special")]
#[test_case::test_case("invalid-persistent")]
#[test_case::test_case("invalid-ultra")]
#[test_case::test_case("unknown")]
#[tokio::test]
async fn correction_changes_only_supported_bounded_choices(scenario: &str) {
    let mut settings = make_session_configuration_for_tests().await.step_settings;
    let previous = match scenario {
        "special" | "invalid-persistent" => ReasoningEffort::Persistent,
        "invalid-ultra" => ReasoningEffort::Ultra,
        "unknown" => ReasoningEffort::Custom("future-effort".into()),
        _ => ReasoningEffort::High,
    };
    Arc::make_mut(&mut settings).reasoning_effort = Some(previous);
    Arc::make_mut(&mut settings).service_tier = Some("priority".into());
    let mut expected = settings.clone();
    let mut model = bundled_models_response().unwrap().models.remove(0);
    model.slug = settings.model.clone();
    model.service_tiers.clear();
    model.default_reasoning_level = Some(ReasoningEffort::Low);
    let allowed = match scenario {
        "valid" => ReasoningEffort::High,
        "only-higher" => ReasoningEffort::Max,
        "special" => ReasoningEffort::Persistent,
        _ => ReasoningEffort::Low,
    };
    model.supported_reasoning_levels = vec![ReasoningEffortPreset {
        description: allowed.to_string(),
        effort: allowed,
    }];
    if scenario == "missing-model" {
        model.slug = "another-model".into();
    }
    if scenario == "no-efforts" {
        model.supported_reasoning_levels.clear();
    }
    if matches!(scenario, "lower" | "invalid-persistent" | "invalid-ultra") {
        Arc::make_mut(&mut expected).reasoning_effort = Some(ReasoningEffort::Low);
    }
    if scenario != "missing-model" {
        Arc::make_mut(&mut expected).service_tier = Some("default".into());
    }
    normalize(&mut settings, &[model]);
    assert_eq!(settings, expected);
}

#[tokio::test]
async fn normalized_default_tier_survives_model_switch_over_configured_flex() {
    use crate::session::step_settings::StepSettingsConstraints;
    use crate::session::step_settings::StepSettingsUpdate;
    use codex_config::ConfigRequirements;
    use codex_protocol::config_types::SERVICE_TIER_DEFAULT_REQUEST_VALUE;

    let mut settings = make_session_configuration_for_tests().await.step_settings;
    let primary_model = settings.model.clone();
    {
        let s = Arc::make_mut(&mut settings);
        Arc::make_mut(&mut s.model_tiers).insert(primary_model.clone(), "flex".into());
        Arc::make_mut(&mut s.service_tier_choices).insert(primary_model.clone(), "priority".into());
        s.service_tier = Some("priority".into());
    }

    let mut model = bundled_models_response().unwrap().models.remove(0);
    model.slug = primary_model.clone();
    model.service_tiers.clear();

    normalize(&mut settings, &[model]);
    assert_eq!(
        settings.service_tier.as_deref(),
        Some(SERVICE_TIER_DEFAULT_REQUEST_VALUE)
    );
    assert_eq!(
        settings
            .service_tier_choices
            .get(&primary_model)
            .map(String::as_str),
        Some(SERVICE_TIER_DEFAULT_REQUEST_VALUE)
    );

    let requirements = ConfigRequirements::default();
    let constraints = StepSettingsConstraints {
        requirements: &requirements,
        guardian_approval_enabled: false,
        trusted_guardian_reviewer: false,
        has_full_disk_write_access: false,
    };
    let switched_away = settings
        .apply(
            &StepSettingsUpdate {
                model: Some("other-model".into()),
                ..Default::default()
            },
            &constraints,
        )
        .unwrap();
    let switched_back = switched_away
        .apply(
            &StepSettingsUpdate {
                model: Some(primary_model),
                ..Default::default()
            },
            &constraints,
        )
        .unwrap();
    assert_eq!(
        switched_back.service_tier.as_deref(),
        Some(SERVICE_TIER_DEFAULT_REQUEST_VALUE)
    );
}
