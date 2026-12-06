// Runs vendored `ogg.wasm` (wasm-media-encoders 0.7.0, BSD-3-Clause; vendor/LICENSES.txt) in wasmi
// for cross-target bit identity with the web encoder.
use alloc::vec::Vec;

use wasmi::{Caller, Engine, Instance, Linker, Memory, Module, Store, TypedFunc};

use crate::encoder::{EncodeError, StreamEncoder, check_write_chunk};

const OGG_WASM: &[u8] = include_bytes!("../vendor/ogg.wasm");
const EXPECTED_VERSION: &[u8] = b"wasm-media-encoders-0.7.0";
const EXPECTED_MIME_TYPE: &[u8] = b"audio/ogg";
// VBR quality on -1..=10 scale (10 ~= 500 kbit/s).
const QUALITY: f32 = 10.0;
// Fixed Ogg serial for deterministic output.
const SERIAL: i32 = 0x4c54;
// Fixed 4096-frame submits: libvorbis start-of-stream extrapolation depends on initial buffer size around 2048 frames.
const SUBMIT_FRAMES: usize = 4096;
const MAX_STRING_BYTES: usize = 64;

#[derive(Debug)]
struct Calls {
    malloc: TypedFunc<i32, i32>,
    free: TypedFunc<i32, ()>,
    init: TypedFunc<i32, i32>,
    get_pcm: TypedFunc<(i32, i32), i32>,
    encode: TypedFunc<(i32, i32), i32>,
    flush: TypedFunc<i32, i32>,
    output_buffer: TypedFunc<i32, i32>,
}

impl Calls {
    fn of(instance: &Instance, store: &Store<()>) -> Result<Self, EncodeError> {
        let missing = |_| EncodeError::Codec("ogg.wasm lacks a function the adapter calls");
        Ok(Self {
            malloc: instance.get_typed_func(store, "malloc").map_err(missing)?,
            free: instance.get_typed_func(store, "free").map_err(missing)?,
            init: instance
                .get_typed_func(store, "enc_init")
                .map_err(missing)?,
            get_pcm: instance
                .get_typed_func(store, "enc_get_pcm")
                .map_err(missing)?,
            encode: instance
                .get_typed_func(store, "enc_encode")
                .map_err(missing)?,
            flush: instance
                .get_typed_func(store, "enc_flush")
                .map_err(missing)?,
            output_buffer: instance
                .get_typed_func(store, "enc_get_out_buf")
                .map_err(missing)?,
        })
    }
}

fn trapped(_: wasmi::Error) -> EncodeError {
    EncodeError::Codec("ogg.wasm trapped")
}

fn offset(pointer: i32) -> usize {
    usize::try_from(pointer.cast_unsigned()).unwrap_or(usize::MAX)
}

#[derive(Debug)]
pub(crate) struct VorbisEncoder {
    store: Store<()>,
    memory: Memory,
    calls: Calls,
    encoder: i32,
    staged: [Vec<f32>; 2],
    // Poisoned after any trap/error so the possibly corrupt WASM instance is never reused.
    failed: bool,
    finished: bool,
}

