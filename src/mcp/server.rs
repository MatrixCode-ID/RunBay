//! MCP server owned by the GUI, so tools can evolve while old bridges remain connected.

use super::{cache, catalog};
use crate::ipc::host::Host;
use crate::ipc::pipe::PipeFile as File;
use anyhow::Result;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
    InitializeRequestParams, InitializeResult, ListToolsResult, PaginatedRequestParams,
    ProgressNotificationParam, ServerCapabilities, ServerConfig, Tool,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData as McpError, Peer, RoleServer, ServerHandler, ServiceExt};
use serde_json::Value;
use std::future::Future;
use std::io::{self, BufReader, Read, Write};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

// tokio::fs::File assumes synchronous Windows handles, which serialize duplex I/O.
// Native overlapped operations run on blocking workers, with bounded, wake-driven
// delivery into rmcp's async-rw transport; idle connections never poll.
struct PipeReader {
    rx: tokio::sync::mpsc::Receiver<io::Result<Vec<u8>>>,
    buffer: std::io::Cursor<Vec<u8>>,
}

impl PipeReader {
    fn new(mut reader: BufReader<File>) -> Self {
        let (tx, rx) = tokio::sync::mpsc::channel(2);
        std::thread::spawn(move || {
            loop {
                let mut bytes = vec![0; 8192];
                match reader.read(&mut bytes) {
                    Ok(0) => break,
                    Ok(n) => {
                        bytes.truncate(n);
                        if tx.blocking_send(Ok(bytes)).is_err() {
                            break;
                        }
                    }
                    Err(e) => {
                        let _ = tx.blocking_send(Err(e));
                        break;
                    }
                }
            }
        });
        Self {
            rx,
            buffer: std::io::Cursor::new(Vec::new()),
        }
    }
}

impl AsyncRead for PipeReader {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        target: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if target.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        loop {
            let offset = self.buffer.position() as usize;
            if offset < self.buffer.get_ref().len() {
                let count = target.remaining().min(self.buffer.get_ref().len() - offset);
                target.put_slice(&self.buffer.get_ref()[offset..offset + count]);
                self.buffer.set_position((offset + count) as u64);
                return Poll::Ready(Ok(()));
            }
            match self.rx.poll_recv(cx) {
                Poll::Ready(Some(Ok(bytes))) => self.buffer = std::io::Cursor::new(bytes),
                Poll::Ready(Some(Err(e))) => return Poll::Ready(Err(e)),
                Poll::Ready(None) => return Poll::Ready(Ok(())),
                Poll::Pending => return Poll::Pending,
            }
        }
    }
}

struct PipeWriter {
    file: File,
    pending: Option<tokio::task::JoinHandle<io::Result<usize>>>,
}

impl PipeWriter {
    fn poll_pending(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<usize>> {
        let Some(task) = self.pending.as_mut() else {
            return Poll::Ready(Ok(0));
        };
        match Pin::new(task).poll(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(result) => {
                self.pending = None;
                Poll::Ready(result.map_err(io::Error::other).and_then(|r| r))
            }
        }
    }
}

impl AsyncWrite for PipeWriter {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        if self.pending.is_none() {
            let mut file = match self.file.try_clone() {
                Ok(file) => file,
                Err(e) => return Poll::Ready(Err(e)),
            };
            let bytes = bytes.to_vec();
            self.pending = Some(tokio::task::spawn_blocking(move || {
                file.write_all(&bytes)?;
                Ok(bytes.len())
            }));
        }
        self.poll_pending(cx)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.poll_pending(cx).map(|r| r.map(|_| ()))
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.poll_flush(cx)
    }
}

struct Server {
    host: Arc<Host>,
    session: String,
    resume: bool,
    resume_notification: tokio::sync::OnceCell<()>,
}

impl Server {
    /// Clients on MCP 2026-07-28 or later send no `initialize`, so the session is
    /// registered on its first tool request, after rmcp validates the metadata.
    /// Keep this call in every handler that uses the session: removing it breaks
    /// current Claude Code clients (see "MCP compatibility guards" in CLAUDE.md).
    fn ensure_session(&self, context: &RequestContext<RoleServer>) {
        self.host.ensure_session(&self.session, || {
            agent_name(context.client_info().map(|info| info.name))
        });
    }

