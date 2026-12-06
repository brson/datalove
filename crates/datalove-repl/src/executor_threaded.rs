//! Native multi-threaded executor using std::thread.

use rmx::prelude::*;
use crate::app::{ReplExecutor, WorkerResponse};
use crate::{Command, MakeDispatcher, PackageLibrary, Session, SystemLibrary};
use crate::script::{self, Engine};
use std::sync::mpsc::{channel, Sender, Receiver, TryRecvError};
use std::thread;

/// A command for the worker thread to evaluate, and the entry it is for.
#[derive(Debug)]
struct WorkerRequest {
    id: u64,
    command: Command,
}

/// Multi-threaded executor for native platforms.
///
/// Spawns a worker thread to evaluate commands,
/// keeping the UI thread responsive.
pub struct ThreadedExecutor {
    worker_tx: Sender<WorkerRequest>,
    worker_rx: Receiver<WorkerResponse>,
    /// Whether the worker's death has already been reported to the app.
    ///
    /// It is reported once; repeating it would spin the app's poll loop.
    death_reported: bool,
}

impl ThreadedExecutor {
    /// Spawn the worker thread, which constructs the engine it owns.
    ///
    /// The system library is built on the worker thread rather than handed to
    /// it, because the addresses of its native functions are not `Send`.
    ///
    /// `local` is the workspace's own library, if it has one, and
    /// `dispatcher` what the session's calls run through, if not the
    /// interpreter alone.
    pub fn spawn(sys: fn() -> SystemLibrary, local: Option<PackageLibrary>, dispatcher: Option<MakeDispatcher>) -> Self {
        let (main_tx, worker_rx) = channel();
        let (worker_tx, main_rx) = channel();

        thread::spawn(move || {
            // The engine owns the database it compiles in, and lives for the
            // thread's lifetime.
            match start_engine(sys(), local, dispatcher) {
                Ok(engine) => {
                    worker_tx.send(WorkerResponse::EngineReady).I();
                    worker_thread(Session::new(engine), worker_rx, worker_tx);
                }
                Err(message) => {
                    worker_tx.send(WorkerResponse::EngineDead { message }).I();
                }
            }
        });

        Self {
            worker_tx: main_tx,
            worker_rx: main_rx,
            death_reported: false,
        }
    }
}

/// Build the engine, turning a failed or panicking startup into a message.
///
/// Startup compiles the whole system library, which is where a bad stdlib
/// shows up.
fn start_engine(sys: SystemLibrary, local: Option<PackageLibrary>, dispatcher: Option<MakeDispatcher>) -> Result<Engine, String> {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> AnyResult<Engine> {
        let mut engine = Engine::with_local(sys, local)?;
        if let Some(make) = dispatcher {
            engine.use_dispatcher(make)?;
        }
        Ok(engine)
    }));

    match result {
        Ok(Ok(engine)) => Ok(engine),
        Ok(Err(e)) => Err(fmt!("the engine failed to start: {e:#}")),
        Err(panic) => Err(fmt!("the engine panicked while starting: {}", script::panic_message(&*panic))),
    }
}

impl ReplExecutor for ThreadedExecutor {
    fn submit_eval(&mut self, id: u64, command: Command) {
        self.worker_tx.send(WorkerRequest { id, command }).I();
    }

    fn try_recv_response(&mut self) -> Option<WorkerResponse> {
        match self.worker_rx.try_recv() {
            Ok(response) => {
                // The worker says why it is dying before it dies; the
                // disconnect that follows adds nothing.
                if matches!(response, WorkerResponse::EngineDead { .. }) {
                    self.death_reported = true;
                }
                Some(response)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                if self.death_reported {
                    None
                } else {
                    self.death_reported = true;
                    Some(WorkerResponse::EngineDead {
                        message: "the engine thread exited".S(),
                    })
                }
            }
        }
    }
}

/// Worker thread that evaluates commands, in the order they come.
fn worker_thread(
    mut session: Session,
    rx: Receiver<WorkerRequest>,
    tx: Sender<WorkerResponse>,
) {
    // Where the module files are shown relative to.
    let cwd = std::env::current_dir().expect("the REPL runs in a directory");
    // The requests end when the executor is dropped, and the thread with
    // them. A send fails only once the executor is gone too.
    while let Ok(WorkerRequest { id, command }) = rx.recv() {
        let eval = session.eval(command);
        let modules = session.engine().render_module_errors(script::TextStyle::Ansi, &cwd);
        let _ = tx.send(WorkerResponse::EvalResult {
            id,
            eval,
            environment: session.engine().get_environment(),
            session: session.units().to_vec(),
            step: session.last_step().to_vec(),
            modules,
        });
    }
}
