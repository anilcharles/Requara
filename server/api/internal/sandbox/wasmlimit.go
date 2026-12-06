package sandbox

import (
	_ "embed"
	"encoding/binary"
	"errors"
	"sync"
)

// qjs.wasm is a copy of the module that github.com/fastschema/qjs embeds
// (TestWasmMatchesModule keeps the two in sync). It is needed because the
// QuickJS memory limit (JS_SetMemoryLimit) does not cap the total in this
// build: allocations are counted as zero bytes under WASI, so only a single
// allocation larger than the limit is refused. The cap that does hold is the
// WebAssembly memory's own maximum, which this file sets.
//
//go:embed qjs.wasm
var qjsWasm []byte

// wasmPages is the WebAssembly memory maximum in 64 KiB pages: the script's
// memoryLimit plus room for QuickJS itself, its stack and the input JSON.
const wasmPages = (memoryLimit + 16<<20) / (64 << 10)

var (
	limitedOnce sync.Once
	limitedWasm []byte
	limitedErr  error
)

// limitedModule returns qjs.wasm with its memory maximum set to wasmPages.
func limitedModule() ([]byte, error) {
	limitedOnce.Do(func() { limitedWasm, limitedErr = setMemoryMax(qjsWasm, wasmPages) })
	return limitedWasm, limitedErr
}

// setMemoryMax rewrites the module's memory section (id 5) so its single
// memory has the given maximum number of pages.
func setMemoryMax(mod []byte, pages uint32) ([]byte, error) {
	if len(mod) < 8 || string(mod[:4]) != "\x00asm" {
		return nil, errors.New("not a wasm module")
	}
	for i := 8; i < len(mod); {
		id := mod[i]
		size, n := binary.Uvarint(mod[i+1:])
		if n <= 0 {
			return nil, errors.New("bad wasm section size")
		}
		body := i + 1 + n
		end := body + int(size)
		if end > len(mod) {
			return nil, errors.New("wasm section past end")
		}
		if id != 5 {
			i = end
			continue
		}
		count, n := binary.Uvarint(mod[body:end])
		if n <= 0 || count != 1 {
			return nil, errors.New("expected exactly one wasm memory")
		}
		p := body + n
		flags := mod[p]
		if flags > 1 {
			return nil, errors.New("unsupported wasm memory flags")
		}
		min, n := binary.Uvarint(mod[p+1 : end])
		if n <= 0 {
			return nil, errors.New("bad wasm memory minimum")
		}
		if min > uint64(pages) {
			return nil, errors.New("wasm memory minimum above the cap")
		}
		var sec []byte
		sec = binary.AppendUvarint(sec, 1)
		sec = append(sec, 1) // flags: has maximum
		sec = binary.AppendUvarint(sec, min)
		sec = binary.AppendUvarint(sec, uint64(pages))
		out := make([]byte, 0, len(mod)+8)
		out = append(out, mod[:i]...)
		out = append(out, 5)
		out = binary.AppendUvarint(out, uint64(len(sec)))
		out = append(out, sec...)
		return append(out, mod[end:]...), nil
	}
	return nil, errors.New("wasm module has no memory section")
}
