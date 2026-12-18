//! A model binary for `rsysdsl net-watch`: builds Baseline8 and prints its watch report.
//! `RSYSDSL_NET_WATCH_SHORT_S` sets the short run (default 1 s).
fn main() {
    sysml_net::watch::emit(&sysml_net::net::reference::baseline8());
}
