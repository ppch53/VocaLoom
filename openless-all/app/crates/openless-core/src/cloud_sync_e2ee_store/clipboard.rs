use crate::cloud_sync_e2ee_documents::{
    clipboard_document, merge_clipboard, read_clipboard, ClipboardText, DocumentKind,
    DocumentResult, SyncScope, MAX_CLIPBOARD_RECORDS,
};

use super::{state::ScopeState, ChangeOrigin, CoreSyncStore};

impl CoreSyncStore {
    pub(crate) async fn clipboard_texts(
        &self,
        scope: SyncScope,
    ) -> DocumentResult<Vec<ClipboardText>> {
        let state = ScopeState::decode(
            &scope,
            self.inner.extensions.read_scope(scope.clone()).await?,
        )?;
        clipboard_texts(&state)
    }

    pub(crate) async fn add_clipboard_texts(
        &self,
        scope: SyncScope,
        entries: Vec<ClipboardText>,
    ) -> DocumentResult<Vec<ClipboardText>> {
        if entries.is_empty() {
            return self.clipboard_texts(scope).await;
        }
        let store = self.clone();
        self.spawn_owned(async move {
            let _metadata = store.inner.metadata.lock().await;
            let mut state = ScopeState::decode(
                &scope,
                store.inner.extensions.read_scope(scope.clone()).await?,
            )?;
            let previous = clipboard_texts(&state)?;
            let next = merge_clipboard(
                previous.iter().cloned().chain(entries).collect(),
                MAX_CLIPBOARD_RECORDS,
            );
            if next == previous {
                return Ok(next);
            }
            let document = clipboard_document(&next)?;
            let permit = store.inner.gate.begin_mutation()?;
            state
                .retained_documents
                .retain(|doc| doc.kind != DocumentKind::ClipboardHistory);
            state.retained_documents.push(document);
            store
                .inner
                .extensions
                .write_scope(scope, state.secret_json()?)
                .await?;
            permit.commit(ChangeOrigin::User)?;
            Ok(next)
        })
        .await
    }
}

fn clipboard_texts(state: &ScopeState) -> DocumentResult<Vec<ClipboardText>> {
    state
        .retained_documents
        .iter()
        .find(|doc| doc.kind == DocumentKind::ClipboardHistory)
        .map(read_clipboard)
        .transpose()
        .map(Option::unwrap_or_default)
}
