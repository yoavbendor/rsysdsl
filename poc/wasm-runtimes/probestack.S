/* wasmer 6.1.0 `create-exe` calls this name in functions with much on the stack, but its library does not have it.
   What it means is there under another name. Weak, so a library that does have it wins. */
    .text
    .weak wasmer_vm_probestack
wasmer_vm_probestack:
    jmp __rust_probestack
    .section .note.GNU-stack,"",@progbits
