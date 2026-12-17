# Offline network simulator

Build the single HTML file from the rsysdsl repository root.

```sh
rustup target add wasm32-unknown-unknown
python3 scripts/build-network-browser.py /tmp/network-browser.html
```

Open `/tmp/network-browser.html` directly in a browser. It starts with four
switches in a line. Use the controls to choose a switch count, topology,
sensor count and ECU count, and rerun the simulation. The ring topology
requires at least three switches.

The file embeds the compiled Rust simulator. A browser worker runs the model
builder, SysML elaboration, and timed simulation, then renders the existing
rsysdsl viewer with topology, link utilization, queues, and clock state.
The generated file needs no web server or external assets. The build uses only
the public repository.

The browser example uses the generic network builder and its supported topology parameters.
