//! Runs a program of `asysdsl emit-wasm` on three engines inside this process, and tells the times.
//!
//! runner wrap  IN.wasm OUT.wasm STEPS DT [CHECKSUM]   adds `bench`, `steps_only` and, with a checksum, `_start`
//!                                                     (and for a name ending in `wasi.wasm` an import that `create-exe` insists on)
//! runner ENGINE OUT.wasm STEPS DT                     one line of JSON
//! runner precompile OUT.wasm X.cwasm                  wasmtime's machine code, for `standalone`
//! runner start OUT.wasm                               calls `_start` with wasmi, and nothing else
use std::time::Instant;

type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// What an engine tells about one run. Times in milliseconds.
#[derive(Default)]
struct Times {
    /// From WebAssembly to machine code (or to the byte code of the interpreter).
    compile: f64,
    /// From a compiled file on disk to something that can be called.
    load: f64,
    /// All steps in one call, limits checked in each.
    run: f64,
    /// All steps in one call, limits not checked.
    steps_only: f64,
    /// One call from the host for each step, as `asysdsl run` does it, limits not checked.
    from_host: f64,
    compiled_bytes: usize,
    checksum: f64,
}

fn ms(since: Instant) -> f64 {
    since.elapsed().as_secs_f64() * 1e3
}

fn timed<T>(f: impl FnOnce() -> Res<T>) -> Res<(f64, T)> {
    let start = Instant::now();
    let out = f()?;
    Ok((ms(start), out))
}

