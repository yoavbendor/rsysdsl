#!/usr/bin/env python3
"""Compares ways to run a compiled model on the host: bench.py MODEL.wasm [--quick]

Finds the tools in PATH, or as WASMTIME, WASMER, WASMER6 (6.1.0, the last with `create-exe`), LIBWASMER6 (its
libwasmer.a), WASM2C, CC, RUNNER and NODE. What is missing is left out, and said. Every way has to give the same result to the last bit, or the script fails.
"""
import json
import os
import platform
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
DT = "0.1"
QUICK = "--quick" in sys.argv
REPEAT = 3 if QUICK else 5
SHORT, MEDIUM, LONG = 1, 6_000, 60_000 if QUICK else 200_000
NODE = ("const m=new WebAssembly.Instance(new WebAssembly.Module(require('fs').readFileSync(process.argv[1])));"
        "m.exports._start()")


def tool(name: str) -> str | None:
    return os.environ.get(name.upper()) or shutil.which(name)


def seconds(command: list, repeat: int = REPEAT) -> float:
    """The median time of the whole process."""
    times = []
    for _ in range(repeat):
        start = time.perf_counter()
        done = subprocess.run(list(map(str, command)), capture_output=True, text=True)
        times.append(time.perf_counter() - start)
        if done.returncode:
            sys.exit(f"{' '.join(map(str, command))}\nexit {done.returncode}\n{done.stderr[-1500:]}{done.stdout[-500:]}")
    return statistics.median(times)


def memory_mb(command: list) -> float:
    """The most memory that the process held, measured in a process of its own."""
    code = ("import resource,subprocess,sys;subprocess.run(sys.argv[1:],stdout=subprocess.DEVNULL,"
            "stderr=subprocess.DEVNULL);print(resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss)")
    out = subprocess.run([sys.executable, "-c", code, *map(str, command)], capture_output=True, text=True)
    return int(out.stdout) / 1024


def ways(folder: Path) -> list:
    """(name, the compile command or None, the file it makes, the run command), for a file `x-STEPS.wasm`."""
    wasmtime, wasmer, node, runner = map(tool, ("wasmtime", "wasmer", "node", "runner"))
    wasmer6, library, wasm2c = tool("wasmer6"), os.environ.get("LIBWASMER6"), tool("wasm2c")
    cc, found = os.environ.get("CC", "cc"), []
    wasm = lambda steps: folder / f"x-{steps}.wasm"
    made = lambda steps, end: folder / f"x-{steps}.{end}"
    if runner:
        found.append(("wasmi (interpreter)", None, None, lambda s: [runner, "start", wasm(s)]))
    if wasmtime:
        found.append(("wasmtime run (compiles each time)", None, None, lambda s: [wasmtime, "run", "-C", "cache=n", wasm(s)]))
        found.append(("wasmtime compile", lambda s: [wasmtime, "compile", wasm(s), "-o", made(s, "cwasm")], "cwasm",
                      lambda s: [wasmtime, "run", "--allow-precompiled", made(s, "cwasm")]))
    if wasmer:
        found.append(("wasmer compile --cranelift", lambda s: [wasmer, "compile", "--cranelift", wasm(s), "-o", made(s, "wasmu")],
                      "wasmu", lambda s: [wasmer, "run", made(s, "wasmu")]))
    if wasmer6 and library:
        found.append(("wasmer 6 create-exe", lambda s: [
            wasmer6, "create-exe", "--cranelift", wasm(s), "-o", made(s, "exe"), "--library-path", library,
            "--use-system-linker"], "exe", lambda s: [made(s, "exe")]))
    if wasmtime:
        target = os.environ.get("STANDALONE_TARGET", HERE / "standalone/target")
        found.append(("own program with the compiled model inside (wasmtime)", lambda s: ["sh", "-ec", (
            f"{wasmtime} compile {wasm(s)} -o {made(s, 'inside')}; MODEL={made(s, 'inside')} cargo build -q --release "
            f"--manifest-path {HERE}/standalone/Cargo.toml --target-dir {target}; "
            f"cp {target}/release/standalone {made(s, 'own')}")], "own", lambda s: [made(s, "own")]))
    if wasm2c:
        found.append(("wasm2c, then the C compiler", lambda s: ["sh", "-ec", (
            f"cd {folder}; {wasm2c} {wasm(s)} -n sim -o sim.c; "
            f"{cc} -O2 -ffp-contract=off -w -I. {HERE}/main.c sim.c -o {made(s, 'c')} -lwasm-rt-impl -lm")],
            "c", lambda s: [made(s, "c")]))
    if node:
        found.append(("node (V8, as in a browser)", None, None, lambda s: [node, "-e", NODE, wasm(s)]))
    return found


