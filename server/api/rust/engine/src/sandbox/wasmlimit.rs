//! The memory cap put on qjs.wasm (sandbox/wasmlimit.go). QuickJS's own limit
//! does not hold under WASI, so the WebAssembly memory's maximum is set here.

/// qjs.wasm, as the Go server embeds it.
pub const QJS_WASM: &[u8] = include_bytes!("../../../../internal/sandbox/qjs.wasm");

/// The stack cap passed to New_QJS (512 KB, as sandbox.go's stackLimit).
pub const STACK_LIMIT: i32 = 512 << 10;

/// The script's memory limit: 32 MB.
pub const MEMORY_LIMIT: u64 = 32 << 20;

/// The WebAssembly memory maximum in 64 KiB pages: the script's limit plus
/// room for QuickJS itself, its stack and the input JSON.
pub const WASM_PAGES: u32 = ((MEMORY_LIMIT + (16 << 20)) / (64 << 10)) as u32;

/// binary.Uvarint: the value and the bytes it took, or None where Go returns n <= 0.
fn uvarint(buf: &[u8]) -> Option<(u64, usize)> {
    let mut x: u64 = 0;
    let mut s = 0u32;
    for (i, &b) in buf.iter().enumerate() {
        if i == 10 {
            return None;
        }
        if b < 0x80 {
            if i == 9 && b > 1 {
                return None;
            }
            return Some((x | (u64::from(b) << s), i + 1));
        }
        x |= u64::from(b & 0x7f) << s;
        s += 7;
    }
    None
}

/// binary.AppendUvarint.
fn push_uvarint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push(v as u8 | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

/// Rewrites the module's memory section (id 5) so its single memory has the
/// given maximum number of pages. The error texts are the Go ones.
pub fn set_memory_max(module: &[u8], pages: u32) -> Result<Vec<u8>, &'static str> {
    if module.len() < 8 || &module[..4] != b"\0asm" {
        return Err("not a wasm module");
    }
    let mut i = 8usize;
    while i < module.len() {
        let id = module[i];
        let (size, n) = uvarint(&module[i + 1..]).ok_or("bad wasm section size")?;
        let body = i + 1 + n;
        let end = (body as u64)
            .checked_add(size)
            .filter(|&e| e <= module.len() as u64)
            .ok_or("wasm section past end")? as usize;
        if id != 5 {
            i = end;
            continue;
        }
        let (count, n) = uvarint(&module[body..end]).ok_or("expected exactly one wasm memory")?;
        if count != 1 {
            return Err("expected exactly one wasm memory");
        }
        let p = body + n;
        let flags = *module.get(p).ok_or("bad wasm memory minimum")?;
        if flags > 1 {
            return Err("unsupported wasm memory flags");
        }
        let (min, _) = uvarint(module.get(p + 1..end).ok_or("bad wasm memory minimum")?)
            .ok_or("bad wasm memory minimum")?;
        if min > u64::from(pages) {
            return Err("wasm memory minimum above the cap");
        }
        let mut sec = Vec::new();
        push_uvarint(&mut sec, 1);
        sec.push(1); // flags: has a maximum
        push_uvarint(&mut sec, min);
        push_uvarint(&mut sec, u64::from(pages));
        let mut out = Vec::with_capacity(module.len() + 8);
        out.extend_from_slice(&module[..i]);
        out.push(5);
        push_uvarint(&mut out, sec.len() as u64);
        out.extend_from_slice(&sec);
        out.extend_from_slice(&module[end..]);
        return Ok(out);
    }
    Err("wasm module has no memory section")
}
