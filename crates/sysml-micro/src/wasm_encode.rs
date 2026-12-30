//! Zero-dependency WebAssembly 1.0 MVP binary encoder.
//!
//! Emits compact, valid `.wasm` modules directly in memory (sub-millisecond, zero LLVM, zero `rustc`).

/// WASM value types used by the behavioral JIT.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValType {
    I32,
    F64,
}

impl ValType {
    fn byte(self) -> u8 {
        match self {
            ValType::I32 => 0x7F,
            ValType::F64 => 0x7C,
        }
    }
}

/// Function signature `(params) -> results`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FuncType {
    pub params: Vec<ValType>,
    pub results: Vec<ValType>,
}

/// Helper to build a single WASM function body byte stream.
#[derive(Default)]
pub struct Body {
    locals: Vec<(u32, ValType)>,
    code: Vec<u8>,
}

impl Body {
    pub fn add_local(&mut self, count: u32, ty: ValType) {
        if count > 0 {
            self.locals.push((count, ty));
        }
    }

    pub fn i32_const(&mut self, v: i32) {
        self.code.push(0x41);
        push_sleb128(&mut self.code, v as i64);
    }

    pub fn f64_const(&mut self, v: f64) {
        self.code.push(0x44);
        self.code.extend_from_slice(&v.to_le_bytes());
    }

    pub fn local_get(&mut self, idx: u32) {
        self.code.push(0x20);
        push_uleb128(&mut self.code, idx);
    }

    pub fn local_set(&mut self, idx: u32) {
        self.code.push(0x21);
        push_uleb128(&mut self.code, idx);
    }

    pub fn local_tee(&mut self, idx: u32) {
        self.code.push(0x22);
        push_uleb128(&mut self.code, idx);
    }

    pub fn drop_op(&mut self) {
        self.code.push(0x1A);
    }

    pub fn i32_load(&mut self, offset: u32) {
        self.code.push(0x28);
        push_uleb128(&mut self.code, 2); // align 4
        push_uleb128(&mut self.code, offset);
    }

    pub fn i32_store(&mut self, offset: u32) {
        self.code.push(0x36);
        push_uleb128(&mut self.code, 2); // align 4
        push_uleb128(&mut self.code, offset);
    }

    pub fn f64_load(&mut self, offset: u32) {
        self.code.push(0x2B);
        push_uleb128(&mut self.code, 3); // align 8
        push_uleb128(&mut self.code, offset);
    }

    pub fn f64_store(&mut self, offset: u32) {
        self.code.push(0x39);
        push_uleb128(&mut self.code, 3); // align 8
        push_uleb128(&mut self.code, offset);
    }

    pub fn call(&mut self, func_idx: u32) {
        self.code.push(0x10);
        push_uleb128(&mut self.code, func_idx);
    }

    pub fn if_f64(&mut self) {
        self.code.push(0x04);
        self.code.push(ValType::F64.byte());
    }

    pub fn if_void(&mut self) {
        self.code.push(0x04);
        self.code.push(0x40);
    }

    pub fn else_op(&mut self) {
        self.code.push(0x05);
    }

    pub fn block_void(&mut self) {
        self.code.push(0x02);
        self.code.push(0x40);
    }

    pub fn loop_void(&mut self) {
        self.code.push(0x03);
        self.code.push(0x40);
    }

    pub fn br(&mut self, depth: u32) {
        self.code.push(0x0C);
        push_uleb128(&mut self.code, depth);
    }

    pub fn br_if(&mut self, depth: u32) {
        self.code.push(0x0D);
        push_uleb128(&mut self.code, depth);
    }

    pub fn end(&mut self) {
        self.code.push(0x0B);
    }

    pub fn ret(&mut self) {
        self.code.push(0x0F);
    }

