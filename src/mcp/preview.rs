//! Read a live, local-only resource without opening or retaining a session.
use super::{Connection, Registry, Server, instances::PrivateId, valid_id};
use base64::prelude::*;
use rmcp::{
    Peer, RoleClient,
    model::{
        ClientRequest, ReadResourceRequest, ReadResourceRequestParams, ResourceContents,
        ServerResult,
    },
    service::PeerRequestOptions,
};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Weak},
    time::Duration,
};
use tokio::time::timeout;

const URI: &str = "rmt://session/preview";
const MAX_PNG: usize = 4 * 1024 * 1024;
const UNAVAILABLE: &str = "当前会话无法预览。";
const BUSY: &str = "预览繁忙，请稍后再试。";
const TIMED_OUT: &str = "读取会话预览超时。";

struct Preview {
    server: Weak<Server>,
    connection: Weak<Connection>,
    peer: Peer<RoleClient>,
    policy: tokio::sync::watch::Receiver<()>,
}

impl Registry {
    fn preview_target(&self, id: &str) -> Option<Preview> {
        if id.len() != 32 || !valid_id(id) {
            return None;
        }
        let key = PrivateId::Preview(id.to_owned());
        let active = self.active.try_lock().ok()?;
        active.servers.iter().find_map(|server| {
            if !server.launch.policy.session_preview || server.processes.retired() {
                return None;
            }
            let private = server.private.try_lock().ok()?;
            let state = private.get(&key)?.state.try_lock().ok()?;
            let (definition, source, revision) = state.preview_definition.as_ref()?;
            if !source.active(&active.catalog, None) {
                return None;
            }
            let tool = state
                .tools
                .iter()
                .find(|tool| tool["definition"] == *definition)?;
            let access = active
                .rules
                .access(&source.policy, &server.plugin, &server.stamp, tool);
            if access.blocked || access.revision != *revision {
                return None;
            }
            let connection = state.connection.as_ref()?;
            if connection.closed()
                || connection
                    .service
                    .peer_info()?
                    .capabilities
                    .resources
                    .is_none()
            {
                return None;
            }
            Some(Preview {
                server: Arc::downgrade(server),
                connection: Arc::downgrade(connection),
                peer: connection.service.peer().clone(),
                policy: self.policy_updates.subscribe(),
            })
        })
    }

    pub(crate) fn session_preview(
        &self,
        id: &str,
        reply: impl FnOnce(Result<Value, String>) + Send + 'static,
    ) -> Result<(), String> {
        let target = self.preview_target(id).ok_or(UNAVAILABLE)?;
        let slot = self
            .preview_slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| BUSY)?;
        self.rt.spawn(async move {
            let _slot = slot;
            reply(target.read().await.map_err(String::from));
        });
        Ok(())
    }
}

impl Preview {
    fn live(&self) -> bool {
        matches!(self.policy.has_changed(), Ok(false))
            && self
                .server
                .upgrade()
                .is_some_and(|server| !server.processes.retired())
            && self
                .connection
                .upgrade()
                .is_some_and(|connection| !connection.closed())
    }

    async fn read(self) -> Result<Value, &'static str> {
        if !self.live() {
            return Err(UNAVAILABLE);
        }
        // Use a direct resources/read request. The SDK's high-level resource
        // helper can cache a previous frame and serve it on a subsequent error.
        let request = ClientRequest::ReadResourceRequest(ReadResourceRequest::new(
            ReadResourceRequestParams::new(URI),
        ));
        let handle = timeout(
            Duration::from_millis(150),
            self.peer.send_request_with_option(
                request,
                PeerRequestOptions::with_timeout(Duration::from_secs(3)),
            ),
        )
        .await
        .map_err(|_| TIMED_OUT)?
        .map_err(|_| UNAVAILABLE)?;
        let result = match handle.await_response().await {
            Ok(ServerResult::ReadResourceResult(result)) => result,
            Err(rmcp::ServiceError::Timeout { .. }) => return Err(TIMED_OUT),
            _ => return Err(UNAVAILABLE),
        };
        let image = png(result.contents).ok_or(UNAVAILABLE)?;
        if !self.live() {
            return Err(UNAVAILABLE);
        }
        Ok(json!({"image":image}))
    }
}

fn png(mut contents: Vec<ResourceContents>) -> Option<String> {
    let ResourceContents::BlobResourceContents {
        uri,
        mime_type,
        blob,
        ..
    } = contents.pop()?
    else {
        return None;
    };
    if !contents.is_empty()
        || uri != URI
        || mime_type.as_deref() != Some("image/png")
        || blob.len() > MAX_PNG.div_ceil(3) * 4
    {
        return None;
    }
    let bytes = BASE64_STANDARD.decode(&blob).ok()?;
    if bytes.len() > MAX_PNG
        || bytes.len() < 45
        || !bytes.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR")
        || !bytes.ends_with(b"\0\0\0\0IEND\xaeB\x60\x82")
    {
        return None;
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    ((1..=1920).contains(&width) && (1..=1080).contains(&height)).then_some(blob)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_preview_requires_one_bounded_png_at_the_fixed_uri() {
        let data = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
        let image = |blob: &str| ResourceContents::blob(blob, URI).with_mime_type("image/png");
        assert_eq!(png(vec![image(data)]).as_deref(), Some(data));
        for contents in [
            vec![],
            vec![image(data), image(data)],
            vec![ResourceContents::text(data, URI).with_mime_type("image/png")],
            vec![ResourceContents::blob(data, "rmt://other").with_mime_type("image/png")],
            vec![ResourceContents::blob(data, URI)],
            vec![image(data).with_mime_type("image/svg+xml")],
            vec![image("%%%")],
            vec![image(&"A".repeat(MAX_PNG.div_ceil(3) * 4 + 1))],
        ] {
            assert!(png(contents).is_none());
        }
        for (offset, value) in [(0, 0u32), (16, 1921), (20, 1081), (16, 0), (20, 0)] {
            let mut raw = BASE64_STANDARD.decode(data).unwrap();
            raw[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
            assert!(png(vec![image(&BASE64_STANDARD.encode(raw))]).is_none());
        }
    }
}