def in_process(runner: str, module: Path) -> str:
    """The engines as libraries inside one program: only this shows what the machine code itself does."""
    rows = ["| Engine as a library | Compile | Load the compiled | per step | without limits | called for each step |",
            "|---|---|---|---|---|---|"]
    sums = set()
    for engine in ("wasmi", "wasmi-fuel", "wasmtime", "wasmtime-fuel", "wasmer"):
        runs = [json.loads(subprocess.run([runner, engine, module, str(MEDIUM), DT], capture_output=True, text=True,
                                          check=True).stdout) for _ in range(REPEAT)]
        mid = lambda key: statistics.median(r[key] for r in runs)
        each = lambda key: f"{mid(key) / MEDIUM * 1e3:.2f} µs"
        sums.update(r["checksum"] for r in runs)
        load = f"{mid('load_ms'):.2f} ms" if mid("load_ms") else "-"
        rows.append(f"| {engine} | {mid('compile_ms'):.1f} ms | {load} | {each('run_ms')} | {each('steps_only_ms')} | "
                    f"{each('from_host_ms')} |")
    if len(sums) != 1:
        sys.exit(f"the engines disagree: {sums}")
    return "\n".join(rows)


def main() -> None:
    model, runner = sys.argv[1], tool("runner")
    if not runner:
        sys.exit("needs the runner: cargo build --release --manifest-path runner/Cargo.toml")
    with tempfile.TemporaryDirectory() as name:
        folder = Path(name)
        for steps in (SHORT, MEDIUM, LONG):
            plain = folder / "plain.wasm"
            subprocess.run([runner, "wrap", model, plain, str(steps), DT], check=True)
            # wasmtime tells the result; from there on every way has to reach the same.
            out = subprocess.run([runner, "wasmtime", plain, str(steps), DT], check=True, capture_output=True, text=True)
            total = json.loads(out.stdout)["checksum"]
            subprocess.run([runner, "wrap", model, folder / f"x-{steps}.wasm", str(steps), DT, total], check=True)
        print(f"{platform.machine()}, {os.cpu_count()} CPUs, {Path(model).stat().st_size / 1024:.0f} KB of WebAssembly, "
              f"steps of {DT} s; medians of {REPEAT}\n")
        print(f"| Whole process | Compile | File | {SHORT} step | {MEDIUM:,} steps | {LONG:,} steps | Memory |")
        print("|---|---|---|---|---|---|---|")
        for way, compiling, end, running in ways(folder):
            compile_time, size = "-", "-"
            if compiling:
                seconds(compiling(SHORT), 1)  # the first build of a program compiles the libraries too
                compile_time = f"{seconds(compiling(LONG)) * 1e3:.0f} ms"
                size = f"{(folder / f'x-{LONG}.{end}').stat().st_size / 1e6:.1f} MB"
                seconds(compiling(MEDIUM), 1)
            slow = 1 if "wasmi" in way else 3
            cells = [f"{seconds(running(SHORT)) * 1e3:.0f} ms", f"{seconds(running(MEDIUM)) * 1e3:.0f} ms",
                     f"{seconds(running(LONG), slow):.2f} s", f"{memory_mb(running(MEDIUM)):.0f} MB"]
            print(f"| {way} | {compile_time} | {size} | " + " | ".join(cells) + " |", flush=True)
        missing = [t for t in ("wasmtime", "wasmer", "wasmer6", "wasm2c", "node") if not tool(t)]
        print(f"\nNot found: {', '.join(missing)}\n" if missing else "")
        subprocess.run([runner, "wrap", model, folder / "plain.wasm", str(MEDIUM), DT], check=True)
        print(in_process(runner, folder / "plain.wasm"))


if __name__ == "__main__":
    main()
