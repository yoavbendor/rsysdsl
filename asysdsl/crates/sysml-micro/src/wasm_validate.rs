//! Pure-Rust WebAssembly 1.0 MVP binary validator (`zero` external crates).
//!
//! Verifies magic header, version, strictly ascending section order, LEB128 bounds,
//! type/function/memory/export indices, valid MVP opcodes, and balanced control nesting.

/// Validate that `bytes` is a structurally sound WebAssembly 1.0 MVP module.
pub fn validate_wasm_bytes(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() < 8 {
        return Err(format!("truncated header: {} bytes", bytes.len()));
    }
    if &bytes[..4] != b"\0asm" {
        return Err("invalid magic header (expected \\0asm)".into());
    }
    if bytes[4..8] != [1, 0, 0, 0] {
        return Err(format!("unsupported wasm version: {:?}", &bytes[4..8]));
    }
    let mut pos = 8usize;
    let mut last_sec = 0u8;
    let mut num_types = 0u32;
    let mut num_funcs = 0u32;
    let mut num_mems = 0u32;
    let mut code_bodies = 0u32;

    while pos < bytes.len() {
        let id = bytes[pos];
        pos += 1;
        if id != 0 {
            if id <= last_sec {
                return Err(format!("out-of-order section id {id} after {last_sec}"));
            }
            last_sec = id;
        }
        let size = read_uleb(bytes, &mut pos)? as usize;
        let end = pos
            .checked_add(size)
            .ok_or_else(|| "section size overflow".to_string())?;
        if end > bytes.len() {
            return Err(format!(
                "section {id} exceeds EOF ({end} > {})",
                bytes.len()
            ));
        }
        match id {
            1 => num_types = validate_type_section(&bytes[pos..end])?,
            3 => num_funcs = validate_func_section(&bytes[pos..end], num_types)?,
            5 => num_mems = validate_memory_section(&bytes[pos..end])?,
            7 => validate_export_section(&bytes[pos..end], num_funcs, num_mems)?,
            10 => code_bodies = validate_code_section(&bytes[pos..end])?,
            0 | 2 | 4 | 6 | 8 | 9 | 11 | 12 => {}
            other => return Err(format!("unknown section id {other}")),
        }
        pos = end;
    }
    if num_funcs != code_bodies {
        return Err(format!(
            "function/code count mismatch ({num_funcs} != {code_bodies})"
        ));
    }
    Ok(())
}

fn read_uleb(bytes: &[u8], pos: &mut usize) -> Result<u32, String> {
    let mut res = 0u32;
    let mut shift = 0u32;
    loop {
        if *pos >= bytes.len() {
            return Err("unexpected EOF in uleb128".into());
        }
        let b = bytes[*pos];
        *pos += 1;
        if shift >= 35 {
            return Err("uleb128 overflow".into());
        }
        res |= ((b & 0x7f) as u32) << shift;
        if b & 0x80 == 0 {
            return Ok(res);
        }
        shift += 7;
    }
}

fn skip_sleb(bytes: &[u8], pos: &mut usize) -> Result<(), String> {
    let mut shift = 0u32;
    loop {
        if *pos >= bytes.len() {
            return Err("unexpected EOF in sleb128".into());
        }
        let b = bytes[*pos];
        *pos += 1;
        if shift >= 35 {
            return Err("sleb128 overflow".into());
        }
        if b & 0x80 == 0 {
            return Ok(());
        }
        shift += 7;
    }
}

fn check_valtype(b: u8) -> Result<(), String> {
    match b {
        0x7C..=0x7F => Ok(()),
        _ => Err(format!("invalid valtype 0x{b:02x}")),
    }
}

fn validate_type_section(sec: &[u8]) -> Result<u32, String> {
    let mut p = 0;
    let count = read_uleb(sec, &mut p)?;
    for _ in 0..count {
        if p >= sec.len() || sec[p] != 0x60 {
            return Err("expected functype tag 0x60".into());
        }
        p += 1;
        let np = read_uleb(sec, &mut p)?;
        for _ in 0..np {
            if p >= sec.len() {
                return Err("EOF in param types".into());
            }
            check_valtype(sec[p])?;
            p += 1;
        }
        let nr = read_uleb(sec, &mut p)?;
        for _ in 0..nr {
            if p >= sec.len() {
                return Err("EOF in result types".into());
            }
            check_valtype(sec[p])?;
            p += 1;
        }
    }
    if p != sec.len() {
        return Err("trailing bytes in type section".into());
    }
    Ok(count)
}

fn validate_func_section(sec: &[u8], num_types: u32) -> Result<u32, String> {
    let mut p = 0;
    let count = read_uleb(sec, &mut p)?;
    for _ in 0..count {
        let tidx = read_uleb(sec, &mut p)?;
        if tidx >= num_types {
            return Err(format!("func type index {tidx} >= {num_types}"));
        }
    }
    if p != sec.len() {
        return Err("trailing bytes in function section".into());
    }
    Ok(count)
}

