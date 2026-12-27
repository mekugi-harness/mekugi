use super::ClientRouting;
use super::ModelClient;
use codex_protocol::openai_models::InputModality;
use codex_protocol::openai_models::ModelInfo;

impl ModelClient {
    pub(crate) fn supports_video(&self, model: &ModelInfo) -> bool {
        // The Codex backend accepts file uploads but rejects video_read.
        // Check the receiving route on replay as well as on the first turn.
        let auth = self
            .auth_manager()
            .and_then(|manager| manager.auth_cached());
        if self.uses_codex_backend(auth.as_ref()) {
            return false;
        }
        model.input_modalities.contains(&InputModality::Video)
            || model.experimental_supported_tools.iter().any(|name| name == "video_read")
            // OpenAI lists this hosted tool separately from inline modalities.
            || (self.state.provider.info().is_openai() && model.slug == "gpt-6.3-astra")
    }

    #[tracing::instrument(skip_all)]
    pub(crate) async fn upload_video(
        &self,
        extension: &str,
        bytes: Vec<u8>,
    ) -> anyhow::Result<String> {
        let setup = self.current_client_setup(ClientRouting::Workspace).await?;
        anyhow::ensure!(
            !self.uses_codex_backend(setup.auth.as_ref()),
            "current route does not support hosted video"
        );
        Ok(codex_api::upload_video(
            setup.http_transport("files")?,
            setup.api_provider,
            setup.api_auth,
            extension,
            &bytes,
        )
        .await?)
    }
}