    pub fn f64_abs(&mut self) {
        self.code.push(0x99);
    }
    pub fn f64_neg(&mut self) {
        self.code.push(0x9A);
    }
    pub fn f64_ceil(&mut self) {
        self.code.push(0x9B);
    }
    pub fn f64_floor(&mut self) {
        self.code.push(0x9C);
    }
    pub fn f64_trunc(&mut self) {
        self.code.push(0x9D);
    }
    pub fn f64_nearest(&mut self) {
        self.code.push(0x9E);
    }
    pub fn f64_sqrt(&mut self) {
        self.code.push(0x9F);
    }
    pub fn f64_add(&mut self) {
        self.code.push(0xA0);
    }
    pub fn f64_sub(&mut self) {
        self.code.push(0xA1);
    }
    pub fn f64_mul(&mut self) {
        self.code.push(0xA2);
    }
    pub fn f64_div(&mut self) {
        self.code.push(0xA3);
    }
    pub fn f64_min(&mut self) {
        self.code.push(0xA4);
    }
    pub fn f64_max(&mut self) {
        self.code.push(0xA5);
    }
    pub fn f64_copysign(&mut self) {
        self.code.push(0xA6);
    }
    pub fn f64_eq(&mut self) {
        self.code.push(0x61);
    }
    pub fn f64_lt(&mut self) {
        self.code.push(0x63);
    }
    pub fn f64_gt(&mut self) {
        self.code.push(0x64);
    }
    pub fn f64_le(&mut self) {
        self.code.push(0x65);
    }
    pub fn f64_ge(&mut self) {
        self.code.push(0x66);
    }
    pub fn i32_trunc_f64_s(&mut self) {
        self.code.push(0xAA);
    }
    pub fn f64_convert_i32_s(&mut self) {
        self.code.push(0xB7);
    }
    pub fn i32_eqz(&mut self) {
        self.code.push(0x45);
    }
    pub fn i32_eq(&mut self) {
        self.code.push(0x46);
    }
    pub fn i32_lt_s(&mut self) {
        self.code.push(0x48);
    }
    pub fn i32_le_s(&mut self) {
        self.code.push(0x4C);
    }
    pub fn i32_add(&mut self) {
        self.code.push(0x6A);
    }
    pub fn i32_sub(&mut self) {
        self.code.push(0x6B);
    }
    pub fn i32_div_s(&mut self) {
        self.code.push(0x6D);
    }
    pub fn i32_and(&mut self) {
        self.code.push(0x71);
    }
    pub fn i32_or(&mut self) {
        self.code.push(0x72);
    }

    fn encode(mut self) -> Vec<u8> {
        self.code.push(0x0B); // function end
        let mut inner = Vec::new();
        push_uleb128(&mut inner, self.locals.len() as u32);
        for (count, ty) in self.locals {
            push_uleb128(&mut inner, count);
            inner.push(ty.byte());
        }
        inner.extend_from_slice(&self.code);
        let mut out = Vec::new();
        push_uleb128(&mut out, inner.len() as u32);
        out.extend_from_slice(&inner);
        out
    }
}

/// Complete WASM module builder producing MVP binary bytes.
pub struct WasmModule {
    types: Vec<FuncType>,
    funcs: Vec<(u32, Body)>,
    exports: Vec<(String, u8, u32)>,
    memory_pages: u32,
}

impl WasmModule {
    pub fn new(memory_pages: u32) -> Self {
        Self {
            types: Vec::new(),
            funcs: Vec::new(),
            exports: vec![("memory".into(), 0x02, 0)],
            memory_pages,
        }
    }

    pub fn intern_type(&mut self, sig: FuncType) -> u32 {
        if let Some(pos) = self.types.iter().position(|t| t == &sig) {
            return pos as u32;
        }
        self.types.push(sig);
        (self.types.len() - 1) as u32
    }

    pub fn add_func(&mut self, type_idx: u32, body: Body, export_name: Option<&str>) -> u32 {
        let idx = self.funcs.len() as u32;
        self.funcs.push((type_idx, body));
        if let Some(name) = export_name {
            self.exports.push((name.to_string(), 0x00, idx));
        }
        idx
    }

    pub fn reserve_func(&mut self, type_idx: u32, export_name: Option<&str>) -> u32 {
        self.add_func(type_idx, Body::default(), export_name)
    }

