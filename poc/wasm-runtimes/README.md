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

Measured before whole-number powers became multiplications (see below); that changes no ranking.

In the sandbox (4 CPUs, Intel Xeon 2.1 GHz), the best of 5. Expect differences under 15 % to be noise.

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

On GitHub (`ubuntu-latest`, AMD EPYC 9V74, the best of 3):

| Whole process | Compile | File | 1 step | 6,000 steps | 60,000 steps |
|---|---|---|---|---|---|
| wasmi (interpreter) | - | - | 4 ms | 541 ms | 5.39 s |
| wasmtime run (compiles each time) | - | - | 52 ms | 118 ms | 0.62 s |
| wasmtime compile | 51 ms | 0.3 MB | 6 ms | 65 ms | 0.57 s |
| wasmer compile --cranelift | 47 ms | 0.4 MB | 14 ms | 72 ms | 0.53 s |
| wasmer 6 create-exe | 3545 ms | 61.7 MB | 5 ms | 65 ms | 0.57 s |
| own program with the compiled model inside (wasmtime) | 523 ms | 1.4 MB | 2 ms | 60 ms | 0.56 s |
| wasm2c, then the C compiler | 2386 ms | 0.2 MB | 1 ms | 63 ms | 0.60 s |
| node (V8, as in a browser) | - | - | 33 ms | 106 ms | 0.55 s |

| Engine as a library | Compile | Load the compiled | per step | without limits | called for each step |
|---|---|---|---|---|---|
| wasmi | 0.7 ms | - | 93.51 µs | 41.21 µs | 41.85 µs |
| wasmi-fuel | 0.7 ms | - | 99.01 µs | 45.06 µs | 45.56 µs |
| wasmtime | 41.7 ms | 0.15 ms | 10.18 µs | 6.12 µs | 6.14 µs |
| wasmtime-fuel | 54.2 ms | 0.15 ms | 19.64 µs | 16.16 µs | 16.23 µs |
| wasmer | 29.7 ms | 0.26 ms | 9.20 µs | 5.60 µs | 5.74 µs |

What an engine adds to a program that has it inside (sandbox, 4 jobs):

| | Program | Libraries | Build from nothing |
|---|---|---|---|
| wasmi | 2.7 MB | 15 | 19 s |
| wasmtime with its compiler | 11.7 MB | 90 | 166 s |

## What it says

- All that make machine code are equally fast. The interpreter is about 9 times slower, but starts at once: for this
  model it wins below some 600 steps.
- A call from the host for each step costs nothing that one can see.
- **`wasmer create-exe` is a dead end.** 6.1.0 is the last release with it: 7.0 switched it off, 7.4 removed it. In 6.1.0
  its programs start only a module that imports something of WASI (ours import nothing), its file names may have letters
  only, and for functions like ours it calls a name that its library lacks (`probestack.S` adds it).
- Our own code decides as much as the engine. A third of the run was `pow(x, 4.0)`. Since these measurements the compiler
  writes whole-number powers as multiplications, with the same results to the last bit:

  | µs per step (sandbox) | before | after |
  |---|---|---|
  | wasmtime | 7.5 | 4.6 |
  | wasmtime, without limits | 5.5 | 2.6 |
  | wasmi with fuel, as `asysdsl run` | 74.7 | 54.0 |

## Which one for what

| Use | Best |
|---|---|
| An agent's loop: change, compile, a short run | wasmi, as today |
| Long runs, many variants | wasmtime as a library; compile once, run often |
| A program to hand over | wasmtime's compiled model inside a small Rust program |
| The smallest program, or a computer without Rust | wasm2c and a C compiler |

## Run it

```sh
cargo build --release --manifest-path runner/Cargo.toml
python3 gen_model.py > pack.msysml
asysdsl emit-wasm pack.msysml -o pack.wasm --no-stdlib
RUNNER=runner/target/release/runner python3 bench.py pack.wasm --quick
```

The tools (wasmtime, wasmer, wasmer 6.1.0, wasm2c, node) are taken from `PATH` or from variables; `bench.py` names them,
and says which it did not find. The workflow shows where to get them.
