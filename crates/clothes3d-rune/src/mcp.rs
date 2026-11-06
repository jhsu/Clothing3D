//! The MCP server (the `clothes3d-mcp` crate) on the Rune app, so AI agents
//! can edit the open pattern live: tool calls queue their work and wake the
//! window, and [`State::run_agent_jobs`] runs it at the next frame, each
//! edit one undo step.

use std::sync::mpsc;

use clothes3d_core::model::Pattern;
use clothes3d_core::units::Units;
use clothes3d_drape::DrapeSim;
use clothes3d_mcp::{Host, Job, McpServer};
use rune::Waker;
use serde_json::{Value, json};

use crate::State;

/// The server as the settings last asked for it.
#[derive(Default)]
pub struct Agent {
    pub server: Option<McpServer>,
    /// Why the server isn't running, when it should be.
    pub error: Option<String>,
    jobs: Option<mpsc::Receiver<Job>>,
    /// The window's waker, once the event loop runs; none headless.
    wake: Option<Waker>,
    /// The (enabled, port) the server was last started for.
    applied: Option<(bool, u16)>,
}

impl State {
    /// Start, stop or move the server to match the settings. A failed
    /// start isn't retried until they change. Never in tests or headless.
    pub fn sync_agent(&mut self, wake: Option<Waker>) {
        if wake.is_some() {
            self.agent.wake = wake;
        }
        let want = (self.settings.mcp_enabled && self.settings_persist, self.settings.mcp_port);
        let Some(wake) = self.agent.wake.clone() else { return };
        if self.agent.applied == Some(want) {
            return;
        }
        let agent = &mut self.agent;
        (agent.applied, agent.server, agent.jobs, agent.error) = (Some(want), None, None, None);
        let (true, port) = want else { return };
        let (tx, jobs) = mpsc::channel();
        match McpServer::start(port, move |job| {
            let _ = tx.send(job);
            wake();
        }) {
            Ok(server) => (agent.server, agent.jobs) = (Some(server), Some(jobs)),
            Err(e) => agent.error = Some(e),
        }
    }

    /// Run the tool calls waiting for the UI thread; true if there were any.
    pub fn run_agent_jobs(&mut self) -> bool {
        let jobs: Vec<Job> = self.agent.jobs.as_ref().map(|rx| rx.try_iter().collect()).unwrap_or_default();
        let any = !jobs.is_empty();
        for job in jobs {
            job(self);
        }
        any
    }
}

impl Host for State {
    fn pattern(&self) -> &Pattern {
        &self.pattern
    }

    fn units(&self) -> Units {
        self.settings.units
    }

    fn seam_tolerance(&self) -> f64 {
        self.settings.seam_tolerance
    }

    fn length_moves_start(&self) -> bool {
        self.settings.length_moves_start
    }

    fn commit(&mut self, label: &str, pattern: Pattern) {
        self.checkpoint();
        self.pattern = pattern;
        self.after_history();
        self.message(format!("AI agent: {label}"));
    }

    fn selection(&self) -> Value {
        let sel = &self.sel;
        json!({
            "piece": sel.piece,
            "points": sel.points.iter().map(|r| json!({"piece": r.piece, "point": r.point})).collect::<Vec<_>>(),
            "segments": sel.segments.iter().map(|&(piece, segment)| json!({"piece": piece, "segment": segment})).collect::<Vec<_>>(),
            "seams": sel.seams,
        })
    }

    fn drape(&mut self) -> Option<&mut DrapeSim> {
        self.sim.as_mut()
    }

    fn gravity(&self) -> bool {
        self.sim_settings.gravity
    }

    fn set_gravity(&mut self, on: bool) {
        self.sim_settings.gravity = on;
        if let Some(sim) = &mut self.sim {
            sim.set_settings(self.sim_settings);
        }
    }

    fn undo(&mut self, redo: bool) -> bool {
        let can = if redo { self.history.can_redo() } else { self.history.can_undo() };
        if can {
            if redo { self.redo() } else { State::undo(self) }
            self.message(format!("AI agent: {}", if redo { "redo" } else { "undo" }));
        }
        can
    }
}
