//! Deterministic, fuel-metered WebAssembly 1.0 execution via `wasmi` (`MIT OR Apache-2.0`).
//!
//! Runs `asysdsl`-generated `.wasm` modules directly in-process with zero external runtime,
//! identical behavior across Linux/macOS/Windows/CI/sandboxes, and guaranteed fuel termination.

use wasmi::{Config, Engine, ExternType, Instance, Linker, Module, Store, Val, ValType};

/// In-process deterministic WebAssembly runner backed by `wasmi`.
pub struct WasmRunner {
    store: Store<()>,
    instance: Instance,
    initial_fuel: u64,
    /// What was used before the last [`Self::refuel`].
    used: u64,
}

impl WasmRunner {
    /// Validate, compile, and instantiate raw `.wasm` bytes with a fuel budget.
    pub fn new(bytes: &[u8], fuel: u64) -> Result<Self, String> {
        let mut cfg = Config::default();
        cfg.consume_fuel(true);
        let engine = Engine::new(&cfg);
        let module =
            Module::new(&engine, bytes).map_err(|e| format!("wasmi compile error: {e}"))?;
        let mut store = Store::new(&engine, ());
        store
            .set_fuel(fuel)
            .map_err(|e| format!("wasmi set_fuel error: {e}"))?;
        let mut linker = Linker::new(&engine);
        for imp in module.imports() {
            if let ExternType::Func(ft) = imp.ty() {
                let res_tys: Vec<ValType> = ft.results().to_vec();
                linker
                    .func_new(
                        imp.module(),
                        imp.name(),
                        ft.clone(),
                        move |_caller, _params, results| {
                            for (slot, ty) in results.iter_mut().zip(&res_tys) {
                                *slot = match ty {
                                    ValType::I32 => Val::I32(0),
                                    ValType::I64 => Val::I64(0),
                                    ValType::F32 => Val::F32(0.0.into()),
                                    ValType::F64 => Val::F64(0.0.into()),
                                    _ => Val::I32(0),
                                };
                            }
                            Ok(())
                        },
                    )
                    .map_err(|e| {
                        format!(
                            "wasmi stub import `{}`.`{}` error: {e}",
                            imp.module(),
                            imp.name()
                        )
                    })?;
            }
        }
        let instance = linker
            .instantiate_and_start(&mut store, &module)
            .map_err(|e| format!("wasmi instantiate error: {e}"))?;
        Ok(Self {
            store,
            instance,
            initial_fuel: fuel,
            used: 0,
        })
    }

    /// Remaining fuel in the current store.
    pub fn fuel_remaining(&self) -> u64 {
        self.store.get_fuel().unwrap_or(0)
    }

    /// Total fuel consumed since instantiation.
    pub fn fuel_consumed(&self) -> u64 {
        self.used + self.initial_fuel.saturating_sub(self.fuel_remaining())
    }

    /// The whole budget again, for the next step of a long run.
    pub fn refuel(&mut self) -> Result<(), String> {
        self.used = self.fuel_consumed();
        (self.store.set_fuel(self.initial_fuel)).map_err(|e| format!("wasmi set_fuel error: {e}"))
    }

    /// Check whether an exported function exists.
    pub fn has_func(&self, name: &str) -> bool {
        self.instance.get_func(&self.store, name).is_some()
    }

    pub fn call_void(&mut self, name: &str) -> Result<(), String> {
        let f = self
            .instance
            .get_typed_func::<(), ()>(&self.store, name)
            .map_err(|e| format!("missing/mismatched export `{name}`: {e}"))?;
        f.call(&mut self.store, ())
            .map_err(|e| format!("trap in `{name}`: {e}"))
    }

    pub fn call_f64_void(&mut self, name: &str, arg: f64) -> Result<(), String> {
        let f = self
            .instance
            .get_typed_func::<f64, ()>(&self.store, name)
            .map_err(|e| format!("missing/mismatched export `{name}`: {e}"))?;
        f.call(&mut self.store, arg)
            .map_err(|e| format!("trap in `{name}`: {e}"))
    }

    pub fn call_i32(&mut self, name: &str) -> Result<i32, String> {
        let f = self
            .instance
            .get_typed_func::<(), i32>(&self.store, name)
            .map_err(|e| format!("missing/mismatched export `{name}`: {e}"))?;
        f.call(&mut self.store, ())
            .map_err(|e| format!("trap in `{name}`: {e}"))
    }

