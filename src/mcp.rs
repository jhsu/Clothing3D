//! The MCP server (the `clothes3d-mcp` crate) on the egui app: tool calls
//! queue their work for the UI thread, which runs it at the next frame.

use std::sync::mpsc;

use clothes3d_mcp::Job;
use eframe::egui;

/// A running server and its queue; dropping it shuts the server down.
pub struct McpServer {
    server: clothes3d_mcp::McpServer,
    jobs: mpsc::Receiver<Job>,
}

impl McpServer {
    pub fn start(port: u16, ctx: egui::Context) -> Result<Self, String> {
        let (tx, jobs) = mpsc::channel();
        let server = clothes3d_mcp::McpServer::start(port, move |job| {
            let _ = tx.send(job);
            ctx.request_repaint();
        })?;
        Ok(Self { server, jobs })
    }

    pub fn url(&self) -> String {
        self.server.url()
    }

    /// Requests waiting for the UI thread.
    pub fn pending(&self) -> Vec<Job> {
        self.jobs.try_iter().collect()
    }
}