    async fn notify_resumed(&self, peer: &Peer<RoleServer>) {
        if self.resume {
            self.resume_notification
                .get_or_init(|| async {
                    let _ = peer.notify_tool_list_changed().await;
                })
                .await;
        }
    }
}

/// Serves MCP after the frozen stream hello, retaining bytes buffered with the hello.
pub async fn serve(
    host: Arc<Host>,
    session: String,
    resume: bool,
    reader: BufReader<File>,
) -> Result<()> {
    let write = PipeWriter {
        file: reader.get_ref().try_clone()?,
        pending: None,
    };
    let read = PipeReader::new(reader);
    let server = Server {
        host: host.clone(),
        session: session.clone(),
        resume,
        resume_notification: tokio::sync::OnceCell::new(),
    };
    let result = async {
        let service = server.serve((read, write)).await?;
        service.waiting().await?;
        anyhow::Ok(())
    }
    .await;
    host.unregister_session(&session);
    result
}

/// The agent name shown in the GUI: the client's name, or "Agent" when it sends none.
fn agent_name(client: Option<String>) -> String {
    client
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| "Agent".into())
}

impl ServerHandler for Server {
    fn get_info(&self) -> ServerConfig {
        let mut info = ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_tool_list_changed()
                .build(),
        );
        info.server_info = Implementation::new("RunBay", crate::VERSION);
        info.instructions = Some(cache::INSTRUCTIONS.into());
        info
    }

    async fn initialize(
        &self,
        request: InitializeRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<InitializeResult, McpError> {
        let result = self.negotiate_initialize(&request)?;
        let agent = agent_name(Some(request.client_info.name.clone()));
        context.peer.set_peer_info(request);
        // The first tool call can run concurrently with the initialized notification.
        self.host.initialize_session(&self.session, agent);
        Ok(result)
    }

    async fn on_initialized(&self, context: rmcp::service::NotificationContext<RoleServer>) {
        self.notify_resumed(&context.peer).await;
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        self.ensure_session(&context);
        Ok(ListToolsResult::with_all_items(
            catalog::TOOLS
                .iter()
                .map(|t| {
                    let schema = (t.schema)().as_object().cloned().unwrap_or_default();
                    Tool::new(t.name, t.description, Arc::new(schema)).with_annotations(
                        rmcp::model::ToolAnnotations::new().read_only(t.read_only),
                    )
                })
                .collect(),
        ))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        self.ensure_session(&context);
        self.notify_resumed(&context.peer).await;
        let token = context.meta.get_progress_token();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(u64, Vec<String>)>();
        let peer = context.peer.clone();
        let forward = token.map(|token| {
            tokio::spawn(async move {
                while let Some((count, lines)) = rx.recv().await {
                    let mut progress = ProgressNotificationParam::new(token.clone(), count as f64);
                    progress.message = Some(lines.join("\n"));
                    let _ = peer.notify_progress(progress).await;
                }
            })
        });
        let host = self.host.clone();
        let session = self.session.clone();
        let result = tokio::task::spawn_blocking(move || {
            host.execute_call(
                &session,
                &request.name,
                Value::Object(request.arguments.unwrap_or_default()),
                &mut |n, lines| {
                    let _ = tx.send((n, lines));
                },
            )
        })
        .await
        .map_err(|e| McpError::internal_error(e.to_string(), None))?;
        if let Some(forward) = forward {
            let _ = forward.await;
        }
        Ok(match result {
            Ok(value) => {
                let mut result = CallToolResult::success(vec![ContentBlock::text(
                    serde_json::to_string_pretty(&value).unwrap_or_default(),
                )]);
                result.structured_content = Some(value);
                result
            }
            Err(e) => CallToolResult::error(vec![ContentBlock::text(format!("{e:#}"))]),
        }
        .into())
    }
}
