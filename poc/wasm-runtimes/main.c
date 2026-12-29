/* Starts a model that `wasm2c -n sim` translated to C. */
#include "sim.h"

int main(void) {
  w2c_sim sim;
  wasm_rt_init();
  wasm2c_sim_instantiate(&sim);
  w2c_sim_0x5Fstart(&sim);
  wasm2c_sim_free(&sim);
  wasm_rt_free();
  return 0;
}
