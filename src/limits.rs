use mlua::{HookTriggers, Lua, VmState};
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

pub(crate) const THRESHOLD: usize = 3;
pub(crate) const MIB: usize = 1024 * 1024;
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);
const DEFAULT_MEMORY: usize = 256 * MIB;
const WATCHDOG_FACTOR: u32 = 2;
const COUNT_INTERVAL: u32 = 10_000;
const STOPPED: &str = "regula: the norm was stopped by its limit";
const GUARD_PROTECTED_CALLS: &str = r#"
local stopped = ...
local raw_pcall, raw_xpcall, raise = pcall, xpcall, error
local function relay(ok, ...)
  if stopped() then raise("regula: the norm was stopped by its limit", 0) end
  return ok, ...
end
pcall = function(...) return relay(raw_pcall(...)) end
xpcall = function(...) return relay(raw_xpcall(...)) end
"#;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Cause {
    Time(Duration),
    Memory(usize),
}

impl Cause {
    pub(crate) fn describe(self) -> String {
        match self {
            Self::Time(limit) => format!("stopped after running longer than {} s (lua_timeout)", limit.as_secs_f64()),
            Self::Memory(margin) => {
                format!("stopped after using more than {} MiB of memory (lua_max_memory)", margin / MIB)
            }
        }
    }
}

impl Cause {
    pub(crate) fn limit(self) -> &'static str {
        match self {
            Self::Time(_) => "lua_timeout",
            Self::Memory(_) => "lua_max_memory",
        }
    }

    pub(crate) fn value(self) -> (f64, &'static str) {
        match self {
            Self::Time(limit) => (limit.as_secs_f64(), "s"),
            Self::Memory(margin) => ((margin / MIB) as f64, "MiB"),
        }
    }
}

pub(crate) struct Hit {
    pub(crate) file: String,
    pub(crate) norm: &'static str,
    pub(crate) cause: Cause,
    pub(crate) left_out: bool,
}

impl Hit {
    pub(crate) fn message(&self) -> String {
        let tail = if self.left_out {
            format!("; left out for the rest of this run after {THRESHOLD} stops")
        } else {
            String::new()
        };
        format!("{}{tail}", self.cause.describe())
    }

    pub(crate) fn line(&self) -> String {
        format!("regula: {}: {}: {}", self.file, self.norm, self.message())
    }
}

#[derive(Default)]
struct Active {
    started: Option<Instant>,
    norm: &'static str,
    file: String,
}

#[derive(Default)]
struct State {
    hits: Mutex<Vec<Hit>>,
    stops: Mutex<HashMap<&'static str, usize>>,
    left_out: Mutex<HashSet<&'static str>>,
    any_left_out: AtomicBool,
    slots: Mutex<Vec<Arc<Mutex<Active>>>>,
    watching: AtomicBool,
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone)]
pub(crate) struct LuaLimits {
    pub(crate) timeout: Option<Duration>,
    pub(crate) memory: Option<usize>,
    watchdog: bool,
    state: Arc<State>,
}

impl std::fmt::Debug for LuaLimits {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("LuaLimits").field("timeout", &self.timeout).field("memory", &self.memory).finish()
    }
}

impl Default for LuaLimits {
    fn default() -> Self {
        Self::new(Some(DEFAULT_TIMEOUT), Some(DEFAULT_MEMORY))
    }
}

impl LuaLimits {
    pub(crate) fn new(timeout: Option<Duration>, memory: Option<usize>) -> Self {
        Self { timeout, memory, watchdog: true, state: Arc::new(State::default()) }
    }

    #[cfg(test)]
    pub(crate) fn unwatched(mut self) -> Self {
        self.watchdog = false;
        self
    }

    pub(crate) fn can_stop_the_run(&self) -> bool {
        self.state.watching.load(Ordering::Relaxed)
    }

    pub(crate) fn is_left_out(&self, norm: &str) -> bool {
        self.state.any_left_out.load(Ordering::Relaxed) && locked(&self.state.left_out).contains(norm)
    }