    pub fn set_func_body(&mut self, idx: u32, body: Body) {
        self.funcs[idx as usize].1 = body;
    }

    pub fn finish(self) -> Vec<u8> {
        let mut out = vec![0x00, b'a', b's', b'm', 0x01, 0x00, 0x00, 0x00];
        push_section(&mut out, 1, encode_types(&self.types));
        push_section(&mut out, 3, encode_func_types(&self.funcs));
        push_section(&mut out, 5, encode_memory(self.memory_pages));
        push_section(&mut out, 7, encode_exports(&self.exports));
        push_section(&mut out, 10, encode_codes(self.funcs));
        out
    }
}

fn push_section(out: &mut Vec<u8>, id: u8, payload: Vec<u8>) {
    out.push(id);
    push_uleb128(out, payload.len() as u32);
    out.extend_from_slice(&payload);
}

fn encode_types(types: &[FuncType]) -> Vec<u8> {
    let mut b = Vec::new();
    push_uleb128(&mut b, types.len() as u32);
    for t in types {
        b.push(0x60);
        push_uleb128(&mut b, t.params.len() as u32);
        for p in &t.params {
            b.push(p.byte());
        }
        push_uleb128(&mut b, t.results.len() as u32);
        for r in &t.results {
            b.push(r.byte());
        }
    }
    b
}

fn encode_func_types(funcs: &[(u32, Body)]) -> Vec<u8> {
    let mut b = Vec::new();
    push_uleb128(&mut b, funcs.len() as u32);
    for (ti, _) in funcs {
        push_uleb128(&mut b, *ti);
    }
    b
}

fn encode_memory(pages: u32) -> Vec<u8> {
    let mut b = Vec::new();
    push_uleb128(&mut b, 1);
    b.push(0x00); // min only
    push_uleb128(&mut b, pages);
    b
}

fn encode_exports(exports: &[(String, u8, u32)]) -> Vec<u8> {
    let mut b = Vec::new();
    push_uleb128(&mut b, exports.len() as u32);
    for (name, kind, idx) in exports {
        push_uleb128(&mut b, name.len() as u32);
        b.extend_from_slice(name.as_bytes());
        b.push(*kind);
        push_uleb128(&mut b, *idx);
    }
    b
}

fn encode_codes(funcs: Vec<(u32, Body)>) -> Vec<u8> {
    let mut b = Vec::new();
    push_uleb128(&mut b, funcs.len() as u32);
    for (_, body) in funcs {
        b.extend_from_slice(&body.encode());
    }
    b
}

fn push_uleb128(out: &mut Vec<u8>, mut val: u32) {
    loop {
        let mut byte = (val & 0x7F) as u8;
        val >>= 7;
        if val != 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if val == 0 {
            break;
        }
    }
}

fn push_sleb128(out: &mut Vec<u8>, mut val: i64) {
    loop {
        let byte = (val & 0x7F) as u8;
        val >>= 7;
        let done = (val == 0 && (byte & 0x40) == 0) || (val == -1 && (byte & 0x40) != 0);
        if done {
            out.push(byte);
            break;
        }
        out.push(byte | 0x80);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The examples of the standard of DWARF, which WebAssembly has the encoding from.
    #[test]
    fn a_whole_number_is_as_long_as_it_has_to_be() {
        let of = |n: i64| {
            let mut out = Vec::new();
            push_sleb128(&mut out, n);
            out
        };
        assert_eq!(of(0), [0]);
        assert_eq!((of(2), of(-2)), (vec![2], vec![0x7e]));
        assert_eq!((of(63), of(-64)), (vec![0x3f], vec![0x40]));
        assert_eq!((of(64), of(-65)), (vec![0xc0, 0], vec![0xbf, 0x7f]));
        assert_eq!((of(127), of(-127)), (vec![0xff, 0], vec![0x81, 0x7f]));
        assert_eq!((of(128), of(-128)), (vec![0x80, 1], vec![0x80, 0x7f]));
        assert_eq!((of(129), of(-129)), (vec![0x81, 1], vec![0xff, 0x7e]));
    }
}
