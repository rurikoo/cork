use std::ffi::{c_uint, c_void};

use super::SymTable;

pub fn jnigraphics() -> SymTable {
    shims! {
        stub neg1 => [
            "AndroidBitmap_getInfo",
            "AndroidBitmap_lockPixels",
            "AndroidBitmap_unlockPixels",
        ],
    }
}

pub fn opensles() -> SymTable {
    shims! {
        fn "slCreateEngine"(_eng: *mut *mut c_void, _a: *mut c_void, _b: *mut c_void, _c: *mut c_void, _d: *mut c_void, _e: *mut c_void) -> c_uint { 1 },
    }
}

pub fn openmaxal() -> SymTable {
    shims! {
        fn "xaCreateEngine"(_eng: *mut *mut c_void, _a: *mut c_void, _b: *mut c_void, _c: *mut c_void, _d: *mut c_void, _e: *mut c_void) -> c_uint { 1 },
    }
}

pub fn mediandk() -> SymTable {
    shims! {
        cstr_ptr "AMEDIAFORMAT_KEY_BIT_RATE" => c"bitrate",
        cstr_ptr "AMEDIAFORMAT_KEY_CHANNEL_COUNT" => c"channel-count",
        cstr_ptr "AMEDIAFORMAT_KEY_COLOR_FORMAT" => c"color-format",
        cstr_ptr "AMEDIAFORMAT_KEY_FRAME_RATE" => c"frame-rate",
        cstr_ptr "AMEDIAFORMAT_KEY_HEIGHT" => c"height",
        cstr_ptr "AMEDIAFORMAT_KEY_I_FRAME_INTERVAL" => c"i-frame-interval",
        cstr_ptr "AMEDIAFORMAT_KEY_MIME" => c"mime",
        cstr_ptr "AMEDIAFORMAT_KEY_SAMPLE_RATE" => c"sample-rate",
        cstr_ptr "AMEDIAFORMAT_KEY_STRIDE" => c"stride",
        cstr_ptr "AMEDIAFORMAT_KEY_WIDTH" => c"width",
        stub neg1 => [
            "AMediaCodec_configure", "AMediaCodec_dequeueInputBuffer", "AMediaCodec_dequeueOutputBuffer",
            "AImage_getHardwareBuffer", "AImage_getTimestamp",
            "AImageReader_acquireNextImage", "AImageReader_getWindow", "AImageReader_newWithUsage",
        ],
        stub null => [
            "AMediaCodec_createCodecByName", "AMediaCodec_createDecoderByType", "AMediaCodec_createEncoderByType",
            "AMediaCodec_getInputBuffer", "AMediaCodec_getOutputBuffer", "AMediaCodec_getOutputFormat",
            "AMediaFormat_new", "AMediaFormat_toString",
        ],
        stub zero => [
            "AMediaCodec_delete", "AMediaCodec_flush", "AMediaCodec_queueInputBuffer",
            "AMediaCodec_releaseOutputBuffer", "AMediaCodec_start", "AMediaCodec_stop",
            "AMediaFormat_delete", "AMediaFormat_getBuffer", "AMediaFormat_getInt32",
            "AMediaFormat_setBuffer", "AMediaFormat_setFloat", "AMediaFormat_setInt32",
            "AMediaFormat_setString", "AImage_delete", "AImageReader_delete",
        ],
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::c_int;

    use super::*;

    #[test]
    fn jnigraphics_bitmap_stubs_return_error() {
        for (name, ptr) in jnigraphics() {
            let f: unsafe extern "C" fn() -> c_int = unsafe { std::mem::transmute(ptr) };
            assert_eq!(unsafe { f() }, -1, "{name} must not report success");
        }
    }
}