    pub(crate) fn record(&self, norm: &'static str, file: &str, cause: Cause) {
        let stops = {
            let mut stops = locked(&self.state.stops);
            let count = stops.entry(norm).or_insert(0);
            *count += 1;
            *count
        };
        let left_out = stops == THRESHOLD;
        if stops >= THRESHOLD {
            locked(&self.state.left_out).insert(norm);
            self.state.any_left_out.store(true, Ordering::Relaxed);
        }
        locked(&self.state.hits).push(Hit { file: file.to_string(), norm, cause, left_out });
    }

    #[cfg(test)]
    pub(crate) fn take_reports(&self) -> Vec<String> {
        take_reports(&self.state)
    }

    pub(crate) fn take_hits(&self) -> Vec<Hit> {
        take_hits(&self.state)
    }

    fn watch(&self, timeout: Duration) {
        if self.state.watching.swap(true, Ordering::Relaxed) {
            return;
        }
        let hard = timeout * WATCHDOG_FACTOR;
        let poll = (hard / 10).clamp(Duration::from_millis(5), Duration::from_millis(250));
        let state: Weak<State> = Arc::downgrade(&self.state);
        let spawned = std::thread::Builder::new().name("regula-watchdog".to_string()).spawn(move || {
            loop {
                std::thread::sleep(poll);
                let Some(state) = state.upgrade() else { return };
                let slots: Vec<Arc<Mutex<Active>>> = locked(&state.slots).clone();
                for slot in slots {
                    let active = locked(&slot);
                    let Some(started) = active.started else { continue };
                    if started.elapsed() < hard {
                        continue;
                    }
                    for line in take_reports(&state) {
                        eprintln!("{line}");
                    }
                    eprintln!(
                        "regula: {}: {}: still running past twice its {} s time limit inside a function Lua cannot interrupt, so the whole run stops (lua_timeout)",
                        active.file,
                        active.norm,
                        timeout.as_secs_f64()
                    );
                    std::process::exit(crate::cli::FINDINGS);
                }
            }
        });
        if spawned.is_err() {
            self.state.watching.store(false, Ordering::Relaxed);
        }
    }
}

fn take_hits(state: &State) -> Vec<Hit> {
    let mut hits = std::mem::take(&mut *locked(&state.hits));
    hits.sort_by(|a, b| (&a.file, a.norm).cmp(&(&b.file, b.norm)));
    hits
}

fn take_reports(state: &State) -> Vec<String> {
    take_hits(state).iter().map(Hit::line).collect()
}

struct Trip {
    deadline: Cell<Option<Instant>>,
    near: Cell<usize>,
    tripped: Cell<Option<Cause>>,
    timeout: Option<Duration>,
    margin: Option<usize>,
}

pub(crate) struct Meter {
    limits: LuaLimits,
    trip: Rc<Trip>,
    slot: Arc<Mutex<Active>>,
}

struct Running<'a> {
    meter: &'a Meter,
    lua: &'a Lua,
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        let trip = &self.meter.trip;
        trip.deadline.set(None);
        trip.near.set(0);
        if trip.margin.is_some() {
            let _ = self.lua.set_memory_limit(0);
        }
        if self.meter.limits.timeout.is_some() {
            locked(&self.meter.slot).started = None;
        }
        if trip.tripped.get().is_some() {
            let _ = self.lua.gc_collect();
        }
    }
}

enum OutOfMemory {
    Raised,
    Reported,
}

fn out_of_memory(error: &mlua::Error) -> Option<OutOfMemory> {
    match error {
        mlua::Error::MemoryError(_) => Some(OutOfMemory::Raised),
        mlua::Error::CallbackError { cause, .. } => out_of_memory(cause),
        mlua::Error::WithContext { cause, .. } => out_of_memory(cause),
        mlua::Error::RuntimeError(message) if message.contains("not enough memory") => Some(OutOfMemory::Reported),
        _ => None,
    }
}