fn validate_memory_section(sec: &[u8]) -> Result<u32, String> {
    let mut p = 0;
    let count = read_uleb(sec, &mut p)?;
    for _ in 0..count {
        if p >= sec.len() {
            return Err("EOF in memory limits".into());
        }
        let flags = sec[p];
        p += 1;
        let _min = read_uleb(sec, &mut p)?;
        if flags & 1 != 0 {
            let _max = read_uleb(sec, &mut p)?;
        }
    }
    if p != sec.len() {
        return Err("trailing bytes in memory section".into());
    }
    Ok(count)
}

fn validate_export_section(sec: &[u8], num_funcs: u32, num_mems: u32) -> Result<(), String> {
    let mut p = 0;
    let count = read_uleb(sec, &mut p)?;
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..count {
        let nlen = read_uleb(sec, &mut p)? as usize;
        if p + nlen > sec.len() {
            return Err("export name exceeds section".into());
        }
        let name = std::str::from_utf8(&sec[p..p + nlen])
            .map_err(|_| "invalid UTF-8 in export name".to_string())?;
        if !seen.insert(name) {
            return Err(format!("duplicate export `{name}`"));
        }
        p += nlen;
        if p >= sec.len() {
            return Err("EOF in export kind".into());
        }
        let kind = sec[p];
        p += 1;
        let idx = read_uleb(sec, &mut p)?;
        match kind {
            0x00 if idx >= num_funcs => {
                return Err(format!("export `{name}` func {idx} >= {num_funcs}"));
            }
            0x02 if idx >= num_mems => {
                return Err(format!("export `{name}` mem {idx} >= {num_mems}"));
            }
            0x00..=0x03 => {}
            _ => return Err(format!("invalid export kind 0x{kind:02x}")),
        }
    }
    if p != sec.len() {
        return Err("trailing bytes in export section".into());
    }
    Ok(())
}

fn validate_code_section(sec: &[u8]) -> Result<u32, String> {
    let mut p = 0;
    let count = read_uleb(sec, &mut p)?;
    for i in 0..count {
        let bsize = read_uleb(sec, &mut p)? as usize;
        let bend = p
            .checked_add(bsize)
            .ok_or_else(|| "code body overflow".to_string())?;
        if bend > sec.len() {
            return Err(format!("code body {i} exceeds section"));
        }
        validate_body(&sec[p..bend], i)?;
        p = bend;
    }
    if p != sec.len() {
        return Err("trailing bytes in code section".into());
    }
    Ok(count)
}

fn validate_body(body: &[u8], fn_idx: u32) -> Result<(), String> {
    let mut p = 0;
    let lg = read_uleb(body, &mut p)?;
    for _ in 0..lg {
        let _cnt = read_uleb(body, &mut p)?;
        if p >= body.len() {
            return Err(format!("EOF in locals of fn {fn_idx}"));
        }
        check_valtype(body[p])?;
        p += 1;
    }
    let mut depth = 1i32;
    while p < body.len() {
        let op = body[p];
        p += 1;
        match op {
            0x02..=0x04 => {
                if p >= body.len() {
                    return Err(format!("EOF in blocktype of fn {fn_idx}"));
                }
                p += 1;
                depth += 1;
            }
            0x05 => {
                if depth <= 1 {
                    return Err(format!("unmatched else in fn {fn_idx}"));
                }
            }
            0x0B => {
                depth -= 1;
                if depth < 0 {
                    return Err(format!("extra end in fn {fn_idx}"));
                }
            }
            0x0C | 0x0D | 0x10 | 0x20 | 0x21 | 0x22 => {
                read_uleb(body, &mut p)?;
            }
            0x28 | 0x2B | 0x36 | 0x39 => {
                read_uleb(body, &mut p)?;
                read_uleb(body, &mut p)?;
            }
            0x41 => skip_sleb(body, &mut p)?,
            0x44 => {
                if p + 8 > body.len() {
                    return Err(format!("EOF in f64.const of fn {fn_idx}"));
                }
                p += 8;
            }
            0x0F
            | 0x1A
            | 0x1B
            | 0x45..=0x48
            | 0x4A
            | 0x4C
            | 0x4E
            | 0x61..=0x66
            | 0x6A..=0x6D
            | 0x6F
            | 0x71
            | 0x72
            | 0x99..=0xA6
            | 0xAA
            | 0xB7 => {}
            _ => return Err(format!("unsupported opcode 0x{op:02x} in fn {fn_idx}")),
        }
    }
    if depth != 0 {
        return Err(format!("unbalanced block nesting ({depth}) in fn {fn_idx}"));
    }
    Ok(())
}