impl VorbisEncoder {
    pub fn new(sample_rate: u32) -> Result<Self, EncodeError> {
        let rate =
            i32::try_from(sample_rate).map_err(|_| EncodeError::InvalidSampleRate(sample_rate))?;
        if rate < 1 {
            return Err(EncodeError::InvalidSampleRate(sample_rate));
        }
        let engine = Engine::default();
        let module = Module::new(&engine, OGG_WASM)
            .map_err(|_| EncodeError::Codec("ogg.wasm does not compile"))?;
        let mut store = Store::new(&engine, ());
        let mut linker = <Linker<()>>::new(&engine);
        // Views of WASM memory are taken fresh each call, so growth needs no handler.
        linker
            .func_wrap(
                "env",
                "emscripten_notify_memory_growth",
                |_: Caller<'_, ()>, _: i32| {},
            )
            .and_then(|linker| {
                linker.func_wrap(
                    "wasi_snapshot_preview1",
                    "proc_exit",
                    |_: Caller<'_, ()>, code: i32| -> Result<(), wasmi::Error> {
                        Err(wasmi::Error::i32_exit(code))
                    },
                )
            })
            .map_err(|_| EncodeError::Codec("ogg.wasm imports cannot be linked"))?;
        let instance = linker
            .instantiate_and_start(&mut store, &module)
            .map_err(trapped)?;
        let memory = instance
            .get_memory(&store, "memory")
            .ok_or(EncodeError::Codec("ogg.wasm exports no memory"))?;
        let initialize: TypedFunc<(), ()> = instance
            .get_typed_func(&store, "_initialize")
            .map_err(|_| EncodeError::Codec("ogg.wasm lacks _initialize"))?;
        initialize.call(&mut store, ()).map_err(trapped)?;
        for (name, expected) in [
            ("version", EXPECTED_VERSION),
            ("mime_type", EXPECTED_MIME_TYPE),
        ] {
            let read: TypedFunc<(), i32> = instance
                .get_typed_func(&store, name)
                .map_err(|_| EncodeError::Codec("ogg.wasm lacks its version"))?;
            let pointer = offset(read.call(&mut store, ()).map_err(trapped)?);
            let text = memory.data(&store).get(pointer..).unwrap_or_default();
            let text = text
                .get(..MAX_STRING_BYTES.min(text.len()))
                .unwrap_or_default();
            if text.split(|&byte| byte == 0).next() != Some(expected) {
                return Err(EncodeError::Codec(
                    "ogg.wasm is not the wasm-media-encoders 0.7.0 build",
                ));
            }
        }
        let calls = Calls::of(&instance, &store)?;
        let parameters = calls.malloc.call(&mut store, 16).map_err(trapped)?;
        if parameters == 0 {
            return Err(EncodeError::Codec(
                "ogg.wasm could not allocate the encoder parameters",
            ));
        }
        let mut layout = [0_u8; 16];
        for (slot, bytes) in layout.chunks_exact_mut(4).zip([
            2_u32.to_le_bytes(),
            sample_rate.to_le_bytes(),
            QUALITY.to_le_bytes(),
            SERIAL.to_le_bytes(),
        ]) {
            slot.copy_from_slice(&bytes);
        }
        memory
            .write(&mut store, offset(parameters), &layout)
            .map_err(|_| EncodeError::Codec("ogg.wasm memory"))?;
        let encoder = calls.init.call(&mut store, parameters).map_err(trapped)?;
        calls.free.call(&mut store, parameters).map_err(trapped)?;
        if encoder == 0 {
            return Err(EncodeError::InvalidSampleRate(sample_rate));
        }
        Ok(Self {
            store,
            memory,
            calls,
            encoder,
            staged: [
                Vec::with_capacity(SUBMIT_FRAMES),
                Vec::with_capacity(SUBMIT_FRAMES),
            ],
            failed: false,
            finished: false,
        })
    }

    fn collect(&mut self, produced: i32, out: &mut Vec<u8>) -> Result<(), EncodeError> {
        if produced < 0 {
            return Err(EncodeError::Codec("libvorbis reported an error"));
        }
        if produced == 0 {
            return Ok(());
        }
        let pointer = offset(
            self.calls
                .output_buffer
                .call(&mut self.store, self.encoder)
                .map_err(trapped)?,
        );
        let bytes = self
            .memory
            .data(&self.store)
            .get(pointer..pointer.saturating_add(offset(produced)));
        out.extend_from_slice(
            bytes.ok_or(EncodeError::Codec("ogg.wasm output beyond its memory"))?,
        );
        Ok(())
    }

    fn submit(&mut self, out: &mut Vec<u8>) -> Result<(), EncodeError> {
        let frames = self.staged.first().map_or(0, Vec::len);
        let frames_i32 = i32::try_from(frames).unwrap_or(0);
        let channels = offset(
            self.calls
                .get_pcm
                .call(&mut self.store, (self.encoder, frames_i32))
                .map_err(trapped)?,
        );
        if channels == 0 {
            return Err(EncodeError::Codec("libvorbis could not buffer the frames"));
        }
        let mut pointers = [0_u8; 8];
        self.memory
            .read(&self.store, channels, &mut pointers)
            .map_err(|_| EncodeError::Codec("ogg.wasm memory"))?;
        for (pointer, samples) in pointers.chunks_exact(4).zip(&self.staged) {
            let at = pointer
                .try_into()
                .map(u32::from_le_bytes)
                .ok()
                .and_then(|at| usize::try_from(at).ok())
                .unwrap_or(0);
            let bytes: Vec<u8> = samples
                .iter()
                .flat_map(|sample| sample.to_le_bytes())
                .collect();
            self.memory
                .write(&mut self.store, at, &bytes)
                .map_err(|_| EncodeError::Codec("ogg.wasm memory"))?;
        }
        for channel in &mut self.staged {
            channel.clear();
        }
        let produced = self
            .calls
            .encode
            .call(&mut self.store, (self.encoder, frames_i32))
            .map_err(trapped)?;
        self.collect(produced, out)
    }

    fn guarded<T>(
        &mut self,
        step: impl FnOnce(&mut Self) -> Result<T, EncodeError>,
    ) -> Result<T, EncodeError> {
        if self.failed {
            return Err(EncodeError::Codec(
                "an earlier call failed; the instance is not called again",
            ));
        }
        let result = step(self);
        self.failed = result.is_err();
        result
    }
}

impl StreamEncoder for VorbisEncoder {
    fn head_len(&self) -> usize {
        0
    }

    fn head_before_body(&self) -> Option<Vec<u8>> {
        Some(Vec::new())
    }

    fn write_into(
        &mut self,
        left: &[f32],
        right: &[f32],
        out: &mut Vec<u8>,
    ) -> Result<(), EncodeError> {
        check_write_chunk(self.finished, left, right, true)?;
        self.guarded(|encoder| {
            for (&l, &r) in left.iter().zip(right) {
                let [staged_left, staged_right] = &mut encoder.staged;
                staged_left.push(l);
                staged_right.push(r);
                if staged_left.len() == SUBMIT_FRAMES {
                    encoder.submit(out)?;
                }
            }
            Ok(())
        })
    }

    fn finish_into(&mut self, out: &mut Vec<u8>) -> Result<Vec<u8>, EncodeError> {
        if self.finished {
            return Err(EncodeError::AlreadyFinished);
        }
        self.finished = true;
        self.guarded(|encoder| {
            if encoder
                .staged
                .first()
                .is_some_and(|staged| !staged.is_empty())
            {
                encoder.submit(out)?;
            }
            let produced = encoder
                .calls
                .flush
                .call(&mut encoder.store, encoder.encoder)
                .map_err(trapped)?;
            encoder.collect(produced, out)?;
            Ok(Vec::new())
        })
    }
}