fn exceeded(lua: &Lua, trip: &Trip) -> bool {
    if trip.tripped.get().is_some() {
        return true;
    }
    if let (Some(deadline), Some(timeout)) = (trip.deadline.get(), trip.timeout)
        && Instant::now() >= deadline
    {
        trip.tripped.set(Some(Cause::Time(timeout)));
        return true;
    }
    let near = trip.near.get();
    if let (true, Some(margin)) = (near != 0, trip.margin)
        && lua.used_memory() >= near
    {
        trip.tripped.set(Some(Cause::Memory(margin)));
        return true;
    }
    false
}

impl Meter {
    pub(crate) fn install(lua: &Lua, limits: &LuaLimits) -> mlua::Result<Self> {
        let trip = Rc::new(Trip {
            deadline: Cell::new(None),
            near: Cell::new(0),
            tripped: Cell::new(None),
            timeout: limits.timeout,
            margin: limits.memory,
        });
        let slot = Arc::new(Mutex::new(Active::default()));
        if let Some(timeout) = limits.timeout {
            locked(&limits.state.slots).push(Arc::clone(&slot));
            if limits.watchdog {
                limits.watch(timeout);
            }
        }
        if limits.timeout.is_some() || limits.memory.is_some() {
            let watched = Rc::clone(&trip);
            lua.set_global_hook(HookTriggers::new().every_nth_instruction(COUNT_INTERVAL), move |lua, _| {
                if exceeded(lua, &watched) {
                    return Err(mlua::Error::runtime(STOPPED));
                }
                Ok(VmState::Continue)
            })?;
            let watched = Rc::clone(&trip);
            let stopped = lua.create_function(move |lua, ()| Ok(exceeded(lua, &watched)))?;
            lua.load(GUARD_PROTECTED_CALLS).set_name("=regula limits").call::<()>(stopped)?;
        }
        Ok(Self { limits: limits.clone(), trip, slot })
    }

    pub(crate) fn run<T>(
        &self,
        lua: &Lua,
        norm: &'static str,
        file: &str,
        work: impl FnOnce() -> mlua::Result<T>,
    ) -> Result<mlua::Result<T>, Cause> {
        let trip = &self.trip;
        trip.tripped.set(None);
        if let Some(timeout) = trip.timeout {
            let now = Instant::now();
            trip.deadline.set(Some(now + timeout));
            let mut active = locked(&self.slot);
            active.norm = norm;
            active.file.clear();
            active.file.push_str(file);
            active.started = Some(now);
        }
        if let Some(margin) = trip.margin {
            let used = lua.used_memory();
            let _ = lua.set_memory_limit(used.saturating_add(margin));
            trip.near.set(used.saturating_add(margin - margin / 16));
        }
        let running = Running { meter: self, lua };
        let result = work();
        let near = trip.near.get();
        let used = lua.used_memory();
        drop(running);
        if let Some(cause) = trip.tripped.take() {
            return Err(cause);
        }
        let stopped_by_memory = match (&result, trip.margin) {
            (Err(error), Some(_)) => match out_of_memory(error) {
                Some(OutOfMemory::Raised) => true,
                Some(OutOfMemory::Reported) => near != 0 && used >= near,
                None => false,
            },
            _ => false,
        };
        if let (true, Some(margin)) = (stopped_by_memory, trip.margin) {
            let _ = lua.gc_collect();
            return Err(Cause::Memory(margin));
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protected_calls_raise_a_stop_after_lua_replaces_error() {
        let lua = Lua::new();
        let stopped = lua.create_function(|_, ()| Ok(true)).unwrap();
        lua.load(GUARD_PROTECTED_CALLS).call::<()>(stopped).unwrap();
        lua.load("error = function() end").exec().unwrap();

        for call in ["pcall(function() end)", "xpcall(function() end, function() end)"] {
            let error = lua.load(call).exec().unwrap_err();
            assert!(matches!(error, mlua::Error::RuntimeError(message) if message.lines().next() == Some(STOPPED)));
        }
    }
}