    pub fn call_i32_i32(&mut self, name: &str, arg: i32) -> Result<i32, String> {
        let f = self
            .instance
            .get_typed_func::<i32, i32>(&self.store, name)
            .map_err(|e| format!("missing/mismatched export `{name}`: {e}"))?;
        f.call(&mut self.store, arg)
            .map_err(|e| format!("trap in `{name}`: {e}"))
    }

    pub fn call_i32_i32_i32(&mut self, name: &str, a: i32, b: i32) -> Result<i32, String> {
        let f = self
            .instance
            .get_typed_func::<(i32, i32), i32>(&self.store, name)
            .map_err(|e| format!("missing/mismatched export `{name}`: {e}"))?;
        f.call(&mut self.store, (a, b))
            .map_err(|e| format!("trap in `{name}`: {e}"))
    }

    pub fn call_i32_i32_void(&mut self, name: &str, a: i32, b: i32) -> Result<(), String> {
        let f = self
            .instance
            .get_typed_func::<(i32, i32), ()>(&self.store, name)
            .map_err(|e| format!("missing/mismatched export `{name}`: {e}"))?;
        f.call(&mut self.store, (a, b))
            .map_err(|e| format!("trap in `{name}`: {e}"))
    }

    /// Call an exported `calc_*` function taking `N` `f64` parameters and returning `f64`.
    pub fn call_f64_n(&mut self, name: &str, args: &[f64]) -> Result<f64, String> {
        let f = self
            .instance
            .get_func(&self.store, name)
            .ok_or_else(|| format!("missing export `{name}`"))?;
        let params: Vec<Val> = args.iter().map(|&v| Val::F64(v.into())).collect();
        let mut results = [Val::F64(0.0.into())];
        f.call(&mut self.store, &params, &mut results)
            .map_err(|e| format!("trap in `{name}`: {e}"))?;
        match results[0] {
            Val::F64(v) => Ok(v.to_float()),
            ref other => Err(format!("export `{name}` returned non-f64 {other:?}")),
        }
    }

    pub fn read_f64(&self, byte_off: u32) -> Result<f64, String> {
        let mem = self
            .instance
            .get_memory(&self.store, "memory")
            .ok_or_else(|| "missing `memory` export".to_string())?;
        let mut buf = [0u8; 8];
        mem.read(&self.store, byte_off as usize, &mut buf)
            .map_err(|e| format!("memory read_f64@{byte_off} failed: {e}"))?;
        Ok(f64::from_le_bytes(buf))
    }

    pub fn write_f64(&mut self, byte_off: u32, val: f64) -> Result<(), String> {
        let mem = self
            .instance
            .get_memory(&self.store, "memory")
            .ok_or_else(|| "missing `memory` export".to_string())?;
        mem.write(&mut self.store, byte_off as usize, &val.to_le_bytes())
            .map_err(|e| format!("memory write_f64@{byte_off} failed: {e}"))
    }

    pub fn read_i32(&self, byte_off: u32) -> Result<i32, String> {
        let mem = self
            .instance
            .get_memory(&self.store, "memory")
            .ok_or_else(|| "missing `memory` export".to_string())?;
        let mut buf = [0u8; 4];
        mem.read(&self.store, byte_off as usize, &mut buf)
            .map_err(|e| format!("memory read_i32@{byte_off} failed: {e}"))?;
        Ok(i32::from_le_bytes(buf))
    }

    pub fn read_bytes(&self, byte_off: u32, len: usize) -> Result<Vec<u8>, String> {
        let mem = self
            .instance
            .get_memory(&self.store, "memory")
            .ok_or_else(|| "missing `memory` export".to_string())?;
        let mut buf = vec![0u8; len];
        mem.read(&self.store, byte_off as usize, &mut buf)
            .map_err(|e| format!("memory read_bytes@{byte_off}..+{len} failed: {e}"))?;
        Ok(buf)
    }

    pub fn write_bytes(&mut self, byte_off: u32, data: &[u8]) -> Result<(), String> {
        let mem = self
            .instance
            .get_memory(&self.store, "memory")
            .ok_or_else(|| "missing `memory` export".to_string())?;
        mem.write(&mut self.store, byte_off as usize, data)
            .map_err(|e| format!("memory write_bytes@{byte_off}..+{} failed: {e}", data.len()))
    }
}
