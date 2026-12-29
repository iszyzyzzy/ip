use std::{ffi::c_void, ptr::NonNull};

use anyhow::{Result, ensure};

#[link(name = "libopus.so.0", kind = "dylib", modifiers = "+verbatim")]
unsafe extern "C" {
    fn opus_decoder_create(rate: i32, channels: i32, error: *mut i32) -> *mut c_void;
    fn opus_decode(
        state: *mut c_void,
        data: *const u8,
        len: i32,
        pcm: *mut i16,
        frame_size: i32,
        fec: i32,
    ) -> i32;
    fn opus_decoder_destroy(state: *mut c_void);
}

pub(super) struct OpusDecoder(NonNull<c_void>);

// 每个解码器由一条音轨独占，Tokio 可以在线程间移动该任务。
unsafe impl Send for OpusDecoder {}

impl OpusDecoder {
    pub(super) fn new(rate: i32, channels: i32) -> Result<Self> {
        ensure!(channels == 1, "喊话输出需要单声道");
        let mut error = 0;
        let state = unsafe { opus_decoder_create(rate, channels, &mut error) };
        NonNull::new(state)
            .map(Self)
            .ok_or_else(|| anyhow::anyhow!("libopus 错误 {error}"))
    }

    pub(super) fn decode(&mut self, packet: &[u8], output: &mut [i16], fec: bool) -> Result<usize> {
        let samples = unsafe {
            opus_decode(
                self.0.as_ptr(),
                packet.as_ptr(),
                packet.len().try_into()?,
                output.as_mut_ptr(),
                output.len().try_into()?,
                i32::from(fec),
            )
        };
        ensure!(samples >= 0, "libopus 解码错误 {samples}");
        Ok(samples as usize)
    }
}

impl Drop for OpusDecoder {
    fn drop(&mut self) {
        unsafe { opus_decoder_destroy(self.0.as_ptr()) }
    }
}
