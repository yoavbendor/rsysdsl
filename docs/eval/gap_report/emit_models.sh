#!/bin/bash
# Emit every finished loop model to models/<id>/model.sysml. Each crate builds in its own target dir
# (a shared one reuses the first crate's binary: the crates share a package and bin name), removed afterwards.
for d in /home/user/work/models/{ap_dm,ap_wk,ap_wr,os_dm,os_wk}*; do
  id=$(basename $d); bin=$(grep -A1 '\[\[bin\]\]' $d/Cargo.toml | sed -n 's/name *= *"\(.*\)"/\1/p' | head -1)
  rm -f $d/model.sysml
  (cd $d && CARGO_TARGET_DIR=/home/user/work/target_emit cargo run -q --offline --bin "$bin" -- -o model.sysml --omit-std) \
    > /home/user/work/emit_$id.log 2>&1 && echo "ok $id" || echo "FAIL $id"
  rm -rf /home/user/work/target_emit/debug/emit-* /home/user/work/target_emit/debug/.fingerprint/apollo* /home/user/work/target_emit/debug/.fingerprint/oresat* /home/user/work/target_emit/debug/deps/emit* /home/user/work/target_emit/debug/deps/libapollo* /home/user/work/target_emit/debug/deps/liboresat* /home/user/work/target_emit/debug/deps/apollo* /home/user/work/target_emit/debug/deps/oresat*
done
md5sum /home/user/work/models/*/model.sysml