/// Adds functions that need nothing from outside, so that each command line can start them.
fn wrap(input: &str, output: &str, steps: i32, dt: f64, checksum: Option<&str>) -> Res<()> {
    let bytes = std::fs::read(input)?;
    let mut text = String::new();
    // With names in place of numbers, an import can be added without counting all functions anew.
    wasmprinter::Config::new()
        .name_unnamed(true)
        .print(&bytes, &mut wasmprinter::PrintFmtWrite(&mut text))?;
    if output.ends_with("wasi.wasm") {
        let import =
            "(module (import \"wasi_snapshot_preview1\" \"proc_exit\" (func $exit (param i32)))";
        text = text.replacen("(module", import, 1);
    }
    let end = text.rfind(')').ok_or("no module")?;
    let index = |name: &str| -> Res<String> {
        let line = format!("(export \"{name}\" (func ");
        let at = text.find(&line).ok_or(format!("no `{name}`"))? + line.len();
        Ok(text[at..].split(')').next().unwrap_or_default().to_string())
    };
    let (init, run, step) = (
        index("init_defaults")?,
        index("run_steps")?,
        index("rk4_step")?,
    );
    let added = format!(
        "(func $sum (result f64) (local i32 f64)
            (loop
                (local.set 1 (f64.add (f64.mul (local.get 1) (f64.const 0.999)) (f64.load (local.get 0))))
                (local.set 0 (i32.add (local.get 0) (i32.const 8)))
                (br_if 0 (i32.lt_u (local.get 0) (i32.const 8192))))
            (local.get 1))
        (func $bench (export \"bench\") (param i32 f64) (result f64)
            (call {init})
            (if (i32.eqz (call {run} (local.get 0) (local.get 1))) (then unreachable))
            (call $sum))
        (func (export \"steps_only\") (param i32 f64) (result f64)
            (call {init})
            (loop
                (call {step} (local.get 1))
                (local.set 0 (i32.sub (local.get 0) (i32.const 1)))
                (br_if 0 (local.get 0)))
            (call $sum))
        (func (export \"checksum\") (result f64) (call $sum))"
    );
    let start = checksum.map_or(String::new(), |sum| {
        format!(
            "(func (export \"_start\")
                (if (f64.ne (call $bench (i32.const {steps}) (f64.const {dt})) (f64.const {sum}))
                    (then unreachable)))"
        )
    });
    std::fs::write(
        output,
        wat::parse_str(format!("{}{added}{start})", &text[..end]))?,
    )?;
    Ok(())
}

fn with_wasmi(bytes: &[u8], steps: i32, dt: f64, fuel: bool) -> Res<Times> {
    let mut config = wasmi::Config::default();
    config.consume_fuel(fuel);
    let engine = wasmi::Engine::new(&config);
    let (compile, module) = timed(|| Ok(wasmi::Module::new(&engine, bytes)?))?;
    let mut store = wasmi::Store::new(&engine, ());
    if fuel {
        store.set_fuel(u64::MAX)?;
    }
    let linker = wasmi::Linker::new(&engine);
    let instance = linker.instantiate_and_start(&mut store, &module)?;
    let bench = instance.get_typed_func::<(i32, f64), f64>(&store, "bench")?;
    let only = instance.get_typed_func::<(i32, f64), f64>(&store, "steps_only")?;
    let init = instance.get_typed_func::<(), ()>(&store, "init_defaults")?;
    let step = instance.get_typed_func::<f64, ()>(&store, "rk4_step")?;
    let (run, checksum) = timed(|| Ok(bench.call(&mut store, (steps, dt))?))?;
    let (steps_only, _) = timed(|| Ok(only.call(&mut store, (steps, dt))?))?;
    init.call(&mut store, ())?;
    let (from_host, _) = timed(|| {
        (0..steps).try_for_each(|_| step.call(&mut store, dt))?;
        Ok(())
    })?;
    Ok(Times {
        compile,
        run,
        steps_only,
        from_host,
        checksum,
        ..Times::default()
    })
}

fn with_wasmtime(bytes: &[u8], steps: i32, dt: f64, fuel: bool) -> Res<Times> {
    let mut config = wasmtime::Config::new();
    config.consume_fuel(fuel);
    let engine = wasmtime::Engine::new(&config)?;
    let (compile, module) = timed(|| Ok(wasmtime::Module::new(&engine, bytes)?))?;
    let file = std::env::temp_dir().join(format!("runner-{}.cwasm", std::process::id()));
    let compiled = module.serialize()?;
    std::fs::write(&file, &compiled)?;
    // SAFETY: the file was written by this program a moment ago.
    let (load, module) =
        timed(|| Ok(unsafe { wasmtime::Module::deserialize_file(&engine, &file) }?))?;
    std::fs::remove_file(&file)?;
    let mut store = wasmtime::Store::new(&engine, ());
    if fuel {
        store.set_fuel(u64::MAX)?;
    }
    let instance = wasmtime::Instance::new(&mut store, &module, &[])?;
    let bench = instance.get_typed_func::<(i32, f64), f64>(&mut store, "bench")?;
    let only = instance.get_typed_func::<(i32, f64), f64>(&mut store, "steps_only")?;
    let init = instance.get_typed_func::<(), ()>(&mut store, "init_defaults")?;
    let step = instance.get_typed_func::<f64, ()>(&mut store, "rk4_step")?;
    let (run, checksum) = timed(|| Ok(bench.call(&mut store, (steps, dt))?))?;
    let (steps_only, _) = timed(|| Ok(only.call(&mut store, (steps, dt))?))?;
    init.call(&mut store, ())?;
    let (from_host, _) = timed(|| {
        (0..steps).try_for_each(|_| step.call(&mut store, dt))?;
        Ok(())
    })?;
    Ok(Times {
        compile,
        load,
        run,
        steps_only,
        from_host,
        checksum,
        compiled_bytes: compiled.len(),
    })
}

fn with_wasmer(bytes: &[u8], steps: i32, dt: f64) -> Res<Times> {
    use wasmer::sys::{Cranelift, EngineBuilder};
    let engine: wasmer::Engine = EngineBuilder::new(Cranelift::default()).engine().into();
    let mut store = wasmer::Store::new(engine);
    let (compile, module) = timed(|| Ok(wasmer::Module::new(&store, bytes)?))?;
    let file = std::env::temp_dir().join(format!("runner-{}.wasmu", std::process::id()));
    module.serialize_to_file(&file)?;
    let compiled_bytes = std::fs::metadata(&file)?.len() as usize;
    // SAFETY: the file was written by this program a moment ago.
    let (load, module) =
        timed(|| Ok(unsafe { wasmer::Module::deserialize_from_file(&store, &file) }?))?;
    std::fs::remove_file(&file)?;
    let instance = wasmer::Instance::new(&mut store, &module, &wasmer::imports! {})?;
    let bench = instance
        .exports
        .get_typed_function::<(i32, f64), f64>(&store, "bench")?;
    let only = instance
        .exports
        .get_typed_function::<(i32, f64), f64>(&store, "steps_only")?;
    let init = instance
        .exports
        .get_typed_function::<(), ()>(&store, "init_defaults")?;
    let step = instance
        .exports
        .get_typed_function::<f64, ()>(&store, "rk4_step")?;
    let (run, checksum) = timed(|| Ok(bench.call(&mut store, steps, dt)?))?;
    let (steps_only, _) = timed(|| Ok(only.call(&mut store, steps, dt)?))?;
    init.call(&mut store)?;
    let (from_host, _) = timed(|| {
        (0..steps).try_for_each(|_| step.call(&mut store, dt))?;
        Ok(())
    })?;
    Ok(Times {
        compile,
        load,
        run,
        steps_only,
        from_host,
        checksum,
        compiled_bytes,
    })
}

fn main() -> Res<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    if let ["wrap", input, output, steps, dt, checksum @ ..] = args.as_slice() {
        return wrap(
            input,
            output,
            steps.parse()?,
            dt.parse()?,
            checksum.first().copied(),
        );
    }
    if let ["precompile", file, output] = args.as_slice() {
        let engine = wasmtime::Engine::default();
        return Ok(std::fs::write(
            output,
            engine.precompile_module(&std::fs::read(file)?)?,
        )?);
    }
    if let ["start", file] = args.as_slice() {
        let engine = wasmi::Engine::default();
        let module = wasmi::Module::new(&engine, &std::fs::read(file)?)?;
        let mut store = wasmi::Store::new(&engine, ());
        let instance = wasmi::Linker::new(&engine).instantiate_and_start(&mut store, &module)?;
        return Ok(instance
            .get_typed_func::<(), ()>(&store, "_start")?
            .call(&mut store, ())?);
    }
    let [engine, file, steps, dt] = args.as_slice() else {
        return Err(
            "usage: runner wrap IN OUT STEPS DT [CHECKSUM] | runner ENGINE FILE STEPS DT".into(),
        );
    };
    let (bytes, steps, dt) = (std::fs::read(file)?, steps.parse()?, dt.parse()?);
    let t = match *engine {
        "wasmi" => with_wasmi(&bytes, steps, dt, false)?,
        "wasmi-fuel" => with_wasmi(&bytes, steps, dt, true)?,
        "wasmtime" => with_wasmtime(&bytes, steps, dt, false)?,
        "wasmtime-fuel" => with_wasmtime(&bytes, steps, dt, true)?,
        "wasmer" => with_wasmer(&bytes, steps, dt)?,
        other => return Err(format!("no engine `{other}`").into()),
    };
    println!(
        "{{\"engine\": \"{engine}\", \"compile_ms\": {:.3}, \"load_ms\": {:.3}, \"run_ms\": {:.3}, \"steps_only_ms\": {:.3}, \
         \"from_host_ms\": {:.3}, \"compiled_bytes\": {}, \"checksum\": \"{:?}\"}}",
        t.compile, t.load, t.run, t.steps_only, t.from_host, t.compiled_bytes, t.checksum
    );
    Ok(())
}
