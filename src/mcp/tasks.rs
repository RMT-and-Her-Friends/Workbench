//! Optional workbench extension to MCP stdio. Read in transport order so a
//! fast finish or an immediate EOF cannot overtake the start notification.
pub(crate) type Sink = std::sync::Arc<dyn Fn(Report) + Send + Sync>;
use rmcp::{
    RoleClient,
    model::{ClientNotification, CustomNotification, JsonRpcMessage, ServerNotification},
    service::{Peer, RxJsonRpcMessage},
};
use serde_json::Value;
use tokio::sync::mpsc;

#[derive(Debug)]
pub(crate) struct Report {
    pub plugin: String,
    pub instance: String,
    pub control: mpsc::WeakSender<Value>,
    pub data: Option<Value>,
}

pub(super) struct Pipe {
    output: Sink,
    plugin: String,
    instance: String,
    control: mpsc::Sender<Value>,
}

impl Pipe {
    pub fn new(output: Sink, plugin: String, instance: String) -> (Self, mpsc::Receiver<Value>) {
        let (control, rx) = mpsc::channel(32);
        (
            Self {
                output,
                plugin,
                instance,
                control,
            },
            rx,
        )
    }

    pub fn forward(mut rx: mpsc::Receiver<Value>, peer: Peer<RoleClient>) {
        tokio::spawn(async move {
            while let Some(data) = rx.recv().await {
                let msg = CustomNotification::new("notifications/rmt/tasks/control", Some(data));
                if peer
                    .send_notification(ClientNotification::CustomNotification(msg))
                    .await
                    .is_err()
                {
                    break;
                }
            }
        });
    }

    fn post(&self, data: Option<Value>) {
        (self.output)(Report {
            plugin: self.plugin.clone(),
            instance: self.instance.clone(),
            control: self.control.downgrade(),
            data,
        });
    }

    pub fn observe(&self, message: &RxJsonRpcMessage<RoleClient>) {
        if let JsonRpcMessage::Notification(n) = message
            && let ServerNotification::CustomNotification(n) = &n.notification
            && n.method == "notifications/rmt/tasks/report"
            && let Some(value) = &n.params
            && value.is_object()
            && value.to_string().len() <= 16384
        {
            self.post(Some(value.clone()));
        }
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        self.post(None);
    }
}
