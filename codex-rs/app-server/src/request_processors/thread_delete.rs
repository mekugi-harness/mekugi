//! `thread/delete` request handling.

use super::thread_processor::unsupported_thread_store_operation;
use super::*;

impl ThreadRequestProcessor {
    pub(crate) async fn thread_delete(
        &self,
        request_id: ConnectionRequestId,
        params: ThreadDeleteParams,
    ) -> Result<Option<ClientResponsePayload>, JSONRPCErrorError> {
        let mut deleted_thread_ids = Vec::new();
        let result = {
            let _thread_list_state_permit = self.acquire_thread_list_state_permit().await?;
            self.thread_delete_response(params, &mut deleted_thread_ids)
                .await
        };
        match result {
            Ok((response, remote)) => {
                // Never hold the native thread list lock across network I/O.
                if let Some(binding) = remote {
                    codex_core::gemini::delete_remote(binding).await;
                }
                self.outgoing
                    .send_response(request_id.clone(), response)
                    .await;
                self.send_thread_deleted_notifications(deleted_thread_ids)
                    .await;
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    async fn thread_delete_response(
        &self,
        params: ThreadDeleteParams,
        deleted_thread_ids: &mut Vec<String>,
    ) -> Result<(ThreadDeleteResponse, Option<codex_state::ExternalBackend>), JSONRPCErrorError>
    {
        let thread_id = ThreadId::from_string(&params.thread_id)
            .map_err(|err| invalid_request(format!("invalid thread id: {err}")))?;

        let thread_ids = self.state_db_spawn_subtree_thread_ids(thread_id).await?;

        self.validate_root_thread_delete(thread_id, thread_ids.len() > 1)
            .await?;
        if let Some(store) = self.local_store() {
            store
                .ensure_no_attached_threads(&thread_ids)
                .await
                .map_err(thread_store_delete_error)?;
        }
        for thread_id_to_delete in thread_ids.iter().copied() {
            self.prepare_thread_for_delete(thread_id_to_delete).await?;
        }

        let mut delete_order: Vec<_> = thread_ids.iter().skip(1).rev().copied().collect();
        delete_order.push(thread_id);
        // Read before the FK cascade, but never delete the remote if local
        // validation or deletion fails.
        let remote = match &self.state_db {
            Some(db) => db
                .external_backend(thread_id)
                .await
                .map_err(|err| internal_error(err.to_string()))?,
            None => None,
        };

        self.thread_store
            .delete_threads(StoreDeleteThreadsParams {
                thread_ids: delete_order.clone(),
            })
            .await
            .map_err(thread_store_delete_error)?;

        deleted_thread_ids.extend(
            delete_order
                .into_iter()
                .map(|thread_id| thread_id.to_string()),
        );
        Ok((ThreadDeleteResponse {}, remote))
    }

    async fn send_thread_deleted_notifications(&self, deleted_thread_ids: Vec<String>) {
        for thread_id in deleted_thread_ids {
            self.outgoing
                .send_server_notification(ServerNotification::ThreadDeleted(
                    ThreadDeletedNotification { thread_id },
                ))
                .await;
        }
    }

    async fn validate_root_thread_delete(
        &self,
        thread_id: ThreadId,
        has_descendants: bool,
    ) -> Result<(), JSONRPCErrorError> {
        if let Ok(thread) = self.thread_manager.get_thread(thread_id).await {
            if !thread.config_snapshot().await.ephemeral {
                return Ok(());
            }
            return Err(invalid_request(format!(
                "thread is not persisted and cannot be deleted: {thread_id}"
            )));
        }
        match self
            .thread_store
            .read_thread(StoreReadThreadParams {
                thread_id,
                include_archived: true,
                include_history: false,
            })
            .await
        {
            Ok(_) => Ok(()),
            Err(error)
                if matches!(&error, ThreadStoreError::ThreadNotFound { .. })
                    || matches!(
                        &error,
                        ThreadStoreError::InvalidRequest { message }
                            if message == &format!("no rollout found for thread id {thread_id}")
                    ) =>
            {
                if has_descendants {
                    return Ok(());
                }
                if let Some(state_db) = self.state_db.as_ref()
                    && state_db
                        .has_thread_deletion_state(thread_id)
                        .await
                        .map_err(|err| {
                            internal_error(format!(
                                "failed to read app-server state for {thread_id}: {err}"
                            ))
                        })?
                {
                    return Ok(());
                }

                if let Some(local_store) = self.local_store()
                    && local_store
                        .has_owned_thread_images(thread_id)
                        .await
                        .map_err(|error| {
                            internal_error(format!(
                                "failed to inspect thread image owners: {error}"
                            ))
                        })?
                {
                    return Ok(());
                }

                Err(thread_store_delete_error(error))
            }
            Err(err) => Err(thread_store_delete_error(err)),
        }
    }

    async fn prepare_thread_for_delete(
        &self,
        thread_id: ThreadId,
    ) -> Result<(), JSONRPCErrorError> {
        self.prepare_thread_for_removal(thread_id, "delete").await?;
        if let Some(log_db) = self.log_db.as_ref() {
            log_db.flush().await;
        }
        Ok(())
    }
}

fn thread_store_delete_error(err: ThreadStoreError) -> JSONRPCErrorError {
    match err {
        ThreadStoreError::ThreadNotFound { thread_id } => {
            invalid_request(format!("thread not found: {thread_id}"))
        }
        ThreadStoreError::InvalidRequest { message } | ThreadStoreError::Conflict { message } => {
            invalid_request(message)
        }
        ThreadStoreError::Unsupported { operation } => {
            unsupported_thread_store_operation(operation)
        }
        err => internal_error(format!("failed to delete thread: {err}")),
    }
}
