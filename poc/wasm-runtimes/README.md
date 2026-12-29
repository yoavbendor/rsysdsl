# Which way to run a compiled model on the host? (POC)

`asysdsl emit-wasm` turns a model into WebAssembly. This folder compares ways to run that on a computer, without a
browser, at full speed. Nothing else in the repository depends on it.

**The model** (`gen_model.py`): a tree of 50 heated modules. Each has its own two laws (temperature with conduction and
radiation, energy), a controller with four modes, timers and thresholds, and a limit. Each is warmed by the modules that
it holds and adds their power to its own. That makes 801 values, 100 of them integrated (Runge-Kutta, 4 evaluations a
step), and 51 limits checked in each step.

**The proof that all do the same:** each program compares its result with the expected one, to the last bit, and fails
when it differs.

## Results

In the sandbox (4 CPUs, Intel Xeon 2.1 GHz), the best of 5. Expect differences under 15 % to be noise.
GitHub's numbers are in the summary of each run of the workflow `wasm runtimes (POC)`.

| Whole process | Compile | File | 1 step | 6,000 steps | 200,000 steps |
|---|---|---|---|---|---|
| wasmi (interpreter) | - | - | 4 ms | 407 ms | 13.44 s |
| wasmtime run (compiles each time) | - | - | 41 ms | 88 ms | 1.54 s |
| wasmtime compile | 40 ms | 0.3 MB | 3 ms | 54 ms | 1.52 s |
| wasmer compile --cranelift | 41 ms | 0.4 MB | 6 ms | 49 ms | 1.43 s |
| wasmer 6 create-exe | 1525 ms | 55.7 MB | 4 ms | 60 ms | 1.75 s |
| own program with the compiled model inside (wasmtime) | 688 ms | 1.4 MB | 2 ms | 50 ms | 1.59 s |
| wasm2c, then the C compiler | 2798 ms | 0.2 MB | 1 ms | 49 ms | 1.54 s |
| node (V8, as in a browser) | - | - | 28 ms | 81 ms | 1.53 s |

| Engine as a library | Compile | Load the compiled | per step | without limits | called for each step |
|---|---|---|---|---|---|
| wasmi | 0.8 ms | - | 68.83 µs | 34.78 µs | 34.90 µs |
| wasmi-fuel | 0.7 ms | - | 75.55 µs | 40.71 µs | 41.06 µs |
| wasmtime | 37.8 ms | 0.13 ms | 7.95 µs | 5.85 µs | 5.88 µs |
| wasmtime-fuel | 47.3 ms | 0.13 ms | 10.18 µs | 7.89 µs | 7.91 µs |
| wasmer | 27.3 ms | 0.31 ms | 7.38 µs | 5.26 µs | 5.33 µs |

## What it says

- All that make machine code are equally fast. The interpreter is about 9 times slower, but starts at once: for this
  model it wins below some 600 steps.
- A call from the host for each step costs nothing that one can see.
- **`wasmer create-exe` is a dead end.** 6.1.0 is the last release with it: 7.0 switched it off, 7.4 removed it. In 6.1.0
  its programs start only a module that imports something of WASI (ours import nothing), its file names may have letters
  only, and for functions like ours it calls a name that its library lacks (`probestack.S` adds it).
- Our own code decides more than the engine: with `x * x * x * x` in place of `pow(x, 4.0)` in the model, a step on
  wasmtime takes 3.9 µs in place of 7.6, with the same result to the last bit.

## Run it

```sh
cargo build --release --manifest-path runner/Cargo.toml
python3 gen_model.py > pack.msysml
asysdsl emit-wasm pack.msysml -o pack.wasm --no-stdlib
RUNNER=runner/target/release/runner python3 bench.py pack.wasm --quick
```

The tools (wasmtime, wasmer, wasmer 6.1.0, wasm2c, node) are taken from `PATH` or from variables; `bench.py` names them,
and says which it did not find. The workflow shows where to get them.
