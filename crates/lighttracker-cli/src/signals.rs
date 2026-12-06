use core::sync::atomic::{AtomicU8, Ordering};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use lighttracker_cli_core::descriptor::descriptor_pins;
use lighttracker_cli_core::diagnostics::ExitClass;
use lighttracker_cli_core::request::OutputFormat;
use lighttracker_cli_core::schema::{SCHEMA_VERSION, TOOL_NAME};

use crate::exit::exit_code_of;
use crate::streams::{flush_stderr, write_stderr_str};

const SIG_NONE: u8 = 0;
const SIG_INT: u8 = 1;
const SIG_TERM: u8 = 2;

const FMT_PLAIN: u8 = 0;
const FMT_JSON: u8 = 1;
const FMT_JSONL: u8 = 2;

static SIGNAL_STATE: AtomicU8 = AtomicU8::new(SIG_NONE);
static PANIC_FORMAT: AtomicU8 = AtomicU8::new(FMT_PLAIN);

#[derive(Default)]
struct SignalOwnerState {
    active_guards: usize,
    #[cfg(unix)]
    flags_registered: bool,
    #[cfg(unix)]
    handle: Option<signal_hook::iterator::Handle>,
    #[cfg(unix)]
    thread: Option<std::thread::JoinHandle<()>>,
    install_epochs: usize,
}

static SIGNAL_OWNER: OnceLock<Mutex<SignalOwnerState>> = OnceLock::new();

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn signal_owner() -> &'static Mutex<SignalOwnerState> {
    SIGNAL_OWNER.get_or_init(|| Mutex::new(SignalOwnerState::default()))
}

// Dropping the last live guard stops and joins `lt-signals`.
#[derive(Debug)]
pub(crate) struct SignalGuard;

impl Drop for SignalGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        let to_join = {
            let mut guard = lock_unpoisoned(signal_owner());
            guard.active_guards = guard.active_guards.saturating_sub(1);
            if guard.active_guards == 0 {
                if let Some(handle) = guard.handle.take() {
                    handle.close();
                }
                guard.thread.take()
            } else {
                None
            }
        };
        #[cfg(unix)]
        if let Some(thread) = to_join {
            let _ = thread.join();
        }
        #[cfg(not(unix))]
        {
            let mut guard = lock_unpoisoned(signal_owner());
            guard.active_guards = guard.active_guards.saturating_sub(1);
        }
    }
}

#[derive(Debug, Default)]
struct TempRegistry {
    shutting_down: bool,
    paths: Vec<PathBuf>,
}

static TEMP_REGISTRY: OnceLock<Mutex<TempRegistry>> = OnceLock::new();

fn temp_registry() -> &'static Mutex<TempRegistry> {
    TEMP_REGISTRY.get_or_init(|| Mutex::new(TempRegistry::default()))
}

pub(crate) fn set_panic_output_format(format: OutputFormat) {
    let encoded = match format {
        OutputFormat::Plain => FMT_PLAIN,
        OutputFormat::Json => FMT_JSON,
        OutputFormat::Jsonl => FMT_JSONL,
    };
    PANIC_FORMAT.store(encoded, Ordering::Release);
}

fn current_panic_output_format() -> OutputFormat {
    match PANIC_FORMAT.load(Ordering::Acquire) {
        FMT_JSON => OutputFormat::Json,
        FMT_JSONL => OutputFormat::Jsonl,
        _ => OutputFormat::Plain,
    }
}

#[must_use]
pub(crate) fn is_interrupted() -> bool {
    SIGNAL_STATE.load(Ordering::Acquire) != SIG_NONE
}

#[must_use]
pub(crate) fn interrupted_exit_class() -> Option<ExitClass> {
    match SIGNAL_STATE.load(Ordering::Acquire) {
        SIG_INT => Some(ExitClass::SignalInt),
        SIG_TERM => Some(ExitClass::SignalTerm),
        _ => None,
    }
}

// Holds the temp-file lock across creation so signal cleanup cannot race; `Err(None)` means interrupted.
pub(crate) fn open_temp_file<T, E>(
    path: &Path,
    open_fn: impl FnOnce() -> Result<Option<T>, E>,
) -> Result<Option<T>, Option<E>> {
    if is_interrupted() {
        return Err(None);
    }
    let mut guard = lock_unpoisoned(temp_registry());
    if guard.shutting_down || is_interrupted() {
        return Err(None);
    }
    let handle = open_fn().map_err(Some)?;
    if handle.is_some() {
        guard.paths.push(path.to_path_buf());
    }
    Ok(handle)
}

pub(crate) fn unregister_temp_file(path: &Path) {
    let mut guard = lock_unpoisoned(temp_registry());
    if let Some(pos) = guard.paths.iter().position(|p| p == path) {
        guard.paths.swap_remove(pos);
    }
}

// Holds the temp-file lock across rename and deregistration so signal cleanup cannot race; `Err(None)` means interrupted.
pub(crate) fn commit_temp_file<E>(
    path: &Path,
    commit_fn: impl FnOnce() -> Result<(), E>,
) -> Result<(), Option<E>> {
    let mut guard = lock_unpoisoned(temp_registry());
    if guard.shutting_down || is_interrupted() {
        return Err(None);
    }
    commit_fn().map_err(Some)?;
    if let Some(pos) = guard.paths.iter().position(|p| p == path) {
        guard.paths.swap_remove(pos);
    }
    Ok(())
}

