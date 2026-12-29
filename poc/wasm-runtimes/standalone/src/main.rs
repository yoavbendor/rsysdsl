//! One program with a precompiled model inside: MODEL=/full/path/x.cwasm cargo build --release
use wasmtime::{Engine, Instance, Module, Store};

static MODEL: &[u8] = include_bytes!(env!("MODEL"));

fn main() -> wasmtime::Result<()> {
    let engine = Engine::default();
    // SAFETY: the bytes come from `wasmtime compile`, at the build of this program.
    let module = unsafe { Module::deserialize(&engine, MODEL) }?;
    let mut store = Store::new(&engine, ());
    let instance = Instance::new(&mut store, &module, &[])?;
    instance
        .get_typed_func::<(), ()>(&mut store, "_start")?
        .call(&mut store, ())
}