fn cleanup_temp_files() {
    let paths = {
        let mut guard = lock_unpoisoned(temp_registry());
        guard.shutting_down = true;
        core::mem::take(&mut guard.paths)
    };
    for path in paths {
        if let Err(err) = std::fs::remove_file(&path)
            && err.kind() != std::io::ErrorKind::NotFound
        {
            let _ = write_stderr_str(&format!(
                "warning: failed to remove temporary file '{}': {err}\n",
                path.display()
            ));
        }
    }
}

// First SIGINT/SIGTERM cleans up temp files and re-raises default handler; a second terminates immediately.
pub(crate) fn install_signal_handlers() -> std::io::Result<SignalGuard> {
    let mut owner = lock_unpoisoned(signal_owner());
    if owner.active_guards > 0 {
        owner.active_guards = owner.active_guards.saturating_add(1);
        return Ok(SignalGuard);
    }
    #[cfg(unix)]
    {
        use core::sync::atomic::AtomicBool;
        use std::sync::Arc;

        use signal_hook::consts::signal::{SIGINT, SIGTERM};
        use signal_hook::flag;
        use signal_hook::iterator::Signals;
        use signal_hook::low_level;

        use crate::streams::flush_stdout;

        if !owner.flags_registered {
            let term_now = Arc::new(AtomicBool::new(false));
            for sig in [SIGINT, SIGTERM] {
                flag::register_conditional_default(sig, Arc::clone(&term_now))?;
                flag::register(sig, Arc::clone(&term_now))?;
            }
            owner.flags_registered = true;
        }
        let mut signals = Signals::new([SIGINT, SIGTERM])?;
        let handle = signals.handle();
        let signal_thread = std::thread::Builder::new()
            .name(String::from("lt-signals"))
            .spawn(move || {
                if let Some(sig) = signals.forever().next() {
                    let state = if sig == SIGTERM { SIG_TERM } else { SIG_INT };
                    SIGNAL_STATE.store(state, Ordering::Release);
                    let _ = flush_stdout();
                    cleanup_temp_files();
                    let _ = flush_stderr();
                    if low_level::emulate_default_handler(sig).is_err() {
                        let fallback = if sig == SIGTERM {
                            ExitClass::SignalTerm
                        } else {
                            ExitClass::SignalInt
                        };
                        std::process::exit(i32::from(exit_code_of(fallback)));
                    }
                }
            })?;
        owner.handle = Some(handle);
        owner.thread = Some(signal_thread);
    }
    owner.active_guards = 1;
    owner.install_epochs = owner.install_epochs.saturating_add(1);
    Ok(SignalGuard)
}

pub(crate) fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        cleanup_temp_files();
        let location = info.location().map_or_else(
            || String::from("unknown"),
            |loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()),
        );
        let detail = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_owned()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            String::from("unexpected internal error")
        };
        let exit_code = exit_code_of(ExitClass::Internal);
        let version = env!("CARGO_PKG_VERSION");
        let target = env!("LIGHTTRACKER_BUILD_TARGET");
        let rustc = env!("LIGHTTRACKER_RUSTC_VERSION");
        let pins = descriptor_pins().join(" ");
        let message = format!(
            "Internal error at {location}: {detail} ({TOOL_NAME} {version}, {SCHEMA_VERSION}, {pins}, {target}, {rustc})."
        );

        let rendered = match current_panic_output_format() {
            OutputFormat::Plain => format!(
                "error[internal.panic]: internal error at {location}: {detail}\n\n  Version: {TOOL_NAME} {version} ({SCHEMA_VERSION}, {pins})\n  Build:   {target} ({rustc})\n  Explain: {TOOL_NAME} explain internal.panic\n"
            ),
            OutputFormat::Json | OutputFormat::Jsonl => {
                let obj = serde_json::json!({
                    "id": "internal.panic",
                    "severity": "error",
                    "exit_class": "internal",
                    "exit_code": exit_code,
                    "location": {
                        "input": serde_json::Value::Null,
                        "part": location,
                    },
                    "message": message,
                    "distance": serde_json::Value::Null,
                    "repair": [],
                });
                format!("{obj}\n")
            }
        };
        let _ = write_stderr_str(&rendered);
        let _ = flush_stderr();
        std::process::exit(i32::from(exit_code));
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concurrent_install_signal_handlers_runs_single_owner_and_tears_down() -> Result<(), String> {
        let initial_epochs = signal_owner()
            .lock()
            .map_err(|e| e.to_string())?
            .install_epochs;
        let guards: Vec<SignalGuard> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..8)
                .map(|_| scope.spawn(install_signal_handlers))
                .collect();
            handles
                .into_iter()
                .map(|h| {
                    h.join()
                        .map_err(|_| String::from("join failed"))
                        .and_then(|res| res.map_err(|e| e.to_string()))
                })
                .collect::<Result<Vec<_>, _>>()
        })?;
        {
            let st = signal_owner().lock().map_err(|e| e.to_string())?;
            assert_eq!(st.active_guards, 8);
            assert_eq!(
                st.install_epochs,
                initial_epochs + 1,
                "concurrent calls must initialize at most one signal owner"
            );
        }
        drop(guards);
        let st = signal_owner().lock().map_err(|e| e.to_string())?;
        assert_eq!(st.active_guards, 0);
        Ok(())
    }
}
